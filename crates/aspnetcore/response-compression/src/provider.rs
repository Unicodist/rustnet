//! `ResponseCompressionProvider`: what to compress, and how.

use crate::{
    BrotliCompressionProvider, GzipCompressionProvider, HttpsCompressionMode, ICompressionProvider,
    ResponseCompressionDefaults, ResponseCompressionOptions,
};
use rustnet_aspnetcore_http::{HttpContext, select_encoding};
use rustnet_extensions_dependency_injection_abstractions::{IServiceProvider, ServiceProviderExt};
use rustnet_extensions_logging_abstractions::{ILogger, ILoggerFactory, NullLogger, log_debug, log_trace};
use rustnet_system::Result;
use std::fmt;
use std::sync::Arc;

/// `IResponseCompressionProvider`: decides about each response. Register
/// your own before `add_response_compression` to replace the default,
/// [`ResponseCompressionProvider`].
pub trait IResponseCompressionProvider: Send + Sync + 'static {
    /// `GetCompressionProvider(context)`: the provider for the encoding the
    /// client prefers, if any.
    fn get_compression_provider(&self, context: &HttpContext) -> Option<Arc<dyn ICompressionProvider>>;

    /// `ShouldCompressResponse(context)`: whether this kind of response is
    /// compressed for clients that accept it. Called when the response
    /// starts, so its headers are set.
    fn should_compress_response(&self, context: &HttpContext) -> bool;

    /// `CheckRequestAcceptsCompression(context)`: whether the client accepts
    /// any encoding.
    fn check_request_accepts_compression(&self, context: &HttpContext) -> bool;
}

/// `ResponseCompressionProvider`: follows the [`ResponseCompressionOptions`].
pub struct ResponseCompressionProvider {
    providers: Vec<Arc<dyn ICompressionProvider>>,
    mime_types: Vec<String>,
    excluded_mime_types: Vec<String>,
    enable_for_https: bool,
    logger: Arc<dyn ILogger>,
}

impl ResponseCompressionProvider {
    /// `new ResponseCompressionProvider(services, options)`
    pub fn new(services: &dyn IServiceProvider, options: &ResponseCompressionOptions) -> Result<Self> {
        let mut providers = options.providers.create(services)?;
        if providers.is_empty() {
            let mut defaults = options.providers.clone();
            #[cfg(feature = "zstd")]
            defaults.add_typed::<crate::ZstandardCompressionProvider>();
            defaults.add_typed::<BrotliCompressionProvider>().add_typed::<GzipCompressionProvider>();
            providers = defaults.create(services)?;
        }
        let mut mime_types = options.mime_types.clone();
        if mime_types.is_empty() {
            mime_types = ResponseCompressionDefaults::MIME_TYPES.iter().map(|&name| name.to_owned()).collect();
        }
        let logger = match services.get_service::<dyn ILoggerFactory>()? {
            Some(loggers) => {
                loggers.create_logger("Microsoft.AspNetCore.ResponseCompression.ResponseCompressionProvider")
            }
            None => NullLogger::instance(),
        };
        Ok(Self {
            providers,
            mime_types,
            excluded_mime_types: options.excluded_mime_types.clone(),
            enable_for_https: options.enable_for_https,
            logger,
        })
    }

    /// The most exact entry decides: `text/html`, then `text/*`, then `*/*`.
    /// An excluded type goes before the same one included.
    fn is_compressible(&self, mime_type: &str) -> bool {
        let find = |pattern: &dyn Fn(&str) -> bool| {
            if self.excluded_mime_types.iter().any(|name| pattern(name)) {
                Some(false)
            } else {
                self.mime_types.iter().any(|name| pattern(name)).then_some(true)
            }
        };
        let kind = mime_type.split_once('/').map(|(kind, _)| kind);
        find(&|name| name.eq_ignore_ascii_case(mime_type))
            .or_else(|| {
                find(&|name| {
                    name.strip_suffix("/*").is_some_and(|name| kind.is_some_and(|k| name.eq_ignore_ascii_case(k)))
                })
            })
            .or_else(|| find(&|name| name == "*/*"))
            .unwrap_or(false)
    }
}

impl IResponseCompressionProvider for ResponseCompressionProvider {
    fn get_compression_provider(&self, context: &HttpContext) -> Option<Arc<dyn ICompressionProvider>> {
        let names = self.providers.iter().map(|provider| provider.encoding_name());
        let selected = context.request().headers().with_map(|headers| select_encoding(headers, names));
        let Some(provider) = selected.map(|index| &self.providers[index]) else {
            log_debug!(self.logger, event_id = 7, "No matching response compression provider found.");
            return None;
        };
        log_debug!(
            self.logger,
            event_id = 8,
            "The response will be compressed with '{provider}'.",
            provider.encoding_name()
        );
        Some(provider.clone())
    }

    fn should_compress_response(&self, context: &HttpContext) -> bool {
        if context.request().is_https() {
            let mode = context.features().get::<HttpsCompressionMode>().map(|mode| *mode).unwrap_or_default();
            let enabled = match mode {
                HttpsCompressionMode::Default => self.enable_for_https,
                HttpsCompressionMode::DoNotCompress => false,
                HttpsCompressionMode::Compress => true,
            };
            if !enabled {
                log_debug!(
                    self.logger,
                    event_id = 2,
                    "No response compression available for HTTPS requests. See ResponseCompressionOptions.EnableForHttps."
                );
                return false;
            }
        }
        let headers = context.response().headers();
        for name in ["Content-Range", "Content-Encoding"] {
            if headers.contains_key(name) {
                log_debug!(
                    self.logger,
                    event_id = 4,
                    "Response compression disabled due to the {header} header.",
                    name
                );
                return false;
            }
        }
        let content_type = headers.get("Content-Type").unwrap_or_default();
        let mime_type = content_type.split(';').next().unwrap_or_default().trim();
        if mime_type.is_empty() || !self.is_compressible(mime_type) {
            log_debug!(
                self.logger,
                event_id = 5,
                "Response compression is not enabled for the Content-Type '{header}'.",
                mime_type
            );
            return false;
        }
        log_trace!(self.logger, event_id = 6, "Response compression is available for this Content-Type.");
        true
    }

    fn check_request_accepts_compression(&self, context: &HttpContext) -> bool {
        let accepts = context.request().headers().with_map(|headers| {
            headers.get_all("Accept-Encoding").iter().any(|line| !line.as_bytes().trim_ascii().is_empty())
        });
        if accepts {
            log_trace!(self.logger, event_id = 3, "This request accepts compression.");
        } else {
            log_debug!(
                self.logger,
                event_id = 1,
                "No response compression available, the Accept-Encoding header is missing or invalid."
            );
        }
        accepts
    }
}

impl fmt::Debug for ResponseCompressionProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let encodings: Vec<_> = self.providers.iter().map(|provider| provider.encoding_name()).collect();
        f.debug_struct("ResponseCompressionProvider")
            .field("encodings", &encodings)
            .field("mime_types", &self.mime_types)
            .field("excluded_mime_types", &self.excluded_mime_types)
            .field("enable_for_https", &self.enable_for_https)
            .finish()
    }
}
