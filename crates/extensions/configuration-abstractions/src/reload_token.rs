//! `ConfigurationReloadToken`.

use rustnet_extensions_primitives::{CallbackRegistration, ChangeCallback, IChangeToken, TriggerChangeToken};

/// `ConfigurationReloadToken`: the change token providers and roots hand
/// out; [`on_reload`](Self::on_reload) fires it. A new token is created for
/// each reload.
#[derive(Debug, Default)]
pub struct ConfigurationReloadToken {
    trigger: TriggerChangeToken,
}

impl ConfigurationReloadToken {
    /// `new ConfigurationReloadToken()`
    pub fn new() -> Self {
        Self::default()
    }

    /// `OnReload()`: fires the token.
    pub fn on_reload(&self) {
        self.trigger.trigger();
    }
}

impl IChangeToken for ConfigurationReloadToken {
    fn has_changed(&self) -> bool {
        self.trigger.has_changed()
    }
    fn active_change_callbacks(&self) -> bool {
        true
    }
    fn register_change_callback(&self, callback: ChangeCallback) -> CallbackRegistration {
        self.trigger.register_change_callback(callback)
    }
}
