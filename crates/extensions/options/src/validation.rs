//! `ValidateOptionsResult`, its builder, and `OptionsValidationException`.

use rustnet_system::{Exception, ExceptionKind};
use std::fmt;

/// `ValidateOptionsResult`: the outcome of [`IValidateOptions::validate`](crate::IValidateOptions::validate).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ValidateOptionsResult {
    /// `ValidateOptionsResult.Skip`: the validator does not apply to this
    /// name.
    Skip,
    /// `ValidateOptionsResult.Success`
    Success,
    /// `ValidateOptionsResult.Fail(failures)`
    Fail(Vec<String>),
}

impl ValidateOptionsResult {
    /// `ValidateOptionsResult.Fail(failureMessage)`
    pub fn fail(failure_message: impl Into<String>) -> Self {
        Self::Fail(vec![failure_message.into()])
    }

    /// `ValidateOptionsResult.Fail(failures)`
    pub fn fail_many<I: IntoIterator<Item = S>, S: Into<String>>(failures: I) -> Self {
        Self::Fail(failures.into_iter().map(Into::into).collect())
    }

    /// `Succeeded`
    pub fn succeeded(&self) -> bool {
        matches!(self, Self::Success)
    }

    /// `Skipped`
    pub fn skipped(&self) -> bool {
        matches!(self, Self::Skip)
    }

    /// `Failed`
    pub fn failed(&self) -> bool {
        matches!(self, Self::Fail(_))
    }

    /// `Failures`: empty unless failed.
    pub fn failures(&self) -> &[String] {
        match self {
            Self::Fail(f) => f,
            _ => &[],
        }
    }

    /// `FailureMessage`: the failures joined with `"; "`, or `None` unless
    /// failed.
    pub fn failure_message(&self) -> Option<String> {
        match self {
            Self::Fail(f) => Some(f.join("; ")),
            _ => None,
        }
    }
}

/// `ValidateOptionsResultBuilder`: collects errors from several checks
/// into one [`ValidateOptionsResult`].
///
/// ```
/// use rustnet_extensions_options::{ValidateOptionsResult, ValidateOptionsResultBuilder};
///
/// let mut builder = ValidateOptionsResultBuilder::new();
/// builder.add_error("must be positive", Some("Port"));
/// builder.add_result(ValidateOptionsResult::fail("host is required"));
/// assert_eq!(
///     builder.build().failure_message().unwrap(),
///     "Property Port: must be positive; host is required"
/// );
/// ```
#[derive(Debug, Clone, Default)]
pub struct ValidateOptionsResultBuilder {
    errors: Vec<String>,
}

impl ValidateOptionsResultBuilder {
    /// `new ValidateOptionsResultBuilder()`
    pub fn new() -> Self {
        Self::default()
    }

    /// `AddError(error, propertyName)`
    pub fn add_error(&mut self, error: impl Into<String>, property_name: Option<&str>) -> &mut Self {
        let error = error.into();
        self.errors.push(match property_name {
            Some(property) => format!("Property {property}: {error}"),
            None => error,
        });
        self
    }

    /// `AddResult(result)`: keeps the failures of a failed result.
    pub fn add_result(&mut self, result: ValidateOptionsResult) -> &mut Self {
        if let ValidateOptionsResult::Fail(failures) = result {
            self.errors.extend(failures);
        }
        self
    }

    /// `AddResults(results)`
    pub fn add_results<I: IntoIterator<Item = ValidateOptionsResult>>(&mut self, results: I) -> &mut Self {
        for r in results {
            self.add_result(r);
        }
        self
    }

    /// `Clear()`
    pub fn clear(&mut self) {
        self.errors.clear();
    }

    /// `Build()`: `Success` when no error was added.
    pub fn build(&self) -> ValidateOptionsResult {
        if self.errors.is_empty() {
            ValidateOptionsResult::Success
        } else {
            ValidateOptionsResult::Fail(self.errors.clone())
        }
    }
}

/// `OptionsValidationException`: raised when options fail validation.
///
/// rustnet errors are [`Exception`]s, so this converts into one whose kind
/// is `ExceptionKind::Custom("Microsoft.Extensions.Options.OptionsValidationException")`
/// and whose message is the failures joined with `"; "`, as in .NET. Get the
/// structured form back with [`OptionsValidationException::from_exception`].
///
/// ```
/// use rustnet_extensions_options::OptionsValidationException;
///
/// let ex: rustnet_system::Exception =
///     OptionsValidationException::new("", "MyOptions", vec!["Port must be positive".into()]).into();
/// assert!(OptionsValidationException::is(&ex));
/// assert_eq!(ex.message(), "Port must be positive");
/// let parsed = OptionsValidationException::from_exception(&ex).unwrap();
/// assert_eq!(parsed.failures(), ["Port must be positive"]);
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OptionsValidationException {
    options_name: String,
    options_type: String,
    failures: Vec<String>,
}

const NAME_KEY: &str = "OptionsName";
const TYPE_KEY: &str = "OptionsType";
const FAILURE_KEY: &str = "Failure";

impl OptionsValidationException {
    /// The .NET type name, used as the exception kind.
    pub const FULL_NAME: &'static str = "Microsoft.Extensions.Options.OptionsValidationException";

    /// `new OptionsValidationException(optionsName, optionsType, failureMessages)`
    pub fn new(options_name: impl Into<String>, options_type: impl Into<String>, failures: Vec<String>) -> Self {
        Self { options_name: options_name.into(), options_type: options_type.into(), failures }
    }

    /// The exception kind of an `OptionsValidationException`.
    pub fn kind() -> ExceptionKind {
        ExceptionKind::Custom(Self::FULL_NAME.to_owned())
    }

    /// Whether `ex` is an `OptionsValidationException`
    /// (`catch (OptionsValidationException)`).
    pub fn is(ex: &Exception) -> bool {
        ex.kind().full_name() == Self::FULL_NAME
    }

    /// The structured exception, if `ex` is one.
    pub fn from_exception(ex: &Exception) -> Option<Self> {
        if !Self::is(ex) {
            return None;
        }
        let mut result = Self::new("", "", Vec::new());
        for (key, value) in ex.data() {
            match key.as_str() {
                NAME_KEY => result.options_name.clone_from(value),
                TYPE_KEY => result.options_type.clone_from(value),
                FAILURE_KEY => result.failures.push(value.clone()),
                _ => {}
            }
        }
        Some(result)
    }

    /// `OptionsName`
    pub fn options_name(&self) -> &str {
        &self.options_name
    }

    /// `OptionsType`: the Rust type name of the options.
    pub fn options_type(&self) -> &str {
        &self.options_type
    }

    /// `Failures`
    pub fn failures(&self) -> &[String] {
        &self.failures
    }

    /// `Message`: the failures joined with `"; "`.
    pub fn message(&self) -> String {
        self.failures.join("; ")
    }
}

impl fmt::Display for OptionsValidationException {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", Self::FULL_NAME, self.message())
    }
}

impl From<OptionsValidationException> for Exception {
    fn from(value: OptionsValidationException) -> Self {
        let mut ex = Exception::of_kind(OptionsValidationException::kind(), value.message())
            .with_data(NAME_KEY, value.options_name)
            .with_data(TYPE_KEY, value.options_type);
        for failure in value.failures {
            ex = ex.with_data(FAILURE_KEY, failure);
        }
        ex
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn result_properties() {
        assert!(ValidateOptionsResult::Success.succeeded());
        assert!(ValidateOptionsResult::Skip.skipped());
        let f = ValidateOptionsResult::fail_many(["a", "b"]);
        assert!(f.failed() && !f.succeeded() && !f.skipped());
        assert_eq!(f.failure_message().as_deref(), Some("a; b"));
        assert_eq!(f.failures(), ["a", "b"]);
        assert_eq!(ValidateOptionsResult::Success.failure_message(), None);
        assert!(ValidateOptionsResult::Skip.failures().is_empty());
    }

    #[test]
    fn builder() {
        let mut b = ValidateOptionsResultBuilder::new();
        assert_eq!(b.build(), ValidateOptionsResult::Success);
        b.add_results([ValidateOptionsResult::Skip, ValidateOptionsResult::Success, ValidateOptionsResult::fail("x")]);
        b.add_error("y", None);
        assert_eq!(b.build(), ValidateOptionsResult::fail_many(["x", "y"]));
        b.clear();
        assert!(b.build().succeeded());
    }

    #[test]
    fn exception_round_trip() {
        let original = OptionsValidationException::new("named", "app::Smtp", vec!["a".into(), "b".into()]);
        let ex: Exception = original.clone().into();
        assert_eq!(ex.message(), "a; b");
        assert_eq!(ex.kind().name(), "OptionsValidationException");
        assert!(ex.is(&ExceptionKind::Exception));
        assert_eq!(OptionsValidationException::from_exception(&ex), Some(original.clone()));
        assert_eq!(original.to_string(), "Microsoft.Extensions.Options.OptionsValidationException: a; b");
        assert_eq!(OptionsValidationException::from_exception(&Exception::new("x")), None);
    }
}
