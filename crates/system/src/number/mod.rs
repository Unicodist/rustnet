//! `IFormattable`, `IParsable` and `INumberBase` for the primitive numeric
//! types: .NET's standard and custom numeric format strings and
//! `NumberStyles`-driven parsing.

pub(crate) mod buffer;
pub(crate) mod formatting;
pub(crate) mod parsing;

use crate::globalization::{IFormatProvider, NumberFormatInfo, NumberStyles};
use crate::{Exception, Result};
use parsing::{IntegerInfo, ParsedInteger, ParsingStatus};

/// `System.IFormattable` (and `ISpanFormattable`): formatting with a format
/// string and an optional [`IFormatProvider`].
///
/// Without a provider, values format with the invariant culture.
///
/// ```
/// use rustnet_system::IFormattable;
///
/// assert_eq!(1234.5678.to_string_format("N2")?, "1,234.57");
/// assert_eq!(255.to_string_format("X4")?, "00FF");
/// assert_eq!(0.256.to_string_format("P1")?, "25.6 %");
/// assert_eq!((-42).to_string_format("000;(000)")?, "(042)");
/// assert_eq!(1e21.to_string_format("R")?, "1E+21");
/// assert!(7.to_string_format("Q").is_err());
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
pub trait IFormattable {
    /// `ISpanFormattable.TryFormat(destination, out charsWritten, format, provider)`:
    /// appends the formatted value to `destination` without allocating a
    /// new string. Fails with `FormatException` for an invalid format.
    fn format_to(&self, destination: &mut String, format: &str, provider: Option<&dyn IFormatProvider>) -> Result<()>;

    /// `ToString(format, provider)`
    fn to_string_format_provider(&self, format: &str, provider: Option<&dyn IFormatProvider>) -> Result<String> {
        let mut s = String::new();
        self.format_to(&mut s, format, provider)?;
        Ok(s)
    }

    /// `ToString(format)` in the invariant culture.
    fn to_string_format(&self, format: &str) -> Result<String> {
        self.to_string_format_provider(format, None)
    }
}

/// References format like the value they point to, so `&x` and `x` are
/// interchangeable as composite-format arguments.
impl<T: IFormattable + ?Sized> IFormattable for &T {
    #[inline]
    fn format_to(&self, destination: &mut String, format: &str, provider: Option<&dyn IFormatProvider>) -> Result<()> {
        (**self).format_to(destination, format, provider)
    }
}

/// `Boolean.ToString(provider)`: `"True"` or `"False"`. The format string is
/// ignored, as `String.Format` ignores it for a `bool`.
impl IFormattable for bool {
    #[inline]
    fn format_to(
        &self,
        destination: &mut String,
        _format: &str,
        _provider: Option<&dyn IFormatProvider>,
    ) -> Result<()> {
        destination.push_str(if *self { "True" } else { "False" });
        Ok(())
    }
}

/// `System.IParsable<TSelf>`: parsing a string with an optional
/// [`IFormatProvider`].
///
/// ```
/// use rustnet_system::IParsable;
///
/// assert_eq!(i32::parse(" -42 ")?, -42);
/// assert_eq!(f64::parse("1,234.5e1")?, 12345.0);
/// assert_eq!(u8::try_parse("256"), None);
/// assert_eq!(i32::parse("12x").unwrap_err().message(), "The input string '12x' was not in a correct format.");
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
pub trait IParsable: Sized {
    /// `Parse(s, provider)`
    fn parse_provider(s: &str, provider: Option<&dyn IFormatProvider>) -> Result<Self>;

    /// `TryParse(s, provider, out result)`
    fn try_parse_provider(s: &str, provider: Option<&dyn IFormatProvider>) -> Option<Self> {
        Self::parse_provider(s, provider).ok()
    }

    /// `Parse(s)` in the invariant culture.
    fn parse(s: &str) -> Result<Self> {
        Self::parse_provider(s, None)
    }

    /// `TryParse(s, out result)` in the invariant culture.
    fn try_parse(s: &str) -> Option<Self> {
        Self::try_parse_provider(s, None)
    }
}

/// `System.Numerics.INumberBase<TSelf>`: parsing with [`NumberStyles`].
///
/// ```
/// use rustnet_system::INumberBase;
/// use rustnet_system::globalization::NumberStyles;
///
/// assert_eq!(i32::parse_styles("FF", NumberStyles::HEX_NUMBER)?, 255);
/// assert_eq!(i8::parse_styles("80", NumberStyles::HEX_NUMBER)?, -128);
/// assert_eq!(i32::parse_styles("(1,000)", NumberStyles::NUMBER | NumberStyles::ALLOW_PARENTHESES)?, -1000);
/// assert_eq!(f64::parse_styles("0x1.8p1", NumberStyles::HEX_FLOAT)?, 3.0);
/// assert_eq!(i32::parse_styles("1.5", NumberStyles::NUMBER).unwrap_err().kind().name(), "OverflowException");
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
///
/// `BigInteger` implements it too, and isn't `Copy`; ask for
/// `T: INumberBase + Copy` where that matters.
pub trait INumberBase: IParsable + IFormattable + Clone {
    /// `Parse(s, style, provider)`. Fails with `ArgumentException` for an
    /// invalid style combination, `FormatException` for malformed input and
    /// `OverflowException` when the value does not fit.
    fn parse_styles_provider(s: &str, styles: NumberStyles, provider: Option<&dyn IFormatProvider>) -> Result<Self>;

    /// `Parse(s, style)` in the invariant culture.
    fn parse_styles(s: &str, styles: NumberStyles) -> Result<Self> {
        Self::parse_styles_provider(s, styles, None)
    }

    /// `TryParse(s, style, provider, out result)`. Like .NET, an invalid
    /// style combination is still an error rather than `None`.
    fn try_parse_styles_provider(
        s: &str,
        styles: NumberStyles,
        provider: Option<&dyn IFormatProvider>,
    ) -> Result<Option<Self>>;

    /// `TryParse(s, style, out result)` in the invariant culture.
    fn try_parse_styles(s: &str, styles: NumberStyles) -> Result<Option<Self>> {
        Self::try_parse_styles_provider(s, styles, None)
    }
}

pub(crate) fn format_exception(s: &str) -> Exception {
    Exception::format(format!("The input string '{s}' was not in a correct format."))
}

pub(crate) fn status_exception(status: ParsingStatus, s: &str, overflow_message: &str) -> Exception {
    match status {
        ParsingStatus::Failed => format_exception(s),
        ParsingStatus::Overflow => Exception::overflow_with_message(overflow_message),
    }
}

macro_rules! integer_impl {
    ($($t:ty, $unsigned:ty, $signed:expr, $digits:expr, $overflow:expr;)*) => {$(
        impl IFormattable for $t {
            fn format_to(&self, destination: &mut String, format: &str, provider: Option<&dyn IFormatProvider>) -> Result<()> {
                let (is_negative, magnitude) = if $signed {
                    let wide = *self as i128;
                    (wide < 0, wide.unsigned_abs())
                } else {
                    (false, *self as u128)
                };
                let bits = (*self as $unsigned) as u128;
                formatting::format_integer(
                    destination,
                    is_negative,
                    magnitude,
                    bits,
                    format,
                    NumberFormatInfo::get_instance(provider),
                )
            }
        }

        impl IParsable for $t {
            fn parse_provider(s: &str, provider: Option<&dyn IFormatProvider>) -> Result<Self> {
                Self::parse_styles_provider(s, NumberStyles::INTEGER, provider)
            }

            fn try_parse_provider(s: &str, provider: Option<&dyn IFormatProvider>) -> Option<Self> {
                parse_integer::<$t>(s, NumberStyles::INTEGER, NumberFormatInfo::get_instance(provider)).ok()
            }
        }

        impl INumberBase for $t {
            fn parse_styles_provider(s: &str, styles: NumberStyles, provider: Option<&dyn IFormatProvider>) -> Result<Self> {
                styles.validate_integer()?;
                parse_integer::<$t>(s, styles, NumberFormatInfo::get_instance(provider))
                    .map_err(|status| status_exception(status, s, $overflow))
            }

            fn try_parse_styles_provider(
                s: &str,
                styles: NumberStyles,
                provider: Option<&dyn IFormatProvider>,
            ) -> Result<Option<Self>> {
                styles.validate_integer()?;
                Ok(parse_integer::<$t>(s, styles, NumberFormatInfo::get_instance(provider)).ok())
            }
        }

        impl IntegerParse for $t {
            const INFO: IntegerInfo = IntegerInfo {
                signed: $signed,
                bits: <$t>::BITS,
                max_digit_count: $digits,
                max_positive: <$t>::MAX as u128,
                max_negative: (<$t>::MIN as i128).unsigned_abs(),
            };
            fn from_parsed(parsed: ParsedInteger) -> Self {
                match parsed {
                    // Range-checked by the parser.
                    ParsedInteger::Magnitude { negative: false, magnitude } => magnitude as $t,
                    ParsedInteger::Magnitude { negative: true, magnitude } => (magnitude as $t).wrapping_neg(),
                    // Hex and binary digits are the two's-complement bit pattern.
                    ParsedInteger::Bits(bits) => bits as $unsigned as $t,
                }
            }
        }
    )*};
}

/// Per-type data for integer parsing.
trait IntegerParse: Sized + std::str::FromStr {
    const INFO: IntegerInfo;
    fn from_parsed(parsed: ParsedInteger) -> Self;
}

fn parse_integer<T: IntegerParse>(s: &str, styles: NumberStyles, info: &NumberFormatInfo) -> Result<T, ParsingStatus> {
    if parsing::std_fast_path_allowed(s, styles, info, false) {
        if let Ok(value) = s.parse::<T>() {
            return Ok(value);
        }
    }
    parsing::try_parse_integer(s, styles, info, T::INFO).map(T::from_parsed)
}

#[cfg(target_pointer_width = "64")]
const ISIZE_OVERFLOW: &str = "Value was either too large or too small for an Int64.";
#[cfg(not(target_pointer_width = "64"))]
const ISIZE_OVERFLOW: &str = "Value was either too large or too small for an Int32.";
#[cfg(target_pointer_width = "64")]
const USIZE_OVERFLOW: &str = "Value was either too large or too small for a UInt64.";
#[cfg(not(target_pointer_width = "64"))]
const USIZE_OVERFLOW: &str = "Value was either too large or too small for a UInt32.";

integer_impl! {
    i8, u8, true, 3, "Value was either too large or too small for a signed byte.";
    u8, u8, false, 3, "Value was either too large or too small for an unsigned byte.";
    i16, u16, true, 5, "Value was either too large or too small for an Int16.";
    u16, u16, false, 5, "Value was either too large or too small for a UInt16.";
    i32, u32, true, 10, "Value was either too large or too small for an Int32.";
    u32, u32, false, 10, "Value was either too large or too small for a UInt32.";
    i64, u64, true, 19, "Value was either too large or too small for an Int64.";
    u64, u64, false, 20, "Value was either too large or too small for a UInt64.";
    i128, u128, true, 39, "Value was either too large or too small for an Int128.";
    u128, u128, false, 39, "Value was either too large or too small for a UInt128.";
    isize, usize, true, (usize::MAX.ilog10() + 1) as i32, ISIZE_OVERFLOW;
    usize, usize, false, (usize::MAX.ilog10() + 1) as i32, USIZE_OVERFLOW;
}

macro_rules! float_impl {
    ($($t:ty;)*) => {$(
        impl IFormattable for $t {
            fn format_to(&self, destination: &mut String, format: &str, provider: Option<&dyn IFormatProvider>) -> Result<()> {
                formatting::format_float(destination, *self, format, NumberFormatInfo::get_instance(provider))
            }
        }

        impl IParsable for $t {
            /// `double.Parse(s, provider)`: `NumberStyles.Float | NumberStyles.AllowThousands`.
            fn parse_provider(s: &str, provider: Option<&dyn IFormatProvider>) -> Result<Self> {
                Self::parse_styles_provider(s, NumberStyles::FLOAT | NumberStyles::ALLOW_THOUSANDS, provider)
            }

            fn try_parse_provider(s: &str, provider: Option<&dyn IFormatProvider>) -> Option<Self> {
                parsing::try_parse_float::<$t>(
                    s,
                    NumberStyles::FLOAT | NumberStyles::ALLOW_THOUSANDS,
                    NumberFormatInfo::get_instance(provider),
                )
            }
        }

        impl INumberBase for $t {
            /// Values too large for the type parse as infinity, like .NET Core 3.0+.
            fn parse_styles_provider(s: &str, styles: NumberStyles, provider: Option<&dyn IFormatProvider>) -> Result<Self> {
                styles.validate_floating_point()?;
                parsing::try_parse_float::<$t>(s, styles, NumberFormatInfo::get_instance(provider))
                    .ok_or_else(|| format_exception(s))
            }

            fn try_parse_styles_provider(
                s: &str,
                styles: NumberStyles,
                provider: Option<&dyn IFormatProvider>,
            ) -> Result<Option<Self>> {
                styles.validate_floating_point()?;
                Ok(parsing::try_parse_float::<$t>(s, styles, NumberFormatInfo::get_instance(provider)))
            }
        }
    )*};
}

float_impl! { f32; f64; }

/// The number text engine, for `BigInteger` in rustnet-runtime-numerics,
/// which has no fixed number of digits. Not part of the public API.
#[doc(hidden)]
pub mod __private {
    use super::buffer::{NumberBuffer, NumberBufferKind};
    use super::{formatting, parsing};
    use crate::Result;
    use crate::globalization::{NumberFormatInfo, NumberStyles};

    /// Splits a standard format into its letter and precision (-1 when
    /// absent). The letter is 0 for a custom format.
    pub fn parse_format_specifier(format: &str) -> Result<(u8, i32)> {
        formatting::parse_format_specifier(format)
    }

    /// Formats an integer given as ASCII digits without leading zeros (none
    /// for zero) with a standard format other than `D`, `X` and `B`, or with
    /// the custom `format` when `specifier` is 0.
    pub fn format_digits(
        destination: &mut String,
        is_negative: bool,
        mut digits: Vec<u8>,
        (specifier, precision): (u8, i32),
        format: &str,
        info: &NumberFormatInfo,
    ) -> Result<()> {
        let digits_count = digits.len();
        let scale = i32::try_from(digits_count).map_err(|_| {
            crate::Exception::format("The value is too large to be represented by this format specifier.")
        })?;
        digits.push(0);
        let mut number = NumberBuffer {
            digits: &mut digits,
            digits_count,
            scale,
            is_negative,
            has_non_zero_tail: false,
            kind: NumberBufferKind::Integer,
        };
        if specifier != 0 {
            formatting::number_to_string(destination, &mut number, specifier, precision, info)
        } else {
            formatting::number_to_string_format(destination, &mut number, format, info);
            Ok(())
        }
    }

    /// Fails with `ArgumentException` for styles an integer can't have.
    pub fn validate_integer_styles(styles: NumberStyles) -> Result<()> {
        styles.validate_integer()
    }

    /// Whether `s` is an optional sign and ASCII digits that `styles` and
    /// `info` read as just that. A sign may still have no digits after it.
    pub fn is_plain_integer(s: &str, styles: NumberStyles, info: &NumberFormatInfo) -> bool {
        parsing::std_fast_path_allowed(s, styles, info, false)
    }

    /// Whether .NET's number parser skips `b` as whitespace.
    pub fn is_white(b: u8) -> bool {
        parsing::is_white(b as char)
    }

    /// A parsed decimal number: `0.digits * 10^scale`.
    pub struct Decimal {
        pub is_negative: bool,
        /// ASCII digits without leading zeros.
        pub digits: Vec<u8>,
        pub scale: i32,
    }

    /// Parses `s` with any styles but the hexadecimal and binary ones.
    pub fn parse_decimal(s: &str, styles: NumberStyles, info: &NumberFormatInfo) -> Option<Decimal> {
        let mut digits = vec![0; s.len() + 1];
        let mut number = NumberBuffer::new(NumberBufferKind::Integer, &mut digits);
        if !parsing::try_parse_number(s, styles, &mut number, info) {
            return None;
        }
        let (is_negative, scale, digits_count) = (number.is_negative, number.scale, number.digits_count);
        digits.truncate(digits_count);
        Some(Decimal { is_negative, digits, scale })
    }
}

#[cfg(test)]
mod tests;
