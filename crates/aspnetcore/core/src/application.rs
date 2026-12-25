//! `WebApplication`

use crate::web_host_service::Pipeline;
use crate::{WebApplicationBuilder, WebApplicationOptions};
use parking_lot::Mutex;
use rustnet_aspnetcore_authentication::{AuthAppBuilderExtensions, AuthenticationAdded, AuthenticationSchemeProvider};
use rustnet_aspnetcore_authorization::{
    AuthorizationAdded, AuthorizationAppBuilderExtensions, IAuthorizationPolicyProvider,
};
use rustnet_aspnetcore_cors::CorsAdded;
use rustnet_aspnetcore_diagnostics::DeveloperExceptionPageExtensions;
use rustnet_aspnetcore_http::{ApplicationBuilder, IApplicationBuilder, RequestDelegate};
use rustnet_aspnetcore_routing::{
    EndpointDataSource, EndpointRoutes, EndpointRoutingApplicationBuilderExtensions, IEndpointRouteBuilder,
    RoutingAdded,
};
use rustnet_aspnetcore_static_files::IWebHostEnvironment;
use rustnet_extensions_hosting::{
    Host, HostEnvironmentEnvExtensions, HostingAbstractionsHostExtensions, HostingFuture, IConfiguration, IHost,
    IHostApplicationLifetime, ILogger, IServiceProvider, ServiceProvider, ServiceProviderExt,
};
use rustnet_extensions_logging_abstractions::log_warning;
use rustnet_system::Result;
use rustnet_threading::{CancellationToken, Task};
use std::fmt;
use std::sync::Arc;

/// `WebApplication`: an application's request pipeline, endpoints and host.
///
/// Middleware ([`IApplicationBuilder`]) and endpoints
/// ([`IEndpointRouteBuilder`]) are added through a shared reference:
///
/// ```no_run
/// use rustnet_aspnetcore::*;
///
/// let app = WebApplication::create()?;
/// app.use_(|context, next| async move {
///     context.response().headers().set("X-Powered-By", "rustnet")?;
///     next.invoke(context).await
/// });
/// app.map_get("/", || "Hello World!");
/// app.run()?;
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
///
/// Routing runs before the middleware and endpoints run after it, unless
/// `use_routing` is called to place it. After routing come authentication and
/// authorization, if `add_authentication` and `add_authorization` were called
/// on the services. An application that calls `use_routing` must also call
/// `use_authentication` and `use_authorization` after it, and so must one that
/// calls `use_cors`. In the Development environment, the developer exception
/// page comes first. Dropping the application is its `Dispose`.
pub struct WebApplication {
    // Dropped before the host: the pipeline holds services.
    pipeline: Arc<Pipeline>,
    builder: ApplicationBuilder,
    routes: EndpointRoutes,
    configuration: Arc<dyn IConfiguration>,
    environment: Arc<dyn IWebHostEnvironment>,
    lifetime: Arc<dyn IHostApplicationLifetime>,
    logger: Arc<dyn ILogger>,
    host: Host,
}

/// Everything a [`WebApplication`] is made of.
pub(crate) struct Parts {
    pub pipeline: Arc<Pipeline>,
    pub configuration: Arc<dyn IConfiguration>,
    pub environment: Arc<dyn IWebHostEnvironment>,
    pub lifetime: Arc<dyn IHostApplicationLifetime>,
    pub logger: Arc<dyn ILogger>,
    pub host: Host,
}

impl WebApplication {
    pub(crate) fn new(parts: Parts) -> Self {
        let Parts { pipeline, configuration, environment, lifetime, logger, host } = parts;
        let source = Arc::new(EndpointDataSource::new());
        let builder = ApplicationBuilder::new();
        builder.set_property(source.clone());
        let routes = EndpointRoutes::new(source);
        Self { pipeline, builder, routes, configuration, environment, lifetime, logger, host }
    }

    /// `WebApplication.CreateBuilder()`: a builder with the defaults.
    pub fn create_builder() -> WebApplicationBuilder {
        Self::create_builder_with_options(WebApplicationOptions::default())
    }

    /// `WebApplication.CreateBuilder(args)`: also reads configuration from
    /// the command line (pass `std::env::args().skip(1)`).
    pub fn create_builder_with_args<I>(args: I) -> WebApplicationBuilder
    where
        I: IntoIterator,
        I::Item: Into<String>,
    {
        Self::create_builder_with_options(WebApplicationOptions {
            args: args.into_iter().map(Into::into).collect(),
            ..Default::default()
        })
    }

    /// `WebApplication.CreateBuilder(options)`
    pub fn create_builder_with_options(options: WebApplicationOptions) -> WebApplicationBuilder {
        WebApplicationBuilder::new(options)
    }

    /// `WebApplication.Create()`: an application with the defaults.
    pub fn create() -> Result<Self> {
        Self::create_builder().build()
    }

    /// `WebApplication.Create(args)`
    pub fn create_with_args<I>(args: I) -> Result<Self>
    where
        I: IntoIterator,
        I::Item: Into<String>,
    {
        Self::create_builder_with_args(args).build()
    }

    /// `Services`: the application's services.
    pub fn services(&self) -> &ServiceProvider {
        self.host.services()
    }

    /// `Configuration`
    pub fn configuration(&self) -> &Arc<dyn IConfiguration> {
        &self.configuration
    }

    /// `Environment`: such as whether this is Development, and where the
    /// web root is.
    pub fn environment(&self) -> &Arc<dyn IWebHostEnvironment> {
        &self.environment
    }

    /// `Lifetime`: when the application starts and stops.
    pub fn lifetime(&self) -> &Arc<dyn IHostApplicationLifetime> {
        &self.lifetime
    }

    /// `Logger`: the default logger, named after the application.
    pub fn logger(&self) -> &Arc<dyn ILogger> {
        &self.logger
    }

    /// `Urls`: where to listen. Once the application has started, where it
    /// does listen.
    pub fn urls(&self) -> &ServerAddresses {
        &self.pipeline.urls
    }

    /// `StartAsync()`: starts the application, and completes once it
    /// accepts requests.
    pub fn start_async(&self) -> HostingFuture<'static> {
        self.start_async_with_token(CancellationToken::none())
    }

    /// `StartAsync(cancellationToken)`
    pub fn start_async_with_token(&self, cancellation_token: CancellationToken) -> HostingFuture<'static> {
        if let Err(error) = self.build_pipeline() {
            return Box::pin(std::future::ready(Err(error)));
        }
        IHost::start_async(&self.host, cancellation_token)
    }

    /// `StopAsync()`: stops accepting requests, waits for those in progress
    /// and stops the application.
    pub fn stop_async(&self) -> HostingFuture<'static> {
        self.stop_async_with_token(CancellationToken::none())
    }

    /// `StopAsync(cancellationToken)`: canceling the token aborts the
    /// requests in progress.
    pub fn stop_async_with_token(&self, cancellation_token: CancellationToken) -> HostingFuture<'static> {
        IHost::stop_async(&self.host, cancellation_token)
    }

    /// `RunAsync()`: runs the application until it is asked to shut down
    /// (Ctrl+C, SIGTERM or `lifetime().stop_application()`).
    pub fn run_async(self) -> HostingFuture<'static> {
        HostingAbstractionsHostExtensions::run_async(self)
    }

    /// `RunAsync(url)`: listens on `url` instead of the configured ones.
    pub fn run_async_with_url(self, url: impl Into<String>) -> HostingFuture<'static> {
        self.listen_only_on(url.into());
        self.run_async()
    }

    /// `Run()`: runs the application and blocks until it has shut down. For
    /// a synchronous `main`; use [`run_async`](Self::run_async) in async code.
    pub fn run(self) -> Result<()> {
        Task::run(self.run_async()).result()
    }

    /// `Run(url)`: listens on `url` instead of the configured ones.
    pub fn run_with_url(self, url: impl Into<String>) -> Result<()> {
        self.listen_only_on(url.into());
        self.run()
    }

    fn listen_only_on(&self, url: String) {
        self.pipeline.urls.set(vec![url]);
    }

    /// `WebApplicationBuilder.ConfigureApplication`: puts routing before the
    /// application's middleware and its endpoints after it.
    fn build_pipeline(&self) -> Result<()> {
        // Building uses up the middleware, so a failure is final: starting
        // again must not run the application without it.
        let mut delegate = self.pipeline.delegate.lock();
        delegate.get_or_insert_with(|| self.build_delegate()).as_ref().map(|_| ()).map_err(Clone::clone)
    }

    fn build_delegate(&self) -> Result<RequestDelegate> {
        let services: &dyn IServiceProvider = self.services();
        let outer = self.builder.branch();
        if self.environment.is_development() {
            outer.use_developer_exception_page();
        }
        if self.routes.data_source().count() == 0 {
            self.use_auth(&outer, services)?;
            let inner = self.builder.build(services)?;
            return outer.build_with(services, inner);
        }
        if self.builder.property::<RoutingAdded>().is_none() {
            outer.use_routing();
        }
        self.use_auth(&outer, services)?;
        // The builder's own components, between routing and endpoints.
        let end = ApplicationBuilder::new();
        end.use_endpoints();
        let inner = self.builder.build_with(services, end.build(services)?)?;
        outer.build_with(services, inner)
    }

    /// Adds authentication and authorization to `outer` if the application
    /// has their services and doesn't place them itself.
    fn use_auth(&self, outer: &ApplicationBuilder, services: &dyn IServiceProvider) -> Result<()> {
        let authorize = self.builder.property::<AuthorizationAdded>().is_none()
            && services.get_service::<dyn IAuthorizationPolicyProvider>()?.is_some();
        // Authorization needs to know the user, so authentication also goes
        // before one added here; a second one costs nothing.
        if services.get_service::<AuthenticationSchemeProvider>()?.is_some()
            && (authorize || self.builder.property::<AuthenticationAdded>().is_none())
        {
            outer.use_authentication();
        }
        if authorize && self.builder.property::<CorsAdded>().is_some() {
            log_warning!(
                self.logger,
                "'use_cors()' runs after the authorization that the application adds by itself. For endpoints that \
                 require authorization, preflight requests are refused, and 401 and 403 responses have no CORS \
                 headers. Call 'use_authentication()' and 'use_authorization()' after 'use_cors()'."
            );
        }
        if authorize {
            outer.use_authorization();
        }
        Ok(())
    }
}

impl IHost for WebApplication {
    fn services(&self) -> &dyn IServiceProvider {
        self.host.services()
    }

    fn start_async(&self, cancellation_token: CancellationToken) -> HostingFuture<'static> {
        self.start_async_with_token(cancellation_token)
    }

    fn stop_async(&self, cancellation_token: CancellationToken) -> HostingFuture<'static> {
        self.stop_async_with_token(cancellation_token)
    }
}

impl IApplicationBuilder for WebApplication {
    fn application_builder(&self) -> &ApplicationBuilder {
        &self.builder
    }
}

impl IEndpointRouteBuilder for WebApplication {
    fn routes(&self) -> &EndpointRoutes {
        &self.routes
    }
}

impl Drop for WebApplication {
    fn drop(&mut self) {
        // The host's services hold the pipeline, which holds services.
        self.pipeline.delegate.lock().take();
    }
}

impl fmt::Debug for WebApplication {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WebApplication")
            .field("environment", &self.environment.environment_name())
            .field("urls", &self.urls().to_vec())
            .field("endpoints", &self.routes.data_source().count())
            .finish()
    }
}

/// `app.Urls`: the addresses a server listens on, such as
/// `http://localhost:5000`.
#[derive(Debug, Default)]
pub struct ServerAddresses(Mutex<Vec<String>>);

impl ServerAddresses {
    /// `Add(url)`
    pub fn add(&self, url: impl Into<String>) {
        self.0.lock().push(url.into());
    }

    /// `Clear()`
    pub fn clear(&self) {
        self.0.lock().clear();
    }

    /// `Count`
    pub fn count(&self) -> usize {
        self.0.lock().len()
    }

    /// `ToList()`
    pub fn to_vec(&self) -> Vec<String> {
        self.0.lock().clone()
    }

    pub(crate) fn set(&self, urls: Vec<String>) {
        *self.0.lock() = urls;
    }
}
