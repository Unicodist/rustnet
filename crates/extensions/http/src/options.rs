//! `HttpClientFactoryOptions`.

use std::fmt;
use std::sync::Arc;

use rustnet_extensions_dependency_injection_abstractions::IServiceProvider;
use rustnet_net_http::HttpClient;
use rustnet_system::{Exception, Result, TimeSpan};
use rustnet_threading::Timeout;

use crate::HttpMessageHandlerBuilder;

const DEFAULT_HANDLER_LIFETIME: TimeSpan = TimeSpan::from_hms(0, 2, 0);
const MINIMUM_HANDLER_LIFETIME: TimeSpan = TimeSpan::from_hms(0, 0, 1);

/// Configures a new [`HttpClient`]. The provider is a scope of its own,
/// opened when an action first resolves something from it.
pub type HttpClientAction = Arc<dyn Fn(&dyn IServiceProvider, &mut HttpClient) -> Result<()> + Send + Sync>;

/// Configures the [`HttpMessageHandlerBuilder`] of a new handler pipeline.
pub type HttpMessageHandlerBuilderAction = Arc<dyn Fn(&mut HttpMessageHandlerBuilder<'_>) -> Result<()> + Send + Sync>;

/// Decides whether the value of the header with this name is replaced by
/// `*` in logs.
pub type ShouldRedactHeaderValue = Arc<dyn Fn(&str) -> bool + Send + Sync>;

/// `HttpClientFactoryOptions`: how the factory builds the clients with one
/// name. [`HttpClientBuilder`](crate::HttpClientBuilder) fills it in; it is an
/// ordinary named options type, so `services.configure_named` works too.
#[derive(Clone)]
pub struct HttpClientFactoryOptions {
    /// `HttpMessageHandlerBuilderActions`: run in order for each new
    /// handler pipeline.
    pub http_message_handler_builder_actions: Vec<HttpMessageHandlerBuilderAction>,
    /// `HttpClientActions`: run in order on each new client.
    pub http_client_actions: Vec<HttpClientAction>,
    /// `ShouldRedactHeaderValue`: every header is redacted by default, as
    /// since .NET 9.
    pub should_redact_header_value: ShouldRedactHeaderValue,
    pub(crate) logging_builder_actions: Vec<HttpMessageHandlerBuilderAction>,
    pub(crate) suppress_default_logging: bool,
    handler_lifetime: TimeSpan,
}

impl HttpClientFactoryOptions {
    /// `HandlerLifetime`: how long a handler pipeline is given to new
    /// clients. Two minutes by default.
    pub fn handler_lifetime(&self) -> TimeSpan {
        self.handler_lifetime
    }

    /// `HandlerLifetime = value`: at least one second, or
    /// [`Timeout::INFINITE_TIME_SPAN`] to never replace the handler. Fails
    /// with `ArgumentException` otherwise.
    pub fn set_handler_lifetime(&mut self, value: impl Into<TimeSpan>) -> Result<()> {
        let value = value.into();
        if value != Timeout::INFINITE_TIME_SPAN && value < MINIMUM_HANDLER_LIFETIME {
            return Err(Exception::argument("value", "The handler lifetime must be at least 1 second."));
        }
        self.handler_lifetime = value;
        Ok(())
    }
}

impl Default for HttpClientFactoryOptions {
    fn default() -> Self {
        HttpClientFactoryOptions {
            http_message_handler_builder_actions: Vec::new(),
            http_client_actions: Vec::new(),
            should_redact_header_value: Arc::new(|_| true),
            logging_builder_actions: Vec::new(),
            suppress_default_logging: false,
            handler_lifetime: DEFAULT_HANDLER_LIFETIME,
        }
    }
}

impl fmt::Debug for HttpClientFactoryOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpClientFactoryOptions")
            .field("http_message_handler_builder_actions", &self.http_message_handler_builder_actions.len())
            .field("http_client_actions", &self.http_client_actions.len())
            .field("handler_lifetime", &self.handler_lifetime)
            .finish_non_exhaustive()
    }
}
