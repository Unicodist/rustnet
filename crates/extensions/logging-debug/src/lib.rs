//! # rustnet-extensions-logging-debug
//!
//! `Microsoft.Extensions.Logging.Debug` for Rust: a provider that writes to
//! the debugger, and only while one is attached, like `Debug.WriteLine`.
//!
//! ```
//! use rustnet_extensions_logging::*;
//! use rustnet_extensions_logging_debug::DebugLoggerExtensions;
//!
//! let factory = LoggerFactory::create(|logging| logging.add_debug())?;
//! log_information!(factory.create_logger("Program"), "Seen in the debugger's output");
//! # Ok::<(), rustnet_system::Exception>(())
//! ```
//!
//! On Windows entries go to `OutputDebugString` when `IsDebuggerPresent`;
//! on Linux to stderr when the process is traced (gdb, lldb, a debugger
//! adapter). Elsewhere no debugger is detected and the provider is silent.

use rustnet_extensions_dependency_injection_abstractions::{IServiceProvider, Injectable, implements};
use rustnet_extensions_logging::{
    EventId, ILogger, ILoggerProvider, ILoggingBuilder, LogLevel, LogState, LoggerScope, LoggingBuilderExtensions,
    ProviderAlias, ScopeState,
};
use rustnet_system::Exception;
use std::fmt::Write;
use std::sync::Arc;

/// `DebugLoggerProvider` (alias `Debug`).
#[derive(Debug, Default, Clone, Copy)]
pub struct DebugLoggerProvider;

implements!(DebugLoggerProvider: dyn ILoggerProvider);

impl Injectable for DebugLoggerProvider {
    fn create(_: &dyn IServiceProvider) -> rustnet_system::Result<Self> {
        Ok(DebugLoggerProvider)
    }
}

impl ProviderAlias for DebugLoggerProvider {
    const ALIAS: Option<&'static str> = Some("Debug");
}

impl ILoggerProvider for DebugLoggerProvider {
    fn create_logger(&self, category_name: &str) -> Arc<dyn ILogger> {
        Arc::new(DebugLogger { name: category_name.into() })
    }

    fn alias(&self) -> Option<&'static str> {
        <Self as ProviderAlias>::ALIAS
    }
}

/// `DebugLogger`
struct DebugLogger {
    name: Box<str>,
}

/// The text .NET writes: `Debug.WriteLine($"{logLevel}: {message}", category)`,
/// followed by the exception after a blank line.
fn format_entry(
    category: &str,
    level: LogLevel,
    state: &dyn LogState,
    exception: Option<&Exception>,
) -> Option<String> {
    let mut message = String::new();
    let _ = write!(message, "{state}");
    if message.is_empty() && exception.is_none() {
        return None;
    }
    let mut text = String::with_capacity(category.len() + message.len() + 32);
    let _ = write!(text, "{category}: {level}: {message}");
    if let Some(exception) = exception {
        let _ = write!(text, "{nl}{nl}{exception}", nl = NEW_LINE);
    }
    text.push_str(NEW_LINE);
    Some(text)
}

const NEW_LINE: &str = if cfg!(windows) { "\r\n" } else { "\n" };

impl ILogger for DebugLogger {
    fn log(&self, log_level: LogLevel, _: EventId, state: &dyn LogState, exception: Option<&Exception>) {
        if !self.is_enabled(log_level) {
            return;
        }
        if let Some(text) = format_entry(&self.name, log_level, state, exception) {
            debugger::write(&text);
        }
    }

    fn is_enabled(&self, log_level: LogLevel) -> bool {
        log_level != LogLevel::None && debugger::is_attached()
    }

    fn begin_scope(&self, _: ScopeState) -> LoggerScope {
        LoggerScope::none()
    }
}

/// `DebugLoggerFactoryExtensions`
pub trait DebugLoggerExtensions: ILoggingBuilder {
    /// `AddDebug()`
    fn add_debug(&mut self) -> &mut Self {
        self.add_provider::<DebugLoggerProvider>()
    }
}

impl<B: ILoggingBuilder + ?Sized> DebugLoggerExtensions for B {}

/// `Debugger.IsAttached` and `Debugger.Log`.
pub mod debugger {
    /// `Debugger.IsAttached`.
    #[cfg(windows)]
    pub fn is_attached() -> bool {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn IsDebuggerPresent() -> i32;
        }
        // SAFETY: no arguments, no preconditions.
        unsafe { IsDebuggerPresent() != 0 }
    }

    /// `Debugger.IsAttached`: whether `/proc/self/status` names a tracer.
    /// Re-checked at most every 500 ms, so attaching later is noticed
    /// without reading `/proc` on every call.
    #[cfg(target_os = "linux")]
    pub fn is_attached() -> bool {
        use std::sync::atomic::{AtomicU64, Ordering};
        use std::time::{SystemTime, UNIX_EPOCH};
        // Bit 63: cached answer; low bits: when it was computed (ms).
        static CACHE: AtomicU64 = AtomicU64::new(0);
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0) & !(1 << 63);
        let cached = CACHE.load(Ordering::Relaxed);
        let stamp = cached & !(1 << 63);
        if cached != 0 && now.wrapping_sub(stamp) < 500 {
            return cached >> 63 == 1;
        }
        let attached = std::fs::read_to_string("/proc/self/status").ok().is_some_and(|status| {
            status.lines().find_map(|l| l.strip_prefix("TracerPid:")).is_some_and(|pid| pid.trim() != "0")
        });
        CACHE.store(now.max(1) | (u64::from(attached) << 63), Ordering::Relaxed);
        attached
    }

    /// `Debugger.IsAttached`: not detectable on this platform.
    #[cfg(not(any(windows, target_os = "linux")))]
    pub fn is_attached() -> bool {
        false
    }

    /// Writes text to the debugger.
    #[cfg(windows)]
    pub fn write(text: &str) {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn OutputDebugStringW(text: *const u16);
        }
        let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: `wide` is NUL-terminated and outlives the call.
        unsafe { OutputDebugStringW(wide.as_ptr()) }
    }

    /// Writes text to the debugger (stderr, which debuggers show).
    #[cfg(not(windows))]
    pub fn write(text: &str) {
        use std::io::Write;
        let _ = std::io::stderr().lock().write_all(text.as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_like_debug_write_line() {
        let text = format_entry("App", LogLevel::Warning, &"careful", None).unwrap();
        assert_eq!(text, format!("App: Warning: careful{NEW_LINE}"));
        let ex = Exception::new("boom");
        let text = format_entry("App", LogLevel::Error, &"", Some(&ex)).unwrap();
        assert_eq!(text, format!("App: Error: {NEW_LINE}{NEW_LINE}System.Exception: boom{NEW_LINE}"));
        assert!(format_entry("App", LogLevel::Error, &"", None).is_none());
    }

    #[test]
    fn not_attached_under_cargo_test() {
        let logger = DebugLoggerProvider.create_logger("x");
        assert_eq!(logger.is_enabled(LogLevel::Critical), debugger::is_attached());
        assert!(!logger.is_enabled(LogLevel::None));
    }
}
