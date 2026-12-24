//! `System.Math`, `System.MathF` and `System.MidpointRounding`.

use crate::number::formatting::{FloatDigits, StackWriter};
use crate::{Decimal, Exception, IFormattable, Result};
use std::fmt::Write as _;

/// `System.MidpointRounding`: how [`Math::round_mode`] and friends round.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum MidpointRounding {
    /// Banker's rounding: midpoints go to the nearest even number (the default).
    #[default]
    ToEven,
    /// Midpoints go away from zero.
    AwayFromZero,
    /// Truncate toward zero.
    ToZero,
    /// Round down (floor).
    ToNegativeInfinity,
    /// Round up (ceiling).
    ToPositiveInfinity,
}

/// `System.Math`: constants and functions for numbers.
///
/// .NET overloads `Math.Abs`, `Math.Max` and others per numeric type; in
/// rustnet they are generic over the primitive types, and members that throw
/// in .NET (`Abs(int.MinValue)`, `Sign(NaN)`, `Clamp` with `min > max`,
/// `DivRem` by zero) return [`Result`].
///
/// ```
/// use rustnet_system::{Math, MidpointRounding};
///
/// assert_eq!(Math::round(2.5), 2.0);
/// assert_eq!(Math::round_mode(2.5, MidpointRounding::AwayFromZero), 3.0);
/// assert_eq!(Math::round_digits(2.675, 2), 2.67); // 2.675 is really 2.67499999…
/// assert_eq!(Math::max(f64::NAN, 1.0).is_nan(), true);
/// assert_eq!(Math::clamp(15, 0, 10)?, 10);
/// assert!(Math::abs(i32::MIN).is_err());
/// assert_eq!(Math::div_rem(7, -2)?, (-3, 1));
/// assert_eq!(Math::big_mul(u64::MAX, 2), 0x1_FFFF_FFFF_FFFF_FFFE);
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
#[derive(Debug, Clone, Copy)]
pub struct Math;

/// `System.MathF`: the single-precision `Math`. rustnet's [`Math`] is
/// generic, so `MathF` is the same type.
pub type MathF = Math;

mod sealed {
    pub trait Sealed {}
    macro_rules! seal { ($($t:ty)*) => { $(impl Sealed for $t {})* } }
    seal!(i8 i16 i32 i64 i128 isize u8 u16 u32 u64 u128 usize f32 f64 crate::Decimal);
}

/// The numeric types [`Math::abs`] accepts. Integers can overflow
/// (`Abs(MinValue)`), so their output is a [`Result`]; the others cannot.
pub trait MathAbs: sealed::Sealed + Sized {
    /// `T` for floats and `Decimal`, `Result<T>` for signed integers.
    type Output;
    #[doc(hidden)]
    fn math_abs(this: Self) -> Self::Output;
}

/// The numeric types [`Math::sign`] accepts. `Sign(NaN)` throws, so the
/// float output is a [`Result`].
pub trait MathSign: sealed::Sealed + Sized {
    /// `i32` for integers and `Decimal`, `Result<i32>` for floats.
    type Output;
    #[doc(hidden)]
    fn math_sign(this: Self) -> Self::Output;
}

/// The numeric types [`Math::max`], [`Math::min`] and [`Math::clamp`] accept.
pub trait MathMinMax: sealed::Sealed + Copy + PartialOrd + IFormattable {
    #[doc(hidden)]
    fn math_max(this: Self, other: Self) -> Self;
    #[doc(hidden)]
    fn math_min(this: Self, other: Self) -> Self;
}

/// Integer types for [`Math::div_rem`].
pub trait MathDivRem: sealed::Sealed + Sized {
    #[doc(hidden)]
    fn math_div_rem(this: Self, divisor: Self) -> Result<(Self, Self)>;
}

/// Integer types for [`Math::big_mul`], with their double-width product type.
pub trait MathBigMul: sealed::Sealed + Sized {
    /// The full product type (`i32` → `i64`, `u64` → `u128`, …).
    type Wide;
    #[doc(hidden)]
    fn math_big_mul(this: Self, other: Self) -> Self::Wide;
}

/// The types the rounding functions of [`Math`] accept: `f32`, `f64` and
/// [`Decimal`].
pub trait MathRound: sealed::Sealed + Sized {
    /// What rounding to a number of decimal places returns: `T` for floats
    /// and `Result<T>` for `Decimal`, which has 28 at most.
    type Rounded;
    #[doc(hidden)]
    fn math_round(this: Self, mode: MidpointRounding) -> Self;
    #[doc(hidden)]
    fn math_round_digits(this: Self, digits: u32, mode: MidpointRounding) -> Self::Rounded;
}

macro_rules! unary_ops {
    ($m:ident) => {
        $m! {
            /// `Math.Sqrt(d)`
            sqrt => sqrt;
            /// `Math.Cbrt(d)`
            cbrt => cbrt;
            /// `Math.Exp(d)`
            exp => exp;
            /// `Math.Log(d)`: the natural logarithm.
            log => ln;
            /// `Math.Log10(d)`
            log10 => log10;
            /// `Math.Log2(d)`
            log2 => log2;
            /// `Math.Sin(a)`
            sin => sin;
            /// `Math.Cos(d)`
            cos => cos;
            /// `Math.Tan(a)`
            tan => tan;
            /// `Math.Asin(d)`
            asin => asin;
            /// `Math.Acos(d)`
            acos => acos;
            /// `Math.Atan(d)`
            atan => atan;
            /// `Math.Sinh(value)`
            sinh => sinh;
            /// `Math.Cosh(value)`
            cosh => cosh;
            /// `Math.Tanh(value)`
            tanh => tanh;
            /// `Math.Asinh(d)`
            asinh => asinh;
            /// `Math.Acosh(d)`
            acosh => acosh;
            /// `Math.Atanh(d)`
            atanh => atanh;
        }
    };
}

macro_rules! declare_unary {
    ($($(#[$doc:meta])* $name:ident => $std:ident;)*) => {
        /// `f32` and `f64`, the types of the floating-point [`Math`] functions
        /// (`Math` for `double`, `MathF` for `float`). Each function calls the
        /// type's own implementation, so `f32` results match `MathF`.
        pub trait MathFloat: MathRound<Rounded = Self> + FloatDigits + PartialOrd {
            #[doc(hidden)]
            const INTEGER_BOUNDARY: Self;
            #[doc(hidden)]
            const MAX_FAST_ROUNDING_DIGITS: u32;
            #[doc(hidden)]
            fn from_u128_scaled(quotient: u128, digits: u32) -> Self;
            #[doc(hidden)]
            fn parse_decimal(s: &str) -> Self;
            #[doc(hidden)]
            fn negate(this: Self) -> Self;
            #[doc(hidden)]
            fn bit_increment(this: Self) -> Self;
            #[doc(hidden)]
            fn bit_decrement(this: Self) -> Self;
            #[doc(hidden)]
            fn scale_b(this: Self, n: i32) -> Self;
            #[doc(hidden)]
            fn i_log_b(this: Self) -> i32;
            #[doc(hidden)]
            fn pow(this: Self, y: Self) -> Self;
            #[doc(hidden)]
            fn atan2(this: Self, x: Self) -> Self;
            #[doc(hidden)]
            fn sin_cos(this: Self) -> (Self, Self);
            #[doc(hidden)]
            fn fused_multiply_add(this: Self, y: Self, z: Self) -> Self;
            #[doc(hidden)]
            fn copy_sign(this: Self, y: Self) -> Self;
            #[doc(hidden)]
            fn reciprocal(this: Self) -> Self;
            $(
                #[doc(hidden)]
                fn $name(this: Self) -> Self;
            )*
        }

        impl Math {
            $(
                $(#[$doc])*
                pub fn $name<T: MathFloat>(x: T) -> T {
                    T::$name(x)
                }
            )*
        }
    };
}
unary_ops!(declare_unary);

macro_rules! signed_abs {
    ($($t:ty)*) => {$(
        impl MathAbs for $t {
            type Output = Result<$t>;
            fn math_abs(this: Self) -> Result<$t> {
                this.checked_abs().ok_or_else(|| {
                    Exception::overflow_with_message("Negating the minimum value of a twos complement number is invalid.")
                })
            }
        }
    )*};
}
signed_abs!(i8 i16 i32 i64 i128 isize);

macro_rules! int_sign_min_max {
    ($($t:ty)*) => {$(
        impl MathSign for $t {
            type Output = i32;
            #[allow(unused_comparisons)]
            fn math_sign(this: Self) -> i32 {
                if this > 0 { 1 } else if this < 0 { -1 } else { 0 }
            }
        }
        impl MathMinMax for $t {
            fn math_max(this: Self, other: Self) -> Self { Ord::max(this, other) }
            fn math_min(this: Self, other: Self) -> Self { Ord::min(this, other) }
        }
        impl MathDivRem for $t {
            fn math_div_rem(this: Self, divisor: Self) -> Result<(Self, Self)> {
                if divisor == 0 {
                    return Err(Exception::divide_by_zero());
                }
                let quotient = this.checked_div(divisor).ok_or_else(Exception::overflow)?;
                Ok((quotient, this - quotient * divisor))
            }
        }
    )*};
}
int_sign_min_max!(i8 i16 i32 i64 i128 isize u8 u16 u32 u64 u128 usize);

macro_rules! big_mul {
    ($($t:ty => $w:ty)*) => {$(
        impl MathBigMul for $t {
            type Wide = $w;
            fn math_big_mul(this: Self, other: Self) -> $w { <$w>::from(this) * <$w>::from(other) }
        }
    )*};
}
big_mul!(i32 => i64 u32 => u64 i64 => i128 u64 => u128);

macro_rules! float_impls {
    ($($t:ty, $bits:ty, $mbits:expr, $bias:expr, $boundary:expr, $fast:expr;)*) => {$(
        impl MathAbs for $t {
            type Output = $t;
            fn math_abs(this: Self) -> $t { this.abs() }
        }
        impl MathSign for $t {
            type Output = Result<i32>;
            fn math_sign(this: Self) -> Result<i32> {
                if this.is_nan() {
                    Err(Exception::arithmetic("Function does not accept floating point Not-a-Number values."))
                } else if this > 0.0 {
                    Ok(1)
                } else if this < 0.0 {
                    Ok(-1)
                } else {
                    Ok(0)
                }
            }
        }
        impl MathMinMax for $t {
            /// IEEE 754:2019 `maximum`: NaN propagates and `+0 > -0`.
            fn math_max(this: Self, other: Self) -> Self {
                if this != other {
                    if !this.is_nan() { if other < this { this } else { other } } else { this }
                } else if other.is_sign_negative() { this } else { other }
            }
            /// IEEE 754:2019 `minimum`: NaN propagates and `-0 < +0`.
            fn math_min(this: Self, other: Self) -> Self {
                if this != other {
                    if !this.is_nan() { if this < other { this } else { other } } else { this }
                } else if this.is_sign_negative() { this } else { other }
            }
        }
        impl MathRound for $t {
            type Rounded = $t;
            fn math_round(this: Self, mode: MidpointRounding) -> Self {
                match mode {
                    MidpointRounding::ToEven => this.round_ties_even(),
                    MidpointRounding::AwayFromZero => this.round(),
                    MidpointRounding::ToZero => this.trunc(),
                    MidpointRounding::ToNegativeInfinity => this.floor(),
                    MidpointRounding::ToPositiveInfinity => this.ceil(),
                }
            }
            fn math_round_digits(this: Self, digits: u32, mode: MidpointRounding) -> Self {
                // Values at or beyond 2^52 (2^23 for f32), NaN and infinities are unchanged.
                if digits == 0 {
                    Self::math_round(this, mode)
                } else if this.abs() < Self::INTEGER_BOUNDARY {
                    round_to_decimal_digits(this, digits, mode)
                } else {
                    this
                }
            }
        }
        impl MathFloat for $t {
            const INTEGER_BOUNDARY: Self = $boundary;
            const MAX_FAST_ROUNDING_DIGITS: u32 = $fast;
            fn from_u128_scaled(quotient: u128, digits: u32) -> Self {
                // Both operands are exact, so the division rounds once, like .NET.
                if quotient < (1u128 << $mbits + 1) && digits <= $fast {
                    quotient as $t / POW10[digits as usize] as $t
                } else {
                    Self::parse_decimal(&format!("{quotient}e-{digits}"))
                }
            }
            fn parse_decimal(s: &str) -> Self { s.parse().unwrap_or(0.0) }
            fn negate(this: Self) -> Self { -this }
            fn bit_increment(this: Self) -> $t {
                let bits = this.to_bits() as $bits;
                let inf = <$t>::INFINITY.to_bits() as $bits;
                if (bits & inf) >= inf {
                    // NaN returns NaN, -Infinity returns MinValue, +Infinity returns +Infinity.
                    return if bits == <$t>::NEG_INFINITY.to_bits() as $bits { <$t>::MIN } else { this };
                }
                if bits == <$bits>::MIN {
                    // -0.0 returns the smallest subnormal.
                    return <$t>::from_bits(1);
                }
                let bits = if bits < 0 { bits - 1 } else { bits + 1 };
                <$t>::from_bits(bits as _)
            }
            fn bit_decrement(this: Self) -> $t {
                let bits = this.to_bits() as $bits;
                let inf = <$t>::INFINITY.to_bits() as $bits;
                if (bits & inf) >= inf {
                    return if bits == inf { <$t>::MAX } else { this };
                }
                if bits == 0 {
                    return -<$t>::from_bits(1);
                }
                let bits = if bits < 0 { bits + 1 } else { bits - 1 };
                <$t>::from_bits(bits as _)
            }
            /// `ScaleB`: `x × 2^n` with one rounding (musl's `scalbn`).
            fn scale_b(this: Self, mut n: i32) -> $t {
                const MAX_EXP: i32 = $bias;
                const MIN_EXP: i32 = 1 - $bias;
                let pow2 = |e: i32| <$t>::from_bits((((e + $bias) as u64) << $mbits) as _);
                let mut y = this;
                if n > MAX_EXP {
                    y *= pow2(MAX_EXP);
                    n -= MAX_EXP;
                    if n > MAX_EXP {
                        y *= pow2(MAX_EXP);
                        n -= MAX_EXP;
                        n = n.min(MAX_EXP);
                    }
                } else if n < MIN_EXP {
                    // Scale by 2^(MIN_EXP + mantissa bits + 1) first to avoid double rounding.
                    let step = MIN_EXP + $mbits + 1;
                    y *= pow2(step);
                    n -= step;
                    if n < MIN_EXP {
                        y *= pow2(step);
                        n -= step;
                        n = n.max(MIN_EXP);
                    }
                }
                y * pow2(n)
            }
            fn i_log_b(this: Self) -> i32 {
                if this == 0.0 {
                    return i32::MIN;
                }
                if !this.is_finite() {
                    return i32::MAX;
                }
                let (fraction, exponent) = this.fraction_and_exponent();
                // |x| = fraction × 2^exponent with fraction > 0.
                (63 - fraction.leading_zeros() as i32) + exponent
            }
            fn pow(this: Self, y: Self) -> Self { this.powf(y) }
            fn atan2(this: Self, x: Self) -> Self { <$t>::atan2(this, x) }
            fn sin_cos(this: Self) -> (Self, Self) { <$t>::sin_cos(this) }
            fn fused_multiply_add(this: Self, y: Self, z: Self) -> Self { this.mul_add(y, z) }
            fn copy_sign(this: Self, y: Self) -> Self { this.copysign(y) }
            fn reciprocal(this: Self) -> Self { 1.0 / this }
            unary_ops!(impl_unary);
        }
    )*};
}
impl MathAbs for Decimal {
    type Output = Decimal;
    fn math_abs(this: Self) -> Decimal {
        this.abs()
    }
}

impl MathSign for Decimal {
    type Output = i32;
    fn math_sign(this: Self) -> i32 {
        this.sign()
    }
}

impl MathMinMax for Decimal {
    fn math_max(this: Self, other: Self) -> Self {
        this.max(other)
    }
    fn math_min(this: Self, other: Self) -> Self {
        this.min(other)
    }
}

impl MathRound for Decimal {
    type Rounded = Result<Decimal>;
    fn math_round(this: Self, mode: MidpointRounding) -> Self {
        this.round_mode(mode)
    }
    fn math_round_digits(this: Self, digits: u32, mode: MidpointRounding) -> Result<Decimal> {
        this.round_digits_mode(digits, mode)
    }
}

macro_rules! impl_unary {
    ($($(#[$doc:meta])* $name:ident => $std:ident;)*) => {
        $(fn $name(this: Self) -> Self { this.$std() })*
    };
}

float_impls! {
    f64, i64, 52, 1023, 4_503_599_627_370_496.0, 19;
    f32, i32, 23, 127, 8_388_608.0, 10;
}

const POW10: [u64; 20] = [
    1,
    10,
    100,
    1_000,
    10_000,
    100_000,
    1_000_000,
    10_000_000,
    100_000_000,
    1_000_000_000,
    10_000_000_000,
    100_000_000_000,
    1_000_000_000_000,
    10_000_000_000_000,
    100_000_000_000_000,
    1_000_000_000_000_000,
    10_000_000_000_000_000,
    100_000_000_000_000_000,
    1_000_000_000_000_000_000,
    10_000_000_000_000_000_000,
];

fn should_round_up(
    mode: MidpointRounding,
    midpoint: std::cmp::Ordering,
    floor_odd: bool,
    has_remainder: bool,
    negative: bool,
) -> bool {
    use std::cmp::Ordering::*;
    match mode {
        MidpointRounding::ToEven => midpoint == Greater || (midpoint == Equal && floor_odd),
        MidpointRounding::AwayFromZero => midpoint != Less,
        MidpointRounding::ToZero => false,
        MidpointRounding::ToNegativeInfinity => negative && has_remainder,
        MidpointRounding::ToPositiveInfinity => !negative && has_remainder,
    }
}

/// `Math.Round(value, digits, mode)` on the exact binary value, as .NET 11
/// does: `value = m × 2^e` is rounded to `digits` decimals with exact
/// arithmetic and the decimal result converted back with one rounding.
fn round_to_decimal_digits<T: MathFloat>(value: T, digits: u32, mode: MidpointRounding) -> T {
    use std::cmp::Ordering;
    let negative = value.is_negative_value();
    let (mantissa, exponent) = value.fraction_and_exponent();
    if i64::from(exponent) + i64::from(digits) >= 0 {
        return value;
    }
    let shift = exponent.unsigned_abs();

    let rounded = if digits <= T::MAX_FAST_ROUNDING_DIGITS {
        // Exact in u128: mantissa < 2^53 and 10^19 < 2^64.
        let scaled = u128::from(mantissa) * u128::from(POW10[digits as usize]);
        let (floor, midpoint, has_remainder) = if shift >= 128 {
            (0u128, Ordering::Less, scaled != 0)
        } else {
            let floor = scaled >> shift;
            let remainder = scaled - (floor << shift);
            (floor, remainder.cmp(&(1u128 << (shift - 1))), remainder != 0)
        };
        let up = should_round_up(mode, midpoint, floor & 1 != 0, has_remainder, negative);
        T::from_u128_scaled(floor + u128::from(up), digits)
    } else {
        // Many digits: round the exact decimal expansion, which has exactly
        // `shift` fractional digits (at most 1074).
        let mut text = StackWriter::<1536>::new();
        let _ = write!(text, "{:.*}", shift as usize, value.abs_value());
        let bytes = text.as_bytes();
        let point = bytes.iter().position(|&b| b == b'.').unwrap_or(bytes.len());
        let keep_end = point + 1 + digits as usize;
        let mut kept: Vec<u8> = bytes[..point].iter().chain(&bytes[point + 1..keep_end]).copied().collect();
        let dropped = &bytes[keep_end..];
        let has_remainder = dropped.iter().any(|&b| b != b'0');
        let midpoint = match dropped.first() {
            Some(&d) if d > b'5' => Ordering::Greater,
            Some(&b'5') if dropped[1..].iter().any(|&b| b != b'0') => Ordering::Greater,
            Some(&b'5') => Ordering::Equal,
            _ => Ordering::Less,
        };
        let floor_odd = kept.last().is_some_and(|d| (d - b'0') & 1 == 1);
        if should_round_up(mode, midpoint, floor_odd, has_remainder, negative) {
            let mut i = kept.len();
            loop {
                if i == 0 {
                    kept.insert(0, b'1');
                    break;
                }
                i -= 1;
                if kept[i] == b'9' {
                    kept[i] = b'0';
                } else {
                    kept[i] += 1;
                    break;
                }
            }
        }
        let mut decimal = String::from_utf8(kept).unwrap_or_default();
        let _ = write!(decimal, "e-{digits}");
        T::parse_decimal(&decimal)
    };
    if negative { T::negate(rounded) } else { rounded }
}

impl Math {
    /// `Math.E`
    pub const E: f64 = std::f64::consts::E;
    /// `Math.PI`
    pub const PI: f64 = std::f64::consts::PI;
    /// `Math.Tau` (2π)
    pub const TAU: f64 = std::f64::consts::TAU;

    /// `Math.Abs(value)`. For signed integers this fails with
    /// `OverflowException` on `MinValue`, so the result is a `Result`.
    pub fn abs<T: MathAbs>(value: T) -> T::Output {
        T::math_abs(value)
    }

    /// `Math.Max(val1, val2)`. For floats NaN propagates and `+0 > -0`.
    pub fn max<T: MathMinMax>(val1: T, val2: T) -> T {
        T::math_max(val1, val2)
    }

    /// `Math.Min(val1, val2)`. For floats NaN propagates and `-0 < +0`.
    pub fn min<T: MathMinMax>(val1: T, val2: T) -> T {
        T::math_min(val1, val2)
    }

    /// `Math.Clamp(value, min, max)`: fails with `ArgumentException` when
    /// `min > max`.
    pub fn clamp<T: MathMinMax>(value: T, min: T, max: T) -> Result<T> {
        if min > max {
            let show = |v: T| v.to_string_format("").unwrap_or_default();
            return Err(Exception::of_kind(
                crate::ExceptionKind::ArgumentException,
                format!("'{}' cannot be greater than {}.", show(min), show(max)),
            ));
        }
        Ok(if value < min {
            min
        } else if value > max {
            max
        } else {
            value
        })
    }

    /// `Math.Sign(value)`: -1, 0 or 1. Fails with `ArithmeticException` for
    /// NaN, so the float result is a `Result`.
    pub fn sign<T: MathSign>(value: T) -> T::Output {
        T::math_sign(value)
    }

    /// `Math.DivRem(left, right)`: `(quotient, remainder)`, truncating.
    /// Fails with `DivideByZeroException`, or `OverflowException` for
    /// `MinValue / -1`.
    pub fn div_rem<T: MathDivRem>(left: T, right: T) -> Result<(T, T)> {
        T::math_div_rem(left, right)
    }

    /// `Math.BigMul(a, b)`: the full double-width product.
    pub fn big_mul<T: MathBigMul>(a: T, b: T) -> T::Wide {
        T::math_big_mul(a, b)
    }

    /// `Math.Round(value)`: to the nearest integer, midpoints to even.
    pub fn round<T: MathRound>(value: T) -> T {
        T::math_round(value, MidpointRounding::ToEven)
    }

    /// `Math.Round(value, mode)`
    pub fn round_mode<T: MathRound>(value: T, mode: MidpointRounding) -> T {
        T::math_round(value, mode)
    }

    /// `Math.Round(value, digits)`: to `digits` decimal places, midpoints to
    /// even. Floats round on the exact binary value, so `2.675` rounds to
    /// `2.67`.
    ///
    /// The result is a `Result` for a [`Decimal`]: it fails with
    /// `ArgumentOutOfRangeException` for more than 28 digits.
    pub fn round_digits<T: MathRound>(value: T, digits: u32) -> T::Rounded {
        T::math_round_digits(value, digits, MidpointRounding::ToEven)
    }

    /// `Math.Round(value, digits, mode)`
    pub fn round_digits_mode<T: MathRound>(value: T, digits: u32, mode: MidpointRounding) -> T::Rounded {
        T::math_round_digits(value, digits, mode)
    }

    /// `Math.Floor(d)`
    pub fn floor<T: MathRound>(x: T) -> T {
        T::math_round(x, MidpointRounding::ToNegativeInfinity)
    }

    /// `Math.Ceiling(a)`
    pub fn ceiling<T: MathRound>(x: T) -> T {
        T::math_round(x, MidpointRounding::ToPositiveInfinity)
    }

    /// `Math.Truncate(d)`
    pub fn truncate<T: MathRound>(x: T) -> T {
        T::math_round(x, MidpointRounding::ToZero)
    }

    /// `Math.MaxMagnitude(x, y)`: the input with the larger absolute value
    /// (IEEE 754:2019 `maximumMagnitude`).
    pub fn max_magnitude<T: MathFloat>(x: T, y: T) -> T {
        let (ax, ay) = (x.abs_value(), y.abs_value());
        if ax > ay || ax.is_nan_value() {
            return x;
        }
        if ax == ay {
            return if x.is_negative_value() { y } else { x };
        }
        y
    }

    /// `Math.MinMagnitude(x, y)` (IEEE 754:2019 `minimumMagnitude`).
    pub fn min_magnitude<T: MathFloat>(x: T, y: T) -> T {
        let (ax, ay) = (x.abs_value(), y.abs_value());
        if ax < ay || ax.is_nan_value() {
            return x;
        }
        if ax == ay {
            return if x.is_negative_value() { x } else { y };
        }
        y
    }

    /// `Math.IEEERemainder(x, y)`: `x - y × round_to_even(x / y)`.
    pub fn ieee_remainder(x: f64, y: f64) -> f64 {
        if x.is_nan() {
            return x;
        }
        if y.is_nan() {
            return y;
        }
        let regular_mod = x % y;
        if regular_mod.is_nan() {
            return f64::NAN;
        }
        if regular_mod == 0.0 && x.is_sign_negative() {
            return -0.0;
        }
        let sign_x = if x > 0.0 {
            1.0
        } else if x < 0.0 {
            -1.0
        } else {
            0.0
        };
        let alternative = regular_mod - y.abs() * sign_x;
        if alternative.abs() == regular_mod.abs() {
            let division = x / y;
            let rounded = division.round_ties_even();
            return if rounded.abs() > division.abs() { alternative } else { regular_mod };
        }
        if alternative.abs() < regular_mod.abs() { alternative } else { regular_mod }
    }

    /// `Math.Log(a, newBase)`
    pub fn log_base(a: f64, new_base: f64) -> f64 {
        if a.is_nan() {
            return a;
        }
        if new_base.is_nan() {
            return new_base;
        }
        if new_base == 1.0 {
            return f64::NAN;
        }
        if a != 1.0 && (new_base == 0.0 || new_base == f64::INFINITY) {
            return f64::NAN;
        }
        a.ln() / new_base.ln()
    }

    /// `Math.BitIncrement(x)`: the next representable value toward +∞.
    pub fn bit_increment<T: MathFloat>(x: T) -> T {
        T::bit_increment(x)
    }

    /// `Math.BitDecrement(x)`: the next representable value toward −∞.
    pub fn bit_decrement<T: MathFloat>(x: T) -> T {
        T::bit_decrement(x)
    }

    /// `Math.ScaleB(x, n)`: `x × 2^n`, computed exactly then rounded once.
    pub fn scale_b<T: MathFloat>(x: T, n: i32) -> T {
        T::scale_b(x, n)
    }

    /// `Math.ILogB(x)`: the unbiased binary exponent. `0` gives `i32::MIN`,
    /// NaN and infinities give `i32::MAX`.
    pub fn i_log_b<T: MathFloat>(x: T) -> i32 {
        T::i_log_b(x)
    }

    /// `Math.Pow(x, y)`
    pub fn pow<T: MathFloat>(x: T, y: T) -> T {
        T::pow(x, y)
    }

    /// `Math.Atan2(y, x)`
    pub fn atan2<T: MathFloat>(y: T, x: T) -> T {
        T::atan2(y, x)
    }

    /// `Math.SinCos(x)`: `(Sin(x), Cos(x))`.
    pub fn sin_cos<T: MathFloat>(x: T) -> (T, T) {
        T::sin_cos(x)
    }

    /// `Math.FusedMultiplyAdd(x, y, z)`: `x × y + z` with one rounding.
    pub fn fused_multiply_add<T: MathFloat>(x: T, y: T, z: T) -> T {
        T::fused_multiply_add(x, y, z)
    }

    /// `Math.CopySign(x, y)`: `x`'s magnitude with `y`'s sign.
    pub fn copy_sign<T: MathFloat>(x: T, y: T) -> T {
        T::copy_sign(x, y)
    }

    /// `Math.ReciprocalEstimate(d)`: `1 / d`.
    pub fn reciprocal_estimate<T: MathFloat>(d: T) -> T {
        T::reciprocal(d)
    }

    /// `Math.ReciprocalSqrtEstimate(d)`: `1 / Sqrt(d)`.
    pub fn reciprocal_sqrt_estimate<T: MathFloat>(d: T) -> T {
        T::reciprocal(T::sqrt(d))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ExceptionKind;

    #[test]
    fn abs_sign_min_max_clamp() {
        assert_eq!(Math::abs(-5i32).unwrap(), 5);
        assert_eq!(Math::abs(i64::MIN).unwrap_err().kind(), &ExceptionKind::OverflowException);
        assert_eq!(Math::abs(-2.5), 2.5);
        assert_eq!(Math::sign(-7), -1);
        assert_eq!(Math::sign(0u8), 0);
        assert_eq!(Math::sign(-0.0f64).unwrap(), 0);
        let nan = Math::sign(f64::NAN).unwrap_err();
        assert_eq!(nan.kind(), &ExceptionKind::ArithmeticException);
        assert!(Math::max(-0.0f64, 0.0).is_sign_positive());
        assert!(Math::min(0.0f64, -0.0).is_sign_negative());
        assert!(Math::min(1.0, f64::NAN).is_nan());
        assert_eq!(Math::max(3u8, 9), 9);
        assert_eq!(Math::clamp(-3, 0, 10).unwrap(), 0);
        let e = Math::clamp(1.0, 2.5, 1.5).unwrap_err();
        assert_eq!(e.message(), "'2.5' cannot be greater than 1.5.");
        assert!(e.is(&ExceptionKind::ArgumentException));
    }

    #[test]
    fn integer_helpers() {
        assert_eq!(Math::div_rem(-7, 2).unwrap(), (-3, -1));
        assert_eq!(Math::div_rem(7u32, 0).unwrap_err().kind(), &ExceptionKind::DivideByZeroException);
        assert!(Math::div_rem(i32::MIN, -1).unwrap_err().is(&ExceptionKind::ArithmeticException));
        assert_eq!(Math::big_mul(i32::MAX, i32::MAX), 4_611_686_014_132_420_609);
        assert_eq!(Math::big_mul(-3i64, i64::MAX), -3 * i128::from(i64::MAX));
    }

    #[test]
    fn rounding() {
        assert_eq!(Math::round(0.5), 0.0);
        assert_eq!(Math::round(1.5), 2.0);
        assert_eq!(Math::round(-2.5), -2.0);
        assert_eq!(Math::round(-2.5f32), -2.0);
        assert_eq!(Math::round_mode(-2.5, MidpointRounding::AwayFromZero), -3.0);
        assert_eq!(Math::round_mode(-2.7, MidpointRounding::ToZero), -2.0);
        assert_eq!(Math::round_mode(-2.1, MidpointRounding::ToNegativeInfinity), -3.0);
        assert_eq!(Math::round_mode(2.1, MidpointRounding::ToPositiveInfinity), 3.0);
        assert_eq!(Math::round_digits(2.675, 2), 2.67);
        assert_eq!(Math::round_digits(1.125, 2), 1.12);
        assert_eq!(Math::round_digits_mode(1.125, 2, MidpointRounding::AwayFromZero), 1.13);
        assert_eq!(Math::round_digits_mode(-1.121, 2, MidpointRounding::ToNegativeInfinity), -1.13);
        assert_eq!(Math::round_digits_mode(1.121, 2, MidpointRounding::ToPositiveInfinity), 1.13);
        assert_eq!(Math::round_digits(0.1 + 0.2, 15), 0.3);
        assert_eq!(Math::round_digits(123.456, 25), 123.456);
        assert_eq!(Math::round_digits(1e-30, 25), 0.0);
        assert_eq!(Math::round_digits(5.5e-25, 24), 1e-24);
        assert_eq!(Math::round_digits(4.5e-25, 24), 0.0);
        assert_eq!(Math::round_digits(1e10 + 0.123456789, 5), 10_000_000_000.123_46);
        assert!(Math::round_digits(-0.001f64, 2).is_sign_negative());
        assert!(Math::round_digits(f64::NAN, 2).is_nan());
        assert_eq!(Math::round_digits(2.675f32, 2), 2.67f32); // 2.675f32 is 2.67499995…
        assert_eq!(Math::round_digits(2.6875f32, 3), 2.688f32); // an exact tie, to even
        assert_eq!(Math::floor(-1.5), -2.0);
        assert_eq!(Math::ceiling(1.2f32), 2.0);
        assert_eq!(Math::truncate(-1.9), -1.0);
    }

    #[test]
    fn float_bits() {
        assert_eq!(Math::bit_increment(1.0), 1.0 + f64::EPSILON);
        assert_eq!(Math::bit_increment(-0.0), 5e-324);
        assert_eq!(Math::bit_increment(f64::NEG_INFINITY), f64::MIN);
        assert_eq!(Math::bit_decrement(0.0), -5e-324);
        assert_eq!(Math::bit_decrement(f64::INFINITY), f64::MAX);
        assert_eq!(Math::bit_decrement(1.0f32), 1.0 - f32::EPSILON / 2.0);
        assert_eq!(Math::scale_b(1.0, 10), 1024.0);
        assert_eq!(Math::scale_b(1.0, -1074), 5e-324);
        assert_eq!(Math::scale_b(1.0, 2000), f64::INFINITY);
        assert_eq!(Math::scale_b(3.0f32, -2), 0.75);
        assert_eq!(Math::i_log_b(1024.0), 10);
        assert_eq!(Math::i_log_b(5e-324), -1074);
        assert_eq!(Math::i_log_b(0.0), i32::MIN);
        assert_eq!(Math::i_log_b(f32::MIN_POSITIVE), -126);
        assert_eq!(Math::ieee_remainder(3.0, 2.0), -1.0);
        assert_eq!(Math::ieee_remainder(5.0, 2.0), 1.0);
        assert!(Math::log_base(8.0, 1.0).is_nan());
        assert!((Math::log_base(8.0, 2.0) - 3.0).abs() < 1e-15);
        assert_eq!(Math::max_magnitude(-3.0, 2.0), -3.0);
        assert_eq!(Math::min_magnitude(-3.0, 2.0), 2.0);
        assert_eq!(Math::sqrt(16f32), 4.0);
        assert_eq!(MathF::copy_sign(3.0f32, -0.0), -3.0);
    }
}
