//! # rustnet-extensions-logging-configuration
//!
//! `Microsoft.Extensions.Logging.Configuration` for Rust: read log levels
//! and provider options from configuration, usually the `Logging` section of
//! `appsettings.json`, and pick up changes when the configuration reloads.
//!
//! ```json
//! {
//!   "Logging": {
//!     "LogLevel": { "Default": "Information", "Microsoft": "Warning" },
//!     "Console": {
//!       "LogLevel": { "Default": "Warning" },
//!       "FormatterName": "json",
//!       "FormatterOptions": { "IncludeScopes": true }
//!     }
//!   }
//! }
//! ```
//!
//! | .NET | rustnet |
//! |---|---|
//! | `logging.AddConfiguration(config.GetSection("Logging"))` | [`logging.add_configuration(config.get_section("Logging"))`](LoggingBuilderConfigurationExtensions::add_configuration) |
//! | `logging.AddConfiguration()` | [`add_configuration_services()`](LoggingBuilderConfigurationExtensions::add_configuration_services) |
//! | `LoggerProviderOptions.RegisterProviderOptions<TOptions, TProvider>(services)` | [`LoggerProviderOptions::register_provider_options::<O, P>`](LoggerProviderOptions::register_provider_options) |
//! | `ILoggerProviderConfiguration<T>` | [`LoggerProviderConfiguration<P>`] (injectable) |
//! | `ILoggerProviderConfigurationFactory` | [`ILoggerProviderConfigurationFactory`] |
//! | `[ProviderAlias("Console")]` | [`impl ProviderAlias for ...`](ProviderAlias) |
//!
//! ## How the section is read
//!
//! As in .NET: `LogLevel` holds the rules for every provider, keyed by
//! category (`Default` is the rule without a category), and
//! `<Provider>:LogLevel` holds the rules of one provider, named by its alias
//! (`Console`, `Debug`). A level is a `LogLevel` name in any case or a
//! number; any other value fails options creation with
//! `InvalidOperationException`. `CaptureScopes` sets
//! [`LoggerFilterOptions::capture_scopes`]. Rules from configuration are
//! added after the ones registered in code, so for the same provider and
//! category the configured rule wins.
//!
//! Provider sections are looked up by alias, and by the provider's type name
//! when it is a single configuration key (Rust paths contain `::`, which
//! configuration reads as separators).
//!
//! ```
//! use rustnet_extensions_configuration::*;
//! use rustnet_extensions_dependency_injection::*;
//! use rustnet_extensions_logging::*;
//! use rustnet_extensions_logging_configuration::LoggingBuilderConfigurationExtensions;
//!
//! let config = ConfigurationBuilder::new()
//!     .add_in_memory_collection([
//!         ("Logging:LogLevel:Default", "Warning"),
//!         ("Logging:LogLevel:App.Db", "Debug"),
//!     ])
//!     .build()?;
//!
//! let mut services = ServiceCollection::new();
//! services.add_logging(|logging| logging.add_configuration(config.get_section("Logging")));
//! let provider = services.build_service_provider()?;
//! let factory = provider.get_required_service::<dyn ILoggerFactory>()?;
//! # struct P;
//! # impl ILoggerProvider for P {
//! #     fn create_logger(&self, _: &str) -> std::sync::Arc<dyn ILogger> { std::sync::Arc::new(P) }
//! # }
//! # impl ILogger for P {
//! #     fn log(&self, _: LogLevel, _: EventId, _: &dyn LogState, _: Option<&rustnet_system::Exception>) {}
//! #     fn is_enabled(&self, _: LogLevel) -> bool { true }
//! #     fn begin_scope(&self, _: ScopeState) -> LoggerScope { LoggerScope::none() }
//! # }
//! # factory.add_provider(std::sync::Arc::new(P));
//! assert!(!factory.create_logger("App").is_enabled(LogLevel::Information));
//! assert!(factory.create_logger("App.Db").is_enabled(LogLevel::Debug));
//! # Ok::<(), rustnet_system::Exception>(())
//! ```

use rustnet_extensions_configuration::{
    ChainedBuilderExtensions, ConfigurationBuilder, ConfigurationExtensions, IConfiguration, IntoConfiguration,
};
use rustnet_extensions_configuration_binder::ConfigurationBinder;
use rustnet_extensions_dependency_injection_abstractions::{
    Dependency, DependencyKind, FromServiceProvider, IServiceProvider, Injectable, ServiceCast, ServiceCollection,
    ServiceDescriptor, ServiceProviderExt, implements,
};
use rustnet_extensions_logging::{ILoggingBuilder, LogLevel, LoggerFilterOptions, LoggerFilterRule, ProviderAlias};
use rustnet_extensions_options::{
    IConfigureOptions, IOptionsChangeTokenSource, Options, OptionsServiceCollectionExtensions,
};
use rustnet_extensions_options_configuration_extensions::ConfigurationChangeTokenSource;
use rustnet_extensions_primitives::IChangeToken;
use rustnet_system::{Exception, Result};
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::fmt;
use std::marker::PhantomData;
use std::sync::Arc;

const LOG_LEVEL_KEY: &str = "LogLevel";
const DEFAULT_CATEGORY: &str = "Default";

/// `LoggingConfiguration`: one configuration passed to
/// [`add_configuration`](LoggingBuilderConfigurationExtensions::add_configuration).
/// Every call registers one; providers read all of them, in order.
#[derive(Clone)]
pub struct LoggingConfiguration {
    configuration: Arc<dyn IConfiguration>,
}

impl LoggingConfiguration {
    /// Wraps `configuration` (usually the `Logging` section).
    pub fn new(configuration: Arc<dyn IConfiguration>) -> Self {
        Self { configuration }
    }

    /// The configuration.
    pub fn configuration(&self) -> &Arc<dyn IConfiguration> {
        &self.configuration
    }
}

impl fmt::Debug for LoggingConfiguration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LoggingConfiguration").finish_non_exhaustive()
    }
}

/// `ILoggerProviderConfigurationFactory`: the configuration of one provider,
/// merged from every [`LoggingConfiguration`].
pub trait ILoggerProviderConfigurationFactory: Send + Sync {
    /// `GetConfiguration(providerType)`: the sections named after the
    /// provider's type name and alias, from every registered logging
    /// configuration, later ones overriding earlier ones.
    fn get_configuration(&self, provider_type_name: &str, alias: Option<&str>) -> Result<Arc<dyn IConfiguration>>;
}

/// The default [`ILoggerProviderConfigurationFactory`].
pub struct LoggerProviderConfigurationFactory {
    configurations: Vec<Arc<LoggingConfiguration>>,
}

implements!(LoggerProviderConfigurationFactory: dyn ILoggerProviderConfigurationFactory);

impl LoggerProviderConfigurationFactory {
    /// A factory over `configurations`.
    pub fn new(configurations: Vec<Arc<LoggingConfiguration>>) -> Self {
        Self { configurations }
    }
}

impl ILoggerProviderConfigurationFactory for LoggerProviderConfigurationFactory {
    fn get_configuration(&self, provider_type_name: &str, alias: Option<&str>) -> Result<Arc<dyn IConfiguration>> {
        let mut builder = ConfigurationBuilder::new();
        for configuration in &self.configurations {
            let configuration = configuration.configuration();
            if !provider_type_name.is_empty() && !provider_type_name.contains(':') {
                builder.add_configuration(configuration.get_section(provider_type_name).into_configuration());
            }
            if let Some(alias) = alias {
                builder.add_configuration(configuration.get_section(alias).into_configuration());
            }
        }
        Ok(builder.build()?)
    }
}

impl Injectable for LoggerProviderConfigurationFactory {
    fn create(services: &dyn IServiceProvider) -> Result<Self> {
        Ok(Self::new(services.get_services::<LoggingConfiguration>()?))
    }

    fn dependencies() -> Vec<Dependency> {
        vec![Dependency::of::<LoggingConfiguration>(DependencyKind::All, None)]
    }
}

impl fmt::Debug for LoggerProviderConfigurationFactory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LoggerProviderConfigurationFactory")
            .field("configurations", &self.configurations.len())
            .finish()
    }
}

/// `ILoggerProviderConfiguration<T>`: the configuration of provider `P`.
/// Inject it into a `#[derive(Injectable)]` provider as a field.
pub struct LoggerProviderConfiguration<P: ?Sized> {
    configuration: Arc<dyn IConfiguration>,
    _provider: PhantomData<fn() -> P>,
}

impl<P: ProviderAlias> LoggerProviderConfiguration<P> {
    /// The configuration of `P` from `factory`.
    pub fn new(factory: &dyn ILoggerProviderConfigurationFactory) -> Result<Self> {
        Ok(Self {
            configuration: factory.get_configuration(P::provider_type_name(), P::ALIAS)?,
            _provider: PhantomData,
        })
    }
}

impl<P: ?Sized> LoggerProviderConfiguration<P> {
    /// `Configuration`
    pub fn configuration(&self) -> &Arc<dyn IConfiguration> {
        &self.configuration
    }
}

impl<P: ?Sized> Clone for LoggerProviderConfiguration<P> {
    fn clone(&self) -> Self {
        Self { configuration: self.configuration.clone(), _provider: PhantomData }
    }
}

impl<P: ?Sized> fmt::Debug for LoggerProviderConfiguration<P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LoggerProviderConfiguration").field("provider", &std::any::type_name::<P>()).finish()
    }
}

impl<P: ProviderAlias> FromServiceProvider for LoggerProviderConfiguration<P> {
    fn from_service_provider(services: &dyn IServiceProvider) -> Result<Self> {
        Self::new(&*services.get_required_service::<dyn ILoggerProviderConfigurationFactory>()?)
    }

    fn dependencies() -> Vec<Dependency> {
        vec![Dependency::of::<dyn ILoggerProviderConfigurationFactory>(DependencyKind::Required, None)]
    }
}

/// `LoggerFilterConfigureOptions`: adds the `LogLevel` rules of a logging
/// configuration to [`LoggerFilterOptions`].
pub struct LoggerFilterConfigureOptions {
    configuration: Arc<dyn IConfiguration>,
}

impl LoggerFilterConfigureOptions {
    /// Reads rules from `configuration` (usually the `Logging` section).
    pub fn new(configuration: Arc<dyn IConfiguration>) -> Self {
        Self { configuration }
    }

    fn load_rules(
        options: &mut LoggerFilterOptions,
        section: &dyn IConfiguration,
        provider: Option<&str>,
    ) -> Result<()> {
        for (category, value) in section.as_enumerable_with(true) {
            let Some(level) = try_get_switch(value.as_deref())? else { continue };
            let category = Some(category).filter(|c| !c.eq_ignore_ascii_case(DEFAULT_CATEGORY));
            options.rules.push(LoggerFilterRule::new(provider, category, Some(level), None));
        }
        Ok(())
    }
}

/// `TryGetSwitch`: empty values are skipped; anything but a level fails.
fn try_get_switch(value: Option<&str>) -> Result<Option<LogLevel>> {
    match value {
        None | Some("") => Ok(None),
        Some(value) => LogLevel::try_parse(value)
            .map(Some)
            .ok_or_else(|| Exception::invalid_operation(format!("Configuration value '{value}' is not supported."))),
    }
}

impl IConfigureOptions<LoggerFilterOptions> for LoggerFilterConfigureOptions {
    fn configure(&self, options: &mut LoggerFilterOptions) -> Result<()> {
        let configuration = &*self.configuration;
        options.capture_scopes = configuration.get_value_or("CaptureScopes", options.capture_scopes)?;
        for section in configuration.get_children() {
            if section.key().eq_ignore_ascii_case(LOG_LEVEL_KEY) {
                Self::load_rules(options, section.upcast_configuration(), None)?;
            } else {
                let log_levels = section.get_section(LOG_LEVEL_KEY);
                Self::load_rules(options, log_levels.upcast_configuration(), Some(section.key()))?;
            }
        }
        Ok(())
    }
}

impl fmt::Debug for LoggerFilterConfigureOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LoggerFilterConfigureOptions").finish_non_exhaustive()
    }
}

/// Which part of a provider's configuration an options type binds from.
/// [`WholeSection`] binds the provider section itself (`Logging:Console`);
/// implement it on a marker type to bind a subsection, as the console
/// formatters bind `Logging:Console:FormatterOptions`.
pub trait ProviderConfigurationSection: 'static {
    /// The subsection key, or `None` for the provider section itself.
    const KEY: Option<&'static str>;
}

/// The provider section itself.
#[derive(Debug, Clone, Copy, Default)]
pub struct WholeSection;

impl ProviderConfigurationSection for WholeSection {
    const KEY: Option<&'static str> = None;
}

fn provider_section<S: ProviderConfigurationSection>(
    configuration: &Arc<dyn IConfiguration>,
) -> Arc<dyn IConfiguration> {
    match S::KEY {
        Some(key) => configuration.get_section(key).into_configuration(),
        None => configuration.clone(),
    }
}

/// `LoggerProviderConfigureOptions<TOptions, TProvider>`: binds the default
/// `O` options from provider `P`'s configuration (or its `S` subsection).
pub struct LoggerProviderConfigureOptions<O, P, S = WholeSection> {
    configuration: Arc<dyn IConfiguration>,
    _types: PhantomData<fn(&mut O, P, S)>,
}

impl<O, P: ProviderAlias, S: ProviderConfigurationSection> LoggerProviderConfigureOptions<O, P, S> {
    /// Binds from `configuration` (`P`'s provider configuration).
    pub fn new(configuration: &LoggerProviderConfiguration<P>) -> Self {
        Self { configuration: provider_section::<S>(configuration.configuration()), _types: PhantomData }
    }
}

impl<O, P, S> IConfigureOptions<O> for LoggerProviderConfigureOptions<O, P, S>
where
    O: Serialize + DeserializeOwned,
{
    fn configure(&self, options: &mut O) -> Result<()> {
        self.configure_named(Options::DEFAULT_NAME, options)
    }

    fn configure_named(&self, name: &str, options: &mut O) -> Result<()> {
        if name == Options::DEFAULT_NAME {
            self.configuration.bind(options)?;
        }
        Ok(())
    }
}

impl<O, P, S> Injectable for LoggerProviderConfigureOptions<O, P, S>
where
    O: 'static,
    P: ProviderAlias,
    S: ProviderConfigurationSection,
{
    fn create(services: &dyn IServiceProvider) -> Result<Self> {
        Ok(Self::new(&LoggerProviderConfiguration::<P>::from_service_provider(services)?))
    }

    fn dependencies() -> Vec<Dependency> {
        <LoggerProviderConfiguration<P> as FromServiceProvider>::dependencies()
    }
}

impl<O, P, S> ServiceCast<dyn IConfigureOptions<O>> for LoggerProviderConfigureOptions<O, P, S>
where
    O: Serialize + DeserializeOwned + 'static,
    P: 'static,
    S: 'static,
{
    fn cast(self: Arc<Self>) -> Arc<dyn IConfigureOptions<O>> {
        self
    }
}

impl<O, P, S> fmt::Debug for LoggerProviderConfigureOptions<O, P, S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LoggerProviderConfigureOptions")
            .field("options", &std::any::type_name::<O>())
            .field("provider", &std::any::type_name::<P>())
            .finish()
    }
}

/// `LoggerProviderOptionsChangeTokenSource<TOptions, TProvider>`: recomputes
/// the `O` options when provider `P`'s configuration reloads.
pub struct LoggerProviderOptionsChangeTokenSource<O, P, S = WholeSection> {
    inner: ConfigurationChangeTokenSource<O>,
    _types: PhantomData<fn(P, S)>,
}

impl<O, P: ProviderAlias, S: ProviderConfigurationSection> LoggerProviderOptionsChangeTokenSource<O, P, S> {
    /// Watches `configuration` (`P`'s provider configuration).
    pub fn new(configuration: &LoggerProviderConfiguration<P>) -> Self {
        Self {
            inner: ConfigurationChangeTokenSource::new(
                Options::DEFAULT_NAME,
                provider_section::<S>(configuration.configuration()),
            ),
            _types: PhantomData,
        }
    }
}

impl<O, P, S> IOptionsChangeTokenSource<O> for LoggerProviderOptionsChangeTokenSource<O, P, S> {
    fn name(&self) -> &str {
        self.inner.name()
    }

    fn get_change_token(&self) -> Arc<dyn IChangeToken> {
        self.inner.get_change_token()
    }
}

impl<O, P, S> Injectable for LoggerProviderOptionsChangeTokenSource<O, P, S>
where
    O: 'static,
    P: ProviderAlias,
    S: ProviderConfigurationSection,
{
    fn create(services: &dyn IServiceProvider) -> Result<Self> {
        Ok(Self::new(&LoggerProviderConfiguration::<P>::from_service_provider(services)?))
    }

    fn dependencies() -> Vec<Dependency> {
        <LoggerProviderConfiguration<P> as FromServiceProvider>::dependencies()
    }
}

impl<O: 'static, P: 'static, S: 'static> ServiceCast<dyn IOptionsChangeTokenSource<O>>
    for LoggerProviderOptionsChangeTokenSource<O, P, S>
{
    fn cast(self: Arc<Self>) -> Arc<dyn IOptionsChangeTokenSource<O>> {
        self
    }
}

impl<O, P, S> fmt::Debug for LoggerProviderOptionsChangeTokenSource<O, P, S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LoggerProviderOptionsChangeTokenSource")
            .field("options", &std::any::type_name::<O>())
            .field("provider", &std::any::type_name::<P>())
            .finish()
    }
}

/// `LoggerProviderOptions`
#[derive(Debug, Clone, Copy)]
pub struct LoggerProviderOptions;

impl LoggerProviderOptions {
    /// `RegisterProviderOptions<TOptions, TProvider>(services)`: binds the
    /// default `O` options from provider `P`'s configuration section
    /// (`Logging:<Alias>`) and reloads them with it. Registering twice has
    /// no further effect.
    pub fn register_provider_options<O, P>(services: &mut ServiceCollection)
    where
        O: Default + Serialize + DeserializeOwned + Send + Sync + 'static,
        P: ProviderAlias,
    {
        Self::register_provider_options_from::<O, P, WholeSection>(services);
    }

    /// Like [`register_provider_options`](Self::register_provider_options),
    /// binding from the `S` subsection of the provider's configuration.
    pub fn register_provider_options_from<O, P, S>(services: &mut ServiceCollection)
    where
        O: Default + Serialize + DeserializeOwned + Send + Sync + 'static,
        P: ProviderAlias,
        S: ProviderConfigurationSection,
    {
        add_configuration_services(services);
        services.add_options::<O>();
        services
            .try_add_enumerable(ServiceDescriptor::singleton::<
                dyn IConfigureOptions<O>,
                LoggerProviderConfigureOptions<O, P, S>,
            >())
            .expect("type descriptors");
        services
            .try_add_enumerable(ServiceDescriptor::singleton::<
                dyn IOptionsChangeTokenSource<O>,
                LoggerProviderOptionsChangeTokenSource<O, P, S>,
            >())
            .expect("type descriptors");
    }
}

fn add_configuration_services(services: &mut ServiceCollection) {
    services.try_add_singleton::<dyn ILoggerProviderConfigurationFactory, LoggerProviderConfigurationFactory>();
}

/// `LoggingBuilderExtensions.AddConfiguration` and
/// `LoggingBuilderConfigurationExtensions.AddConfiguration`.
pub trait LoggingBuilderConfigurationExtensions: ILoggingBuilder {
    /// `AddConfiguration(configuration)`: reads filter rules from
    /// `configuration` (usually `config.get_section("Logging")`) and
    /// re-reads them when it reloads; providers registered with
    /// [`LoggerProviderOptions`] bind their options from it too.
    fn add_configuration(&mut self, configuration: impl IntoConfiguration) -> &mut Self {
        let configuration = configuration.into_configuration();
        let services = self.services();
        add_configuration_services(services);
        let setup: Arc<dyn IConfigureOptions<LoggerFilterOptions>> =
            Arc::new(LoggerFilterConfigureOptions::new(configuration.clone()));
        services.add_singleton_instance(setup);
        let source: Arc<dyn IOptionsChangeTokenSource<LoggerFilterOptions>> = Arc::new(
            ConfigurationChangeTokenSource::<LoggerFilterOptions>::new(Options::DEFAULT_NAME, configuration.clone()),
        );
        services.add_singleton_instance(source);
        services.add_singleton_instance(Arc::new(LoggingConfiguration::new(configuration)));
        self
    }

    /// `AddConfiguration()`: registers [`ILoggerProviderConfigurationFactory`]
    /// without adding a configuration (providers call this).
    fn add_configuration_services(&mut self) -> &mut Self {
        add_configuration_services(self.services());
        self
    }
}

impl<B: ILoggingBuilder + ?Sized> LoggingBuilderConfigurationExtensions for B {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switches() {
        assert_eq!(try_get_switch(None).unwrap(), None);
        assert_eq!(try_get_switch(Some("")).unwrap(), None);
        assert_eq!(try_get_switch(Some("warning")).unwrap(), Some(LogLevel::Warning));
        assert_eq!(try_get_switch(Some("4")).unwrap(), Some(LogLevel::Error));
        let error = try_get_switch(Some("Loud")).unwrap_err();
        assert_eq!(error.message(), "Configuration value 'Loud' is not supported.");
    }
}
