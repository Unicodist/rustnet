//! `IHttpClientBuilder` and `HttpClientBuilderExtensions`.

use std::marker::PhantomData;
use std::sync::Arc;
use std::{any::Any, fmt};

use rustnet_extensions_configuration_abstractions::{IConfiguration, IntoConfiguration};
use rustnet_extensions_dependency_injection_abstractions::{
    FromServiceProvider, IServiceProvider, Injectable, ServiceCast, ServiceCollection, ServiceDescriptor, ServiceKey,
    ServiceLifetime, ServiceProviderExt, ServiceType,
};
use rustnet_net_http::{DelegatingHandler, HttpClient, HttpMessageHandler, SocketsHttpHandler};
use rustnet_system::{Result, TimeSpan};

use crate::configuration::configure_handler;
use crate::logging::LoggerHandler;
use crate::setup::{ClientSetup, DefaultsSetup};
use crate::typed::{TypedClientBinding, create_typed_client};
use crate::{
    HttpClientFactoryOptions, HttpMessageHandlerBuilder, IHttpClientFactory, IHttpClientLogger,
    IHttpMessageHandlerFactory,
};

/// Marks an [`HttpClientBuilder`] for the clients of one name.
#[derive(Debug)]
pub struct NamedClient(());

/// Marks an [`HttpClientBuilder`] for the clients of every name, as passed
/// by [`configure_http_client_defaults`](crate::HttpClientFactoryServiceCollectionExtensions::configure_http_client_defaults).
#[derive(Debug)]
pub struct AllClients(());

/// `IHttpClientBuilder` with its `HttpClientBuilderExtensions`: configures
/// the clients of one name, or of all names. Returned by
/// [`add_http_client_named`](crate::HttpClientFactoryServiceCollectionExtensions::add_http_client_named)
/// and its relatives.
///
/// Calls add up, in order. An error in the configuration comes out of
/// [`IHttpClientFactory::create_client`].
///
/// ```
/// use rustnet_extensions_dependency_injection::*;
/// use rustnet_extensions_http::*;
/// use rustnet_net_http::{DecompressionMethods, DelegatingHandler, HttpFuture, HttpMessageHandler, HttpRequestMessage};
/// use rustnet_system::TimeSpan;
/// use rustnet_threading::CancellationToken;
///
/// #[derive(Injectable)]
/// struct ApiKeyHandler;
///
/// impl DelegatingHandler for ApiKeyHandler {
///     fn send_async<'a>(
///         &'a self,
///         mut request: HttpRequestMessage,
///         cancellation_token: CancellationToken,
///         inner_handler: &'a dyn HttpMessageHandler,
///     ) -> HttpFuture<'a> {
///         Box::pin(async move {
///             request.headers.add("X-Api-Key", "secret")?;
///             inner_handler.send_async(request, cancellation_token).await
///         })
///     }
/// }
///
/// let mut services = ServiceCollection::new();
/// services.add_transient::<ApiKeyHandler, ApiKeyHandler>();
/// services
///     .add_http_client_named("catalog")
///     .configure_http_client(|client| client.set_base_address(Some("https://catalog.example.com/".parse()?)))
///     .add_http_message_handler::<ApiKeyHandler>()
///     .use_sockets_http_handler(|handler| {
///         handler.set_automatic_decompression(DecompressionMethods::ALL);
///         handler.set_max_connections_per_server(20)
///     })
///     .set_handler_lifetime(TimeSpan::from_hms(0, 5, 0));
///
/// let provider = services.build_service_provider()?;
/// let client = provider.get_required_service::<dyn IHttpClientFactory>()?.create_client("catalog")?;
/// assert_eq!(client.base_address().unwrap().to_string(), "https://catalog.example.com/");
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
pub struct HttpClientBuilder<'a, Target = NamedClient> {
    services: &'a mut ServiceCollection,
    /// `None` for all clients.
    name: Option<String>,
    _target: PhantomData<fn() -> Target>,
}

impl<'a> HttpClientBuilder<'a, AllClients> {
    pub(crate) fn for_all(services: &'a mut ServiceCollection) -> Self {
        HttpClientBuilder { services, name: None, _target: PhantomData }
    }
}

impl<'a> HttpClientBuilder<'a, NamedClient> {
    pub(crate) fn for_name(services: &'a mut ServiceCollection, name: String) -> Self {
        HttpClientBuilder { services, name: Some(name), _target: PhantomData }
    }

    /// `Name`
    pub fn name(&self) -> &str {
        self.name.as_deref().unwrap_or_default()
    }

    /// `AddTypedClient<TClient>()`: registers `T` as a transient service
    /// whose `Arc<HttpClient>` field is a new client of this name. See
    /// [`add_http_client_typed`](crate::HttpClientFactoryServiceCollectionExtensions::add_http_client_typed).
    pub fn add_typed_client<T: Injectable>(self) -> Self {
        self.add_typed_client_as::<T, T>()
    }

    /// `AddTypedClient<TClient, TImplementation>()`: registers `TImpl` as
    /// the implementation of `TClient`.
    pub fn add_typed_client_as<TClient, TImpl>(self) -> Self
    where
        TClient: ?Sized + Send + Sync + 'static,
        TImpl: Injectable + ServiceCast<TClient>,
    {
        self.add_typed_client_factory::<TClient, _>(|client, services| {
            Ok(Arc::new(create_typed_client::<TImpl>(services, client)?).cast())
        })
    }

    /// `AddTypedClient<TClient>((client, services) => ...)`: registers the
    /// transient service `TClient`, made from a client of this name. The
    /// factory owns the client, so it can still configure it.
    ///
    /// ```
    /// use rustnet_extensions_dependency_injection::*;
    /// use rustnet_extensions_http::*;
    /// use rustnet_net_http::HttpClient;
    /// use std::sync::Arc;
    ///
    /// struct Weather { http: HttpClient }
    ///
    /// let mut services = ServiceCollection::new();
    /// services.add_http_client_named("weather").add_typed_client_factory(|mut http, _| {
    ///     http.default_request_headers().add("X-Units", "metric")?;
    ///     Ok(Arc::new(Weather { http }))
    /// });
    /// let provider = services.build_service_provider()?;
    /// let weather = provider.get_required_service::<Weather>()?;
    /// # let _ = &weather.http;
    /// # Ok::<(), rustnet_system::Exception>(())
    /// ```
    pub fn add_typed_client_factory<TClient, F>(self, factory: F) -> Self
    where
        TClient: ?Sized + Send + Sync + 'static,
        F: Fn(HttpClient, &dyn IServiceProvider) -> Result<Arc<TClient>> + Send + Sync + 'static,
    {
        self.bind_typed_client(false, factory)
    }

    pub(crate) fn bind_typed_client<TClient, F>(self, implicit_name: bool, factory: F) -> Self
    where
        TClient: ?Sized + Send + Sync + 'static,
        F: Fn(HttpClient, &dyn IServiceProvider) -> Result<Arc<TClient>> + Send + Sync + 'static,
    {
        let name = self.name().to_owned();
        self.services.add_singleton_instance(Arc::new(TypedClientBinding {
            name: name.clone(),
            client_type: ServiceType::of::<TClient>(),
            implicit_name,
        }));
        self.services.add_transient_factory::<TClient, _>(move |services| {
            let client = services.get_required_service::<dyn IHttpClientFactory>()?.create_client(&name)?;
            factory(client, services)
        });
        self
    }

    /// `AddAsKeyed()`: registers the client, and its handler pipeline as
    /// `dyn HttpMessageHandler`, as scoped services with its name as the key.
    ///
    /// ```
    /// use rustnet_extensions_dependency_injection::*;
    /// use rustnet_extensions_http::*;
    /// use rustnet_net_http::HttpClient;
    /// use std::sync::Arc;
    ///
    /// #[derive(Injectable)]
    /// struct Checkout {
    ///     #[inject(key = "payments")]
    ///     payments: Arc<HttpClient>,
    /// }
    ///
    /// let mut services = ServiceCollection::new();
    /// services.add_http_client_named("payments").add_as_keyed();
    /// services.add_scoped::<Checkout, Checkout>();
    /// let provider = services.build_service_provider()?;
    /// let checkout = provider.create_scope().get_required_service::<Checkout>()?;
    /// # let _ = &checkout.payments;
    /// # Ok::<(), rustnet_system::Exception>(())
    /// ```
    pub fn add_as_keyed(self) -> Self {
        self.add_as_keyed_with_lifetime(ServiceLifetime::Scoped)
    }

    /// `AddAsKeyed(lifetime)`. A singleton keeps its first handler pipeline
    /// for good, so it doesn't get the benefit of the handler lifetime.
    pub fn add_as_keyed_with_lifetime(self, lifetime: ServiceLifetime) -> Self {
        let this = self.remove_as_keyed();
        let key = || Some(ServiceKey::from(this.name().to_owned()));
        let name = this.name().to_owned();
        let client = ServiceDescriptor::from_factory::<HttpClient, _>(lifetime, key(), move |services, _| {
            Ok(Arc::new(services.get_required_service::<dyn IHttpClientFactory>()?.create_client(&name)?))
        });
        let name = this.name().to_owned();
        let handler =
            ServiceDescriptor::from_factory::<dyn HttpMessageHandler, _>(lifetime, key(), move |services, _| {
                services.get_required_service::<dyn IHttpMessageHandlerFactory>()?.create_handler(&name)
            });
        this.services.add(client).add(handler);
        this
    }

    /// `RemoveAsKeyed()`: undoes [`add_as_keyed`](Self::add_as_keyed).
    pub fn remove_as_keyed(self) -> Self {
        let name = self.name().to_owned();
        self.services.remove_all_keyed::<HttpClient>(name.clone()).remove_all_keyed::<dyn HttpMessageHandler>(name);
        self
    }
}

impl<Target> HttpClientBuilder<'_, Target> {
    /// `Services`
    pub fn services(&mut self) -> &mut ServiceCollection {
        self.services
    }

    fn setup(self, action: impl Fn(&mut HttpClientFactoryOptions) -> Result<()> + Send + Sync + 'static) -> Self {
        match &self.name {
            Some(name) => ClientSetup::register(self.services, name.clone(), action),
            None => DefaultsSetup::register(self.services, action),
        }
        self
    }

    /// `ConfigureHttpClient(client => ...)`: configures each new client.
    pub fn configure_http_client(
        self,
        configure: impl Fn(&mut HttpClient) -> Result<()> + Send + Sync + 'static,
    ) -> Self {
        let configure = Arc::new(configure);
        self.setup(move |options| {
            let configure = configure.clone();
            options.http_client_actions.push(Arc::new(move |_, client| configure(client)));
            Ok(())
        })
    }

    /// `ConfigureHttpClient((services, client) => ...)`: configures each new
    /// client with services. `D` is `Arc<S>`, `Option<Arc<S>>`,
    /// `Vec<Arc<S>>` or a tuple of those, resolved in a scope of its own.
    ///
    /// ```
    /// use rustnet_extensions_dependency_injection::*;
    /// use rustnet_extensions_http::*;
    /// use rustnet_extensions_options::*;
    /// use std::sync::Arc;
    ///
    /// #[derive(Default)]
    /// struct ApiOptions { url: String }
    ///
    /// let mut services = ServiceCollection::new();
    /// services.configure::<ApiOptions>(|o| o.url = "https://api.example.com/".into());
    /// services.add_http_client_named("api").configure_http_client_with_services(
    ///     |client, api: &Arc<dyn IOptionsMonitor<ApiOptions>>| {
    ///         client.set_base_address(Some(api.current_value()?.url.parse()?))
    ///     },
    /// );
    /// let provider = services.build_service_provider()?;
    /// let client = provider.get_required_service::<dyn IHttpClientFactory>()?.create_client("api")?;
    /// assert_eq!(client.base_address().unwrap().to_string(), "https://api.example.com/");
    /// # Ok::<(), rustnet_system::Exception>(())
    /// ```
    pub fn configure_http_client_with_services<D, F>(self, configure: F) -> Self
    where
        D: FromServiceProvider,
        F: Fn(&mut HttpClient, &D) -> Result<()> + Send + Sync + 'static,
    {
        let configure = Arc::new(configure);
        self.setup(move |options| {
            let configure = configure.clone();
            options
                .http_client_actions
                .push(Arc::new(move |services, client| configure(client, &D::from_service_provider(services)?)));
            Ok(())
        })
    }

    /// `ConfigureHttpMessageHandlerBuilder(builder => ...)`: full access to
    /// the pipeline while it is built.
    pub fn configure_http_message_handler_builder(
        self,
        configure: impl Fn(&mut HttpMessageHandlerBuilder<'_>) -> Result<()> + Send + Sync + 'static,
    ) -> Self {
        let configure = Arc::new(configure);
        self.setup(move |options| {
            options.http_message_handler_builder_actions.push(configure.clone());
            Ok(())
        })
    }

    /// `AddHttpMessageHandler<THandler>()`: adds a handler, which is a
    /// registered service, to the end of the additional handlers. The
    /// handlers added first see a request first.
    ///
    /// The service is resolved in the scope of the pipeline, not in the
    /// scope of the request that uses the client. Register it as transient.
    pub fn add_http_message_handler<H: DelegatingHandler>(self) -> Self {
        self.configure_http_message_handler_builder(|builder| {
            let handler = builder.services().get_required_service::<H>()?;
            builder.additional_handlers.push(handler);
            Ok(())
        })
    }

    /// `AddHttpMessageHandler(services => ...)`: adds a handler made by
    /// `factory`.
    pub fn add_http_message_handler_factory<H, F>(self, factory: F) -> Self
    where
        H: DelegatingHandler,
        F: Fn(&dyn IServiceProvider) -> Result<H> + Send + Sync + 'static,
    {
        self.configure_http_message_handler_builder(move |builder| {
            let handler = factory(builder.services())?;
            builder.additional_handlers.push(Arc::new(handler));
            Ok(())
        })
    }

    /// `ConfigureAdditionalHttpMessageHandlers((handlers, services) => ...)`:
    /// edits the list of additional handlers.
    pub fn configure_additional_http_message_handlers(
        self,
        configure: impl Fn(&mut Vec<Arc<dyn DelegatingHandler>>, &dyn IServiceProvider) -> Result<()>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        self.configure_http_message_handler_builder(move |builder| {
            let services = builder.services();
            configure(&mut builder.additional_handlers, services)
        })
    }

    /// `ConfigurePrimaryHttpMessageHandler<THandler>()`: sends requests with
    /// a handler that is a registered service.
    pub fn configure_primary_http_message_handler<H: HttpMessageHandler>(self) -> Self {
        self.configure_http_message_handler_builder(|builder| {
            let handler = builder.services().get_required_service::<H>()?;
            builder.set_primary_handler_service(handler);
            Ok(())
        })
    }

    /// `ConfigurePrimaryHttpMessageHandler(services => ...)`: sends requests
    /// with a handler made by `factory`, such as a test double.
    pub fn configure_primary_http_message_handler_factory<H, F>(self, factory: F) -> Self
    where
        H: HttpMessageHandler,
        F: Fn(&dyn IServiceProvider) -> Result<H> + Send + Sync + 'static,
    {
        self.configure_http_message_handler_builder(move |builder| {
            let handler = factory(builder.services())?;
            builder.set_primary_handler(handler);
            Ok(())
        })
    }

    /// `UseSocketsHttpHandler((handler, services) => ...)`: changes the
    /// settings of the primary handler. Settings made earlier stay, unless
    /// the primary handler was another kind of handler, which this replaces.
    /// A `SocketsHttpHandler` that is a singleton or scoped service can't be
    /// changed: creating the client fails.
    pub fn use_sockets_http_handler(
        self,
        configure: impl Fn(&mut SocketsHttpHandler) -> Result<()> + Send + Sync + 'static,
    ) -> Self {
        self.configure_http_message_handler_builder(move |builder| configure(builder.use_sockets_http_handler()?))
    }

    /// [`use_sockets_http_handler`](Self::use_sockets_http_handler) with
    /// services: see
    /// [`configure_http_client_with_services`](Self::configure_http_client_with_services).
    pub fn use_sockets_http_handler_with_services<D, F>(self, configure: F) -> Self
    where
        D: FromServiceProvider,
        F: Fn(&mut SocketsHttpHandler, &D) -> Result<()> + Send + Sync + 'static,
    {
        self.configure_http_message_handler_builder(move |builder| {
            let services = D::from_service_provider(builder.services())?;
            configure(builder.use_sockets_http_handler()?, &services)
        })
    }

    /// `UseSocketsHttpHandler(builder => builder.Configure(configuration))`:
    /// takes the settings of the primary handler from configuration. Keys
    /// are the .NET property names: `AllowAutoRedirect`,
    /// `AutomaticDecompression` (`"GZip, Brotli"`), `ConnectTimeout`
    /// (`"00:00:10"`), `MaxAutomaticRedirections`, `MaxConnectionsPerServer`,
    /// `MaxResponseHeadersLength`, `PooledConnectionIdleTimeout`,
    /// `PooledConnectionLifetime`, `UseCookies` and `UseProxy`. Others are
    /// ignored. They are read again for each new pipeline.
    ///
    /// ```
    /// use rustnet_extensions_configuration::*;
    /// use rustnet_extensions_dependency_injection::*;
    /// use rustnet_extensions_http::*;
    ///
    /// let config = ConfigurationBuilder::new()
    ///     .add_in_memory_collection([("Http:MaxConnectionsPerServer", "20"), ("Http:ConnectTimeout", "00:00:05")])
    ///     .build()?;
    /// let mut services = ServiceCollection::new();
    /// services.add_http_client_named("api").use_sockets_http_handler_from(config.get_section("Http"));
    /// # let provider = services.build_service_provider()?;
    /// # provider.get_required_service::<dyn IHttpClientFactory>()?.create_client("api")?;
    /// # Ok::<(), rustnet_system::Exception>(())
    /// ```
    pub fn use_sockets_http_handler_from(self, configuration: impl IntoConfiguration) -> Self {
        let configuration: Arc<dyn IConfiguration> = configuration.into_configuration();
        self.use_sockets_http_handler(move |handler| configure_handler(handler, &*configuration))
    }

    /// `SetHandlerLifetime(lifetime)`: how long a handler pipeline is given
    /// to new clients, two minutes by default. At least one second, or
    /// [`Timeout::INFINITE_TIME_SPAN`](rustnet_threading::Timeout::INFINITE_TIME_SPAN).
    ///
    /// Clients that already exist keep their pipeline, which goes away with
    /// the last of them.
    pub fn set_handler_lifetime(self, lifetime: impl Into<TimeSpan>) -> Self {
        let lifetime = lifetime.into();
        self.setup(move |options| options.set_handler_lifetime(lifetime))
    }

    /// `RedactLoggedHeaders(names)`: logs `*` for the values of these
    /// headers, and the values of all others. Every value is redacted by
    /// default.
    pub fn redact_logged_headers<S: Into<String>>(self, names: impl IntoIterator<Item = S>) -> Self {
        let names: Vec<String> = names.into_iter().map(Into::into).collect();
        self.redact_logged_headers_when(move |header| names.iter().any(|name| name.eq_ignore_ascii_case(header)))
    }

    /// `RedactLoggedHeaders(shouldRedactHeaderValue)`: logs `*` for the
    /// values of the headers that `should_redact` picks by name.
    pub fn redact_logged_headers_when(self, should_redact: impl Fn(&str) -> bool + Send + Sync + 'static) -> Self {
        let should_redact = Arc::new(should_redact);
        self.setup(move |options| {
            options.should_redact_header_value = should_redact.clone();
            Ok(())
        })
    }

    /// `AddLogger<TLogger>()`: also logs requests with a registered service.
    /// It sees what is sent: it comes after all additional handlers.
    pub fn add_logger<L: IHttpClientLogger>(self) -> Self {
        self.add_logger_factory(false, |services| services.get_required_service::<L>())
    }

    /// `AddLogger(services => ..., wrapHandlersPipeline)`: also logs requests
    /// with a logger made by `factory`. With `wrap_handlers_pipeline` it
    /// comes before the additional handlers instead of after them, so it logs
    /// once for a request that a handler retries.
    pub fn add_logger_factory<L, F>(self, wrap_handlers_pipeline: bool, factory: F) -> Self
    where
        L: IHttpClientLogger,
        F: Fn(&dyn IServiceProvider) -> Result<L> + Send + Sync + 'static,
    {
        let action = Arc::new(move |builder: &mut HttpMessageHandlerBuilder<'_>| {
            let handler = Arc::new(LoggerHandler(factory(builder.services())?));
            let index = if wrap_handlers_pipeline { 0 } else { builder.additional_handlers.len() };
            builder.additional_handlers.insert(index, handler);
            Ok(())
        });
        self.setup(move |options| {
            options.logging_builder_actions.push(action.clone());
            Ok(())
        })
    }

    /// `RemoveAllLoggers()`: removes the default logging, and the loggers
    /// added so far.
    pub fn remove_all_loggers(self) -> Self {
        self.setup(|options| {
            options.logging_builder_actions.clear();
            options.suppress_default_logging = true;
            Ok(())
        })
    }

    /// `AddDefaultLogger()`: brings back the default logging after
    /// [`remove_all_loggers`](Self::remove_all_loggers).
    pub fn add_default_logger(self) -> Self {
        self.setup(|options| {
            options.suppress_default_logging = false;
            Ok(())
        })
    }
}

impl<Target: Any> fmt::Debug for HttpClientBuilder<'_, Target> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpClientBuilder").field("name", &self.name).finish_non_exhaustive()
    }
}
