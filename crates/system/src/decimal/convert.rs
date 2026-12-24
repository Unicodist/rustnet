//! Conversions to and from the other number types, and [`IConvertible`].

use super::{Decimal, MAX_MANTISSA, MAX_SCALE, SCALE_SHIFT, arithmetic, overflow};
use crate::convert::{
    OVERFLOW_BYTE, OVERFLOW_INT16, OVERFLOW_INT32, OVERFLOW_INT64, OVERFLOW_SBYTE, OVERFLOW_UINT16, OVERFLOW_UINT32,
    OVERFLOW_UINT64, invalid_cast,
};
use crate::globalization::IFormatProvider;
use crate::{DateTime, Exception, IConvertible, IFormattable, MidpointRounding, Result, TypeCode};

macro_rules! from_integer {
    ($($t:ty)*) => {$(
        impl From<$t> for Decimal {
            #[inline]
            #[allow(unused_comparisons)]
            fn from(value: $t) -> Self {
                let magnitude = if value < 0 { (value as u64).wrapping_neg() } else { value as u64 };
                Self::from_mantissa(u128::from(magnitude), 0, value < 0)
            }
        }
    )*};
}

from_integer!(i8 u8 i16 u16 i32 u32 i64 u64 isize usize);

/// `(decimal)value`: fails with `OverflowException` when it doesn't fit.
impl TryFrom<u128> for Decimal {
    type Error = Exception;
    fn try_from(value: u128) -> Result<Self> {
        if value > MAX_MANTISSA { Err(overflow()) } else { Ok(Self::from_mantissa(value, 0, false)) }
    }
}

/// `(decimal)value`: fails with `OverflowException` when it doesn't fit.
impl TryFrom<i128> for Decimal {
    type Error = Exception;
    fn try_from(value: i128) -> Result<Self> {
        let magnitude = Self::try_from(value.unsigned_abs())?;
        Ok(if value < 0 { magnitude.negate() } else { magnitude })
    }
}

impl Decimal {
    /// The integer part, which always fits an `i128`.
    #[inline]
    fn integer_part(self) -> i128 {
        let magnitude = arithmetic::round_to(self, 0, MidpointRounding::ToZero).mantissa() as i128;
        if self.is_negative() { -magnitude } else { magnitude }
    }
}

macro_rules! to_integer {
    ($($name:ident $dotnet:literal $t:ident $overflow:expr;)*) => {
        impl Decimal {
            $(
                #[doc = concat!("`Decimal.", $dotnet, "(value)`: drops the digits after the decimal point. Fails with `OverflowException` when the rest doesn't fit.")]
                #[doc = ""]
                #[doc = concat!("[`Convert::", stringify!($name), "`](crate::Convert::", stringify!($name), ") rounds instead, as in .NET.")]
                pub fn $name(value: Decimal) -> Result<$t> {
                    $t::try_from(value)
                }
            )*
        }

        $(to_integer!(@try_from $t $overflow);)*
    };
    (@try_from $t:ident $overflow:expr) => {
        #[doc = concat!("`(", stringify!($t), ")value`: drops the digits after the decimal point. Fails with `OverflowException` when the rest doesn't fit.")]
        impl TryFrom<Decimal> for $t {
            type Error = Exception;
            fn try_from(value: Decimal) -> Result<Self> {
                $t::try_from(value.integer_part()).map_err(|_| Exception::overflow_with_message($overflow))
            }
        }
    };
}

to_integer! {
    to_sbyte "ToSByte" i8 OVERFLOW_SBYTE;
    to_byte "ToByte" u8 OVERFLOW_BYTE;
    to_int16 "ToInt16" i16 OVERFLOW_INT16;
    to_uint16 "ToUInt16" u16 OVERFLOW_UINT16;
    to_int32 "ToInt32" i32 OVERFLOW_INT32;
    to_uint32 "ToUInt32" u32 OVERFLOW_UINT32;
    to_int64 "ToInt64" i64 OVERFLOW_INT64;
    to_uint64 "ToUInt64" u64 OVERFLOW_UINT64;
}

to_integer!(@try_from isize if usize::BITS == 64 { OVERFLOW_INT64 } else { OVERFLOW_INT32 });
to_integer!(@try_from usize if usize::BITS == 64 { OVERFLOW_UINT64 } else { OVERFLOW_UINT32 });
to_integer!(@try_from u128 "Arithmetic operation resulted in an overflow.");

/// `(Int128)value`: drops the digits after the decimal point.
impl From<Decimal> for i128 {
    fn from(value: Decimal) -> Self {
        value.integer_part()
    }
}

/// The powers of ten a `double` holds exactly, and six more it nearly does.
const POW10_F64: [f64; MAX_SCALE as usize + 1] = [
    1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14, 1e15, 1e16, 1e17, 1e18, 1e19, 1e20,
    1e21, 1e22, 1e23, 1e24, 1e25, 1e26, 1e27, 1e28,
];

/// `(decimal)value` and `new Decimal(double)`: rounded to 15 significant
/// digits, so `0.1` becomes exactly `0.1`. Fails with `OverflowException` for
/// NaN, infinities and values out of range.
impl TryFrom<f64> for Decimal {
    type Error = Exception;
    fn try_from(value: f64) -> Result<Self> {
        from_float(value, 15)
    }
}

/// `(decimal)value` and `new Decimal(float)`: rounded to 7 significant
/// digits. Fails with `OverflowException` for NaN, infinities and values out
/// of range.
impl TryFrom<f32> for Decimal {
    type Error = Exception;
    fn try_from(value: f32) -> Result<Self> {
        from_float(f64::from(value), 7)
    }
}

/// `DecCalc.VarDecFromR8` and `VarDecFromR4`, which differ only in the number
/// of significant digits. The steps matter: each may round.
fn from_float(value: f64, significant: i32) -> Result<Decimal> {
    // The exponent of a fraction in 0.5..1, as in `value = fraction * 2^exponent`.
    let exponent = ((value.to_bits() >> 52) & 0x7FF) as i32 - 1022;
    // Below 2^-94 not even a scale of 28 shows a digit.
    if exponent < -94 {
        return Ok(Decimal::ZERO);
    }
    if exponent > 96 {
        return Err(overflow());
    }
    let negative = value < 0.0;
    let mut digits = value.abs();

    // Scale to an integer with the wanted number of digits. 19728 is
    // log10(2) * 2^16.
    let mut power = significant - 1 - ((exponent * 19728) >> 16);
    if power >= 0 {
        power = power.min(MAX_SCALE as i32);
        digits *= POW10_F64[power as usize];
    } else if power != -1 || digits >= POW10_F64[significant as usize] {
        digits /= POW10_F64[-power as usize];
    } else {
        power = 0;
    }
    if digits < POW10_F64[significant as usize - 1] && power < MAX_SCALE as i32 {
        digits *= 10.0;
        power += 1;
    }

    let mantissa = u128::from(digits.round_ties_even() as u64);
    if mantissa == 0 {
        return Ok(Decimal::ZERO);
    }
    if power < 0 {
        let mantissa = mantissa * arithmetic::POW10[-power as usize];
        return if mantissa > MAX_MANTISSA {
            Err(overflow())
        } else {
            Ok(Decimal::from_mantissa(mantissa, 0, negative))
        };
    }
    // At most all digits but one, which may leave a zero: 0.0001 becomes
    // 0.00010.
    let value = Decimal::from_mantissa(mantissa, power as u32, negative);
    Ok(arithmetic::trim_some_zeros(value, significant as u32 - 1))
}

impl Decimal {
    /// `Decimal.ToDouble(d)`: about 15 to 17 digits survive.
    pub fn to_double(value: Decimal) -> f64 {
        const TWO_POW_64: f64 = 18_446_744_073_709_551_616.0;
        // Like .NET, not the nearest `f64` in every case: these are up to
        // four roundings.
        let magnitude = (value.low as f64 + f64::from(value.high) * TWO_POW_64)
            / POW10_F64[((value.flags >> SCALE_SHIFT) & 0xFF) as usize];
        if value.is_negative() { -magnitude } else { magnitude }
    }

    /// `Decimal.ToSingle(d)`: about 6 to 9 digits survive.
    pub fn to_single(value: Decimal) -> f32 {
        Self::to_double(value) as f32
    }
}

/// `(double)value`: see [`Decimal::to_double`].
impl From<Decimal> for f64 {
    #[inline]
    fn from(value: Decimal) -> Self {
        Decimal::to_double(value)
    }
}

/// `(float)value`: see [`Decimal::to_single`].
impl From<Decimal> for f32 {
    #[inline]
    fn from(value: Decimal) -> Self {
        Decimal::to_single(value)
    }
}

macro_rules! rounded_conversions {
    ($($name:ident $t:ty;)*) => {$(
        fn $name(&self, _: Option<&dyn IFormatProvider>) -> Result<$t> {
            Decimal::$name(self.round())
        }
    )*};
}

/// The conversions `Convert` makes: to integers they round half to even,
/// while `Decimal.ToInt32` and the casts truncate.
impl IConvertible for Decimal {
    fn get_type_code(&self) -> TypeCode {
        TypeCode::Decimal
    }
    fn to_boolean(&self, _: Option<&dyn IFormatProvider>) -> Result<bool> {
        Ok(!self.is_zero())
    }
    fn to_char(&self, _: Option<&dyn IFormatProvider>) -> Result<char> {
        Err(invalid_cast(TypeCode::Decimal, TypeCode::Char))
    }
    rounded_conversions! {
        to_sbyte i8;
        to_byte u8;
        to_int16 i16;
        to_uint16 u16;
        to_int32 i32;
        to_uint32 u32;
        to_int64 i64;
        to_uint64 u64;
    }
    fn to_single(&self, _: Option<&dyn IFormatProvider>) -> Result<f32> {
        Ok(Decimal::to_single(*self))
    }
    fn to_double(&self, _: Option<&dyn IFormatProvider>) -> Result<f64> {
        Ok(Decimal::to_double(*self))
    }
    fn to_decimal(&self, _: Option<&dyn IFormatProvider>) -> Result<Decimal> {
        Ok(*self)
    }
    fn to_date_time(&self, _: Option<&dyn IFormatProvider>) -> Result<DateTime> {
        Err(invalid_cast(TypeCode::Decimal, TypeCode::DateTime))
    }
    fn to_string_provider(&self, provider: Option<&dyn IFormatProvider>) -> String {
        self.to_string_format_provider("", provider).unwrap_or_default()
    }
}
