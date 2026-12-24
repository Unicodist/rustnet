//! `System.Decimal`.

mod arithmetic;
mod convert;
mod literal;
mod ops;
mod text;

#[cfg(test)]
mod tests;

pub use ops::DecimalOperand;

use crate::{Exception, ExceptionKind, MidpointRounding, Result};
use std::cmp::Ordering;
use std::hash::{Hash, Hasher};

/// `System.Decimal` (C#'s `decimal`): a decimal number with 28 to 29
/// significant digits, for money and anything else that must not pick up
/// binary rounding errors.
///
/// The value is a 96-bit integer divided by a power of ten from 10⁰ to 10²⁸,
/// its [`scale`](Self::scale). As in .NET, the scale remembers trailing
/// zeros: `1.50` prints as `1.50` and is equal to `1.5`.
///
/// Write literals with [`decimal!`](crate::decimal!), which checks them at
/// compile time. The operators work on decimals and integers, as in C#, and
/// there is none for floating-point numbers. They panic where C# throws, on
/// overflow and division by zero; [`add`](Self::add),
/// [`subtract`](Self::subtract), [`multiply`](Self::multiply),
/// [`divide`](Self::divide) and [`remainder`](Self::remainder) return a
/// [`Result`] instead.
///
/// ```
/// use rustnet_system::{Decimal, IFormattable, IParsable, MidpointRounding, decimal};
///
/// let price = decimal!(19.99);
/// let total = price * 3 + decimal!(4.50);
/// assert_eq!(total, decimal!(64.47));
/// assert_eq!(total.to_string_format("C")?, "¤64.47");
///
/// assert_eq!(decimal!(0.1) + decimal!(0.2), decimal!(0.3));
/// assert_eq!(decimal!(1.10) * 2, decimal!(2.2));
/// assert_eq!((decimal!(1.10) * 2).to_string(), "2.20");
/// assert_eq!((decimal!(10) / 3).to_string(), "3.3333333333333333333333333333");
///
/// // Banker's rounding by default.
/// assert_eq!(decimal!(2.345).round_digits(2)?, decimal!(2.34));
/// assert_eq!(decimal!(2.345).round_digits_mode(2, MidpointRounding::AwayFromZero)?, decimal!(2.35));
///
/// assert_eq!(Decimal::parse("1,234.50")?, decimal!(1234.5));
/// assert!(price.divide(Decimal::ZERO).is_err());
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
#[derive(Clone, Copy, Default)]
pub struct Decimal {
    /// .NET's layout of the last element of `GetBits`: the scale in bits 16
    /// to 23 and the sign in bit 31.
    flags: u32,
    high: u32,
    low: u64,
}

const SIGN_MASK: u32 = 0x8000_0000;
const SCALE_SHIFT: u32 = 16;
const SCALE_MASK: u32 = 0x00FF_0000;
const MAX_SCALE: u32 = 28;
const MAX_MANTISSA: u128 = (1 << 96) - 1;

const OVERFLOW: &str = "Value was either too large or too small for a Decimal.";

fn overflow() -> Exception {
    Exception::overflow_with_message(OVERFLOW)
}

impl Decimal {
    /// `Decimal.Zero`
    pub const ZERO: Self = Self::from_mantissa(0, 0, false);
    /// `Decimal.One`
    pub const ONE: Self = Self::from_mantissa(1, 0, false);
    /// `Decimal.MinusOne`
    pub const MINUS_ONE: Self = Self::from_mantissa(1, 0, true);
    /// `Decimal.MaxValue`: 79,228,162,514,264,337,593,543,950,335.
    pub const MAX_VALUE: Self = Self::from_mantissa(MAX_MANTISSA, 0, false);
    /// `Decimal.MinValue`: -79,228,162,514,264,337,593,543,950,335.
    pub const MIN_VALUE: Self = Self::from_mantissa(MAX_MANTISSA, 0, true);

    /// `mantissa / 10^scale`, for a mantissa below 2^96 and a scale to 28.
    #[inline]
    const fn from_mantissa(mantissa: u128, scale: u32, negative: bool) -> Self {
        debug_assert!(mantissa <= MAX_MANTISSA && scale <= MAX_SCALE);
        Self {
            flags: (scale << SCALE_SHIFT) | ((negative as u32) << 31),
            high: (mantissa >> 64) as u32,
            low: mantissa as u64,
        }
    }

    #[inline]
    const fn mantissa(self) -> u128 {
        (self.high as u128) << 64 | self.low as u128
    }

    #[inline]
    const fn scale_bits(self) -> u32 {
        (self.flags & SCALE_MASK) >> SCALE_SHIFT
    }

    #[inline]
    const fn is_zero(self) -> bool {
        self.low == 0 && self.high == 0
    }

    /// `new Decimal(value)` for an integer, usable in constants. See also
    /// [`decimal!`](crate::decimal!) and `Decimal::from`.
    pub const fn new(value: i64) -> Self {
        Self::from_mantissa(value.unsigned_abs() as u128, 0, value < 0)
    }

    /// `new Decimal(lo, mid, hi, isNegative, scale)`: the 96-bit integer in
    /// three parts, divided by 10 to the power of `scale`. Fails with
    /// `ArgumentOutOfRangeException` for a scale above 28.
    pub fn from_parts(lo: u32, mid: u32, hi: u32, is_negative: bool, scale: u8) -> Result<Self> {
        if u32::from(scale) > MAX_SCALE {
            return Err(Exception::argument_out_of_range(
                "scale",
                format!("scale ('{scale}') must be less than or equal to '{MAX_SCALE}'."),
            ));
        }
        let mantissa = u128::from(hi) << 64 | u128::from(mid) << 32 | u128::from(lo);
        Ok(Self::from_mantissa(mantissa, u32::from(scale), is_negative))
    }

    /// `new Decimal(int[] bits)`, the inverse of [`get_bits`](Self::get_bits).
    /// Fails with `ArgumentException` unless the last element holds just a
    /// sign and a scale up to 28.
    pub fn from_bits(bits: [i32; 4]) -> Result<Self> {
        let flags = bits[3] as u32;
        if flags & !(SIGN_MASK | SCALE_MASK) != 0 || (flags & SCALE_MASK) >> SCALE_SHIFT > MAX_SCALE {
            return Err(Exception::of_kind(
                ExceptionKind::ArgumentException,
                "Decimal constructor requires an array or span of four valid decimal bytes.",
            ));
        }
        let low = u64::from(bits[1] as u32) << 32 | u64::from(bits[0] as u32);
        Ok(Self { flags, high: bits[2] as u32, low })
    }

    /// `Decimal.GetBits(d)`: the low, middle and high 32 bits of the integer,
    /// then the scale (bits 16 to 23) and the sign (bit 31).
    pub const fn get_bits(self) -> [i32; 4] {
        [self.low as i32, (self.low >> 32) as i32, self.high as i32, self.flags as i32]
    }

    /// `Decimal.FromOACurrency(cy)`: an OLE Automation currency value, which
    /// counts ten-thousandths, without trailing zeros (but zero is `0.0000`).
    pub fn from_oa_currency(cy: i64) -> Self {
        let value = Self::from_mantissa(u128::from(cy.unsigned_abs()), 4, cy < 0);
        if cy == 0 { value } else { arithmetic::trim_zeros(value) }
    }

    /// `Decimal.ToOACurrency(value)`: rounded half to even to four decimal
    /// places. Fails with `OverflowException` when it doesn't fit.
    pub fn to_oa_currency(value: Self) -> Result<i64> {
        let rounded = arithmetic::round_to(value, 4, MidpointRounding::ToEven);
        let units = rounded.mantissa() * arithmetic::POW10[4 - rounded.scale_bits() as usize];
        let units = units as i128;
        i64::try_from(if value.is_negative() { -units } else { units })
            .map_err(|_| Exception::overflow_with_message("Value was either too large or too small for a Currency."))
    }

    /// `Scale`: the number of digits after the decimal point, 0 to 28.
    pub const fn scale(self) -> u8 {
        self.scale_bits() as u8
    }

    /// `Decimal.IsNegative(value)`. A zero can be negative, though it prints
    /// as `0` and equals zero.
    pub const fn is_negative(self) -> bool {
        self.flags & SIGN_MASK != 0
    }

    /// `Decimal.IsPositive(value)`: not [`is_negative`](Self::is_negative).
    pub const fn is_positive(self) -> bool {
        !self.is_negative()
    }

    /// `Decimal.IsInteger(value)`: whether nothing but zeros follows the
    /// decimal point.
    pub fn is_integer(self) -> bool {
        arithmetic::trim_zeros(self).scale_bits() == 0
    }

    /// `Decimal.IsEvenInteger(value)`
    pub fn is_even_integer(self) -> bool {
        let trimmed = arithmetic::trim_zeros(self);
        trimmed.scale_bits() == 0 && trimmed.low & 1 == 0
    }

    /// `Decimal.IsOddInteger(value)`
    pub fn is_odd_integer(self) -> bool {
        let trimmed = arithmetic::trim_zeros(self);
        trimmed.scale_bits() == 0 && trimmed.low & 1 != 0
    }

    /// `Decimal.IsCanonical(value)`: whether the value has no trailing zeros
    /// after the decimal point.
    pub fn is_canonical(self) -> bool {
        self.scale_bits() == 0 || self.mantissa() % 10 != 0
    }

    /// `Decimal.Abs(value)`
    pub const fn abs(self) -> Self {
        Self { flags: self.flags & !SIGN_MASK, ..self }
    }

    /// `Decimal.Negate(d)`, the same as `-value`.
    pub const fn negate(self) -> Self {
        Self { flags: self.flags ^ SIGN_MASK, ..self }
    }

    /// `Decimal.CopySign(value, sign)`: `self` with the sign of `sign`.
    pub const fn copy_sign(self, sign: Self) -> Self {
        Self { flags: self.flags & !SIGN_MASK | sign.flags & SIGN_MASK, ..self }
    }

    /// `Decimal.Sign(d)`: -1, 0 or 1.
    pub const fn sign(self) -> i32 {
        if self.is_zero() {
            0
        } else if self.is_negative() {
            -1
        } else {
            1
        }
    }

    /// `Decimal.Add(d1, d2)`: fails with `OverflowException` where `+`
    /// panics.
    #[allow(clippy::should_implement_trait)]
    #[inline]
    pub fn add(self, other: Self) -> Result<Self> {
        arithmetic::add(self, other, false).ok_or_else(overflow)
    }

    /// `Decimal.Subtract(d1, d2)`: fails with `OverflowException` where `-`
    /// panics.
    #[inline]
    pub fn subtract(self, other: Self) -> Result<Self> {
        arithmetic::add(self, other, true).ok_or_else(overflow)
    }

    /// `Decimal.Multiply(d1, d2)`: fails with `OverflowException` where `*`
    /// panics.
    #[inline]
    pub fn multiply(self, other: Self) -> Result<Self> {
        arithmetic::multiply(self, other).ok_or_else(overflow)
    }

    /// `Decimal.Divide(d1, d2)`: fails with `DivideByZeroException` or
    /// `OverflowException` where `/` panics.
    #[inline]
    pub fn divide(self, divisor: Self) -> Result<Self> {
        if divisor.is_zero() {
            return Err(Exception::divide_by_zero());
        }
        arithmetic::divide(self, divisor).ok_or_else(overflow)
    }

    /// `Decimal.Remainder(d1, d2)`, with the sign of `self`: fails with
    /// `DivideByZeroException` where `%` panics.
    #[inline]
    pub fn remainder(self, divisor: Self) -> Result<Self> {
        if divisor.is_zero() {
            return Err(Exception::divide_by_zero());
        }
        Ok(arithmetic::remainder(self, divisor))
    }

    /// `Decimal.Round(d)`: to the nearest integer, midpoints to even.
    pub fn round(self) -> Self {
        self.round_mode(MidpointRounding::ToEven)
    }

    /// `Decimal.Round(d, mode)`
    pub fn round_mode(self, mode: MidpointRounding) -> Self {
        arithmetic::round_to(self, 0, mode)
    }

    /// `Decimal.Round(d, decimals)`: to at most `decimals` decimal places,
    /// midpoints to even. Fails with `ArgumentOutOfRangeException` for more
    /// than 28.
    pub fn round_digits(self, decimals: u32) -> Result<Self> {
        self.round_digits_mode(decimals, MidpointRounding::ToEven)
    }

    /// `Decimal.Round(d, decimals, mode)`
    pub fn round_digits_mode(self, decimals: u32, mode: MidpointRounding) -> Result<Self> {
        if decimals > MAX_SCALE {
            return Err(Exception::argument_out_of_range(
                "decimals",
                "Decimal can only round to between 0 and 28 digits of precision.",
            ));
        }
        Ok(arithmetic::round_to(self, decimals, mode))
    }

    /// `Decimal.Floor(d)`: rounds toward negative infinity.
    pub fn floor(self) -> Self {
        self.round_mode(MidpointRounding::ToNegativeInfinity)
    }

    /// `Decimal.Ceiling(d)`: rounds toward positive infinity.
    pub fn ceiling(self) -> Self {
        self.round_mode(MidpointRounding::ToPositiveInfinity)
    }

    /// `Decimal.Truncate(d)`: drops the digits after the decimal point.
    pub fn truncate(self) -> Self {
        self.round_mode(MidpointRounding::ToZero)
    }

    /// `Decimal.Max(x, y)`. Of equal values it returns the first.
    pub fn max(self, other: Self) -> Self {
        if self >= other { self } else { other }
    }

    /// `Decimal.Min(x, y)`. Of equal values it returns the second.
    pub fn min(self, other: Self) -> Self {
        if self < other { self } else { other }
    }

    /// `Decimal.Clamp(value, min, max)`: fails with `ArgumentException` when
    /// `min > max`.
    pub fn clamp(self, min: Self, max: Self) -> Result<Self> {
        crate::Math::clamp(self, min, max)
    }

    /// `Decimal.MaxMagnitude(x, y)`: the one with the larger absolute value.
    pub fn max_magnitude(self, other: Self) -> Self {
        match arithmetic::cmp_magnitude(self, other) {
            Ordering::Greater => self,
            Ordering::Equal if !self.is_negative() => self,
            _ => other,
        }
    }

    /// `Decimal.MinMagnitude(x, y)`: the one with the smaller absolute value.
    pub fn min_magnitude(self, other: Self) -> Self {
        match arithmetic::cmp_magnitude(self, other) {
            Ordering::Less => self,
            Ordering::Equal if self.is_negative() => self,
            _ => other,
        }
    }

    /// `Decimal.Compare(d1, d2)` and `CompareTo`: -1, 0 or 1.
    pub fn compare_to(self, other: Self) -> i32 {
        self.cmp(&other) as i32
    }
}

impl Decimal {
    /// The bytes .NET's `BinaryWriter.Write(decimal)` writes: the elements of
    /// [`get_bits`](Self::get_bits), little endian.
    pub const fn to_le_bytes(self) -> [u8; 16] {
        (self.low as u128 | (self.high as u128) << 64 | (self.flags as u128) << 96).to_le_bytes()
    }

    /// The inverse of [`to_le_bytes`](Self::to_le_bytes). Fails with
    /// `ArgumentException` for bytes that are no `Decimal`.
    pub fn from_le_bytes(bytes: [u8; 16]) -> Result<Self> {
        let bits = u128::from_le_bytes(bytes);
        Self::from_bits([bits as i32, (bits >> 32) as i32, (bits >> 64) as i32, (bits >> 96) as i32])
    }
}

impl PartialEq for Decimal {
    /// Compares values: `1.0` equals `1.00`, and `-0` equals `0`.
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for Decimal {}

impl PartialOrd for Decimal {
    #[inline]
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Decimal {
    #[inline]
    fn cmp(&self, other: &Self) -> Ordering {
        let (a, b) = (self.sign(), other.sign());
        if a != b {
            return a.cmp(&b);
        }
        let magnitude = arithmetic::cmp_magnitude(*self, *other);
        if a < 0 { magnitude.reverse() } else { magnitude }
    }
}

impl Hash for Decimal {
    fn hash<H: Hasher>(&self, state: &mut H) {
        // Equal values must hash alike, whatever their scale.
        let canonical = arithmetic::trim_zeros(*self);
        let flags = if canonical.is_zero() { 0 } else { canonical.flags };
        (flags, canonical.high, canonical.low).hash(state);
    }
}
