//! # rustnet-extensions-logging
//!
//! `Microsoft.Extensions.Logging` for Rust: the [`LoggerFactory`], filter
//! rules and `services.add_logging(...)`. Providers live in their own
//! crates (`rustnet-extensions-logging-console`, `-debug`, ...) and add
//! `add_console()`-style methods to [`ILoggingBuilder`].
//!
//! | .NET | rustnet |
//! |---|---|
//! | `LoggerFactory`, `LoggerFactory.Create(...)` | [`LoggerFactory`], [`LoggerFactory::create`] |
//! | `services.AddLogging(builder => ...)` | [`LoggingServiceCollectionExtensions::add_logging`] |
//! | `ILoggingBuilder`, `LoggingBuilderExtensions`, `FilterLoggingBuilderExtensions` | [`ILoggingBuilder`], [`LoggingBuilderExtensions`] |
//! | `LoggerFilterOptions`, `LoggerFilterRule` | [`LoggerFilterOptions`], [`LoggerFilterRule`] |
//!
//! Everything from the abstractions crate is re-exported, so one `use`
//! brings in `ILogger`, `Logger<T>`, `LogLevel` and the log macros.
//!
//! ## Filtering
//!
//! A logger asks each provider's best matching rule, chosen like .NET's
//! `LoggerRuleSelector`: rules naming the provider (by type name or alias)
//! beat general rules, then the longest category prefix wins, then the last
//! rule added. Without a matching rule, `min_level` applies (`Information`
//! after `add_logging`). Filters are applied when loggers are created and
//! reapplied in place when the options change, so a disabled level costs
//! one atomic load at the call site.

mod builder;
mod factory;
mod filter;
mod logger;

pub use builder::{ILoggingBuilder, LoggingBuilder, LoggingBuilderExtensions, LoggingServiceCollectionExtensions};
pub use factory::LoggerFactory;
pub use filter::{LogFilter, LoggerFilterOptions, LoggerFilterRule};
pub use rustnet_extensions_logging_abstractions::*;

/// The abstractions crate, for paths like `abstractions::ILogger`.
pub use rustnet_extensions_logging_abstractions as abstractions;
