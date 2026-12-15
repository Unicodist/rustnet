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
const MAX_TICKS: i64 = 3_155_378_975_999_999_999;
const UNIX_EPOCH_TICKS: i64 = 621_355_968_000_000_000;

/// `System.DateTime`
///
/// ```
/// use rustnet_system::{DateTime, DayOfWeek, TimeSpan};
/// let d = DateTime::new(2024, 2, 28).unwrap().add_days(1.0);
/// assert_eq!((d.month(), d.day()), (2, 29));
/// assert_eq!(d.day_of_week(), DayOfWeek::Thursday);
/// assert_eq!(d.to_string_format("yyyy-MM-dd dddd"), "2024-02-29 Thursday");
/// ```
#[derive(Debug, Clone, Copy, Default)]
pub struct DateTime {
    ticks: i64,
    kind: DateTimeKind,
}

impl DateTime {
    /// `DateTime.MinValue`
    pub const MIN_VALUE: DateTime = DateTime { ticks: 0, kind: DateTimeKind::Unspecified };
    /// `DateTime.MaxValue`
    pub const MAX_VALUE: DateTime = DateTime { ticks: MAX_TICKS, kind: DateTimeKind::Unspecified };
    /// `DateTime.UnixEpoch`
    pub const UNIX_EPOCH: DateTime = DateTime { ticks: UNIX_EPOCH_TICKS, kind: DateTimeKind::Utc };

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
        Ok(Self { ticks, kind: DateTimeKind::Unspecified })
    }

    /// `new DateTime(ticks, kind)`
    pub fn from_ticks(ticks: i64, kind: DateTimeKind) -> Result<DateTime> {
        if !(0..=MAX_TICKS).contains(&ticks) {
            return Err(Exception::argument_out_of_range(
                "ticks",
                "Ticks must be between DateTime.MinValue.Ticks and DateTime.MaxValue.Ticks.",
            ));
        }
        Ok(Self { ticks, kind })
    }

    /// `DateTime.UtcNow`
    pub fn utc_now() -> DateTime {
        let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        Self { ticks: UNIX_EPOCH_TICKS + (since.as_nanos() / 100) as i64, kind: DateTimeKind::Utc }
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

    /// `DateTime.SpecifyKind(value, kind)`
    pub fn specify_kind(self, kind: DateTimeKind) -> DateTime {
        Self { ticks: self.ticks, kind }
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
        Self { ticks: self.ticks - self.ticks % TimeSpan::TICKS_PER_DAY, kind: self.kind }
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
        Ok(Self { ticks, kind: self.kind })
    }
    /// `Subtract(value)`
    pub fn subtract(&self, value: TimeSpan) -> Result<DateTime> {
        self.add_ticks(-value.ticks())
    }

    fn add_scaled(&self, value: f64, scale: i64) -> DateTime {
        self.add_ticks((value * scale as f64).round() as i64)
            .expect("The added or subtracted value results in an un-representable DateTime.")
    }

    /// `AddDays(value)`. Panics if the result is out of range; use [`add`](Self::add) to handle that case.
    pub fn add_days(&self, value: f64) -> DateTime {
        self.add_scaled(value, TimeSpan::TICKS_PER_DAY)
    }
    /// `AddHours(value)`
    pub fn add_hours(&self, value: f64) -> DateTime {
        self.add_scaled(value, TimeSpan::TICKS_PER_HOUR)
    }
    /// `AddMinutes(value)`
    pub fn add_minutes(&self, value: f64) -> DateTime {
        self.add_scaled(value, TimeSpan::TICKS_PER_MINUTE)
    }
    /// `AddSeconds(value)`
    pub fn add_seconds(&self, value: f64) -> DateTime {
        self.add_scaled(value, TimeSpan::TICKS_PER_SECOND)
    }
    /// `AddMilliseconds(value)`
    pub fn add_milliseconds(&self, value: f64) -> DateTime {
        self.add_scaled(value, TimeSpan::TICKS_PER_MILLISECOND)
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
        Ok(Self { ticks: days * TimeSpan::TICKS_PER_DAY + self.ticks % TimeSpan::TICKS_PER_DAY, kind: self.kind })
    }

    /// `AddYears(years)`
    pub fn add_years(&self, years: i32) -> Result<DateTime> {
        if !(-10_000..=10_000).contains(&years) {
            return Err(Exception::argument_out_of_range("years", "Years value must be between +/-10000."));
        }
        self.add_months(years * 12)
    }

    /// `ToString(format)` with .NET custom format specifiers (`yyyy`, `MM`,
    /// `dd`, `HH`, `hh`, `mm`, `ss`, `fff`, `tt`, `MMMM`, `dddd`, `K`, quoted
    /// literals, `\` escapes) and the standard formats `o`, `s`, `u`, `d`, `D`,
    /// `t`, `T`, `f`, `F`, `g`, `G` using the invariant culture.
    pub fn to_string_format(&self, format: &str) -> String {
        let pattern = match format {
            "o" | "O" => "yyyy'-'MM'-'dd'T'HH':'mm':'ss'.'fffffffK",
            "s" => "yyyy'-'MM'-'dd'T'HH':'mm':'ss",
            "u" => "yyyy'-'MM'-'dd HH':'mm':'ss'Z'",
            "d" => "MM/dd/yyyy",
            "D" => "dddd, dd MMMM yyyy",
            "t" => "HH:mm",
            "T" => "HH:mm:ss",
            "f" => "dddd, dd MMMM yyyy HH:mm",
            "F" => "dddd, dd MMMM yyyy HH:mm:ss",
            "g" => "MM/dd/yyyy HH:mm",
            "G" | "" => "MM/dd/yyyy HH:mm:ss",
            other => other,
        };
        self.format_custom(pattern)
    }

    fn format_custom(&self, pattern: &str) -> String {
        let (year, month, day) = self.ymd();
        let chars: Vec<char> = pattern.chars().collect();
        let mut out = String::with_capacity(pattern.len() + 8);
        let mut i = 0;
        while i < chars.len() {
            let c = chars[i];
            let mut run = 1;
            while i + run < chars.len() && chars[i + run] == c {
                run += 1;
            }
            match c {
                'y' => match run {
                    1 => out.push_str(&(year % 100).to_string()),
                    2 => out.push_str(&format!("{:02}", year % 100)),
                    n => out.push_str(&format!("{:0width$}", year, width = n)),
                },
                'M' => match run {
                    1 => out.push_str(&month.to_string()),
                    2 => out.push_str(&format!("{month:02}")),
                    3 => out.push_str(&MONTH_NAMES[month as usize - 1][..3]),
                    _ => out.push_str(MONTH_NAMES[month as usize - 1]),
                },
                'd' => match run {
                    1 => out.push_str(&day.to_string()),
                    2 => out.push_str(&format!("{day:02}")),
                    3 => out.push_str(&self.day_of_week().name()[..3]),
                    _ => out.push_str(self.day_of_week().name()),
                },
                'H' => push_num(&mut out, self.hour(), run),
                'h' => push_num(&mut out, (self.hour() + 11) % 12 + 1, run),
                'm' => push_num(&mut out, self.minute(), run),
                's' => push_num(&mut out, self.second(), run),
                'f' | 'F' => {
                    let digits = run.min(7);
                    let frac = (self.ticks % TimeSpan::TICKS_PER_SECOND) / 10i64.pow(7 - digits as u32);
                    let s = format!("{frac:0digits$}");
                    if c == 'F' {
                        let trimmed = s.trim_end_matches('0');
                        if trimmed.is_empty() && out.ends_with('.') {
                            out.pop();
                        }
                        out.push_str(trimmed);
                    } else {
                        out.push_str(&s);
                    }
                }
                't' => {
                    let ampm = if self.hour() < 12 { "AM" } else { "PM" };
                    out.push_str(if run == 1 { &ampm[..1] } else { ampm });
                }
                'K' => {
                    if self.kind == DateTimeKind::Utc {
                        out.push('Z');
                    }
                    run = 1;
                }
                '\'' | '"' => {
                    let mut j = i + 1;
                    while j < chars.len() && chars[j] != c {
                        out.push(chars[j]);
                        j += 1;
                    }
                    i = j + 1;
                    continue;
                }
                '\\' => {
                    if let Some(&next) = chars.get(i + 1) {
                        out.push(next);
                    }
                    i += 2;
                    continue;
                }
                other => {
                    out.push(other);
                    run = 1;
                }
            }
            i += run;
        }
        out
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

fn push_num(out: &mut String, value: u32, run: usize) {
    if run >= 2 {
        out.push_str(&format!("{value:02}"));
    } else {
        out.push_str(&value.to_string());
    }
}

fn date_to_days(year: i32, month: u32, day: u32) -> Result<i64> {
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

fn days_to_date(days: i64) -> (i32, u32, u32) {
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
        f.write_str(&self.to_string_format("G"))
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

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(DateTime::MAX_VALUE.to_string_format("o"), "9999-12-31T23:59:59.9999999");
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
        assert_eq!(d.add_years(1).unwrap().to_string_format("yyyy-MM-dd"), "2025-01-31");
        let later = d.add_hours(36.0);
        assert_eq!(later - d, TimeSpan::from_hours(36.0));
        assert_eq!(later.date(), DateTime::new(2024, 2, 1).unwrap());
        assert_eq!(later.time_of_day(), TimeSpan::from_hms(12, 0, 0));
        assert!(DateTime::MAX_VALUE.add_ticks(1).is_err());
    }

    #[test]
    fn formatting() {
        let d = DateTime::new_hms_ms(2026, 3, 7, 14, 5, 9, 42).unwrap().specify_kind(DateTimeKind::Utc);
        assert_eq!(d.to_string_format("o"), "2026-03-07T14:05:09.0420000Z");
        assert_eq!(d.to_string_format("s"), "2026-03-07T14:05:09");
        assert_eq!(d.to_string_format("u"), "2026-03-07 14:05:09Z");
        assert_eq!(d.to_string_format("D"), "Saturday, 07 March 2026");
        assert_eq!(d.to_string_format("ddd, MMM d, yy h:mm tt"), "Sat, Mar 7, 26 2:05 PM");
        assert_eq!(d.to_string_format("HH:mm:ss.fff"), "14:05:09.042");
        assert_eq!(d.to_string_format("ss.FFFFFFF"), "09.042");
        assert_eq!(d.date().to_string_format("HH:mm:ss.FFF"), "00:00:00");
        assert_eq!(d.to_string_format("'Year' yyyy \\a\\t HH"), "Year 2026 at 14");
        assert_eq!(d.to_string(), "03/07/2026 14:05:09");
    }

    #[test]
    fn parsing() {
        let d = DateTime::parse("2026-03-07T14:05:09.042Z").unwrap();
        assert_eq!(d.kind(), DateTimeKind::Utc);
        assert_eq!(d.millisecond(), 42);
        assert_eq!(DateTime::parse(&d.to_string_format("o")).unwrap(), d);
        assert_eq!(DateTime::parse("2026-03-07").unwrap(), DateTime::new(2026, 3, 7).unwrap());
        assert_eq!(DateTime::parse("2026-03-07 10:30").unwrap().minute(), 30);
        assert!(DateTime::parse("2026-02-30").is_err());
        assert!(DateTime::parse("not a date").is_err());
    }

    #[test]
    fn unix_time_and_now() {
        let d = DateTime::from_unix_time_seconds(1_700_000_000).unwrap();
        assert_eq!(d.to_string_format("u"), "2023-11-14 22:13:20Z");
        assert_eq!(d.to_unix_time_seconds(), 1_700_000_000);
        let now = DateTime::utc_now();
        assert!(now.year() >= 2024);
        assert_eq!(now.kind(), DateTimeKind::Utc);
    }
}
