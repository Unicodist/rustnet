//! `HttpClientFactoryServiceCollectionExtensions`.

use std::sync::Arc;

use rustnet_extensions_dependency_injection_abstractions::{
    Injectable, ServiceCast, ServiceCollection, ServiceDescriptor, ServiceProviderExt,
};
use rustnet_extensions_logging::LoggingServiceCollectionExtensions;
use rustnet_extensions_options::OptionsServiceCollectionExtensions;
use rustnet_net_http::HttpClient;
use rustnet_system::Result;

use crate::builder::{AllClients, HttpClientBuilder};
use crate::factory::DefaultHttpClientFactory;
use crate::logging::LoggingFilter;
use crate::setup::register_defaults;
use crate::typed::{create_typed_client, display_name};
use crate::{
    HttpClientFactoryOptions, IHttpClientFactory, IHttpMessageHandlerBuilderFilter, IHttpMessageHandlerFactory,
};

/// `HttpClientFactoryServiceCollectionExtensions`: registers
/// [`IHttpClientFactory`] and its clients. Bring the trait into scope to get
/// the methods.
pub trait HttpClientFactoryServiceCollectionExtensions {
    /// `AddHttpClient()`: registers [`IHttpClientFactory`],
    /// [`IHttpMessageHandlerFactory`], logging, and `HttpClient` itself as a
    /// transient service: a client with the default configuration. The other
    /// methods call it too.
    fn add_http_client(&mut self) -> &mut Self;

    /// `AddHttpClient(name)`: configures the clients made by
    /// `factory.create_client(name)`.
    fn add_http_client_named(&mut self, name: impl Into<String>) -> HttpClientBuilder<'_>;

    /// `AddHttpClient(name, client => ...)`
    ///
    /// ```
    /// use rustnet_extensions_dependency_injection::*;
    /// use rustnet_extensions_http::*;
    ///
    /// let mut services = ServiceCollection::new();
    /// services.add_http_client_named_with("github", |client| {
    ///     client.set_base_address(Some("https://api.github.com/".parse()?))?;
    ///     client.default_request_headers().add("User-Agent", "rustnet")
    /// });
    /// let provider = services.build_service_provider()?;
    /// let factory = provider.get_required_service::<dyn IHttpClientFactory>()?;
    /// let client = factory.create_client("github")?;
    /// assert_eq!(client.base_address().unwrap().to_string(), "https://api.github.com/");
    /// # Ok::<(), rustnet_system::Exception>(())
    /// ```
    fn add_http_client_named_with(
        &mut self,
        name: impl Into<String>,
        configure: impl Fn(&mut HttpClient) -> Result<()> + Send + Sync + 'static,
    ) -> HttpClientBuilder<'_> {
        self.add_http_client_named(name).configure_http_client(configure)
    }

    /// `AddHttpClient<TClient>()`: registers `T` as a transient service that
    /// gets a client of its own in its `Arc<HttpClient>` field. The name of
    /// the client is the type's, without modules.
    ///
    /// ```
    /// use rustnet_extensions_dependency_injection::*;
    /// use rustnet_extensions_http::*;
    /// use rustnet_net_http::HttpClient;
    /// use std::sync::Arc;
    ///
    /// #[derive(Injectable)]
    /// struct GitHubClient {
    ///     http: Arc<HttpClient>,
    /// }
    ///
    /// impl GitHubClient {
    ///     async fn readme(&self, repository: &str) -> rustnet_system::Result<String> {
    ///         self.http.get_string_async(format!("repos/{repository}/readme").as_str()).await
    ///     }
    /// }
    ///
    /// let mut services = ServiceCollection::new();
    /// services
    ///     .add_http_client_typed::<GitHubClient>()
    ///     .configure_http_client(|client| client.set_base_address(Some("https://api.github.com/".parse()?)));
    /// let provider = services.build_service_provider()?;
    /// let github = provider.get_required_service::<GitHubClient>()?;
    /// # let _ = github.readme("Unicodist/rustnet");
    /// # Ok::<(), rustnet_system::Exception>(())
    /// ```
    fn add_http_client_typed<T: Injectable>(&mut self) -> HttpClientBuilder<'_>;

    /// `AddHttpClient<TClient>(client => ...)`
    fn add_http_client_typed_with<T: Injectable>(
        &mut self,
        configure: impl Fn(&mut HttpClient) -> Result<()> + Send + Sync + 'static,
    ) -> HttpClientBuilder<'_> {
        self.add_http_client_typed::<T>().configure_http_client(configure)
    }

    /// `AddHttpClient<TClient>(name)`: a typed client with a name of your
    /// choice, for types that share their name or their configuration.
    fn add_http_client_typed_named<T: Injectable>(&mut self, name: impl Into<String>) -> HttpClientBuilder<'_> {
        self.add_http_client_named(name).add_typed_client::<T>()
    }

    /// `AddHttpClient<TClient, TImplementation>()`: a typed client behind an
    /// interface: `add_http_client_typed_as::<dyn IGitHubClient, GitHubClient>()`.
    /// The name of the client is that of `TClient`.
    fn add_http_client_typed_as<TClient, TImpl>(&mut self) -> HttpClientBuilder<'_>
    where
        TClient: ?Sized + Send + Sync + 'static,
        TImpl: Injectable + ServiceCast<TClient>;

    /// `AddHttpClient<TClient, TImplementation>(name)`
    fn add_http_client_typed_as_named<TClient, TImpl>(&mut self, name: impl Into<String>) -> HttpClientBuilder<'_>
    where
        TClient: ?Sized + Send + Sync + 'static,
        TImpl: Injectable + ServiceCast<TClient>,
    {
        self.add_http_client_named(name).add_typed_client_as::<TClient, TImpl>()
    }

    /// `ConfigureHttpClientDefaults(builder => ...)`: configures the clients
    /// of every name. This runs before the configuration of the names, also
    /// when it is registered after them.
    ///
    /// ```
    /// use rustnet_extensions_dependency_injection::*;
    /// use rustnet_extensions_http::*;
    /// use rustnet_system::TimeSpan;
    ///
    /// let mut services = ServiceCollection::new();
    /// services.configure_http_client_defaults(|http| {
    ///     http.configure_http_client(|client| client.set_timeout(TimeSpan::from_hms(0, 0, 10)))
    ///         .use_sockets_http_handler(|handler| handler.set_max_connections_per_server(50))
    /// });
    /// let provider = services.build_service_provider()?;
    /// let client = provider.get_required_service::<dyn IHttpClientFactory>()?.create_client("any")?;
    /// assert_eq!(client.timeout(), TimeSpan::from_hms(0, 0, 10));
    /// # Ok::<(), rustnet_system::Exception>(())
    /// ```
    fn configure_http_client_defaults(
        &mut self,
        configure: impl for<'b> FnOnce(HttpClientBuilder<'b, AllClients>) -> HttpClientBuilder<'b, AllClients>,
    ) -> &mut Self;
}

impl HttpClientFactoryServiceCollectionExtensions for ServiceCollection {
    fn add_http_client(&mut self) -> &mut Self {
        if self.contains::<DefaultHttpClientFactory>() {
            return self;
        }
        self.add_logging_defaults();
        self.add_options::<HttpClientFactoryOptions>();
        register_defaults(self);
        self.try_add_singleton_factory::<DefaultHttpClientFactory, _>(|services| {
            Ok(Arc::new(DefaultHttpClientFactory::from_services(services)?))
        });
        self.try_add_singleton_factory::<dyn IHttpClientFactory, _>(|services| {
            Ok(services.get_required_service::<DefaultHttpClientFactory>()?)
        });
        self.try_add_singleton_factory::<dyn IHttpMessageHandlerFactory, _>(|services| {
            Ok(services.get_required_service::<DefaultHttpClientFactory>()?)
        });
        self.add(ServiceDescriptor::singleton::<dyn IHttpMessageHandlerBuilderFilter, LoggingFilter>());
        self.try_add_transient_factory::<HttpClient, _>(|services| {
            Ok(Arc::new(services.get_required_service::<dyn IHttpClientFactory>()?.create_client("")?))
        })
    }

    fn add_http_client_named(&mut self, name: impl Into<String>) -> HttpClientBuilder<'_> {
        self.add_http_client();
        HttpClientBuilder::for_name(self, name.into())
    }

    fn add_http_client_typed<T: Injectable>(&mut self) -> HttpClientBuilder<'_> {
        self.add_http_client_typed_as::<T, T>()
    }

    fn add_http_client_typed_as<TClient, TImpl>(&mut self) -> HttpClientBuilder<'_>
    where
        TClient: ?Sized + Send + Sync + 'static,
        TImpl: Injectable + ServiceCast<TClient>,
    {
        self.add_http_client_named(display_name::<TClient>())
            .bind_typed_client::<TClient, _>(true, |client, services| {
                Ok(Arc::new(create_typed_client::<TImpl>(services, client)?).cast())
            })
    }

    fn configure_http_client_defaults(
        &mut self,
        configure: impl for<'b> FnOnce(HttpClientBuilder<'b, AllClients>) -> HttpClientBuilder<'b, AllClients>,
    ) -> &mut Self {
        self.add_http_client();
        configure(HttpClientBuilder::for_all(self));
        self
    }
}
