//! `SqliteException`

use rusqlite::ffi;
use rustnet_system::{Exception, ExceptionKind};

const ERROR_CODE: &str = "SqliteErrorCode";
const EXTENDED_ERROR_CODE: &str = "SqliteExtendedErrorCode";

/// `SqliteException`: what an error of SQLite says beyond its message. Its
/// kind is `DbException`.
///
/// ```
/// use rustnet_entity_framework_core_sqlite::SqliteExceptionExtensions;
/// use rustnet_system::Exception;
///
/// /// `catch (DbUpdateException e) when (e.InnerException is SqliteException { SqliteExtendedErrorCode: 2067 })`
/// fn is_unique_violation(error: &Exception) -> bool {
///     error.inner_exception().and_then(|e| e.sqlite_extended_error_code()) == Some(2067)
/// }
/// ```
pub trait SqliteExceptionExtensions {
    /// `SqliteErrorCode`, such as 19 for a constraint; see
    /// <https://www.sqlite.org/rescode.html>. `None` for other exceptions.
    fn sqlite_error_code(&self) -> Option<i32>;

    /// `SqliteExtendedErrorCode`, such as 2067 for a unique constraint.
    fn sqlite_extended_error_code(&self) -> Option<i32>;
}

fn code(exception: &Exception, key: &str) -> Option<i32> {
    exception.data().iter().find(|(k, _)| k == key)?.1.parse().ok()
}

impl SqliteExceptionExtensions for Exception {
    fn sqlite_error_code(&self) -> Option<i32> {
        code(self, ERROR_CODE)
    }

    fn sqlite_extended_error_code(&self) -> Option<i32> {
        code(self, EXTENDED_ERROR_CODE)
    }
}

/// The extended code of an error of SQLite itself.
pub(crate) fn extended_code(error: &rusqlite::Error) -> Option<i32> {
    match error {
        // It has its own code, and the SQL, which can contain values.
        #[cfg(feature = "bundled")]
        rusqlite::Error::SqlInputError { error, .. } => Some(error.extended_code),
        _ => error.sqlite_error().map(|error| error.extended_code),
    }
}

/// Another crate can turn on the feature of rusqlite that adds
/// `SqlInputError`, and it has no name here without `bundled`. Its text has the
/// SQL, which can contain values.
pub(crate) fn without_sql(error: rusqlite::Error, sql: &str) -> rusqlite::Error {
    if extended_code(&error).is_none() {
        // `message in sql at offset 5`, where the SQL can be the rest of a
        // script.
        let text = error.to_string();
        let end = text.rfind(" at offset ").unwrap_or(text.len());
        let is_sql =
            |start: &usize| !text[*start..end].is_empty() && sql.trim_end().ends_with(text[*start..end].trim_end());
        let start = text[..end].match_indices(" in ").map(|(i, separator)| i + separator.len()).find(is_sql);
        if let Some(start) = start {
            let message = text[..start - " in ".len()].to_owned();
            return rusqlite::Error::SqliteFailure(ffi::Error::new(ffi::SQLITE_ERROR), Some(message));
        }
    }
    error
}

pub(crate) fn sqlite_exception(error: rusqlite::Error) -> Exception {
    let Some(extended) = extended_code(&error) else {
        return Exception::of_kind(ExceptionKind::DbException, error.to_string());
    };
    let message = match error {
        rusqlite::Error::SqliteFailure(_, Some(message)) => message,
        rusqlite::Error::SqliteFailure(_, None) => ffi::code_to_str(extended).to_owned(),
        // Without `bundled`, rusqlite may not have it.
        #[cfg(feature = "bundled")]
        rusqlite::Error::SqlInputError { msg, .. } => msg,
        other => other.to_string(),
    };
    // The low byte is the primary code.
    let code = extended & 0xFF;
    Exception::of_kind(ExceptionKind::DbException, format!("SQLite Error {code}: '{message}'."))
        .with_data(ERROR_CODE, code.to_string())
        .with_data(EXTENDED_ERROR_CODE, extended.to_string())
}
