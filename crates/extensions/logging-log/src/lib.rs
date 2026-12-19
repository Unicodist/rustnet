//! # rustnet-extensions-logging-log
//!
//! Bridges rustnet logging and the [`log`] crate, the facade most Rust
//! libraries log through, in both directions:
//!
//! - **`log` → rustnet**: [`install`] routes every `log::info!` (from your
//!   code or any dependency) into an `ILoggerFactory`, so it reaches the
//!   console, JSON or any other provider with rustnet's filter rules. The
//!   record's target becomes the category.
//! - **rustnet → `log`**: [`LogCrateLoggerProvider`] (`add_log_crate()`)
//!   forwards rustnet entries to whatever `log` implementation is
//!   installed (`env_logger`, `tracing-log`, ...), with structured
//!   properties as key-values. `tracing` users get rustnet logs this way
//!   through `tracing-log`.
//!
//! ```
//! use rustnet_extensions_logging::*;
//! use rustnet_extensions_logging_log as bridge;
//!
//! let factory = LoggerFactory::create(|logging| logging.set_minimum_level(LogLevel::Debug))?;
//! bridge::install(std::sync::Arc::new(factory.clone()), log::LevelFilter::Debug).ok();
//! log::info!(target: "my_crate::db", "connected in {} ms", 12); // reaches factory's providers
//! # Ok::<(), rustnet_system::Exception>(())
//! ```
//!
//! Using both directions at once does not loop: an entry that crosses the
//! bridge is not sent back.

use log::kv::{self, Key, Value, VisitSource};
use rustnet_extensions_dependency_injection_abstractions::{IServiceProvider, Injectable, implements};
use rustnet_extensions_logging::{
    EventId, ILogger, ILoggerFactory, ILoggerProvider, ILoggingBuilder, LogLevel, LogState, LogValue, LoggerScope,
    LoggingBuilderExtensions, ProviderAlias, ScopeState,
};
use rustnet_system::Exception;
use std::cell::Cell;
use std::fmt;
use std::sync::Arc;

thread_local! {
    /// Set while an entry is crossing the bridge, so it is not sent back.
    static CROSSING: Cell<bool> = const { Cell::new(false) };
}

fn crossing<R>(f: impl FnOnce() -> R) -> Option<R> {
    if CROSSING.with(Cell::get) {
        return None;
    }
    CROSSING.with(|c| c.set(true));
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            CROSSING.with(|c| c.set(false));
        }
    }
    let _reset = Reset;
    Some(f())
}

/// `LogLevel` → `log::Level` (`Critical` maps to `Error`; `None` to nothing).
pub fn to_log_level(level: LogLevel) -> Option<log::Level> {
    Some(match level {
        LogLevel::Trace => log::Level::Trace,
        LogLevel::Debug => log::Level::Debug,
        LogLevel::Information => log::Level::Info,
        LogLevel::Warning => log::Level::Warn,
        LogLevel::Error | LogLevel::Critical => log::Level::Error,
        LogLevel::None => return None,
    })
}

/// `log::Level` → `LogLevel`.
pub fn from_log_level(level: log::Level) -> LogLevel {
    match level {
        log::Level::Trace => LogLevel::Trace,
        log::Level::Debug => LogLevel::Debug,
        log::Level::Info => LogLevel::Information,
        log::Level::Warn => LogLevel::Warning,
        log::Level::Error => LogLevel::Error,
    }
}

// ---- log -> rustnet ----------------------------------------------------

/// A `log::Log` that writes to an `ILoggerFactory`.
pub struct LogBridge {
    factory: Arc<dyn ILoggerFactory>,
}

impl LogBridge {
    /// A bridge into `factory`.
    pub fn new(factory: Arc<dyn ILoggerFactory>) -> Self {
        Self { factory }
    }
}

impl fmt::Debug for LogBridge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("LogBridge")
    }
}

/// Installs a [`LogBridge`] as the `log` crate's global logger. Fails if
/// another logger is already installed, as `log::set_logger` does.
pub fn install(factory: Arc<dyn ILoggerFactory>, max_level: log::LevelFilter) -> Result<(), log::SetLoggerError> {
    log::set_boxed_logger(Box::new(LogBridge::new(factory)))?;
    log::set_max_level(max_level);
    Ok(())
}

/// A `log::Record` as a rustnet state: the message, then its key-values.
struct RecordState<'a> {
    args: &'a fmt::Arguments<'a>,
    properties: Vec<(String, String)>,
}

impl fmt::Display for RecordState<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self.args, f)
    }
}

impl LogState for RecordState<'_> {
    fn property_count(&self) -> usize {
        self.properties.len()
    }
    fn property(&self, index: usize) -> Option<(&str, LogValue<'_>)> {
        self.properties.get(index).map(|(k, v)| (k.as_str(), LogValue::Str(v)))
    }
}

struct Collect<'a>(&'a mut Vec<(String, String)>);

impl<'kvs> VisitSource<'kvs> for Collect<'_> {
    fn visit_pair(&mut self, key: Key<'kvs>, value: Value<'kvs>) -> Result<(), kv::Error> {
        self.0.push((key.as_str().to_owned(), value.to_string()));
        Ok(())
    }
}

impl log::Log for LogBridge {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        // Inside a crossing the other side is asking; answering would loop.
        crossing(|| self.factory.create_logger(metadata.target()).is_enabled(from_log_level(metadata.level())))
            .unwrap_or(false)
    }

    fn log(&self, record: &log::Record<'_>) {
        crossing(|| {
            let level = from_log_level(record.level());
            let logger = self.factory.create_logger(record.target());
            if !logger.is_enabled(level) {
                return;
            }
            let mut properties = Vec::new();
            let _ = record.key_values().visit(&mut Collect(&mut properties));
            logger.log(level, EventId::default(), &RecordState { args: record.args(), properties }, None);
        });
    }

    fn flush(&self) {}
}

// ---- rustnet -> log ----------------------------------------------------

/// A provider that forwards entries to the installed `log` logger, with the
/// category as target and the structured properties as key-values.
#[derive(Debug, Default, Clone, Copy)]
pub struct LogCrateLoggerProvider;

implements!(LogCrateLoggerProvider: dyn ILoggerProvider);

impl Injectable for LogCrateLoggerProvider {
    fn create(_: &dyn IServiceProvider) -> rustnet_system::Result<Self> {
        Ok(LogCrateLoggerProvider)
    }
}

impl ProviderAlias for LogCrateLoggerProvider {
    const ALIAS: Option<&'static str> = Some("Log");
}

impl ILoggerProvider for LogCrateLoggerProvider {
    fn create_logger(&self, category_name: &str) -> Arc<dyn ILogger> {
        Arc::new(LogCrateLogger { target: category_name.into() })
    }

    fn alias(&self) -> Option<&'static str> {
        <Self as ProviderAlias>::ALIAS
    }
}

struct LogCrateLogger {
    target: Box<str>,
}

enum KvValue<'a> {
    Bool(bool),
    I64(i64),
    U64(u64),
    F64(f64),
    Str(&'a str),
    Owned(String),
}

/// A state's properties as `log` key-values (without `{OriginalFormat}`).
struct StateSource<'a>(Vec<(&'a str, KvValue<'a>)>);

impl<'a> StateSource<'a> {
    fn new(state: &'a dyn LogState) -> Self {
        let properties = (0..state.property_count())
            .filter_map(|i| state.property(i))
            .filter(|(name, _)| *name != rustnet_extensions_logging::ORIGINAL_FORMAT)
            .map(|(name, value)| {
                let value = match value {
                    LogValue::Bool(b) => KvValue::Bool(b),
                    LogValue::F64(f) => KvValue::F64(f),
                    LogValue::F32(f) => KvValue::F64(f.into()),
                    LogValue::Str(s) => KvValue::Str(s),
                    v => match v.as_i128() {
                        Some(i) if i64::try_from(i).is_ok() => KvValue::I64(i as i64),
                        Some(i) if u64::try_from(i).is_ok() => KvValue::U64(i as u64),
                        _ => KvValue::Owned(v.to_string()),
                    },
                };
                (name, value)
            })
            .collect();
        Self(properties)
    }
}

impl kv::Source for StateSource<'_> {
    fn visit<'kvs>(&'kvs self, visitor: &mut dyn VisitSource<'kvs>) -> Result<(), kv::Error> {
        for (name, value) in &self.0 {
            let value = match value {
                KvValue::Bool(b) => Value::from(*b),
                KvValue::I64(i) => Value::from(*i),
                KvValue::U64(u) => Value::from(*u),
                KvValue::F64(f) => Value::from(*f),
                KvValue::Str(s) => Value::from(*s),
                KvValue::Owned(s) => Value::from(s.as_str()),
            };
            visitor.visit_pair(Key::from_str(name), value)?;
        }
        Ok(())
    }

    fn count(&self) -> usize {
        self.0.len()
    }
}

impl ILogger for LogCrateLogger {
    fn log(&self, log_level: LogLevel, _: EventId, state: &dyn LogState, exception: Option<&Exception>) {
        let Some(level) = to_log_level(log_level) else { return };
        crossing(|| {
            let source = StateSource::new(state);
            let logger = log::logger();
            let message = MessageWithException { state, exception };
            logger.log(
                &log::Record::builder()
                    .level(level)
                    .target(&self.target)
                    .args(format_args!("{message}"))
                    .key_values(&source)
                    .build(),
            );
        });
    }

    fn is_enabled(&self, log_level: LogLevel) -> bool {
        to_log_level(log_level).is_some_and(|level| {
            level <= log::max_level()
                && crossing(|| {
                    log::logger().enabled(&log::Metadata::builder().level(level).target(&self.target).build())
                })
                .unwrap_or(false)
        })
    }

    fn begin_scope(&self, _: ScopeState) -> LoggerScope {
        LoggerScope::none()
    }
}

struct MessageWithException<'a> {
    state: &'a dyn LogState,
    exception: Option<&'a Exception>,
}

impl fmt::Display for MessageWithException<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self.state, f)?;
        if let Some(exception) = self.exception {
            write!(f, ": {exception}")?;
        }
        Ok(())
    }
}

/// `add_log_crate()` on the logging builder.
pub trait LogCrateLoggerExtensions: ILoggingBuilder {
    /// Forwards entries to the `log` crate's installed logger.
    fn add_log_crate(&mut self) -> &mut Self {
        self.add_provider::<LogCrateLoggerProvider>()
    }
}

impl<B: ILoggingBuilder + ?Sized> LogCrateLoggerExtensions for B {}
