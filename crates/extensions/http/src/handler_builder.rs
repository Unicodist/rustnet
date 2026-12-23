//! `HttpMessageHandlerBuilder` and `IHttpMessageHandlerBuilderFilter`.

use std::any::{Any, TypeId};
use std::fmt;
use std::sync::Arc;

use rustnet_extensions_dependency_injection_abstractions::IServiceProvider;
use rustnet_net_http::{DelegatingHandler, HttpClientFactory, HttpMessageHandler, SocketsHttpHandler};
use rustnet_system::{Exception, Result, TimeSpan};

enum PrimaryHandler {
    /// Kept by value, so later configuration can still change its settings.
    Sockets(Box<SocketsHttpHandler>),
    /// A service that others use too, so its settings are out of reach.
    SharedSockets(Arc<dyn HttpMessageHandler>),
    Other(Arc<dyn HttpMessageHandler>),
}

/// `HttpMessageHandlerBuilder`: assembles the handler pipeline of a client
/// name. The factory makes one per pipeline and passes it to the
/// [`http_message_handler_builder_actions`](crate::HttpClientFactoryOptions::http_message_handler_builder_actions).
pub struct HttpMessageHandlerBuilder<'a> {
    name: &'a str,
    services: &'a dyn IServiceProvider,
    primary_handler: PrimaryHandler,
    /// `AdditionalHandlers`: the first one sees a request first.
    pub additional_handlers: Vec<Arc<dyn DelegatingHandler>>,
}

impl<'a> HttpMessageHandlerBuilder<'a> {
    /// The primary handler starts as a [`SocketsHttpHandler`] whose
    /// connections live as long as the handler itself.
    pub(crate) fn new(name: &'a str, services: &'a dyn IServiceProvider, handler_lifetime: TimeSpan) -> Result<Self> {
        let mut primary = SocketsHttpHandler::new();
        primary.set_pooled_connection_lifetime(handler_lifetime)?;
        Ok(HttpMessageHandlerBuilder {
            name,
            services,
            primary_handler: PrimaryHandler::Sockets(Box::new(primary)),
            additional_handlers: Vec::new(),
        })
    }

    /// `Name`: the name of the client; empty for the default one.
    pub fn name(&self) -> &'a str {
        self.name
    }

    /// `Services`: the scope this pipeline is built in.
    pub fn services(&self) -> &'a dyn IServiceProvider {
        self.services
    }

    /// `PrimaryHandler = value`: the handler that sends the request, after
    /// all the additional ones.
    pub fn set_primary_handler<H: HttpMessageHandler>(&mut self, handler: H) {
        let handler: Box<dyn Any> = Box::new(handler);
        self.primary_handler = match handler.downcast::<SocketsHttpHandler>() {
            Ok(sockets) => PrimaryHandler::Sockets(sockets),
            Err(other) => PrimaryHandler::Other(Arc::new(*other.downcast::<H>().expect("the type it was boxed from"))),
        };
    }

    /// `PrimaryHandler = value`, for a handler shared with others.
    pub fn set_shared_primary_handler(&mut self, handler: Arc<dyn HttpMessageHandler>) {
        self.primary_handler = PrimaryHandler::Other(handler);
    }

    /// `PrimaryHandler = value`, for a handler from the container. A
    /// [`SocketsHttpHandler`] is taken over if nothing else holds it (a
    /// transient service), so that its settings can still be changed.
    pub(crate) fn set_primary_handler_service<H: HttpMessageHandler>(&mut self, handler: Arc<H>) {
        self.primary_handler = if TypeId::of::<H>() != TypeId::of::<SocketsHttpHandler>() {
            PrimaryHandler::Other(handler)
        } else {
            match Arc::try_unwrap(handler) {
                Ok(handler) => return self.set_primary_handler(handler),
                Err(shared) => PrimaryHandler::SharedSockets(shared),
            }
        };
    }

    /// `PrimaryHandler as SocketsHttpHandler`: the primary handler's
    /// settings. `None` if it was replaced by another kind of handler, or by
    /// one that is shared.
    pub fn sockets_http_handler(&mut self) -> Option<&mut SocketsHttpHandler> {
        match &mut self.primary_handler {
            PrimaryHandler::Sockets(handler) => Some(handler),
            PrimaryHandler::SharedSockets(_) | PrimaryHandler::Other(_) => None,
        }
    }

    /// The primary handler as a [`SocketsHttpHandler`], replacing any other
    /// kind of handler with a new one.
    pub(crate) fn use_sockets_http_handler(&mut self) -> Result<&mut SocketsHttpHandler> {
        if let PrimaryHandler::Other(_) = self.primary_handler {
            self.primary_handler = PrimaryHandler::Sockets(Box::default());
        }
        match &mut self.primary_handler {
            PrimaryHandler::Sockets(handler) => Ok(handler),
            _ => Err(Exception::invalid_operation(format!(
                "The primary handler of the HttpClient '{}' is a SocketsHttpHandler service that is shared, so its \
                 settings can't be changed. Register the service as transient, or configure it where it is registered.",
                self.name
            ))),
        }
    }

    /// `Build()`: chains the additional handlers in front of the primary one.
    pub fn build(self) -> Arc<dyn HttpMessageHandler> {
        let primary = match self.primary_handler {
            PrimaryHandler::Sockets(handler) => Arc::new(*handler),
            PrimaryHandler::SharedSockets(handler) | PrimaryHandler::Other(handler) => handler,
        };
        HttpClientFactory::create_pipeline(primary, self.additional_handlers)
    }
}

impl fmt::Debug for HttpMessageHandlerBuilder<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpMessageHandlerBuilder")
            .field("name", &self.name)
            .field("additional_handlers", &self.additional_handlers.len())
            .finish_non_exhaustive()
    }
}

/// `IHttpMessageHandlerBuilderFilter`: configures the pipelines of every
/// client. Register one with `add_singleton`; the first one registered is
/// the outermost.
///
/// Call `next` to run the configuration of the client itself (and of later
/// filters): handlers added after it wrap, or go below, all the others.
/// The factory's own request logging is such a filter.
///
/// ```
/// use rustnet_extensions_dependency_injection::*;
/// use rustnet_extensions_http::*;
/// use rustnet_system::Result;
///
/// #[derive(Injectable)]
/// #[injectable(implements(dyn IHttpMessageHandlerBuilderFilter))]
/// struct NoAmbientProxy;
///
/// impl IHttpMessageHandlerBuilderFilter for NoAmbientProxy {
///     fn configure(
///         &self,
///         builder: &mut HttpMessageHandlerBuilder<'_>,
///         next: &dyn Fn(&mut HttpMessageHandlerBuilder<'_>) -> Result<()>,
///     ) -> Result<()> {
///         next(builder)?;
///         if let Some(handler) = builder.sockets_http_handler() {
///             handler.set_use_proxy(false);
///         }
///         Ok(())
///     }
/// }
///
/// let mut services = ServiceCollection::new();
/// services.add_http_client().add_singleton::<dyn IHttpMessageHandlerBuilderFilter, NoAmbientProxy>();
/// let provider = services.build_service_provider()?;
/// let client = provider.get_required_service::<dyn IHttpClientFactory>()?.create_client("any")?;
/// # drop(client);
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
pub trait IHttpMessageHandlerBuilderFilter: Send + Sync {
    /// `Configure(next)`
    fn configure(
        &self,
        builder: &mut HttpMessageHandlerBuilder<'_>,
        next: &dyn Fn(&mut HttpMessageHandlerBuilder<'_>) -> Result<()>,
    ) -> Result<()>;
}
