//! `StartupValidator` and `StartupValidatorOptions`.

use crate::{IOptions, IStartupValidator};
use rustnet_system::{Exception, Result};
use std::any::TypeId;
use std::fmt;
use std::sync::Arc;

type Validator = Arc<dyn Fn() -> Result<()> + Send + Sync>;

/// `StartupValidatorOptions`: the options instances registered with
/// [`OptionsBuilder::validate_on_start`](crate::OptionsBuilder::validate_on_start).
#[derive(Default, Clone)]
pub struct StartupValidatorOptions {
    validators: Vec<((TypeId, String), Validator)>,
}

impl StartupValidatorOptions {
    /// Registers (or replaces) the validator for options type `type_id`
    /// named `name`.
    pub fn insert(&mut self, type_id: TypeId, name: String, validator: Validator) {
        let key = (type_id, name);
        match self.validators.iter_mut().find(|(k, _)| *k == key) {
            Some(slot) => slot.1 = validator,
            None => self.validators.push((key, validator)),
        }
    }

    /// How many options instances are validated on start.
    pub fn len(&self) -> usize {
        self.validators.len()
    }

    /// Whether nothing is validated on start.
    pub fn is_empty(&self) -> bool {
        self.validators.is_empty()
    }
}

impl fmt::Debug for StartupValidatorOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StartupValidatorOptions").field("validators", &self.validators.len()).finish()
    }
}

/// `StartupValidator`: the [`IStartupValidator`] registered by
/// `validate_on_start`. Builds every registered options instance and
/// reports all failures.
pub struct StartupValidator {
    options: Arc<dyn IOptions<StartupValidatorOptions>>,
}

impl StartupValidator {
    /// `new StartupValidator(validators)`
    pub fn new(options: Arc<dyn IOptions<StartupValidatorOptions>>) -> Self {
        Self { options }
    }
}

impl IStartupValidator for StartupValidator {
    fn validate(&self) -> Result<()> {
        let options = self.options.value()?;
        let mut errors: Vec<Exception> = options.validators.iter().filter_map(|(_, v)| v().err()).collect();
        match errors.len() {
            0 => Ok(()),
            1 => Err(errors.remove(0)),
            _ => {
                let details: Vec<String> = errors.iter().map(|e| format!("({})", e.message())).collect();
                Err(Exception::custom(
                    "System.AggregateException",
                    format!("One or more errors occurred. {}", details.join(" ")),
                )
                .with_inner(errors.remove(0)))
            }
        }
    }
}

impl fmt::Debug for StartupValidator {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StartupValidator").finish_non_exhaustive()
    }
}
