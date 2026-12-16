//! `LogLevel`.

use rustnet_system::{Exception, Result};
use std::fmt;
use std::str::FromStr;

/// `LogLevel`: the severity of a log entry, from [`Trace`](LogLevel::Trace)
/// (most verbose) to [`Critical`](LogLevel::Critical), plus
/// [`None`](LogLevel::None), which only appears in filters and disables
/// logging.
///
/// Levels are ordered, so `level >= LogLevel::Warning` works as in C#.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum LogLevel {
    /// Most detailed messages; may contain sensitive data. Off by default.
    Trace = 0,
    /// Interactive investigation during development.
    Debug = 1,
    /// The general flow of the application. The default minimum level.
    #[default]
    Information = 2,
    /// Abnormal or unexpected events that do not stop execution.
    Warning = 3,
    /// Failures of the current operation, not of the application.
    Error = 4,
    /// Unrecoverable failures that need immediate attention.
    Critical = 5,
    /// Writes nothing. Used as a filter level to turn a category off.
    None = 6,
}

impl LogLevel {
    /// Every level, from `Trace` to `None`.
    pub const ALL: [LogLevel; 7] = [
        LogLevel::Trace,
        LogLevel::Debug,
        LogLevel::Information,
        LogLevel::Warning,
        LogLevel::Error,
        LogLevel::Critical,
        LogLevel::None,
    ];

    /// The level for a numeric value (`(LogLevel)value` in C#), or `None`
    /// when out of range.
    pub const fn from_u8(value: u8) -> Option<LogLevel> {
        Some(match value {
            0 => LogLevel::Trace,
            1 => LogLevel::Debug,
            2 => LogLevel::Information,
            3 => LogLevel::Warning,
            4 => LogLevel::Error,
            5 => LogLevel::Critical,
            6 => LogLevel::None,
            _ => return Option::None,
        })
    }

    /// The enum member name, as `LogLevel.ToString()` returns it.
    pub const fn name(self) -> &'static str {
        match self {
            LogLevel::Trace => "Trace",
            LogLevel::Debug => "Debug",
            LogLevel::Information => "Information",
            LogLevel::Warning => "Warning",
            LogLevel::Error => "Error",
            LogLevel::Critical => "Critical",
            LogLevel::None => "None",
        }
    }

    /// `Enum.TryParse<LogLevel>(value, ignoreCase: true)`: accepts member
    /// names in any case and the numeric values `0` to `6`.
    pub fn try_parse(value: &str) -> Option<LogLevel> {
        let value = value.trim();
        if let Ok(n) = value.parse::<u8>() {
            return LogLevel::from_u8(n);
        }
        LogLevel::ALL.into_iter().find(|level| level.name().eq_ignore_ascii_case(value))
    }

    /// `Enum.Parse<LogLevel>(value, ignoreCase: true)`: fails with
    /// `ArgumentException` for unknown names.
    pub fn parse(value: &str) -> Result<LogLevel> {
        LogLevel::try_parse(value).ok_or_else(|| {
            Exception::argument(
                "value",
                format!("Requested value '{value}' was not found. Expected a LogLevel name or a number from 0 to 6."),
            )
        })
    }
}

impl fmt::Display for LogLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(self.name())
    }
}

impl FromStr for LogLevel {
    type Err = Exception;
    fn from_str(s: &str) -> Result<Self> {
        LogLevel::parse(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordering_names_and_parsing() {
        assert!(LogLevel::Trace < LogLevel::Debug && LogLevel::Critical < LogLevel::None);
        assert_eq!(LogLevel::default(), LogLevel::Information);
        for level in LogLevel::ALL {
            assert_eq!(LogLevel::parse(level.name()).unwrap(), level);
            assert_eq!(LogLevel::try_parse(&level.name().to_uppercase()), Some(level));
            assert_eq!(LogLevel::from_u8(level as u8), Some(level));
            assert_eq!(level.to_string(), level.name());
        }
        assert_eq!(LogLevel::try_parse(" warning "), Some(LogLevel::Warning));
        assert_eq!(LogLevel::try_parse("3"), Some(LogLevel::Warning));
        assert_eq!(LogLevel::try_parse("7"), None);
        assert_eq!(LogLevel::try_parse("Verbose"), None);
        assert_eq!("Error".parse::<LogLevel>().unwrap(), LogLevel::Error);
        assert!(LogLevel::parse("nope").unwrap_err().to_string().contains("'nope'"));
        assert_eq!(format!("{:<8}|", LogLevel::Debug), "Debug   |");
    }
}
