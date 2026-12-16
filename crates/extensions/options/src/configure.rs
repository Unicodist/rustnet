//! The closure-backed `IConfigureOptions`, `IPostConfigureOptions` and
//! `IValidateOptions` implementations.

use crate::{IConfigureOptions, IPostConfigureOptions, IValidateOptions, Options, ValidateOptionsResult};
use rustnet_system::Result;
use std::fmt;
use std::marker::PhantomData;

fn applies(registered: Option<&str>, requested: &str) -> bool {
    registered.is_none_or(|n| n == requested)
}

/// `ConfigureNamedOptions<TOptions>`: runs an action on the options named
/// `name`, or on every named instance when `name` is `None`
/// (`ConfigureAll`).
pub struct ConfigureNamedOptions<T, F> {
    name: Option<String>,
    action: F,
    _options: PhantomData<fn(&mut T)>,
}

impl<T, F: Fn(&mut T) + Send + Sync> ConfigureNamedOptions<T, F> {
    /// `new ConfigureNamedOptions<TOptions>(name, action)`
    pub fn new(name: Option<String>, action: F) -> Self {
        Self { name, action, _options: PhantomData }
    }

    /// `Name`: `None` configures every instance.
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }
}

impl<T, F: Fn(&mut T) + Send + Sync> IConfigureOptions<T> for ConfigureNamedOptions<T, F> {
    /// `Configure(options)`: the default name.
    fn configure(&self, options: &mut T) -> Result<()> {
        self.configure_named(Options::DEFAULT_NAME, options)
    }

    fn configure_named(&self, name: &str, options: &mut T) -> Result<()> {
        if applies(self.name.as_deref(), name) {
            (self.action)(options);
        }
        Ok(())
    }
}

impl<T, F> fmt::Debug for ConfigureNamedOptions<T, F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConfigureNamedOptions").field("name", &self.name).finish_non_exhaustive()
    }
}

/// `PostConfigureOptions<TOptions>`: runs an action after all configuration,
/// on the options named `name`, or on every instance when `name` is `None`
/// (`PostConfigureAll`).
pub struct PostConfigureOptions<T, F> {
    name: Option<String>,
    action: F,
    _options: PhantomData<fn(&mut T)>,
}

impl<T, F: Fn(&mut T) + Send + Sync> PostConfigureOptions<T, F> {
    /// `new PostConfigureOptions<TOptions>(name, action)`
    pub fn new(name: Option<String>, action: F) -> Self {
        Self { name, action, _options: PhantomData }
    }

    /// `Name`: `None` post-configures every instance.
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }
}

impl<T, F: Fn(&mut T) + Send + Sync> IPostConfigureOptions<T> for PostConfigureOptions<T, F> {
    fn post_configure(&self, name: &str, options: &mut T) -> Result<()> {
        if applies(self.name.as_deref(), name) {
            (self.action)(options);
        }
        Ok(())
    }
}

impl<T, F> fmt::Debug for PostConfigureOptions<T, F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PostConfigureOptions").field("name", &self.name).finish_non_exhaustive()
    }
}

/// `ValidateOptions<TOptions>`: validates the options named `name` (or all
/// instances when `name` is `None`) with a predicate, failing with
/// `failure_message`. Other names are skipped.
pub struct ValidateOptions<T, F> {
    name: Option<String>,
    validation: F,
    failure_message: String,
    _options: PhantomData<fn(&T)>,
}

impl<T, F: Fn(&T) -> bool + Send + Sync> ValidateOptions<T, F> {
    /// `new ValidateOptions<TOptions>(name, validation, failureMessage)`
    pub fn new(name: Option<String>, validation: F, failure_message: impl Into<String>) -> Self {
        Self { name, validation, failure_message: failure_message.into(), _options: PhantomData }
    }

    /// `Name`
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    /// `FailureMessage`
    pub fn failure_message(&self) -> &str {
        &self.failure_message
    }
}

impl<T, F: Fn(&T) -> bool + Send + Sync> IValidateOptions<T> for ValidateOptions<T, F> {
    fn validate(&self, name: &str, options: &T) -> ValidateOptionsResult {
        if !applies(self.name.as_deref(), name) {
            ValidateOptionsResult::Skip
        } else if (self.validation)(options) {
            ValidateOptionsResult::Success
        } else {
            ValidateOptionsResult::fail(self.failure_message.clone())
        }
    }
}

impl<T, F> fmt::Debug for ValidateOptions<T, F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ValidateOptions")
            .field("name", &self.name)
            .field("failure_message", &self.failure_message)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_configure_applies_only_to_its_name() {
        let c = ConfigureNamedOptions::new(Some("a".into()), |v: &mut i32| *v += 1);
        let mut v = 0;
        c.configure_named("a", &mut v).unwrap();
        c.configure_named("b", &mut v).unwrap();
        c.configure(&mut v).unwrap();
        assert_eq!(v, 1);
        assert_eq!(c.name(), Some("a"));
    }

    #[test]
    fn configure_all_applies_to_every_name() {
        let c = ConfigureNamedOptions::new(None, |v: &mut i32| *v += 1);
        let mut v = 0;
        c.configure_named("a", &mut v).unwrap();
        c.configure(&mut v).unwrap();
        assert_eq!(v, 2);
    }

    #[test]
    fn default_name_configure() {
        let c = ConfigureNamedOptions::new(Some(String::new()), |v: &mut i32| *v += 1);
        let mut v = 0;
        c.configure(&mut v).unwrap();
        c.configure_named("x", &mut v).unwrap();
        assert_eq!(v, 1);
    }

    #[test]
    fn post_configure_and_validate() {
        let p = PostConfigureOptions::new(None, |v: &mut i32| *v *= 10);
        let mut v = 2;
        p.post_configure("any", &mut v).unwrap();
        assert_eq!(v, 20);

        let val = ValidateOptions::new(Some("x".into()), |v: &i32| *v > 0, "must be positive");
        assert_eq!(val.validate("y", &-1), ValidateOptionsResult::Skip);
        assert_eq!(val.validate("x", &1), ValidateOptionsResult::Success);
        assert_eq!(val.validate("x", &-1), ValidateOptionsResult::fail("must be positive"));
        assert_eq!(val.failure_message(), "must be positive");
    }
}
