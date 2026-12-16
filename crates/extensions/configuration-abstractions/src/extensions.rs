//! `ConfigurationExtensions`.

use crate::{ConfigurationPath, IConfiguration, IConfigurationSection};
use rustnet_system::{Exception, Result};
use std::sync::Arc;

/// `ConfigurationExtensions` and `ConfigurationRootExtensions`: helpers
/// available on every [`IConfiguration`] (sections included).
pub trait ConfigurationExtensions: IConfiguration {
    /// `GetConnectionString(name)`: `GetSection("ConnectionStrings")[name]`.
    fn get_connection_string(&self, name: &str) -> Option<String> {
        self.get_section("ConnectionStrings").get(name)
    }

    /// `GetRequiredSection(key)`: fails with `InvalidOperationException`
    /// when the section has no value and no children.
    fn get_required_section(&self, key: &str) -> Result<Arc<dyn IConfigurationSection>> {
        let section = self.get_section(key);
        if section.exists() {
            Ok(section)
        } else {
            Err(Exception::invalid_operation(format!("Section '{}' not found in configuration.", section.path())))
        }
    }

    /// `Exists()`: whether this node has a value or children. On a root,
    /// whether it holds any value at all.
    fn exists(&self) -> bool {
        self.as_section().and_then(|s| s.value()).is_some() || !self.get_children().is_empty()
    }

    /// `AsEnumerable()`: every `(path, value)` pair below this node,
    /// depth-first in key order, including intermediate sections (whose
    /// value is usually `None`). For a section, the section itself comes first.
    fn as_enumerable(&self) -> Vec<(String, Option<String>)> {
        self.as_enumerable_with(false)
    }

    /// `AsEnumerable(makePathsRelative)`: with `true`, paths are relative
    /// to this node and the node itself is left out.
    fn as_enumerable_with(&self, make_paths_relative: bool) -> Vec<(String, Option<String>)> {
        let mut out = Vec::new();
        let section = self.as_section();
        let prefix_len = match section {
            Some(s) if make_paths_relative => s.path().len() + 1,
            _ => 0,
        };
        if let Some(s) = section.filter(|_| !make_paths_relative) {
            out.push((s.path().to_owned(), s.value()));
        }
        let mut stack: Vec<Arc<dyn IConfigurationSection>> = self.get_children();
        stack.reverse();
        while let Some(section) = stack.pop() {
            let path = section.path();
            out.push((path.get(prefix_len..).unwrap_or_default().to_owned(), section.value()));
            let mut children = section.get_children();
            children.reverse();
            stack.extend(children);
        }
        out
    }
}

impl<T: IConfiguration + ?Sized> ConfigurationExtensions for T {}
/// Joins `parent` and `key`, or returns `key` at the top level.
pub fn combine_path(parent: Option<&str>, key: &str) -> String {
    match parent {
        Some(p) => ConfigurationPath::combine([p, key]),
        None => key.to_owned(),
    }
}
