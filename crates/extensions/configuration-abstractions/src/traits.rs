//! The configuration interfaces.

use rustnet_extensions_primitives::IChangeToken;
use rustnet_system::Result;
use std::any::Any;
use std::sync::Arc;

/// `IConfiguration`: a set of key/value settings, addressed by
/// `:`-delimited, case-insensitive keys.
///
/// Values are strings, as in .NET; bind them to typed structs with the
/// binder crate (`configuration.get::<T>()`, `bind`).
pub trait IConfiguration: Send + Sync + AsConfiguration {
    /// `this[key]` (get): the value, or `None` when no provider has it.
    fn get(&self, key: &str) -> Option<String>;

    /// `this[key]` (set): sets the value in every provider. Fails with
    /// `InvalidOperationException` when there is no provider to set it in.
    fn set(&self, key: &str, value: Option<&str>) -> Result<()>;

    /// `GetSection(key)`: the subsection at `key`. Never fails: a section
    /// that does not exist is empty (check with
    /// [`exists`](crate::ConfigurationExtensions::exists)).
    fn get_section(&self, key: &str) -> Arc<dyn IConfigurationSection>;

    /// `GetChildren()`: the immediate subsections, ordered by key (numeric
    /// keys numerically, others ordinal ignoring case).
    fn get_children(&self) -> Vec<Arc<dyn IConfigurationSection>>;

    /// `GetReloadToken()`: fires when the configuration is reloaded.
    fn get_reload_token(&self) -> Arc<dyn IChangeToken>;

    /// This node as a section (`this as IConfigurationSection`), or `None`
    /// for a root. Section implementations return `Some(self)`.
    fn as_section(&self) -> Option<&dyn IConfigurationSection> {
        None
    }
}

/// Views any configuration object (including `dyn IConfigurationSection`
/// and `dyn IConfigurationRoot`) as `dyn IConfiguration`.
///
/// Implemented automatically for every `IConfiguration` type; it stands in
/// for trait upcasting, which needs Rust 1.86 (this library supports 1.85).
pub trait AsConfiguration {
    /// `self as IConfiguration`
    fn upcast_configuration(&self) -> &dyn IConfiguration;

    /// `Arc<Self>` as `Arc<dyn IConfiguration>`.
    fn upcast_configuration_arc(self: Arc<Self>) -> Arc<dyn IConfiguration>;
}

impl<T: IConfiguration + 'static> AsConfiguration for T {
    #[inline]
    fn upcast_configuration(&self) -> &dyn IConfiguration {
        self
    }

    #[inline]
    fn upcast_configuration_arc(self: Arc<Self>) -> Arc<dyn IConfiguration> {
        self
    }
}

/// `IConfigurationSection`: a node of the configuration tree.
pub trait IConfigurationSection: IConfiguration {
    /// `Key`: the last segment of [`path`](Self::path).
    fn key(&self) -> &str;

    /// `Path`: the full path from the root.
    fn path(&self) -> &str;

    /// `Value` (get)
    fn value(&self) -> Option<String>;

    /// `Value` (set)
    fn set_value(&self, value: Option<&str>) -> Result<()>;
}

/// `IConfigurationRoot`: the root of a configuration tree built from
/// providers.
pub trait IConfigurationRoot: IConfiguration {
    /// `Reload()`: reloads every provider, then fires the reload token.
    fn reload(&self) -> Result<()>;

    /// `Providers`, in the order they were added (later ones win).
    fn providers(&self) -> Vec<Arc<dyn IConfigurationProvider>>;
}

/// `IConfigurationProvider`: a source of key/value pairs (JSON file,
/// environment variables, command line, in-memory, ...).
///
/// Methods take `&self`: providers are shared by the root and reload
/// concurrently, so they keep their data behind a lock. The
/// `ConfigurationProvider` type in the implementation crate does this for
/// you.
pub trait IConfigurationProvider: Send + Sync {
    /// `TryGet(key, out value)`: `None` when this provider does not have
    /// `key`, `Some(None)` when it has the key set to null.
    ///
    /// A provider that has the key, even as null, hides the value of every
    /// earlier provider, as in .NET (a `null` in `appsettings.Production.json`
    /// clears the value from `appsettings.json`).
    fn try_get(&self, key: &str) -> Option<Option<String>>;

    /// `Set(key, value)`
    fn set(&self, key: &str, value: Option<&str>);

    /// `GetReloadToken()`: fires after this provider reloads.
    fn get_reload_token(&self) -> Arc<dyn IChangeToken>;

    /// `Load()`: (re)loads the data from the source.
    fn load(&self) -> Result<()>;

    /// `GetChildKeys(earlierKeys, parentPath)`: this provider's immediate
    /// child keys under `parent_path` (or the top level), appended to
    /// `earlier_keys` and sorted with the configuration key order.
    fn get_child_keys(&self, earlier_keys: Vec<String>, parent_path: Option<&str>) -> Vec<String>;

    /// A short description for diagnostics (`ToString()`), such as
    /// `"JsonConfigurationProvider for 'appsettings.json' (Optional)"`.
    fn display_name(&self) -> String {
        std::any::type_name::<Self>().rsplit("::").next().unwrap_or("ConfigurationProvider").to_owned()
    }
}

/// `IConfigurationSource`: describes a provider and builds it.
///
/// [`build`](Self::build) must not load the provider: the root calls
/// [`IConfigurationProvider::load`] once every source is built.
pub trait IConfigurationSource: Send + Sync {
    /// `Build(builder)`: creates the provider. `builder` gives access to
    /// shared [`property`](IConfigurationBuilder::property) values such as the
    /// base path for files.
    fn build(&self, builder: &dyn IConfigurationBuilder) -> Result<Arc<dyn IConfigurationProvider>>;
}

/// The value type of [`IConfigurationBuilder::property`].
pub type ConfigurationProperty = Arc<dyn Any + Send + Sync>;

/// `IConfigurationBuilder`: collects sources and builds an
/// [`IConfigurationRoot`] from them.
///
/// Provider packages add their `add_*` methods with an extension trait
/// implemented for every `B: IConfigurationBuilder + ?Sized`, the way .NET
/// adds extension methods to the interface.
pub trait IConfigurationBuilder: Send + Sync {
    /// `Properties[key]`: a value shared between sources (for example the
    /// file base path set by `set_base_path`).
    fn property(&self, key: &str) -> Option<ConfigurationProperty>;

    /// `Properties[key] = value`
    fn set_property(&mut self, key: &str, value: ConfigurationProperty);

    /// `Sources`, in the order they were added.
    fn sources(&self) -> Vec<Arc<dyn IConfigurationSource>>;

    /// `Add(source)`
    fn add_source(&mut self, source: Arc<dyn IConfigurationSource>);

    /// `Build()`: builds every source and loads every provider.
    fn build(&self) -> Result<Arc<dyn IConfigurationRoot>>;
}

impl std::fmt::Debug for dyn IConfigurationSection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IConfigurationSection").field("path", &self.path()).field("value", &self.value()).finish()
    }
}

impl std::fmt::Debug for dyn IConfiguration {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.as_section() {
            Some(s) => {
                f.debug_struct("IConfigurationSection").field("path", &s.path()).field("value", &s.value()).finish()
            }
            None => f.debug_struct("IConfiguration").finish_non_exhaustive(),
        }
    }
}

impl std::fmt::Debug for dyn IConfigurationRoot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IConfigurationRoot").field("providers", &self.providers().len()).finish()
    }
}

impl std::fmt::Debug for dyn IConfigurationProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.display_name())
    }
}
