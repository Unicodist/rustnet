//! `FormattableString` and `params object[]`: SQL of the application with the
//! values for its parameters.

use std::borrow::Cow;
use std::fmt;
use std::sync::Arc;

use rustnet_system::{Exception, Result};

use crate::value::{DbValue, KeyPart, PropertyValue};

/// `FormattableString`: SQL with values, made by [`sql!`](crate::sql) as `$"..."`
/// makes one in C#. The values are sent as parameters and never become part of
/// the SQL.
///
/// Methods that take SQL want this type, so a text that was put together with
/// `format!` doesn't compile:
///
/// ```compile_fail
/// # use rustnet_entity_framework_core::FormattableSql;
/// fn execute(sql: FormattableSql) {}
/// # let name = "Robert'); DROP TABLE students;--";
/// execute(format!("DELETE FROM students WHERE name = '{name}'")); // error: expected `FormattableSql`
/// ```
#[derive(Clone, PartialEq)]
pub struct FormattableSql {
    format: Arc<str>,
    arguments: Arc<[DbValue]>,
}

/// A piece of [`FormattableSql`].
#[derive(Debug, Clone, PartialEq)]
pub enum SqlPart<'a> {
    /// SQL, as it is.
    Text(Cow<'a, str>),
    /// The place of the argument with this index.
    Argument(usize),
}

impl FormattableSql {
    /// `FormattableStringFactory.Create(format, arguments)`: SQL in which
    /// `{0}`, `{1}` and so on stand for the parameters. A brace is written
    /// twice: `{{` and `}}`. Mistakes in it are errors when the SQL runs.
    ///
    /// The text must never contain input of users, because it could contain
    /// other SQL. [`sql!`](crate::sql) makes that impossible.
    pub fn from_raw(format: impl Into<Arc<str>>, arguments: impl SqlParameters) -> Self {
        Self { format: format.into(), arguments: arguments.into_db_values().into() }
    }

    /// `Format`: the SQL, with `{0}` for the first argument.
    pub fn format(&self) -> &str {
        &self.format
    }

    /// `GetArguments()`: the values.
    pub fn arguments(&self) -> &[DbValue] {
        &self.arguments
    }

    /// The format taken apart, for database providers. An error if it isn't
    /// valid, or refers to an argument that doesn't exist.
    pub fn parts(&self) -> Result<Vec<SqlPart<'_>>> {
        let invalid = |position: usize, expected: &str| {
            Exception::format(format!(
                "Input string was not in a correct format. Failure to parse near offset {position}. {expected} In raw \
                 SQL, '{{0}}' stands for the first parameter, and a brace is written twice.",
            ))
        };
        let mut parts = Vec::new();
        let mut text = String::new();
        let mut rest = &*self.format;
        while let Some(index) = rest.find(['{', '}']) {
            let position = self.format.len() - rest.len() + index;
            let brace = &rest[index..=index];
            text.push_str(&rest[..index]);
            rest = &rest[index + 1..];
            if let Some(after) = rest.strip_prefix(brace) {
                text.push_str(brace);
                rest = after;
                continue;
            }
            if brace == "}" {
                return Err(invalid(position, "Unexpected closing brace without a corresponding opening brace."));
            }
            let end = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
            if end == 0 {
                return Err(invalid(position + 1, "Expected an ASCII digit."));
            }
            if !rest[end..].starts_with('}') {
                return Err(invalid(position + 1 + end, "Expected a closing brace."));
            }
            let argument = rest[..end].parse().ok().filter(|i| *i < self.arguments.len()).ok_or_else(|| {
                Exception::format(
                    "Index (zero based) must be greater than or equal to zero and less than the size of the argument \
                     list.",
                )
            })?;
            if !text.is_empty() {
                parts.push(SqlPart::Text(std::mem::take(&mut text).into()));
            }
            parts.push(SqlPart::Argument(argument));
            rest = &rest[end + 1..];
        }
        if parts.is_empty() && text.is_empty() {
            return Ok(vec![SqlPart::Text(rest.into())]);
        }
        text.push_str(rest);
        if !text.is_empty() {
            parts.push(SqlPart::Text(text.into()));
        }
        Ok(parts)
    }

    /// For `sql!`, which has checked the format.
    #[doc(hidden)]
    pub fn __new(format: &str, arguments: Vec<DbValue>) -> Self {
        Self { format: format.into(), arguments: arguments.into() }
    }
}

/// Doesn't show the values, which can be confidential.
impl fmt::Debug for FormattableSql {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FormattableSql")
            .field("format", &self.format)
            .field("arguments", &self.arguments.len())
            .finish()
    }
}

/// `params object[] parameters`: the values for `{0}`, `{1}` and so on in raw
/// SQL. A tuple such as `(name, 5)`, with a comma also for one value:
/// `(name,)`. `()` for none, and a `Vec<DbValue>` if the number isn't known
/// before.
#[diagnostic::on_unimplemented(
    message = "`{Self}` can't be used as the parameters of raw SQL",
    note = "use a tuple of values, such as `(name, 5)` or `(name,)`, or `()` for none"
)]
pub trait SqlParameters {
    /// The values in order.
    fn into_db_values(self) -> Vec<DbValue>;
}

impl SqlParameters for () {
    fn into_db_values(self) -> Vec<DbValue> {
        Vec::new()
    }
}

impl SqlParameters for Vec<DbValue> {
    fn into_db_values(self) -> Vec<DbValue> {
        self
    }
}

impl SqlParameters for &[DbValue] {
    fn into_db_values(self) -> Vec<DbValue> {
        self.to_vec()
    }
}

macro_rules! tuple_parameters {
    ($($name:ident)+) => {
        impl<$($name: KeyPart),+> SqlParameters for ($($name,)+) {
            #[allow(non_snake_case)]
            fn into_db_values(self) -> Vec<DbValue> {
                let ($($name,)+) = self;
                vec![$($name.into_db_value()),+]
            }
        }
    };
}
tuple_parameters!(A);
tuple_parameters!(A B);
tuple_parameters!(A B C);
tuple_parameters!(A B C D);
tuple_parameters!(A B C D E);
tuple_parameters!(A B C D E F);
tuple_parameters!(A B C D E F G);
tuple_parameters!(A B C D E F G H);
tuple_parameters!(A B C D E F G H I);
tuple_parameters!(A B C D E F G H I J);
tuple_parameters!(A B C D E F G H I J K);
tuple_parameters!(A B C D E F G H I J K L);

/// A value in [`sql!`](crate::sql): what a property of an entity can be, or a
/// reference to it. `T` tells the implementations apart.
#[doc(hidden)]
#[diagnostic::on_unimplemented(
    message = "`{Self}` can't be sent as a parameter of SQL",
    note = "use a type that a property of an entity can have"
)]
pub trait SqlArgument<T: ?Sized> {
    fn to_sql_argument(&self) -> DbValue;
}

impl<T: PropertyValue> SqlArgument<T> for T {
    fn to_sql_argument(&self) -> DbValue {
        self.to_db_value()
    }
}

impl<T: PropertyValue> SqlArgument<T> for &T {
    fn to_sql_argument(&self) -> DbValue {
        self.to_db_value()
    }
}

macro_rules! borrowed_arguments {
    ($($ty:ty => $target:ty: |$value:ident| $text:expr;)*) => {$(
        impl SqlArgument<$target> for $ty {
            fn to_sql_argument(&self) -> DbValue {
                let $value = self;
                $text
            }
        }
    )*};
}
borrowed_arguments! {
    str => String: |value| DbValue::String(value.to_owned());
    &str => String: |value| DbValue::String((*value).to_owned());
    &&str => String: |value| DbValue::String((**value).to_owned());
    Option<&str> => Option<String>: |value| value.map_or(DbValue::Null, |v| DbValue::String(v.to_owned()));
    &[u8] => Vec<u8>: |value| DbValue::Binary(value.to_vec());
    DbValue => DbValue: |value| value.clone();
    &DbValue => DbValue: |value| (*value).clone();
}

#[cfg(test)]
mod tests {
    use rustnet_system::ExceptionKind;

    use super::*;

    fn parts(format: &str, count: usize) -> Result<String> {
        let sql = FormattableSql::from_raw(format, vec![DbValue::Null; count]);
        let parts = sql.parts()?;
        Ok(parts.iter().map(|p| if let SqlPart::Text(t) = p { t.to_string() } else { format!("{p:?}") }).collect())
    }

    #[test]
    fn takes_formats_apart() {
        for (format, expected) in [
            ("", ""),
            ("SELECT 1", "SELECT 1"),
            ("a = {0}", "a = Argument(0)"),
            ("{1}{0} é {1}", "Argument(1)Argument(0) é Argument(1)"),
            ("{{0}} '{{}}' {0}", "{0} '{}' Argument(0)"),
            ("{{{0}}}", "{Argument(0)}"),
        ] {
            assert_eq!(parts(format, 2).unwrap(), expected, "{format}");
        }
        for (format, message) in [
            ("a { b", "offset 3. Expected an ASCII digit."),
            ("a {", "offset 3. Expected an ASCII digit."),
            ("{0", "offset 2. Expected a closing brace."),
            ("{0:N}", "offset 2. Expected a closing brace."),
            ("é } b", "offset 3. Unexpected closing brace"),
            ("{2}", "less than the size of the argument list"),
            ("{99999999999999999999999}", "less than the size of the argument list"),
        ] {
            let error = parts(format, 2).unwrap_err();
            assert_eq!(error.kind(), &ExceptionKind::FormatException);
            assert!(error.message().contains(message), "{format}: {}", error.message());
        }
    }
}
