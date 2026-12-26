//! Registration and `ResponseCompressionMiddleware`.

use crate::providers::{CompressionOutput, CompressionStream};
use crate::{
    BrotliCompressionProviderOptions, GzipCompressionProviderOptions, IResponseCompressionProvider,
    ResponseCompressionOptions, ResponseCompressionProvider,
};
use bytes::BytesMut;
use rustnet_aspnetcore_http::{
    HeaderDictionary, HttpContext, IApplicationBuilder, Method, RequestDelegate, ResponseBodyFilter, StatusCodes,
    vary_by_accept_encoding,
};
use rustnet_extensions_dependency_injection_abstractions::{ServiceCollection, ServiceProviderExt};
use rustnet_extensions_options::{IOptions, OptionsServiceCollectionExtensions};
use rustnet_system::{Exception, Result};
use std::sync::Arc;

/// `ResponseCompressionServicesExtensions`
pub trait ResponseCompressionServicesExtensions {
    /// `AddResponseCompression()`: registers the services of
    /// [`use_response_compression`](ResponseCompressionBuilderExtensions::use_response_compression).
    fn add_response_compression(&mut self) -> &mut Self;

    /// `AddResponseCompression(options => ...)`
    fn add_response_compression_with(
        &mut self,
        configure: impl Fn(&mut ResponseCompressionOptions) + Send + Sync + 'static,
    ) -> &mut Self;
}

impl ResponseCompressionServicesExtensions for ServiceCollection {
    fn add_response_compression(&mut self) -> &mut Self {
        self.add_options::<ResponseCompressionOptions>();
        self.add_options::<GzipCompressionProviderOptions>();
        self.add_options::<BrotliCompressionProviderOptions>();
        #[cfg(feature = "zstd")]
        self.add_options::<crate::ZstandardCompressionProviderOptions>();
        self.try_add_singleton_factory::<dyn IResponseCompressionProvider, _>(|services| {
            let options = services.get_required_service::<dyn IOptions<ResponseCompressionOptions>>()?.value()?;
            Ok(Arc::new(ResponseCompressionProvider::new(services, &options)?))
        })
    }

    fn add_response_compression_with(
        &mut self,
        configure: impl Fn(&mut ResponseCompressionOptions) + Send + Sync + 'static,
    ) -> &mut Self {
        self.add_response_compression().configure::<ResponseCompressionOptions>(configure)
    }
}

/// `ResponseCompressionBuilderExtensions`
pub trait ResponseCompressionBuilderExtensions: IApplicationBuilder {
    /// `UseResponseCompression()`: compresses the responses of the
    /// middleware and endpoints after it, so call it before the others, such
    /// as `use_static_files`.
    fn use_response_compression(&self) -> &Self {
        self.application_builder().add(Box::new(|next, services| {
            let provider = services.get_service::<dyn IResponseCompressionProvider>()?.ok_or_else(|| {
                Exception::invalid_operation(
                    "Unable to find the required services. Please add all the required services by calling \
                     'services.add_response_compression()'.",
                )
            })?;
            Ok(RequestDelegate::from_boxed(move |context| {
                let response = context.response();
                if !response.has_started() {
                    let (provider, context) = (provider.clone(), context.clone());
                    let registered = response.on_starting(move || std::future::ready(start(&*provider, &context)));
                    if let Err(error) = registered {
                        return Box::pin(std::future::ready(Err(error)));
                    }
                }
                next.invoke(context)
            }))
        }));
        self
    }
}

impl<T: IApplicationBuilder + ?Sized> ResponseCompressionBuilderExtensions for T {}

/// Runs when the response's status and headers are known, just before they
/// are sent. As the first callback registered, it runs last.
fn start(provider: &dyn IResponseCompressionProvider, context: &HttpContext) -> Result<()> {
    let response = context.response();
    let headers = response.headers();
    let status_code = response.status_code();
    if matches!(status_code, 100..=199 | StatusCodes::STATUS_204_NO_CONTENT | StatusCodes::STATUS_205_RESET_CONTENT)
        || !provider.should_compress_response(context)
    {
        return Ok(());
    }
    vary_by_accept_encoding(&response)?;

    let length = response.content_length();
    let has_body = if response.is_starting_empty() {
        // A HEAD response says how long the body of a GET would be.
        context.request().method() == Method::HEAD && length.is_some_and(|length| length > 0)
    } else {
        length != Some(0)
    };
    let is_not_modified = status_code == StatusCodes::STATUS_304_NOT_MODIFIED;
    if !(has_body || is_not_modified) || !provider.check_request_accepts_compression(context) {
        return Ok(());
    }
    let Some(provider) = provider.get_compression_provider(context) else { return Ok(()) };
    if is_not_modified {
        // The headers of the response that the client has.
        return forbid_ranges(&headers);
    }
    let output = CompressionOutput::default();
    let filter = CompressionFilter {
        stream: Some(provider.create_stream(output.clone())?),
        output,
        supports_flush: provider.supports_flush(),
    };
    response.set_body_filter(filter)?;
    headers.set("Content-Encoding", provider.encoding_name())?;
    headers.remove("Content-MD5")?;
    forbid_ranges(&headers)
}

/// Ranges are of the original, so parts of it must not be added to the
/// compressed one, which a strong tag allows.
fn forbid_ranges(headers: &HeaderDictionary) -> Result<()> {
    if headers.contains_key("Accept-Ranges") {
        headers.remove("Accept-Ranges")?;
        if let Some(tag) = headers.get("ETag").filter(|tag| !tag.starts_with("W/")) {
            headers.set("ETag", &format!("W/{tag}"))?;
        }
    }
    Ok(())
}

/// Sends a response body through a [`CompressionStream`].
struct CompressionFilter {
    /// `None` once finished.
    stream: Option<Box<dyn CompressionStream>>,
    output: CompressionOutput,
    supports_flush: bool,
}

impl ResponseBodyFilter for CompressionFilter {
    fn write(&mut self, data: &[u8], output: &mut BytesMut) -> Result<()> {
        if let Some(stream) = &mut self.stream {
            stream.write_all(data)?;
            self.output.drain_to(output);
        }
        Ok(())
    }

    fn flush(&mut self, output: &mut BytesMut) -> Result<()> {
        if let Some(stream) = self.stream.as_mut().filter(|_| self.supports_flush) {
            stream.flush()?;
            self.output.drain_to(output);
        }
        Ok(())
    }

    fn finish(&mut self, output: &mut BytesMut) -> Result<()> {
        if let Some(stream) = self.stream.take() {
            stream.finish()?;
            self.output.drain_to(output);
        }
        Ok(())
    }
}
