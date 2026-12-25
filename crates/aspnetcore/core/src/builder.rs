//! `WebApplicationBuilder`

use crate::WebApplication;
use crate::application::Parts;
use crate::environment::{WEB_ROOT_KEY, WebHostEnvironment, WebRoot};
use crate::host_factory;
use crate::web_host_service::{GenericWebHostService, Pipeline};
use rustnet_aspnetcore_authentication::{AuthenticationBuilder, AuthenticationServiceCollectionExtensions};
use rustnet_aspnetcore_http::IServer;
use rustnet_aspnetcore_routing::RouteHandlerOptions;
use rustnet_aspnetcore_server_kestrel::{KestrelServer, KestrelServerOptions};
use rustnet_aspnetcore_static_files::IWebHostEnvironment;
use rustnet_extensions_hosting::{
    ConfigurationManager, EnvironmentVariablesExtensions, HostApplicationBuilder, HostApplicationBuilderSettings,
    HostEnvironmentEnvExtensions, IConfiguration, IHostEnvironment, ILoggerFactory, LoggingBuilder,
    MemoryConfigurationBuilderExtensions, OptionsServiceCollectionExtensions, ServiceCollection,
    ServiceCollectionHostedServiceExtensions, ServiceProviderExt,
};
use rustnet_system::Result;
use std::fmt;
use std::ops::{Deref, DerefMut};
use std::path::PathBuf;
use std::sync::Arc;

/// `WebApplicationOptions`: settings for
/// [`WebApplication::create_builder_with_options`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WebApplicationOptions {
    /// `Args`: the command line arguments, without the program name.
    pub args: Vec<String>,
    /// `EnvironmentName`: overrides every configuration source.
    pub environment_name: Option<String>,
    /// `ApplicationName`: overrides every configuration source.
    pub application_name: Option<String>,
    /// `ContentRootPath`: where `appsettings.json` is. Defaults to the
    /// current directory.
    pub content_root_path: Option<PathBuf>,
    /// `WebRootPath`: where the public files are, relative to the content
    /// root. Overrides the `webroot` setting. Defaults to `wwwroot`.
    pub web_root_path: Option<PathBuf>,
}

/// `WebApplicationBuilder`: builds a [`WebApplication`].
///
/// It dereferences to the [`HostApplicationBuilder`] it extends, for
/// `builder.services`, `builder.configuration`, `builder.environment` and
/// `builder.logging()`. The defaults are that builder's, plus configuration
/// from `ASPNETCORE_` environment variables (below the `DOTNET_` ones), the
/// web root and the Kestrel server, which reads the `Kestrel` section.
///
/// ```
/// use rustnet_aspnetcore::*;
///
/// let mut builder = WebApplication::create_builder();
/// builder.logging().clear_providers();
/// builder.web_host().configure_kestrel(|options| {
///     options.add_server_header = false;
///     options.limits.max_request_body_size = Some(1024 * 1024);
/// });
/// let app = builder.build()?;
/// app.map_get("/", || "Hello World!");
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
pub struct WebApplicationBuilder {
    host: HostApplicationBuilder,
}

impl WebApplicationBuilder {
    pub(crate) fn new(options: WebApplicationOptions) -> Self {
        let WebApplicationOptions { args, environment_name, application_name, content_root_path, web_root_path } =
            options;
        let args = host_factory::arguments(args);
        let mut configuration = ConfigurationManager::new();
        configuration.add_environment_variables_with_prefix("ASPNETCORE_");
        let mut host = HostApplicationBuilder::with_settings(HostApplicationBuilderSettings {
            args,
            environment_name,
            application_name,
            content_root_path,
            configuration: Some(configuration),
            ..Default::default()
        });
        if let Some(path) = web_root_path {
            host.configuration.add_in_memory_collection([(WEB_ROOT_KEY, path.to_string_lossy().into_owned())]);
        }
        if host.environment.is_development() {
            host.services.configure::<RouteHandlerOptions>(|options| options.throw_on_bad_request = true);
        }
        host.services.add_options::<KestrelServerOptions>().configure_with_services::<Arc<dyn IConfiguration>, _>(
            |options, configuration| {
                options.configure(configuration.get_section("Kestrel"));
            },
        );
        host.services.add_singleton_factory::<dyn IServer, _>(|sp| Ok(Arc::new(KestrelServer::from_services(sp)?)));
        Self { host }
    }

    /// `WebHost`: settings of the web server.
    pub fn web_host(&mut self) -> ConfigureWebHostBuilder<'_> {
        ConfigureWebHostBuilder { builder: &mut self.host }
    }

    /// `Logging`: the [`LoggingBuilder`] for adding and removing logging
    /// providers and filters.
    pub fn logging(&mut self) -> LoggingBuilder<'_> {
        self.host.logging()
    }

    /// `Authentication`: adds the authentication services, and schemes with
    /// the builder it returns, such as `add_jwt_bearer()`.
    pub fn authentication(&mut self) -> AuthenticationBuilder<'_> {
        self.host.services.add_authentication()
    }

    /// `Build()`: builds the application. Fails if a configuration source
    /// failed to load or, in Development, if a service can't be created.
    pub fn build(mut self) -> Result<WebApplication> {
        let Some(interceptor) = host_factory::take() else { return self.build_application() };
        (interceptor.building)(&mut self)?;
        let application = self.build_application()?;
        (interceptor.built)(&application);
        Ok(application)
    }

    fn build_application(self) -> Result<WebApplication> {
        let mut host = self.host;
        let pipeline = Arc::new(Pipeline::default());
        let configuration = host.configuration.as_configuration();
        // Last, so that requests arrive once the application's own hosted
        // services have started.
        let service_pipeline = pipeline.clone();
        host.services.add_hosted_service_factory::<GenericWebHostService, _>(move |sp| {
            Ok(Arc::new(GenericWebHostService::from_services(sp, service_pipeline.clone())?))
        });
        let web_root = WebRoot::resolve(&host.environment.content_root_path, configuration.get(WEB_ROOT_KEY))?;
        host.services.try_add_singleton_factory::<dyn IWebHostEnvironment, _>(move |services| {
            let host = services.get_required_service::<dyn IHostEnvironment>()?;
            Ok(Arc::new(WebHostEnvironment { host, web_root: web_root.clone() }))
        });
        let host = host.build()?;
        let services = host.services();
        let environment = services.get_required_service::<dyn IWebHostEnvironment>()?;
        let loggers = services.get_required_service::<dyn ILoggerFactory>()?;
        Ok(WebApplication::new(Parts {
            pipeline,
            configuration,
            lifetime: services.get_required_service()?,
            logger: loggers.create_logger(environment.application_name()),
            environment,
            host,
        }))
    }
}

impl Deref for WebApplicationBuilder {
    type Target = HostApplicationBuilder;

    fn deref(&self) -> &HostApplicationBuilder {
        &self.host
    }
}

impl DerefMut for WebApplicationBuilder {
    fn deref_mut(&mut self) -> &mut HostApplicationBuilder {
        &mut self.host
    }
}

impl fmt::Debug for WebApplicationBuilder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WebApplicationBuilder")
            .field("services", &self.host.services.count())
            .field("environment", &self.host.environment)
            .finish()
    }
}

/// `ConfigureWebHostBuilder`, from [`WebApplicationBuilder::web_host`].
pub struct ConfigureWebHostBuilder<'a> {
    builder: &'a mut HostApplicationBuilder,
}

impl ConfigureWebHostBuilder<'_> {
    /// `UseUrls(urls)`: the addresses to listen on.
    pub fn use_urls<S: AsRef<str>>(self, urls: impl IntoIterator<Item = S>) -> Self {
        let urls: Vec<String> = urls.into_iter().map(|url| url.as_ref().to_owned()).collect();
        self.use_setting("urls", &urls.join(";"))
    }

    /// `UseWebRoot(webRoot)`: the directory with the public files, relative
    /// to the content root.
    pub fn use_web_root(self, path: &str) -> Self {
        self.use_setting(WEB_ROOT_KEY, path)
    }

    /// `UseSetting(key, value)`: changes the configuration.
    pub fn use_setting(self, key: &str, value: &str) -> Self {
        let configuration = &mut self.builder.configuration;
        if IConfiguration::set(configuration, key, Some(value)).is_err() {
            // The application removed every source: there is nowhere to set it.
            configuration.add_in_memory_collection([(key, value)]);
        }
        self
    }

    /// `ConfigureKestrel(options => ...)`: endpoints, HTTPS and limits. It
    /// runs after the `Kestrel` configuration section has been set.
    pub fn configure_kestrel<F>(self, configure: F) -> Self
    where
        F: Fn(&mut KestrelServerOptions) + Send + Sync + 'static,
    {
        self.builder.services.configure::<KestrelServerOptions>(configure);
        self
    }

    /// `UseServer(server)`: replaces Kestrel.
    pub fn use_server(self, server: Arc<dyn IServer>) -> Self {
        self.builder.services.add_singleton_instance::<dyn IServer>(server);
        self
    }

    /// `ConfigureServices(services => ...)`
    pub fn configure_services(self, configure: impl FnOnce(&mut ServiceCollection)) -> Self {
        configure(&mut self.builder.services);
        self
    }
}

impl fmt::Debug for ConfigureWebHostBuilder<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConfigureWebHostBuilder").finish_non_exhaustive()
    }
}
