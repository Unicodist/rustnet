//! `System.TimeOnly`: a time of day without a date.

use crate::date_parse::{self, Failure, Want};
use crate::globalization::{DateTimeStyles, IFormatProvider};
use crate::{DateTime, DateTimeKind, Exception, IFormattable, IParsable, Result, TimeSpan};
use std::fmt;
use std::ops::Sub;
use std::str::FromStr;

const TICKS_PER_DAY: i64 = TimeSpan::TICKS_PER_DAY;

/// `System.TimeOnly`: a time of day from 00:00:00 to 23:59:59.9999999, in
/// 100-nanosecond ticks. Arithmetic wraps around midnight.
///
/// ```
/// use rustnet_system::{TimeOnly, TimeSpan};
/// let opening = TimeOnly::new_hm(22, 0)?;
/// let (closing, wrapped_days) = opening.add_hours_wrapped(4.0);
/// assert_eq!((closing.hour(), wrapped_days), (2, 1));
/// assert!(TimeOnly::new_hm(1, 0)?.is_between(opening, closing));
/// assert_eq!(closing - opening, TimeSpan::from_hms(4, 0, 0));
/// assert_eq!(TimeOnly::parse("2:30 PM")?.to_string(), "14:30");
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct TimeOnly {
    ticks: i64,
}

impl TimeOnly {
    /// `TimeOnly.MinValue`: 00:00.
    pub const MIN_VALUE: TimeOnly = TimeOnly { ticks: 0 };
    /// `TimeOnly.MaxValue`: 23:59:59.9999999.
    pub const MAX_VALUE: TimeOnly = TimeOnly { ticks: TICKS_PER_DAY - 1 };

    /// `new TimeOnly(ticks)`
    pub fn from_ticks(ticks: i64) -> Result<TimeOnly> {
        if !(0..TICKS_PER_DAY).contains(&ticks) {
            return Err(Exception::argument_out_of_range(
                "ticks",
                "Ticks must be between 0 and and TimeOnly.MaxValue.Ticks.",
            ));
        }
        Ok(TimeOnly { ticks })
    }

    /// `new TimeOnly(hour, minute)`
    pub fn new_hm(hour: u32, minute: u32) -> Result<TimeOnly> {
        Self::new_hms_ms(hour, minute, 0, 0)
    }

    /// `new TimeOnly(hour, minute, second)`
    pub fn new_hms(hour: u32, minute: u32, second: u32) -> Result<TimeOnly> {
        Self::new_hms_ms(hour, minute, second, 0)
    }

    /// `new TimeOnly(hour, minute, second, millisecond)`
    pub fn new_hms_ms(hour: u32, minute: u32, second: u32, millisecond: u32) -> Result<TimeOnly> {
        Self::new_hms_us(hour, minute, second, millisecond, 0)
    }

    /// `new TimeOnly(hour, minute, second, millisecond, microsecond)`
    pub fn new_hms_us(hour: u32, minute: u32, second: u32, millisecond: u32, microsecond: u32) -> Result<TimeOnly> {
        if hour > 23 || minute > 59 || second > 59 {
            return Err(Exception::argument_out_of_range(
                "",
                "Hour, Minute, and Second parameters describe an un-representable DateTime.",
            ));
        }
        if millisecond > 999 {
            return Err(Exception::argument_out_of_range(
                "millisecond",
                "Valid values are between 0 and 999, inclusive.",
            ));
        }
        if microsecond > 999 {
            return Err(Exception::argument_out_of_range(
                "microsecond",
                "Valid values are between 0 and 999, inclusive.",
            ));
        }
        Ok(TimeOnly {
            ticks: TimeSpan::from_hms(i64::from(hour), i64::from(minute), i64::from(second)).ticks()
                + i64::from(millisecond) * TimeSpan::TICKS_PER_MILLISECOND
                + i64::from(microsecond) * 10,
        })
    }

    /// `TimeOnly.FromTimeSpan(timeSpan)`: fails outside 00:00–23:59:59.9999999.
    pub fn from_time_span(time_span: TimeSpan) -> Result<TimeOnly> {
        Self::from_ticks(time_span.ticks())
    }

    /// `TimeOnly.FromDateTime(dateTime)`: the time of day.
    pub fn from_date_time(date_time: DateTime) -> TimeOnly {
        TimeOnly { ticks: date_time.ticks() % TICKS_PER_DAY }
    }

    /// `Hour`
    pub fn hour(&self) -> u32 {
        (self.ticks / TimeSpan::TICKS_PER_HOUR) as u32
    }
    /// `Minute`
    pub fn minute(&self) -> u32 {
        (self.ticks / TimeSpan::TICKS_PER_MINUTE % 60) as u32
    }
    /// `Second`
    pub fn second(&self) -> u32 {
        (self.ticks / TimeSpan::TICKS_PER_SECOND % 60) as u32
    }
    /// `Millisecond`
    pub fn millisecond(&self) -> u32 {
        (self.ticks / TimeSpan::TICKS_PER_MILLISECOND % 1000) as u32
    }
    /// `Microsecond`
    pub fn microsecond(&self) -> u32 {
        (self.ticks / 10 % 1000) as u32
    }
    /// `Nanosecond`: always a multiple of 100.
    pub fn nanosecond(&self) -> u32 {
        (self.ticks % 10 * 100) as u32
    }
    /// `Ticks`
    pub fn ticks(&self) -> i64 {
        self.ticks
    }

    fn add_ticks_wrapped(&self, ticks: i64) -> (TimeOnly, i32) {
        let mut days = ticks / TICKS_PER_DAY;
        let mut new_ticks = ticks % TICKS_PER_DAY + self.ticks;
        if new_ticks < 0 {
            days -= 1;
            new_ticks += TICKS_PER_DAY;
        } else if new_ticks >= TICKS_PER_DAY {
            days += 1;
            new_ticks -= TICKS_PER_DAY;
        }
        (TimeOnly { ticks: new_ticks }, days as i32)
    }

    /// `Add(value)`: wraps around midnight.
    pub fn add(&self, value: TimeSpan) -> TimeOnly {
        self.add_ticks_wrapped(value.ticks()).0
    }
    /// `Add(value, out wrappedDays)`: also returns how many days were crossed
    /// (negative when going back).
    pub fn add_wrapped(&self, value: TimeSpan) -> (TimeOnly, i32) {
        self.add_ticks_wrapped(value.ticks())
    }
    /// `AddHours(value)`
    pub fn add_hours(&self, value: f64) -> TimeOnly {
        self.add_hours_wrapped(value).0
    }
    /// `AddHours(value, out wrappedDays)`
    pub fn add_hours_wrapped(&self, value: f64) -> (TimeOnly, i32) {
        self.add_ticks_wrapped((value * TimeSpan::TICKS_PER_HOUR as f64) as i64)
    }
    /// `AddMinutes(value)`
    pub fn add_minutes(&self, value: f64) -> TimeOnly {
        self.add_minutes_wrapped(value).0
    }
    /// `AddMinutes(value, out wrappedDays)`
    pub fn add_minutes_wrapped(&self, value: f64) -> (TimeOnly, i32) {
        self.add_ticks_wrapped((value * TimeSpan::TICKS_PER_MINUTE as f64) as i64)
    }

    /// `IsBetween(start, end)`: `start <= self < end`, where the range may
    /// wrap past midnight (`22:00`–`02:00` contains `01:00`).
    pub fn is_between(&self, start: TimeOnly, end: TimeOnly) -> bool {
        if start.ticks <= end.ticks {
            start.ticks <= self.ticks && self.ticks < end.ticks
        } else {
            self.ticks >= start.ticks || self.ticks < end.ticks
        }
    }

    /// `ToTimeSpan()`
    pub fn to_time_span(&self) -> TimeSpan {
        TimeSpan::from_ticks(self.ticks)
    }

    /// `Deconstruct(out hour, out minute)`
    pub fn deconstruct(&self) -> (u32, u32) {
        (self.hour(), self.minute())
    }
    /// `Deconstruct(out hour, out minute, out second)`
    pub fn deconstruct_hms(&self) -> (u32, u32, u32) {
        (self.hour(), self.minute(), self.second())
    }
    /// `Deconstruct(out hour, out minute, out second, out millisecond)`
    pub fn deconstruct_hms_ms(&self) -> (u32, u32, u32, u32) {
        (self.hour(), self.minute(), self.second(), self.millisecond())
    }
    /// `Deconstruct(out hour, out minute, out second, out millisecond, out microsecond)`
    pub fn deconstruct_hms_us(&self) -> (u32, u32, u32, u32, u32) {
        (self.hour(), self.minute(), self.second(), self.millisecond(), self.microsecond())
    }

    /// `CompareTo(value)`: -1, 0 or 1.
    pub fn compare_to(&self, value: TimeOnly) -> i32 {
        self.cmp(&value) as i32
    }

    fn as_date_time(&self) -> DateTime {
        DateTime::from_raw(self.ticks, DateTimeKind::Unspecified)
    }

    /// `ToString(format)` in the invariant culture. Standard formats: `t`,
    /// `T`, `o`/`O` (`HH:mm:ss.fffffff`) and `r`/`R` (`HH:mm:ss`). Custom
    /// formats may not contain date or offset specifiers (`d`, `M`, `y`, `/`,
    /// `z`, `k`).
    pub fn to_string_format(&self, format: &str) -> Result<String> {
        let mut out = String::with_capacity(16);
        self.format_into(&mut out, format)?;
        Ok(out)
    }

    fn format_into(&self, out: &mut String, format: &str) -> Result<()> {
        let mut chars = format.chars();
        let pattern = match (chars.next(), chars.next()) {
            (None, _) => "t",
            (Some(c), None) => match c.to_ascii_lowercase() {
                'o' => "HH':'mm':'ss'.'fffffff",
                'r' => "HH':'mm':'ss",
                't' => format,
                _ => return Err(crate::date_format::invalid_format()),
            },
            _ => {
                validate_custom_time_only_format(format)?;
                format
            }
        };
        crate::date_format::format(out, self.as_date_time(), pattern, None)
    }

    /// `ToLongTimeString()`: format `T`.
    pub fn to_long_time_string(&self) -> String {
        self.to_string_format("T").unwrap_or_default()
    }

    /// `ToShortTimeString()`: format `t`.
    pub fn to_short_time_string(&self) -> String {
        self.to_string()
    }

    /// `TimeOnly.Parse(s)`: `H:mm[:ss[.fffffff]]` or `h:mm[:ss] tt`; a date
    /// or offset in `s` is an error.
    pub fn parse(s: &str) -> Result<TimeOnly> {
        Self::parse_styles(s, DateTimeStyles::NONE)
    }

    /// `TimeOnly.Parse(s, provider, style)`. Only the white space styles are allowed.
    pub fn parse_styles(s: &str, styles: DateTimeStyles) -> Result<TimeOnly> {
        Self::general(s, styles)?
    }

    fn general(s: &str, styles: DateTimeStyles) -> Parse<TimeOnly> {
        styles.validate_white_space_only()?;
        finish(s, date_parse::parse_general(s, styles | DateTimeStyles::NO_CURRENT_DATE_DEFAULT, false, Want::Time))
    }

    /// `TimeOnly.TryParse(s, out result)`
    pub fn try_parse(s: &str) -> Option<TimeOnly> {
        Self::parse(s).ok()
    }

    /// `TimeOnly.TryParse(s, provider, style, out result)`. Invalid styles
    /// still fail with `ArgumentException`, as in .NET.
    pub fn try_parse_styles(s: &str, styles: DateTimeStyles) -> Result<Option<TimeOnly>> {
        Ok(Self::general(s, styles)?.ok())
    }

    /// `TimeOnly.ParseExact(s, format)` (`o`/`O` and `r`/`R` mean
    /// `HH:mm:ss.fffffff` and `HH:mm:ss`).
    pub fn parse_exact(s: &str, format: &str) -> Result<TimeOnly> {
        Self::parse_exact_styles(s, format, DateTimeStyles::NONE)
    }

    /// `TimeOnly.ParseExact(s, format, provider, style)`
    pub fn parse_exact_styles(s: &str, format: &str, styles: DateTimeStyles) -> Result<TimeOnly> {
        Self::exact(s, format, styles)?
    }

    /// `TimeOnly.ParseExact(s, formats, provider, style)`: the first matching format wins.
    pub fn parse_exact_multiple(s: &str, formats: &[&str], styles: DateTimeStyles) -> Result<TimeOnly> {
        Self::exact_multiple(s, formats, styles)?
    }

    /// `TimeOnly.TryParseExact(s, format, out result)`. A bad format still
    /// fails with `FormatException`, as in .NET.
    pub fn try_parse_exact(s: &str, format: &str) -> Result<Option<TimeOnly>> {
        Self::try_parse_exact_styles(s, format, DateTimeStyles::NONE)
    }

    /// `TimeOnly.TryParseExact(s, format, provider, style, out result)`
    pub fn try_parse_exact_styles(s: &str, format: &str, styles: DateTimeStyles) -> Result<Option<TimeOnly>> {
        Ok(Self::exact(s, format, styles)?.ok())
    }

    /// `TimeOnly.TryParseExact(s, formats, provider, style, out result)`
    pub fn try_parse_exact_multiple(s: &str, formats: &[&str], styles: DateTimeStyles) -> Result<Option<TimeOnly>> {
        Ok(Self::exact_multiple(s, formats, styles)?.ok())
    }

    fn exact(s: &str, format: &str, styles: DateTimeStyles) -> Parse<TimeOnly> {
        styles.validate_white_space_only()?;
        finish(s, date_parse::parse_exact(s, expand(format), styles, false))
    }

    fn exact_multiple(s: &str, formats: &[&str], styles: DateTimeStyles) -> Parse<TimeOnly> {
        styles.validate_white_space_only()?;
        if formats.is_empty() {
            return Err(Failure::NoFormatSpecifier.to_exception(s));
        }
        for format in formats {
            if format.is_empty() {
                return Err(Exception::format("Format specifier was invalid."));
            }
            if let Ok(Ok(time)) = finish(s, date_parse::parse_exact(s, expand(format), styles, false)) {
                return Ok(Ok(time));
            }
        }
        Ok(Err(bad_time_only(s)))
    }
}

type Parse<T> = Result<std::result::Result<T, Exception>>;

fn expand(format: &str) -> &str {
    match format {
        "o" | "O" => "HH':'mm':'ss'.'fffffff",
        "r" | "R" => "HH':'mm':'ss",
        _ => format,
    }
}

fn bad_time_only(s: &str) -> Exception {
    Exception::format(format!("String '{s}' was not recognized as a valid TimeOnly."))
}

fn finish(s: &str, parsed: std::result::Result<date_parse::Parsed, Failure>) -> Parse<TimeOnly> {
    Ok(match parsed {
        Ok(p) if p.flags.time_zone_used || p.flags.time_zone_utc || p.flags.parsed_month_name => {
            Err(Exception::format(format!("String '{s}' contains parts which are not specific to the TimeOnly.")))
        }
        Ok(p) => Ok(TimeOnly::from_date_time(p.date)),
        Err(Failure::BadFormatSpecifier(_)) => return Err(Exception::format("Format specifier was invalid.")),
        Err(Failure::NoFormatSpecifier) => return Err(Failure::NoFormatSpecifier.to_exception(s)),
        Err(_) => Err(bad_time_only(s)),
    })
}

/// `DateTimeFormat.IsValidCustomTimeOnlyFormat`
fn validate_custom_time_only_format(format: &str) -> Result<()> {
    let chars: Vec<char> = format.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '\\' => {
                if i == chars.len() - 1 {
                    return Err(crate::date_format::invalid_format());
                }
                i += 2;
            }
            q @ ('\'' | '"') => {
                i += 1;
                while i < chars.len() && chars[i] != q {
                    i += 1;
                }
                if i >= chars.len() {
                    return Err(Exception::format(format!(
                        "Cannot find a matching quote character for the character '{q}'."
                    )));
                }
                i += 1;
            }
            'd' | 'M' | 'y' | '/' | 'z' | 'k' => return Err(crate::date_format::invalid_format()),
            _ => i += 1,
        }
    }
    Ok(())
}

impl Sub for TimeOnly {
    type Output = TimeSpan;
    /// `t1 - t2`: the time from `t2` forward to `t1`, always 0–24 hours.
    fn sub(self, rhs: TimeOnly) -> TimeSpan {
        let diff = self.ticks - rhs.ticks;
        TimeSpan::from_ticks(if diff < 0 { diff + TICKS_PER_DAY } else { diff })
    }
}

impl fmt::Display for TimeOnly {
    /// `ToString()`: the invariant short time, `HH:mm`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut out = String::with_capacity(5);
        self.format_into(&mut out, "t").map_err(|_| fmt::Error)?;
        f.write_str(&out)
    }
}

impl FromStr for TimeOnly {
    type Err = Exception;
    fn from_str(s: &str) -> Result<Self> {
        Self::parse(s)
    }
}

impl IFormattable for TimeOnly {
    /// `TryFormat(destination, format, provider)` in the invariant culture.
    fn format_to(&self, destination: &mut String, format: &str, _provider: Option<&dyn IFormatProvider>) -> Result<()> {
        let len = destination.len();
        let result = self.format_into(destination, format);
        if result.is_err() {
            destination.truncate(len);
        }
        result
    }
}

impl IParsable for TimeOnly {
    fn parse_provider(s: &str, _provider: Option<&dyn IFormatProvider>) -> Result<Self> {
        TimeOnly::parse(s)
    }
}

impl From<TimeOnly> for TimeSpan {
    fn from(value: TimeOnly) -> TimeSpan {
        value.to_time_span()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ExceptionKind;

    fn t(h: u32, m: u32, s: u32) -> TimeOnly {
        TimeOnly::new_hms(h, m, s).unwrap()
    }

    #[test]
    fn construction_and_properties() {
        let time = TimeOnly::new_hms_us(14, 5, 9, 42, 7).unwrap();
        assert_eq!(time.deconstruct_hms_us(), (14, 5, 9, 42, 7));
        assert_eq!(time.deconstruct(), (14, 5));
        assert_eq!(time.deconstruct_hms(), (14, 5, 9));
        assert_eq!(time.deconstruct_hms_ms(), (14, 5, 9, 42));
        assert_eq!(TimeOnly::from_ticks(time.ticks() + 3).unwrap().nanosecond(), 300);
        assert_eq!(TimeOnly::MAX_VALUE.ticks(), TICKS_PER_DAY - 1);
        assert!(TimeOnly::from_ticks(TICKS_PER_DAY).is_err());
        assert!(TimeOnly::from_ticks(-1).is_err());
        assert_eq!(*TimeOnly::new_hm(24, 0).unwrap_err().kind(), ExceptionKind::ArgumentOutOfRangeException);
        assert!(TimeOnly::new_hms_ms(1, 0, 0, 1000).is_err());
        assert!(TimeOnly::from_time_span(TimeSpan::from_hms(25, 0, 0)).is_err());
        assert_eq!(TimeOnly::from_time_span(TimeSpan::from_hms(1, 2, 3)).unwrap(), t(1, 2, 3));
        assert_eq!(TimeOnly::from_date_time(DateTime::new_hms(2026, 3, 7, 14, 5, 9).unwrap()), t(14, 5, 9));
        assert_eq!(TimeSpan::from(t(1, 0, 0)), TimeSpan::from_hms(1, 0, 0));
        assert_eq!(t(1, 0, 0).compare_to(t(2, 0, 0)), -1);
    }

    #[test]
    fn wrapping_arithmetic() {
        let late = t(23, 0, 0);
        assert_eq!(late.add_hours_wrapped(2.0), (t(1, 0, 0), 1));
        assert_eq!(late.add_hours_wrapped(-47.0), (t(0, 0, 0), -1));
        assert_eq!(t(1, 0, 0).add_minutes_wrapped(-90.0), (t(23, 30, 0), -1));
        assert_eq!(late.add(TimeSpan::from_hms(49, 0, 0)), t(0, 0, 0));
        assert_eq!(late.add_wrapped(TimeSpan::from_hms(49, 0, 0)), (t(0, 0, 0), 3));
        assert_eq!(t(1, 0, 0) - t(23, 0, 0), TimeSpan::from_hms(2, 0, 0));
        assert_eq!(t(23, 0, 0) - t(1, 0, 0), TimeSpan::from_hms(22, 0, 0));
        assert!(t(1, 0, 0).is_between(t(22, 0, 0), t(2, 0, 0)));
        assert!(!t(2, 0, 0).is_between(t(22, 0, 0), t(2, 0, 0)));
        assert!(t(22, 0, 0).is_between(t(22, 0, 0), t(2, 0, 0)));
        assert!(t(10, 0, 0).is_between(t(9, 0, 0), t(17, 0, 0)));
        assert!(!t(17, 0, 0).is_between(t(9, 0, 0), t(17, 0, 0)));
        assert!(!t(9, 0, 0).is_between(t(9, 0, 0), t(9, 0, 0)));
    }

    #[test]
    fn formatting() {
        let time = TimeOnly::new_hms_ms(14, 5, 9, 42).unwrap();
        assert_eq!(time.to_string(), "14:05");
        assert_eq!(time.to_short_time_string(), "14:05");
        assert_eq!(time.to_long_time_string(), "14:05:09");
        assert_eq!(time.to_string_format("o").unwrap(), "14:05:09.0420000");
        assert_eq!(time.to_string_format("R").unwrap(), "14:05:09");
        assert_eq!(time.to_string_format("h:mm tt").unwrap(), "2:05 PM");
        for bad in ["d", "D", "G", "s", "u", "x", "HH:mm dd", "yyyy", "HH/mm", "zzz", "'open", "HH\\"] {
            assert!(time.to_string_format(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn parsing() {
        assert_eq!(TimeOnly::parse("14:05").unwrap(), t(14, 5, 0));
        assert_eq!(TimeOnly::parse(" 2:05:09 pm ").unwrap(), t(14, 5, 9));
        assert_eq!(TimeOnly::parse("14:05:09.042").unwrap().millisecond(), 42);
        assert_eq!("09:00".parse::<TimeOnly>().unwrap(), t(9, 0, 0));
        assert!(TimeOnly::try_parse("2026-03-07").is_none());
        assert!(TimeOnly::try_parse("25:00").is_none());
        let err = TimeOnly::parse("nope").unwrap_err();
        assert_eq!(err.message(), "String 'nope' was not recognized as a valid TimeOnly.");
        assert_eq!(TimeOnly::parse_exact("14h05", "HH'h'mm").unwrap(), t(14, 5, 0));
        assert_eq!(TimeOnly::parse_exact("14:05:09.0420000", "o").unwrap().millisecond(), 42);
        assert_eq!(TimeOnly::parse_exact("14:05:09", "R").unwrap(), t(14, 5, 9));
        let err = TimeOnly::parse_exact("Mar 14:05", "MMM HH:mm").unwrap_err();
        assert_eq!(err.message(), "String 'Mar 14:05' contains parts which are not specific to the TimeOnly.");
        assert_eq!(
            TimeOnly::parse_exact_multiple("2 PM", &["HH:mm", "h tt"], DateTimeStyles::NONE).unwrap(),
            t(14, 0, 0)
        );
        assert_eq!(TimeOnly::try_parse_exact("14:5", "HH:mm").unwrap(), None);
        assert!(TimeOnly::try_parse_exact("14:05", "").is_err());
        assert!(TimeOnly::try_parse_exact_multiple("14:05", &[], DateTimeStyles::NONE).is_err());
        assert!(TimeOnly::parse_exact_styles("14:05", "HH:mm", DateTimeStyles::ADJUST_TO_UNIVERSAL).is_err());
    }
}
