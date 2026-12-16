//! `SystemdConsoleFormatter`.

use crate::formatter::{
    ConsoleFormatter, ConsoleFormatterNames, NEW_LINE, message_of, timestamp, write_replacing_new_lines,
};
use crate::options::{ConsoleFormatterOptions, OptionsSource};
use rustnet_extensions_logging::{IExternalScopeProvider, LogEntry, LogLevel};
use std::fmt::Write;

/// `SystemdConsoleFormatter`: one line per entry with a syslog priority
/// prefix, for journald.
///
/// ```text
/// <6>MyApp.Program[10] Request received
/// ```
pub struct SystemdConsoleFormatter {
    options: OptionsSource<ConsoleFormatterOptions>,
}

impl SystemdConsoleFormatter {
    /// A formatter with the given options.
    pub fn new(options: OptionsSource<ConsoleFormatterOptions>) -> Self {
        Self { options }
    }
}

/// Syslog severities: debug 7, info 6, warning 4, error 3, critical 2.
fn syslog_severity(level: LogLevel) -> &'static str {
    match level {
        LogLevel::Trace | LogLevel::Debug => "<7>",
        LogLevel::Information => "<6>",
        LogLevel::Warning => "<4>",
        LogLevel::Error => "<3>",
        LogLevel::Critical | LogLevel::None => "<2>",
    }
}

impl ConsoleFormatter for SystemdConsoleFormatter {
    fn name(&self) -> &str {
        ConsoleFormatterNames::SYSTEMD
    }

    fn write(&self, entry: &LogEntry<'_>, scope_provider: Option<&dyn IExternalScopeProvider>, out: &mut String) {
        let options = self.options.get();
        let message = message_of(entry);
        out.push_str(syslog_severity(entry.log_level));
        if let Some(ts) = timestamp(options.timestamp_format.as_deref(), options.use_utc_timestamp) {
            out.push_str(&ts);
        }
        out.push_str(entry.category);
        let _ = write!(out, "[{}]", entry.event_id.id());
        if let Some(scopes) = scope_provider.filter(|_| options.include_scopes) {
            scopes.for_each_scope(&mut |scope| {
                out.push_str(" => ");
                let _ = write!(out, "{scope}");
            });
        }
        out.push(' ');
        write_replacing_new_lines(out, &message, " ");
        if let Some(exception) = entry.exception {
            out.push(' ');
            write_replacing_new_lines(out, &exception.to_string(), " ");
        }
        out.push_str(NEW_LINE);
    }
}
