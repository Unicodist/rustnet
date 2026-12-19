//! `ConfigurationRoot`.

use crate::ConfigurationSection;
use crate::section::{children, get_value, set_value};
use rustnet_extensions_configuration_abstractions::{
    ConfigurationReloadToken, IConfiguration, IConfigurationProvider, IConfigurationRoot, IConfigurationSection,
};
use rustnet_extensions_primitives::{CallbackRegistration, ChangeToken, IChangeToken};
use rustnet_system::{IDisposable, Result};
use std::fmt;
use std::sync::{Arc, Mutex, PoisonError, Weak};

/// `ConfigurationRoot`: the configuration built by
/// [`ConfigurationBuilder::build`](crate::ConfigurationBuilder::build).
///
/// Reads ask the providers from last to first, so later sources override
/// earlier ones. When any provider reloads, the root's reload token fires.
pub struct ConfigurationRoot {
    me: Weak<ConfigurationRoot>,
    providers: Vec<Arc<dyn IConfigurationProvider>>,
    reload_token: Mutex<Arc<ConfigurationReloadToken>>,
    registrations: Mutex<Vec<CallbackRegistration>>,
}

impl ConfigurationRoot {
    /// `new ConfigurationRoot(providers)`: loads every provider and starts
    /// listening for their reloads.
    pub fn new(providers: Vec<Arc<dyn IConfigurationProvider>>) -> Result<Arc<Self>> {
        for p in &providers {
            p.load()?;
        }
        let root = Arc::new_cyclic(|me| Self {
            me: me.clone(),
            providers,
            reload_token: Mutex::new(Arc::new(ConfigurationReloadToken::new())),
            registrations: Mutex::new(Vec::new()),
        });
        let registrations = root
            .providers
            .iter()
            .map(|p| {
                let (producer, me) = (p.clone(), root.me.clone());
                ChangeToken::on_change(
                    move || Some(producer.get_reload_token()),
                    move || {
                        if let Some(root) = me.upgrade() {
                            root.raise_changed();
                        }
                    },
                )
            })
            .collect();
        *root.registrations.lock().unwrap_or_else(PoisonError::into_inner) = registrations;
        Ok(root)
    }

    fn this(&self) -> Arc<dyn IConfigurationRoot> {
        self.me.upgrade().expect("a ConfigurationRoot is always owned by an Arc")
    }

    fn raise_changed(&self) {
        let previous = std::mem::replace(
            &mut *self.reload_token.lock().unwrap_or_else(PoisonError::into_inner),
            Arc::new(ConfigurationReloadToken::new()),
        );
        previous.on_reload();
    }
}

impl IConfiguration for ConfigurationRoot {
    fn get(&self, key: &str) -> Option<String> {
        get_value(&self.providers, key)
    }

    fn set(&self, key: &str, value: Option<&str>) -> Result<()> {
        set_value(&self.providers, key, value)
    }

    fn get_section(&self, key: &str) -> Arc<dyn IConfigurationSection> {
        Arc::new(ConfigurationSection::new(self.this(), key))
    }

    fn get_children(&self) -> Vec<Arc<dyn IConfigurationSection>> {
        children(&self.this(), &self.providers, None)
    }

    fn get_reload_token(&self) -> Arc<dyn IChangeToken> {
        self.reload_token.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

impl IConfigurationRoot for ConfigurationRoot {
    fn reload(&self) -> Result<()> {
        for p in &self.providers {
            p.load()?;
        }
        self.raise_changed();
        Ok(())
    }

    fn providers(&self) -> Vec<Arc<dyn IConfigurationProvider>> {
        self.providers.clone()
    }
}

impl Drop for ConfigurationRoot {
    /// `Dispose()`: stops listening to the providers.
    fn drop(&mut self) {
        for r in self.registrations.get_mut().unwrap_or_else(PoisonError::into_inner) {
            r.dispose();
        }
    }
}

impl fmt::Debug for ConfigurationRoot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConfigurationRoot")
            .field("providers", &self.providers.iter().map(|p| p.display_name()).collect::<Vec<_>>())
            .finish()
    }
}

/// `ConfigurationRootExtensions`
pub trait ConfigurationRootExtensions: IConfigurationRoot {
    /// `GetDebugView()`: every key with its value and the provider it came
    /// from, indented by depth, for diagnosing where a setting comes from.
    ///
    /// ```text
    /// Logging:
    ///   LogLevel:
    ///     Default=Information (JsonConfigurationProvider for 'appsettings.json' (Optional))
    /// ```
    fn get_debug_view(&self) -> String {
        let providers = self.providers();
        let mut out = String::new();
        let mut stack: Vec<(usize, Arc<dyn IConfigurationSection>)> =
            self.get_children().into_iter().rev().map(|s| (0, s)).collect();
        while let Some((depth, section)) = stack.pop() {
            for _ in 0..depth {
                out.push_str("  ");
            }
            let found = providers.iter().rev().find_map(|p| p.try_get(section.path()).map(|v| (v, p.display_name())));
            match found {
                Some((value, provider)) => {
                    out.push_str(&format!("{}={} ({})\n", section.key(), value.as_deref().unwrap_or(""), provider))
                }
                None => out.push_str(&format!("{}:\n", section.key())),
            }
            stack.extend(section.get_children().into_iter().rev().map(|s| (depth + 1, s)));
        }
        out
    }
}

impl<T: IConfigurationRoot + ?Sized> ConfigurationRootExtensions for T {}
