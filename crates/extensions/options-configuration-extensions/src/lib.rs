//! # rustnet-extensions-options-configuration-extensions
//!
//! `Microsoft.Extensions.Options.ConfigurationExtensions` for Rust: options
//! bound to configuration, which `IOptionsMonitor<T>` and
//! `IOptionsSnapshot<T>` recompute when the configuration reloads.
//!
//! | .NET | rustnet |
//! |---|---|
//! | `services.Configure<T>(config)` | [`configure_from::<T>(config)`](OptionsConfigurationServiceCollectionExtensions::configure_from) |
//! | `services.Configure<T>(name, config)` | [`configure_named_from`](OptionsConfigurationServiceCollectionExtensions::configure_named_from) |
//! | `services.Configure<T>(config, binderOptions)` | [`configure_from_with`](OptionsConfigurationServiceCollectionExtensions::configure_from_with) |
//! | `OptionsBuilder<T>.Bind(config)` | [`OptionsBuilderConfigurationExtensions::bind`] |
//! | `OptionsBuilder<T>.BindConfiguration(path)` | [`OptionsBuilderConfigurationExtensions::bind_configuration`] |
//! | `ConfigurationChangeTokenSource<T>` | [`ConfigurationChangeTokenSource`] |
//! | `NamedConfigureFromConfigurationOptions<T>` | [`NamedConfigureFromConfigurationOptions`] |
//!
//! Options types bound from configuration derive `Default`, `Serialize`
//! and `Deserialize` (see the binder crate for the rules).
//!
//! ```
//! use rustnet_extensions_configuration::*;
//! use rustnet_extensions_dependency_injection::*;
//! use rustnet_extensions_options::*;
//! use rustnet_extensions_options_configuration_extensions::*;
//! use serde::{Deserialize, Serialize};
//!
//! #[derive(Default, Serialize, Deserialize)]
//! struct SmtpOptions {
//!     host: String,
//!     port: u16,
//! }
//!
//! let config = ConfigurationBuilder::new()
//!     .add_in_memory_collection([("Smtp:Host", "smtp.example.com"), ("Smtp:Port", "587")])
//!     .build()?;
//!
//! let mut services = ServiceCollection::new();
//! services
//!     .add_options::<SmtpOptions>()
//!     .bind(config.get_section("Smtp"))
//!     .validate_with_message(|o| o.port != 0, "Smtp:Port is required.");
//!
//! let provider = services.build_service_provider()?;
//! let monitor = provider.get_required_service::<dyn IOptionsMonitor<SmtpOptions>>()?;
//! assert_eq!(monitor.current_value()?.port, 587);
//!
//! // A reload is picked up by the monitor.
//! config.set("Smtp:Port", Some("2525"))?;
//! config.reload()?;
//! assert_eq!(monitor.current_value()?.port, 2525);
//! # Ok::<(), rustnet_system::Exception>(())
//! ```

use rustnet_extensions_configuration_abstractions::{IConfiguration, IntoConfiguration};
use rustnet_extensions_configuration_binder::{BinderOptions, ConfigurationBinder};
use rustnet_extensions_dependency_injection_abstractions::{ServiceCollection, ServiceProviderExt};
use rustnet_extensions_options::{
    IConfigureOptions, IOptionsChangeTokenSource, Options, OptionsBuilder, OptionsServiceCollectionExtensions,
};
use rustnet_extensions_primitives::IChangeToken;
use rustnet_system::Result;
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::fmt;
use std::marker::PhantomData;
use std::sync::Arc;

pub use rustnet_extensions_configuration_binder::BinderOptions as ConfigurationBinderOptions;

/// `ConfigurationChangeTokenSource<TOptions>`: tells `IOptionsMonitor<T>`
/// to recompute the options named [`name`](IOptionsChangeTokenSource::name)
/// when `configuration` reloads.
pub struct ConfigurationChangeTokenSource<T> {
    name: String,
    configuration: Arc<dyn IConfiguration>,
    _options: PhantomData<fn() -> T>,
}

impl<T> ConfigurationChangeTokenSource<T> {
    /// `new ConfigurationChangeTokenSource<TOptions>(name, config)`
    pub fn new(name: impl Into<String>, configuration: Arc<dyn IConfiguration>) -> Self {
        Self { name: name.into(), configuration, _options: PhantomData }
    }
}

impl<T> IOptionsChangeTokenSource<T> for ConfigurationChangeTokenSource<T> {
    fn name(&self) -> &str {
        &self.name
    }

    fn get_change_token(&self) -> Arc<dyn IChangeToken> {
        self.configuration.get_reload_token()
    }
}

impl<T> fmt::Debug for ConfigurationChangeTokenSource<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConfigurationChangeTokenSource").field("name", &self.name).finish_non_exhaustive()
    }
}

/// `NamedConfigureFromConfigurationOptions<TOptions>`: binds the options
/// named `name` (or every instance, for `None`) from `configuration`.
pub struct NamedConfigureFromConfigurationOptions<T> {
    name: Option<String>,
    configuration: Arc<dyn IConfiguration>,
    binder_options: BinderOptions,
    _options: PhantomData<fn(&mut T)>,
}

impl<T> NamedConfigureFromConfigurationOptions<T> {
    /// `new NamedConfigureFromConfigurationOptions<TOptions>(name, config, configureBinder)`
    pub fn new(name: Option<String>, configuration: Arc<dyn IConfiguration>, binder_options: BinderOptions) -> Self {
        Self { name, configuration, binder_options, _options: PhantomData }
    }
}

impl<T: Serialize + DeserializeOwned> IConfigureOptions<T> for NamedConfigureFromConfigurationOptions<T> {
    fn configure(&self, options: &mut T) -> Result<()> {
        self.configure_named(Options::DEFAULT_NAME, options)
    }

    fn configure_named(&self, name: &str, options: &mut T) -> Result<()> {
        if self.name.as_deref().is_none_or(|n| n == name) {
            self.configuration.bind_with(options, self.binder_options)?;
        }
        Ok(())
    }
}

impl<T> fmt::Debug for NamedConfigureFromConfigurationOptions<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NamedConfigureFromConfigurationOptions").field("name", &self.name).finish_non_exhaustive()
    }
}

fn register<T>(
    services: &mut ServiceCollection,
    name: String,
    configuration: Arc<dyn IConfiguration>,
    binder_options: BinderOptions,
) where
    T: Default + Serialize + DeserializeOwned + Send + Sync + 'static,
{
    services.add_options_named::<T>(name.clone());
    let source: Arc<dyn IOptionsChangeTokenSource<T>> =
        Arc::new(ConfigurationChangeTokenSource::new(name.clone(), configuration.clone()));
    services.add_singleton_instance(source);
    let setup: Arc<dyn IConfigureOptions<T>> =
        Arc::new(NamedConfigureFromConfigurationOptions::new(Some(name), configuration, binder_options));
    services.add_singleton_instance(setup);
}

/// `OptionsConfigurationServiceCollectionExtensions`
pub trait OptionsConfigurationServiceCollectionExtensions {
    /// `Configure<TOptions>(config)`: binds the default options instance
    /// from `configuration` (usually a section), and recomputes it when the
    /// configuration reloads.
    fn configure_from<T>(&mut self, configuration: impl IntoConfiguration) -> &mut Self
    where
        T: Default + Serialize + DeserializeOwned + Send + Sync + 'static;

    /// `Configure<TOptions>(name, config)`
    fn configure_named_from<T>(&mut self, name: impl Into<String>, configuration: impl IntoConfiguration) -> &mut Self
    where
        T: Default + Serialize + DeserializeOwned + Send + Sync + 'static;

    /// `Configure<TOptions>(config, configureBinder)`
    fn configure_from_with<T>(
        &mut self,
        configuration: impl IntoConfiguration,
        binder_options: BinderOptions,
    ) -> &mut Self
    where
        T: Default + Serialize + DeserializeOwned + Send + Sync + 'static;
}

impl OptionsConfigurationServiceCollectionExtensions for ServiceCollection {
    fn configure_from<T>(&mut self, configuration: impl IntoConfiguration) -> &mut Self
    where
        T: Default + Serialize + DeserializeOwned + Send + Sync + 'static,
    {
        register::<T>(
            self,
            Options::DEFAULT_NAME.to_owned(),
            configuration.into_configuration(),
            BinderOptions::default(),
        );
        self
    }

    fn configure_named_from<T>(&mut self, name: impl Into<String>, configuration: impl IntoConfiguration) -> &mut Self
    where
        T: Default + Serialize + DeserializeOwned + Send + Sync + 'static,
    {
        register::<T>(self, name.into(), configuration.into_configuration(), BinderOptions::default());
        self
    }

    fn configure_from_with<T>(
        &mut self,
        configuration: impl IntoConfiguration,
        binder_options: BinderOptions,
    ) -> &mut Self
    where
        T: Default + Serialize + DeserializeOwned + Send + Sync + 'static,
    {
        register::<T>(self, Options::DEFAULT_NAME.to_owned(), configuration.into_configuration(), binder_options);
        self
    }
}

/// `OptionsBuilderConfigurationExtensions`: `bind` and `bind_configuration`
/// on [`OptionsBuilder`].
pub trait OptionsBuilderConfigurationExtensions: Sized {
    /// `Bind(config)`: binds this options instance from `configuration`.
    fn bind<C: IntoConfiguration>(self, configuration: C) -> Self {
        self.bind_with(configuration, BinderOptions::default())
    }

    /// `Bind(config, configureBinder)`
    fn bind_with<C: IntoConfiguration>(self, configuration: C, binder_options: BinderOptions) -> Self;

    /// `BindConfiguration(configSectionPath)`: binds from the section at
    /// `config_section_path` of the `dyn IConfiguration` registered in the
    /// container (the host registers its configuration there).
    fn bind_configuration(self, config_section_path: impl Into<String>) -> Self {
        self.bind_configuration_with(config_section_path, BinderOptions::default())
    }

    /// `BindConfiguration(configSectionPath, configureBinder)`
    fn bind_configuration_with(self, config_section_path: impl Into<String>, binder_options: BinderOptions) -> Self;
}

impl<T> OptionsBuilderConfigurationExtensions for OptionsBuilder<'_, T>
where
    T: Default + Serialize + DeserializeOwned + Send + Sync + 'static,
{
    fn bind_with<C: IntoConfiguration>(mut self, configuration: C, binder_options: BinderOptions) -> Self {
        let name = self.name().to_owned();
        register::<T>(self.services(), name, configuration.into_configuration(), binder_options);
        self
    }

    fn bind_configuration_with(
        mut self,
        config_section_path: impl Into<String>,
        binder_options: BinderOptions,
    ) -> Self {
        let name = self.name().to_owned();
        let path: Arc<str> = config_section_path.into().into();
        let services = self.services();
        let (source_name, source_path) = (name.clone(), path.clone());
        services.add_singleton_factory::<dyn IOptionsChangeTokenSource<T>, _>(move |sp| {
            let configuration = sp.get_required_service::<dyn IConfiguration>()?;
            let section = section_of(&configuration, &source_path);
            let source: Arc<dyn IOptionsChangeTokenSource<T>> =
                Arc::new(ConfigurationChangeTokenSource::new(source_name.clone(), section));
            Ok(source)
        });
        services.add_transient_factory::<dyn IConfigureOptions<T>, _>(move |sp| {
            let configuration = sp.get_required_service::<dyn IConfiguration>()?;
            let section = section_of(&configuration, &path);
            let setup: Arc<dyn IConfigureOptions<T>> =
                Arc::new(NamedConfigureFromConfigurationOptions::new(Some(name.clone()), section, binder_options));
            Ok(setup)
        });
        self
    }
}

fn section_of(configuration: &Arc<dyn IConfiguration>, path: &str) -> Arc<dyn IConfiguration> {
    if path.is_empty() { configuration.clone() } else { configuration.get_section(path).into_configuration() }
}
