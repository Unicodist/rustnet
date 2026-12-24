//! Parsing with `NumberStyles` and formatting with .NET's format strings
//! (`Number.Formatting.cs`, `Number.Parsing.cs`).

use super::{Decimal, MAX_MANTISSA, MAX_SCALE, OVERFLOW};
use crate::globalization::{IFormatProvider, NumberFormatInfo, NumberStyles};
use crate::number::buffer::{NumberBuffer, NumberBufferKind};
use crate::number::parsing::ParsingStatus;
use crate::number::{formatting, parsing, status_exception};
use crate::{Exception, IFormattable, INumberBase, IParsable, Result};
use std::fmt;
use std::str::FromStr;

/// `DecimalNumberBufferLength`: 29 digits, one for rounding and the
/// terminator.
const NUMBER_BUFFER_LENGTH: usize = 31;

/// The text of a non-negative decimal: up to 29 digits with a point, or 28
/// after `0.`.
struct Digits {
    buffer: [u8; 40],
    start: usize,
}

impl Digits {
    /// Writes the invariant form without a sign.
    #[inline]
    fn new(value: Decimal) -> Self {
        let mut buffer = [0; 40];
        let mut start = formatting::u128_to_ascii(value.mantissa(), &mut buffer);
        let scale = value.scale_bits() as usize;
        if scale != 0 {
            // At least one digit before the point.
            let wanted = buffer.len() - scale - 1;
            while start > wanted {
                start -= 1;
                buffer[start] = b'0';
            }
            buffer.copy_within(start..=wanted, start - 1);
            buffer[wanted] = b'.';
            start -= 1;
        }
        Self { buffer, start }
    }

    #[inline]
    fn as_str(&self) -> &str {
        std::str::from_utf8(&self.buffer[self.start..]).unwrap_or_default()
    }
}

impl Decimal {
    /// Passes the invariant `ToString()` to `f` without allocating.
    #[cfg(feature = "serde")]
    pub(crate) fn with_text<R>(&self, f: impl FnOnce(&str) -> R) -> R {
        let mut digits = Digits::new(*self);
        if self.is_negative() && !self.is_zero() {
            digits.start -= 1;
            digits.buffer[digits.start] = b'-';
        }
        f(digits.as_str())
    }
}

/// `Decimal.ToString(format, provider)`: the standard formats `C`, `E`, `F`,
/// `G`, `N`, `P` and `R`, and custom ones.
///
/// Without a precision, `G` keeps the trailing zeros of the value and never
/// uses an exponent.
///
/// ```
/// use rustnet_system::{IFormattable, decimal};
///
/// let value = decimal!(-1234.5600);
/// assert_eq!(value.to_string_format("")?, "-1234.5600");
/// assert_eq!(value.to_string_format("G29")?, "-1234.56");
/// assert_eq!(value.to_string_format("N1")?, "-1,234.6");
/// assert_eq!(value.to_string_format("#,##0.00;(#,##0.00)")?, "(1,234.56)");
/// assert_eq!(decimal!(0.075).to_string_format("P1")?, "7.5 %");
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
impl IFormattable for Decimal {
    fn format_to(&self, destination: &mut String, format: &str, provider: Option<&dyn IFormatProvider>) -> Result<()> {
        let info = NumberFormatInfo::get_instance(provider);
        if format.is_empty() || matches!(format, "G" | "g") {
            if self.is_negative() && !self.is_zero() {
                destination.push_str(info.negative_sign());
            }
            let digits = Digits::new(*self);
            let text = digits.as_str();
            match text.split_once('.').filter(|_| info.number_decimal_separator() != ".") {
                Some((integer, fraction)) => {
                    destination.push_str(integer);
                    destination.push_str(info.number_decimal_separator());
                    destination.push_str(fraction);
                }
                None => destination.push_str(text),
            }
            return Ok(());
        }

        let (specifier, precision) = formatting::parse_format_specifier(format)?;
        let mut storage = [0; NUMBER_BUFFER_LENGTH];
        let mut number = NumberBuffer::new(NumberBufferKind::Decimal, &mut storage);
        number.set_u128(self.mantissa());
        number.scale -= self.scale_bits() as i32;
        number.is_negative = self.is_negative();
        if specifier != 0 {
            formatting::number_to_string(destination, &mut number, specifier, precision, info)
        } else {
            formatting::number_to_string_format(destination, &mut number, format, info);
            Ok(())
        }
    }
}

/// `ToString()` in the invariant culture. A precision (`{:.2}`) rounds
/// midpoints away from zero and pads with zeros, like the format `F2`.
impl fmt::Display for Decimal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Some(precision) = f.precision() else {
            return f.pad_integral(!self.is_negative() || self.is_zero(), "", Digits::new(*self).as_str());
        };
        let digits = u32::try_from(precision).unwrap_or(u32::MAX);
        let rounded = super::arithmetic::round_to(*self, digits, crate::MidpointRounding::AwayFromZero);
        let non_negative = !rounded.is_negative() || rounded.is_zero();
        let missing = precision - (rounded.scale_bits() as usize).min(precision);
        let text = Digits::new(rounded);
        if missing == 0 {
            return f.pad_integral(non_negative, "", text.as_str());
        }
        let mut padded = String::with_capacity(text.as_str().len() + 1 + missing);
        padded.push_str(text.as_str());
        if rounded.scale_bits() == 0 {
            padded.push('.');
        }
        padded.extend(std::iter::repeat_n('0', missing));
        f.pad_integral(non_negative, "", &padded)
    }
}

impl fmt::Debug for Decimal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

/// `[+-]digits[.digits]` with at most 28 digits, which always fits. The
/// caller has checked that `styles` and `info` read it that way.
#[inline]
fn parse_plain(s: &str) -> Option<Decimal> {
    let bytes = s.as_bytes();
    let (negative, digits) = match bytes {
        [b'-', rest @ ..] => (true, rest),
        [b'+', rest @ ..] => (false, rest),
        _ => (false, bytes),
    };
    let (mut high, mut low) = (0u64, 0u64);
    let mut count = 0;
    let mut point = None;
    for &b in digits {
        if b.is_ascii_digit() {
            // Two halves of up to 19 and 9 digits, to stay in 64 bits.
            if count < 19 {
                high = high * 10 + u64::from(b - b'0');
            } else {
                low = low * 10 + u64::from(b - b'0');
            }
            count += 1;
            if count > MAX_SCALE {
                return None;
            }
        } else if b == b'.' && point.is_none() {
            point = Some(count);
        } else {
            return None;
        }
    }
    if count == 0 {
        return None;
    }
    let scale = point.map_or(0, |point| count - point);
    let mantissa = if count <= 19 {
        u128::from(high)
    } else {
        u128::from(high) * super::arithmetic::POW10[count as usize - 19] + u128::from(low)
    };
    Some(Decimal::from_mantissa(mantissa, scale, negative))
}

fn parse(s: &str, styles: NumberStyles, info: &NumberFormatInfo) -> Result<Decimal, ParsingStatus> {
    if parsing::std_fast_path_allowed(s, styles, info, true) {
        if let Some(value) = parse_plain(s) {
            return Ok(value);
        }
    }
    let mut storage = [0; NUMBER_BUFFER_LENGTH];
    let mut number = NumberBuffer::new(NumberBufferKind::Decimal, &mut storage);
    if !parsing::try_parse_number(s, styles, &mut number, info) {
        return Err(ParsingStatus::Failed);
    }
    from_number(&number).ok_or(ParsingStatus::Overflow)
}

/// `TryNumberToDecimal`: rounds half to even to the digits that fit. `None`
/// when the number is out of range.
fn from_number(number: &NumberBuffer<'_>) -> Option<Decimal> {
    let negative = number.is_negative;
    // The number of digits before the decimal point.
    let mut exponent = number.scale;
    if number.digits_count == 0 {
        // `0.00` keeps its scale.
        let scale = exponent.saturating_neg().clamp(0, MAX_SCALE as i32);
        return Some(Decimal::from_mantissa(0, scale as u32, negative));
    }
    if exponent > 29 {
        return None;
    }

    let mut mantissa = 0u128;
    let mut next = 0;
    // Zeros the text leaves out count before the decimal point only.
    while exponent > -(MAX_SCALE as i32) && (exponent > 0 || next < number.digits_count) {
        let digit = u128::from(number.dig(next).saturating_sub(b'0'));
        let appended = mantissa * 10 + digit;
        if appended > MAX_MANTISSA {
            break;
        }
        mantissa = appended;
        exponent -= 1;
        next += 1;
    }

    let dropped = number.dig(next);
    let tail = || {
        let rest = number.digits.get(next + 1..number.digits_count).unwrap_or_default();
        number.has_non_zero_tail || rest.iter().any(|&digit| digit != b'0')
    };
    if dropped > b'5' || (dropped == b'5' && (mantissa & 1 != 0 || tail())) {
        mantissa += 1;
        if mantissa > MAX_MANTISSA {
            // 2^96 ends in 6, which rounds up.
            mantissa = mantissa / 10 + 1;
            exponent += 1;
        }
    }
    if exponent > 0 {
        return None;
    }
    if exponent < -(MAX_SCALE as i32) {
        // Too small for even the last decimal place.
        return Some(Decimal::from_mantissa(0, MAX_SCALE, negative));
    }
    Some(Decimal::from_mantissa(mantissa, exponent.unsigned_abs(), negative))
}

impl Decimal {
    fn validate_styles(styles: NumberStyles) -> Result<()> {
        styles.validate_decimal()
    }

    fn parse_error(status: ParsingStatus, s: &str) -> Exception {
        status_exception(status, s, OVERFLOW)
    }
}

/// `Decimal.Parse(s, provider)` with `NumberStyles.Number`: white space, a
/// sign on either side, a decimal point and thousands separators.
///
/// Trailing zeros count towards the [`scale`](Decimal::scale). Digits beyond
/// the 28 or 29 that fit are rounded half to even.
impl IParsable for Decimal {
    fn parse_provider(s: &str, provider: Option<&dyn IFormatProvider>) -> Result<Self> {
        parse(s, NumberStyles::NUMBER, NumberFormatInfo::get_instance(provider))
            .map_err(|status| Self::parse_error(status, s))
    }

    fn try_parse_provider(s: &str, provider: Option<&dyn IFormatProvider>) -> Option<Self> {
        parse(s, NumberStyles::NUMBER, NumberFormatInfo::get_instance(provider)).ok()
    }
}

impl INumberBase for Decimal {
    fn parse_styles_provider(s: &str, styles: NumberStyles, provider: Option<&dyn IFormatProvider>) -> Result<Self> {
        Self::validate_styles(styles)?;
        parse(s, styles, NumberFormatInfo::get_instance(provider)).map_err(|status| Self::parse_error(status, s))
    }

    fn try_parse_styles_provider(
        s: &str,
        styles: NumberStyles,
        provider: Option<&dyn IFormatProvider>,
    ) -> Result<Option<Self>> {
        Self::validate_styles(styles)?;
        Ok(parse(s, styles, NumberFormatInfo::get_instance(provider)).ok())
    }
}

/// `Decimal.Parse(s)`
impl FromStr for Decimal {
    type Err = Exception;
    fn from_str(s: &str) -> Result<Self> {
        Self::parse(s)
    }
}
