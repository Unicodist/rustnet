//! `System.DateTimeOffset`: a point in time plus the UTC offset it was
//! observed at.

use crate::date_parse::{self, Want};
use crate::date_time::{MAX_TICKS, UNIX_EPOCH_TICKS};
use crate::globalization::DateTimeStyles;
use crate::{DateOnly, DateTime, DateTimeKind, DayOfWeek, Exception, Result, TimeOnly, TimeSpan, TimeZoneInfo};
use std::cmp::Ordering;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::ops::{Add, Sub};
use std::str::FromStr;

const MAX_OFFSET: i64 = 14 * TimeSpan::TICKS_PER_HOUR;
const UNIX_MIN_SECONDS: i64 = -UNIX_EPOCH_TICKS / TimeSpan::TICKS_PER_SECOND;
const UNIX_MAX_SECONDS: i64 = (MAX_TICKS - UNIX_EPOCH_TICKS) / TimeSpan::TICKS_PER_SECOND;
/// Ticks between 0001-01-01 and the Windows file time epoch, 1601-01-01.
const FILE_TIME_OFFSET: i64 = 504_911_232_000_000_000;

/// `System.DateTimeOffset`
///
/// Equality and ordering compare the instant (the UTC time), so
/// `12:00+02:00 == 10:00Z`; [`equals_exact`](Self::equals_exact) also
/// compares the offset.
///
/// ```
/// use rustnet_system::{DateTimeOffset, TimeSpan};
/// let t = DateTimeOffset::new_ymd_hms(2026, 3, 1, 12, 30, 0, TimeSpan::from_hours(2.0)?)?;
/// assert_eq!(t.to_string_format("o")?, "2026-03-01T12:30:00.0000000+02:00");
/// assert_eq!(t.utc_date_time().hour(), 10);
/// assert_eq!(t, DateTimeOffset::parse("2026-03-01T10:30:00Z")?);
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
#[derive(Debug, Clone, Copy)]
pub struct DateTimeOffset {
    /// UTC ticks.
    utc_ticks: i64,
    /// Offset in ticks (whole minutes, within ±14 hours).
    offset: i64,
}

fn validate_offset(offset: TimeSpan) -> Result<i64> {
    let ticks = offset.ticks();
    if ticks % TimeSpan::TICKS_PER_MINUTE != 0 {
        return Err(Exception::argument("offset", "Offset must be specified in whole minutes."));
    }
    if !(-MAX_OFFSET..=MAX_OFFSET).contains(&ticks) {
        return Err(Exception::argument_out_of_range("offset", "Offset must be within plus or minus 14 hours."));
    }
    Ok(ticks)
}

fn validate_utc(clock_ticks: i64, offset: i64) -> Result<i64> {
    let utc = clock_ticks - offset;
    if !(0..=MAX_TICKS).contains(&utc) {
        return Err(Exception::argument_out_of_range(
            "offset",
            "The UTC time represented when the offset is applied must be between year 0 and 10,000.",
        ));
    }
    Ok(utc)
}

impl DateTimeOffset {
    /// `DateTimeOffset.MinValue`
    pub const MIN_VALUE: DateTimeOffset = DateTimeOffset { utc_ticks: 0, offset: 0 };
    /// `DateTimeOffset.MaxValue`
    pub const MAX_VALUE: DateTimeOffset = DateTimeOffset { utc_ticks: MAX_TICKS, offset: 0 };
    /// `DateTimeOffset.UnixEpoch`
    pub const UNIX_EPOCH: DateTimeOffset = DateTimeOffset { utc_ticks: UNIX_EPOCH_TICKS, offset: 0 };

    /// From clock ticks and an offset already known to be valid.
    pub(crate) fn from_parts(clock_ticks: i64, offset: i64) -> DateTimeOffset {
        DateTimeOffset { utc_ticks: clock_ticks - offset, offset }
    }

    /// `new DateTimeOffset(dateTime)`: a `Utc` value gets offset zero, any
    /// other the local zone's offset at that time.
    pub fn new(date_time: DateTime) -> Result<DateTimeOffset> {
        let offset = if date_time.kind() == DateTimeKind::Utc {
            0
        } else {
            validate_offset(TimeZoneInfo::local_utc_offset(date_time))?
        };
        Ok(DateTimeOffset { utc_ticks: validate_utc(date_time.ticks(), offset)?, offset })
    }

    /// `new DateTimeOffset(dateTime, offset)`. A `Utc` value needs offset
    /// zero and a `Local` value the local zone's offset.
    pub fn new_with_offset(date_time: DateTime, offset: TimeSpan) -> Result<DateTimeOffset> {
        match date_time.kind() {
            DateTimeKind::Local if offset != TimeZoneInfo::local_utc_offset(date_time) => {
                return Err(Exception::argument(
                    "offset",
                    "The UTC Offset of the local dateTime parameter does not match the offset argument.",
                ));
            }
            DateTimeKind::Utc if offset != TimeSpan::ZERO => {
                return Err(Exception::argument("offset", "The UTC Offset for Utc DateTime instances must be 0."));
            }
            _ => {}
        }
        let offset = validate_offset(offset)?;
        Ok(DateTimeOffset { utc_ticks: validate_utc(date_time.ticks(), offset)?, offset })
    }

    /// `new DateTimeOffset(ticks, offset)`: `ticks` is the clock time.
    pub fn from_ticks(ticks: i64, offset: TimeSpan) -> Result<DateTimeOffset> {
        let offset = validate_offset(offset)?;
        DateTime::from_ticks(ticks, DateTimeKind::Unspecified)?;
        Ok(DateTimeOffset { utc_ticks: validate_utc(ticks, offset)?, offset })
    }

    /// `new DateTimeOffset(year, month, day, hour, minute, second, offset)`
    pub fn new_ymd_hms(
        year: i32,
        month: u32,
        day: u32,
        hour: u32,
        minute: u32,
        second: u32,
        offset: TimeSpan,
    ) -> Result<DateTimeOffset> {
        Self::new_ymd_hms_ms(year, month, day, hour, minute, second, 0, offset)
    }

    /// `new DateTimeOffset(year, month, day, hour, minute, second, millisecond, offset)`
    #[allow(clippy::too_many_arguments)]
    pub fn new_ymd_hms_ms(
        year: i32,
        month: u32,
        day: u32,
        hour: u32,
        minute: u32,
        second: u32,
        millisecond: u32,
        offset: TimeSpan,
    ) -> Result<DateTimeOffset> {
        let offset = validate_offset(offset)?;
        let clock = DateTime::new_hms_ms(year, month, day, hour, minute, second, millisecond)?;
        Ok(DateTimeOffset { utc_ticks: validate_utc(clock.ticks(), offset)?, offset })
    }

    /// `DateTimeOffset.Now`: the current time with the local offset.
    pub fn now() -> DateTimeOffset {
        let utc = DateTime::utc_now().ticks();
        let (local, _) = TimeZoneInfo::utc_to_local_ticks(utc);
        // Clamping at the ends of the range can only shorten the offset.
        DateTimeOffset { utc_ticks: utc, offset: local - utc }
    }

    /// `DateTimeOffset.UtcNow`
    pub fn utc_now() -> DateTimeOffset {
        DateTimeOffset { utc_ticks: DateTime::utc_now().ticks(), offset: 0 }
    }

    /// `DateTime`: the clock time, with `Kind` `Unspecified`.
    pub fn date_time(&self) -> DateTime {
        DateTime::from_raw(self.utc_ticks + self.offset, DateTimeKind::Unspecified)
    }

    /// `UtcDateTime`, with `Kind` `Utc`.
    pub fn utc_date_time(&self) -> DateTime {
        DateTime::from_raw(self.utc_ticks, DateTimeKind::Utc)
    }

    /// `LocalDateTime`: converted to the local zone, with `Kind` `Local`.
    pub fn local_date_time(&self) -> DateTime {
        self.utc_date_time().to_local_time()
    }

    /// `Offset`
    pub fn offset(&self) -> TimeSpan {
        TimeSpan::from_ticks(self.offset)
    }

    /// `TotalOffsetMinutes`
    pub fn total_offset_minutes(&self) -> i32 {
        (self.offset / TimeSpan::TICKS_PER_MINUTE) as i32
    }

    /// `Ticks`: of the clock time.
    pub fn ticks(&self) -> i64 {
        self.utc_ticks + self.offset
    }

    /// `UtcTicks`
    pub fn utc_ticks(&self) -> i64 {
        self.utc_ticks
    }

    /// `Year`
    pub fn year(&self) -> i32 {
        self.date_time().year()
    }
    /// `Month`
    pub fn month(&self) -> u32 {
        self.date_time().month()
    }
    /// `Day`
    pub fn day(&self) -> u32 {
        self.date_time().day()
    }
    /// `Hour`
    pub fn hour(&self) -> u32 {
        self.date_time().hour()
    }
    /// `Minute`
    pub fn minute(&self) -> u32 {
        self.date_time().minute()
    }
    /// `Second`
    pub fn second(&self) -> u32 {
        self.date_time().second()
    }
    /// `Millisecond`
    pub fn millisecond(&self) -> u32 {
        self.date_time().millisecond()
    }
    /// `Microsecond`
    pub fn microsecond(&self) -> u32 {
        (self.ticks() / TimeSpan::TICKS_PER_MICROSECOND % 1000) as u32
    }
    /// `Nanosecond`
    pub fn nanosecond(&self) -> u32 {
        (self.ticks() % TimeSpan::TICKS_PER_MICROSECOND) as u32 * 100
    }
    /// `DayOfWeek`
    pub fn day_of_week(&self) -> DayOfWeek {
        self.date_time().day_of_week()
    }
    /// `DayOfYear`
    pub fn day_of_year(&self) -> u32 {
        self.date_time().day_of_year()
    }
    /// `Date`: the clock date at midnight, `Kind` `Unspecified`.
    pub fn date(&self) -> DateTime {
        self.date_time().date()
    }
    /// `TimeOfDay`
    pub fn time_of_day(&self) -> TimeSpan {
        self.date_time().time_of_day()
    }

    /// Applies a clock-time change and keeps the offset.
    fn with_clock(&self, clock: Result<DateTime>) -> Result<DateTimeOffset> {
        let clock = clock?;
        Ok(DateTimeOffset { utc_ticks: validate_utc(clock.ticks(), self.offset)?, offset: self.offset })
    }

    /// `Add(timeSpan)`
    pub fn add(&self, time_span: TimeSpan) -> Result<DateTimeOffset> {
        self.with_clock(DateTime::add(&self.date_time(), time_span))
    }
    /// `AddTicks(ticks)`
    pub fn add_ticks(&self, ticks: i64) -> Result<DateTimeOffset> {
        self.with_clock(self.date_time().add_ticks(ticks))
    }
    /// `AddMilliseconds(value)`
    pub fn add_milliseconds(&self, value: f64) -> Result<DateTimeOffset> {
        self.with_clock(self.date_time().add_milliseconds(value))
    }
    /// `AddSeconds(value)`
    pub fn add_seconds(&self, value: f64) -> Result<DateTimeOffset> {
        self.with_clock(self.date_time().add_seconds(value))
    }
    /// `AddMinutes(value)`
    pub fn add_minutes(&self, value: f64) -> Result<DateTimeOffset> {
        self.with_clock(self.date_time().add_minutes(value))
    }
    /// `AddHours(value)`
    pub fn add_hours(&self, value: f64) -> Result<DateTimeOffset> {
        self.with_clock(self.date_time().add_hours(value))
    }
    /// `AddDays(value)`
    pub fn add_days(&self, value: f64) -> Result<DateTimeOffset> {
        self.with_clock(self.date_time().add_days(value))
    }
    /// `AddMonths(months)`
    pub fn add_months(&self, months: i32) -> Result<DateTimeOffset> {
        self.with_clock(self.date_time().add_months(months))
    }
    /// `AddYears(years)`
    pub fn add_years(&self, years: i32) -> Result<DateTimeOffset> {
        self.with_clock(self.date_time().add_years(years))
    }
    /// `Subtract(timeSpan)`
    pub fn subtract(&self, time_span: TimeSpan) -> Result<DateTimeOffset> {
        self.with_clock(self.date_time().subtract(time_span))
    }
    /// `Subtract(other)`: the time between the two instants.
    pub fn subtract_offset(&self, other: DateTimeOffset) -> TimeSpan {
        TimeSpan::from_ticks(self.utc_ticks - other.utc_ticks)
    }

    /// `ToOffset(offset)`: the same instant seen at another offset.
    pub fn to_offset(&self, offset: TimeSpan) -> Result<DateTimeOffset> {
        let offset = validate_offset(offset)?;
        let clock = self.utc_ticks + offset;
        DateTime::from_ticks(clock, DateTimeKind::Unspecified)?;
        Ok(DateTimeOffset { utc_ticks: self.utc_ticks, offset })
    }

    /// `ToUniversalTime()`
    pub fn to_universal_time(&self) -> DateTimeOffset {
        DateTimeOffset { utc_ticks: self.utc_ticks, offset: 0 }
    }

    /// `ToLocalTime()`: the same instant at the local zone's offset.
    pub fn to_local_time(&self) -> DateTimeOffset {
        TimeZoneInfo::convert_time(*self, &TimeZoneInfo::local())
    }

    /// `ToUnixTimeSeconds()`
    pub fn to_unix_time_seconds(&self) -> i64 {
        (self.utc_ticks - UNIX_EPOCH_TICKS).div_euclid(TimeSpan::TICKS_PER_SECOND)
    }

    /// `ToUnixTimeMilliseconds()`
    pub fn to_unix_time_milliseconds(&self) -> i64 {
        (self.utc_ticks - UNIX_EPOCH_TICKS).div_euclid(TimeSpan::TICKS_PER_MILLISECOND)
    }

    /// `DateTimeOffset.FromUnixTimeSeconds(seconds)`
    pub fn from_unix_time_seconds(seconds: i64) -> Result<DateTimeOffset> {
        if !(UNIX_MIN_SECONDS..=UNIX_MAX_SECONDS).contains(&seconds) {
            return Err(Exception::argument_out_of_range(
                "seconds",
                format!("Valid values are between {UNIX_MIN_SECONDS} and {UNIX_MAX_SECONDS}, inclusive."),
            ));
        }
        Ok(DateTimeOffset { utc_ticks: UNIX_EPOCH_TICKS + seconds * TimeSpan::TICKS_PER_SECOND, offset: 0 })
    }

    /// `DateTimeOffset.FromUnixTimeMilliseconds(milliseconds)`
    pub fn from_unix_time_milliseconds(milliseconds: i64) -> Result<DateTimeOffset> {
        let (min, max) = (UNIX_MIN_SECONDS * 1000, UNIX_MAX_SECONDS * 1000 + 999);
        if !(min..=max).contains(&milliseconds) {
            return Err(Exception::argument_out_of_range(
                "milliseconds",
                format!("Valid values are between {min} and {max}, inclusive."),
            ));
        }
        Ok(DateTimeOffset { utc_ticks: UNIX_EPOCH_TICKS + milliseconds * TimeSpan::TICKS_PER_MILLISECOND, offset: 0 })
    }

    /// `ToFileTime()`: 100-nanosecond intervals since 1601-01-01 UTC.
    pub fn to_file_time(&self) -> Result<i64> {
        let file_time = self.utc_ticks - FILE_TIME_OFFSET;
        if file_time < 0 {
            return Err(Exception::argument_out_of_range("this", "Not a valid Win32 FileTime."));
        }
        Ok(file_time)
    }

    /// `DateTimeOffset.FromFileTime(fileTime)`: in the local zone.
    pub fn from_file_time(file_time: i64) -> Result<DateTimeOffset> {
        if !(0..=MAX_TICKS - FILE_TIME_OFFSET).contains(&file_time) {
            return Err(Exception::argument_out_of_range("fileTime", "Not a valid Win32 FileTime."));
        }
        let utc = DateTimeOffset { utc_ticks: file_time + FILE_TIME_OFFSET, offset: 0 };
        Ok(utc.to_local_time())
    }

    /// `EqualsExact(other)`: same instant and same offset.
    pub fn equals_exact(&self, other: &DateTimeOffset) -> bool {
        self.utc_ticks == other.utc_ticks && self.offset == other.offset
    }

    /// `DateTimeOffset.Compare(first, second)`: by instant.
    pub fn compare(first: DateTimeOffset, second: DateTimeOffset) -> i32 {
        match first.cmp(&second) {
            Ordering::Less => -1,
            Ordering::Equal => 0,
            Ordering::Greater => 1,
        }
    }

    /// `ToString(format)` in the invariant culture. The default format is
    /// `MM/dd/yyyy HH:mm:ss zzz`; `K` and `z` write this value's offset;
    /// `r` and `u` convert to UTC; `U` is not supported (`FormatException`),
    /// as in .NET.
    pub fn to_string_format(&self, format: &str) -> Result<String> {
        let mut out = String::with_capacity(34);
        crate::date_format::format(&mut out, self.date_time(), format, Some(self.offset))?;
        Ok(out)
    }

    /// `DateTimeOffset.Parse(input)` in the invariant culture: the shapes
    /// [`DateTime::parse`] accepts. Without an offset in the string the
    /// local zone's offset for that time is used, as in .NET.
    pub fn parse(input: &str) -> Result<DateTimeOffset> {
        Self::parse_styles(input, DateTimeStyles::NONE)
    }

    /// `DateTimeOffset.TryParse(input, out result)`
    pub fn try_parse(input: &str) -> Option<DateTimeOffset> {
        Self::parse(input).ok()
    }

    /// `DateTimeOffset.Parse(input, provider, styles)`: `ASSUME_UNIVERSAL`
    /// makes a string without an offset UTC; `ADJUST_TO_UNIVERSAL` returns
    /// the UTC instant with offset zero.
    pub fn parse_styles(input: &str, styles: DateTimeStyles) -> Result<DateTimeOffset> {
        let styles = styles.validate_for_offset()?;
        finish(input, date_parse::parse_general(input, styles, true, Want::Any))
    }

    /// `DateTimeOffset.TryParse(input, provider, styles, out result)`.
    /// Invalid styles still fail with `ArgumentException`, as in .NET.
    pub fn try_parse_styles(input: &str, styles: DateTimeStyles) -> Result<Option<DateTimeOffset>> {
        let styles = styles.validate_for_offset()?;
        Ok(finish(input, date_parse::parse_general(input, styles, true, Want::Any)).ok())
    }

    /// `DateTimeOffset.ParseExact(input, format, CultureInfo.InvariantCulture)`
    ///
    /// ```
    /// use rustnet_system::{DateTimeOffset, TimeSpan};
    /// let t = DateTimeOffset::parse_exact("2026-03-07 14:05 +05:30", "yyyy-MM-dd HH:mm zzz")?;
    /// assert_eq!(t.offset(), TimeSpan::from_hms(5, 30, 0));
    /// assert_eq!(t.utc_date_time().hour(), 8);
    /// # Ok::<(), rustnet_system::Exception>(())
    /// ```
    pub fn parse_exact(input: &str, format: &str) -> Result<DateTimeOffset> {
        Self::parse_exact_styles(input, format, DateTimeStyles::NONE)
    }

    /// `DateTimeOffset.ParseExact(input, format, provider, styles)`
    pub fn parse_exact_styles(input: &str, format: &str, styles: DateTimeStyles) -> Result<DateTimeOffset> {
        let styles = styles.validate_for_offset()?;
        finish(input, date_parse::parse_exact(input, format, styles, true))
    }

    /// `DateTimeOffset.ParseExact(input, formats, provider, styles)`: the
    /// first format that matches wins.
    pub fn parse_exact_multiple(input: &str, formats: &[&str], styles: DateTimeStyles) -> Result<DateTimeOffset> {
        let styles = styles.validate_for_offset()?;
        finish(input, date_parse::parse_exact_multiple(input, formats, styles, true))
    }

    /// `DateTimeOffset.TryParseExact(input, format, provider, styles, out result)`
    pub fn try_parse_exact(input: &str, format: &str, styles: DateTimeStyles) -> Result<Option<DateTimeOffset>> {
        let styles = styles.validate_for_offset()?;
        Ok(finish(input, date_parse::parse_exact(input, format, styles, true)).ok())
    }

    /// `DateTimeOffset.TryParseExact(input, formats, provider, styles, out result)`
    pub fn try_parse_exact_multiple(
        input: &str,
        formats: &[&str],
        styles: DateTimeStyles,
    ) -> Result<Option<DateTimeOffset>> {
        let styles = styles.validate_for_offset()?;
        Ok(finish(input, date_parse::parse_exact_multiple(input, formats, styles, true)).ok())
    }

    /// `Deconstruct(out DateOnly date, out TimeOnly time, out TimeSpan offset)`
    pub fn deconstruct(&self) -> (DateOnly, TimeOnly, TimeSpan) {
        let clock = self.date_time();
        (DateOnly::from_date_time(clock), TimeOnly::from_date_time(clock), self.offset())
    }
}

/// `new DateTimeOffset(parsedDate.Ticks, offset)` after a parse.
fn finish(input: &str, parsed: std::result::Result<date_parse::Parsed, date_parse::Failure>) -> Result<DateTimeOffset> {
    let parsed = parsed.map_err(|e| e.to_exception(input))?;
    // The parser has already checked the offset and the UTC range.
    Ok(DateTimeOffset::from_parts(parsed.date.ticks(), parsed.offset))
}

impl PartialEq for DateTimeOffset {
    /// Compares instants: `12:00+02:00 == 10:00+00:00`.
    fn eq(&self, other: &Self) -> bool {
        self.utc_ticks == other.utc_ticks
    }
}
impl Eq for DateTimeOffset {}

impl Hash for DateTimeOffset {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.utc_ticks.hash(state);
    }
}

impl PartialOrd for DateTimeOffset {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for DateTimeOffset {
    fn cmp(&self, other: &Self) -> Ordering {
        self.utc_ticks.cmp(&other.utc_ticks)
    }
}

impl Default for DateTimeOffset {
    fn default() -> Self {
        Self::MIN_VALUE
    }
}

impl fmt::Display for DateTimeOffset {
    /// `ToString()`: `MM/dd/yyyy HH:mm:ss zzz` in the invariant culture.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut out = String::with_capacity(26);
        crate::date_format::format(&mut out, self.date_time(), "", Some(self.offset)).map_err(|_| fmt::Error)?;
        f.write_str(&out)
    }
}

impl FromStr for DateTimeOffset {
    type Err = Exception;
    fn from_str(s: &str) -> Result<Self> {
        Self::parse(s)
    }
}

impl crate::IFormattable for DateTimeOffset {
    /// `ToString(format, provider)`: invariant culture.
    fn format_to(
        &self,
        destination: &mut String,
        format: &str,
        _provider: Option<&dyn crate::globalization::IFormatProvider>,
    ) -> Result<()> {
        crate::date_format::format(destination, self.date_time(), format, Some(self.offset))
    }
}

impl TryFrom<DateTime> for DateTimeOffset {
    type Error = Exception;
    /// The implicit `DateTime` → `DateTimeOffset` conversion.
    fn try_from(value: DateTime) -> Result<Self> {
        Self::new(value)
    }
}

impl Add<TimeSpan> for DateTimeOffset {
    type Output = DateTimeOffset;
    /// `+`; panics when the result is out of range, like .NET's overflow exception.
    fn add(self, rhs: TimeSpan) -> DateTimeOffset {
        DateTimeOffset::add(&self, rhs).unwrap_or_else(|e| panic!("{e}"))
    }
}

impl Sub<TimeSpan> for DateTimeOffset {
    type Output = DateTimeOffset;
    /// `-`; panics when the result is out of range.
    fn sub(self, rhs: TimeSpan) -> DateTimeOffset {
        self.subtract(rhs).unwrap_or_else(|e| panic!("{e}"))
    }
}

impl Sub for DateTimeOffset {
    type Output = TimeSpan;
    fn sub(self, rhs: DateTimeOffset) -> TimeSpan {
        self.subtract_offset(rhs)
    }
}

impl crate::IParsable for DateTimeOffset {
    /// `Parse(s, provider)` in the invariant culture.
    fn parse_provider(s: &str, _provider: Option<&dyn crate::globalization::IFormatProvider>) -> Result<Self> {
        DateTimeOffset::parse(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::globalization::DateTimeStyles;
    use crate::{DayOfWeek, ExceptionKind};

    fn hours(h: i64) -> TimeSpan {
        TimeSpan::from_hms(h, 0, 0)
    }

    fn sample() -> DateTimeOffset {
        DateTimeOffset::new_ymd_hms_ms(2026, 3, 7, 14, 5, 9, 42, TimeSpan::from_hms(2, 30, 0)).unwrap()
    }

    #[test]
    fn construction_and_properties() {
        let d = sample();
        assert_eq!((d.year(), d.month(), d.day()), (2026, 3, 7));
        assert_eq!((d.hour(), d.minute(), d.second(), d.millisecond()), (14, 5, 9, 42));
        assert_eq!(d.offset(), TimeSpan::from_hms(2, 30, 0));
        assert_eq!(d.total_offset_minutes(), 150);
        assert_eq!(d.day_of_week(), DayOfWeek::Saturday);
        assert_eq!(d.day_of_year(), 66);
        assert_eq!(d.date_time().kind(), DateTimeKind::Unspecified);
        assert_eq!(
            d.utc_date_time(),
            DateTime::new_hms_ms(2026, 3, 7, 11, 35, 9, 42).unwrap().specify_kind(DateTimeKind::Utc)
        );
        assert_eq!(d.utc_date_time().kind(), DateTimeKind::Utc);
        assert_eq!(d.ticks() - d.utc_ticks(), d.offset().ticks());
        assert_eq!(d.date(), DateTime::new(2026, 3, 7).unwrap());
        assert_eq!(d.time_of_day(), TimeSpan::from_dhms_ms(0, 14, 5, 9, 42));
        assert_eq!(DateTimeOffset::default(), DateTimeOffset::MIN_VALUE);
        assert_eq!(DateTimeOffset::UNIX_EPOCH.to_unix_time_seconds(), 0);
    }

    #[test]
    fn construction_errors() {
        let clock = DateTime::new(2026, 1, 1).unwrap();
        for bad in [hours(15), hours(-15), TimeSpan::from_ticks(1), TimeSpan::from_hms(0, 0, 30)] {
            let err = DateTimeOffset::new_with_offset(clock, bad).unwrap_err();
            assert!(matches!(
                *err.kind(),
                ExceptionKind::ArgumentException | ExceptionKind::ArgumentOutOfRangeException
            ));
        }
        let utc = clock.specify_kind(DateTimeKind::Utc);
        assert_eq!(
            *DateTimeOffset::new_with_offset(utc, hours(1)).unwrap_err().kind(),
            ExceptionKind::ArgumentException
        );
        assert!(DateTimeOffset::new_with_offset(utc, TimeSpan::ZERO).is_ok());
        let local = clock.specify_kind(DateTimeKind::Local);
        let local_offset = TimeZoneInfo::local().get_utc_offset(local);
        assert!(DateTimeOffset::new_with_offset(local, local_offset).is_ok());
        assert!(DateTimeOffset::new_with_offset(local, local_offset + hours(1)).is_err());
        // UTC instant out of range.
        assert!(DateTimeOffset::new_with_offset(DateTime::MIN_VALUE, hours(1)).is_err());
        assert!(DateTimeOffset::new_with_offset(DateTime::MAX_VALUE, hours(-1)).is_err());
        assert!(DateTimeOffset::new_ymd_hms(2026, 2, 30, 0, 0, 0, TimeSpan::ZERO).is_err());
        assert!(DateTimeOffset::from_ticks(-1, TimeSpan::ZERO).is_err());
    }

    #[test]
    fn equality_and_ordering_use_the_instant() {
        let a = DateTimeOffset::new_ymd_hms(2026, 1, 1, 12, 0, 0, hours(2)).unwrap();
        let b = DateTimeOffset::new_ymd_hms(2026, 1, 1, 10, 0, 0, TimeSpan::ZERO).unwrap();
        assert_eq!(a, b);
        assert!(!a.equals_exact(&b));
        assert!(a.equals_exact(&a));
        let state = std::collections::hash_map::RandomState::new();
        assert_eq!(std::hash::BuildHasher::hash_one(&state, a), std::hash::BuildHasher::hash_one(&state, b));
        let later = b.add_minutes(1.0).unwrap();
        assert!(later > a);
        assert_eq!(DateTimeOffset::compare(a, later), -1);
        assert_eq!(DateTimeOffset::compare(later, a), 1);
        assert_eq!(DateTimeOffset::compare(a, b), 0);
        assert_eq!(later - a, TimeSpan::from_hms(0, 1, 0));
        assert_eq!(later.subtract_offset(a), TimeSpan::from_hms(0, 1, 0));
    }

    #[test]
    fn arithmetic_keeps_the_offset() {
        let d = sample();
        let next = d.add_days(1.0).unwrap();
        assert_eq!(next.offset(), d.offset());
        assert_eq!(next.day(), 8);
        assert_eq!(d.add_months(1).unwrap().month(), 4);
        assert_eq!(d.add_years(-1).unwrap().year(), 2025);
        assert_eq!(d.add_hours(10.0).unwrap().day(), 8);
        assert_eq!(d.add_seconds(1.5).unwrap().millisecond(), 542);
        assert_eq!(d.add_milliseconds(1.0).unwrap().millisecond(), 43);
        assert_eq!(d.add_ticks(10).unwrap().ticks(), d.ticks() + 10);
        assert_eq!(d + TimeSpan::from_hms(1, 0, 0), d.add_hours(1.0).unwrap());
        assert_eq!(d - TimeSpan::from_hms(1, 0, 0), d.subtract(TimeSpan::from_hms(1, 0, 0)).unwrap());
        assert!(DateTimeOffset::MAX_VALUE.add_ticks(1).is_err());
        assert!(DateTimeOffset::MIN_VALUE.add_ticks(-1).is_err());
    }

    #[test]
    fn offset_conversions() {
        let d = sample();
        let utc = d.to_universal_time();
        assert_eq!(utc.offset(), TimeSpan::ZERO);
        assert_eq!(utc, d);
        assert_eq!((utc.hour(), utc.minute()), (11, 35));
        let tokyo = d.to_offset(hours(9)).unwrap();
        assert_eq!((tokyo.hour(), tokyo.minute()), (20, 35));
        assert!(d.to_offset(hours(15)).is_err());
        let local = d.to_local_time();
        assert_eq!(local, d);
        assert_eq!(local.offset(), TimeZoneInfo::local().get_utc_offset(d));
        assert_eq!(d.local_date_time().kind(), DateTimeKind::Local);
        assert_eq!(d.local_date_time().to_universal_time(), d.utc_date_time());
        let from_dt =
            DateTimeOffset::try_from(DateTime::new(2026, 1, 1).unwrap().specify_kind(DateTimeKind::Utc)).unwrap();
        assert_eq!(from_dt.offset(), TimeSpan::ZERO);
    }

    #[test]
    fn unix_and_file_time() {
        let d = DateTimeOffset::from_unix_time_seconds(1_772_892_309).unwrap();
        assert_eq!(d.to_string_format("u").unwrap(), "2026-03-07 14:05:09Z");
        assert_eq!(d.to_unix_time_seconds(), 1_772_892_309);
        assert_eq!(DateTimeOffset::from_unix_time_milliseconds(-1).unwrap().to_unix_time_milliseconds(), -1);
        assert_eq!(DateTimeOffset::from_unix_time_seconds(-1).unwrap().to_unix_time_seconds(), -1);
        assert!(DateTimeOffset::from_unix_time_seconds(i64::MAX).is_err());
        assert!(DateTimeOffset::from_unix_time_seconds(-62_135_596_801).is_err());
        assert_eq!(DateTimeOffset::from_unix_time_seconds(-62_135_596_800).unwrap(), DateTimeOffset::MIN_VALUE);
        let ft = d.to_file_time().unwrap();
        assert_eq!(DateTimeOffset::from_file_time(ft).unwrap(), d);
        assert!(DateTimeOffset::MIN_VALUE.to_file_time().is_err());
        assert!(DateTimeOffset::from_file_time(-1).is_err());
    }

    #[test]
    fn formatting() {
        let d = sample();
        assert_eq!(d.to_string(), "03/07/2026 14:05:09 +02:30");
        assert_eq!(d.to_string_format("o").unwrap(), "2026-03-07T14:05:09.0420000+02:30");
        assert_eq!(d.to_string_format("O").unwrap(), "2026-03-07T14:05:09.0420000+02:30");
        assert_eq!(d.to_string_format("R").unwrap(), "Sat, 07 Mar 2026 11:35:09 GMT");
        assert_eq!(d.to_string_format("u").unwrap(), "2026-03-07 11:35:09Z");
        assert_eq!(d.to_string_format("s").unwrap(), "2026-03-07T14:05:09");
        assert_eq!(d.to_string_format("G").unwrap(), "03/07/2026 14:05:09");
        assert_eq!(d.to_string_format("zzz|zz|z|K").unwrap(), "+02:30|+02|+2|+02:30");
        assert!(d.to_string_format("U").is_err());
        let negative = DateTimeOffset::new_ymd_hms(2026, 1, 1, 0, 0, 0, TimeSpan::from_hms(-9, -30, 0)).unwrap();
        assert_eq!(negative.to_string_format("%K").unwrap(), "-09:30");
        assert_eq!(negative.to_string_format("%z").unwrap(), "-9");
        let utc = DateTimeOffset::new_ymd_hms(2026, 1, 1, 0, 0, 0, TimeSpan::ZERO).unwrap();
        assert_eq!(utc.to_string_format("o").unwrap(), "2026-01-01T00:00:00.0000000+00:00");
        assert_eq!(crate::IFormattable::to_string_format_provider(&d, "yyyy", None).unwrap(), "2026");
    }

    #[test]
    fn parsing() {
        let d = DateTimeOffset::parse("2026-03-07T14:05:09.042+02:30").unwrap();
        assert!(d.equals_exact(&sample()));
        assert!(DateTimeOffset::parse(&sample().to_string_format("o").unwrap()).unwrap().equals_exact(&sample()));
        assert_eq!(DateTimeOffset::parse("2026-03-07T14:05:09Z").unwrap().offset(), TimeSpan::ZERO);
        assert_eq!(DateTimeOffset::parse("2026-03-07T14:05:09-0500").unwrap().offset(), hours(-5));
        assert_eq!(DateTimeOffset::parse("2026-03-07 14:05 +05").unwrap().offset(), hours(5));
        let no_offset = DateTimeOffset::parse("2026-03-07T14:05:09").unwrap();
        assert_eq!(no_offset.hour(), 14);
        assert_eq!(no_offset.offset(), TimeZoneInfo::local().get_utc_offset(no_offset.date_time()));
        // A date's dashes are not an offset.
        assert_eq!(DateTimeOffset::parse("2026-03-07").unwrap().day(), 7);
        for bad in
            ["", "garbage", "2026-03-07T14:05:09+02:60", "2026-03-07T14:05:09+15:00", "2026-03-07T14:05:09+0x:00"]
        {
            assert!(DateTimeOffset::try_parse(bad).is_none(), "{bad}");
        }
        let err = DateTimeOffset::parse("nope").unwrap_err();
        assert_eq!(*err.kind(), ExceptionKind::FormatException);
        assert_eq!("2026-03-07T14:05:09Z".parse::<DateTimeOffset>().unwrap().hour(), 14);
        // A one-digit offset hour is accepted, as in .NET.
        assert_eq!(DateTimeOffset::parse("2026-03-07T14:05:09+2:30").unwrap().offset(), TimeSpan::from_hms(2, 30, 0));
        let utc = DateTimeOffset::parse_styles("2026-03-07 14:05", DateTimeStyles::ASSUME_UNIVERSAL).unwrap();
        assert_eq!(utc.offset(), TimeSpan::ZERO);
        let adjusted =
            DateTimeOffset::parse_styles("2026-03-07 14:05 +02:00", DateTimeStyles::ADJUST_TO_UNIVERSAL).unwrap();
        assert_eq!((adjusted.hour(), adjusted.offset()), (12, TimeSpan::ZERO));
        let err = DateTimeOffset::parse_styles("2026-03-07", DateTimeStyles::NO_CURRENT_DATE_DEFAULT).unwrap_err();
        assert_eq!(*err.kind(), ExceptionKind::ArgumentException);
        // RoundtripKind and AssumeLocal are accepted and ignored.
        assert!(DateTimeOffset::parse_styles("2026-03-07", DateTimeStyles::ROUNDTRIP_KIND).is_ok());
    }

    #[test]
    fn parse_exact() {
        let t = DateTimeOffset::parse_exact("2026-03-07 14:05 +05:30", "yyyy-MM-dd HH:mm zzz").unwrap();
        assert_eq!(t.offset(), TimeSpan::from_hms(5, 30, 0));
        assert_eq!(t.utc_date_time().hour(), 8);
        let o = sample().to_string_format("o").unwrap();
        assert!(DateTimeOffset::parse_exact(&o, "o").unwrap().equals_exact(&sample()));
        let r = DateTimeOffset::parse_exact("Sat, 07 Mar 2026 11:35:09 GMT", "r").unwrap();
        assert_eq!((r.offset(), r.hour()), (TimeSpan::ZERO, 11));
        let u = DateTimeOffset::parse_exact("2026-03-07 11:35:09Z", "u").unwrap();
        assert_eq!(u.offset(), TimeSpan::ZERO);
        assert!(DateTimeOffset::parse_exact("x", "U").is_err());
        let err = DateTimeOffset::parse_exact("03-07 +01:00", "MM-dd zzz").unwrap_err();
        assert_eq!(
            err.message(),
            "There must be at least a partial date with a year present in the input string '03-07 +01:00'."
        );
        let err = DateTimeOffset::parse_exact("0001-01-01 +01:00", "yyyy-MM-dd zzz").unwrap_err();
        assert_eq!(
            err.message(),
            "The UTC representation of the date '0001-01-01 +01:00' falls outside the year range 1-9999."
        );
        assert_eq!(
            DateTimeOffset::parse_exact_multiple(
                "2026-03-07Z",
                &["yyyy-MM-ddTHH:mmK", "yyyy-MM-ddK"],
                DateTimeStyles::NONE
            )
            .unwrap()
            .offset(),
            TimeSpan::ZERO
        );
        assert_eq!(DateTimeOffset::try_parse_exact("2026", "yyyy-MM", DateTimeStyles::NONE).unwrap(), None);
        assert!(
            DateTimeOffset::try_parse_exact_multiple("2026", &["yyyy"], DateTimeStyles::ASSUME_UNIVERSAL)
                .unwrap()
                .is_some()
        );
        let (date, time, offset) = sample().deconstruct();
        assert_eq!((date.day(), time.minute(), offset), (7, 5, TimeSpan::from_hms(2, 30, 0)));
    }

    #[test]
    fn now_is_consistent() {
        let utc = DateTimeOffset::utc_now();
        assert_eq!(utc.offset(), TimeSpan::ZERO);
        let now = DateTimeOffset::now();
        assert!((now - utc).ticks().abs() < 10 * TimeSpan::TICKS_PER_SECOND);
        assert_eq!(now.offset(), TimeZoneInfo::local().get_utc_offset(now));
    }
}
