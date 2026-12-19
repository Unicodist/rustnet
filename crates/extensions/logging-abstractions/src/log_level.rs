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

/// Serialized as its name (`"Warning"`); deserialized like
/// [`LogLevel::parse`], from a name in any case or a number from 0 to 6, the
/// way the .NET configuration binder reads enums.
#[cfg(feature = "serde")]
impl serde::Serialize for LogLevel {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(self.name())
    }
}

#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for LogLevel {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        struct Visitor;
        impl serde::de::Visitor<'_> for Visitor {
            type Value = LogLevel;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a LogLevel name or a number from 0 to 6")
            }
            fn visit_str<E: serde::de::Error>(self, value: &str) -> std::result::Result<LogLevel, E> {
                LogLevel::try_parse(value).ok_or_else(|| E::invalid_value(serde::de::Unexpected::Str(value), &self))
            }
            fn visit_u64<E: serde::de::Error>(self, value: u64) -> std::result::Result<LogLevel, E> {
                u8::try_from(value)
                    .ok()
                    .and_then(LogLevel::from_u8)
                    .ok_or_else(|| E::invalid_value(serde::de::Unexpected::Unsigned(value), &self))
            }
            fn visit_i64<E: serde::de::Error>(self, value: i64) -> std::result::Result<LogLevel, E> {
                u64::try_from(value)
                    .map_err(|_| E::invalid_value(serde::de::Unexpected::Signed(value), &self))
                    .and_then(|v| self.visit_u64(v))
            }
        }
        deserializer.deserialize_str(Visitor)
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
