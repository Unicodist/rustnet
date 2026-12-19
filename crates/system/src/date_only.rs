//! `System.DateOnly`: a calendar date without a time of day.

use crate::date_parse::{self, Failure, Want};
use crate::date_time::{date_to_days, days_to_date};
use crate::globalization::{DateTimeStyles, IFormatProvider};
use crate::{DateTime, DateTimeKind, DayOfWeek, Exception, IFormattable, IParsable, Result, TimeOnly, TimeSpan};
use std::fmt;
use std::str::FromStr;

/// The day number of 9999-12-31.
const MAX_DAY_NUMBER: u32 = 3_652_058;

/// `System.DateOnly`: a date from 0001-01-01 to 9999-12-31, stored as the
/// number of days since 0001-01-01.
///
/// ```
/// use rustnet_system::{DateOnly, DayOfWeek};
/// let d = DateOnly::new(2026, 3, 7)?;
/// assert_eq!(d.day_of_week(), DayOfWeek::Saturday);
/// assert_eq!(d.add_months(1)?.to_string_format("o")?, "2026-04-07");
/// assert_eq!(DateOnly::parse_exact("07.03.2026", "dd.MM.yyyy")?, d);
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct DateOnly {
    day_number: u32,
}

impl DateOnly {
    /// `DateOnly.MinValue`: 0001-01-01.
    pub const MIN_VALUE: DateOnly = DateOnly { day_number: 0 };
    /// `DateOnly.MaxValue`: 9999-12-31.
    pub const MAX_VALUE: DateOnly = DateOnly { day_number: MAX_DAY_NUMBER };

    /// `new DateOnly(year, month, day)`
    pub fn new(year: i32, month: u32, day: u32) -> Result<DateOnly> {
        Ok(DateOnly { day_number: date_to_days(year, month, day)? as u32 })
    }

    /// `DateOnly.FromDayNumber(dayNumber)`: days since 0001-01-01.
    pub fn from_day_number(day_number: i32) -> Result<DateOnly> {
        match u32::try_from(day_number) {
            Ok(n) if n <= MAX_DAY_NUMBER => Ok(DateOnly { day_number: n }),
            _ => Err(Exception::argument_out_of_range(
                "dayNumber",
                "Day number must be between 0 and DateOnly.MaxValue.DayNumber.",
            )),
        }
    }

    /// `DateOnly.FromDateTime(dateTime)`: the date part.
    pub fn from_date_time(date_time: DateTime) -> DateOnly {
        DateOnly { day_number: (date_time.ticks() / TimeSpan::TICKS_PER_DAY) as u32 }
    }

    fn parts(self) -> (i32, u32, u32) {
        days_to_date(i64::from(self.day_number))
    }

    /// `Year`
    pub fn year(&self) -> i32 {
        self.parts().0
    }
    /// `Month`
    pub fn month(&self) -> u32 {
        self.parts().1
    }
    /// `Day`
    pub fn day(&self) -> u32 {
        self.parts().2
    }
    /// `DayOfWeek`
    pub fn day_of_week(&self) -> DayOfWeek {
        DayOfWeek::from_number((self.day_number + 1) % 7)
    }
    /// `DayOfYear`
    pub fn day_of_year(&self) -> u32 {
        self.to_date_time(TimeOnly::MIN_VALUE).day_of_year()
    }
    /// `DayNumber`: days since 0001-01-01.
    pub fn day_number(&self) -> i32 {
        self.day_number as i32
    }

    /// `AddDays(value)`
    pub fn add_days(&self, value: i32) -> Result<DateOnly> {
        let n = i64::from(self.day_number) + i64::from(value);
        if !(0..=i64::from(MAX_DAY_NUMBER)).contains(&n) {
            return Err(Exception::argument_out_of_range("value", "Value to add was out of range."));
        }
        Ok(DateOnly { day_number: n as u32 })
    }

    /// `AddMonths(value)`: the day is clamped to the new month's length.
    pub fn add_months(&self, value: i32) -> Result<DateOnly> {
        Ok(Self::from_date_time(self.to_date_time(TimeOnly::MIN_VALUE).add_months(value)?))
    }

    /// `AddYears(value)`: February 29 becomes February 28 in other years.
    pub fn add_years(&self, value: i32) -> Result<DateOnly> {
        Ok(Self::from_date_time(self.to_date_time(TimeOnly::MIN_VALUE).add_years(value)?))
    }

    /// `ToDateTime(time)`: a `DateTime` of kind `Unspecified`.
    pub fn to_date_time(&self, time: TimeOnly) -> DateTime {
        DateTime::from_raw(
            i64::from(self.day_number) * TimeSpan::TICKS_PER_DAY + time.ticks(),
            DateTimeKind::Unspecified,
        )
    }

    /// `ToDateTime(time, kind)`
    pub fn to_date_time_kind(&self, time: TimeOnly, kind: DateTimeKind) -> DateTime {
        self.to_date_time(time).specify_kind(kind)
    }

    /// `Deconstruct(out year, out month, out day)`
    pub fn deconstruct(&self) -> (i32, u32, u32) {
        self.parts()
    }

    /// `CompareTo(value)`: -1, 0 or 1.
    pub fn compare_to(&self, value: DateOnly) -> i32 {
        self.cmp(&value) as i32
    }

    /// `ToString(format)` in the invariant culture. Standard formats: `d`,
    /// `D`, `m`/`M`, `y`/`Y`, `o`/`O` (`yyyy-MM-dd`) and `r`/`R`
    /// (`ddd, dd MMM yyyy`). Custom formats may not contain time or offset
    /// specifiers (`h`, `H`, `m`, `s`, `f`, `F`, `t`, `z`, `K`, `:`).
    pub fn to_string_format(&self, format: &str) -> Result<String> {
        let mut out = String::with_capacity(16);
        self.format_into(&mut out, format)?;
        Ok(out)
    }

    fn format_into(&self, out: &mut String, format: &str) -> Result<()> {
        let date = self.to_date_time(TimeOnly::MIN_VALUE);
        let mut chars = format.chars();
        let pattern = match (chars.next(), chars.next()) {
            (None, _) => "d",
            (Some(c), None) => match c.to_ascii_lowercase() {
                'o' => "yyyy'-'MM'-'dd",
                'r' => "ddd, dd MMM yyyy",
                'm' | 'd' | 'y' => format,
                _ => return Err(crate::date_format::invalid_format()),
            },
            _ => {
                validate_custom_date_only_format(format)?;
                format
            }
        };
        crate::date_format::format(out, date, pattern, None)
    }

    /// `ToLongDateString()`: format `D`.
    pub fn to_long_date_string(&self) -> String {
        self.to_string_format("D").unwrap_or_default()
    }

    /// `ToShortDateString()`: format `d`.
    pub fn to_short_date_string(&self) -> String {
        self.to_string()
    }

    /// `DateOnly.Parse(s)`: ISO 8601 (`yyyy-MM-dd`) or an invariant culture
    /// date pattern; a time or offset in `s` is an error.
    pub fn parse(s: &str) -> Result<DateOnly> {
        Self::parse_styles(s, DateTimeStyles::NONE)
    }

    /// `DateOnly.Parse(s, provider, style)`. Only the white space styles are allowed.
    pub fn parse_styles(s: &str, styles: DateTimeStyles) -> Result<DateOnly> {
        styles.validate_white_space_only()?;
        finish(s, date_parse::parse_general(s, styles, false, Want::Date))?
    }

    /// `DateOnly.TryParse(s, out result)`
    pub fn try_parse(s: &str) -> Option<DateOnly> {
        Self::parse(s).ok()
    }

    /// `DateOnly.TryParse(s, provider, style, out result)`. Invalid styles
    /// still fail with `ArgumentException`, as in .NET.
    pub fn try_parse_styles(s: &str, styles: DateTimeStyles) -> Result<Option<DateOnly>> {
        styles.validate_white_space_only()?;
        Ok(finish(s, date_parse::parse_general(s, styles, false, Want::Date))?.ok())
    }

    /// `DateOnly.ParseExact(s, format)`: `s` must match `format` exactly
    /// (`o`/`O` and `r`/`R` mean `yyyy-MM-dd` and `ddd, dd MMM yyyy`).
    pub fn parse_exact(s: &str, format: &str) -> Result<DateOnly> {
        Self::parse_exact_styles(s, format, DateTimeStyles::NONE)
    }

    /// `DateOnly.ParseExact(s, format, provider, style)`
    pub fn parse_exact_styles(s: &str, format: &str, styles: DateTimeStyles) -> Result<DateOnly> {
        Self::exact(s, format, styles)?
    }

    fn exact(s: &str, format: &str, styles: DateTimeStyles) -> Parse<DateOnly> {
        styles.validate_white_space_only()?;
        finish(s, date_parse::parse_exact(s, expand(format), styles, false))
    }

    fn exact_multiple(s: &str, formats: &[&str], styles: DateTimeStyles) -> Parse<DateOnly> {
        styles.validate_white_space_only()?;
        let formats: Vec<&str> = formats.iter().map(|f| expand(f)).collect();
        finish(s, parse_multiple(s, &formats, styles))
    }

    /// `DateOnly.ParseExact(s, formats, provider, style)`: the first matching format wins.
    pub fn parse_exact_multiple(s: &str, formats: &[&str], styles: DateTimeStyles) -> Result<DateOnly> {
        Self::exact_multiple(s, formats, styles)?
    }

    /// `DateOnly.TryParseExact(s, format, out result)`. A bad format still
    /// fails with `FormatException`, as in .NET.
    pub fn try_parse_exact(s: &str, format: &str) -> Result<Option<DateOnly>> {
        Self::try_parse_exact_styles(s, format, DateTimeStyles::NONE)
    }

    /// `DateOnly.TryParseExact(s, format, provider, style, out result)`
    pub fn try_parse_exact_styles(s: &str, format: &str, styles: DateTimeStyles) -> Result<Option<DateOnly>> {
        Ok(Self::exact(s, format, styles)?.ok())
    }

    /// `DateOnly.TryParseExact(s, formats, provider, style, out result)`
    pub fn try_parse_exact_multiple(s: &str, formats: &[&str], styles: DateTimeStyles) -> Result<Option<DateOnly>> {
        Ok(Self::exact_multiple(s, formats, styles)?.ok())
    }
}

/// `DateOnly`'s own meaning of the `o` and `r` formats.
fn expand(format: &str) -> &str {
    match format {
        "o" | "O" => "yyyy'-'MM'-'dd",
        "r" | "R" => "ddd, dd MMM yyyy",
        _ => format,
    }
}

/// Like `TryParseExactMultiple`, but a format that matches yet carries an
/// offset does not stop the search (each format is checked on its own in
/// .NET's `DateOnly` loop).
fn parse_multiple(
    s: &str,
    formats: &[&str],
    styles: DateTimeStyles,
) -> std::result::Result<date_parse::Parsed, Failure> {
    if formats.is_empty() {
        return Err(Failure::NoFormatSpecifier);
    }
    for format in formats {
        if format.is_empty() {
            return Err(Failure::BadFormatSpecifier(String::new()));
        }
        if let Ok(parsed) = date_parse::parse_exact(s, format, styles, false) {
            if !parsed.flags.time_zone_used && !parsed.flags.time_zone_utc {
                return Ok(parsed);
            }
        }
    }
    Err(Failure::BadDateTime)
}

/// The outer error is a bad format (thrown even by `TryParseExact`); the
/// inner one a string that does not parse.
type Parse<T> = Result<std::result::Result<T, Exception>>;

fn finish(s: &str, parsed: std::result::Result<date_parse::Parsed, Failure>) -> Parse<DateOnly> {
    Ok(match parsed {
        Ok(p) if p.flags.time_zone_used || p.flags.time_zone_utc => {
            Err(Exception::format(format!("String '{s}' contains parts which are not specific to the DateOnly.")))
        }
        Ok(p) => Ok(DateOnly::from_date_time(p.date)),
        Err(Failure::BadFormatSpecifier(_)) => return Err(Exception::format("Format specifier was invalid.")),
        Err(Failure::NoFormatSpecifier) => return Err(Failure::NoFormatSpecifier.to_exception(s)),
        Err(_) => Err(Exception::format(format!("String '{s}' was not recognized as a valid DateOnly."))),
    })
}

/// `DateTimeFormat.IsValidCustomDateOnlyFormat`
fn validate_custom_date_only_format(format: &str) -> Result<()> {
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
            ':' | 't' | 'f' | 'F' | 'h' | 'H' | 'm' | 's' | 'z' | 'K' => {
                return Err(crate::date_format::invalid_format());
            }
            _ => i += 1,
        }
    }
    Ok(())
}

impl fmt::Display for DateOnly {
    /// `ToString()`: the invariant short date, `MM/dd/yyyy`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut out = String::with_capacity(10);
        self.format_into(&mut out, "d").map_err(|_| fmt::Error)?;
        f.write_str(&out)
    }
}

impl FromStr for DateOnly {
    type Err = Exception;
    fn from_str(s: &str) -> Result<Self> {
        Self::parse(s)
    }
}

impl IFormattable for DateOnly {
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

impl IParsable for DateOnly {
    fn parse_provider(s: &str, _provider: Option<&dyn IFormatProvider>) -> Result<Self> {
        DateOnly::parse(s)
    }
}

impl From<DateOnly> for DateTime {
    /// The date at midnight, kind `Unspecified`.
    fn from(value: DateOnly) -> DateTime {
        value.to_date_time(TimeOnly::MIN_VALUE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ExceptionKind;

    fn d(y: i32, m: u32, day: u32) -> DateOnly {
        DateOnly::new(y, m, day).unwrap()
    }

    #[test]
    fn construction_and_properties() {
        let date = d(2026, 3, 7);
        assert_eq!(date.deconstruct(), (2026, 3, 7));
        assert_eq!(date.day_of_week(), DayOfWeek::Saturday);
        assert_eq!(date.day_of_year(), 66);
        assert_eq!(DateOnly::MIN_VALUE.day_number(), 0);
        assert_eq!(DateOnly::MAX_VALUE.deconstruct(), (9999, 12, 31));
        assert_eq!(DateOnly::MAX_VALUE.day_number(), 3_652_058);
        assert_eq!(DateOnly::from_day_number(date.day_number()).unwrap(), date);
        assert_eq!(DateOnly::default(), DateOnly::MIN_VALUE);
        assert!(DateOnly::from_day_number(-1).is_err());
        assert!(DateOnly::from_day_number(3_652_059).is_err());
        assert_eq!(*DateOnly::new(2026, 2, 29).unwrap_err().kind(), ExceptionKind::ArgumentOutOfRangeException);
        assert_eq!(DateOnly::from_date_time(DateTime::new_hms(2026, 3, 7, 23, 59, 59).unwrap()), date);
        assert_eq!(DateTime::from(date), DateTime::new(2026, 3, 7).unwrap());
        assert!(d(2026, 3, 7) < d(2026, 3, 8));
        assert_eq!(d(2026, 3, 7).compare_to(d(2025, 1, 1)), 1);
    }

    #[test]
    fn arithmetic() {
        let date = d(2024, 1, 31);
        assert_eq!(date.add_days(30).unwrap(), d(2024, 3, 1));
        assert_eq!(date.add_days(-31).unwrap(), d(2023, 12, 31));
        assert_eq!(date.add_months(1).unwrap(), d(2024, 2, 29));
        assert_eq!(d(2024, 2, 29).add_years(1).unwrap(), d(2025, 2, 28));
        assert!(DateOnly::MAX_VALUE.add_days(1).is_err());
        assert!(DateOnly::MIN_VALUE.add_days(-1).is_err());
        assert!(DateOnly::MAX_VALUE.add_months(1).is_err());
        let t = TimeOnly::new_hms(10, 30, 0).unwrap();
        assert_eq!(date.to_date_time(t), DateTime::new_hms(2024, 1, 31, 10, 30, 0).unwrap());
        assert_eq!(date.to_date_time_kind(t, DateTimeKind::Utc).kind(), DateTimeKind::Utc);
    }

    #[test]
    fn formatting() {
        let date = d(2026, 3, 7);
        assert_eq!(date.to_string(), "03/07/2026");
        assert_eq!(date.to_short_date_string(), "03/07/2026");
        assert_eq!(date.to_long_date_string(), "Saturday, 07 March 2026");
        assert_eq!(date.to_string_format("").unwrap(), "03/07/2026");
        assert_eq!(date.to_string_format("o").unwrap(), "2026-03-07");
        assert_eq!(date.to_string_format("O").unwrap(), "2026-03-07");
        assert_eq!(date.to_string_format("R").unwrap(), "Sat, 07 Mar 2026");
        assert_eq!(date.to_string_format("M").unwrap(), "March 07");
        assert_eq!(date.to_string_format("Y").unwrap(), "2026 March");
        assert_eq!(date.to_string_format("D").unwrap(), "Saturday, 07 March 2026");
        assert_eq!(date.to_string_format("dd.MM.yyyy 'at' g").unwrap(), "07.03.2026 at A.D.");
        for bad in ["t", "T", "f", "s", "u", "G", "x", "HH", "yyyy-MM-dd HH", "mm", "zzz", "'unterminated", "dd\\"] {
            assert!(date.to_string_format(bad).is_err(), "{bad}");
        }
        let mut buf = String::from("x=");
        assert!(date.format_to(&mut buf, "HH", None).is_err());
        assert_eq!(buf, "x=");
        date.format_to(&mut buf, "yyyy", None).unwrap();
        assert_eq!(buf, "x=2026");
    }

    #[test]
    fn parsing() {
        let date = d(2026, 3, 7);
        assert_eq!(DateOnly::parse("2026-03-07").unwrap(), date);
        assert_eq!(DateOnly::parse(" 03/07/2026 ").unwrap(), date);
        assert_eq!(DateOnly::parse("Saturday, 07 March 2026").unwrap(), date);
        assert_eq!("2026-03-07".parse::<DateOnly>().unwrap(), date);
        let err = DateOnly::parse("2026-03-07T10:00").unwrap_err();
        assert_eq!(err.message(), "String '2026-03-07T10:00' was not recognized as a valid DateOnly.");
        assert!(DateOnly::try_parse("2026-02-30").is_none());
        assert_eq!(DateOnly::parse_exact("07.03.2026", "dd.MM.yyyy").unwrap(), date);
        assert_eq!(DateOnly::parse_exact("2026-03-07", "o").unwrap(), date);
        assert_eq!(DateOnly::parse_exact("Sat, 07 Mar 2026", "r").unwrap(), date);
        assert_eq!(
            DateOnly::parse_exact_multiple("7 Mar 2026", &["yyyy-MM-dd", "d MMM yyyy"], DateTimeStyles::NONE).unwrap(),
            date
        );
        let err = DateOnly::parse_exact("2026-03-07 +01:00", "yyyy-MM-dd zzz").unwrap_err();
        assert_eq!(err.message(), "String '2026-03-07 +01:00' contains parts which are not specific to the DateOnly.");
        assert_eq!(DateOnly::try_parse_exact("2026-3-7", "yyyy-MM-dd").unwrap(), None);
        assert_eq!(DateOnly::try_parse_exact("2026-03-07", "yyyy-MM-dd").unwrap(), Some(date));
        assert!(DateOnly::try_parse_exact("2026", "").is_err());
        assert!(DateOnly::parse_exact_styles(" 2026-03-07", "yyyy-MM-dd", DateTimeStyles::ALLOW_LEADING_WHITE).is_ok());
        let err = DateOnly::parse_exact_styles("2026-03-07", "yyyy-MM-dd", DateTimeStyles::ASSUME_LOCAL).unwrap_err();
        assert_eq!(*err.kind(), ExceptionKind::ArgumentException);
        assert!(DateOnly::try_parse_styles("2026-03-07", DateTimeStyles::ROUNDTRIP_KIND).is_err());
        assert!(DateOnly::parse_exact_multiple("x", &[], DateTimeStyles::NONE).is_err());
    }
}
