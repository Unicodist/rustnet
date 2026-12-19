//! # rustnet-extensions-logging-console
//!
//! `Microsoft.Extensions.Logging.Console` for Rust: the console provider
//! and its `simple`, `systemd` and `json` formatters.
//!
//! ```
//! use rustnet_extensions_dependency_injection::*;
//! use rustnet_extensions_logging::*;
//! use rustnet_extensions_logging_console::*;
//!
//! let mut services = ServiceCollection::new();
//! services.add_logging(|logging| {
//!     logging.add_simple_console(|o| {
//!         o.single_line = true;
//!         o.timestamp_format = Some("HH:mm:ss ".into());
//!     })
//! });
//! let provider = services.build_service_provider()?;
//! let logger = provider.get_required_service::<dyn ILoggerFactory>()?.create_logger("Program");
//! log_information!(logger, "Hello from {Name}", "rustnet");
//! # Ok::<(), rustnet_system::Exception>(())
//! ```
//!
//! | .NET | rustnet |
//! |---|---|
//! | `AddConsole()`, `AddSimpleConsole`, `AddJsonConsole`, `AddSystemdConsole` | [`ConsoleLoggerExtensions`] |
//! | `AddConsoleFormatter<TFormatter, TOptions>` | [`ConsoleLoggerExtensions::add_console_formatter`] |
//! | `ConsoleLoggerProvider`, `ConsoleLoggerOptions`, `ConsoleLoggerQueueFullMode` | [`ConsoleLoggerProvider`], [`ConsoleLoggerOptions`], [`ConsoleLoggerQueueFullMode`] |
//! | `ConsoleFormatter`, `ConsoleFormatterNames` | [`ConsoleFormatter`], [`ConsoleFormatterNames`] |
//! | `SimpleConsoleFormatterOptions`, `JsonConsoleFormatterOptions`, `ConsoleFormatterOptions` | same names |
//!
//! Entries are formatted on the logging thread and written by a background
//! thread through a bounded queue (`max_queue_length`, 2500 by default);
//! dropping the provider (with the last logger factory or service
//! provider) writes what is queued. Timestamps are local time unless
//! `use_utc_timestamp` is set.
//!
//! With the `configuration` feature (on through the umbrella crate's
//! `logging-configuration`), `add_console()` binds `ConsoleLoggerOptions`
//! from `Logging:Console` and the formatter options from
//! `Logging:Console:FormatterOptions`, as .NET does.

mod extensions;
mod formatter;
mod json;
mod options;
mod platform;
mod processor;
mod provider;
mod simple;
mod systemd;

pub use extensions::ConsoleLoggerExtensions;
#[cfg(feature = "configuration")]
pub use extensions::FormatterOptionsSection;
pub use formatter::{ConsoleFormatter, ConsoleFormatterNames};
pub use json::JsonConsoleFormatter;
pub use options::{
    ConsoleFormatterOptions, ConsoleLoggerOptions, ConsoleLoggerQueueFullMode, JsonConsoleFormatterOptions,
    JsonEncoder, JsonWriterOptions, LoggerColorBehavior, OptionsSource, SimpleConsoleFormatterOptions,
};
pub use provider::ConsoleLoggerProvider;
pub use simple::SimpleConsoleFormatter;
pub use systemd::SystemdConsoleFormatter;
