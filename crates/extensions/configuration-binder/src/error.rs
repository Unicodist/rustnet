//! Binding errors.

use rustnet_system::{Exception, ExceptionKind};
use std::fmt;

/// A binding failure on its way out of serde, converted to an
/// `InvalidOperationException` at the API boundary.
#[derive(Debug)]
pub(crate) struct BindError {
    message: String,
    path: Option<String>,
    inner: Option<Exception>,
    located: bool,
    /// The value is empty, which this type cannot be made from.
    pub(crate) rejects_empty: bool,
}

impl BindError {
    /// `Failed to convert configuration value at '{path}' to type '{type}'.`
    pub(crate) fn conversion(path: &str, type_name: &str, detail: impl fmt::Display) -> Self {
        Self {
            message: format!("Failed to convert configuration value at '{path}' to type '{type_name}'."),
            path: Some(path.to_owned()),
            inner: Some(Exception::format(detail.to_string())),
            located: true,
            rejects_empty: false,
        }
    }

    pub(crate) fn unknown(path: &str, type_name: &str, keys: &[String]) -> Self {
        Self {
            message: format!(
                "'ErrorOnUnknownConfiguration' was set on the provided BinderOptions, but the following properties were not found on the instance of {type_name}: '{}'",
                keys.join("', '")
            ),
            path: Some(path.to_owned()),
            inner: None,
            located: true,
            rejects_empty: false,
        }
    }

    /// Marks a failure as caused by an empty value, if `empty`.
    pub(crate) fn rejects_empty(mut self, empty: bool) -> Self {
        self.rejects_empty = empty;
        self
    }

    pub(crate) fn message(&self) -> &str {
        &self.message
    }

    /// Appends an explanation to the message.
    pub(crate) fn with_hint(mut self, hint: &str) -> Self {
        self.message = format!("{} ({hint})", self.message);
        self
    }

    /// Attaches the path where an unlocated error (from a serde visitor,
    /// such as a missing field) happened.
    pub(crate) fn at(mut self, path: &str) -> Self {
        if !self.located {
            self.path = Some(path.to_owned());
            self.located = true;
        }
        self
    }

    pub(crate) fn into_exception(self) -> Exception {
        let message = match (&self.path, self.inner.is_some() || self.message.starts_with('\'')) {
            (Some(path), false) if !path.is_empty() => {
                format!("Failed to bind configuration at '{path}': {}", self.message)
            }
            _ => self.message,
        };
        let ex = Exception::of_kind(ExceptionKind::InvalidOperationException, message);
        match self.inner {
            Some(inner) => ex.with_inner(inner),
            None => ex,
        }
    }
}

impl fmt::Display for BindError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for BindError {}

impl serde::de::Error for BindError {
    fn custom<T: fmt::Display>(msg: T) -> Self {
        Self { message: msg.to_string(), path: None, inner: None, located: false, rejects_empty: false }
    }
}

impl serde::ser::Error for BindError {
    fn custom<T: fmt::Display>(msg: T) -> Self {
        <Self as serde::de::Error>::custom(msg)
    }
}
