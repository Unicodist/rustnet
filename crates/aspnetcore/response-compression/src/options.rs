//! `ResponseCompressionOptions`.

use crate::ICompressionProvider;
use rustnet_extensions_dependency_injection_abstractions::{
    ActivatorUtilities, IServiceProvider, Injectable, ServiceProviderExt,
};
use rustnet_system::Result;
use std::fmt;
use std::sync::Arc;

/// `ResponseCompressionDefaults`
#[derive(Debug, Clone, Copy)]
pub struct ResponseCompressionDefaults;

impl ResponseCompressionDefaults {
    /// `MimeTypes`: the content types that are compressed by default.
    pub const MIME_TYPES: &'static [&'static str] = &[
        "text/plain",
        "text/css",
        "application/javascript",
        "text/javascript",
        "text/html",
        "application/xml",
        "text/xml",
        "application/json",
        "text/json",
        "application/wasm",
    ];
}

/// `ResponseCompressionOptions`: options of
/// [`add_response_compression_with`](crate::ResponseCompressionServicesExtensions::add_response_compression_with).
#[derive(Clone, Debug)]
pub struct ResponseCompressionOptions {
    /// `MimeTypes`: the content types to compress, without parameters.
    /// `text/*` stands for all kinds of text and `*/*` for everything. It
    /// starts as [`ResponseCompressionDefaults::MIME_TYPES`], which are also
    /// used if it is empty.
    ///
    /// Images, video, fonts and archives are compressed already: adding
    /// them costs time and gains nothing.
    pub mime_types: Vec<String>,
    /// `ExcludedMimeTypes`: content types not to compress, for exceptions
    /// from `text/*` and `*/*`.
    pub excluded_mime_types: Vec<String>,
    /// `EnableForHttps`: also compress responses over HTTPS. Off by default,
    /// because it can [reveal secrets](crate#https).
    pub enable_for_https: bool,
    /// `Providers`: the encodings to choose from, best first. If there are
    /// none, Zstandard, Brotli and gzip.
    pub providers: CompressionProviderCollection,
}

impl Default for ResponseCompressionOptions {
    fn default() -> Self {
        Self {
            mime_types: ResponseCompressionDefaults::MIME_TYPES.iter().map(|&name| name.to_owned()).collect(),
            excluded_mime_types: Vec::new(),
            enable_for_https: false,
            providers: CompressionProviderCollection::default(),
        }
    }
}

type ProviderFactory = Arc<dyn Fn(&dyn IServiceProvider) -> Result<Arc<dyn ICompressionProvider>> + Send + Sync>;

/// `CompressionProviderCollection`: the providers of
/// [`ResponseCompressionOptions::providers`].
#[derive(Clone, Default)]
pub struct CompressionProviderCollection {
    factories: Vec<ProviderFactory>,
}

impl CompressionProviderCollection {
    /// `Add(provider)`
    pub fn add(&mut self, provider: impl ICompressionProvider) -> &mut Self {
        let provider: Arc<dyn ICompressionProvider> = Arc::new(provider);
        self.factories.push(Arc::new(move |_| Ok(provider.clone())));
        self
    }

    /// `Add<TCompressionProvider>()`: a provider with its dependencies, such
    /// as its options, injected.
    pub fn add_typed<T: ICompressionProvider + Injectable>(&mut self) -> &mut Self {
        self.factories.push(Arc::new(|services| {
            Ok(match services.get_service::<T>()? {
                Some(provider) => provider,
                None => Arc::new(ActivatorUtilities::create_instance::<T>(services)?),
            })
        }));
        self
    }

    /// `Count`
    pub fn count(&self) -> usize {
        self.factories.len()
    }

    /// `Clear()`
    pub fn clear(&mut self) {
        self.factories.clear();
    }

    pub(crate) fn create(&self, services: &dyn IServiceProvider) -> Result<Vec<Arc<dyn ICompressionProvider>>> {
        self.factories.iter().map(|create| create(services)).collect()
    }
}

impl fmt::Debug for CompressionProviderCollection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CompressionProviderCollection").field("count", &self.count()).finish()
    }
}
