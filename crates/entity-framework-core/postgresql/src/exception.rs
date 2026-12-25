//! `PostgresException` and `NpgsqlException`

use std::fmt;
use std::io;

use fallible_iterator::FallibleIterator;
use postgres_protocol::message::backend::ErrorResponseBody;
use rustnet_system::{Exception, ExceptionKind};

use crate::PostgresErrorCodes;

const SQL_STATE: &str = "SqlState";
const SEVERITY: &str = "Severity";
const DETAIL: &str = "Detail";
const HINT: &str = "Hint";
const POSITION: &str = "Position";
const SCHEMA_NAME: &str = "SchemaName";
const TABLE_NAME: &str = "TableName";
const COLUMN_NAME: &str = "ColumnName";
const DATA_TYPE_NAME: &str = "DataTypeName";
const CONSTRAINT_NAME: &str = "ConstraintName";
/// Marks an error of the connection, after which trying again can help.
const IS_TRANSIENT: &str = "IsTransient";

/// `PostgresException`: what an error of PostgreSQL says beyond its message.
/// Its kind is `DbException`. The methods return `None` for other exceptions.
///
/// ```
/// use rustnet_entity_framework_core_postgresql::{PostgresErrorCodes, PostgresExceptionExtensions};
/// use rustnet_system::Exception;
///
/// /// `catch (DbUpdateException e) when (e.InnerException is PostgresException { SqlState: "23505" })`
/// fn is_unique_violation(error: &Exception) -> bool {
///     error.inner_exception().and_then(|e| e.sql_state()) == Some(PostgresErrorCodes::UNIQUE_VIOLATION)
/// }
/// ```
pub trait PostgresExceptionExtensions {
    /// `SqlState`: the code of the error, one of [`PostgresErrorCodes`].
    fn sql_state(&self) -> Option<&str>;

    /// `Severity`: `ERROR`, `FATAL` or `PANIC`.
    fn severity(&self) -> Option<&str>;

    /// `Detail`. Only with `Include Error Detail=true` in the connection
    /// string, because it can contain confidential values.
    fn detail(&self) -> Option<&str>;

    /// `Hint`: what to do about the error.
    fn hint(&self) -> Option<&str>;

    /// `Position`: the character of the statement where the error is, counted
    /// from 1.
    fn position(&self) -> Option<usize>;

    /// `SchemaName`: the schema of the table, for a constraint.
    fn schema_name(&self) -> Option<&str>;

    /// `TableName`: the table, for a constraint.
    fn table_name(&self) -> Option<&str>;

    /// `ColumnName`: the column, for a constraint such as `NOT NULL`.
    fn column_name(&self) -> Option<&str>;

    /// `ConstraintName`: the constraint, such as `PK_blogs`.
    fn constraint_name(&self) -> Option<&str>;

    /// `NpgsqlException.IsTransient`: whether trying again can help, as after
    /// a deadlock or a lost connection.
    fn is_transient(&self) -> bool;
}

fn data<'a>(exception: &'a Exception, key: &str) -> Option<&'a str> {
    exception.data().iter().find(|(k, _)| k == key).map(|(_, value)| value.as_str())
}

impl PostgresExceptionExtensions for Exception {
    fn sql_state(&self) -> Option<&str> {
        data(self, SQL_STATE)
    }

    fn severity(&self) -> Option<&str> {
        data(self, SEVERITY)
    }

    fn detail(&self) -> Option<&str> {
        data(self, DETAIL)
    }

    fn hint(&self) -> Option<&str> {
        data(self, HINT)
    }

    fn position(&self) -> Option<usize> {
        data(self, POSITION)?.parse().ok()
    }

    fn schema_name(&self) -> Option<&str> {
        data(self, SCHEMA_NAME)
    }

    fn table_name(&self) -> Option<&str> {
        data(self, TABLE_NAME)
    }

    fn column_name(&self) -> Option<&str> {
        data(self, COLUMN_NAME)
    }

    fn constraint_name(&self) -> Option<&str> {
        data(self, CONSTRAINT_NAME)
    }

    fn is_transient(&self) -> bool {
        data(self, IS_TRANSIENT).is_some()
            || matches!(
                self.sql_state(),
                Some(
                    PostgresErrorCodes::INSUFFICIENT_RESOURCES
                        | PostgresErrorCodes::DISK_FULL
                        | PostgresErrorCodes::OUT_OF_MEMORY
                        | PostgresErrorCodes::TOO_MANY_CONNECTIONS
                        | PostgresErrorCodes::CONFIGURATION_LIMIT_EXCEEDED
                        | PostgresErrorCodes::CANNOT_CONNECT_NOW
                        | PostgresErrorCodes::SYSTEM_ERROR
                        | PostgresErrorCodes::IO_ERROR
                        | PostgresErrorCodes::SERIALIZATION_FAILURE
                        | PostgresErrorCodes::DEADLOCK_DETECTED
                        | PostgresErrorCodes::LOCK_NOT_AVAILABLE
                        | PostgresErrorCodes::OBJECT_IN_USE
                        | PostgresErrorCodes::OBJECT_NOT_IN_PREREQUISITE_STATE
                        | PostgresErrorCodes::CONNECTION_EXCEPTION
                        | PostgresErrorCodes::CONNECTION_DOES_NOT_EXIST
                        | PostgresErrorCodes::CONNECTION_FAILURE
                        | PostgresErrorCodes::SQL_CLIENT_UNABLE_TO_ESTABLISH_SQL_CONNECTION
                        | PostgresErrorCodes::SQL_SERVER_REJECTED_ESTABLISHMENT_OF_SQL_CONNECTION
                        | PostgresErrorCodes::TRANSACTION_RESOLUTION_UNKNOWN
                        | PostgresErrorCodes::ADMIN_SHUTDOWN
                        | PostgresErrorCodes::CRASH_SHUTDOWN
                        | PostgresErrorCodes::IDLE_SESSION_TIMEOUT
                )
            )
    }
}

/// An error that the server reports.
pub(crate) fn postgres_exception(body: &ErrorResponseBody, include_detail: bool) -> Exception {
    let mut message = String::new();
    let mut state = String::new();
    let mut fields = Vec::new();
    let mut has_detail = false;
    let mut iterator = body.fields();
    // What is malformed is left out.
    while let Ok(Some(field)) = iterator.next() {
        let value = String::from_utf8_lossy(field.value_bytes()).into_owned();
        let key = match field.type_() {
            b'M' => {
                message = value;
                continue;
            }
            b'C' => {
                state.clone_from(&value);
                SQL_STATE
            }
            // `V` isn't translated, but older servers only have `S`.
            b'V' => SEVERITY,
            b'S' if fields.iter().all(|(k, _)| *k != SEVERITY) => SEVERITY,
            b'D' if include_detail => DETAIL,
            b'D' => {
                has_detail = true;
                continue;
            }
            b'H' => HINT,
            b'P' => POSITION,
            b's' => SCHEMA_NAME,
            b't' => TABLE_NAME,
            b'c' => COLUMN_NAME,
            b'd' => DATA_TYPE_NAME,
            b'n' => CONSTRAINT_NAME,
            _ => continue,
        };
        fields.retain(|(k, _)| *k != key);
        fields.push((key, value));
    }
    let find = |key: &str| fields.iter().find(|(k, _)| *k == key).map(|(_, v)| v.as_str());
    let mut text = format!("{state}: {message}");
    if let Some(position) = find(POSITION) {
        text.push_str(&format!("\n\nPOSITION: {position}"));
    }
    if let Some(detail) = find(DETAIL) {
        text.push_str(&format!("\n\nDETAIL: {detail}"));
    } else if has_detail {
        text.push_str(
            "\n\nDETAIL: Detail redacted as it may contain sensitive data. Specify 'Include Error Detail' in the \
             connection string to include this information.",
        );
    }
    fields.into_iter().fold(npgsql_exception(text), |exception, (key, value)| exception.with_data(key, value))
}

/// Whether the server closes the connection after this error.
pub(crate) fn is_fatal(error: &Exception) -> bool {
    matches!(error.severity(), Some("FATAL" | "PANIC"))
}

/// An error of the driver.
pub(crate) fn npgsql_exception(message: impl Into<String>) -> Exception {
    Exception::of_kind(ExceptionKind::DbException, message)
}

pub(crate) fn transient(exception: Exception) -> Exception {
    exception.with_data(IS_TRANSIENT, "True")
}

/// The connection is lost.
pub(crate) fn stream_exception(error: &io::Error) -> Exception {
    transient(npgsql_exception("Exception while reading from stream").with_inner(Exception::io(
        if error.kind() == io::ErrorKind::UnexpectedEof {
            "Attempted to read past the end of the stream.".to_owned()
        } else {
            error.to_string()
        },
    )))
}

/// A statement took too long.
pub(crate) fn timeout_exception() -> Exception {
    transient(
        npgsql_exception("Exception while reading from stream")
            .with_inner(Exception::of_kind(ExceptionKind::TimeoutException, "Timeout during reading attempt")),
    )
}

/// The server sent something that makes no sense.
pub(crate) fn protocol_exception(what: impl fmt::Display) -> Exception {
    npgsql_exception(format!("Received an unexpected message from the server: {what}"))
}
