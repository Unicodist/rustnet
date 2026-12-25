//! `System.Exception` and the standard exception hierarchy.
//!
//! .NET signals failure by throwing. In rustnet, every API that would throw
//! returns [`Result<T>`](crate::Result) whose error is an [`Exception`]. The
//! exception's [`ExceptionKind`] plays the role of the derived exception type,
//! so callers can still "catch" a specific kind with a `match`.

use std::error::Error;
use std::fmt;

/// The concrete exception type, standing in for the .NET class hierarchy.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ExceptionKind {
    /// `System.Exception`
    Exception,
    /// `System.SystemException`
    SystemException,
    /// `System.ArgumentException`
    ArgumentException,
    /// `System.ArgumentNullException`
    ArgumentNullException,
    /// `System.ArgumentOutOfRangeException`
    ArgumentOutOfRangeException,
    /// `System.InvalidOperationException`
    InvalidOperationException,
    /// `System.NotSupportedException`
    NotSupportedException,
    /// `System.NotImplementedException`
    NotImplementedException,
    /// `System.PlatformNotSupportedException`
    PlatformNotSupportedException,
    /// `System.FormatException`
    FormatException,
    /// `System.Collections.Generic.KeyNotFoundException`
    KeyNotFoundException,
    /// `System.IndexOutOfRangeException`
    IndexOutOfRangeException,
    /// `System.ArithmeticException`
    ArithmeticException,
    /// `System.OverflowException`
    OverflowException,
    /// `System.DivideByZeroException`
    DivideByZeroException,
    /// `System.InvalidCastException`
    InvalidCastException,
    /// `System.ObjectDisposedException`
    ObjectDisposedException,
    /// `System.TimeoutException`
    TimeoutException,
    /// `System.OperationCanceledException`
    OperationCanceledException,
    /// `System.Threading.Tasks.TaskCanceledException`
    TaskCanceledException,
    /// `System.Threading.SemaphoreFullException`
    SemaphoreFullException,
    /// `System.Threading.Channels.ChannelClosedException`
    ChannelClosedException,
    /// `System.TimeZoneNotFoundException`
    TimeZoneNotFoundException,
    /// `System.InvalidTimeZoneException`
    InvalidTimeZoneException,
    /// `System.IO.IOException`
    IOException,
    /// `System.IO.FileNotFoundException`
    FileNotFoundException,
    /// `System.IO.DirectoryNotFoundException`
    DirectoryNotFoundException,
    /// `System.IO.DriveNotFoundException`
    DriveNotFoundException,
    /// `System.IO.PathTooLongException`
    PathTooLongException,
    /// `System.IO.EndOfStreamException`
    EndOfStreamException,
    /// `System.UnauthorizedAccessException`
    UnauthorizedAccessException,
    /// `System.UriFormatException`
    UriFormatException,
    /// `System.Security.SecurityException`
    SecurityException,
    /// `System.Security.Cryptography.CryptographicException`: a certificate
    /// or key is invalid, or a cryptographic operation failed.
    CryptographicException,
    /// `System.Net.Http.HttpRequestException`: a request failed (connection,
    /// TLS, protocol error) or `EnsureSuccessStatusCode` saw a non-success
    /// status code. Derives from `System.Exception` directly.
    HttpRequestException,
    /// `System.Net.Http.HttpIOException`: reading or writing a message body
    /// failed. Derives from `System.IO.IOException`.
    HttpIOException,
    /// `System.Net.CookieException`: a cookie is malformed or does not fit
    /// where it is added. Derives from `System.FormatException`.
    CookieException,
    /// `System.Text.Json.JsonException`: JSON text is invalid or does not
    /// match the type it is read into. Derives from `System.Exception`
    /// directly.
    JsonException,
    /// `System.Text.RegularExpressions.RegexParseException`: a regular
    /// expression pattern is invalid. Derives from `System.ArgumentException`.
    RegexParseException,
    /// `System.Text.RegularExpressions.RegexMatchTimeoutException`: a match
    /// took longer than its timeout. Derives from `System.TimeoutException`.
    RegexMatchTimeoutException,
    /// `System.Data.Common.DbException`: a database reported an error, or the
    /// connection to it failed. .NET has a derived type for every database,
    /// such as `SqliteException`.
    DbException,
    /// `Microsoft.EntityFrameworkCore.DbUpdateException`: saving changes to a
    /// database failed. Derives from `System.Exception` directly.
    DbUpdateException,
    /// `Microsoft.EntityFrameworkCore.DbUpdateConcurrencyException`: a saved
    /// row was changed or deleted by someone else since it was read. Derives
    /// from `DbUpdateException`.
    DbUpdateConcurrencyException,
    /// A user-defined exception type, identified by its full name
    /// (for example `"MyApp.OrderRejectedException"`).
    Custom(String),
}

impl ExceptionKind {
    /// The fully qualified .NET type name, e.g. `System.ArgumentException`.
    pub fn full_name(&self) -> &str {
        match self {
            Self::Exception => "System.Exception",
            Self::SystemException => "System.SystemException",
            Self::ArgumentException => "System.ArgumentException",
            Self::ArgumentNullException => "System.ArgumentNullException",
            Self::ArgumentOutOfRangeException => "System.ArgumentOutOfRangeException",
            Self::InvalidOperationException => "System.InvalidOperationException",
            Self::NotSupportedException => "System.NotSupportedException",
            Self::NotImplementedException => "System.NotImplementedException",
            Self::PlatformNotSupportedException => "System.PlatformNotSupportedException",
            Self::FormatException => "System.FormatException",
            Self::KeyNotFoundException => "System.Collections.Generic.KeyNotFoundException",
            Self::IndexOutOfRangeException => "System.IndexOutOfRangeException",
            Self::ArithmeticException => "System.ArithmeticException",
            Self::OverflowException => "System.OverflowException",
            Self::DivideByZeroException => "System.DivideByZeroException",
            Self::InvalidCastException => "System.InvalidCastException",
            Self::ObjectDisposedException => "System.ObjectDisposedException",
            Self::TimeoutException => "System.TimeoutException",
            Self::OperationCanceledException => "System.OperationCanceledException",
            Self::TaskCanceledException => "System.Threading.Tasks.TaskCanceledException",
            Self::SemaphoreFullException => "System.Threading.SemaphoreFullException",
            Self::ChannelClosedException => "System.Threading.Channels.ChannelClosedException",
            Self::TimeZoneNotFoundException => "System.TimeZoneNotFoundException",
            Self::InvalidTimeZoneException => "System.InvalidTimeZoneException",
            Self::IOException => "System.IO.IOException",
            Self::FileNotFoundException => "System.IO.FileNotFoundException",
            Self::DirectoryNotFoundException => "System.IO.DirectoryNotFoundException",
            Self::DriveNotFoundException => "System.IO.DriveNotFoundException",
            Self::PathTooLongException => "System.IO.PathTooLongException",
            Self::EndOfStreamException => "System.IO.EndOfStreamException",
            Self::UriFormatException => "System.UriFormatException",
            Self::SecurityException => "System.Security.SecurityException",
            Self::CryptographicException => "System.Security.Cryptography.CryptographicException",
            Self::HttpRequestException => "System.Net.Http.HttpRequestException",
            Self::HttpIOException => "System.Net.Http.HttpIOException",
            Self::CookieException => "System.Net.CookieException",
            Self::JsonException => "System.Text.Json.JsonException",
            Self::RegexParseException => "System.Text.RegularExpressions.RegexParseException",
            Self::RegexMatchTimeoutException => "System.Text.RegularExpressions.RegexMatchTimeoutException",
            Self::DbException => "System.Data.Common.DbException",
            Self::DbUpdateException => "Microsoft.EntityFrameworkCore.DbUpdateException",
            Self::DbUpdateConcurrencyException => "Microsoft.EntityFrameworkCore.DbUpdateConcurrencyException",
            Self::UnauthorizedAccessException => "System.UnauthorizedAccessException",
            Self::Custom(name) => name,
        }
    }

    /// The short type name, e.g. `ArgumentException`.
    pub fn name(&self) -> &str {
        let full = self.full_name();
        full.rsplit('.').next().unwrap_or(full)
    }

    /// The default message .NET uses when none is supplied.
    fn default_message(&self) -> &'static str {
        match self {
            Self::ArgumentException => "Value does not fall within the expected range.",
            Self::ArgumentNullException => "Value cannot be null.",
            Self::ArgumentOutOfRangeException => "Specified argument was out of the range of valid values.",
            Self::InvalidOperationException => "Operation is not valid due to the current state of the object.",
            Self::NotSupportedException => "Specified method is not supported.",
            Self::NotImplementedException => "The method or operation is not implemented.",
            Self::PlatformNotSupportedException => "Operation is not supported on this platform.",
            Self::FormatException => "One of the identified items was in an invalid format.",
            Self::KeyNotFoundException => "The given key was not present in the dictionary.",
            Self::IndexOutOfRangeException => "Index was outside the bounds of the array.",
            Self::ArithmeticException => "Overflow or underflow in the arithmetic operation.",
            Self::OverflowException => "Arithmetic operation resulted in an overflow.",
            Self::DivideByZeroException => "Attempted to divide by zero.",
            Self::InvalidCastException => "Specified cast is not valid.",
            Self::ObjectDisposedException => "Cannot access a disposed object.",
            Self::TimeoutException => "The operation has timed out.",
            Self::OperationCanceledException => "The operation was canceled.",
            Self::TaskCanceledException => "A task was canceled.",
            Self::SemaphoreFullException => {
                "Adding the specified count to the semaphore would cause it to exceed its maximum count."
            }
            Self::ChannelClosedException => "The channel has been closed.",
            Self::TimeZoneNotFoundException => "Exception of type 'System.TimeZoneNotFoundException' was thrown.",
            Self::InvalidTimeZoneException => "Exception of type 'System.InvalidTimeZoneException' was thrown.",
            Self::IOException => "I/O error occurred.",
            Self::FileNotFoundException => "Unable to find the specified file.",
            Self::DirectoryNotFoundException => "Attempted to access a path that is not on the disk.",
            Self::DriveNotFoundException => "Attempted to access a drive that is not available.",
            Self::PathTooLongException => {
                "The specified file name or path is too long, or a component of the specified path is too long."
            }
            Self::EndOfStreamException => "Unable to read beyond the end of the stream.",
            Self::UnauthorizedAccessException => "Attempted to perform an unauthorized operation.",
            Self::UriFormatException => "Exception of type 'System.UriFormatException' was thrown.",
            Self::SecurityException => "Security error.",
            Self::CryptographicException => "Error occurred during a cryptographic operation.",
            Self::HttpRequestException => "An error occurred while sending the request.",
            Self::HttpIOException => "An error occurred while reading or writing the message body.",
            Self::CookieException => "One of the identified items was in an invalid format.",
            Self::JsonException => "Exception of type 'System.Text.Json.JsonException' was thrown.",
            Self::RegexParseException => "Value does not fall within the expected range.",
            Self::RegexMatchTimeoutException => {
                "The Regex engine has timed out while trying to match a pattern to an input string. \
                 This can occur for many reasons, including very large inputs or excessive backtracking \
                 caused by nested quantifiers, back-references and other factors."
            }
            Self::DbException => "Exception of type 'System.Data.Common.DbException' was thrown.",
            Self::DbUpdateException => {
                "Exception of type 'Microsoft.EntityFrameworkCore.DbUpdateException' was thrown."
            }
            Self::DbUpdateConcurrencyException => {
                "Exception of type 'Microsoft.EntityFrameworkCore.DbUpdateConcurrencyException' was thrown."
            }
            Self::SystemException => "System error.",
            Self::Exception | Self::Custom(_) => "Exception of type 'System.Exception' was thrown.",
        }
    }

    /// Whether `self` "derives from" `base` in the .NET hierarchy, so that a
    /// `catch (ArgumentException)` also catches `ArgumentNullException`.
    pub fn is(&self, base: &ExceptionKind) -> bool {
        if self == base || *base == Self::Exception {
            return true;
        }
        match (self, base) {
            (
                Self::ArgumentNullException | Self::ArgumentOutOfRangeException | Self::RegexParseException,
                Self::ArgumentException,
            ) => true,
            (Self::RegexMatchTimeoutException, Self::TimeoutException) => true,
            (
                Self::FileNotFoundException
                | Self::DirectoryNotFoundException
                | Self::DriveNotFoundException
                | Self::PathTooLongException
                | Self::EndOfStreamException
                | Self::HttpIOException,
                Self::IOException,
            ) => true,
            (Self::ObjectDisposedException, Self::InvalidOperationException) => true,
            (Self::PlatformNotSupportedException, Self::NotSupportedException) => true,
            (Self::OverflowException | Self::DivideByZeroException, Self::ArithmeticException) => true,
            (Self::TaskCanceledException, Self::OperationCanceledException) => true,
            (Self::ChannelClosedException, Self::InvalidOperationException) => true,
            (Self::UriFormatException | Self::CookieException, Self::FormatException) => true,
            (Self::DbUpdateConcurrencyException, Self::DbUpdateException) => true,
            (Self::Custom(_), _) | (_, Self::Custom(_)) => false,
            (Self::Exception, _) => false,
            // These derive from System.Exception directly.
            (
                Self::TimeZoneNotFoundException
                | Self::InvalidTimeZoneException
                | Self::HttpRequestException
                | Self::JsonException
                | Self::DbUpdateException
                | Self::DbUpdateConcurrencyException,
                _,
            ) => false,
            (_, Self::SystemException) => true,
            _ => false,
        }
    }
}

impl fmt::Display for ExceptionKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.full_name())
    }
}

/// `System.Exception`: an error with a kind, a message, an optional parameter
/// name and an optional inner exception.
///
/// ```
/// use rustnet_system::{Exception, ExceptionKind};
///
/// fn withdraw(balance: u32, amount: u32) -> rustnet_system::Result<u32> {
///     if amount > balance {
///         return Err(Exception::argument_out_of_range("amount", "Insufficient funds."));
///     }
///     Ok(balance - amount)
/// }
///
/// match withdraw(10, 20) {
///     Err(e) if e.is(&ExceptionKind::ArgumentException) => {
///         assert_eq!(e.param_name(), Some("amount"));
///     }
///     _ => unreachable!(),
/// }
/// ```
///
/// An `Exception` is one pointer wide (its contents are boxed), so
/// `Result<T, Exception>` stays as small and cheap to return as `T` plus a
/// pointer, the same design as `std::io::Error`.
#[derive(Clone, PartialEq, Eq)]
pub struct Exception {
    repr: Box<Repr>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Repr {
    kind: ExceptionKind,
    message: String,
    param_name: Option<String>,
    inner: Option<Exception>,
    data: Vec<(String, String)>,
}

impl fmt::Debug for Exception {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Exception")
            .field("kind", &self.repr.kind)
            .field("message", &self.repr.message)
            .field("param_name", &self.repr.param_name)
            .field("inner", &self.repr.inner)
            .field("data", &self.repr.data)
            .finish()
    }
}

impl Exception {
    /// `new Exception(message)`
    pub fn new(message: impl Into<String>) -> Self {
        Self::of_kind(ExceptionKind::Exception, message)
    }

    /// An exception of any kind with the given message.
    pub fn of_kind(kind: ExceptionKind, message: impl Into<String>) -> Self {
        Self { repr: Box::new(Repr { kind, message: message.into(), param_name: None, inner: None, data: Vec::new() }) }
    }

    /// An exception of the given kind with .NET's default message.
    pub fn with_default_message(kind: ExceptionKind) -> Self {
        let message = kind.default_message().to_owned();
        Self::of_kind(kind, message)
    }

    /// A user-defined exception type, e.g. `Exception::custom("MyApp.OrderRejectedException", "...")`.
    pub fn custom(full_type_name: impl Into<String>, message: impl Into<String>) -> Self {
        Self::of_kind(ExceptionKind::Custom(full_type_name.into()), message)
    }

    /// `new ArgumentException(message, paramName)`
    pub fn argument(param_name: impl Into<String>, message: impl Into<String>) -> Self {
        Self::of_kind(ExceptionKind::ArgumentException, message).with_param_name(param_name)
    }

    /// `new ArgumentNullException(paramName)`
    pub fn argument_null(param_name: impl Into<String>) -> Self {
        Self::with_default_message(ExceptionKind::ArgumentNullException).with_param_name(param_name)
    }

    /// `new ArgumentOutOfRangeException(paramName, message)`
    pub fn argument_out_of_range(param_name: impl Into<String>, message: impl Into<String>) -> Self {
        Self::of_kind(ExceptionKind::ArgumentOutOfRangeException, message).with_param_name(param_name)
    }

    /// `new InvalidOperationException(message)`
    pub fn invalid_operation(message: impl Into<String>) -> Self {
        Self::of_kind(ExceptionKind::InvalidOperationException, message)
    }

    /// `new NotSupportedException(message)`
    pub fn not_supported(message: impl Into<String>) -> Self {
        Self::of_kind(ExceptionKind::NotSupportedException, message)
    }

    /// `new NotImplementedException()`
    pub fn not_implemented() -> Self {
        Self::with_default_message(ExceptionKind::NotImplementedException)
    }

    /// `new FormatException(message)`
    pub fn format(message: impl Into<String>) -> Self {
        Self::of_kind(ExceptionKind::FormatException, message)
    }

    /// `new KeyNotFoundException($"The given key '{key}' was not present in the dictionary.")`
    ///
    /// The key is rendered with `Debug`; surrounding quotes of string keys are
    /// dropped so the message reads like .NET's.
    pub fn key_not_found(key: impl fmt::Debug) -> Self {
        let rendered = format!("{key:?}");
        let shown = rendered.strip_prefix('"').and_then(|r| r.strip_suffix('"')).unwrap_or(&rendered);
        Self::of_kind(
            ExceptionKind::KeyNotFoundException,
            format!("The given key '{shown}' was not present in the dictionary."),
        )
    }

    /// `new IndexOutOfRangeException()`
    pub fn index_out_of_range() -> Self {
        Self::with_default_message(ExceptionKind::IndexOutOfRangeException)
    }

    /// `new OverflowException()`
    pub fn overflow() -> Self {
        Self::with_default_message(ExceptionKind::OverflowException)
    }

    /// `new OverflowException(message)`
    pub fn overflow_with_message(message: impl Into<String>) -> Self {
        Self::of_kind(ExceptionKind::OverflowException, message)
    }

    /// `new ArithmeticException(message)`
    pub fn arithmetic(message: impl Into<String>) -> Self {
        Self::of_kind(ExceptionKind::ArithmeticException, message)
    }

    /// `new TimeZoneNotFoundException(message)`
    pub fn time_zone_not_found(message: impl Into<String>) -> Self {
        Self::of_kind(ExceptionKind::TimeZoneNotFoundException, message)
    }

    /// `new InvalidTimeZoneException(message)`
    pub fn invalid_time_zone(message: impl Into<String>) -> Self {
        Self::of_kind(ExceptionKind::InvalidTimeZoneException, message)
    }

    /// `new DivideByZeroException()`
    pub fn divide_by_zero() -> Self {
        Self::with_default_message(ExceptionKind::DivideByZeroException)
    }

    /// `new InvalidCastException(message)`
    pub fn invalid_cast(message: impl Into<String>) -> Self {
        Self::of_kind(ExceptionKind::InvalidCastException, message)
    }

    /// `new ObjectDisposedException(objectName)`
    pub fn object_disposed(object_name: impl Into<String>) -> Self {
        let name = object_name.into();
        Self::of_kind(
            ExceptionKind::ObjectDisposedException,
            format!("Cannot access a disposed object.\nObject name: '{name}'."),
        )
    }

    /// `new IOException(message)`
    pub fn io(message: impl Into<String>) -> Self {
        Self::of_kind(ExceptionKind::IOException, message)
    }

    /// `new FileNotFoundException(message)`
    pub fn file_not_found(message: impl Into<String>) -> Self {
        Self::of_kind(ExceptionKind::FileNotFoundException, message)
    }

    /// `new DirectoryNotFoundException(message)`
    pub fn directory_not_found(message: impl Into<String>) -> Self {
        Self::of_kind(ExceptionKind::DirectoryNotFoundException, message)
    }

    /// `new UnauthorizedAccessException(message)`
    pub fn unauthorized_access(message: impl Into<String>) -> Self {
        Self::of_kind(ExceptionKind::UnauthorizedAccessException, message)
    }

    /// `new PathTooLongException(message)`
    pub fn path_too_long(message: impl Into<String>) -> Self {
        Self::of_kind(ExceptionKind::PathTooLongException, message)
    }

    /// `new UriFormatException(message)`
    pub fn uri_format(message: impl Into<String>) -> Self {
        Self::of_kind(ExceptionKind::UriFormatException, message)
    }

    /// `new EndOfStreamException()`
    pub fn end_of_stream() -> Self {
        Self::with_default_message(ExceptionKind::EndOfStreamException)
    }

    /// `new OperationCanceledException()`
    pub fn operation_canceled() -> Self {
        Self::with_default_message(ExceptionKind::OperationCanceledException)
    }

    /// `new TaskCanceledException()`
    pub fn task_canceled() -> Self {
        Self::with_default_message(ExceptionKind::TaskCanceledException)
    }

    /// `new TimeoutException()`
    pub fn timeout() -> Self {
        Self::with_default_message(ExceptionKind::TimeoutException)
    }

    /// `new SemaphoreFullException()`
    pub fn semaphore_full() -> Self {
        Self::with_default_message(ExceptionKind::SemaphoreFullException)
    }

    /// `new ChannelClosedException()`
    pub fn channel_closed() -> Self {
        Self::with_default_message(ExceptionKind::ChannelClosedException)
    }

    /// Sets the `ParamName` property.
    pub fn with_param_name(mut self, param_name: impl Into<String>) -> Self {
        self.repr.param_name = Some(param_name.into());
        self
    }

    /// Sets the `InnerException` property, like the `(message, innerException)` constructor.
    pub fn with_inner(mut self, inner: Exception) -> Self {
        self.repr.inner = Some(inner);
        self
    }

    /// Adds an entry to the `Data` dictionary.
    pub fn with_data(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.repr.data.push((key.into(), value.into()));
        self
    }

    /// The exception type.
    pub fn kind(&self) -> &ExceptionKind {
        &self.repr.kind
    }

    /// `ex is T`: true when this exception's kind is `kind` or derives from it.
    pub fn is(&self, kind: &ExceptionKind) -> bool {
        self.repr.kind.is(kind)
    }

    /// The `Message` property. For argument exceptions it includes the
    /// parameter name, as in .NET.
    pub fn message(&self) -> String {
        match &self.repr.param_name {
            Some(p) => format!("{} (Parameter '{p}')", self.repr.message),
            None => self.repr.message.clone(),
        }
    }

    /// The `ParamName` property.
    pub fn param_name(&self) -> Option<&str> {
        self.repr.param_name.as_deref()
    }

    /// The `InnerException` property.
    pub fn inner_exception(&self) -> Option<&Exception> {
        self.repr.inner.as_ref()
    }

    /// The `Data` property.
    pub fn data(&self) -> &[(String, String)] {
        &self.repr.data
    }

    /// `GetBaseException()`: the innermost exception in the chain.
    pub fn get_base_exception(&self) -> &Exception {
        let mut current = self;
        while let Some(inner) = current.repr.inner.as_ref() {
            current = inner;
        }
        current
    }
}

impl fmt::Display for Exception {
    /// Formats like .NET's `ToString()` without a stack trace:
    /// `System.ArgumentNullException: Value cannot be null. (Parameter 'name')`,
    /// followed by ` ---> ` and each inner exception.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.repr.kind.full_name(), self.message())?;
        if let Some(inner) = &self.repr.inner {
            write!(f, "\n ---> {inner}")?;
        }
        Ok(())
    }
}

impl Error for Exception {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.repr.inner.as_ref().map(|e| e as &(dyn Error + 'static))
    }
}

impl From<std::io::Error> for Exception {
    /// Converts an I/O error into the matching .NET exception.
    ///
    /// An `io::Error` that wraps an [`Exception`] (see the `From<Exception>
    /// for std::io::Error` impl) converts back to that exact exception, so an
    /// exception survives a round trip through `std::io::Read`/`Write`.
    fn from(err: std::io::Error) -> Self {
        use std::io::ErrorKind as K;
        if err.get_ref().is_some_and(|inner| inner.is::<Exception>()) {
            let inner = err.into_inner().expect("checked above");
            return *inner.downcast::<Exception>().expect("checked above");
        }
        let kind = match err.kind() {
            K::NotFound => ExceptionKind::FileNotFoundException,
            K::TimedOut => ExceptionKind::TimeoutException,
            K::PermissionDenied => ExceptionKind::UnauthorizedAccessException,
            K::UnexpectedEof => ExceptionKind::EndOfStreamException,
            _ => ExceptionKind::IOException,
        };
        Self::of_kind(kind, err.to_string())
    }
}

impl From<Exception> for std::io::Error {
    /// Wraps the exception so it can travel through `std::io` traits. The
    /// `io::ErrorKind` is chosen from the exception kind, and converting back
    /// with `Exception::from` returns the original exception.
    fn from(ex: Exception) -> Self {
        use std::io::ErrorKind as K;
        let kind = match ex.kind() {
            ExceptionKind::FileNotFoundException | ExceptionKind::DirectoryNotFoundException => K::NotFound,
            ExceptionKind::UnauthorizedAccessException => K::PermissionDenied,
            ExceptionKind::EndOfStreamException => K::UnexpectedEof,
            ExceptionKind::TimeoutException => K::TimedOut,
            ExceptionKind::NotSupportedException | ExceptionKind::PlatformNotSupportedException => K::Unsupported,
            ExceptionKind::ArgumentException
            | ExceptionKind::ArgumentNullException
            | ExceptionKind::ArgumentOutOfRangeException => K::InvalidInput,
            _ => K::Other,
        };
        std::io::Error::new(kind, ex)
    }
}

impl From<std::num::ParseIntError> for Exception {
    fn from(err: std::num::ParseIntError) -> Self {
        use std::num::IntErrorKind::*;
        match err.kind() {
            PosOverflow | NegOverflow => {
                Self::of_kind(ExceptionKind::OverflowException, "Value was either too large or too small.")
            }
            _ => Self::format(format!("The input string was not in a correct format. ({err})")),
        }
    }
}

impl From<std::num::ParseFloatError> for Exception {
    fn from(err: std::num::ParseFloatError) -> Self {
        Self::format(format!("The input string was not in a correct format. ({err})"))
    }
}

/// `throw`-style early return: `throw!(Exception::invalid_operation("..."))`
/// expands to `return Err(...into())`.
#[macro_export]
macro_rules! throw {
    ($e:expr) => {
        return ::core::result::Result::Err(::core::convert::Into::into($e))
    };
}

/// `ArgumentNullException.ThrowIfNull(value)` for `Option` arguments:
/// returns the inner value or an `ArgumentNullException` naming the argument.
///
/// ```
/// use rustnet_system::throw_if_null;
/// fn greet(name: Option<&str>) -> rustnet_system::Result<String> {
///     let name = throw_if_null!(name);
///     Ok(format!("Hello, {name}"))
/// }
/// assert_eq!(greet(None).unwrap_err().param_name(), Some("name"));
/// ```
#[macro_export]
macro_rules! throw_if_null {
    ($arg:ident) => {
        match $arg {
            ::core::option::Option::Some(v) => v,
            ::core::option::Option::None => {
                return ::core::result::Result::Err($crate::Exception::argument_null(stringify!($arg)).into())
            }
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exception_is_one_pointer() {
        assert_eq!(std::mem::size_of::<Exception>(), std::mem::size_of::<usize>());
        assert_eq!(std::mem::size_of::<crate::Result<()>>(), std::mem::size_of::<usize>());
    }

    #[test]
    fn display_matches_dotnet_format() {
        let e = Exception::argument_null("name");
        assert_eq!(e.to_string(), "System.ArgumentNullException: Value cannot be null. (Parameter 'name')");
    }

    #[test]
    fn inner_exception_chain() {
        let e = Exception::invalid_operation("outer").with_inner(Exception::format("inner"));
        assert_eq!(e.inner_exception().unwrap().kind(), &ExceptionKind::FormatException);
        assert_eq!(e.get_base_exception().message(), "inner");
        assert!(e.to_string().contains(" ---> System.FormatException: inner"));
        assert!(Error::source(&e).is_some());
    }

    #[test]
    fn hierarchy() {
        let e = Exception::argument_out_of_range("i", "bad");
        assert!(e.is(&ExceptionKind::ArgumentException));
        assert!(e.is(&ExceptionKind::SystemException));
        assert!(e.is(&ExceptionKind::Exception));
        assert!(!e.is(&ExceptionKind::FormatException));
        let c = Exception::custom("MyApp.OrderException", "x");
        assert!(c.is(&ExceptionKind::Exception));
        assert!(!c.is(&ExceptionKind::SystemException));
        assert_eq!(c.kind().name(), "OrderException");
        let t = Exception::task_canceled();
        assert!(t.is(&ExceptionKind::OperationCanceledException));
        assert!(t.is(&ExceptionKind::SystemException));
        assert!(!Exception::operation_canceled().is(&ExceptionKind::TaskCanceledException));
        assert!(Exception::channel_closed().is(&ExceptionKind::InvalidOperationException));
        assert!(Exception::uri_format("bad").is(&ExceptionKind::FormatException));
        let conflict = Exception::with_default_message(ExceptionKind::DbUpdateConcurrencyException);
        assert!(conflict.is(&ExceptionKind::DbUpdateException));
        assert!(!conflict.is(&ExceptionKind::SystemException));
        assert_eq!(t.to_string(), "System.Threading.Tasks.TaskCanceledException: A task was canceled.");
    }

    #[test]
    fn io_hierarchy_and_round_trip() {
        for kind in [
            ExceptionKind::DirectoryNotFoundException,
            ExceptionKind::PathTooLongException,
            ExceptionKind::EndOfStreamException,
            ExceptionKind::DriveNotFoundException,
        ] {
            assert!(kind.is(&ExceptionKind::IOException), "{kind}");
            assert!(kind.is(&ExceptionKind::SystemException), "{kind}");
        }
        assert!(!ExceptionKind::UnauthorizedAccessException.is(&ExceptionKind::IOException));
        assert!(ExceptionKind::PlatformNotSupportedException.is(&ExceptionKind::NotSupportedException));
        assert!(ExceptionKind::UnauthorizedAccessException.is(&ExceptionKind::SystemException));

        let original = Exception::not_supported("Stream does not support writing.");
        let io: std::io::Error = original.clone().into();
        assert_eq!(io.kind(), std::io::ErrorKind::Unsupported);
        assert_eq!(Exception::from(io), original);

        let denied = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        assert_eq!(Exception::from(denied).kind(), &ExceptionKind::UnauthorizedAccessException);
        assert_eq!(Exception::end_of_stream().message(), "Unable to read beyond the end of the stream.");
    }

    #[test]
    fn throw_macro() {
        fn f(x: i32) -> crate::Result<i32> {
            if x < 0 {
                throw!(Exception::argument_out_of_range("x", "Must be non-negative."));
            }
            Ok(x)
        }
        assert!(f(-1).is_err());
        assert_eq!(f(1).unwrap(), 1);
    }

    #[test]
    fn parse_errors_convert() {
        let e: Exception = "abc".parse::<i32>().unwrap_err().into();
        assert_eq!(e.kind(), &ExceptionKind::FormatException);
        let e: Exception = "99999999999".parse::<i32>().unwrap_err().into();
        assert_eq!(e.kind(), &ExceptionKind::OverflowException);
    }
}
