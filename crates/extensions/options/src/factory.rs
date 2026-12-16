//! `OptionsFactory<TOptions>`.

use crate::{
    IConfigureOptions, IOptionsFactory, IPostConfigureOptions, IValidateOptions, OptionsValidationException,
    ValidateOptionsResult,
};
use rustnet_system::Result;
use std::fmt;
use std::sync::Arc;

/// `OptionsFactory<TOptions>`: creates an instance with `T::default()`,
/// then runs every [`IConfigureOptions`], every [`IPostConfigureOptions`]
/// and every [`IValidateOptions`], in registration order.
///
/// Validation failures from all validators are collected into one
/// `OptionsValidationException`.
pub struct OptionsFactory<T> {
    setups: Vec<Arc<dyn IConfigureOptions<T>>>,
    post_configures: Vec<Arc<dyn IPostConfigureOptions<T>>>,
    validations: Vec<Arc<dyn IValidateOptions<T>>>,
}

impl<T> OptionsFactory<T> {
    /// `new OptionsFactory<TOptions>(setups, postConfigures, validations)`
    pub fn new(
        setups: Vec<Arc<dyn IConfigureOptions<T>>>,
        post_configures: Vec<Arc<dyn IPostConfigureOptions<T>>>,
        validations: Vec<Arc<dyn IValidateOptions<T>>>,
    ) -> Self {
        Self { setups, post_configures, validations }
    }
}

impl<T: Default + Send + Sync + 'static> OptionsFactory<T> {
    /// `CreateInstance(name)`: the unconfigured instance.
    fn create_instance(&self, _name: &str) -> T {
        T::default()
    }
}

impl<T: Default + Send + Sync + 'static> IOptionsFactory<T> for OptionsFactory<T> {
    fn create(&self, name: &str) -> Result<T> {
        let mut options = self.create_instance(name);
        for setup in &self.setups {
            setup.configure_named(name, &mut options)?;
        }
        for post in &self.post_configures {
            post.post_configure(name, &mut options)?;
        }
        if !self.validations.is_empty() {
            let mut failures = Vec::new();
            for validate in &self.validations {
                if let ValidateOptionsResult::Fail(f) = validate.validate(name, &options) {
                    failures.extend(f);
                }
            }
            if !failures.is_empty() {
                return Err(OptionsValidationException::new(name, std::any::type_name::<T>(), failures).into());
            }
        }
        Ok(options)
    }
}

impl<T> fmt::Debug for OptionsFactory<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OptionsFactory")
            .field("setups", &self.setups.len())
            .field("post_configures", &self.post_configures.len())
            .field("validations", &self.validations.len())
            .finish()
    }
}
