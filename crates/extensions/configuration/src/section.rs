//! `ConfigurationSection` and the tree walk shared by roots and sections.

use crate::key::Key;
use hashbrown::HashSet;
use rustnet_extensions_configuration_abstractions::{
    ConfigurationPath, IConfiguration, IConfigurationProvider, IConfigurationRoot, IConfigurationSection, combine_path,
};
use rustnet_extensions_primitives::IChangeToken;
use rustnet_system::{Exception, Result};
use std::fmt;
use std::sync::Arc;

/// `ConfigurationSection`: a view of the root at a path. Sections hold no
/// data: every read goes to the root's providers, so a section always
/// reflects the latest reload.
pub struct ConfigurationSection {
    root: Arc<dyn IConfigurationRoot>,
    path: String,
}

impl ConfigurationSection {
    /// `new ConfigurationSection(root, path)`
    pub fn new(root: Arc<dyn IConfigurationRoot>, path: impl Into<String>) -> Self {
        Self { root, path: path.into() }
    }
}

impl IConfiguration for ConfigurationSection {
    fn get(&self, key: &str) -> Option<String> {
        self.root.get(&ConfigurationPath::combine([self.path.as_str(), key]))
    }

    fn set(&self, key: &str, value: Option<&str>) -> Result<()> {
        self.root.set(&ConfigurationPath::combine([self.path.as_str(), key]), value)
    }

    fn get_section(&self, key: &str) -> Arc<dyn IConfigurationSection> {
        Arc::new(ConfigurationSection::new(self.root.clone(), ConfigurationPath::combine([self.path.as_str(), key])))
    }

    fn get_children(&self) -> Vec<Arc<dyn IConfigurationSection>> {
        children(&self.root, &self.root.providers(), Some(&self.path))
    }

    fn get_reload_token(&self) -> Arc<dyn IChangeToken> {
        self.root.get_reload_token()
    }

    fn as_section(&self) -> Option<&dyn IConfigurationSection> {
        Some(self)
    }
}

impl IConfigurationSection for ConfigurationSection {
    fn key(&self) -> &str {
        ConfigurationPath::get_section_key(&self.path)
    }

    fn path(&self) -> &str {
        &self.path
    }

    fn value(&self) -> Option<String> {
        self.root.get(&self.path)
    }

    fn set_value(&self, value: Option<&str>) -> Result<()> {
        self.root.set(&self.path, value)
    }
}

impl fmt::Debug for ConfigurationSection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConfigurationSection").field("path", &self.path).field("value", &self.value()).finish()
    }
}

/// The value of `key`: the last provider that has it wins, even when it
/// has it set to null.
pub(crate) fn get_value(providers: &[Arc<dyn IConfigurationProvider>], key: &str) -> Option<String> {
    providers.iter().rev().find_map(|p| p.try_get(key)).flatten()
}

/// Sets `key` in every provider.
pub(crate) fn set_value(providers: &[Arc<dyn IConfigurationProvider>], key: &str, value: Option<&str>) -> Result<()> {
    if providers.is_empty() {
        return Err(Exception::invalid_operation(
            "A configuration source is not registered. Please register one before setting a value.",
        ));
    }
    for p in providers {
        p.set(key, value);
    }
    Ok(())
}

/// `GetChildrenImplementation(root, path)`: every provider's child keys,
/// distinct ignoring case, in key order.
pub(crate) fn children(
    root: &Arc<dyn IConfigurationRoot>,
    providers: &[Arc<dyn IConfigurationProvider>],
    path: Option<&str>,
) -> Vec<Arc<dyn IConfigurationSection>> {
    let keys = providers.iter().fold(Vec::new(), |acc, p| p.get_child_keys(acc, path));
    let mut seen = HashSet::with_capacity(keys.len());
    keys.into_iter()
        .filter(|k| seen.insert(Key::from(k.as_str())))
        .map(|k| {
            Arc::new(ConfigurationSection::new(root.clone(), combine_path(path, &k))) as Arc<dyn IConfigurationSection>
        })
        .collect()
}
