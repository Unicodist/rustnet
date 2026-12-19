//! `System.TimeSpan`: a time interval measured in 100-nanosecond ticks.

use crate::globalization::{IFormatProvider, TimeSpanStyles};
use crate::{Exception, Result, time_span_text};
use std::fmt;
use std::ops::{Add, AddAssign, Neg, Sub, SubAssign};
use std::str::FromStr;
use std::time::Duration;

/// A time interval, stored as a signed count of 100-nanosecond ticks.
///
/// ```
/// use rustnet_system::TimeSpan;
/// let t = TimeSpan::from_hms(1, 30, 0) + TimeSpan::from_minutes(15.0).unwrap();
/// assert_eq!(t.total_minutes(), 105.0);
/// assert_eq!(t.to_string(), "01:45:00");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct TimeSpan {
    ticks: i64,
}

impl TimeSpan {
    pub const TICKS_PER_MICROSECOND: i64 = 10;
    pub const TICKS_PER_MILLISECOND: i64 = 10_000;
    pub const TICKS_PER_SECOND: i64 = 10_000_000;
    pub const TICKS_PER_MINUTE: i64 = 600_000_000;
    pub const TICKS_PER_HOUR: i64 = 36_000_000_000;
    pub const TICKS_PER_DAY: i64 = 864_000_000_000;

    /// `TimeSpan.Zero`
    pub const ZERO: TimeSpan = TimeSpan { ticks: 0 };
    /// `TimeSpan.MaxValue`
    pub const MAX_VALUE: TimeSpan = TimeSpan { ticks: i64::MAX };
    /// `TimeSpan.MinValue`
    pub const MIN_VALUE: TimeSpan = TimeSpan { ticks: i64::MIN };

    /// `new TimeSpan(ticks)`
    pub const fn from_ticks(ticks: i64) -> Self {
        Self { ticks }
    }

    /// `new TimeSpan(hours, minutes, seconds)`
    pub const fn from_hms(hours: i64, minutes: i64, seconds: i64) -> Self {
        Self::from_ticks(
            hours * Self::TICKS_PER_HOUR + minutes * Self::TICKS_PER_MINUTE + seconds * Self::TICKS_PER_SECOND,
        )
    }

    /// `new TimeSpan(days, hours, minutes, seconds)`
    pub const fn from_dhms(days: i64, hours: i64, minutes: i64, seconds: i64) -> Self {
        Self::from_ticks(days * Self::TICKS_PER_DAY + Self::from_hms(hours, minutes, seconds).ticks)
    }

    /// `new TimeSpan(days, hours, minutes, seconds, milliseconds)`
    pub const fn from_dhms_ms(days: i64, hours: i64, minutes: i64, seconds: i64, milliseconds: i64) -> Self {
        Self::from_ticks(
            Self::from_dhms(days, hours, minutes, seconds).ticks + milliseconds * Self::TICKS_PER_MILLISECOND,
        )
    }

    /// .NET's `IntervalFromDoubleTicks`: rejects NaN and out-of-range tick
    /// counts with `OverflowException`. `2^63` (which is what `i64::MAX`
    /// rounds to as an `f64`) maps to `MAX_VALUE`. Fractions are truncated.
    fn from_float_ticks(ticks: f64) -> Result<Self> {
        const TWO_POW_63: f64 = 9_223_372_036_854_775_808.0;
        if ticks.is_nan() || !(-TWO_POW_63..=TWO_POW_63).contains(&ticks) {
            return Err(Self::overflow());
        }
        if ticks == TWO_POW_63 {
            return Ok(Self::MAX_VALUE);
        }
        Ok(Self::from_ticks(ticks as i64))
    }

    fn nan_argument(param: &str) -> Exception {
        Exception::argument(param, "TimeSpan does not accept floating point Not-a-Number values.")
    }

    fn overflow() -> Exception {
        Exception::of_kind(
            crate::ExceptionKind::OverflowException,
            "TimeSpan overflowed because the duration is too long.",
        )
    }

    /// .NET's `Interval(value, scale)`: NaN is an argument error, the product
    /// is truncated to whole ticks.
    fn from_units(value: f64, ticks_per_unit: i64) -> Result<Self> {
        if value.is_nan() {
            return Err(Self::nan_argument("value"));
        }
        Self::from_float_ticks(value * ticks_per_unit as f64)
    }

    /// `TimeSpan.FromDays(value)`
    ///
    /// Fails with `ArgumentException` for NaN and `OverflowException` when
    /// the result is outside `MIN_VALUE..=MAX_VALUE`.
    pub fn from_days(value: f64) -> Result<Self> {
        Self::from_units(value, Self::TICKS_PER_DAY)
    }
    /// `TimeSpan.FromHours(value)`
    ///
    /// Fails with `ArgumentException` for NaN and `OverflowException` when
    /// the result is outside `MIN_VALUE..=MAX_VALUE`.
    pub fn from_hours(value: f64) -> Result<Self> {
        Self::from_units(value, Self::TICKS_PER_HOUR)
    }
    /// `TimeSpan.FromMinutes(value)`
    ///
    /// Fails with `ArgumentException` for NaN and `OverflowException` when
    /// the result is outside `MIN_VALUE..=MAX_VALUE`.
    pub fn from_minutes(value: f64) -> Result<Self> {
        Self::from_units(value, Self::TICKS_PER_MINUTE)
    }
    /// `TimeSpan.FromSeconds(value)`
    ///
    /// Fails with `ArgumentException` for NaN and `OverflowException` when
    /// the result is outside `MIN_VALUE..=MAX_VALUE`.
    pub fn from_seconds(value: f64) -> Result<Self> {
        Self::from_units(value, Self::TICKS_PER_SECOND)
    }
    /// `TimeSpan.FromMilliseconds(value)`
    ///
    /// Fails with `ArgumentException` for NaN and `OverflowException` when
    /// the result is outside `MIN_VALUE..=MAX_VALUE`.
    pub fn from_milliseconds(value: f64) -> Result<Self> {
        Self::from_units(value, Self::TICKS_PER_MILLISECOND)
    }

    /// `Ticks`
    pub const fn ticks(&self) -> i64 {
        self.ticks
    }
    /// `Days` component
    pub const fn days(&self) -> i64 {
        self.ticks / Self::TICKS_PER_DAY
    }
    /// `Hours` component (0..=23, signed like the span)
    pub const fn hours(&self) -> i64 {
        (self.ticks / Self::TICKS_PER_HOUR) % 24
    }
    /// `Minutes` component
    pub const fn minutes(&self) -> i64 {
        (self.ticks / Self::TICKS_PER_MINUTE) % 60
    }
    /// `Seconds` component
    pub const fn seconds(&self) -> i64 {
        (self.ticks / Self::TICKS_PER_SECOND) % 60
    }
    /// `Milliseconds` component
    pub const fn milliseconds(&self) -> i64 {
        (self.ticks / Self::TICKS_PER_MILLISECOND) % 1000
    }
    /// `TotalDays`
    pub fn total_days(&self) -> f64 {
        self.ticks as f64 / Self::TICKS_PER_DAY as f64
    }
    /// `TotalHours`
    pub fn total_hours(&self) -> f64 {
        self.ticks as f64 / Self::TICKS_PER_HOUR as f64
    }
    /// `TotalMinutes`
    pub fn total_minutes(&self) -> f64 {
        self.ticks as f64 / Self::TICKS_PER_MINUTE as f64
    }
    /// `TotalSeconds`
    pub fn total_seconds(&self) -> f64 {
        self.ticks as f64 / Self::TICKS_PER_SECOND as f64
    }
    /// `TotalMilliseconds`
    pub fn total_milliseconds(&self) -> f64 {
        self.ticks as f64 / Self::TICKS_PER_MILLISECOND as f64
    }

    /// `Duration()`: the absolute value. Fails with `OverflowException` for `MinValue`.
    pub fn duration(&self) -> Result<TimeSpan> {
        self.ticks.checked_abs().map(Self::from_ticks).ok_or_else(|| {
            Exception::of_kind(
                crate::ExceptionKind::OverflowException,
                "The duration cannot be returned for TimeSpan.MinValue because the absolute value of TimeSpan.MinValue exceeds the value of TimeSpan.MaxValue.",
            )
        })
    }

    /// `Negate()`: fails with `OverflowException` for `MinValue`.
    pub fn negate(&self) -> Result<TimeSpan> {
        self.ticks.checked_neg().map(Self::from_ticks).ok_or_else(|| {
            Exception::of_kind(
                crate::ExceptionKind::OverflowException,
                "Negating the minimum value of a twos complement number is invalid.",
            )
        })
    }

    /// `Add(ts)`: fails with `OverflowException`.
    pub fn checked_add(&self, other: TimeSpan) -> Result<TimeSpan> {
        self.ticks.checked_add(other.ticks).map(Self::from_ticks).ok_or_else(Self::overflow)
    }

    /// `Subtract(ts)`: fails with `OverflowException`.
    pub fn checked_sub(&self, other: TimeSpan) -> Result<TimeSpan> {
        self.ticks.checked_sub(other.ticks).map(Self::from_ticks).ok_or_else(Self::overflow)
    }

    /// `Multiply(factor)`: fails with `ArgumentException` for NaN and
    /// `OverflowException` when the result is out of range.
    pub fn multiply(&self, factor: f64) -> Result<TimeSpan> {
        if factor.is_nan() {
            return Err(Self::nan_argument("factor"));
        }
        // .NET rounds with Math.Round (ties to even) before converting.
        Self::from_float_ticks((self.ticks as f64 * factor).round_ties_even())
    }

    /// `Divide(divisor)`: like .NET, a NaN divisor is an `ArgumentException`
    /// and an infinite or NaN result (such as dividing by zero) is an
    /// `OverflowException`.
    pub fn divide(&self, divisor: f64) -> Result<TimeSpan> {
        if divisor.is_nan() {
            return Err(Self::nan_argument("divisor"));
        }
        Self::from_float_ticks((self.ticks as f64 / divisor).round_ties_even())
    }

    /// `Divide(ts)`: the ratio of two spans.
    pub fn divide_by(&self, other: TimeSpan) -> f64 {
        self.ticks as f64 / other.ticks as f64
    }

    /// `TimeSpan.Parse(s)`: the invariant `c` form `[-][d.]hh:mm[:ss[.fffffff]]`,
    /// the `g`/`G` form `[-][d:]h:mm[:ss[.FFFFFFF]]`, or a whole number of
    /// days, with surrounding white space. Fails with `FormatException`, or
    /// `OverflowException` when a component is out of range.
    pub fn parse(s: &str) -> Result<TimeSpan> {
        Self::parse_with_provider(s, None)
    }

    /// `TimeSpan.TryParse(s, out result)`
    pub fn try_parse(s: &str) -> Option<TimeSpan> {
        time_span_text::parse(s, None).ok()
    }

    /// `TimeSpan.Parse(s, provider)`: the `g`/`G` forms use the provider's
    /// decimal separator.
    pub fn parse_with_provider(s: &str, provider: Option<&dyn IFormatProvider>) -> Result<TimeSpan> {
        time_span_text::parse(s, provider).map_err(|f| f.into_exception(s))
    }

    /// `TimeSpan.TryParse(s, provider, out result)`
    pub fn try_parse_with_provider(s: &str, provider: Option<&dyn IFormatProvider>) -> Option<TimeSpan> {
        time_span_text::parse(s, provider).ok()
    }

    /// `TimeSpan.ParseExact(s, format, CultureInfo.InvariantCulture)`:
    /// `format` is `c`, `g`, `G` or a custom format such as `hh\:mm\:ss`.
    ///
    /// ```
    /// use rustnet_system::TimeSpan;
    ///
    /// let t = TimeSpan::parse_exact("1:02:03:04.5", "G")?;
    /// assert_eq!(t, TimeSpan::from_dhms_ms(1, 2, 3, 4, 500));
    /// assert_eq!(TimeSpan::parse_exact("17h 05m", "hh'h 'mm'm'")?, TimeSpan::from_hms(17, 5, 0));
    /// assert!(TimeSpan::parse_exact("1:02", "c").is_ok());
    /// assert!(TimeSpan::parse_exact("1.02:03", "g").is_err());
    /// # Ok::<(), rustnet_system::Exception>(())
    /// ```
    pub fn parse_exact(s: &str, format: &str) -> Result<TimeSpan> {
        Self::parse_exact_with_provider(s, format, None, TimeSpanStyles::None)
    }

    /// `TimeSpan.ParseExact(s, format, provider, styles)`.
    /// [`TimeSpanStyles::AssumeNegative`] negates the result of a custom format.
    pub fn parse_exact_styles(s: &str, format: &str, styles: TimeSpanStyles) -> Result<TimeSpan> {
        Self::parse_exact_with_provider(s, format, None, styles)
    }

    /// `TimeSpan.ParseExact(s, format, provider, styles)` with a provider.
    pub fn parse_exact_with_provider(
        s: &str,
        format: &str,
        provider: Option<&dyn IFormatProvider>,
        styles: TimeSpanStyles,
    ) -> Result<TimeSpan> {
        time_span_text::parse_exact(s, format, provider, styles).map_err(|f| f.into_exception(s))
    }

    /// `TimeSpan.TryParseExact(s, format, provider, out result)`
    pub fn try_parse_exact(s: &str, format: &str) -> Option<TimeSpan> {
        time_span_text::parse_exact(s, format, None, TimeSpanStyles::None).ok()
    }

    /// `TimeSpan.TryParseExact(s, format, provider, styles, out result)`
    pub fn try_parse_exact_styles(s: &str, format: &str, styles: TimeSpanStyles) -> Option<TimeSpan> {
        time_span_text::parse_exact(s, format, None, styles).ok()
    }

    /// `TimeSpan.ParseExact(s, formats, provider, styles)`: the first format
    /// that matches wins.
    pub fn parse_exact_multiple(s: &str, formats: &[&str], styles: TimeSpanStyles) -> Result<TimeSpan> {
        time_span_text::parse_exact_multiple(s, formats, None, styles).map_err(|f| f.into_exception(s))
    }

    /// `TimeSpan.TryParseExact(s, formats, provider, styles, out result)`
    pub fn try_parse_exact_multiple(s: &str, formats: &[&str], styles: TimeSpanStyles) -> Option<TimeSpan> {
        time_span_text::parse_exact_multiple(s, formats, None, styles).ok()
    }
}

impl crate::IFormattable for TimeSpan {
    /// `TimeSpan.ToString(format, provider)`: `c` (also `t`, `T` or empty),
    /// `g`, `G`, or a custom format of `d`, `h`, `m`, `s`, `f`, `F`, quoted
    /// literals and `\` escapes.
    ///
    /// ```
    /// use rustnet_system::{IFormattable, TimeSpan};
    ///
    /// let t = TimeSpan::from_dhms_ms(1, 2, 3, 4, 500);
    /// assert_eq!(t.to_string_format("c")?, "1.02:03:04.5000000");
    /// assert_eq!(t.to_string_format("g")?, "1:2:03:04.5");
    /// assert_eq!(t.to_string_format("G")?, "1:02:03:04.5000000");
    /// assert_eq!(t.to_string_format(r"d\.hh\:mm")?, "1.02:03");
    /// assert_eq!(t.to_string_format("%h")?, "2");
    /// # Ok::<(), rustnet_system::Exception>(())
    /// ```
    fn format_to(&self, destination: &mut String, format: &str, provider: Option<&dyn IFormatProvider>) -> Result<()> {
        time_span_text::format(destination, *self, format, provider)
    }
}

impl crate::IParsable for TimeSpan {
    fn parse_provider(s: &str, provider: Option<&dyn IFormatProvider>) -> Result<Self> {
        TimeSpan::parse_with_provider(s, provider)
    }

    fn try_parse_provider(s: &str, provider: Option<&dyn IFormatProvider>) -> Option<Self> {
        TimeSpan::try_parse_with_provider(s, provider)
    }
}

impl fmt::Display for TimeSpan {
    /// The constant (`c`) format: `[-][d.]hh:mm:ss[.fffffff]`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut s = String::with_capacity(26);
        let _ = time_span_text::format(&mut s, *self, "c", None);
        f.write_str(&s)
    }
}

impl FromStr for TimeSpan {
    type Err = Exception;
    fn from_str(s: &str) -> Result<Self> {
        Self::parse(s)
    }
}

/// Operators panic with the .NET `OverflowException` message on overflow,
/// because operator traits cannot return a `Result`. Use
/// [`TimeSpan::checked_add`] / [`TimeSpan::checked_sub`] / [`TimeSpan::negate`]
/// to handle overflow.
impl Add for TimeSpan {
    type Output = TimeSpan;
    fn add(self, rhs: TimeSpan) -> TimeSpan {
        self.checked_add(rhs).unwrap_or_else(|e| panic!("{e}"))
    }
}
impl Sub for TimeSpan {
    type Output = TimeSpan;
    fn sub(self, rhs: TimeSpan) -> TimeSpan {
        self.checked_sub(rhs).unwrap_or_else(|e| panic!("{e}"))
    }
}
impl AddAssign for TimeSpan {
    fn add_assign(&mut self, rhs: TimeSpan) {
        *self = *self + rhs;
    }
}
impl SubAssign for TimeSpan {
    fn sub_assign(&mut self, rhs: TimeSpan) {
        *self = *self - rhs;
    }
}
impl Neg for TimeSpan {
    type Output = TimeSpan;
    fn neg(self) -> TimeSpan {
        Self::from_ticks(
            self.ticks.checked_neg().expect("Negating the minimum value of a twos complement number is invalid."),
        )
    }
}

impl From<Duration> for TimeSpan {
    /// Truncates to whole ticks and saturates at `MAX_VALUE`.
    fn from(d: Duration) -> Self {
        Self::from_ticks((d.as_nanos() / 100).min(i64::MAX as u128) as i64)
    }
}

impl TryFrom<TimeSpan> for Duration {
    type Error = Exception;
    /// Fails with `ArgumentOutOfRangeException` for negative spans.
    fn try_from(t: TimeSpan) -> Result<Duration> {
        if t.ticks < 0 {
            return Err(Exception::argument_out_of_range(
                "value",
                "A negative TimeSpan cannot be converted to a Duration.",
            ));
        }
        let ticks = t.ticks as u64;
        let per_second = TimeSpan::TICKS_PER_SECOND as u64;
        Ok(Duration::new(ticks / per_second, (ticks % per_second * 100) as u32))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn components() {
        let t = TimeSpan::from_dhms_ms(2, 3, 4, 5, 678);
        assert_eq!((t.days(), t.hours(), t.minutes(), t.seconds(), t.milliseconds()), (2, 3, 4, 5, 678));
        assert_eq!(t.to_string(), "2.03:04:05.6780000");
    }

    #[test]
    fn negative_and_ops() {
        let t = TimeSpan::from_hms(1, 0, 0) - TimeSpan::from_hms(2, 30, 0);
        assert_eq!(t.to_string(), "-01:30:00");
        assert_eq!(t.duration().unwrap(), TimeSpan::from_minutes(90.0).unwrap());
        assert_eq!(-t, TimeSpan::from_minutes(90.0).unwrap());
        assert!(TimeSpan::MIN_VALUE.duration().is_err());
        assert!(TimeSpan::MAX_VALUE.checked_add(TimeSpan::from_ticks(1)).is_err());
    }

    #[test]
    fn parse_roundtrip() {
        for s in ["00:00:00", "01:45:00", "2.03:04:05.6780000", "-01:30:00", "00:00:00.0000001"] {
            assert_eq!(TimeSpan::parse(s).unwrap().to_string(), s);
        }
        assert_eq!(TimeSpan::parse("3").unwrap(), TimeSpan::from_days(3.0).unwrap());
        assert_eq!(TimeSpan::parse("10:20").unwrap(), TimeSpan::from_hms(10, 20, 0));
        // .NET reads an out-of-range first component of hh:mm:ss as days.
        assert_eq!(TimeSpan::parse("25:00:00").unwrap(), TimeSpan::from_dhms(25, 0, 0, 0));
        assert!(TimeSpan::parse("abc").is_err());
        assert_eq!(TimeSpan::try_parse("1:2:3:4"), Some(TimeSpan::from_dhms(1, 2, 3, 4)));
    }

    #[test]
    fn float_inputs_are_validated() {
        use crate::ExceptionKind;
        assert_eq!(TimeSpan::from_days(f64::NAN).unwrap_err().kind(), &ExceptionKind::ArgumentException);
        assert_eq!(TimeSpan::from_days(1e20).unwrap_err().kind(), &ExceptionKind::OverflowException);
        assert_eq!(TimeSpan::from_seconds(f64::NEG_INFINITY).unwrap_err().kind(), &ExceptionKind::OverflowException);
        assert_eq!(TimeSpan::from_milliseconds(1.5).unwrap().ticks(), 15_000);
        let t = TimeSpan::from_hms(1, 0, 0);
        assert_eq!(t.multiply(1.5).unwrap(), TimeSpan::from_minutes(90.0).unwrap());
        assert!(t.multiply(f64::NAN).is_err());
        assert!(TimeSpan::MAX_VALUE.multiply(2.0).is_err());
        assert_eq!(t.divide(4.0).unwrap(), TimeSpan::from_minutes(15.0).unwrap());
        assert_eq!(t.divide(0.0).unwrap_err().kind(), &ExceptionKind::OverflowException);
        assert_eq!(TimeSpan::ZERO.divide(0.0).unwrap_err().kind(), &ExceptionKind::OverflowException);
        assert_eq!(TimeSpan::ZERO.multiply(f64::INFINITY).unwrap_err().kind(), &ExceptionKind::OverflowException);
        assert_eq!(t.divide(f64::NAN).unwrap_err().param_name(), Some("divisor"));
        assert_eq!(TimeSpan::MAX_VALUE.multiply(1.0).unwrap(), TimeSpan::MAX_VALUE);
        assert_eq!(TimeSpan::MAX_VALUE.divide(1.0).unwrap(), TimeSpan::MAX_VALUE);
        assert_eq!(TimeSpan::from_days(TimeSpan::MAX_VALUE.total_days()).unwrap(), TimeSpan::MAX_VALUE);
        assert_eq!(TimeSpan::MIN_VALUE.multiply(1.0).unwrap(), TimeSpan::MIN_VALUE);
        // Rounding matches .NET: From* truncates, Multiply/Divide round half to even.
        assert_eq!(TimeSpan::from_milliseconds(0.00005).unwrap().ticks(), 0);
        assert_eq!(TimeSpan::from_ticks(1).multiply(0.5).unwrap().ticks(), 0);
        assert_eq!(TimeSpan::from_ticks(3).multiply(0.5).unwrap().ticks(), 2);
        assert_eq!(t.divide_by(TimeSpan::from_hms(0, 30, 0)), 2.0);
        assert!(TimeSpan::MIN_VALUE.negate().is_err());
    }

    #[test]
    fn huge_span_converts_to_duration() {
        let d = Duration::try_from(TimeSpan::MAX_VALUE).unwrap();
        assert_eq!(d.as_secs(), (i64::MAX / TimeSpan::TICKS_PER_SECOND) as u64);
        assert_eq!(d.subsec_nanos(), 477_580_700);
        assert!(Duration::try_from(TimeSpan::from_ticks(-1)).is_err());
    }

    #[test]
    fn duration_conversion() {
        let t: TimeSpan = Duration::from_millis(1500).into();
        assert_eq!(t.total_seconds(), 1.5);
        let d: Duration = t.try_into().unwrap();
        assert_eq!(d, Duration::from_millis(1500));
    }
}
