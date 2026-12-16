//! `System.DateTime` and `System.DayOfWeek`.
//!
//! Like .NET, a `DateTime` is a count of 100-nanosecond ticks since
//! 0001-01-01T00:00:00 in the proleptic Gregorian calendar, plus a
//! [`DateTimeKind`]. Time zone conversion (`TimeZoneInfo`, `ToLocalTime`) is
//! planned for a later phase, so this phase only produces UTC "now" values.

use crate::{Exception, Result, TimeSpan};
use std::fmt;
use std::ops::{Add, Sub};
use std::str::FromStr;
use std::time::{SystemTime, UNIX_EPOCH};

/// `System.DateTimeKind`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum DateTimeKind {
    #[default]
    Unspecified,
    Utc,
    Local,
}

/// `System.DayOfWeek`
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DayOfWeek {
    Sunday = 0,
    Monday = 1,
    Tuesday = 2,
    Wednesday = 3,
    Thursday = 4,
    Friday = 5,
    Saturday = 6,
}

impl DayOfWeek {
    const ALL: [DayOfWeek; 7] =
        [Self::Sunday, Self::Monday, Self::Tuesday, Self::Wednesday, Self::Thursday, Self::Friday, Self::Saturday];

    /// The day for a number 0–6 (0 = Sunday), wrapping larger numbers.
    pub(crate) fn from_number(n: u32) -> DayOfWeek {
        Self::ALL[(n % 7) as usize]
    }

    fn name(self) -> &'static str {
        ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"][self as usize]
    }
}

impl fmt::Display for DayOfWeek {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

const MONTH_NAMES: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const DAYS_TO_MONTH_365: [i64; 13] = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334, 365];
const DAYS_TO_MONTH_366: [i64; 13] = [0, 31, 60, 91, 121, 152, 182, 213, 244, 274, 305, 335, 366];
const DAYS_PER_400_YEARS: i64 = 146_097;
const DAYS_PER_100_YEARS: i64 = 36_524;
const DAYS_PER_4_YEARS: i64 = 1_461;
pub(crate) const MAX_TICKS: i64 = 3_155_378_975_999_999_999;
pub(crate) const UNIX_EPOCH_TICKS: i64 = 621_355_968_000_000_000;

/// `System.DateTime`
///
/// ```
/// use rustnet_system::{DateTime, DayOfWeek, TimeSpan};
/// let d = DateTime::new(2024, 2, 28)?.add_days(1.0)?;
/// assert_eq!((d.month(), d.day()), (2, 29));
/// assert_eq!(d.day_of_week(), DayOfWeek::Thursday);
/// assert_eq!(d.to_string_format("yyyy-MM-dd dddd")?, "2024-02-29 Thursday");
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
#[derive(Debug, Clone, Copy, Default)]
pub struct DateTime {
    ticks: i64,
    kind: DateTimeKind,
    /// .NET's `KindLocalAmbiguousDst`: a `Local` value in a repeated hour that
    /// was produced from daylight time, so converting it back to UTC uses the
    /// daylight offset.
    local_ambiguous_dst: bool,
}

impl DateTime {
    /// `DateTime.MinValue`
    pub const MIN_VALUE: DateTime = DateTime { ticks: 0, kind: DateTimeKind::Unspecified, local_ambiguous_dst: false };
    /// `DateTime.MaxValue`
    pub const MAX_VALUE: DateTime = DateTime { ticks: MAX_TICKS, kind: DateTimeKind::Unspecified, local_ambiguous_dst: false };
    /// `DateTime.UnixEpoch`
    pub const UNIX_EPOCH: DateTime = DateTime { ticks: UNIX_EPOCH_TICKS, kind: DateTimeKind::Utc, local_ambiguous_dst: false };

    /// `new DateTime(year, month, day)`
    pub fn new(year: i32, month: u32, day: u32) -> Result<DateTime> {
        Self::new_hms(year, month, day, 0, 0, 0)
    }

    /// `new DateTime(year, month, day, hour, minute, second)`
    pub fn new_hms(year: i32, month: u32, day: u32, hour: u32, minute: u32, second: u32) -> Result<DateTime> {
        Self::new_hms_ms(year, month, day, hour, minute, second, 0)
    }

    /// `new DateTime(year, month, day, hour, minute, second, millisecond)`
    pub fn new_hms_ms(
        year: i32,
        month: u32,
        day: u32,
        hour: u32,
        minute: u32,
        second: u32,
        millisecond: u32,
    ) -> Result<DateTime> {
        let days = date_to_days(year, month, day)?;
        if hour > 23 || minute > 59 || second > 59 {
            return Err(Exception::argument_out_of_range(
                "hour",
                "Hour, Minute, and Second parameters describe an un-representable DateTime.",
            ));
        }
        if millisecond > 999 {
            return Err(Exception::argument_out_of_range(
                "millisecond",
                "Valid values are between 0 and 999, inclusive.",
            ));
        }
        let ticks = days * TimeSpan::TICKS_PER_DAY
            + TimeSpan::from_hms(hour as i64, minute as i64, second as i64).ticks()
            + millisecond as i64 * TimeSpan::TICKS_PER_MILLISECOND;
        Ok(Self { ticks, kind: DateTimeKind::Unspecified, local_ambiguous_dst: false })
    }

    /// `new DateTime(ticks, kind)`
    pub fn from_ticks(ticks: i64, kind: DateTimeKind) -> Result<DateTime> {
        if !(0..=MAX_TICKS).contains(&ticks) {
            return Err(Exception::argument_out_of_range(
                "ticks",
                "Ticks must be between DateTime.MinValue.Ticks and DateTime.MaxValue.Ticks.",
            ));
        }
        Ok(Self { ticks, kind, local_ambiguous_dst: false })
    }

    /// `DateTime.UtcNow`
    pub fn utc_now() -> DateTime {
        let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        Self { ticks: UNIX_EPOCH_TICKS + (since.as_nanos() / 100) as i64, kind: DateTimeKind::Utc, local_ambiguous_dst: false }
    }

    /// `DateTimeOffset.FromUnixTimeSeconds(s).UtcDateTime`
    pub fn from_unix_time_seconds(seconds: i64) -> Result<DateTime> {
        let ticks = seconds
            .checked_mul(TimeSpan::TICKS_PER_SECOND)
            .and_then(|t| t.checked_add(UNIX_EPOCH_TICKS))
            .ok_or_else(|| Exception::argument_out_of_range("seconds", "Value out of range."))?;
        Self::from_ticks(ticks, DateTimeKind::Utc)
    }

    /// `DateTimeOffset.ToUnixTimeSeconds()`
    pub fn to_unix_time_seconds(&self) -> i64 {
        (self.ticks - UNIX_EPOCH_TICKS).div_euclid(TimeSpan::TICKS_PER_SECOND)
    }

    /// A value whose ticks are already range-checked.
    pub(crate) const fn from_raw(ticks: i64, kind: DateTimeKind) -> DateTime {
        DateTime { ticks, kind, local_ambiguous_dst: false }
    }

    /// A `Local` value that may sit in a repeated hour (`KindLocalAmbiguousDst`).
    pub(crate) const fn local_with_ambiguity(ticks: i64, ambiguous_dst: bool) -> DateTime {
        DateTime { ticks, kind: DateTimeKind::Local, local_ambiguous_dst: ambiguous_dst }
    }

    /// `DateTime.IsAmbiguousDaylightSavingTime()`
    pub(crate) fn is_ambiguous_daylight_saving_time(&self) -> bool {
        self.local_ambiguous_dst
    }

    /// `DateTime.SpecifyKind(value, kind)`
    pub fn specify_kind(self, kind: DateTimeKind) -> DateTime {
        Self { ticks: self.ticks, kind, local_ambiguous_dst: false }
    }

    /// `DateTime.IsLeapYear(year)`
    pub fn is_leap_year(year: i32) -> bool {
        year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
    }

    /// `DateTime.DaysInMonth(year, month)`
    pub fn days_in_month(year: i32, month: u32) -> Result<u32> {
        if !(1..=12).contains(&month) {
            return Err(Exception::argument_out_of_range("month", "Month must be between one and twelve."));
        }
        let table = if Self::is_leap_year(year) { &DAYS_TO_MONTH_366 } else { &DAYS_TO_MONTH_365 };
        Ok((table[month as usize] - table[month as usize - 1]) as u32)
    }

    /// `Ticks`
    pub fn ticks(&self) -> i64 {
        self.ticks
    }
    /// `Kind`
    pub fn kind(&self) -> DateTimeKind {
        self.kind
    }

    fn ymd(&self) -> (i32, u32, u32) {
        days_to_date(self.ticks / TimeSpan::TICKS_PER_DAY)
    }

    /// `Year`
    pub fn year(&self) -> i32 {
        self.ymd().0
    }
    /// `Month`
    pub fn month(&self) -> u32 {
        self.ymd().1
    }
    /// `Day`
    pub fn day(&self) -> u32 {
        self.ymd().2
    }
    /// `Hour`
    pub fn hour(&self) -> u32 {
        (self.ticks / TimeSpan::TICKS_PER_HOUR % 24) as u32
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
    /// `DayOfWeek`
    pub fn day_of_week(&self) -> DayOfWeek {
        // 0001-01-01 was a Monday.
        DayOfWeek::ALL[((self.ticks / TimeSpan::TICKS_PER_DAY + 1) % 7) as usize]
    }
    /// `DayOfYear` (1-based)
    pub fn day_of_year(&self) -> u32 {
        let (y, m, d) = self.ymd();
        let table = if Self::is_leap_year(y) { &DAYS_TO_MONTH_366 } else { &DAYS_TO_MONTH_365 };
        table[m as usize - 1] as u32 + d
    }
    /// `Date`: the same day at midnight.
    pub fn date(&self) -> DateTime {
        Self { ticks: self.ticks - self.ticks % TimeSpan::TICKS_PER_DAY, ..*self }
    }
    /// `TimeOfDay`
    pub fn time_of_day(&self) -> TimeSpan {
        TimeSpan::from_ticks(self.ticks % TimeSpan::TICKS_PER_DAY)
    }

    /// `Add(value)`
    pub fn add(&self, value: TimeSpan) -> Result<DateTime> {
        self.add_ticks(value.ticks())
    }
    /// `AddTicks(value)`
    pub fn add_ticks(&self, value: i64) -> Result<DateTime> {
        let ticks = self.ticks.checked_add(value).filter(|t| (0..=MAX_TICKS).contains(t)).ok_or_else(|| {
            Exception::argument_out_of_range(
                "value",
                "The added or subtracted value results in an un-representable DateTime.",
            )
        })?;
        Ok(Self { ticks, ..*self })
    }
    /// `Subtract(value)`
    pub fn subtract(&self, value: TimeSpan) -> Result<DateTime> {
        let ticks = self.ticks.checked_sub(value.ticks()).filter(|t| (0..=MAX_TICKS).contains(t)).ok_or_else(|| {
            Exception::argument_out_of_range(
                "value",
                "The added or subtracted value results in an un-representable DateTime.",
            )
        })?;
        Ok(Self { ticks, ..*self })
    }

    fn add_scaled(&self, value: f64, scale: i64, param: &str) -> Result<DateTime> {
        let ticks = (value * scale as f64).round();
        if !ticks.is_finite() || ticks.abs() > MAX_TICKS as f64 {
            return Err(Exception::argument_out_of_range(param, "Value to add was out of range."));
        }
        self.add_ticks(ticks as i64)
    }

    /// `AddDays(value)`: fails with `ArgumentOutOfRangeException` for NaN,
    /// infinities, or a result outside `MIN_VALUE..=MAX_VALUE`.
    pub fn add_days(&self, value: f64) -> Result<DateTime> {
        self.add_scaled(value, TimeSpan::TICKS_PER_DAY, "value")
    }
    /// `AddHours(value)`
    pub fn add_hours(&self, value: f64) -> Result<DateTime> {
        self.add_scaled(value, TimeSpan::TICKS_PER_HOUR, "value")
    }
    /// `AddMinutes(value)`
    pub fn add_minutes(&self, value: f64) -> Result<DateTime> {
        self.add_scaled(value, TimeSpan::TICKS_PER_MINUTE, "value")
    }
    /// `AddSeconds(value)`
    pub fn add_seconds(&self, value: f64) -> Result<DateTime> {
        self.add_scaled(value, TimeSpan::TICKS_PER_SECOND, "value")
    }
    /// `AddMilliseconds(value)`
    pub fn add_milliseconds(&self, value: f64) -> Result<DateTime> {
        self.add_scaled(value, TimeSpan::TICKS_PER_MILLISECOND, "value")
    }

    /// `AddMonths(months)`: clamps the day to the target month's length, like .NET.
    pub fn add_months(&self, months: i32) -> Result<DateTime> {
        if !(-120_000..=120_000).contains(&months) {
            return Err(Exception::argument_out_of_range("months", "Months value must be between +/-120000."));
        }
        let (y, m, d) = self.ymd();
        let total = y as i64 * 12 + (m as i64 - 1) + months as i64;
        let ny = total.div_euclid(12) as i32;
        let nm = (total.rem_euclid(12) + 1) as u32;
        if !(1..=9999).contains(&ny) {
            return Err(Exception::argument_out_of_range(
                "months",
                "The added or subtracted value results in an un-representable DateTime.",
            ));
        }
        let nd = d.min(Self::days_in_month(ny, nm)?);
        let days = date_to_days(ny, nm, nd)?;
        Ok(Self { ticks: days * TimeSpan::TICKS_PER_DAY + self.ticks % TimeSpan::TICKS_PER_DAY, ..*self })
    }

    /// `AddYears(years)`
    pub fn add_years(&self, years: i32) -> Result<DateTime> {
        if !(-10_000..=10_000).contains(&years) {
            return Err(Exception::argument_out_of_range("years", "Years value must be between +/-10000."));
        }
        self.add_months(years * 12)
    }

    /// `ToString(format)` in the invariant culture.
    ///
    /// Standard formats: `d`, `D`, `f`, `F`, `g`, `G`, `M`/`m`, `O`/`o`,
    /// `R`/`r`, `s`, `t`, `T`, `u`, `U`, `Y`/`y`. Any other single character
    /// is rejected with `FormatException`, as in .NET.
    ///
    /// Custom specifiers: `y`…`yyyyy`, `M`…`MMMM`, `d`…`dddd`, `h`, `hh`,
    /// `H`, `HH`, `m`, `mm`, `s`, `ss`, `f`…`fffffff`, `F`…`FFFFFFF`, `t`,
    /// `tt`, `g`, `K`, `z`, `zz`, `zzz`, `'literal'`, `"literal"`, `\c` and
    /// `%c` (a lone custom specifier).
    ///
    /// Time zone offsets (`K`, `z`) are known only for `Utc` values (`Z` and
    /// `+00:00`). A `Local` value has no known offset until `TimeZoneInfo`
    /// lands (roadmap phase 7), so formatting it with `K`, `z` or `R` fails
    /// with `FormatException` rather than writing a wrong time. `U` converts
    /// to UTC in .NET, so it accepts only `Utc` values for now.
    pub fn to_string_format(&self, format: &str) -> Result<String> {
        let pattern = match format {
            "" | "G" => "MM/dd/yyyy HH:mm:ss",
            "d" => "MM/dd/yyyy",
            "D" => "dddd, dd MMMM yyyy",
            "f" => "dddd, dd MMMM yyyy HH:mm",
            "F" => "dddd, dd MMMM yyyy HH:mm:ss",
            "g" => "MM/dd/yyyy HH:mm",
            "M" | "m" => "MMMM dd",
            "O" | "o" => "yyyy'-'MM'-'dd'T'HH':'mm':'ss'.'fffffffK",
            "R" | "r" => {
                if self.kind == DateTimeKind::Local {
                    return Err(Exception::format(
                        "The 'R' format needs the local time zone offset to convert to GMT, which is not supported yet.",
                    ));
                }
                "ddd, dd MMM yyyy HH':'mm':'ss 'GMT'"
            }
            "s" => "yyyy'-'MM'-'dd'T'HH':'mm':'ss",
            "t" => "HH:mm",
            "T" => "HH:mm:ss",
            "u" => "yyyy'-'MM'-'dd HH':'mm':'ss'Z'",
            "U" => {
                // .NET converts Local and Unspecified values to UTC first.
                if self.kind != DateTimeKind::Utc {
                    return Err(Exception::format(
                        "The 'U' format needs the local time zone offset to convert to UTC, which is not supported yet.",
                    ));
                }
                "dddd, dd MMMM yyyy HH:mm:ss"
            }
            "Y" | "y" => "yyyy MMMM",
            other if other.chars().count() == 1 => {
                return Err(Exception::format("Input string was not in a correct format."));
            }
            other => other,
        };
        self.format_custom(pattern)
    }

    fn format_custom(&self, pattern: &str) -> Result<String> {
        use std::fmt::Write;
        let invalid = || Exception::format("Input string was not in a correct format.");
        let local_offset = || {
            Exception::format(
                "Formatting the offset of a Local DateTime needs TimeZoneInfo, which is not supported yet.",
            )
        };
        let (year, month, day) = self.ymd();
        let chars: Vec<char> = pattern.chars().collect();
        let mut out = String::with_capacity(pattern.len() + 16);
        let mut i = 0;
        let mut single = false;
        while i < chars.len() {
            let c = chars[i];
            let mut run = 1;
            // After `%`, exactly one character is formatted as a specifier.
            while !single && i + run < chars.len() && chars[i + run] == c {
                run += 1;
            }
            single = false;
            // `write!` into a String cannot fail.
            let _ = match c {
                'y' => match run {
                    1 => write!(out, "{}", year % 100),
                    2 => write!(out, "{:02}", year % 100),
                    n => write!(out, "{year:0n$}"),
                },
                'M' => match run {
                    1 => write!(out, "{month}"),
                    2 => write!(out, "{month:02}"),
                    3 => write!(out, "{}", &MONTH_NAMES[month as usize - 1][..3]),
                    _ => write!(out, "{}", MONTH_NAMES[month as usize - 1]),
                },
                'd' => match run {
                    1 => write!(out, "{day}"),
                    2 => write!(out, "{day:02}"),
                    3 => write!(out, "{}", &self.day_of_week().name()[..3]),
                    _ => write!(out, "{}", self.day_of_week().name()),
                },
                'H' => push_num(&mut out, self.hour(), run),
                'h' => push_num(&mut out, (self.hour() + 11) % 12 + 1, run),
                'm' => push_num(&mut out, self.minute(), run),
                's' => push_num(&mut out, self.second(), run),
                'f' | 'F' => {
                    if run > 7 {
                        return Err(invalid());
                    }
                    let frac = (self.ticks % TimeSpan::TICKS_PER_SECOND) / 10i64.pow(7 - run as u32);
                    if c == 'f' {
                        write!(out, "{frac:0run$}")
                    } else if frac == 0 {
                        // `F` drops trailing zeros, and a preceding '.' when nothing is left.
                        if out.ends_with('.') {
                            out.pop();
                        }
                        Ok(())
                    } else {
                        let digits = format!("{frac:0run$}");
                        write!(out, "{}", digits.trim_end_matches('0'))
                    }
                }
                't' => {
                    let ampm = if self.hour() < 12 { "AM" } else { "PM" };
                    write!(out, "{}", if run == 1 { &ampm[..1] } else { ampm })
                }
                'g' => write!(out, "A.D."),
                'K' => {
                    run = 1;
                    match self.kind {
                        DateTimeKind::Utc => write!(out, "Z"),
                        DateTimeKind::Unspecified => Ok(()),
                        DateTimeKind::Local => return Err(local_offset()),
                    }
                }
                'z' => {
                    if self.kind != DateTimeKind::Utc {
                        return Err(local_offset());
                    }
                    write!(out, "{}", ["+0", "+00", "+00:00"][run.min(3) - 1])
                }
                '\'' | '"' => {
                    let close = chars[i + 1..].iter().position(|&x| x == c).ok_or_else(invalid)?;
                    out.extend(&chars[i + 1..i + 1 + close]);
                    i += close + 2;
                    continue;
                }
                '\\' => {
                    out.push(*chars.get(i + 1).ok_or_else(invalid)?);
                    i += 2;
                    continue;
                }
                '%' => {
                    // `%d` means the custom specifier `d` on its own; `%%` is invalid.
                    if chars.get(i + 1).is_none_or(|&n| n == '%') {
                        return Err(invalid());
                    }
                    i += 1;
                    single = true;
                    continue;
                }
                other => {
                    run = 1;
                    write!(out, "{other}")
                }
            };
            i += run;
        }
        Ok(out)
    }

    /// `DateTime.Parse(s)` for ISO 8601 round-trip strings:
    /// `yyyy-MM-dd`, `yyyy-MM-ddTHH:mm[:ss[.fffffff]][Z]` (a space may replace `T`).
    pub fn parse(s: &str) -> Result<DateTime> {
        Self::try_parse(s)
            .ok_or_else(|| Exception::format(format!("String '{s}' was not recognized as a valid DateTime.")))
    }

    /// `DateTime.TryParse(s, out result)`
    pub fn try_parse(s: &str) -> Option<DateTime> {
        let s = s.trim();
        let (s, kind) = match s.strip_suffix('Z') {
            Some(rest) => (rest, DateTimeKind::Utc),
            None => (s, DateTimeKind::Unspecified),
        };
        let (date, time) = match s.find(['T', ' ']) {
            Some(i) => (&s[..i], Some(&s[i + 1..])),
            None => (s, None),
        };
        let mut parts = date.split('-');
        let y: i32 = parse_digits(parts.next()?, 4)?;
        let m: u32 = parse_digits(parts.next()?, 2)?;
        let d: u32 = parse_digits(parts.next()?, 2)?;
        if parts.next().is_some() {
            return None;
        }
        let mut dt = DateTime::new(y, m, d).ok()?;
        if let Some(time) = time {
            let (hms, frac) = match time.split_once('.') {
                Some((a, b)) => (a, Some(b)),
                None => (time, None),
            };
            let mut t = hms.split(':');
            let h: u32 = parse_digits(t.next()?, 2)?;
            let mi: u32 = parse_digits(t.next()?, 2)?;
            let sec: u32 = match t.next() {
                Some(p) => parse_digits(p, 2)?,
                None => 0,
            };
            if t.next().is_some() || h > 23 || mi > 59 || sec > 59 {
                return None;
            }
            let mut ticks = TimeSpan::from_hms(h as i64, mi as i64, sec as i64).ticks();
            if let Some(frac) = frac {
                if frac.is_empty() || frac.len() > 7 || !frac.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                ticks += frac.parse::<i64>().ok()? * 10i64.pow(7 - frac.len() as u32);
            }
            dt = dt.add_ticks(ticks).ok()?;
        }
        Some(dt.specify_kind(kind))
    }
}

fn parse_digits<T: FromStr>(s: &str, len: usize) -> Option<T> {
    if s.len() == len && s.bytes().all(|b| b.is_ascii_digit()) { s.parse().ok() } else { None }
}

fn push_num(out: &mut String, value: u32, run: usize) -> std::fmt::Result {
    use std::fmt::Write;
    if run >= 2 { write!(out, "{value:02}") } else { write!(out, "{value}") }
}

pub(crate) fn date_to_days(year: i32, month: u32, day: u32) -> Result<i64> {
    if !(1..=9999).contains(&year) {
        return Err(Exception::argument_out_of_range("year", "Year must be between 1 and 9999."));
    }
    if !(1..=12).contains(&month) {
        return Err(Exception::argument_out_of_range("month", "Month must be between one and twelve."));
    }
    let table = if DateTime::is_leap_year(year) { &DAYS_TO_MONTH_366 } else { &DAYS_TO_MONTH_365 };
    let dim = table[month as usize] - table[month as usize - 1];
    if day < 1 || day as i64 > dim {
        return Err(Exception::argument_out_of_range(
            "day",
            "Day must be between 1 and the number of days in the month.",
        ));
    }
    let y = year as i64 - 1;
    Ok(y * 365 + y / 4 - y / 100 + y / 400 + table[month as usize - 1] + day as i64 - 1)
}

pub(crate) fn days_to_date(days: i64) -> (i32, u32, u32) {
    let mut n = days;
    let y400 = n / DAYS_PER_400_YEARS;
    n -= y400 * DAYS_PER_400_YEARS;
    let y100 = (n / DAYS_PER_100_YEARS).min(3);
    n -= y100 * DAYS_PER_100_YEARS;
    let y4 = n / DAYS_PER_4_YEARS;
    n -= y4 * DAYS_PER_4_YEARS;
    let y1 = (n / 365).min(3);
    n -= y1 * 365;
    let year = (y400 * 400 + y100 * 100 + y4 * 4 + y1 + 1) as i32;
    let table = if DateTime::is_leap_year(year) { &DAYS_TO_MONTH_366 } else { &DAYS_TO_MONTH_365 };
    let mut month = 1;
    while n >= table[month] {
        month += 1;
    }
    (year, month as u32, (n - table[month - 1] + 1) as u32)
}

impl PartialEq for DateTime {
    /// Like .NET, equality compares ticks only and ignores `Kind`.
    fn eq(&self, other: &Self) -> bool {
        self.ticks == other.ticks
    }
}
impl Eq for DateTime {}
impl std::hash::Hash for DateTime {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.ticks.hash(state);
    }
}
impl PartialOrd for DateTime {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for DateTime {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.ticks.cmp(&other.ticks)
    }
}

impl fmt::Display for DateTime {
    /// The general ("G") format in the invariant culture: `MM/dd/yyyy HH:mm:ss`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.format_custom("MM/dd/yyyy HH:mm:ss").map_err(|_| fmt::Error)?)
    }
}

impl FromStr for DateTime {
    type Err = Exception;
    fn from_str(s: &str) -> Result<Self> {
        Self::parse(s)
    }
}

impl Add<TimeSpan> for DateTime {
    type Output = DateTime;
    fn add(self, rhs: TimeSpan) -> DateTime {
        DateTime::add(&self, rhs).expect("The added or subtracted value results in an un-representable DateTime.")
    }
}
impl Sub<TimeSpan> for DateTime {
    type Output = DateTime;
    fn sub(self, rhs: TimeSpan) -> DateTime {
        self.subtract(rhs).expect("The added or subtracted value results in an un-representable DateTime.")
    }
}
impl Sub for DateTime {
    type Output = TimeSpan;
    fn sub(self, rhs: DateTime) -> TimeSpan {
        TimeSpan::from_ticks(self.ticks - rhs.ticks)
    }
}

impl crate::IFormattable for DateTime {
    /// `ToString(format, provider)`. Formats with the invariant culture; `provider` is currently ignored because culture-specific date patterns arrive with `CultureInfo`.
    fn format_to(
        &self,
        destination: &mut String,
        format: &str,
        _provider: Option<&dyn crate::globalization::IFormatProvider>,
    ) -> Result<()> {
        destination.push_str(&DateTime::to_string_format(self, format)?);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iformattable_appends() {
        use crate::IFormattable;
        let dt = DateTime::new(2024, 2, 29).unwrap();
        let mut s = String::from("on ");
        IFormattable::format_to(&dt, &mut s, "yyyy-MM-dd", None).unwrap();
        assert_eq!(s, "on 2024-02-29");
        assert!(IFormattable::to_string_format_provider(&dt, "%", None).is_err());
    }

    #[test]
    fn calendar_roundtrip_every_day_for_years() {
        for days in (0..3_652_059).step_by(97) {
            let (y, m, d) = days_to_date(days);
            assert_eq!(date_to_days(y, m, d).unwrap(), days);
        }
        assert_eq!(days_to_date(3_652_058), (9999, 12, 31));
    }

    #[test]
    fn known_dates() {
        let d = DateTime::new(2000, 1, 1).unwrap();
        assert_eq!(d.ticks(), 630_822_816_000_000_000);
        assert_eq!(d.day_of_week(), DayOfWeek::Saturday);
        assert_eq!(DateTime::UNIX_EPOCH.year(), 1970);
        assert_eq!(DateTime::UNIX_EPOCH.day_of_week(), DayOfWeek::Thursday);
        assert_eq!(DateTime::MAX_VALUE.to_string_format("o").unwrap(), "9999-12-31T23:59:59.9999999");
        assert_eq!(DateTime::new(2024, 12, 31).unwrap().day_of_year(), 366);
    }

    #[test]
    fn validation() {
        assert!(DateTime::new(2023, 2, 29).is_err());
        assert!(DateTime::new(2024, 2, 29).is_ok());
        assert!(DateTime::new(0, 1, 1).is_err());
        assert!(DateTime::new(2024, 13, 1).is_err());
        assert!(DateTime::new_hms(2024, 1, 1, 24, 0, 0).is_err());
        assert_eq!(DateTime::days_in_month(1900, 2).unwrap(), 28);
        assert_eq!(DateTime::days_in_month(2000, 2).unwrap(), 29);
    }

    #[test]
    fn arithmetic() {
        let d = DateTime::new(2024, 1, 31).unwrap();
        assert_eq!(d.add_months(1).unwrap(), DateTime::new(2024, 2, 29).unwrap());
        assert_eq!(d.add_months(-2).unwrap(), DateTime::new(2023, 11, 30).unwrap());
        assert_eq!(d.add_years(1).unwrap().to_string_format("yyyy-MM-dd").unwrap(), "2025-01-31");
        let later = d.add_hours(36.0).unwrap();
        assert_eq!(later - d, TimeSpan::from_hours(36.0).unwrap());
        assert!(d.add_days(f64::NAN).is_err());
        assert!(d.add_days(f64::INFINITY).is_err());
        assert!(d.add_days(1e9).is_err());
        assert_eq!(d.add_seconds(-1.0).unwrap().to_string_format("s").unwrap(), "2024-01-30T23:59:59");
        assert_eq!(later.date(), DateTime::new(2024, 2, 1).unwrap());
        assert_eq!(later.time_of_day(), TimeSpan::from_hms(12, 0, 0));
        assert!(DateTime::MAX_VALUE.add_ticks(1).is_err());
        assert!(DateTime::UNIX_EPOCH.subtract(TimeSpan::MIN_VALUE).is_err());
        assert!(DateTime::UNIX_EPOCH.subtract(TimeSpan::MAX_VALUE).is_err());
        assert_eq!(d.subtract(TimeSpan::from_hms(24, 0, 0)).unwrap(), DateTime::new(2024, 1, 30).unwrap());
    }

    #[test]
    fn formatting() {
        let d = DateTime::new_hms_ms(2026, 3, 7, 14, 5, 9, 42).unwrap().specify_kind(DateTimeKind::Utc);
        assert_eq!(d.to_string_format("o").unwrap(), "2026-03-07T14:05:09.0420000Z");
        assert_eq!(d.to_string_format("s").unwrap(), "2026-03-07T14:05:09");
        assert_eq!(d.to_string_format("u").unwrap(), "2026-03-07 14:05:09Z");
        assert_eq!(d.to_string_format("D").unwrap(), "Saturday, 07 March 2026");
        assert_eq!(d.to_string_format("ddd, MMM d, yy h:mm tt").unwrap(), "Sat, Mar 7, 26 2:05 PM");
        assert_eq!(d.to_string_format("HH:mm:ss.fff").unwrap(), "14:05:09.042");
        assert_eq!(d.to_string_format("ss.FFFFFFF").unwrap(), "09.042");
        assert_eq!(d.date().to_string_format("HH:mm:ss.FFF").unwrap(), "00:00:00");
        assert_eq!(d.to_string_format("'Year' yyyy \\a\\t HH").unwrap(), "Year 2026 at 14");
        assert_eq!(d.to_string(), "03/07/2026 14:05:09");
        assert_eq!(d.to_string_format("M").unwrap(), "March 07");
        assert_eq!(d.to_string_format("Y").unwrap(), "2026 March");
        assert_eq!(d.to_string_format("R").unwrap(), "Sat, 07 Mar 2026 14:05:09 GMT");
        assert_eq!(d.to_string_format("%d").unwrap(), "7");
        assert_eq!(d.to_string_format("%h").unwrap(), "2");
        assert_eq!(d.to_string_format("%dd").unwrap(), "77");
        assert_eq!(d.to_string_format("%d%M").unwrap(), "73");
        assert_eq!(d.to_string_format("zzz g").unwrap(), "+00:00 A.D.");
        assert_eq!(d.to_string_format("ss.fffffff").unwrap(), "09.0420000");
        for bad in ["Q", "x", "%", "'unclosed", "trailing\\", "ffffffff"] {
            assert!(d.to_string_format(bad).is_err(), "{bad}");
        }
        let local = d.specify_kind(DateTimeKind::Local);
        assert!(local.to_string_format("o").is_err());
        assert!(local.to_string_format("zz").is_err());
        assert!(local.to_string_format("R").is_err());
        assert!(d.specify_kind(DateTimeKind::Unspecified).to_string_format("U").is_err());
        assert_eq!(d.to_string_format("U").unwrap(), "Saturday, 07 March 2026 14:05:09");
        assert_eq!(local.to_string_format("s").unwrap(), "2026-03-07T14:05:09");
        assert_eq!(
            d.specify_kind(DateTimeKind::Unspecified).to_string_format("o").unwrap(),
            "2026-03-07T14:05:09.0420000"
        );
    }

    #[test]
    fn parsing() {
        let d = DateTime::parse("2026-03-07T14:05:09.042Z").unwrap();
        assert_eq!(d.kind(), DateTimeKind::Utc);
        assert_eq!(d.millisecond(), 42);
        assert_eq!(DateTime::parse(&d.to_string_format("o").unwrap()).unwrap(), d);
        assert_eq!(DateTime::parse("2026-03-07").unwrap(), DateTime::new(2026, 3, 7).unwrap());
        assert_eq!(DateTime::parse("2026-03-07 10:30").unwrap().minute(), 30);
        assert!(DateTime::parse("2026-02-30").is_err());
        assert!(DateTime::parse("not a date").is_err());
    }

    #[test]
    fn unix_time_and_now() {
        let d = DateTime::from_unix_time_seconds(1_700_000_000).unwrap();
        assert_eq!(d.to_string_format("u").unwrap(), "2023-11-14 22:13:20Z");
        assert_eq!(d.to_unix_time_seconds(), 1_700_000_000);
        let now = DateTime::utc_now();
        assert!(now.year() >= 2024);
        assert_eq!(now.kind(), DateTimeKind::Utc);
    }
}
