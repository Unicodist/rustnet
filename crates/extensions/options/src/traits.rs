//! The `Microsoft.Extensions.Options` interfaces.

use crate::ValidateOptionsResult;
use rustnet_extensions_primitives::{CallbackRegistration, IChangeToken};
use rustnet_system::Result;
use std::sync::Arc;

/// `IOptions<TOptions>`: the options for the default name, created once
/// and cached for the lifetime of the application.
///
/// Registered as a singleton. Inject it as `Arc<dyn IOptions<T>>`.
pub trait IOptions<T: Send + Sync + 'static>: Send + Sync {
    /// `Value`: the configured instance.
    ///
    /// Fails with `OptionsValidationException` when validation fails, or
    /// with whatever a configure callback reported. Failures are not
    /// cached: the next call tries again.
    fn value(&self) -> Result<Arc<T>>;
}

/// `IOptionsSnapshot<TOptions>`: options computed once per scope (per
/// request), so they reflect configuration reloads between scopes.
///
/// Registered as scoped. Inject it as `Arc<dyn IOptionsSnapshot<T>>`.
pub trait IOptionsSnapshot<T: Send + Sync + 'static>: IOptions<T> {
    /// `Get(name)`: the named options instance.
    fn get(&self, name: &str) -> Result<Arc<T>>;
}

/// A listener passed to [`IOptionsMonitor::on_change`]: receives the new
/// options and their name.
pub type OptionsChangeListener<T> = Box<dyn Fn(Arc<T>, &str) + Send + Sync + 'static>;

/// `IOptionsMonitor<TOptions>`: always-current options, recomputed when a
/// registered [`IOptionsChangeTokenSource`] (such as a reloaded
/// configuration section) reports a change.
///
/// Registered as a singleton. Inject it as `Arc<dyn IOptionsMonitor<T>>`.
pub trait IOptionsMonitor<T: Send + Sync + 'static>: Send + Sync {
    /// `CurrentValue`: the current options for the default name.
    fn current_value(&self) -> Result<Arc<T>>;

    /// `Get(name)`: the current named options.
    fn get(&self, name: &str) -> Result<Arc<T>>;

    /// `OnChange(listener)`: runs `listener` with the recomputed options
    /// whenever they change. Dispose the returned registration to stop.
    ///
    /// When recomputing fails (for example, a reloaded value no longer
    /// validates), listeners are not called for that change; the next
    /// `get`/`current_value` reports the error.
    fn on_change(&self, listener: OptionsChangeListener<T>) -> CallbackRegistration;
}

/// `IConfigureOptions<TOptions>` and `IConfigureNamedOptions<TOptions>`:
/// configures an options instance before it is used.
///
/// .NET has two interfaces and the factory checks which one a setup
/// implements. A `dyn` trait object cannot be queried that way, so here
/// the named form is a provided method: implement
/// [`configure`](Self::configure) for unnamed setups, and override
/// [`configure_named`](Self::configure_named) for named ones.
///
/// Register implementations as `dyn IConfigureOptions<T>` services
/// (usually through `services.configure::<T>(...)`).
pub trait IConfigureOptions<T>: Send + Sync {
    /// `Configure(options)`: configures the default-named instance.
    fn configure(&self, options: &mut T) -> Result<()>;

    /// `IConfigureNamedOptions.Configure(name, options)`. The default runs
    /// [`configure`](Self::configure) for the default name only, which is
    /// what .NET's `OptionsFactory` does for setups that are not named.
    fn configure_named(&self, name: &str, options: &mut T) -> Result<()> {
        if name == crate::Options::DEFAULT_NAME { self.configure(options) } else { Ok(()) }
    }
}

/// `IPostConfigureOptions<TOptions>`: runs after every
/// [`IConfigureOptions`], for defaults that depend on the configured values.
pub trait IPostConfigureOptions<T>: Send + Sync {
    /// `PostConfigure(name, options)`
    fn post_configure(&self, name: &str, options: &mut T) -> Result<()>;
}

/// `IValidateOptions<TOptions>`: validates a configured instance.
pub trait IValidateOptions<T>: Send + Sync {
    /// `Validate(name, options)`
    fn validate(&self, name: &str, options: &T) -> ValidateOptionsResult;
}

/// `IOptionsFactory<TOptions>`: creates configured, validated instances.
pub trait IOptionsFactory<T>: Send + Sync {
    /// `Create(name)`
    fn create(&self, name: &str) -> Result<T>;
}

/// `IOptionsMonitorCache<TOptions>`: the named-instance cache behind
/// [`IOptionsMonitor`]. Remove an entry to force it to be recomputed.
pub trait IOptionsMonitorCache<T: Send + Sync + 'static>: Send + Sync {
    /// `GetOrAdd(name, createOptions)`: the cached instance, or the result
    /// of `create`, which is cached when it succeeds.
    fn get_or_add(&self, name: &str, create: &mut dyn FnMut() -> Result<T>) -> Result<Arc<T>>;

    /// `TryAdd(name, options)`: `false` if `name` is already cached.
    fn try_add(&self, name: &str, options: Arc<T>) -> bool;

    /// `TryRemove(name)`: `false` if `name` was not cached.
    fn try_remove(&self, name: &str) -> bool;

    /// `Clear()`
    fn clear(&self);
}

/// `IOptionsChangeTokenSource<TOptions>`: tells [`IOptionsMonitor`] when
/// the options named [`name`](Self::name) must be recomputed.
pub trait IOptionsChangeTokenSource<T>: Send + Sync {
    /// `Name`: the options instance this source invalidates.
    fn name(&self) -> &str;

    /// `GetChangeToken()`: a token that fires on the next change.
    fn get_change_token(&self) -> Arc<dyn IChangeToken>;
}

/// `IStartupValidator`: validates every options instance registered with
/// [`OptionsBuilder::validate_on_start`](crate::OptionsBuilder::validate_on_start).
/// The generic host calls it before starting hosted services.
pub trait IStartupValidator: Send + Sync {
    /// `Validate()`: fails with the validation error, or an
    /// `AggregateException` when several instances fail.
    fn validate(&self) -> Result<()>;
}
