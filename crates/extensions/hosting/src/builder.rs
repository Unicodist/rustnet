//! `HostApplicationBuilder`, `HostBuilder` and the `Host.Create*` factory methods.

use crate::application_lifetime::ApplicationLifetime;
use crate::{ConsoleLifetime, ConsoleLifetimeOptions, Host, HostDefaults, HostOptions, HostingEnvironment};
use rustnet_extensions_configuration::{
    ConfigurationManager, IConfiguration, IConfigurationBuilder, MemoryConfigurationBuilderExtensions,
};
use rustnet_extensions_configuration_command_line::CommandLineConfigurationExtensions;
use rustnet_extensions_configuration_environment_variables::EnvironmentVariablesExtensions;
use rustnet_extensions_configuration_file_extensions::FileConfigurationExtensions;
use rustnet_extensions_configuration_json::JsonConfigurationExtensions;
use rustnet_extensions_dependency_injection::{
    ServiceCollection, ServiceCollectionContainerBuilderExtensions, ServiceProviderExt, ServiceProviderOptions,
};
use rustnet_extensions_hosting_abstractions::{
    Environments, HostEnvironmentEnvExtensions, IHostApplicationLifetime, IHostEnvironment, IHostLifetime,
};
use rustnet_extensions_logging::{LoggingBuilder, LoggingServiceCollectionExtensions};
use rustnet_extensions_logging_configuration::LoggingBuilderConfigurationExtensions;
use rustnet_extensions_logging_console::ConsoleLoggerExtensions;
use rustnet_extensions_logging_debug::DebugLoggerExtensions;
use rustnet_extensions_options::OptionsServiceCollectionExtensions;
use rustnet_system::{Exception, Result};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

/// `HostApplicationBuilderSettings`: settings for constructing a
/// [`HostApplicationBuilder`].
#[derive(Debug, Clone, Default)]
pub struct HostApplicationBuilderSettings {
    /// `Args`: the command line arguments (without the program name). They
    /// are added to [`configuration`](HostApplicationBuilder::configuration)
    /// even when `disable_defaults` is set, so `--environment Staging`
    /// selects the environment.
    pub args: Vec<String>,
    /// `EnvironmentName`: overrides every configuration source.
    pub environment_name: Option<String>,
    /// `ApplicationName`: overrides every configuration source. Defaults to
    /// the executable's name.
    pub application_name: Option<String>,
    /// `ContentRootPath`: overrides every configuration source. Defaults to
    /// the current directory (the executable's directory when
    /// `disable_defaults` is set). A relative path is resolved against that
    /// default.
    pub content_root_path: Option<PathBuf>,
    /// `DisableDefaults`: don't add the default configuration sources
    /// (`DOTNET_` environment variables, `appsettings.json`,
    /// `appsettings.{Environment}.json`, environment variables), the console
    /// and debug loggers, or service provider validation in Development.
    pub disable_defaults: bool,
    /// `Configuration`: the configuration to start from, for sources with a
    /// lower priority than every default one.
    pub configuration: Option<ConfigurationManager>,
}

/// `HostApplicationBuilder`: builds a [`Host`]. Add services to
/// [`services`](Self::services), read and extend
/// [`configuration`](Self::configuration), and configure logging through
/// [`logging`](Self::logging).
///
/// ```
/// use rustnet_extensions_hosting::*;
/// use std::sync::Arc;
///
/// trait IClock: Send + Sync {}
/// struct SystemClock;
/// impl IClock for SystemClock {}
///
/// let mut builder = Host::create_application_builder();
/// builder.configuration.add_in_memory_collection([("Clock:Zone", "UTC")]);
/// builder.logging().clear_providers();
/// builder.services.add_singleton_factory::<dyn IClock, _>(|_| Ok(Arc::new(SystemClock)));
///
/// let host = builder.build()?;
/// assert!(host.services().get_service::<dyn IClock>()?.is_some());
/// let configuration = host.services().get_required_service::<dyn IConfiguration>()?;
/// assert_eq!(configuration.get("Clock:Zone").as_deref(), Some("UTC"));
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
///
/// ## Defaults
///
/// [`Host::create_application_builder`] sets the host up like .NET's:
///
/// - **Configuration**, lowest priority first: `DOTNET_`-prefixed
///   environment variables, the command line (for the host settings
///   `environment`, `applicationName`, `contentRoot`), then
///   `appsettings.json` and `appsettings.{Environment}.json` from the
///   content root (optional, reloaded on change unless
///   `hostBuilder:reloadConfigOnChange` is `false`), all environment
///   variables, and the command line again.
/// - **Logging**: levels from the `Logging` section, console and debug
///   providers.
/// - **Validation**: in Development, the service provider validates scopes
///   and every registration when the host is built.
pub struct HostApplicationBuilder {
    /// `Services`: the services the host's provider is built from.
    pub services: ServiceCollection,
    /// `Configuration`: the application's configuration, registered as
    /// `dyn IConfiguration`. Sources added here are readable right away.
    pub configuration: ConfigurationManager,
    /// `Environment`: the hosting environment, registered as
    /// `dyn IHostEnvironment` when the host is built.
    pub environment: HostingEnvironment,
    provider_options: Option<ServiceProviderOptions>,
    /// What the `dyn IHostEnvironment` registration resolves to: filled in
    /// by `build`, so changes to `environment` before then are seen.
    built_environment: Arc<OnceLock<Arc<HostingEnvironment>>>,
}

impl HostApplicationBuilder {
    /// `new HostApplicationBuilder()`: the same as
    /// [`Host::create_application_builder`].
    pub fn new() -> Self {
        Self::with_settings(HostApplicationBuilderSettings::default())
    }

    /// `new HostApplicationBuilder(settings)`
    pub fn with_settings(settings: HostApplicationBuilderSettings) -> Self {
        Self::create(settings, |_| {})
    }

    /// The constructor, with a hook to add host configuration before the
    /// environment is read from it (`HostBuilder.ConfigureHostConfiguration`).
    pub(crate) fn create(
        settings: HostApplicationBuilderSettings,
        configure_host_configuration: impl FnOnce(&mut ConfigurationManager),
    ) -> Self {
        let HostApplicationBuilderSettings {
            args,
            environment_name,
            application_name,
            content_root_path,
            disable_defaults,
            configuration,
        } = settings;
        let mut configuration = configuration.unwrap_or_default();
        if !disable_defaults {
            if content_root_path.is_none() && configuration.get(HostDefaults::CONTENT_ROOT_KEY).is_none() {
                // `SetDefaultContentRoot`
                if let Ok(current) = std::env::current_dir() {
                    configuration.add_in_memory_collection([(
                        HostDefaults::CONTENT_ROOT_KEY,
                        current.to_string_lossy().into_owned(),
                    )]);
                }
            }
            configuration.add_environment_variables_with_prefix("DOTNET_");
        }
        // Command line arguments are added even when defaults are disabled:
        // a caller who didn't want them wouldn't have passed them.
        if !args.is_empty() {
            configuration.add_command_line(args.iter());
        }
        configure_host_configuration(&mut configuration);
        // The settings override every other source.
        let overrides: Vec<(&str, String)> = [
            (HostDefaults::APPLICATION_KEY, application_name),
            (HostDefaults::ENVIRONMENT_KEY, environment_name),
            (HostDefaults::CONTENT_ROOT_KEY, content_root_path.map(|p| p.to_string_lossy().into_owned())),
        ]
        .into_iter()
        .filter_map(|(key, value)| Some((key, value?)))
        .collect();
        if !overrides.is_empty() {
            configuration.add_in_memory_collection(overrides);
        }

        let environment = create_hosting_environment(&configuration);
        configuration.set_base_path(environment.content_root_path.clone());

        let mut services = ServiceCollection::new();
        let built_environment = Arc::new(OnceLock::new());
        populate_service_collection(&mut services, &configuration, &built_environment);

        let mut builder = Self { services, configuration, environment, provider_options: None, built_environment };
        if !disable_defaults {
            builder.apply_default_app_configuration(&args);
            builder.add_default_services();
            builder.provider_options = Some(if builder.environment.is_development() {
                ServiceProviderOptions::STRICT
            } else {
                ServiceProviderOptions::default()
            });
        }
        builder
    }

    /// `ApplyDefaultAppConfiguration`
    fn apply_default_app_configuration(&mut self, args: &[String]) {
        let reload_on_change = self
            .configuration
            .get("hostBuilder:reloadConfigOnChange")
            .is_none_or(|value| !value.trim().eq_ignore_ascii_case("false"));
        let environment_file = format!("appsettings.{}.json", self.environment.environment_name);
        self.configuration
            .add_json_file_with("appsettings.json", true, reload_on_change)
            .add_json_file_with(environment_file, true, reload_on_change)
            .add_environment_variables();
        if !args.is_empty() {
            self.configuration.add_command_line(args.iter());
        }
    }

    /// `AddDefaultServices`: logging from the `Logging` section to the
    /// console and the debugger.
    fn add_default_services(&mut self) {
        let logging_section = self.configuration.get_section("Logging");
        self.services.add_logging(|logging| logging.add_configuration(logging_section).add_console().add_debug());
    }

    /// `Logging`: the [`LoggingBuilder`] for adding and removing logging
    /// providers and filters: `builder.logging().clear_providers().add_console()`.
    pub fn logging(&mut self) -> LoggingBuilder<'_> {
        LoggingBuilder::new(&mut self.services)
    }

    /// `Build()`: builds the service provider (validating it in
    /// Development) and the host. Fails if a configuration source failed to
    /// load.
    pub fn build(self) -> Result<Host> {
        let Self { services, configuration, environment, provider_options, built_environment } = self;
        // Report a configuration source that failed to load (a malformed
        // `appsettings.json`) now, instead of running without it.
        configuration.build()?;
        let _ = built_environment.set(Arc::new(environment));
        let provider = services.build_service_provider_with_options(provider_options.unwrap_or_default())?;
        Host::new(provider)
    }
}

/// `HostBuilder.PopulateServiceCollection`: the services every host has.
/// Registered first, so an application's own registrations replace them.
fn populate_service_collection(
    services: &mut ServiceCollection,
    configuration: &ConfigurationManager,
    environment: &Arc<OnceLock<Arc<HostingEnvironment>>>,
) {
    let host_configuration = configuration.as_configuration();
    let environment = environment.clone();
    services
        .add_singleton_factory::<dyn IHostEnvironment, _>(move |_| {
            let environment = environment.get().ok_or_else(|| {
                Exception::invalid_operation("The hosting environment is available once the host is built.")
            })?;
            Ok(environment.clone() as Arc<dyn IHostEnvironment>)
        })
        .add_singleton_instance::<dyn IConfiguration>(configuration.as_configuration())
        .add_singleton_factory::<ApplicationLifetime, _>(|sp| Ok(Arc::new(ApplicationLifetime::from_services(sp)?)))
        .add_singleton_factory::<dyn IHostApplicationLifetime, _>(|sp| {
            Ok(sp.get_required_service::<ApplicationLifetime>()? as Arc<dyn IHostApplicationLifetime>)
        })
        .add_singleton::<dyn IHostLifetime, ConsoleLifetime>()
        .add_options::<ConsoleLifetimeOptions>();
    services.configure::<HostOptions>(move |options| options.initialize(&*host_configuration));
    services.add_logging(|logging| logging);
}

/// `HostBuilder.CreateHostingEnvironment`
fn create_hosting_environment(configuration: &ConfigurationManager) -> HostingEnvironment {
    let non_empty = |key: &str| configuration.get(key).filter(|value| !value.is_empty());
    HostingEnvironment {
        environment_name: non_empty(HostDefaults::ENVIRONMENT_KEY)
            .unwrap_or_else(|| Environments::PRODUCTION.to_owned()),
        application_name: non_empty(HostDefaults::APPLICATION_KEY).unwrap_or_else(default_application_name),
        content_root_path: resolve_content_root_path(
            non_empty(HostDefaults::CONTENT_ROOT_KEY).as_deref(),
            &base_directory(),
        ),
    }
}

/// The entry assembly's name: the executable's file name without extension.
fn default_application_name() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|path| path.file_stem().map(|stem| stem.to_string_lossy().into_owned()))
        .unwrap_or_default()
}

/// `AppContext.BaseDirectory`: the executable's directory.
fn base_directory() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(Path::to_path_buf))
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_default()
}

/// `ResolveContentRootPath`: an absolute path, or one relative to `base_path`.
fn resolve_content_root_path(content_root: Option<&str>, base_path: &Path) -> PathBuf {
    match content_root {
        None => base_path.to_path_buf(),
        Some(path) if Path::new(path).is_absolute() => PathBuf::from(path),
        Some(path) => base_path.join(path),
    }
}

impl Default for HostApplicationBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for HostApplicationBuilder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HostApplicationBuilder")
            .field("services", &self.services.count())
            .field("environment", &self.environment)
            .finish()
    }
}

/// `HostBuilderContext`: what the callbacks of a [`HostBuilder`] can see.
#[derive(Debug)]
pub struct HostBuilderContext<'a> {
    /// `HostingEnvironment`
    pub hosting_environment: &'a HostingEnvironment,
    /// `Configuration`: the host and application configuration so far.
    pub configuration: &'a ConfigurationManager,
}

type ConfigureHostConfiguration = Box<dyn FnOnce(&mut ConfigurationManager)>;
type ConfigureAppConfiguration = Box<dyn FnOnce(&HostBuilderContext<'_>, &mut ConfigurationManager)>;
type ConfigureLogging = Box<dyn for<'a> FnOnce(&HostBuilderContext<'_>, &mut LoggingBuilder<'a>)>;
type ConfigureServices = Box<dyn FnOnce(&HostBuilderContext<'_>, &mut ServiceCollection)>;
type ConfigureProvider = Box<dyn FnOnce(&HostBuilderContext<'_>, &mut ServiceProviderOptions)>;

/// `HostBuilder`: the callback-style builder (`Host.CreateDefaultBuilder()`).
/// New code can use the simpler [`HostApplicationBuilder`]; both build the
/// same [`Host`]. Callbacks run when the host is built: host configuration,
/// then application configuration, logging, services and service provider
/// options, each kind in the order added.
///
/// ```
/// use rustnet_extensions_hosting::*;
///
/// let host = Host::create_default_builder()
///     .use_environment(Environments::STAGING)
///     .configure_app_configuration(|_, config| {
///         config.add_in_memory_collection([("Greeting", "hi")]);
///     })
///     .configure_logging(|_, logging| {
///         logging.clear_providers();
///     })
///     .configure_services(|context, services| {
///         if context.hosting_environment.is_staging() {
///             // services.add_hosted_service::<SmokeTests>();
///         }
///     })
///     .build()?;
/// assert!(host.services().get_required_service::<dyn IHostEnvironment>()?.is_staging());
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
pub struct HostBuilder {
    settings: HostApplicationBuilderSettings,
    configure_host_configuration: Vec<ConfigureHostConfiguration>,
    configure_app_configuration: Vec<ConfigureAppConfiguration>,
    configure_logging: Vec<ConfigureLogging>,
    configure_services: Vec<ConfigureServices>,
    configure_provider: Vec<ConfigureProvider>,
    built: bool,
}

impl HostBuilder {
    /// `new HostBuilder()`: a builder without defaults.
    pub fn new() -> Self {
        Self::with_settings(HostApplicationBuilderSettings { disable_defaults: true, ..Default::default() })
    }

    fn with_settings(settings: HostApplicationBuilderSettings) -> Self {
        Self {
            settings,
            configure_host_configuration: Vec::new(),
            configure_app_configuration: Vec::new(),
            configure_logging: Vec::new(),
            configure_services: Vec::new(),
            configure_provider: Vec::new(),
            built: false,
        }
    }

    /// `ConfigureHostConfiguration(config => ...)`: adds configuration the
    /// host settings (`environment`, `applicationName`, `contentRoot`) are
    /// read from.
    pub fn configure_host_configuration<F>(&mut self, configure: F) -> &mut Self
    where
        F: FnOnce(&mut ConfigurationManager) + 'static,
    {
        self.configure_host_configuration.push(Box::new(configure));
        self
    }

    /// `ConfigureAppConfiguration((context, config) => ...)`
    pub fn configure_app_configuration<F>(&mut self, configure: F) -> &mut Self
    where
        F: FnOnce(&HostBuilderContext<'_>, &mut ConfigurationManager) + 'static,
    {
        self.configure_app_configuration.push(Box::new(configure));
        self
    }

    /// `ConfigureLogging((context, logging) => ...)`
    pub fn configure_logging<F>(&mut self, configure: F) -> &mut Self
    where
        F: for<'a> FnOnce(&HostBuilderContext<'_>, &mut LoggingBuilder<'a>) + 'static,
    {
        self.configure_logging.push(Box::new(configure));
        self
    }

    /// `ConfigureServices((context, services) => ...)`
    pub fn configure_services<F>(&mut self, configure: F) -> &mut Self
    where
        F: FnOnce(&HostBuilderContext<'_>, &mut ServiceCollection) + 'static,
    {
        self.configure_services.push(Box::new(configure));
        self
    }

    /// `ConfigureHostOptions(options => ...)`
    pub fn configure_host_options<F>(&mut self, configure: F) -> &mut Self
    where
        F: Fn(&mut HostOptions) + Send + Sync + 'static,
    {
        self.configure_services(move |_, services| {
            services.configure::<HostOptions>(configure);
        })
    }

    /// `UseEnvironment(environment)`
    pub fn use_environment(&mut self, environment: impl Into<String>) -> &mut Self {
        self.settings.environment_name = Some(environment.into());
        self
    }

    /// `UseContentRoot(contentRoot)`
    pub fn use_content_root(&mut self, content_root: impl Into<PathBuf>) -> &mut Self {
        self.settings.content_root_path = Some(content_root.into());
        self
    }

    /// `UseConsoleLifetime(options => ...)`: the console lifetime is the
    /// default; this configures its options.
    pub fn use_console_lifetime<F>(&mut self, configure: F) -> &mut Self
    where
        F: Fn(&mut ConsoleLifetimeOptions) + Send + Sync + 'static,
    {
        self.configure_services(move |_, services| {
            services
                .add_singleton::<dyn IHostLifetime, ConsoleLifetime>()
                .configure::<ConsoleLifetimeOptions>(configure);
        })
    }

    /// `UseDefaultServiceProvider((context, options) => ...)`: changes the
    /// service provider's validation options, starting from the defaults
    /// (validation on in Development for [`Host::create_default_builder`]).
    pub fn use_default_service_provider<F>(&mut self, configure: F) -> &mut Self
    where
        F: FnOnce(&HostBuilderContext<'_>, &mut ServiceProviderOptions) + 'static,
    {
        self.configure_provider.push(Box::new(configure));
        self
    }

    /// `Build()`: runs the callbacks and builds the host. Fails with
    /// `InvalidOperationException` if called twice.
    pub fn build(&mut self) -> Result<Host> {
        if std::mem::replace(&mut self.built, true) {
            return Err(Exception::invalid_operation("Build can only be called once."));
        }
        let host_configuration = std::mem::take(&mut self.configure_host_configuration);
        let mut builder = HostApplicationBuilder::create(std::mem::take(&mut self.settings), |configuration| {
            for configure in host_configuration {
                configure(configuration);
            }
        });
        let environment = builder.environment.clone();
        let mut configuration = builder.configuration.clone();
        for configure in self.configure_app_configuration.drain(..) {
            let context =
                HostBuilderContext { hosting_environment: &environment, configuration: &builder.configuration };
            configure(&context, &mut configuration);
        }
        let context = HostBuilderContext { hosting_environment: &environment, configuration: &configuration };
        for configure in self.configure_logging.drain(..) {
            configure(&context, &mut builder.logging());
        }
        for configure in self.configure_services.drain(..) {
            configure(&context, &mut builder.services);
        }
        if !self.configure_provider.is_empty() {
            let mut options = builder.provider_options.unwrap_or_default();
            for configure in self.configure_provider.drain(..) {
                configure(&context, &mut options);
            }
            builder.provider_options = Some(options);
        }
        builder.build()
    }
}

impl Default for HostBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for HostBuilder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HostBuilder").field("settings", &self.settings).field("built", &self.built).finish()
    }
}

impl Host {
    /// `Host.CreateApplicationBuilder()`: a builder with the defaults (see
    /// [`HostApplicationBuilder`]).
    pub fn create_application_builder() -> HostApplicationBuilder {
        HostApplicationBuilder::new()
    }

    /// `Host.CreateApplicationBuilder(args)`: like
    /// [`create_application_builder`](Self::create_application_builder),
    /// with command line arguments as a configuration source (pass
    /// `std::env::args().skip(1)`).
    pub fn create_application_builder_with_args<I>(args: I) -> HostApplicationBuilder
    where
        I: IntoIterator,
        I::Item: Into<String>,
    {
        HostApplicationBuilder::with_settings(HostApplicationBuilderSettings {
            args: args.into_iter().map(Into::into).collect(),
            ..Default::default()
        })
    }

    /// `Host.CreateApplicationBuilder(settings)`
    pub fn create_application_builder_with_settings(
        settings: HostApplicationBuilderSettings,
    ) -> HostApplicationBuilder {
        HostApplicationBuilder::with_settings(settings)
    }

    /// `Host.CreateEmptyApplicationBuilder(settings)`: a builder without the
    /// defaults (`disable_defaults` is forced on): no configuration sources
    /// but the command line, no logging providers, no validation.
    pub fn create_empty_application_builder(settings: HostApplicationBuilderSettings) -> HostApplicationBuilder {
        HostApplicationBuilder::with_settings(HostApplicationBuilderSettings { disable_defaults: true, ..settings })
    }

    /// `Host.CreateDefaultBuilder()`: a [`HostBuilder`] with the same defaults
    /// as [`create_application_builder`](Self::create_application_builder).
    pub fn create_default_builder() -> HostBuilder {
        HostBuilder::with_settings(HostApplicationBuilderSettings::default())
    }

    /// `Host.CreateDefaultBuilder(args)`
    pub fn create_default_builder_with_args<I>(args: I) -> HostBuilder
    where
        I: IntoIterator,
        I::Item: Into<String>,
    {
        HostBuilder::with_settings(HostApplicationBuilderSettings {
            args: args.into_iter().map(Into::into).collect(),
            ..Default::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_root_resolution() {
        let base = Path::new("/srv/app");
        assert_eq!(resolve_content_root_path(None, base), base);
        assert_eq!(resolve_content_root_path(Some("content"), base), base.join("content"));
        let absolute = std::env::temp_dir();
        assert_eq!(resolve_content_root_path(Some(absolute.to_str().unwrap()), base), absolute);
    }

    #[test]
    fn settings_win_over_arguments() {
        let builder = HostApplicationBuilder::with_settings(HostApplicationBuilderSettings {
            args: vec!["--environment".into(), "Staging".into(), "--applicationName".into(), "fromargs".into()],
            environment_name: Some("Custom".into()),
            ..Default::default()
        });
        assert_eq!(builder.environment.environment_name, "Custom");
        assert_eq!(builder.environment.application_name, "fromargs");
        assert_eq!(builder.environment.content_root_path, std::env::current_dir().unwrap());
    }

    #[test]
    fn empty_builder_still_reads_arguments() {
        let builder = Host::create_empty_application_builder(HostApplicationBuilderSettings {
            args: vec!["--environment=Staging".into()],
            ..Default::default()
        });
        assert_eq!(builder.environment.environment_name, "Staging");
        assert!(!builder.environment.application_name.is_empty());
        assert_eq!(builder.environment.content_root_path, base_directory());
    }
}
