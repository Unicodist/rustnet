//! `ConfigurationManager`.

use crate::ConfigurationSection;
use crate::section::{children, get_value, set_value};
use rustnet_extensions_configuration_abstractions::{
    ConfigurationProperty, ConfigurationReloadToken, IConfiguration, IConfigurationBuilder, IConfigurationProvider,
    IConfigurationRoot, IConfigurationSection, IConfigurationSource, IntoConfiguration,
};
use rustnet_extensions_primitives::{CallbackRegistration, ChangeToken, IChangeToken};
use rustnet_system::{Exception, IDisposable, Result};
use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex, PoisonError, RwLock, Weak};

/// `ConfigurationManager`: a builder and a root at once. Each source is
/// built and loaded as soon as it is added, so values are readable while
/// the app is still being configured. This is what the generic host uses
/// for `builder.configuration`.
///
/// It is a cheap handle: clones share the same configuration, and
/// [`as_configuration`](Self::as_configuration) gives the
/// `Arc<dyn IConfiguration>` to register in the container.
///
/// Adding a source never fails in the middle of a chain of `add_*` calls.
/// If building or loading a source fails, the error is kept and returned
/// by [`build`](IConfigurationBuilder::build) (which the host calls when
/// it is built), and the source is skipped.
///
/// ```
/// use rustnet_extensions_configuration::*;
///
/// let mut config = ConfigurationManager::new();
/// config.add_in_memory_collection([("Port", "80")]);
/// assert_eq!(config.get("Port").as_deref(), Some("80"));
/// config.add_in_memory_collection([("Port", "8080")]);
/// assert_eq!(config.get("Port").as_deref(), Some("8080"));
/// ```
#[derive(Clone)]
pub struct ConfigurationManager {
    inner: Arc<Inner>,
}

struct Inner {
    me: Weak<Inner>,
    sources: Mutex<Vec<Arc<dyn IConfigurationSource>>>,
    properties: Mutex<HashMap<String, ConfigurationProperty>>,
    providers: RwLock<Vec<Arc<dyn IConfigurationProvider>>>,
    registrations: Mutex<Vec<CallbackRegistration>>,
    reload_token: Mutex<Arc<ConfigurationReloadToken>>,
    errors: Mutex<Vec<Exception>>,
}

impl ConfigurationManager {
    /// `new ConfigurationManager()`
    pub fn new() -> Self {
        Self {
            inner: Arc::new_cyclic(|me| Inner {
                me: me.clone(),
                sources: Mutex::new(Vec::new()),
                properties: Mutex::new(HashMap::new()),
                providers: RwLock::new(Vec::new()),
                registrations: Mutex::new(Vec::new()),
                reload_token: Mutex::new(Arc::new(ConfigurationReloadToken::new())),
                errors: Mutex::new(Vec::new()),
            }),
        }
    }

    /// This configuration as an `Arc<dyn IConfiguration>`, for
    /// `services.add_singleton_instance(...)`.
    pub fn as_configuration(&self) -> Arc<dyn IConfiguration> {
        self.inner.clone()
    }

    /// This configuration as an `Arc<dyn IConfigurationRoot>`.
    pub fn as_configuration_root(&self) -> Arc<dyn IConfigurationRoot> {
        self.inner.clone()
    }

    /// `Sources.Clear()`: removes every source and provider.
    pub fn clear_sources(&mut self) {
        self.inner.sources.lock().unwrap_or_else(PoisonError::into_inner).clear();
        self.inner.errors.lock().unwrap_or_else(PoisonError::into_inner).clear();
        self.inner.replace_providers(Vec::new());
    }

    fn rebuild(&self) {
        let sources = self.inner.sources.lock().unwrap_or_else(PoisonError::into_inner).clone();
        let mut errors = Vec::new();
        let mut providers = Vec::new();
        for source in sources {
            match source.build(self).and_then(|p| p.load().map(|()| p)) {
                Ok(p) => providers.push(p),
                Err(e) => errors.push(e),
            }
        }
        *self.inner.errors.lock().unwrap_or_else(PoisonError::into_inner) = errors;
        self.inner.replace_providers(providers);
    }
}

impl Inner {
    fn this(&self) -> Arc<dyn IConfigurationRoot> {
        self.me.upgrade().expect("ConfigurationManager state is always owned by an Arc")
    }

    fn snapshot(&self) -> Vec<Arc<dyn IConfigurationProvider>> {
        self.providers.read().unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn listen(&self, provider: &Arc<dyn IConfigurationProvider>) -> CallbackRegistration {
        let (producer, me) = (provider.clone(), self.me.clone());
        ChangeToken::on_change(
            move || Some(producer.get_reload_token()),
            move || {
                if let Some(inner) = me.upgrade() {
                    inner.raise_changed();
                }
            },
        )
    }

    fn add_provider(&self, provider: Arc<dyn IConfigurationProvider>) {
        let registration = self.listen(&provider);
        self.providers.write().unwrap_or_else(PoisonError::into_inner).push(provider);
        self.registrations.lock().unwrap_or_else(PoisonError::into_inner).push(registration);
        self.raise_changed();
    }

    fn replace_providers(&self, providers: Vec<Arc<dyn IConfigurationProvider>>) {
        let registrations: Vec<_> = providers.iter().map(|p| self.listen(p)).collect();
        *self.providers.write().unwrap_or_else(PoisonError::into_inner) = providers;
        let old =
            std::mem::replace(&mut *self.registrations.lock().unwrap_or_else(PoisonError::into_inner), registrations);
        for mut r in old {
            r.dispose();
        }
        self.raise_changed();
    }

    fn raise_changed(&self) {
        let previous = std::mem::replace(
            &mut *self.reload_token.lock().unwrap_or_else(PoisonError::into_inner),
            Arc::new(ConfigurationReloadToken::new()),
        );
        previous.on_reload();
    }
}

impl Default for ConfigurationManager {
    fn default() -> Self {
        Self::new()
    }
}

impl IConfiguration for Inner {
    fn get(&self, key: &str) -> Option<String> {
        get_value(&self.providers.read().unwrap_or_else(PoisonError::into_inner), key)
    }

    fn set(&self, key: &str, value: Option<&str>) -> Result<()> {
        set_value(&self.providers.read().unwrap_or_else(PoisonError::into_inner), key, value)
    }

    fn get_section(&self, key: &str) -> Arc<dyn IConfigurationSection> {
        Arc::new(ConfigurationSection::new(self.this(), key))
    }

    fn get_children(&self) -> Vec<Arc<dyn IConfigurationSection>> {
        children(&self.this(), &self.snapshot(), None)
    }

    fn get_reload_token(&self) -> Arc<dyn IChangeToken> {
        self.reload_token.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

impl IConfigurationRoot for Inner {
    fn reload(&self) -> Result<()> {
        for p in self.snapshot() {
            p.load()?;
        }
        self.raise_changed();
        Ok(())
    }

    fn providers(&self) -> Vec<Arc<dyn IConfigurationProvider>> {
        self.snapshot()
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        for r in self.registrations.get_mut().unwrap_or_else(PoisonError::into_inner) {
            r.dispose();
        }
    }
}

impl IntoConfiguration for ConfigurationManager {
    fn into_configuration(self) -> Arc<dyn IConfiguration> {
        self.inner
    }
}

impl IntoConfiguration for &ConfigurationManager {
    fn into_configuration(self) -> Arc<dyn IConfiguration> {
        self.as_configuration()
    }
}

impl IConfiguration for ConfigurationManager {
    fn get(&self, key: &str) -> Option<String> {
        self.inner.get(key)
    }
    fn set(&self, key: &str, value: Option<&str>) -> Result<()> {
        self.inner.set(key, value)
    }
    fn get_section(&self, key: &str) -> Arc<dyn IConfigurationSection> {
        self.inner.get_section(key)
    }
    fn get_children(&self) -> Vec<Arc<dyn IConfigurationSection>> {
        self.inner.get_children()
    }
    fn get_reload_token(&self) -> Arc<dyn IChangeToken> {
        self.inner.get_reload_token()
    }
}

impl IConfigurationRoot for ConfigurationManager {
    fn reload(&self) -> Result<()> {
        self.inner.reload()
    }
    fn providers(&self) -> Vec<Arc<dyn IConfigurationProvider>> {
        self.inner.snapshot()
    }
}

impl IConfigurationBuilder for ConfigurationManager {
    fn property(&self, key: &str) -> Option<ConfigurationProperty> {
        self.inner.properties.lock().unwrap_or_else(PoisonError::into_inner).get(key).cloned()
    }

    /// Setting a property rebuilds every source, as in .NET, so sources
    /// that read it (such as the file base path) see the new value.
    fn set_property(&mut self, key: &str, value: ConfigurationProperty) {
        self.inner.properties.lock().unwrap_or_else(PoisonError::into_inner).insert(key.to_owned(), value);
        self.rebuild();
    }

    fn sources(&self) -> Vec<Arc<dyn IConfigurationSource>> {
        self.inner.sources.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn add_source(&mut self, source: Arc<dyn IConfigurationSource>) {
        self.inner.sources.lock().unwrap_or_else(PoisonError::into_inner).push(source.clone());
        match source.build(self).and_then(|p| p.load().map(|()| p)) {
            Ok(p) => self.inner.add_provider(p),
            Err(e) => self.inner.errors.lock().unwrap_or_else(PoisonError::into_inner).push(e),
        }
    }

    /// `Build()`: the manager itself, or the first error from adding a
    /// source.
    fn build(&self) -> Result<Arc<dyn IConfigurationRoot>> {
        if let Some(e) = self.inner.errors.lock().unwrap_or_else(PoisonError::into_inner).first() {
            return Err(e.clone());
        }
        Ok(self.as_configuration_root())
    }
}

impl fmt::Debug for ConfigurationManager {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConfigurationManager")
            .field("providers", &self.inner.snapshot().iter().map(|p| p.display_name()).collect::<Vec<_>>())
            .finish()
    }
}
