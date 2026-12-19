//! `ConfigurationBuilder`.

use crate::ConfigurationRoot;
use rustnet_extensions_configuration_abstractions::{
    ConfigurationProperty, IConfigurationBuilder, IConfigurationRoot, IConfigurationSource,
};
use rustnet_system::Result;
use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

/// `ConfigurationBuilder`: collects sources, then
/// [`build`](Self::build)s a [`ConfigurationRoot`].
///
/// ```
/// use rustnet_extensions_configuration::*;
///
/// let config = ConfigurationBuilder::new()
///     .add_in_memory_collection([("Logging:LogLevel:Default", "Warning"), ("AllowedHosts", "*")])
///     .add_in_memory_collection([("Logging:LogLevel:Default", "Information")])
///     .build()?;
///
/// // Keys are case-insensitive and later sources win.
/// assert_eq!(config.get("logging:loglevel:default").as_deref(), Some("Information"));
/// let logging = config.get_section("Logging");
/// assert_eq!(logging.get_section("LogLevel").get("Default").as_deref(), Some("Information"));
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
#[derive(Default, Clone)]
pub struct ConfigurationBuilder {
    sources: Vec<Arc<dyn IConfigurationSource>>,
    properties: HashMap<String, ConfigurationProperty>,
}

impl ConfigurationBuilder {
    /// `new ConfigurationBuilder()`
    pub fn new() -> Self {
        Self::default()
    }

    /// `Add(source)`
    pub fn add(&mut self, source: impl IConfigurationSource + 'static) -> &mut Self {
        self.sources.push(Arc::new(source));
        self
    }

    /// `Build()`: builds and loads every provider. Fails with the first
    /// error a provider reports (for example a required file that is missing).
    pub fn build(&self) -> Result<Arc<ConfigurationRoot>> {
        let providers = self.sources.iter().map(|s| s.build(self)).collect::<Result<Vec<_>>>()?;
        ConfigurationRoot::new(providers)
    }
}

impl IConfigurationBuilder for ConfigurationBuilder {
    fn property(&self, key: &str) -> Option<ConfigurationProperty> {
        self.properties.get(key).cloned()
    }

    fn set_property(&mut self, key: &str, value: ConfigurationProperty) {
        self.properties.insert(key.to_owned(), value);
    }

    fn sources(&self) -> Vec<Arc<dyn IConfigurationSource>> {
        self.sources.clone()
    }

    fn add_source(&mut self, source: Arc<dyn IConfigurationSource>) {
        self.sources.push(source);
    }

    fn build(&self) -> Result<Arc<dyn IConfigurationRoot>> {
        Ok(ConfigurationBuilder::build(self)?)
    }
}

impl fmt::Debug for ConfigurationBuilder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConfigurationBuilder")
            .field("sources", &self.sources.len())
            .field("properties", &self.properties.keys().collect::<Vec<_>>())
            .finish()
    }
}
