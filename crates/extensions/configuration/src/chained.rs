//! The chained provider: one configuration as a source of another.

use crate::key::ConfigurationKeyComparer;
use rustnet_extensions_configuration_abstractions::{
    IConfiguration, IConfigurationBuilder, IConfigurationProvider, IConfigurationSource,
};
use rustnet_extensions_primitives::IChangeToken;
use rustnet_system::Result;
use std::fmt;
use std::sync::Arc;

/// `ChainedConfigurationSource`: adds an existing [`IConfiguration`] as a
/// source, so a host's configuration can include the app's.
#[derive(Clone)]
pub struct ChainedConfigurationSource {
    /// `Configuration`
    pub configuration: Arc<dyn IConfiguration>,
}

impl IConfigurationSource for ChainedConfigurationSource {
    fn build(&self, _builder: &dyn IConfigurationBuilder) -> Result<Arc<dyn IConfigurationProvider>> {
        Ok(Arc::new(ChainedConfigurationProvider { configuration: self.configuration.clone() }))
    }
}

impl fmt::Debug for ChainedConfigurationSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChainedConfigurationSource").finish_non_exhaustive()
    }
}

/// `ChainedConfigurationProvider`: reads and writes go to the chained
/// configuration; its reloads are this provider's reloads.
pub struct ChainedConfigurationProvider {
    configuration: Arc<dyn IConfiguration>,
}

impl ChainedConfigurationProvider {
    /// `Configuration`
    pub fn configuration(&self) -> &Arc<dyn IConfiguration> {
        &self.configuration
    }
}

impl IConfigurationProvider for ChainedConfigurationProvider {
    fn try_get(&self, key: &str) -> Option<Option<String>> {
        // .NET: `value = _config[key]; return value is not null;`
        self.configuration.get(key).map(Some)
    }

    fn set(&self, key: &str, value: Option<&str>) {
        // The chained configuration has providers when it has values to
        // chain; an empty one has nowhere to store the value, as in .NET.
        let _ = self.configuration.set(key, value);
    }

    fn get_reload_token(&self) -> Arc<dyn IChangeToken> {
        self.configuration.get_reload_token()
    }

    fn load(&self) -> Result<()> {
        Ok(())
    }

    fn get_child_keys(&self, mut earlier_keys: Vec<String>, parent_path: Option<&str>) -> Vec<String> {
        let children = match parent_path {
            None => self.configuration.get_children(),
            Some(p) => self.configuration.get_section(p).get_children(),
        };
        earlier_keys.extend(children.iter().map(|c| c.key().to_owned()));
        earlier_keys.sort_by(|a, b| ConfigurationKeyComparer::compare(a, b));
        earlier_keys
    }
}

impl fmt::Debug for ChainedConfigurationProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChainedConfigurationProvider").finish_non_exhaustive()
    }
}

/// `ChainedBuilderExtensions`
pub trait ChainedBuilderExtensions: IConfigurationBuilder {
    /// `AddConfiguration(config)`
    fn add_configuration(&mut self, configuration: Arc<dyn IConfiguration>) -> &mut Self {
        self.add_source(Arc::new(ChainedConfigurationSource { configuration }));
        self
    }
}

impl<B: IConfigurationBuilder + ?Sized> ChainedBuilderExtensions for B {}
