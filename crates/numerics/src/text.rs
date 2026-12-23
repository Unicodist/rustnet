//! Parsing with `NumberStyles` and formatting with .NET's format strings
//! (`Number.BigInteger.cs`).

use crate::big_integer::{BigInteger, Magnitude};
use crate::limbs::{self, CHUNK_DIGITS, LIMB_BITS};
use rustnet_system::__private_number as number;
use rustnet_system::globalization::{IFormatProvider, NumberFormatInfo, NumberStyles};
use rustnet_system::{Exception, IFormattable, INumberBase, IParsable, Result};
use std::fmt;
use std::str::FromStr;

/// `BigInteger.ToString(format, provider)`: the standard formats `C`, `D`,
/// `E`, `F`, `G`, `N`, `P`, `R`, `X` and `B`, and custom ones, with every
/// digit kept.
///
/// `X` and `B` write the two's complement form, with a leading zero where a
/// positive number would read as a negative one.
///
/// ```
/// use rustnet_runtime_numerics::BigInteger;
/// use rustnet_system::IFormattable;
///
/// let value = BigInteger::new(10).pow(20)? + 255;
/// assert_eq!(value.to_string_format("N0")?, "100,000,000,000,000,000,255");
/// assert_eq!(value.to_string_format("E3")?, "1.000E+020");
/// assert_eq!(BigInteger::new(255).to_string_format("X")?, "0FF");
/// assert_eq!(BigInteger::new(-1).to_string_format("X4")?, "FFFF");
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
impl IFormattable for BigInteger {
    fn format_to(&self, destination: &mut String, format: &str, provider: Option<&dyn IFormatProvider>) -> Result<()> {
        let info = NumberFormatInfo::get_instance(provider);
        let (specifier, precision) = number::parse_format_specifier(format)?;
        match specifier {
            b'D' | b'd' | b'G' | b'g' | b'R' | b'r' => {
                if self.negative {
                    destination.push_str(info.negative_sign());
                }
                let mut digits = Vec::new();
                push_digits(&mut digits, self);
                let missing = usize::try_from(precision).unwrap_or(0).max(1).saturating_sub(digits.len());
                destination.reserve(missing + digits.len());
                destination.extend(std::iter::repeat_n('0', missing));
                push_ascii(destination, &digits);
                Ok(())
            }
            b'X' => self.format_radix(destination, 4, precision, b"0123456789ABCDEF"),
            b'x' => self.format_radix(destination, 4, precision, b"0123456789abcdef"),
            b'B' | b'b' => self.format_radix(destination, 1, precision, b"01"),
            _ => {
                let mut digits = Vec::new();
                push_digits(&mut digits, self);
                number::format_digits(destination, self.negative, digits, (specifier, precision), format, info)
            }
        }
    }
}

/// The digits of the absolute value; none for zero.
fn push_digits(out: &mut Vec<u8>, value: &BigInteger) {
    match &value.magnitude {
        Magnitude::Small(0) => {}
        Magnitude::Small(value) => {
            let mut buffer = [0; 20];
            let mut start = buffer.len();
            let mut rest = *value;
            while rest != 0 {
                start -= 1;
                buffer[start] = b'0' + (rest % 10) as u8;
                rest /= 10;
            }
            out.extend_from_slice(&buffer[start..]);
        }
        Magnitude::Large(limbs) => limbs::to_decimal(out, limbs),
    }
}

fn push_ascii(out: &mut String, digits: &[u8]) {
    debug_assert!(digits.is_ascii());
    out.push_str(std::str::from_utf8(digits).unwrap_or_default());
}

impl BigInteger {
    /// The two's complement form in base `2^bits`, with just enough digits to
    /// show the sign and at least `precision`.
    fn format_radix(&self, out: &mut String, bits: usize, precision: i32, digits: &[u8]) -> Result<()> {
        // One bit more than the value takes, for the sign.
        let count = (self.get_bit_length() as u64 / bits as u64 + 1) as usize;
        let missing = usize::try_from(precision).unwrap_or(0).saturating_sub(count);
        let mask = (1 << bits) - 1;
        out.reserve(missing + count);
        out.extend(std::iter::repeat_n(char::from(digits[if self.negative { mask } else { 0 }]), missing));

        let mut limbs = self.limbs().to_vec();
        limbs.push(0);
        if self.negative {
            limbs::negate(&mut limbs);
        }
        out.extend((0..count).rev().map(|i| {
            let bit = i * bits;
            char::from(digits[(limbs[bit / LIMB_BITS] >> (bit % LIMB_BITS)) as usize & mask])
        }));
        Ok(())
    }
}

impl fmt::Display for BigInteger {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Magnitude::Small(value) = self.magnitude {
            // Up to 20 digits and a sign.
            let value = i128::from(value);
            return fmt::Display::fmt(&if self.negative { -value } else { value }, f);
        }
        let mut digits = Vec::with_capacity(self.limbs().len() * (CHUNK_DIGITS + 1));
        push_digits(&mut digits, self);
        f.pad_integral(!self.negative, "", std::str::from_utf8(&digits).unwrap_or_default())
    }
}

impl fmt::Debug for BigInteger {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

/// Why text didn't parse.
enum Failure {
    Format,
    Overflow,
}

impl From<Failure> for Exception {
    fn from(failure: Failure) -> Self {
        const MESSAGE: &str = "The value could not be parsed.";
        match failure {
            Failure::Format => Exception::format(MESSAGE),
            Failure::Overflow => Exception::overflow_with_message(MESSAGE),
        }
    }
}

/// The most trailing zeros an exponent may add: a few bytes of text must not
/// take minutes and gigabytes. Zeros that are written out always count.
const MAX_EXPONENT_ZEROS: usize = 1_000_000;

fn parse(s: &str, styles: NumberStyles, info: &NumberFormatInfo) -> Result<BigInteger, Failure> {
    if styles.has_flag(NumberStyles::ALLOW_HEX_SPECIFIER) {
        return parse_radix(s, styles, 4);
    }
    if styles.has_flag(NumberStyles::ALLOW_BINARY_SPECIFIER) {
        return parse_radix(s, styles, 1);
    }

    // Most text is a sign and digits, perhaps with whitespace around it.
    let plain = trim_white(s, styles);
    if number::is_plain_integer(plain, styles, info) {
        let bytes = plain.as_bytes();
        let negative = bytes[0] == b'-';
        let digits = if bytes[0].is_ascii_digit() { bytes } else { &bytes[1..] };
        if !digits.is_empty() {
            return Ok(from_digits(negative, digits, 0));
        }
    }

    let parsed = number::parse_decimal(s, styles, info).ok_or(Failure::Format)?;
    if parsed.scale == i32::MAX {
        return Err(Failure::Overflow);
    }
    // A fraction, unless it is all zeros, is no integer.
    let scale = usize::try_from(parsed.scale).map_err(|_| Failure::Format)?;
    let (digits, fraction) = parsed.digits.split_at(scale.min(parsed.digits.len()));
    if fraction.iter().any(|&d| d != b'0') {
        return Err(Failure::Format);
    }
    let zeros = scale - digits.len();
    if zeros > MAX_EXPONENT_ZEROS && zeros > s.len() {
        return Err(Failure::Overflow);
    }
    Ok(from_digits(parsed.is_negative, digits, zeros))
}

fn from_digits(negative: bool, digits: &[u8], zeros: usize) -> BigInteger {
    if digits.len() + zeros <= CHUNK_DIGITS {
        let value = digits.iter().fold(0, |value, d| value * 10 + u64::from(d - b'0'));
        return BigInteger::from_u64(negative, value * 10u64.pow(zeros as u32));
    }
    let start = digits.iter().take_while(|&&d| d == b'0').count();
    let value = BigInteger::from_limbs(negative, limbs::from_decimal(&digits[start..]));
    if zeros == 0 {
        return value;
    }
    // The zeros come from an `i32` scale.
    value * BigInteger::from_limbs(false, limbs::pow(&[10], zeros as u32))
}

/// `s` without the whitespace that `styles` allow around it.
fn trim_white(s: &str, styles: NumberStyles) -> &str {
    let white = |c: char| u8::try_from(c).is_ok_and(number::is_white);
    let s = if styles.has_flag(NumberStyles::ALLOW_LEADING_WHITE) { s.trim_start_matches(white) } else { s };
    if styles.has_flag(NumberStyles::ALLOW_TRAILING_WHITE) { s.trim_end_matches(white) } else { s }
}

/// Digits in base `2^bits`, read as two's complement: the first digit's top
/// bit is the sign.
fn parse_radix(s: &str, styles: NumberStyles, bits: usize) -> Result<BigInteger, Failure> {
    let digits = trim_white(s, styles).as_bytes();
    let digit = |b: u8| char::from(b).to_digit(1 << bits).map(u64::from);
    let first = digits.first().and_then(|&b| digit(b)).ok_or(Failure::Format)?;
    let negative = first >> (bits - 1) != 0;
    let fill = if negative { u64::MAX } else { 0 };
    let mut limbs = Vec::with_capacity(digits.len().div_ceil(LIMB_BITS / bits));
    for chunk in digits.rchunks(LIMB_BITS / bits) {
        let mut limb = fill;
        for &b in chunk {
            limb = limb << bits | digit(b).ok_or(Failure::Format)?;
        }
        limbs.push(limb);
    }
    if negative {
        limbs::negate(&mut limbs);
    }
    Ok(BigInteger::from_limbs(negative, limbs))
}

/// `BigInteger.Parse(value)`: an optional sign and any number of digits,
/// with whitespace around them.
///
/// ```
/// use rustnet_runtime_numerics::BigInteger;
/// use rustnet_system::IParsable;
///
/// assert_eq!(BigInteger::parse(" -42 ")?, -42);
/// assert!(BigInteger::try_parse("4 2").is_none());
/// // The same through std's trait.
/// assert_eq!("18446744073709551616".parse::<BigInteger>()?, BigInteger::new(1) << 64);
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
impl IParsable for BigInteger {
    fn parse_provider(s: &str, provider: Option<&dyn IFormatProvider>) -> Result<Self> {
        Self::parse_styles_provider(s, NumberStyles::INTEGER, provider)
    }

    fn try_parse_provider(s: &str, provider: Option<&dyn IFormatProvider>) -> Option<Self> {
        parse(s, NumberStyles::INTEGER, NumberFormatInfo::get_instance(provider)).ok()
    }
}

/// `BigInteger.Parse(value, style, provider)`. Text in the hexadecimal and
/// binary styles is two's complement: `"FF"` is -1 and `"0FF"` is 255.
///
/// ```
/// use rustnet_runtime_numerics::BigInteger;
/// use rustnet_system::INumberBase;
/// use rustnet_system::globalization::NumberStyles;
///
/// assert_eq!(BigInteger::parse_styles("0FF", NumberStyles::HEX_NUMBER)?, 255);
/// assert_eq!(BigInteger::parse_styles("(1,000)", NumberStyles::CURRENCY)?, -1000);
/// assert_eq!(BigInteger::parse_styles("25e20", NumberStyles::ALLOW_EXPONENT)?, BigInteger::new(10).pow(20)? * 25);
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
impl INumberBase for BigInteger {
    fn parse_styles_provider(s: &str, styles: NumberStyles, provider: Option<&dyn IFormatProvider>) -> Result<Self> {
        number::validate_integer_styles(styles)?;
        Ok(parse(s, styles, NumberFormatInfo::get_instance(provider))?)
    }

    fn try_parse_styles_provider(
        s: &str,
        styles: NumberStyles,
        provider: Option<&dyn IFormatProvider>,
    ) -> Result<Option<Self>> {
        number::validate_integer_styles(styles)?;
        Ok(parse(s, styles, NumberFormatInfo::get_instance(provider)).ok())
    }
}

impl FromStr for BigInteger {
    type Err = Exception;
    fn from_str(s: &str) -> Result<Self> {
        Self::parse(s)
    }
}
