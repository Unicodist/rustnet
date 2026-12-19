//! Console logger and formatter options.

use arc_swap::ArcSwap;
use rustnet_extensions_logging::LogLevel;
use rustnet_extensions_options::{IOptionsMonitor, primitives::CallbackRegistration};
use rustnet_system::{IDisposable, Result};
use std::sync::Arc;

/// `ConsoleLoggerQueueFullMode`: what happens when the output queue is full.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "configuration", derive(serde::Serialize, serde::Deserialize))]
pub enum ConsoleLoggerQueueFullMode {
    /// Block the logging thread until there is room (the default).
    #[default]
    Wait,
    /// Drop new messages and report how many were dropped.
    DropWrite,
}

/// `ConsoleLoggerOptions`
#[derive(Debug, Clone)]
#[cfg_attr(feature = "configuration", derive(serde::Serialize, serde::Deserialize))]
pub struct ConsoleLoggerOptions {
    /// `FormatterName`: `simple` (default), `systemd`, `json` or a custom
    /// formatter's name.
    pub formatter_name: Option<String>,
    /// `LogToStandardErrorThreshold`: entries at or above this level go to
    /// stderr. `None` (the default) sends everything to stdout.
    pub log_to_standard_error_threshold: LogLevel,
    /// `MaxQueueLength`: messages buffered for the writer thread (2500).
    pub max_queue_length: usize,
    /// `QueueFullMode`
    pub queue_full_mode: ConsoleLoggerQueueFullMode,
}

impl Default for ConsoleLoggerOptions {
    fn default() -> Self {
        Self {
            formatter_name: None,
            log_to_standard_error_threshold: LogLevel::None,
            max_queue_length: 2500,
            queue_full_mode: ConsoleLoggerQueueFullMode::Wait,
        }
    }
}

/// `LoggerColorBehavior`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "configuration", derive(serde::Serialize, serde::Deserialize))]
pub enum LoggerColorBehavior {
    /// Colors unless the output is redirected or `NO_COLOR` is set.
    #[default]
    Default,
    /// Always write ANSI colors.
    Enabled,
    /// Never write colors.
    Disabled,
}

/// `ConsoleFormatterOptions`: the options every built-in formatter has.
#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "configuration", derive(serde::Serialize, serde::Deserialize))]
pub struct ConsoleFormatterOptions {
    /// `IncludeScopes`
    pub include_scopes: bool,
    /// `TimestampFormat`: a .NET date format (`"HH:mm:ss "`); no timestamp when `None`.
    pub timestamp_format: Option<String>,
    /// `UseUtcTimestamp`
    pub use_utc_timestamp: bool,
}

/// `SimpleConsoleFormatterOptions`
#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "configuration", derive(serde::Serialize, serde::Deserialize))]
pub struct SimpleConsoleFormatterOptions {
    /// `IncludeScopes`
    pub include_scopes: bool,
    /// `TimestampFormat`
    pub timestamp_format: Option<String>,
    /// `UseUtcTimestamp`
    pub use_utc_timestamp: bool,
    /// `ColorBehavior`
    pub color_behavior: LoggerColorBehavior,
    /// `SingleLine`: the whole entry on one line.
    pub single_line: bool,
}

/// `JavaScriptEncoder` choice for the JSON formatter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum JsonEncoder {
    /// `JavaScriptEncoder.Default`: escapes non-ASCII and HTML-sensitive
    /// characters, as .NET does by default.
    #[default]
    Default,
    /// `JavaScriptEncoder.UnsafeRelaxedJsonEscaping`: escapes only what JSON requires.
    UnsafeRelaxedJsonEscaping,
}

/// `JsonWriterOptions`
#[derive(Debug, Clone, Copy, Default)]
#[cfg_attr(feature = "configuration", derive(serde::Serialize, serde::Deserialize))]
pub struct JsonWriterOptions {
    /// `Indented`
    pub indented: bool,
    /// `Encoder` (not read from configuration, as in .NET)
    #[cfg_attr(feature = "configuration", serde(skip))]
    pub encoder: JsonEncoder,
}

/// `JsonConsoleFormatterOptions`
#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "configuration", derive(serde::Serialize, serde::Deserialize))]
pub struct JsonConsoleFormatterOptions {
    /// `IncludeScopes`
    pub include_scopes: bool,
    /// `TimestampFormat`
    pub timestamp_format: Option<String>,
    /// `UseUtcTimestamp`
    pub use_utc_timestamp: bool,
    /// `JsonWriterOptions`
    pub json_writer_options: JsonWriterOptions,
}

/// The current value of some options: fixed, or following an
/// `IOptionsMonitor` so configuration reloads apply without locks on the
/// logging path.
pub struct OptionsSource<T> {
    current: Arc<ArcSwap<T>>,
    registration: Option<CallbackRegistration>,
    /// Kept alive: a dropped monitor no longer tracks reloads.
    _monitor: Option<Arc<dyn IOptionsMonitor<T>>>,
}

impl<T: Send + Sync + 'static> OptionsSource<T> {
    /// Fixed options.
    pub fn fixed(value: T) -> Self {
        Self { current: Arc::new(ArcSwap::from_pointee(value)), registration: None, _monitor: None }
    }

    /// Options that follow `monitor`, which the source keeps alive.
    pub fn monitor(monitor: Arc<dyn IOptionsMonitor<T>>) -> Result<Self> {
        let current = Arc::new(ArcSwap::new(monitor.current_value()?));
        let target = Arc::downgrade(&current);
        let registration = monitor.on_change(Box::new(move |value, name| {
            if let (true, Some(target)) = (name.is_empty(), target.upgrade()) {
                target.store(value);
            }
        }));
        Ok(Self { current, registration: Some(registration), _monitor: Some(monitor) })
    }

    /// The current options.
    pub fn get(&self) -> arc_swap::Guard<Arc<T>> {
        self.current.load()
    }

    /// The current options, owned.
    pub fn get_full(&self) -> Arc<T> {
        self.current.load_full()
    }
}

impl<T> Drop for OptionsSource<T> {
    fn drop(&mut self) {
        if let Some(mut registration) = self.registration.take() {
            registration.dispose();
        }
    }
}
