//! `ConsoleFormatter` and the helpers the built-in formatters share.

use rustnet_extensions_logging::{IExternalScopeProvider, LogEntry, LogLevel};
use rustnet_system::DateTimeOffset;
use std::fmt::Write;

/// `ConsoleFormatterNames`
pub struct ConsoleFormatterNames;

impl ConsoleFormatterNames {
    /// `Simple`
    pub const SIMPLE: &'static str = "simple";
    /// `Json`
    pub const JSON: &'static str = "json";
    /// `Systemd`
    pub const SYSTEMD: &'static str = "systemd";
}

/// `ConsoleFormatter`: turns an entry into text for the console. Register
/// a custom one with `add_console_formatter` and select it with
/// `ConsoleLoggerOptions::formatter_name`.
pub trait ConsoleFormatter: Send + Sync {
    /// `Name`
    fn name(&self) -> &str;

    /// `Write(in LogEntry<TState>, IExternalScopeProvider?, TextWriter)`:
    /// appends the entry, including its final newline, to `text_writer`.
    fn write(
        &self,
        entry: &LogEntry<'_>,
        scope_provider: Option<&dyn IExternalScopeProvider>,
        text_writer: &mut String,
    );
}

/// `Environment.NewLine`
pub(crate) const NEW_LINE: &str = if cfg!(windows) { "\r\n" } else { "\n" };

/// The timestamp prefix for a format, or `None` when there is none: the
/// current `DateTimeOffset`, local unless `use_utc`, as .NET formats it
/// (so `zzz` gives the offset).
pub(crate) fn timestamp(format: Option<&str>, use_utc: bool) -> Option<String> {
    let format = format?;
    let now = if use_utc { DateTimeOffset::utc_now() } else { DateTimeOffset::now() };
    now.to_string_format(format).ok()
}

/// Appends `message`, replacing each line break with `replacement`.
pub(crate) fn write_replacing_new_lines(out: &mut String, message: &str, replacement: &str) {
    let mut lines = message.split('\n').peekable();
    while let Some(line) = lines.next() {
        let line = line.strip_suffix('\r').unwrap_or(line);
        out.push_str(line);
        if lines.peek().is_some() {
            out.push_str(replacement);
        }
    }
}

/// Formats the entry's message into a reusable buffer.
pub(crate) fn message_of(entry: &LogEntry<'_>) -> String {
    let mut message = String::new();
    let _ = write!(message, "{}", entry.state);
    message
}

/// The four-letter level names of the simple formatter.
pub(crate) fn short_level(level: LogLevel) -> Option<&'static str> {
    Some(match level {
        LogLevel::Trace => "trce",
        LogLevel::Debug => "dbug",
        LogLevel::Information => "info",
        LogLevel::Warning => "warn",
        LogLevel::Error => "fail",
        LogLevel::Critical => "crit",
        LogLevel::None => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamps_use_dotnet_formats_in_local_or_utc_time() {
        assert_eq!(timestamp(None, false), None);
        let utc = timestamp(Some("zzz"), true).unwrap();
        assert_eq!(utc, "+00:00");
        let local = timestamp(Some("yyyy-MM-ddTHH:mm:sszzz"), false).unwrap();
        assert_eq!(local.len(), 25, "{local}");
    }
}
