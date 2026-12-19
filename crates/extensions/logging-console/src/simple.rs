//! `SimpleConsoleFormatter`.

use crate::formatter::{
    ConsoleFormatter, ConsoleFormatterNames, NEW_LINE, message_of, short_level, timestamp, write_replacing_new_lines,
};
use crate::options::{LoggerColorBehavior, OptionsSource, SimpleConsoleFormatterOptions};
use rustnet_extensions_logging::{IExternalScopeProvider, LogEntry, LogLevel};
use std::io::IsTerminal;
use std::sync::OnceLock;

const LOG_LEVEL_PADDING: &str = ": ";
const MESSAGE_PADDING: &str = "      ";
const NEW_LINE_WITH_PADDING: &str = if cfg!(windows) { "\r\n      " } else { "\n      " };

/// `ConsoleColor`s as ANSI codes: (foreground, background).
fn level_colors(level: LogLevel) -> (Option<&'static str>, Option<&'static str>) {
    // .NET: Trace/Debug Gray on Black, Information DarkGreen on Black,
    // Warning Yellow on Black, Error Black on DarkRed, Critical White on DarkRed.
    // A Black background is the terminal default, so it is not written.
    match level {
        LogLevel::Trace | LogLevel::Debug => (Some("\x1b[37m"), None),
        LogLevel::Information => (Some("\x1b[32m"), None),
        LogLevel::Warning => (Some("\x1b[1m\x1b[33m"), None),
        LogLevel::Error => (Some("\x1b[30m"), Some("\x1b[41m")),
        LogLevel::Critical => (Some("\x1b[1m\x1b[37m"), Some("\x1b[41m")),
        LogLevel::None => (None, None),
    }
}

const DEFAULT_FOREGROUND: &str = "\x1b[39m\x1b[22m";
const DEFAULT_BACKGROUND: &str = "\x1b[49m";

/// Whether the console takes ANSI colors: stdout is a terminal (or
/// `DOTNET_SYSTEM_CONSOLE_ALLOW_ANSI_COLOR_REDIRECTION` is set) and
/// `NO_COLOR` is not.
pub(crate) fn console_supports_color() -> bool {
    static SUPPORTED: OnceLock<bool> = OnceLock::new();
    *SUPPORTED.get_or_init(|| {
        if rustnet_system::Environment::get_environment_variable("NO_COLOR").is_some_and(|v| !v.is_empty()) {
            return false;
        }
        let forced =
            rustnet_system::Environment::get_environment_variable("DOTNET_SYSTEM_CONSOLE_ALLOW_ANSI_COLOR_REDIRECTION")
                .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
        (forced || std::io::stdout().is_terminal()) && crate::platform::enable_virtual_terminal()
    })
}

/// `SimpleConsoleFormatter`: the default format.
///
/// ```text
/// info: MyApp.Program[0]
///       Hello world
/// ```
pub struct SimpleConsoleFormatter {
    options: OptionsSource<SimpleConsoleFormatterOptions>,
}

impl SimpleConsoleFormatter {
    /// A formatter with the given options.
    pub fn new(options: OptionsSource<SimpleConsoleFormatterOptions>) -> Self {
        Self { options }
    }
}

impl ConsoleFormatter for SimpleConsoleFormatter {
    fn name(&self) -> &str {
        ConsoleFormatterNames::SIMPLE
    }

    fn write(&self, entry: &LogEntry<'_>, scope_provider: Option<&dyn IExternalScopeProvider>, out: &mut String) {
        let options = self.options.get();
        let message = message_of(entry);
        let single_line = options.single_line;
        if let Some(ts) = timestamp(options.timestamp_format.as_deref(), options.use_utc_timestamp) {
            out.push_str(&ts);
        }
        if let Some(level) = short_level(entry.log_level) {
            let colors = match options.color_behavior {
                LoggerColorBehavior::Disabled => false,
                LoggerColorBehavior::Enabled => true,
                LoggerColorBehavior::Default => console_supports_color(),
            };
            let (fg, bg) = if colors { level_colors(entry.log_level) } else { (None, None) };
            if let Some(bg) = bg {
                out.push_str(bg);
            }
            if let Some(fg) = fg {
                out.push_str(fg);
            }
            out.push_str(level);
            if fg.is_some() {
                out.push_str(DEFAULT_FOREGROUND);
            }
            if bg.is_some() {
                out.push_str(DEFAULT_BACKGROUND);
            }
        }
        out.push_str(LOG_LEVEL_PADDING);
        out.push_str(entry.category);
        out.push('[');
        {
            use std::fmt::Write;
            let _ = write!(out, "{}", entry.event_id.id());
        }
        out.push(']');
        if !single_line {
            out.push_str(NEW_LINE);
        }
        if let Some(scopes) = scope_provider.filter(|_| options.include_scopes) {
            let mut padding_needed = !single_line;
            scopes.for_each_scope(&mut |scope| {
                if padding_needed {
                    padding_needed = false;
                    out.push_str(MESSAGE_PADDING);
                    out.push_str("=> ");
                } else {
                    out.push_str(" => ");
                }
                use std::fmt::Write;
                let _ = write!(out, "{scope}");
            });
            if !padding_needed && !single_line {
                out.push_str(NEW_LINE);
            }
        }
        write_message(out, &message, single_line);
        if let Some(exception) = entry.exception {
            write_message(out, &exception.to_string(), single_line);
        }
        if single_line {
            out.push_str(NEW_LINE);
        }
    }
}

fn write_message(out: &mut String, message: &str, single_line: bool) {
    if message.is_empty() {
        return;
    }
    if single_line {
        out.push(' ');
        write_replacing_new_lines(out, message, " ");
    } else {
        out.push_str(MESSAGE_PADDING);
        write_replacing_new_lines(out, message, NEW_LINE_WITH_PADDING);
        out.push_str(NEW_LINE);
    }
}
