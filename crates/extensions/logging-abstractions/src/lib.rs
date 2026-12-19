//! # rustnet-extensions-logging-abstractions
//!
//! `Microsoft.Extensions.Logging.Abstractions` for Rust: what a library
//! needs to write logs without choosing where they go.
//!
//! | .NET | rustnet |
//! |---|---|
//! | `ILogger`, `ILogger<T>`, `Logger<T>` | [`ILogger`], [`Logger<T>`] |
//! | `ILoggerFactory`, `ILoggerProvider` | [`ILoggerFactory`], [`ILoggerProvider`] |
//! | `LogLevel`, `EventId` | [`LogLevel`], [`EventId`] |
//! | `logger.LogInformation("Order {Id}", id)` | [`log_information!`]`(logger, "Order {Id}", id)` |
//! | `logger.BeginScope("Order {Id}", id)` | [`begin_scope!`]`(logger, "Order {Id}", id)` |
//! | `[LoggerMessage(...)]` source generator | [`#[logger_message(...)]`](logger_message) |
//! | `LoggerExtensions` with run-time templates | [`LoggerExtensions`], [`LoggerLevelExtensions`] |
//! | `IExternalScopeProvider`, `LoggerExternalScopeProvider` | [`IExternalScopeProvider`], [`LoggerExternalScopeProvider`] |
//! | `NullLogger`, `NullLoggerFactory`, `NullLoggerProvider` | [`NullLogger`], [`NullLoggerFactory`], [`NullLoggerProvider`] |
//! | `LogEntry<TState>` | [`LogEntry`] |
//!
//! ## Writing logs
//!
//! ```
//! use rustnet_extensions_logging_abstractions::*;
//!
//! fn ship(logger: &dyn ILogger, order_id: u64, city: &str) {
//!     log_information!(logger, "Shipping order {OrderId} to {City}", order_id, city);
//!     // Holes with no arguments capture variables, like format!:
//!     log_debug!(logger, "Shipping {order_id} to {city}");
//!     let error = rustnet_system::Exception::invalid_operation("carrier down");
//!     log_error!(logger, exception = &error, event_id = 17, "Could not ship {OrderId}", order_id);
//! }
//! ship(&*NullLogger::instance(), 42, "Oslo");
//! ```
//!
//! Message templates are parsed and checked at compile time, holes take
//! arguments by position (as in .NET), and every argument keeps its type
//! as a [`LogValue`] for structured providers. Holes accept composite
//! formatting: `{Total,10:N2}` right-aligns to 10 characters with the `N2`
//! format.
//!
//! When the level is disabled, a log macro costs one level check: no
//! argument is evaluated and nothing is formatted. Unlike .NET, where the
//! arguments are evaluated before `LogInformation` is called, side effects
//! in arguments therefore only happen when the entry is written. The
//! `max_level_*` cargo features remove more verbose levels at compile time;
//! an application turns one on by naming this crate in its own
//! `Cargo.toml` (`rustnet-extensions-logging-abstractions = { version = "0.1",
//! features = ["max_level_information"] }`), and Cargo applies it to every
//! crate in the build.
//!
//! ## Template errors are compile errors
//!
//! ```compile_fail
//! use rustnet_extensions_logging_abstractions::*;
//! let logger = NullLogger::instance();
//! log_information!(logger, "Order {OrderId} for {Customer}", 1); // error: 2 holes, 1 argument
//! ```
//!
//! ```compile_fail
//! use rustnet_extensions_logging_abstractions::*;
//! let logger = NullLogger::instance();
//! log_information!(logger, "Unclosed {OrderId", 1); // error: unclosed `{`
//! ```

// Lets the macros refer to this crate by name from its own tests.
extern crate self as rustnet_extensions_logging_abstractions;

mod event_id;
mod log_level;
mod logger;
mod scope;
mod state;
mod template;
mod value;

pub use event_id::EventId;
pub use log_level::LogLevel;
pub use logger::{
    ILogger, ILoggerFactory, ILoggerProvider, LogEntry, Logger, LoggerExtensions, LoggerFactoryExtensions,
    LoggerLevelExtensions, NullLogger, NullLoggerFactory, NullLoggerProvider, ProviderAlias, category_name_of,
};
pub use scope::{
    IExternalScopeProvider, ISupportExternalScope, LoggerExternalScopeProvider, LoggerScope, LoggerScopeFutureExt,
    ScopeState, WithLoggerScope,
};
pub use state::{FormattedLogValues, LogProperties, LogState, ORIGINAL_FORMAT, OwnedFormattedLogValues};
pub use template::{MessageTemplate, ParsedTemplate, TemplateValues};
pub use value::{LogValue, LogValueSeq, OwnedLogValue, ToLogValue};

/// `[LoggerMessage]`: generates a high-performance logging function from a
/// signature, like .NET's source generator. The template is checked at
/// compile time; holes match parameters by name, ignoring case and
/// underscores (`{OrderId}` matches `order_id`). The first parameter is the
/// logger; a parameter of type `LogLevel` supplies the level when the
/// attribute does not, and one of type `Exception` becomes the entry's
/// exception.
///
/// ```
/// use rustnet_extensions_logging_abstractions::*;
/// use rustnet_system::Exception;
///
/// #[logger_message(event_id = 1001, event_name = "OrderPlaced", level = LogLevel::Information,
///                  message = "Placed order {OrderId} for {Customer}")]
/// fn order_placed(logger: &dyn ILogger, order_id: u64, customer: &str);
///
/// #[logger_message(event_id = 1002, message = "Order {OrderId} failed")]
/// fn order_failed(logger: &dyn ILogger, level: LogLevel, error: &Exception, order_id: u64);
///
/// let logger = NullLogger::instance();
/// order_placed(&*logger, 7, "Ann");
/// order_failed(&*logger, LogLevel::Error, &Exception::new("boom"), 7);
/// ```
pub use rustnet_extensions_logging_macros::logger_message;

/// `Log(logLevel, [eventId], [exception], message, args)`: writes an entry
/// at a level chosen at run time.
///
/// ```
/// use rustnet_extensions_logging_abstractions::*;
/// let logger = NullLogger::instance();
/// let level = LogLevel::Warning;
/// log!(logger, level, "Disk {Drive} is {Percent:P0} full", "C:", 0.93);
/// ```
#[macro_export]
macro_rules! log {
    ($logger:expr, $level:expr, $($rest:tt)+) => {
        $crate::__private::__log!($crate, $level, $logger, $($rest)+)
    };
}

/// `LogTrace(...)`: `log_trace!(logger, [event_id = id,] [exception = &ex,] "template", args...)`.
/// See the [crate docs](crate) for templates.
#[macro_export]
macro_rules! log_trace {
    ($logger:expr, $($rest:tt)+) => {
        $crate::__private::__log!($crate, $crate::LogLevel::Trace, $logger, $($rest)+)
    };
}

/// `LogDebug(...)`: `log_debug!(logger, [event_id = id,] [exception = &ex,] "template", args...)`.
/// See the [crate docs](crate) for templates.
#[macro_export]
macro_rules! log_debug {
    ($logger:expr, $($rest:tt)+) => {
        $crate::__private::__log!($crate, $crate::LogLevel::Debug, $logger, $($rest)+)
    };
}

/// `LogInformation(...)`: `log_information!(logger, [event_id = id,] [exception = &ex,] "template", args...)`.
/// See the [crate docs](crate) for templates.
#[macro_export]
macro_rules! log_information {
    ($logger:expr, $($rest:tt)+) => {
        $crate::__private::__log!($crate, $crate::LogLevel::Information, $logger, $($rest)+)
    };
}

/// `LogWarning(...)`: `log_warning!(logger, [event_id = id,] [exception = &ex,] "template", args...)`.
/// See the [crate docs](crate) for templates.
#[macro_export]
macro_rules! log_warning {
    ($logger:expr, $($rest:tt)+) => {
        $crate::__private::__log!($crate, $crate::LogLevel::Warning, $logger, $($rest)+)
    };
}

/// `LogError(...)`: `log_error!(logger, [event_id = id,] [exception = &ex,] "template", args...)`.
/// See the [crate docs](crate) for templates.
#[macro_export]
macro_rules! log_error {
    ($logger:expr, $($rest:tt)+) => {
        $crate::__private::__log!($crate, $crate::LogLevel::Error, $logger, $($rest)+)
    };
}

/// `LogCritical(...)`: `log_critical!(logger, [event_id = id,] [exception = &ex,] "template", args...)`.
/// See the [crate docs](crate) for templates.
#[macro_export]
macro_rules! log_critical {
    ($logger:expr, $($rest:tt)+) => {
        $crate::__private::__log!($crate, $crate::LogLevel::Critical, $logger, $($rest)+)
    };
}

/// `BeginScope(messageFormat, args)`: begins a scope whose state is a
/// message template; the scope ends when the returned guard drops.
///
/// ```
/// use rustnet_extensions_logging_abstractions::*;
/// let logger = NullLogger::instance();
/// let order_id = 42;
/// {
///     let _scope = begin_scope!(logger, "Order {OrderId}", order_id);
///     log_information!(logger, "Validating"); // written inside the scope
/// }
/// ```
#[macro_export]
macro_rules! begin_scope {
    ($logger:expr, $($rest:tt)+) => {
        $crate::__private::__begin_scope!($crate, $logger, $($rest)+)
    };
}

#[doc(hidden)]
pub mod __private {
    pub use crate::template::{TemplateHole, TemplateSegment, TextSpan};
    pub use crate::value::capture::{ViaDebug, ViaDisplay, ViaToLogValue, Wrap};
    pub use rustnet_extensions_logging_macros::{__begin_scope, __log};
    use rustnet_system::Exception;

    /// The most verbose level compiled in (`max_level_*` features). When
    /// several are enabled the most verbose wins.
    pub const STATIC_MIN_LEVEL: crate::LogLevel = if cfg!(feature = "max_level_trace") {
        crate::LogLevel::Trace
    } else if cfg!(feature = "max_level_debug") {
        crate::LogLevel::Debug
    } else if cfg!(feature = "max_level_information") {
        crate::LogLevel::Information
    } else if cfg!(feature = "max_level_warning") {
        crate::LogLevel::Warning
    } else if cfg!(feature = "max_level_error") {
        crate::LogLevel::Error
    } else if cfg!(feature = "max_level_critical") {
        crate::LogLevel::Critical
    } else if cfg!(feature = "max_level_off") {
        crate::LogLevel::None
    } else {
        crate::LogLevel::Trace
    };

    #[inline(always)]
    pub const fn level_enabled_statically(level: crate::LogLevel) -> bool {
        level as u8 >= STATIC_MIN_LEVEL as u8 && !matches!(level, crate::LogLevel::None)
    }

    /// What `exception = ...` accepts.
    pub trait AsLogException {
        fn as_log_exception(&self) -> Option<&Exception>;
    }
    impl AsLogException for Exception {
        fn as_log_exception(&self) -> Option<&Exception> {
            Some(self)
        }
    }
    impl AsLogException for &Exception {
        fn as_log_exception(&self) -> Option<&Exception> {
            Some(self)
        }
    }
    impl AsLogException for Option<Exception> {
        fn as_log_exception(&self) -> Option<&Exception> {
            self.as_ref()
        }
    }
    impl AsLogException for Option<&Exception> {
        fn as_log_exception(&self) -> Option<&Exception> {
            *self
        }
    }
}
