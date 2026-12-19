//! `System.DateTime` and `System.DayOfWeek`.
//!
//! Like .NET, a `DateTime` is a count of 100-nanosecond ticks since
//! 0001-01-01T00:00:00 in the proleptic Gregorian calendar, plus a
//! [`DateTimeKind`]. `Local` values use the operating system's zone through
//! [`TimeZoneInfo::local`](crate::TimeZoneInfo::local).

use crate::date_parse::{self, Want};
use crate::globalization::DateTimeStyles;
use crate::{DateOnly, Exception, Result, TimeOnly, TimeSpan};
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
    pub const MAX_VALUE: DateTime =
        DateTime { ticks: MAX_TICKS, kind: DateTimeKind::Unspecified, local_ambiguous_dst: false };
    /// `DateTime.UnixEpoch`
    pub const UNIX_EPOCH: DateTime =
        DateTime { ticks: UNIX_EPOCH_TICKS, kind: DateTimeKind::Utc, local_ambiguous_dst: false };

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
        Self {
            ticks: UNIX_EPOCH_TICKS
                + since.as_secs() as i64 * TimeSpan::TICKS_PER_SECOND
                + i64::from(since.subsec_nanos() / 100),
            kind: DateTimeKind::Utc,
            local_ambiguous_dst: false,
        }
    }

    /// `DateTime.Now`: the local time, with `Kind` `Local`.
    pub fn now() -> DateTime {
        Self::utc_now().to_local_time()
    }

    /// `DateTime.Today`: the local date at midnight, with `Kind` `Local`.
    pub fn today() -> DateTime {
        Self::now().date()
    }

    /// `ToLocalTime()`: `Local` values are returned as they are; `Utc` and
    /// `Unspecified` values are treated as UTC and converted.
    pub fn to_local_time(&self) -> DateTime {
        if self.kind == DateTimeKind::Local {
            return *self;
        }
        let (ticks, ambiguous) = crate::TimeZoneInfo::utc_to_local_ticks(self.ticks);
        Self::local_with_ambiguity(ticks, ambiguous)
    }

    /// `ToUniversalTime()`: `Utc` values are returned as they are; `Local`
    /// and `Unspecified` values are treated as local time and converted.
    /// A skipped local time uses the standard offset, as in .NET.
    pub fn to_universal_time(&self) -> DateTime {
        if self.kind == DateTimeKind::Utc {
            return *self;
        }
        Self::from_raw(crate::TimeZoneInfo::local_to_utc_ticks(*self), DateTimeKind::Utc)
    }

    /// `IsDaylightSavingTime()`: whether a `Local` (or `Unspecified`) value
    /// falls in the local zone's daylight saving time.
    pub fn is_daylight_saving_time(&self) -> bool {
        if self.kind == DateTimeKind::Utc {
            return false;
        }
        crate::TimeZoneInfo::local().is_daylight_saving_time(*self)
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
    /// `R`/`r`, `s`, `t`, `T`, `u`, `U`, `Y`/`y`; any other single character
    /// fails with `FormatException`, as in .NET.
    ///
    /// Custom specifiers: `y`…, `M`…`MMMM`, `d`…`dddd`, `h`, `hh`, `H`, `HH`,
    /// `m`, `mm`, `s`, `ss`, `f`…`fffffff`, `F`…`FFFFFFF`, `t`, `tt`, `g`,
    /// `K`, `z`, `zz`, `zzz`, `:`, `/`, `'literal'`, `"literal"`, `\c` and `%c`.
    /// `K` and `z` use the local zone's offset for `Local` values (and `z`
    /// for `Unspecified` ones, like .NET); `U` converts to UTC first.
    pub fn to_string_format(&self, format: &str) -> Result<String> {
        let mut out = String::with_capacity(32);
        crate::date_format::format(&mut out, *self, format, None)?;
        Ok(out)
    }

    /// `DateTime.Parse(s)` in the invariant culture: ISO 8601
    /// (`2026-03-07`, `2026-03-07T14:05:09.042`, with an optional `Z` or
    /// `±hh:mm`) and the invariant culture's standard patterns
    /// (`03/07/2026 14:05:09`, `Saturday, 07 March 2026`, RFC 1123, …),
    /// with white space allowed anywhere.
    ///
    /// As in .NET, a string with an offset or `Z` is converted to local
    /// time (kind `Local`); use [`parse_styles`](Self::parse_styles) with
    /// `DateTimeStyles::ROUNDTRIP_KIND` or `ADJUST_TO_UNIVERSAL` to keep UTC.
    /// A time without a date gets today's date.
    pub fn parse(s: &str) -> Result<DateTime> {
        Self::parse_styles(s, DateTimeStyles::NONE)
    }

    /// `DateTime.TryParse(s, out result)`
    pub fn try_parse(s: &str) -> Option<DateTime> {
        Self::parse(s).ok()
    }

    /// `DateTime.Parse(s, provider, styles)` in the invariant culture.
    pub fn parse_styles(s: &str, styles: DateTimeStyles) -> Result<DateTime> {
        styles.validate("styles")?;
        date_parse::parse_general(s, styles, false, Want::Any).map(|p| p.date).map_err(|e| e.to_exception(s))
    }

    /// `DateTime.TryParse(s, provider, styles, out result)`. Invalid styles
    /// still fail with `ArgumentException`, as in .NET.
    pub fn try_parse_styles(s: &str, styles: DateTimeStyles) -> Result<Option<DateTime>> {
        styles.validate("styles")?;
        Ok(date_parse::parse_general(s, styles, false, Want::Any).ok().map(|p| p.date))
    }

    /// `DateTime.ParseExact(s, format, CultureInfo.InvariantCulture)`: `s`
    /// must match `format` (a standard format character or a custom pattern)
    /// exactly.
    ///
    /// ```
    /// use rustnet_system::DateTime;
    /// let t = DateTime::parse_exact("07.03.2026 14:05", "dd.MM.yyyy HH:mm")?;
    /// assert_eq!(t, DateTime::new_hms(2026, 3, 7, 14, 5, 0)?);
    /// assert!(DateTime::parse_exact("7.3.2026", "dd.MM.yyyy").is_err());
    /// # Ok::<(), rustnet_system::Exception>(())
    /// ```
    pub fn parse_exact(s: &str, format: &str) -> Result<DateTime> {
        Self::parse_exact_styles(s, format, DateTimeStyles::NONE)
    }

    /// `DateTime.ParseExact(s, format, provider, style)`
    pub fn parse_exact_styles(s: &str, format: &str, styles: DateTimeStyles) -> Result<DateTime> {
        styles.validate("style")?;
        date_parse::parse_exact(s, format, styles, false).map(|p| p.date).map_err(|e| e.to_exception(s))
    }

    /// `DateTime.ParseExact(s, formats, provider, style)`: the first format
    /// that matches wins.
    pub fn parse_exact_multiple(s: &str, formats: &[&str], styles: DateTimeStyles) -> Result<DateTime> {
        styles.validate("style")?;
        date_parse::parse_exact_multiple(s, formats, styles, false).map(|p| p.date).map_err(|e| e.to_exception(s))
    }

    /// `DateTime.TryParseExact(s, format, provider, style, out result)`.
    /// Invalid styles still fail with `ArgumentException`, as in .NET.
    pub fn try_parse_exact(s: &str, format: &str, styles: DateTimeStyles) -> Result<Option<DateTime>> {
        styles.validate("style")?;
        Ok(date_parse::parse_exact(s, format, styles, false).ok().map(|p| p.date))
    }

    /// `DateTime.TryParseExact(s, formats, provider, style, out result)`
    pub fn try_parse_exact_multiple(s: &str, formats: &[&str], styles: DateTimeStyles) -> Result<Option<DateTime>> {
        styles.validate("style")?;
        Ok(date_parse::parse_exact_multiple(s, formats, styles, false).ok().map(|p| p.date))
    }

    /// `Deconstruct(out DateOnly date, out TimeOnly time)`
    pub fn deconstruct(&self) -> (DateOnly, TimeOnly) {
        (DateOnly::from_date_time(*self), TimeOnly::from_date_time(*self))
    }

    /// `Deconstruct(out int year, out int month, out int day)`
    pub fn deconstruct_ymd(&self) -> (i32, u32, u32) {
        days_to_date(self.ticks / TimeSpan::TICKS_PER_DAY)
    }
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
    /// `ToString()`: the invariant "G" format, `MM/dd/yyyy HH:mm:ss`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut out = String::with_capacity(19);
        crate::date_format::format(&mut out, *self, "", None).map_err(|_| fmt::Error)?;
        f.write_str(&out)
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
        crate::date_format::format(destination, *self, format, None)
    }
}

impl crate::IParsable for DateTime {
    /// `Parse(s, provider)` in the invariant culture.
    fn parse_provider(s: &str, _provider: Option<&dyn crate::globalization::IFormatProvider>) -> Result<Self> {
        DateTime::parse(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TimeZoneInfo;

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
        // Local values format with the local machine's offset for that instant.
        let offset = TimeZoneInfo::local().get_utc_offset(local);
        let sign = if offset.ticks() < 0 { '-' } else { '+' };
        let expected =
            format!("2026-03-07T14:05:09.0420000{sign}{:02}:{:02}", offset.hours().abs(), offset.minutes().abs());
        assert_eq!(local.to_string_format("o").unwrap(), expected);
        assert_eq!(local.to_string_format("%K").unwrap(), &expected[27..]);
        // Like .NET, "R" and "u" do not convert a DateTime; "U" converts non-UTC values as local.
        assert_eq!(local.to_string_format("R").unwrap(), "Sat, 07 Mar 2026 14:05:09 GMT");
        let unspecified = d.specify_kind(DateTimeKind::Unspecified);
        assert_eq!(
            unspecified.to_string_format("U").unwrap(),
            unspecified.to_universal_time().to_string_format("dddd, dd MMMM yyyy HH:mm:ss").unwrap()
        );
        assert_eq!(d.to_string_format("U").unwrap(), "Saturday, 07 March 2026 14:05:09");
        assert_eq!(local.to_string_format("s").unwrap(), "2026-03-07T14:05:09");
        assert_eq!(
            d.specify_kind(DateTimeKind::Unspecified).to_string_format("o").unwrap(),
            "2026-03-07T14:05:09.0420000"
        );
    }

    #[test]
    fn parsing() {
        // Like .NET, a UTC string becomes local time unless RoundtripKind is used.
        let local = DateTime::parse("2026-03-07T14:05:09.042Z").unwrap();
        assert_eq!(local.kind(), DateTimeKind::Local);
        assert_eq!(local.to_universal_time(), DateTime::new_hms_ms(2026, 3, 7, 14, 5, 9, 42).unwrap());
        let d = DateTime::parse_styles("2026-03-07T14:05:09.042Z", DateTimeStyles::ROUNDTRIP_KIND).unwrap();
        assert_eq!(d.kind(), DateTimeKind::Utc);
        assert_eq!(d.millisecond(), 42);
        let round = DateTime::parse_styles(&d.to_string_format("o").unwrap(), DateTimeStyles::ROUNDTRIP_KIND).unwrap();
        assert_eq!((round, round.kind()), (d, DateTimeKind::Utc));
        let utc = DateTime::parse_styles("2026-03-07T16:05:09+02:00", DateTimeStyles::ADJUST_TO_UNIVERSAL).unwrap();
        assert_eq!((utc.hour(), utc.kind()), (14, DateTimeKind::Utc));
        assert_eq!(DateTime::parse("2026-03-07").unwrap(), DateTime::new(2026, 3, 7).unwrap());
        assert_eq!(DateTime::parse("2026-03-07").unwrap().kind(), DateTimeKind::Unspecified);
        assert_eq!(DateTime::parse("2026-03-07 10:30").unwrap().minute(), 30);
        assert_eq!(DateTime::parse(" 03/07/2026 14:05:09 ").unwrap(), DateTime::new_hms(2026, 3, 7, 14, 5, 9).unwrap());
        assert_eq!(DateTime::parse("3/7/2026 2:05 PM").unwrap().hour(), 14);
        assert_eq!(DateTime::parse("Saturday, 07 March 2026 14:05").unwrap().minute(), 5);
        assert_eq!(DateTime::parse("Sat, 07 Mar 2026 14:05:09 GMT").unwrap().second(), 9);
        assert_eq!(DateTime::parse("March 7, 2026").unwrap(), DateTime::new(2026, 3, 7).unwrap());
        assert_eq!(DateTime::parse("14:05").unwrap().date(), DateTime::today());
        let err = DateTime::parse("2026-02-30").unwrap_err();
        assert_eq!(*err.kind(), crate::ExceptionKind::FormatException);
        assert!(DateTime::parse("not a date").is_err());
        assert!(DateTime::try_parse("").is_none());
        assert_eq!("2026-03-07".parse::<DateTime>().unwrap().day(), 7);
        let err = DateTime::parse_styles("2026", DateTimeStyles::ASSUME_LOCAL | DateTimeStyles::ASSUME_UNIVERSAL)
            .unwrap_err();
        assert_eq!(*err.kind(), crate::ExceptionKind::ArgumentException);
        assert!(
            DateTime::try_parse_styles("x", DateTimeStyles::ROUNDTRIP_KIND | DateTimeStyles::ASSUME_LOCAL).is_err()
        );
        assert!(DateTime::try_parse_styles("x", DateTimeStyles::from_bits(0x100)).is_err());
    }

    #[test]
    fn parse_exact() {
        let expected = DateTime::new_hms(2026, 3, 7, 14, 5, 0).unwrap();
        assert_eq!(DateTime::parse_exact("07.03.2026 14:05", "dd.MM.yyyy HH:mm").unwrap(), expected);
        let err = DateTime::parse_exact("7.3.2026", "dd.MM.yyyy").unwrap_err();
        assert_eq!(err.message(), "String '7.3.2026' was not recognized as a valid DateTime.");
        let err = DateTime::parse_exact("Fri, 07 Mar 2026 14:05:00 GMT", "R").unwrap_err();
        assert_eq!(
            err.message(),
            "String 'Fri, 07 Mar 2026 14:05:00 GMT' was not recognized as a valid DateTime because the day of week was incorrect."
        );
        assert_eq!(DateTime::parse_exact("x", "").unwrap_err().message(), "Format specifier '' was invalid.");
        assert_eq!(
            DateTime::parse_exact_multiple(
                "2026/03/07 14:05",
                &["yyyy-MM-dd HH:mm", "yyyy/MM/dd HH:mm"],
                DateTimeStyles::NONE
            )
            .unwrap(),
            expected
        );
        assert_eq!(
            DateTime::parse_exact_multiple("x", &[], DateTimeStyles::NONE).unwrap_err().message(),
            "No format specifiers were provided."
        );
        assert_eq!(DateTime::try_parse_exact("2026-3-7", "yyyy-MM-dd", DateTimeStyles::NONE).unwrap(), None);
        assert_eq!(
            DateTime::try_parse_exact_multiple("2026-03-07", &["yyyy-MM-dd"], DateTimeStyles::NONE).unwrap(),
            Some(DateTime::new(2026, 3, 7).unwrap())
        );
        assert!(DateTime::try_parse_exact("x", "yyyy", DateTimeStyles::from_bits(0x100)).is_err());
        let o = DateTime::new_hms_ms(2026, 3, 7, 14, 5, 9, 42).unwrap().specify_kind(DateTimeKind::Utc);
        let parsed =
            DateTime::parse_exact_styles(&o.to_string_format("o").unwrap(), "o", DateTimeStyles::ROUNDTRIP_KIND)
                .unwrap();
        assert_eq!((parsed, parsed.kind()), (o, DateTimeKind::Utc));
    }

    #[test]
    fn deconstruct() {
        let d = DateTime::new_hms(2026, 3, 7, 14, 5, 9).unwrap();
        let (date, time) = d.deconstruct();
        assert_eq!(date, DateOnly::new(2026, 3, 7).unwrap());
        assert_eq!(time, TimeOnly::new_hms(14, 5, 9).unwrap());
        assert_eq!(d.deconstruct_ymd(), (2026, 3, 7));
        assert_eq!(date.to_date_time(time), d);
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
