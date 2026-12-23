//! The type itself, its properties and its named arithmetic methods.

use crate::limbs;
use rustnet_system::{Exception, Math, Result};
use std::cmp::Ordering;

/// `System.Numerics.BigInteger`: a signed integer of any size.
///
/// See the [crate documentation](crate) for an overview.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct BigInteger {
    /// Never set for zero.
    pub(crate) negative: bool,
    pub(crate) magnitude: Magnitude,
}

/// The absolute value. Every value has exactly one representation, so the
/// derived equality and hash are right.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) enum Magnitude {
    /// Anything that fits.
    Small(u64),
    /// Two or more little-endian limbs, the last one not zero.
    Large(Vec<u64>),
}

impl Magnitude {
    /// The limbs, without high zeros (so none for zero).
    #[inline]
    pub(crate) fn limbs(&self) -> &[u64] {
        match self {
            Self::Small(0) => &[],
            Self::Small(value) => std::slice::from_ref(value),
            Self::Large(limbs) => limbs,
        }
    }
}

impl From<Vec<u64>> for Magnitude {
    fn from(mut limbs: Vec<u64>) -> Self {
        limbs::trim(&mut limbs);
        match limbs[..] {
            [] => Self::Small(0),
            [value] => Self::Small(value),
            _ => Self::Large(limbs),
        }
    }
}

impl Ord for Magnitude {
    #[inline]
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Small(a), Self::Small(b)) => a.cmp(b),
            (Self::Small(_), Self::Large(_)) => Ordering::Less,
            (Self::Large(_), Self::Small(_)) => Ordering::Greater,
            (Self::Large(a), Self::Large(b)) => limbs::cmp(a, b),
        }
    }
}

impl PartialOrd for Magnitude {
    #[inline]
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn need_non_negative(param_name: &str) -> Exception {
    Exception::argument_out_of_range(param_name, "Non-negative number required.")
}

impl BigInteger {
    /// `BigInteger.Zero`
    pub const ZERO: Self = Self::small(false, 0);
    /// `BigInteger.One`
    pub const ONE: Self = Self::small(false, 1);
    /// `BigInteger.MinusOne`
    pub const MINUS_ONE: Self = Self::small(true, 1);

    /// `new BigInteger(value)` for any primitive integer.
    ///
    /// Use [`IParsable::parse`](rustnet_system::IParsable::parse) (or
    /// `str::parse`) for text, [`BigInteger::try_from`] for floating-point
    /// numbers and [`BigInteger::from_byte_array`] for bytes.
    ///
    /// ```
    /// use rustnet_runtime_numerics::BigInteger;
    ///
    /// assert_eq!(BigInteger::new(-5), BigInteger::from(-5i64));
    /// assert_eq!(BigInteger::new(u128::MAX).to_string(), u128::MAX.to_string());
    /// ```
    #[inline]
    pub fn new(value: impl Into<Self>) -> Self {
        value.into()
    }

    /// `negative` must not be set for zero.
    #[inline]
    const fn small(negative: bool, magnitude: u64) -> Self {
        Self { negative, magnitude: Magnitude::Small(magnitude) }
    }

    #[inline]
    pub(crate) fn from_u64(negative: bool, magnitude: u64) -> Self {
        Self::small(negative && magnitude != 0, magnitude)
    }

    #[inline]
    pub(crate) fn from_u128(negative: bool, magnitude: u128) -> Self {
        match u64::try_from(magnitude) {
            Ok(small) => Self::from_u64(negative, small),
            Err(_) => Self { negative, magnitude: Magnitude::Large(vec![magnitude as u64, (magnitude >> 64) as u64]) },
        }
    }

    pub(crate) fn from_limbs(negative: bool, limbs: Vec<u64>) -> Self {
        let magnitude = Magnitude::from(limbs);
        Self { negative: negative && !matches!(magnitude, Magnitude::Small(0)), magnitude }
    }

    /// The limbs of the absolute value.
    #[inline]
    pub(crate) fn limbs(&self) -> &[u64] {
        self.magnitude.limbs()
    }

    /// `BigInteger.IsZero`
    #[inline]
    pub fn is_zero(&self) -> bool {
        matches!(self.magnitude, Magnitude::Small(0))
    }

    /// `BigInteger.IsOne`
    #[inline]
    pub fn is_one(&self) -> bool {
        !self.negative && matches!(self.magnitude, Magnitude::Small(1))
    }

    /// `BigInteger.IsEven` (and `IsEvenInteger`)
    #[inline]
    pub fn is_even(&self) -> bool {
        self.low_limb() & 1 == 0
    }

    /// `BigInteger.IsOddInteger(value)`
    #[inline]
    pub fn is_odd_integer(&self) -> bool {
        !self.is_even()
    }

    #[inline]
    fn low_limb(&self) -> u64 {
        match &self.magnitude {
            Magnitude::Small(value) => *value,
            Magnitude::Large(limbs) => limbs[0],
        }
    }

    /// `BigInteger.IsPowerOfTwo` (and `IsPow2`); never true for a negative
    /// number.
    pub fn is_power_of_two(&self) -> bool {
        !self.negative
            && match self.limbs() {
                [] => false,
                [low @ .., top] => top.is_power_of_two() && low.iter().all(|&x| x == 0),
            }
    }

    /// `BigInteger.IsNegative(value)`
    #[inline]
    pub fn is_negative(&self) -> bool {
        self.negative
    }

    /// `BigInteger.IsPositive(value)`: like .NET, true for zero too.
    #[inline]
    pub fn is_positive(&self) -> bool {
        !self.negative
    }

    /// `BigInteger.Sign`: -1, 0 or 1.
    #[inline]
    pub fn sign(&self) -> i32 {
        match (self.negative, self.is_zero()) {
            (true, _) => -1,
            (false, true) => 0,
            (false, false) => 1,
        }
    }

    /// `BigInteger.Abs(value)`
    #[must_use]
    pub fn abs(&self) -> Self {
        Self { negative: false, magnitude: self.magnitude.clone() }
    }

    /// `BigInteger.Negate(value)`, also written `-value`.
    #[must_use]
    pub fn negate(&self) -> Self {
        -self
    }

    /// `BigInteger.Add(left, right)`, also written `left + right`.
    #[must_use]
    pub fn add(&self, right: &Self) -> Self {
        self + right
    }

    /// `BigInteger.Subtract(left, right)`, also written `left - right`.
    #[must_use]
    pub fn subtract(&self, right: &Self) -> Self {
        self - right
    }

    /// `BigInteger.Multiply(left, right)`, also written `left * right`.
    #[must_use]
    pub fn multiply(&self, right: &Self) -> Self {
        self * right
    }

    /// `BigInteger.Divide(dividend, divisor)`: the quotient rounded toward
    /// zero. Fails with `DivideByZeroException`, where `dividend / divisor`
    /// panics.
    pub fn divide(&self, divisor: &Self) -> Result<Self> {
        Ok(self.div_rem(divisor)?.0)
    }

    /// `BigInteger.Remainder(dividend, divisor)`, with the sign of the
    /// dividend. Fails with `DivideByZeroException`, where
    /// `dividend % divisor` panics.
    pub fn remainder(&self, divisor: &Self) -> Result<Self> {
        if divisor.is_zero() {
            return Err(Exception::divide_by_zero());
        }
        Ok(self % divisor)
    }

    /// `BigInteger.DivRem(dividend, divisor)`: the quotient and the remainder
    /// in one division. Fails with `DivideByZeroException`.
    ///
    /// ```
    /// use rustnet_runtime_numerics::BigInteger;
    ///
    /// let (quotient, remainder) = BigInteger::new(-7).div_rem(&BigInteger::new(2))?;
    /// assert_eq!((quotient, remainder), (BigInteger::new(-3), BigInteger::new(-1)));
    /// # Ok::<(), rustnet_system::Exception>(())
    /// ```
    pub fn div_rem(&self, divisor: &Self) -> Result<(Self, Self)> {
        let negative = self.negative != divisor.negative;
        match (&self.magnitude, &divisor.magnitude) {
            (_, Magnitude::Small(0)) => Err(Exception::divide_by_zero()),
            (Magnitude::Small(a), Magnitude::Small(b)) => {
                Ok((Self::from_u64(negative, a / b), Self::from_u64(self.negative, a % b)))
            }
            (Magnitude::Large(a), &Magnitude::Small(b)) => {
                let mut quotient = a.clone();
                let rest = limbs::div_rem_limb(&mut quotient, b);
                Ok((Self::from_limbs(negative, quotient), Self::from_u64(self.negative, rest)))
            }
            (a, b) => {
                if a < b {
                    return Ok((Self::ZERO, self.clone()));
                }
                let (quotient, rest) = limbs::div_rem(a.limbs(), b.limbs());
                Ok((Self::from_limbs(negative, quotient), Self::from_limbs(self.negative, rest)))
            }
        }
    }

    /// `BigInteger.Pow(value, exponent)`. Fails with
    /// `ArgumentOutOfRangeException` for a negative exponent.
    pub fn pow(&self, exponent: i32) -> Result<Self> {
        let Ok(exponent) = u32::try_from(exponent) else {
            return Err(need_non_negative("exponent"));
        };
        if exponent == 0 {
            return Ok(Self::ONE);
        }
        let negative = self.negative && exponent & 1 != 0;
        if let Magnitude::Small(value) = self.magnitude {
            if let Some(power) = value.checked_pow(exponent) {
                return Ok(Self::from_u64(negative, power));
            }
        }
        Ok(Self::from_limbs(negative, limbs::pow(self.limbs(), exponent)))
    }

    /// `BigInteger.ModPow(value, exponent, modulus)`: `value ^ exponent %
    /// modulus` without computing the power, with the sign of the power.
    ///
    /// Fails with `ArgumentOutOfRangeException` for a negative exponent and
    /// `DivideByZeroException` for a zero modulus. Like .NET's, it doesn't
    /// run in constant time, so don't use it with secret keys.
    ///
    /// ```
    /// use rustnet_runtime_numerics::BigInteger;
    ///
    /// let n = |x: i32| BigInteger::new(x);
    /// assert_eq!(BigInteger::mod_pow(&n(4), &n(13), &n(497))?, 445);
    /// # Ok::<(), rustnet_system::Exception>(())
    /// ```
    pub fn mod_pow(&self, exponent: &Self, modulus: &Self) -> Result<Self> {
        if exponent.negative {
            return Err(need_non_negative("exponent"));
        }
        if modulus.is_zero() {
            return Err(Exception::divide_by_zero());
        }
        let negative = self.negative && !exponent.is_even();
        Ok(Self::from_limbs(negative, limbs::mod_pow(self.limbs(), exponent.limbs(), modulus.limbs())))
    }

    /// `BigInteger.GreatestCommonDivisor(left, right)`: never negative, and
    /// zero only for two zeros.
    #[must_use]
    pub fn greatest_common_divisor(&self, right: &Self) -> Self {
        Self::from_limbs(false, limbs::gcd(self.limbs(), right.limbs()))
    }

    /// `BigInteger.Log(value)`: the natural logarithm. NaN for a negative
    /// number and negative infinity for zero.
    pub fn log(&self) -> f64 {
        self.log_base(std::f64::consts::E)
    }

    /// `BigInteger.Log(value, baseValue)`
    ///
    /// ```
    /// use rustnet_runtime_numerics::BigInteger;
    ///
    /// // Works far beyond the range of `f64`.
    /// assert_eq!(BigInteger::new(2).pow(5000)?.log_base(2.0), 5000.0);
    /// # Ok::<(), rustnet_system::Exception>(())
    /// ```
    pub fn log_base(&self, base_value: f64) -> f64 {
        if self.negative || base_value == 1.0 {
            return f64::NAN;
        }
        if base_value == f64::INFINITY {
            return if self.is_one() { 0.0 } else { f64::NAN };
        }
        if base_value == 0.0 && !self.is_one() {
            return f64::NAN;
        }
        match &self.magnitude {
            Magnitude::Small(value) => Math::log_base(*value as f64, base_value),
            Magnitude::Large(limbs) => {
                // log(v) = log(v / 2^(b - 64)) + log(2^(b - 64)), for b bits
                let bits = limbs::bit_length(limbs);
                Math::log_base(self.top_bits().0 as f64, base_value)
                    + (bits - 64) as f64 / Math::log_base(base_value, 2.0)
            }
        }
    }

    /// `BigInteger.Log10(value)`
    pub fn log10(&self) -> f64 {
        self.log_base(10.0)
    }

    /// The top 64 bits of a large magnitude, and whether any lower bit is
    /// set.
    pub(crate) fn top_bits(&self) -> (u64, bool) {
        let [low @ .., second, top] = self.limbs() else {
            return (self.low_limb(), false);
        };
        let pair = (u128::from(*top) << 64 | u128::from(*second)) << top.leading_zeros();
        ((pair >> 64) as u64, pair as u64 != 0 || low.iter().any(|&x| x != 0))
    }

    /// `BigInteger.CopySign(value, sign)`: the magnitude of `self` with the
    /// sign of `sign` (positive for zero).
    #[must_use]
    pub fn copy_sign(&self, sign: &Self) -> Self {
        Self { negative: sign.negative && !self.is_zero(), magnitude: self.magnitude.clone() }
    }

    /// `BigInteger.MaxMagnitude(x, y)`: the value farther from zero, or the
    /// positive one of two equally far.
    #[must_use]
    pub fn max_magnitude(&self, y: &Self) -> Self {
        match self.magnitude.cmp(&y.magnitude) {
            Ordering::Greater => self.clone(),
            Ordering::Equal if !self.negative => self.clone(),
            _ => y.clone(),
        }
    }

    /// `BigInteger.MinMagnitude(x, y)`: the value closer to zero, or the
    /// negative one of two equally close.
    #[must_use]
    pub fn min_magnitude(&self, y: &Self) -> Self {
        match self.magnitude.cmp(&y.magnitude) {
            Ordering::Less => self.clone(),
            Ordering::Equal if self.negative => self.clone(),
            _ => y.clone(),
        }
    }

    /// `BigInteger.Log2(value)`: the position of the highest set bit, 0 for
    /// zero. Fails with `ArgumentOutOfRangeException` for a negative number.
    pub fn log2(&self) -> Result<i64> {
        if self.negative {
            return Err(need_non_negative("value"));
        }
        Ok((limbs::bit_length(self.limbs()) as i64 - 1).max(0))
    }
}

impl Default for BigInteger {
    /// Zero, like `default(BigInteger)`.
    #[inline]
    fn default() -> Self {
        Self::ZERO
    }
}

impl Ord for BigInteger {
    #[inline]
    fn cmp(&self, other: &Self) -> Ordering {
        match (self.negative, other.negative) {
            (false, false) => self.magnitude.cmp(&other.magnitude),
            (true, true) => other.magnitude.cmp(&self.magnitude),
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
        }
    }
}

impl PartialOrd for BigInteger {
    #[inline]
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
