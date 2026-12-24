//! Conversions to and from the primitive number types.

use crate::big_integer::{BigInteger, Magnitude};
use crate::limbs;
use rustnet_system::{Decimal, Exception, Result};

macro_rules! integer_conversions {
    ($($t:ident $width:ident $overflow:expr;)*) => {$(
        impl From<$t> for BigInteger {
            #[inline]
            fn from(value: $t) -> Self {
                integer_conversions!(@from $width value)
            }
        }

        #[doc = concat!("`(", stringify!($t), ")value`: fails with `OverflowException` when it doesn't fit.")]
        impl TryFrom<&BigInteger> for $t {
            type Error = Exception;
            fn try_from(value: &BigInteger) -> Result<Self> {
                let magnitude = value.as_u128();
                let converted = if value.negative {
                    // The magnitude of the minimum is one above the maximum's.
                    match magnitude {
                        Some(m) if m <= <$t>::MIN.unsigned_abs_u128() => Some((m as $t).wrapping_neg()),
                        _ => None,
                    }
                } else {
                    magnitude.and_then(|m| <$t>::try_from(m).ok())
                };
                converted.ok_or_else(|| Exception::overflow_with_message($overflow))
            }
        }

        #[doc = concat!("`(", stringify!($t), ")value`: fails with `OverflowException` when it doesn't fit.")]
        impl TryFrom<BigInteger> for $t {
            type Error = Exception;
            #[inline]
            fn try_from(value: BigInteger) -> Result<Self> {
                <$t>::try_from(&value)
            }
        }
    )*};
    (@from narrow $value:ident) => {
        BigInteger::from_u64($value.below_zero(), $value.unsigned_abs_u128() as u64)
    };
    (@from wide $value:ident) => {
        BigInteger::from_u128($value.below_zero(), $value.unsigned_abs_u128())
    };
}

/// The sign and magnitude of signed and unsigned types alike.
pub(crate) trait Primitive {
    fn below_zero(self) -> bool;
    fn unsigned_abs_u128(self) -> u128;
}

macro_rules! primitives {
    ($($signed:ident)*; $($unsigned:ident)*) => {
        $(impl Primitive for $signed {
            #[inline]
            fn below_zero(self) -> bool {
                self < 0
            }
            #[inline]
            fn unsigned_abs_u128(self) -> u128 {
                self.unsigned_abs() as u128
            }
        })*
        $(impl Primitive for $unsigned {
            #[inline]
            fn below_zero(self) -> bool {
                false
            }
            #[inline]
            fn unsigned_abs_u128(self) -> u128 {
                self as u128
            }
        })*
    };
}

primitives!(i8 i16 i32 i64 i128 isize; u8 u16 u32 u64 u128 usize);

#[cfg(target_pointer_width = "64")]
const ISIZE_OVERFLOW: &str = "Value was either too large or too small for an Int64.";
#[cfg(not(target_pointer_width = "64"))]
const ISIZE_OVERFLOW: &str = "Value was either too large or too small for an Int32.";
#[cfg(target_pointer_width = "64")]
const USIZE_OVERFLOW: &str = "Value was either too large or too small for a UInt64.";
#[cfg(not(target_pointer_width = "64"))]
const USIZE_OVERFLOW: &str = "Value was either too large or too small for a UInt32.";

integer_conversions! {
    i8 narrow "Value was either too large or too small for a signed byte.";
    u8 narrow "Value was either too large or too small for an unsigned byte.";
    i16 narrow "Value was either too large or too small for an Int16.";
    u16 narrow "Value was either too large or too small for a UInt16.";
    i32 narrow "Value was either too large or too small for an Int32.";
    u32 narrow "Value was either too large or too small for a UInt32.";
    i64 narrow "Value was either too large or too small for an Int64.";
    u64 narrow "Value was either too large or too small for a UInt64.";
    isize narrow ISIZE_OVERFLOW;
    usize narrow USIZE_OVERFLOW;
    i128 wide "Value was either too large or too small for an Int128.";
    u128 wide "Value was either too large or too small for a UInt128.";
}

/// `(BigInteger)value`, truncated toward zero. Fails with
/// `OverflowException` for an infinity or NaN.
impl TryFrom<f64> for BigInteger {
    type Error = Exception;
    fn try_from(value: f64) -> Result<Self> {
        if value.is_nan() {
            return Err(Exception::overflow_with_message("The value is not a number."));
        }
        if value.is_infinite() {
            return Err(Exception::overflow_with_message("BigInteger cannot represent infinity."));
        }
        let magnitude = value.abs();
        if magnitude < 18_446_744_073_709_551_616.0 {
            return Ok(Self::from_u64(value < 0.0, magnitude as u64));
        }
        // An integer: 53 significant bits and a power of two.
        let bits = magnitude.to_bits();
        let exponent = (bits >> 52) - 1075;
        let mantissa = bits & ((1 << 52) - 1) | 1 << 52;
        Ok(Self::from_limbs(value < 0.0, limbs::shl(&[mantissa], exponent)))
    }
}

/// `(BigInteger)value`, truncated toward zero. Fails with
/// `OverflowException` for an infinity or NaN.
impl TryFrom<f32> for BigInteger {
    type Error = Exception;
    fn try_from(value: f32) -> Result<Self> {
        Self::try_from(f64::from(value))
    }
}

/// `(BigInteger)value`, truncated toward zero.
impl From<Decimal> for BigInteger {
    fn from(value: Decimal) -> Self {
        // 96 bits always fit.
        Self::from(i128::from(value))
    }
}

/// `(decimal)value`: fails with `OverflowException` when it doesn't fit.
impl TryFrom<&BigInteger> for Decimal {
    type Error = Exception;
    fn try_from(value: &BigInteger) -> Result<Self> {
        let magnitude = Decimal::try_from(value.as_u128().unwrap_or(u128::MAX))?;
        Ok(if value.negative { magnitude.negate() } else { magnitude })
    }
}

/// `(decimal)value`: fails with `OverflowException` when it doesn't fit.
impl TryFrom<BigInteger> for Decimal {
    type Error = Exception;
    fn try_from(value: BigInteger) -> Result<Self> {
        Self::try_from(&value)
    }
}

macro_rules! to_float {
    ($($t:ident $cast:expr, $mantissa_bits:expr;)*) => {$(
        #[doc = concat!("`(", $cast, ")value`: the nearest `", stringify!($t), "`, or an infinity when out of range.")]
        impl From<&BigInteger> for $t {
            fn from(value: &BigInteger) -> Self {
                let magnitude = match &value.magnitude {
                    Magnitude::Small(value) => *value as $t,
                    Magnitude::Large(limbs) => {
                        // The top 64 bits, with the lowest one standing for
                        // everything below: enough to round once, correctly.
                        let (top, sticky) = value.top_bits();
                        let exponent = limbs::bit_length(limbs) - 64;
                        if exponent >= <$t>::MAX_EXP as u64 {
                            <$t>::INFINITY
                        } else {
                            let bias = <$t>::MAX_EXP as u64 - 1;
                            let power_of_two = <$t>::from_bits(((exponent + bias) << $mantissa_bits) as _);
                            (top | u64::from(sticky)) as $t * power_of_two
                        }
                    }
                };
                if value.negative { -magnitude } else { magnitude }
            }
        }

        #[doc = concat!("`(", $cast, ")value`: the nearest `", stringify!($t), "`, or an infinity when out of range.")]
        impl From<BigInteger> for $t {
            #[inline]
            fn from(value: BigInteger) -> Self {
                Self::from(&value)
            }
        }
    )*};
}

to_float! { f64 "double", 52; f32 "float", 23; }
