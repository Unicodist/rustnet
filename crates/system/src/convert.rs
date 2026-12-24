//! `System.Convert`, `System.IConvertible` and `System.TypeCode`.

use crate::globalization::IFormatProvider;
use crate::{DateTime, Decimal, Exception, IFormattable, IParsable, Result};

/// `System.TypeCode`: the type of an [`IConvertible`] value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TypeCode {
    /// `TypeCode.Empty` (a null reference)
    Empty = 0,
    /// `TypeCode.Object`
    Object = 1,
    /// `TypeCode.DBNull`
    DBNull = 2,
    /// `TypeCode.Boolean`
    Boolean = 3,
    /// `TypeCode.Char`
    Char = 4,
    /// `TypeCode.SByte`
    SByte = 5,
    /// `TypeCode.Byte`
    Byte = 6,
    /// `TypeCode.Int16`
    Int16 = 7,
    /// `TypeCode.UInt16`
    UInt16 = 8,
    /// `TypeCode.Int32`
    Int32 = 9,
    /// `TypeCode.UInt32`
    UInt32 = 10,
    /// `TypeCode.Int64`
    Int64 = 11,
    /// `TypeCode.UInt64`
    UInt64 = 12,
    /// `TypeCode.Single`
    Single = 13,
    /// `TypeCode.Double`
    Double = 14,
    /// `TypeCode.Decimal`
    Decimal = 15,
    /// `TypeCode.DateTime`
    DateTime = 16,
    /// `TypeCode.String`
    String = 18,
}

impl TypeCode {
    /// The .NET type name, as used in `InvalidCastException` messages.
    pub fn type_name(self) -> &'static str {
        match self {
            Self::Empty => "Empty",
            Self::Object => "Object",
            Self::DBNull => "DBNull",
            Self::Boolean => "Boolean",
            Self::Char => "Char",
            Self::SByte => "SByte",
            Self::Byte => "Byte",
            Self::Int16 => "Int16",
            Self::UInt16 => "UInt16",
            Self::Int32 => "Int32",
            Self::UInt32 => "UInt32",
            Self::Int64 => "Int64",
            Self::UInt64 => "UInt64",
            Self::Single => "Single",
            Self::Double => "Double",
            Self::Decimal => "Decimal",
            Self::DateTime => "DateTime",
            Self::String => "String",
        }
    }
}

pub(crate) fn invalid_cast(from: TypeCode, to: TypeCode) -> Exception {
    Exception::invalid_cast(format!("Invalid cast from '{}' to '{}'.", from.type_name(), to.type_name()))
}

fn overflow(message: &str) -> Exception {
    Exception::overflow_with_message(message)
}

const OVERFLOW_CHAR: &str = "Value was either too large or too small for a character.";
pub(crate) const OVERFLOW_SBYTE: &str = "Value was either too large or too small for a signed byte.";
pub(crate) const OVERFLOW_BYTE: &str = "Value was either too large or too small for an unsigned byte.";
pub(crate) const OVERFLOW_INT16: &str = "Value was either too large or too small for an Int16.";
pub(crate) const OVERFLOW_UINT16: &str = "Value was either too large or too small for a UInt16.";
pub(crate) const OVERFLOW_INT32: &str = "Value was either too large or too small for an Int32.";
pub(crate) const OVERFLOW_UINT32: &str = "Value was either too large or too small for a UInt32.";
pub(crate) const OVERFLOW_INT64: &str = "Value was either too large or too small for an Int64.";
pub(crate) const OVERFLOW_UINT64: &str = "Value was either too large or too small for a UInt64.";

/// `System.IConvertible`: conversion of a value to each primitive type,
/// with .NET's rules (range checks, round-half-to-even from floating point,
/// `InvalidCastException` for meaningless conversions).
///
/// Implemented for `bool`, `char`, the integer types up to 64 bits, `f32`,
/// `f64`, [`Decimal`], `str`, `String` and [`DateTime`]. Usually called through
/// [`Convert`].
///
/// `char` is a Unicode scalar value in Rust rather than a UTF-16 code unit,
/// so `to_char` accepts every scalar value (up to `0x10FFFF`) and rejects
/// surrogates, where .NET accepts `0..=0xFFFF`.
pub trait IConvertible {
    /// `GetTypeCode()`
    fn get_type_code(&self) -> TypeCode;
    /// `ToBoolean(provider)`
    fn to_boolean(&self, provider: Option<&dyn IFormatProvider>) -> Result<bool>;
    /// `ToChar(provider)`
    fn to_char(&self, provider: Option<&dyn IFormatProvider>) -> Result<char>;
    /// `ToSByte(provider)`
    fn to_sbyte(&self, provider: Option<&dyn IFormatProvider>) -> Result<i8>;
    /// `ToByte(provider)`
    fn to_byte(&self, provider: Option<&dyn IFormatProvider>) -> Result<u8>;
    /// `ToInt16(provider)`
    fn to_int16(&self, provider: Option<&dyn IFormatProvider>) -> Result<i16>;
    /// `ToUInt16(provider)`
    fn to_uint16(&self, provider: Option<&dyn IFormatProvider>) -> Result<u16>;
    /// `ToInt32(provider)`
    fn to_int32(&self, provider: Option<&dyn IFormatProvider>) -> Result<i32>;
    /// `ToUInt32(provider)`
    fn to_uint32(&self, provider: Option<&dyn IFormatProvider>) -> Result<u32>;
    /// `ToInt64(provider)`
    fn to_int64(&self, provider: Option<&dyn IFormatProvider>) -> Result<i64>;
    /// `ToUInt64(provider)`
    fn to_uint64(&self, provider: Option<&dyn IFormatProvider>) -> Result<u64>;
    /// `ToSingle(provider)`
    fn to_single(&self, provider: Option<&dyn IFormatProvider>) -> Result<f32>;
    /// `ToDouble(provider)`
    fn to_double(&self, provider: Option<&dyn IFormatProvider>) -> Result<f64>;
    /// `ToDecimal(provider)`
    fn to_decimal(&self, provider: Option<&dyn IFormatProvider>) -> Result<Decimal>;
    /// `ToDateTime(provider)`
    fn to_date_time(&self, provider: Option<&dyn IFormatProvider>) -> Result<DateTime>;
    /// `ToString(provider)`
    fn to_string_provider(&self, provider: Option<&dyn IFormatProvider>) -> String;
}

impl<T: IConvertible + ?Sized> IConvertible for &T {
    fn get_type_code(&self) -> TypeCode {
        (**self).get_type_code()
    }
    fn to_boolean(&self, p: Option<&dyn IFormatProvider>) -> Result<bool> {
        (**self).to_boolean(p)
    }
    fn to_char(&self, p: Option<&dyn IFormatProvider>) -> Result<char> {
        (**self).to_char(p)
    }
    fn to_sbyte(&self, p: Option<&dyn IFormatProvider>) -> Result<i8> {
        (**self).to_sbyte(p)
    }
    fn to_byte(&self, p: Option<&dyn IFormatProvider>) -> Result<u8> {
        (**self).to_byte(p)
    }
    fn to_int16(&self, p: Option<&dyn IFormatProvider>) -> Result<i16> {
        (**self).to_int16(p)
    }
    fn to_uint16(&self, p: Option<&dyn IFormatProvider>) -> Result<u16> {
        (**self).to_uint16(p)
    }
    fn to_int32(&self, p: Option<&dyn IFormatProvider>) -> Result<i32> {
        (**self).to_int32(p)
    }
    fn to_uint32(&self, p: Option<&dyn IFormatProvider>) -> Result<u32> {
        (**self).to_uint32(p)
    }
    fn to_int64(&self, p: Option<&dyn IFormatProvider>) -> Result<i64> {
        (**self).to_int64(p)
    }
    fn to_uint64(&self, p: Option<&dyn IFormatProvider>) -> Result<u64> {
        (**self).to_uint64(p)
    }
    fn to_single(&self, p: Option<&dyn IFormatProvider>) -> Result<f32> {
        (**self).to_single(p)
    }
    fn to_double(&self, p: Option<&dyn IFormatProvider>) -> Result<f64> {
        (**self).to_double(p)
    }
    fn to_decimal(&self, p: Option<&dyn IFormatProvider>) -> Result<Decimal> {
        (**self).to_decimal(p)
    }
    fn to_date_time(&self, p: Option<&dyn IFormatProvider>) -> Result<DateTime> {
        (**self).to_date_time(p)
    }
    fn to_string_provider(&self, p: Option<&dyn IFormatProvider>) -> String {
        (**self).to_string_provider(p)
    }
}

/// A range-checked integer conversion from an `i128` value.
fn int_from<T: TryFrom<i128>>(value: i128, message: &str) -> Result<T> {
    T::try_from(value).map_err(|_| overflow(message))
}

fn char_from(value: i128) -> Result<char> {
    u32::try_from(value).ok().and_then(char::from_u32).ok_or_else(|| overflow(OVERFLOW_CHAR))
}

macro_rules! integer_convertible {
    ($($t:ty => $code:ident;)*) => {$(
        impl IConvertible for $t {
            fn get_type_code(&self) -> TypeCode { TypeCode::$code }
            fn to_boolean(&self, _: Option<&dyn IFormatProvider>) -> Result<bool> { Ok(*self != 0) }
            fn to_char(&self, _: Option<&dyn IFormatProvider>) -> Result<char> { char_from(*self as i128) }
            fn to_sbyte(&self, _: Option<&dyn IFormatProvider>) -> Result<i8> { int_from(*self as i128, OVERFLOW_SBYTE) }
            fn to_byte(&self, _: Option<&dyn IFormatProvider>) -> Result<u8> { int_from(*self as i128, OVERFLOW_BYTE) }
            fn to_int16(&self, _: Option<&dyn IFormatProvider>) -> Result<i16> { int_from(*self as i128, OVERFLOW_INT16) }
            fn to_uint16(&self, _: Option<&dyn IFormatProvider>) -> Result<u16> { int_from(*self as i128, OVERFLOW_UINT16) }
            fn to_int32(&self, _: Option<&dyn IFormatProvider>) -> Result<i32> { int_from(*self as i128, OVERFLOW_INT32) }
            fn to_uint32(&self, _: Option<&dyn IFormatProvider>) -> Result<u32> { int_from(*self as i128, OVERFLOW_UINT32) }
            fn to_int64(&self, _: Option<&dyn IFormatProvider>) -> Result<i64> { int_from(*self as i128, OVERFLOW_INT64) }
            fn to_uint64(&self, _: Option<&dyn IFormatProvider>) -> Result<u64> { int_from(*self as i128, OVERFLOW_UINT64) }
            fn to_single(&self, _: Option<&dyn IFormatProvider>) -> Result<f32> { Ok(*self as f32) }
            fn to_double(&self, _: Option<&dyn IFormatProvider>) -> Result<f64> { Ok(*self as f64) }
            fn to_decimal(&self, _: Option<&dyn IFormatProvider>) -> Result<Decimal> { Ok(Decimal::from(*self)) }
            fn to_date_time(&self, _: Option<&dyn IFormatProvider>) -> Result<DateTime> {
                Err(invalid_cast(TypeCode::$code, TypeCode::DateTime))
            }
            fn to_string_provider(&self, provider: Option<&dyn IFormatProvider>) -> String {
                self.to_string_format_provider("", provider).unwrap_or_default()
            }
        }
    )*};
}

integer_convertible! {
    i8 => SByte;
    u8 => Byte;
    i16 => Int16;
    u16 => UInt16;
    i32 => Int32;
    u32 => UInt32;
    i64 => Int64;
    u64 => UInt64;
}

/// `Convert.ToInt32(double)`: round half to even, failing outside the range.
fn f64_to_i32(value: f64) -> Result<i32> {
    if (-2_147_483_648.5..2_147_483_647.5).contains(&value) {
        Ok(value.round_ties_even() as i32)
    } else {
        Err(overflow(OVERFLOW_INT32))
    }
}

macro_rules! float_convertible {
    ($($t:ty => $code:ident;)*) => {$(
        impl IConvertible for $t {
            fn get_type_code(&self) -> TypeCode { TypeCode::$code }
            fn to_boolean(&self, _: Option<&dyn IFormatProvider>) -> Result<bool> { Ok(*self != 0.0) }
            fn to_char(&self, _: Option<&dyn IFormatProvider>) -> Result<char> {
                Err(invalid_cast(TypeCode::$code, TypeCode::Char))
            }
            // Like .NET, the narrow types go through Int32 first.
            fn to_sbyte(&self, _: Option<&dyn IFormatProvider>) -> Result<i8> {
                int_from(i128::from(f64_to_i32(*self as f64)?), OVERFLOW_SBYTE)
            }
            fn to_byte(&self, _: Option<&dyn IFormatProvider>) -> Result<u8> {
                int_from(i128::from(f64_to_i32(*self as f64)?), OVERFLOW_BYTE)
            }
            fn to_int16(&self, _: Option<&dyn IFormatProvider>) -> Result<i16> {
                int_from(i128::from(f64_to_i32(*self as f64)?), OVERFLOW_INT16)
            }
            fn to_uint16(&self, _: Option<&dyn IFormatProvider>) -> Result<u16> {
                int_from(i128::from(f64_to_i32(*self as f64)?), OVERFLOW_UINT16)
            }
            fn to_int32(&self, _: Option<&dyn IFormatProvider>) -> Result<i32> { f64_to_i32(*self as f64) }
            fn to_uint32(&self, _: Option<&dyn IFormatProvider>) -> Result<u32> {
                let value = *self as f64;
                if (-0.5..4_294_967_295.5).contains(&value) {
                    Ok(value.round_ties_even() as u32)
                } else {
                    Err(overflow(OVERFLOW_UINT32))
                }
            }
            fn to_int64(&self, _: Option<&dyn IFormatProvider>) -> Result<i64> {
                // checked((long)Math.Round(value))
                let r = (*self as f64).round_ties_even();
                if (-9_223_372_036_854_775_808.0..9_223_372_036_854_775_808.0).contains(&r) {
                    Ok(r as i64)
                } else {
                    Err(overflow(OVERFLOW_INT64))
                }
            }
            fn to_uint64(&self, _: Option<&dyn IFormatProvider>) -> Result<u64> {
                let r = (*self as f64).round_ties_even();
                if (0.0..18_446_744_073_709_551_616.0).contains(&r) {
                    Ok(r as u64)
                } else {
                    Err(overflow(OVERFLOW_UINT64))
                }
            }
            fn to_single(&self, _: Option<&dyn IFormatProvider>) -> Result<f32> { Ok(*self as f32) }
            fn to_double(&self, _: Option<&dyn IFormatProvider>) -> Result<f64> { Ok(*self as f64) }
            fn to_decimal(&self, _: Option<&dyn IFormatProvider>) -> Result<Decimal> { Decimal::try_from(*self) }
            fn to_date_time(&self, _: Option<&dyn IFormatProvider>) -> Result<DateTime> {
                Err(invalid_cast(TypeCode::$code, TypeCode::DateTime))
            }
            fn to_string_provider(&self, provider: Option<&dyn IFormatProvider>) -> String {
                self.to_string_format_provider("", provider).unwrap_or_default()
            }
        }
    )*};
}

float_convertible! {
    f32 => Single;
    f64 => Double;
}

impl IConvertible for bool {
    fn get_type_code(&self) -> TypeCode {
        TypeCode::Boolean
    }
    fn to_boolean(&self, _: Option<&dyn IFormatProvider>) -> Result<bool> {
        Ok(*self)
    }
    fn to_char(&self, _: Option<&dyn IFormatProvider>) -> Result<char> {
        Err(invalid_cast(TypeCode::Boolean, TypeCode::Char))
    }
    fn to_sbyte(&self, _: Option<&dyn IFormatProvider>) -> Result<i8> {
        Ok(i8::from(*self))
    }
    fn to_byte(&self, _: Option<&dyn IFormatProvider>) -> Result<u8> {
        Ok(u8::from(*self))
    }
    fn to_int16(&self, _: Option<&dyn IFormatProvider>) -> Result<i16> {
        Ok(i16::from(*self))
    }
    fn to_uint16(&self, _: Option<&dyn IFormatProvider>) -> Result<u16> {
        Ok(u16::from(*self))
    }
    fn to_int32(&self, _: Option<&dyn IFormatProvider>) -> Result<i32> {
        Ok(i32::from(*self))
    }
    fn to_uint32(&self, _: Option<&dyn IFormatProvider>) -> Result<u32> {
        Ok(u32::from(*self))
    }
    fn to_int64(&self, _: Option<&dyn IFormatProvider>) -> Result<i64> {
        Ok(i64::from(*self))
    }
    fn to_uint64(&self, _: Option<&dyn IFormatProvider>) -> Result<u64> {
        Ok(u64::from(*self))
    }
    fn to_single(&self, _: Option<&dyn IFormatProvider>) -> Result<f32> {
        Ok(f32::from(u8::from(*self)))
    }
    fn to_double(&self, _: Option<&dyn IFormatProvider>) -> Result<f64> {
        Ok(f64::from(u8::from(*self)))
    }
    fn to_decimal(&self, _: Option<&dyn IFormatProvider>) -> Result<Decimal> {
        Ok(Decimal::from(u8::from(*self)))
    }
    fn to_date_time(&self, _: Option<&dyn IFormatProvider>) -> Result<DateTime> {
        Err(invalid_cast(TypeCode::Boolean, TypeCode::DateTime))
    }
    /// `Boolean.ToString()`: `"True"` or `"False"`.
    fn to_string_provider(&self, _: Option<&dyn IFormatProvider>) -> String {
        (if *self { "True" } else { "False" }).to_owned()
    }
}

impl IConvertible for char {
    fn get_type_code(&self) -> TypeCode {
        TypeCode::Char
    }
    fn to_boolean(&self, _: Option<&dyn IFormatProvider>) -> Result<bool> {
        Err(invalid_cast(TypeCode::Char, TypeCode::Boolean))
    }
    fn to_char(&self, _: Option<&dyn IFormatProvider>) -> Result<char> {
        Ok(*self)
    }
    fn to_sbyte(&self, _: Option<&dyn IFormatProvider>) -> Result<i8> {
        int_from(i128::from(u32::from(*self)), OVERFLOW_SBYTE)
    }
    fn to_byte(&self, _: Option<&dyn IFormatProvider>) -> Result<u8> {
        int_from(i128::from(u32::from(*self)), OVERFLOW_BYTE)
    }
    fn to_int16(&self, _: Option<&dyn IFormatProvider>) -> Result<i16> {
        int_from(i128::from(u32::from(*self)), OVERFLOW_INT16)
    }
    fn to_uint16(&self, _: Option<&dyn IFormatProvider>) -> Result<u16> {
        int_from(i128::from(u32::from(*self)), OVERFLOW_UINT16)
    }
    fn to_int32(&self, _: Option<&dyn IFormatProvider>) -> Result<i32> {
        Ok(u32::from(*self) as i32)
    }
    fn to_uint32(&self, _: Option<&dyn IFormatProvider>) -> Result<u32> {
        Ok(u32::from(*self))
    }
    fn to_int64(&self, _: Option<&dyn IFormatProvider>) -> Result<i64> {
        Ok(i64::from(u32::from(*self)))
    }
    fn to_uint64(&self, _: Option<&dyn IFormatProvider>) -> Result<u64> {
        Ok(u64::from(u32::from(*self)))
    }
    fn to_single(&self, _: Option<&dyn IFormatProvider>) -> Result<f32> {
        Err(invalid_cast(TypeCode::Char, TypeCode::Single))
    }
    fn to_double(&self, _: Option<&dyn IFormatProvider>) -> Result<f64> {
        Err(invalid_cast(TypeCode::Char, TypeCode::Double))
    }
    fn to_decimal(&self, _: Option<&dyn IFormatProvider>) -> Result<Decimal> {
        Err(invalid_cast(TypeCode::Char, TypeCode::Decimal))
    }
    fn to_date_time(&self, _: Option<&dyn IFormatProvider>) -> Result<DateTime> {
        Err(invalid_cast(TypeCode::Char, TypeCode::DateTime))
    }
    fn to_string_provider(&self, _: Option<&dyn IFormatProvider>) -> String {
        self.to_string()
    }
}

/// `Boolean.Parse`: `True`/`False` in any case, ignoring surrounding
/// whitespace and trailing NULs.
fn parse_boolean(value: &str) -> Result<bool> {
    let trimmed = value.trim_matches(|c: char| c.is_whitespace() || c == '\0');
    if trimmed.eq_ignore_ascii_case("True") {
        Ok(true)
    } else if trimmed.eq_ignore_ascii_case("False") {
        Ok(false)
    } else {
        Err(Exception::format(format!("String '{value}' was not recognized as a valid Boolean.")))
    }
}

impl IConvertible for str {
    fn get_type_code(&self) -> TypeCode {
        TypeCode::String
    }
    fn to_boolean(&self, _: Option<&dyn IFormatProvider>) -> Result<bool> {
        parse_boolean(self)
    }
    fn to_char(&self, _: Option<&dyn IFormatProvider>) -> Result<char> {
        let mut chars = self.chars();
        match (chars.next(), chars.next()) {
            (Some(c), None) => Ok(c),
            _ => Err(Exception::format("String must be exactly one character long.")),
        }
    }
    fn to_sbyte(&self, p: Option<&dyn IFormatProvider>) -> Result<i8> {
        i8::parse_provider(self, p)
    }
    fn to_byte(&self, p: Option<&dyn IFormatProvider>) -> Result<u8> {
        u8::parse_provider(self, p)
    }
    fn to_int16(&self, p: Option<&dyn IFormatProvider>) -> Result<i16> {
        i16::parse_provider(self, p)
    }
    fn to_uint16(&self, p: Option<&dyn IFormatProvider>) -> Result<u16> {
        u16::parse_provider(self, p)
    }
    fn to_int32(&self, p: Option<&dyn IFormatProvider>) -> Result<i32> {
        i32::parse_provider(self, p)
    }
    fn to_uint32(&self, p: Option<&dyn IFormatProvider>) -> Result<u32> {
        u32::parse_provider(self, p)
    }
    fn to_int64(&self, p: Option<&dyn IFormatProvider>) -> Result<i64> {
        i64::parse_provider(self, p)
    }
    fn to_uint64(&self, p: Option<&dyn IFormatProvider>) -> Result<u64> {
        u64::parse_provider(self, p)
    }
    fn to_single(&self, p: Option<&dyn IFormatProvider>) -> Result<f32> {
        f32::parse_provider(self, p)
    }
    fn to_double(&self, p: Option<&dyn IFormatProvider>) -> Result<f64> {
        f64::parse_provider(self, p)
    }
    fn to_decimal(&self, p: Option<&dyn IFormatProvider>) -> Result<Decimal> {
        Decimal::parse_provider(self, p)
    }
    fn to_date_time(&self, _: Option<&dyn IFormatProvider>) -> Result<DateTime> {
        DateTime::parse(self)
    }
    fn to_string_provider(&self, _: Option<&dyn IFormatProvider>) -> String {
        self.to_owned()
    }
}

impl IConvertible for String {
    fn get_type_code(&self) -> TypeCode {
        TypeCode::String
    }
    fn to_boolean(&self, p: Option<&dyn IFormatProvider>) -> Result<bool> {
        self.as_str().to_boolean(p)
    }
    fn to_char(&self, p: Option<&dyn IFormatProvider>) -> Result<char> {
        self.as_str().to_char(p)
    }
    fn to_sbyte(&self, p: Option<&dyn IFormatProvider>) -> Result<i8> {
        self.as_str().to_sbyte(p)
    }
    fn to_byte(&self, p: Option<&dyn IFormatProvider>) -> Result<u8> {
        self.as_str().to_byte(p)
    }
    fn to_int16(&self, p: Option<&dyn IFormatProvider>) -> Result<i16> {
        self.as_str().to_int16(p)
    }
    fn to_uint16(&self, p: Option<&dyn IFormatProvider>) -> Result<u16> {
        self.as_str().to_uint16(p)
    }
    fn to_int32(&self, p: Option<&dyn IFormatProvider>) -> Result<i32> {
        self.as_str().to_int32(p)
    }
    fn to_uint32(&self, p: Option<&dyn IFormatProvider>) -> Result<u32> {
        self.as_str().to_uint32(p)
    }
    fn to_int64(&self, p: Option<&dyn IFormatProvider>) -> Result<i64> {
        self.as_str().to_int64(p)
    }
    fn to_uint64(&self, p: Option<&dyn IFormatProvider>) -> Result<u64> {
        self.as_str().to_uint64(p)
    }
    fn to_single(&self, p: Option<&dyn IFormatProvider>) -> Result<f32> {
        self.as_str().to_single(p)
    }
    fn to_double(&self, p: Option<&dyn IFormatProvider>) -> Result<f64> {
        self.as_str().to_double(p)
    }
    fn to_decimal(&self, p: Option<&dyn IFormatProvider>) -> Result<Decimal> {
        self.as_str().to_decimal(p)
    }
    fn to_date_time(&self, p: Option<&dyn IFormatProvider>) -> Result<DateTime> {
        self.as_str().to_date_time(p)
    }
    fn to_string_provider(&self, _: Option<&dyn IFormatProvider>) -> String {
        self.clone()
    }
}

impl IConvertible for DateTime {
    fn get_type_code(&self) -> TypeCode {
        TypeCode::DateTime
    }
    fn to_boolean(&self, _: Option<&dyn IFormatProvider>) -> Result<bool> {
        Err(invalid_cast(TypeCode::DateTime, TypeCode::Boolean))
    }
    fn to_char(&self, _: Option<&dyn IFormatProvider>) -> Result<char> {
        Err(invalid_cast(TypeCode::DateTime, TypeCode::Char))
    }
    fn to_sbyte(&self, _: Option<&dyn IFormatProvider>) -> Result<i8> {
        Err(invalid_cast(TypeCode::DateTime, TypeCode::SByte))
    }
    fn to_byte(&self, _: Option<&dyn IFormatProvider>) -> Result<u8> {
        Err(invalid_cast(TypeCode::DateTime, TypeCode::Byte))
    }
    fn to_int16(&self, _: Option<&dyn IFormatProvider>) -> Result<i16> {
        Err(invalid_cast(TypeCode::DateTime, TypeCode::Int16))
    }
    fn to_uint16(&self, _: Option<&dyn IFormatProvider>) -> Result<u16> {
        Err(invalid_cast(TypeCode::DateTime, TypeCode::UInt16))
    }
    fn to_int32(&self, _: Option<&dyn IFormatProvider>) -> Result<i32> {
        Err(invalid_cast(TypeCode::DateTime, TypeCode::Int32))
    }
    fn to_uint32(&self, _: Option<&dyn IFormatProvider>) -> Result<u32> {
        Err(invalid_cast(TypeCode::DateTime, TypeCode::UInt32))
    }
    fn to_int64(&self, _: Option<&dyn IFormatProvider>) -> Result<i64> {
        Err(invalid_cast(TypeCode::DateTime, TypeCode::Int64))
    }
    fn to_uint64(&self, _: Option<&dyn IFormatProvider>) -> Result<u64> {
        Err(invalid_cast(TypeCode::DateTime, TypeCode::UInt64))
    }
    fn to_single(&self, _: Option<&dyn IFormatProvider>) -> Result<f32> {
        Err(invalid_cast(TypeCode::DateTime, TypeCode::Single))
    }
    fn to_double(&self, _: Option<&dyn IFormatProvider>) -> Result<f64> {
        Err(invalid_cast(TypeCode::DateTime, TypeCode::Double))
    }
    fn to_decimal(&self, _: Option<&dyn IFormatProvider>) -> Result<Decimal> {
        Err(invalid_cast(TypeCode::DateTime, TypeCode::Decimal))
    }
    fn to_date_time(&self, _: Option<&dyn IFormatProvider>) -> Result<DateTime> {
        Ok(*self)
    }
    fn to_string_provider(&self, _: Option<&dyn IFormatProvider>) -> String {
        self.to_string()
    }
}

/// `System.Base64FormattingOptions`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Base64FormattingOptions {
    /// `None`
    #[default]
    None,
    /// `InsertLineBreaks`: a `\r\n` after every 76 characters.
    InsertLineBreaks,
}

/// `System.Convert`: conversions between base types, number bases, Base64
/// and hex.
///
/// ```
/// use rustnet_system::Convert;
///
/// assert_eq!(Convert::to_int32(2.5)?, 2); // round half to even
/// assert_eq!(Convert::to_int32("  42 ")?, 42);
/// assert_eq!(Convert::to_boolean("TRUE")?, true);
/// assert_eq!(Convert::to_int32_from_base("ff", 16)?, 255);
/// assert_eq!(Convert::to_string_base(255i32, 2)?, "11111111");
/// assert_eq!(Convert::to_base64_string(b"rustnet"), "cnVzdG5ldA==");
/// assert_eq!(Convert::from_base64_string("cnVzdG5ldA==")?, b"rustnet");
/// assert_eq!(Convert::to_hex_string(&[0xDE, 0xAD]), "DEAD");
/// assert!(Convert::to_byte(300).is_err());
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
#[derive(Debug, Clone, Copy)]
pub struct Convert;

macro_rules! convert_methods {
    ($($(#[$doc:meta])* $name:ident, $name_provider:ident -> $t:ty;)*) => {
        impl Convert {
            $(
                $(#[$doc])*
                pub fn $name(value: impl IConvertible) -> Result<$t> {
                    value.$name(None)
                }
                #[doc = concat!("The `(value, provider)` overload of [`", stringify!($name), "`](Self::", stringify!($name), ").")]
                pub fn $name_provider(value: impl IConvertible, provider: Option<&dyn IFormatProvider>) -> Result<$t> {
                    value.$name(provider)
                }
            )*
        }
    };
}

convert_methods! {
    /// `Convert.ToBoolean(value)`: numbers are `true` when non-zero; strings
    /// must be `True` or `False` in any case.
    to_boolean, to_boolean_provider -> bool;
    /// `Convert.ToChar(value)`
    to_char, to_char_provider -> char;
    /// `Convert.ToSByte(value)`
    to_sbyte, to_sbyte_provider -> i8;
    /// `Convert.ToByte(value)`
    to_byte, to_byte_provider -> u8;
    /// `Convert.ToInt16(value)`
    to_int16, to_int16_provider -> i16;
    /// `Convert.ToUInt16(value)`
    to_uint16, to_uint16_provider -> u16;
    /// `Convert.ToInt32(value)`: floating-point values round half to even.
    to_int32, to_int32_provider -> i32;
    /// `Convert.ToUInt32(value)`
    to_uint32, to_uint32_provider -> u32;
    /// `Convert.ToInt64(value)`
    to_int64, to_int64_provider -> i64;
    /// `Convert.ToUInt64(value)`
    to_uint64, to_uint64_provider -> u64;
    /// `Convert.ToSingle(value)`
    to_single, to_single_provider -> f32;
    /// `Convert.ToDouble(value)`
    to_double, to_double_provider -> f64;
    /// `Convert.ToDecimal(value)`: `f64` rounds to 15 significant digits,
    /// `f32` to 7.
    to_decimal, to_decimal_provider -> Decimal;
    /// `Convert.ToDateTime(value)`
    to_date_time, to_date_time_provider -> DateTime;
}

/// Integer types [`Convert::to_string_base`] accepts.
pub trait ConvertToBase: Copy {
    #[doc(hidden)]
    fn to_base_string(value: Self, to_base: u32) -> Result<String>;
}

macro_rules! to_base {
    ($($t:ty, $u:ty;)*) => {$(
        impl ConvertToBase for $t {
            fn to_base_string(value: Self, to_base: u32) -> Result<String> {
                let bits = value as $u;
                Ok(match to_base {
                    2 => format!("{bits:b}"),
                    8 => format!("{bits:o}"),
                    10 => value.to_string(),
                    16 => format!("{bits:x}"),
                    _ => return Err(invalid_base()),
                })
            }
        }
    )*};
}
to_base! { u8, u8; i16, u16; i32, u32; i64, u64; }

fn invalid_base() -> Exception {
    Exception::argument("toBase", "Invalid Base.")
}

/// `ParseNumbers.StringToInt/StringToLong` with `IsTight`: the digits of
/// `value` in `radix`, returned as the raw two's-complement bits of a
/// `width`-bit integer.
fn parse_radix(value: &str, radix: u32, width: u32, unsigned: bool) -> Result<u64> {
    if !matches!(radix, 2 | 8 | 10 | 16) {
        return Err(Exception::argument("fromBase", "Invalid Base."));
    }
    let overflow_message = match (width, unsigned) {
        (64, false) => OVERFLOW_INT64,
        (64, true) => OVERFLOW_UINT64,
        (_, false) => OVERFLOW_INT32,
        (_, true) => OVERFLOW_UINT32,
    };
    let bytes = value.as_bytes();
    if bytes.is_empty() {
        return Err(Exception::with_default_message(crate::ExceptionKind::ArgumentOutOfRangeException)
            .with_param_name(
                "Index was out of range. Must be non-negative and less than the size of the collection.",
            ));
    }
    let mut i = 0;
    let mut negative = false;
    match bytes[0] {
        b'-' => {
            if radix != 10 {
                return Err(Exception::of_kind(
                    crate::ExceptionKind::ArgumentException,
                    "String cannot contain a minus sign if the base is not 10.",
                ));
            }
            if unsigned {
                return Err(overflow(
                    "The string was being parsed as an unsigned number and could not have a negative sign.",
                ));
            }
            negative = true;
            i = 1;
        }
        b'+' => i = 1,
        _ => {}
    }
    let mut r = radix;
    if radix == 16 && i + 1 < bytes.len() && bytes[i] == b'0' && bytes[i + 1] | 0x20 == b'x' {
        r = 16;
        i += 2;
    }
    let start = i;
    let max = if width == 64 { u64::MAX } else { u64::from(u32::MAX) };
    let signed_decimal = r == 10 && !unsigned;
    let limit = if signed_decimal { max >> 1 } else { max };
    let mut result: u64 = 0;
    while i < bytes.len() {
        let Some(d) = (bytes[i] as char).to_digit(36).filter(|&d| d < r) else { break };
        // Signed decimal allows MaxValue + 1 so that MinValue parses.
        let next = result.checked_mul(u64::from(r)).and_then(|v| v.checked_add(u64::from(d)));
        match next {
            Some(v) if v <= limit || (signed_decimal && v == limit + 1) => result = v,
            _ => return Err(overflow(overflow_message)),
        }
        i += 1;
    }
    if i == start {
        return Err(Exception::format("Could not find any recognizable digits."));
    }
    if i < bytes.len() {
        return Err(Exception::format("Additional non-parsable characters are at the end of the string."));
    }
    if signed_decimal && result == limit + 1 && !negative {
        return Err(overflow(overflow_message));
    }
    Ok(if negative { result.wrapping_neg() & max } else { result })
}

const BASE64_CHARS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn bad_base64_char() -> Exception {
    Exception::format(
        "The input is not a valid Base-64 string as it contains a non-base 64 character, more than two padding characters, or an illegal character among the padding characters.",
    )
}

fn decode_base64(s: &str) -> Result<Vec<u8>> {
    // .NET ignores spaces, tabs, CR and LF anywhere in the input.
    let is_ws = |b: u8| matches!(b, b' ' | b'\t' | b'\r' | b'\n');
    let significant = s.bytes().filter(|&b| !is_ws(b)).count();
    if significant % 4 != 0 {
        return Err(Exception::format("Invalid length for a Base-64 char array or string."));
    }
    let mut out = Vec::with_capacity(significant / 4 * 3);
    let mut quad = [0u8; 4];
    let mut n = 0;
    let mut padding = 0;
    for b in s.bytes().filter(|&b| !is_ws(b)) {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => {
                padding += 1;
                0
            }
            _ => return Err(bad_base64_char()),
        };
        // Padding only at the end of the last quad, and data never after it.
        if padding > 0 && b != b'=' {
            return Err(bad_base64_char());
        }
        quad[n] = v;
        n += 1;
        if n == 4 {
            if padding > 2 || (padding > 0 && out.len() + 3 < significant / 4 * 3) {
                return Err(bad_base64_char());
            }
            let triple = (u32::from(quad[0]) << 18)
                | (u32::from(quad[1]) << 12)
                | (u32::from(quad[2]) << 6)
                | u32::from(quad[3]);
            out.push((triple >> 16) as u8);
            if padding < 2 {
                out.push((triple >> 8) as u8);
            }
            if padding < 1 {
                out.push(triple as u8);
            }
            n = 0;
        }
    }
    Ok(out)
}

fn decode_hex(s: &str) -> Result<Vec<u8>> {
    let bytes = s.as_bytes();
    if bytes.len() % 2 != 0 {
        return Err(Exception::format("The input is not a valid hex string as its length is not a multiple of 2."));
    }
    bytes
        .chunks_exact(2)
        .map(|pair| {
            let hi = (pair[0] as char).to_digit(16);
            let lo = (pair[1] as char).to_digit(16);
            match (hi, lo) {
                (Some(h), Some(l)) => Ok((h * 16 + l) as u8),
                _ => Err(Exception::format("The input is not a valid hex string as it contains a non-hex character.")),
            }
        })
        .collect()
}

impl Convert {
    /// `Convert.ToString(value)` for any [`IConvertible`].
    pub fn to_string_value(value: impl IConvertible) -> String {
        value.to_string_provider(None)
    }

    /// `Convert.ToString(value, toBase)`: base 2, 8, 10 or 16. Bases other
    /// than 10 write the two's-complement bits, like .NET.
    pub fn to_string_base<T: ConvertToBase>(value: T, to_base: u32) -> Result<String> {
        T::to_base_string(value, to_base)
    }

    /// `Convert.ToSByte(value, fromBase)`
    pub fn to_sbyte_from_base(value: &str, from_base: u32) -> Result<i8> {
        let bits = parse_radix(value, from_base, 32, false)? as u32;
        if from_base != 10 {
            // `TreatAsI1`: the digits are the u8 bit pattern, so wider
            // patterns (even sign-extended ones like "FFFFFFFF") overflow.
            return if bits > 0xFF { Err(overflow(OVERFLOW_SBYTE)) } else { Ok(bits as u8 as i8) };
        }
        i8::try_from(bits as i32).map_err(|_| overflow(OVERFLOW_SBYTE))
    }

    /// `Convert.ToByte(value, fromBase)`
    pub fn to_byte_from_base(value: &str, from_base: u32) -> Result<u8> {
        let r = parse_radix(value, from_base, 32, true)?;
        u8::try_from(r).map_err(|_| overflow(OVERFLOW_BYTE))
    }

    /// `Convert.ToInt16(value, fromBase)`
    pub fn to_int16_from_base(value: &str, from_base: u32) -> Result<i16> {
        let bits = parse_radix(value, from_base, 32, false)? as u32;
        if from_base != 10 {
            // `TreatAsI2`: the digits are the u16 bit pattern, so wider
            // patterns (even sign-extended ones like "FFFFFFFF") overflow.
            return if bits > 0xFFFF { Err(overflow(OVERFLOW_INT16)) } else { Ok(bits as u16 as i16) };
        }
        i16::try_from(bits as i32).map_err(|_| overflow(OVERFLOW_INT16))
    }

    /// `Convert.ToUInt16(value, fromBase)`
    pub fn to_uint16_from_base(value: &str, from_base: u32) -> Result<u16> {
        let r = parse_radix(value, from_base, 32, true)?;
        u16::try_from(r).map_err(|_| overflow(OVERFLOW_UINT16))
    }

    /// `Convert.ToInt32(value, fromBase)`: base 2, 8, 10 or 16 (which may
    /// start with `0x`). Non-decimal digits are two's-complement bits, so
    /// `"FFFFFFFF"` is `-1`.
    pub fn to_int32_from_base(value: &str, from_base: u32) -> Result<i32> {
        Ok(parse_radix(value, from_base, 32, false)? as u32 as i32)
    }

    /// `Convert.ToUInt32(value, fromBase)`
    pub fn to_uint32_from_base(value: &str, from_base: u32) -> Result<u32> {
        Ok(parse_radix(value, from_base, 32, true)? as u32)
    }

    /// `Convert.ToInt64(value, fromBase)`
    pub fn to_int64_from_base(value: &str, from_base: u32) -> Result<i64> {
        Ok(parse_radix(value, from_base, 64, false)? as i64)
    }

    /// `Convert.ToUInt64(value, fromBase)`
    pub fn to_uint64_from_base(value: &str, from_base: u32) -> Result<u64> {
        parse_radix(value, from_base, 64, true)
    }

    /// `Convert.ToBase64String(inArray)`
    pub fn to_base64_string(in_array: &[u8]) -> String {
        Self::to_base64_string_options(in_array, Base64FormattingOptions::None)
    }

    /// `Convert.ToBase64String(inArray, options)`
    pub fn to_base64_string_options(in_array: &[u8], options: Base64FormattingOptions) -> String {
        let encoded_len = in_array.len().div_ceil(3) * 4;
        let breaks = options == Base64FormattingOptions::InsertLineBreaks;
        let mut out = String::with_capacity(encoded_len + if breaks { encoded_len / 76 * 2 } else { 0 });
        let mut written = 0usize;
        for chunk in in_array.chunks(3) {
            if breaks && written > 0 && written % 76 == 0 {
                out.push_str("\r\n");
            }
            let b = [chunk[0], chunk.get(1).copied().unwrap_or(0), chunk.get(2).copied().unwrap_or(0)];
            let triple = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
            out.push(BASE64_CHARS[(triple >> 18) as usize & 63] as char);
            out.push(BASE64_CHARS[(triple >> 12) as usize & 63] as char);
            out.push(if chunk.len() > 1 { BASE64_CHARS[(triple >> 6) as usize & 63] as char } else { '=' });
            out.push(if chunk.len() > 2 { BASE64_CHARS[triple as usize & 63] as char } else { '=' });
            written += 4;
        }
        out
    }

    /// `Convert.FromBase64String(s)`: whitespace is ignored; malformed input
    /// fails with `FormatException`.
    pub fn from_base64_string(s: &str) -> Result<Vec<u8>> {
        decode_base64(s)
    }

    /// `Convert.TryFromBase64String(s, bytes, out bytesWritten)`
    pub fn try_from_base64_string(s: &str) -> Option<Vec<u8>> {
        decode_base64(s).ok()
    }

    /// `Convert.ToHexString(inArray)`: uppercase.
    pub fn to_hex_string(in_array: &[u8]) -> String {
        Self::hex(in_array, b"0123456789ABCDEF")
    }

    /// `Convert.ToHexStringLower(inArray)`
    pub fn to_hex_string_lower(in_array: &[u8]) -> String {
        Self::hex(in_array, b"0123456789abcdef")
    }

    fn hex(in_array: &[u8], table: &[u8; 16]) -> String {
        let mut out = String::with_capacity(in_array.len() * 2);
        for &b in in_array {
            out.push(table[usize::from(b >> 4)] as char);
            out.push(table[usize::from(b & 15)] as char);
        }
        out
    }

    /// `Convert.FromHexString(s)`: either case; fails with `FormatException`
    /// for an odd length or a non-hex character.
    pub fn from_hex_string(s: &str) -> Result<Vec<u8>> {
        decode_hex(s)
    }

    /// `Convert.TryFromHexString(s, result, out bytesWritten)`
    pub fn try_from_hex_string(s: &str) -> Option<Vec<u8>> {
        decode_hex(s).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ExceptionKind;

    #[test]
    fn numeric_conversions() {
        assert_eq!(Convert::to_int32(2.5).unwrap(), 2);
        assert_eq!(Convert::to_int32(3.5).unwrap(), 4);
        assert_eq!(Convert::to_int32(-2.5).unwrap(), -2);
        assert_eq!(Convert::to_int32(-2_147_483_648.5).unwrap(), i32::MIN);
        assert!(Convert::to_int32(2_147_483_647.5).is_err());
        assert!(Convert::to_int32(f64::NAN).is_err());
        assert_eq!(Convert::to_uint32(-0.5).unwrap(), 0);
        assert_eq!(Convert::to_byte(1e10).unwrap_err().message(), OVERFLOW_INT32);
        assert_eq!(Convert::to_byte(300).unwrap_err().message(), OVERFLOW_BYTE);
        assert_eq!(Convert::to_int64(9.2e18).unwrap(), 9_200_000_000_000_000_000);
        assert!(Convert::to_int64(9.3e18).is_err());
        assert_eq!(Convert::to_uint64(1.8e19).unwrap(), 18_000_000_000_000_000_000);
        assert_eq!(Convert::to_double(true).unwrap(), 1.0);
        assert!(!Convert::to_boolean(0.0).unwrap());
        assert!(Convert::to_boolean(f64::NAN).unwrap());
        assert_eq!(Convert::to_int32('A').unwrap(), 65);
        assert_eq!(Convert::to_char(0x1F600).unwrap(), '\u{1F600}');
        assert_eq!(Convert::to_char(0xD800).unwrap_err().kind(), &ExceptionKind::OverflowException);
        assert_eq!(Convert::to_char(-1).unwrap_err().message(), OVERFLOW_CHAR);
        let cast = Convert::to_char(1.5).unwrap_err();
        assert_eq!(cast.kind(), &ExceptionKind::InvalidCastException);
        assert_eq!(cast.message(), "Invalid cast from 'Double' to 'Char'.");
        assert_eq!(Convert::to_boolean('x').unwrap_err().message(), "Invalid cast from 'Char' to 'Boolean'.");
        assert_eq!(Convert::to_sbyte('\u{80}').unwrap_err().message(), OVERFLOW_SBYTE);
        assert_eq!(1.5f32.get_type_code(), TypeCode::Single);
    }

    #[test]
    fn narrow_from_base_rejects_wide_bit_patterns() {
        assert_eq!(Convert::to_sbyte_from_base("FF", 16).unwrap(), -1);
        assert_eq!(Convert::to_sbyte_from_base("-128", 10).unwrap(), -128);
        assert_eq!(Convert::to_sbyte_from_base("FFFFFFFF", 16).unwrap_err().message(), OVERFLOW_SBYTE);
        assert_eq!(Convert::to_sbyte_from_base("100000000", 2).unwrap_err().message(), OVERFLOW_SBYTE);
        assert_eq!(Convert::to_int16_from_base("8000", 16).unwrap(), i16::MIN);
        assert_eq!(Convert::to_int16_from_base("FFFF8000", 16).unwrap_err().message(), OVERFLOW_INT16);
        assert_eq!(Convert::to_int16_from_base("37777777777", 8).unwrap_err().message(), OVERFLOW_INT16);
    }

    #[test]
    fn string_conversions() {
        assert_eq!(Convert::to_int32(" 42 ").unwrap(), 42);
        assert_eq!(Convert::to_double("1e3").unwrap(), 1000.0);
        assert!(!Convert::to_boolean(" false\0").unwrap());
        let e = Convert::to_boolean("yes").unwrap_err();
        assert_eq!(e.message(), "String 'yes' was not recognized as a valid Boolean.");
        assert_eq!(Convert::to_char("é").unwrap(), 'é');
        assert!(Convert::to_char("ab").is_err());
        assert_eq!(Convert::to_int32(String::from("7")).unwrap(), 7);
        assert_eq!(Convert::to_string_value(true), "True");
        assert_eq!(Convert::to_string_value(1.5), "1.5");
        assert_eq!(Convert::to_date_time("2026-12-15").unwrap(), DateTime::new(2026, 12, 15).unwrap());
        assert!(Convert::to_date_time(5).unwrap_err().is(&ExceptionKind::InvalidCastException));
    }

    #[test]
    fn bases() {
        assert_eq!(Convert::to_int32_from_base("FFFFFFFF", 16).unwrap(), -1);
        assert_eq!(Convert::to_int32_from_base("0x1A", 16).unwrap(), 26);
        assert_eq!(Convert::to_int32_from_base("-2147483648", 10).unwrap(), i32::MIN);
        assert!(Convert::to_int32_from_base("2147483648", 10).unwrap_err().is(&ExceptionKind::OverflowException));
        assert!(Convert::to_int32_from_base("100000000", 16).is_err());
        assert!(Convert::to_int32_from_base("-1", 16).unwrap_err().is(&ExceptionKind::ArgumentException));
        assert!(Convert::to_int32_from_base("12", 3).unwrap_err().is(&ExceptionKind::ArgumentException));
        assert_eq!(
            Convert::to_int32_from_base("12 ", 10).unwrap_err().message(),
            "Additional non-parsable characters are at the end of the string."
        );
        assert_eq!(
            Convert::to_int32_from_base("x", 10).unwrap_err().message(),
            "Could not find any recognizable digits."
        );
        assert!(Convert::to_int32_from_base("", 10).unwrap_err().is(&ExceptionKind::ArgumentOutOfRangeException));
        assert_eq!(Convert::to_sbyte_from_base("FF", 16).unwrap(), -1);
        assert!(Convert::to_sbyte_from_base("128", 10).is_err());
        assert_eq!(Convert::to_int16_from_base("-32768", 10).unwrap(), i16::MIN);
        assert_eq!(Convert::to_byte_from_base("11111111", 2).unwrap(), 255);
        assert!(Convert::to_byte_from_base("-1", 10).is_err());
        assert_eq!(Convert::to_uint64_from_base("FFFFFFFFFFFFFFFF", 16).unwrap(), u64::MAX);
        assert_eq!(Convert::to_int64_from_base("777", 8).unwrap(), 511);
        assert_eq!(Convert::to_string_base(-1i32, 16).unwrap(), "ffffffff");
        assert_eq!(Convert::to_string_base(-1i16, 8).unwrap(), "177777");
        assert_eq!(Convert::to_string_base(-5i64, 10).unwrap(), "-5");
        assert!(Convert::to_string_base(5u8, 3).is_err());
    }

    #[test]
    fn base64_and_hex() {
        for (raw, enc) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foob", "Zm9vYg==")] {
            assert_eq!(Convert::to_base64_string(raw.as_bytes()), enc);
            assert_eq!(Convert::from_base64_string(enc).unwrap(), raw.as_bytes());
        }
        assert_eq!(Convert::from_base64_string(" Zm9v\r\nYg = = ").unwrap(), b"foob");
        assert!(Convert::from_base64_string("Zm9").is_err());
        assert!(Convert::from_base64_string("Z===").is_err());
        assert!(Convert::from_base64_string("Zg==Zm9v").is_err());
        assert!(Convert::from_base64_string("Zm9*").is_err());
        assert_eq!(Convert::try_from_base64_string("@@@@"), None);
        let long = Convert::to_base64_string_options(&[0u8; 60], Base64FormattingOptions::InsertLineBreaks);
        assert_eq!(long.split("\r\n").map(str::len).collect::<Vec<_>>(), vec![76, 4]);
        assert_eq!(Convert::from_base64_string(&long).unwrap(), vec![0u8; 60]);
        assert_eq!(Convert::to_hex_string_lower(&[0xAB, 0x01]), "ab01");
        assert_eq!(Convert::from_hex_string("aB01").unwrap(), vec![0xAB, 0x01]);
        assert!(Convert::from_hex_string("abc").is_err());
        assert_eq!(Convert::try_from_hex_string("zz"), None);
    }
}
