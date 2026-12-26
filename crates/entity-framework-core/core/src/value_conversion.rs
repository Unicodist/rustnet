//! `Microsoft.EntityFrameworkCore.Storage.ValueConversion`: storing a property
//! as another type than its own.

use std::any::TypeId;
use std::fmt;
use std::marker::PhantomData;
use std::mem::size_of;
use std::sync::Arc;

use rustnet_system::globalization::NumberStyles;
use rustnet_system::{
    Convert, DateOnly, DateTime, DateTimeKind, DateTimeOffset, Decimal, Exception, Guid, INumberBase, Result, TimeOnly,
    TimeSpan,
};

use crate::errors::short_name;
use crate::query::NonNullable;
use crate::value::{DbType, DbValue, normalize};

/// `ValueConverter<TModel, TProvider>`: how the values `M` of a property are
/// stored as an `S`, and read again.
///
/// [`has_conversion`](crate::metadata::PropertyBuilder::has_conversion) and
/// [`has_conversion_with`](crate::metadata::PropertyBuilder::has_conversion_with)
/// create one. Make one yourself to use it for several properties:
///
/// ```
/// use rustnet_entity_framework_core::{Entity, ModelBuilder};
/// use rustnet_entity_framework_core::value_conversion::ValueConverter;
///
/// #[derive(Entity)]
/// struct Person { id: i32, is_active: bool, is_admin: Option<bool> }
///
/// let mut model = ModelBuilder::new();
/// let yes_or_no = ValueConverter::bool_to_two_values("N".to_owned(), "Y".to_owned());
/// model.entity_with::<Person>(|person| {
///     person.property(|p| p.is_active).has_converter(&yes_or_no);
///     person.property(|p| p.is_admin).has_converter(&yes_or_no);
/// });
/// # let model = model.finalize_model()?;
/// # use rustnet_entity_framework_core::DbType;
/// # let person = model.find_entity_type::<Person>().unwrap();
/// # assert_eq!(person.find_property("is_admin").unwrap().db_type(), DbType::String);
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
///
/// A converter never gets null: null is stored as null. The functions run
/// while the context works, so they can't use it.
pub struct ValueConverter<M, S> {
    converter: AnyValueConverter,
    _types: PhantomData<fn(M) -> S>,
}

impl<M: NonNullable, S: NonNullable> ValueConverter<M, S> {
    /// `new ValueConverter<M, S>(v => ..., v => ...)`: a function for storing
    /// a value, and one for reading it. A stored value that isn't valid is an
    /// error.
    pub fn new(
        convert_to_provider: impl Fn(&M) -> S + Send + Sync + 'static,
        convert_from_provider: impl Fn(S) -> Result<M> + Send + Sync + 'static,
    ) -> Self {
        Self::try_new(move |value| Ok(convert_to_provider(value)), convert_from_provider)
    }

    /// Like [`new`](Self::new), for types with values that can't be stored.
    pub fn try_new(
        convert_to_provider: impl Fn(&M) -> Result<S> + Send + Sync + 'static,
        convert_from_provider: impl Fn(S) -> Result<M> + Send + Sync + 'static,
    ) -> Self {
        Self { converter: AnyValueConverter::new(convert_to_provider, convert_from_provider), _types: PhantomData }
    }

    /// The converter without its types.
    pub fn as_any(&self) -> &AnyValueConverter {
        &self.converter
    }
}

impl<S: NonNullable + Clone + PartialEq> ValueConverter<bool, S> {
    /// `new BoolToTwoValuesConverter<S>(falseValue, trueValue)`: for example
    /// `"N"` and `"Y"`. When it is read, everything but the second value is
    /// `false`, as in .NET.
    pub fn bool_to_two_values(false_value: S, true_value: S) -> Self {
        let expected = true_value.clone();
        Self::new(
            move |value| if *value { true_value.clone() } else { false_value.clone() },
            move |value| Ok(value == expected),
        )
    }
}

impl<M, S> Clone for ValueConverter<M, S> {
    fn clone(&self) -> Self {
        Self { converter: self.converter.clone(), _types: PhantomData }
    }
}

impl<M, S> From<&ValueConverter<M, S>> for ValueConverter<M, S> {
    fn from(converter: &ValueConverter<M, S>) -> Self {
        converter.clone()
    }
}

impl<M, S> fmt::Debug for ValueConverter<M, S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.converter.fmt(f)
    }
}

type Conversion = Box<dyn Fn(DbValue) -> Result<DbValue> + Send + Sync>;

struct Functions {
    model: (DbType, &'static str),
    provider: (DbType, &'static str),
    /// The types of the functions if they have no state. Then every converter
    /// with the same types does the same.
    stateless: Option<TypeId>,
    to_provider: Conversion,
    from_provider: Conversion,
}

/// `ValueConverter`: a [`ValueConverter<M, S>`](ValueConverter) of any types,
/// which works with [`DbValue`]s.
///
/// Two of them are equal if they are clones or if they have the same functions,
/// without captured variables.
#[derive(Clone)]
pub struct AnyValueConverter(Arc<Functions>);

impl AnyValueConverter {
    fn new<M, S, To, From>(to_provider: To, from_provider: From) -> Self
    where
        M: NonNullable,
        S: NonNullable,
        To: Fn(&M) -> Result<S> + Send + Sync + 'static,
        From: Fn(S) -> Result<M> + Send + Sync + 'static,
    {
        let is_stateless = size_of::<To>() == 0 && size_of::<From>() == 0;
        Self(Arc::new(Functions {
            model: (M::DB_TYPE, std::any::type_name::<M>()),
            provider: (S::DB_TYPE, std::any::type_name::<S>()),
            stateless: is_stateless.then(TypeId::of::<(To, From, M, S)>),
            to_provider: Box::new(move |value| Ok(to_provider(&M::from_owned_db_value(value)?)?.to_db_value())),
            from_provider: Box::new(move |value| Ok(from_provider(S::from_owned_db_value(value)?)?.to_db_value())),
        }))
    }

    /// The type of the values of the property, as a [`DbValue`].
    pub fn model_type(&self) -> DbType {
        self.0.model.0
    }

    /// `ProviderClrType`: the type of the stored values.
    pub fn provider_type(&self) -> DbType {
        self.0.provider.0
    }

    /// `ConvertToProvider(value)`: the value to store. Null stays null.
    pub fn convert_to_provider(&self, value: DbValue) -> Result<DbValue> {
        if value.is_null() { Ok(value) } else { (self.0.to_provider)(value) }
    }

    /// `ConvertFromProvider(value)`: the value of the property for a stored
    /// one. Null stays null.
    pub fn convert_from_provider(&self, mut value: DbValue) -> Result<DbValue> {
        if value.is_null() {
            return Ok(value);
        }
        normalize(&mut value, self.provider_type());
        (self.0.from_provider)(value)
    }
}

impl PartialEq for AnyValueConverter {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || (self.0.stateless.is_some() && self.0.stateless == other.0.stateless)
    }
}

impl Eq for AnyValueConverter {}

impl fmt::Debug for AnyValueConverter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ValueConverter<{}, {}>", short_name(self.0.model.1), short_name(self.0.provider.1))
    }
}

/// `ValueConverterSelector`: a type that has a usual way to be stored as an
/// `S`, for [`has_conversion`](crate::metadata::PropertyBuilder::has_conversion).
/// What is stored is the same as in .NET.
///
/// | Property | Stored as |
/// |---|---|
/// | an enum with `#[derive(PropertyValue)]` | `String` (the name), any integer |
/// | an integer | `String`, any other integer |
/// | `f32`, `f64`, `Decimal` | `String` |
/// | `bool` | `String` (`"0"` and `"1"`), any integer |
/// | `Guid` | `String`, `Vec<u8>` |
/// | `DateTime` | `String`, `i64` (`ToBinary()`, which keeps the kind) |
/// | `DateTimeOffset` | `String`, `i64` (in order of the local time, to 0.1 ms) |
/// | `TimeSpan` | `String`, `i64` (ticks) |
/// | `DateOnly`, `TimeOnly` | `String` |
/// | `String` | `Vec<u8>` (UTF-8) |
/// | `Vec<u8>` | `String` (Base64) |
///
/// Implement it to give a type of your own one:
///
/// ```
/// use rustnet_entity_framework_core::query::NonNullable;
/// use rustnet_entity_framework_core::value_conversion::{ConvertTo, ValueConverter};
/// use rustnet_entity_framework_core::{DbType, DbValue, PropertyValue};
/// use rustnet_system::Result;
///
/// struct Cents(i64);
///
/// impl PropertyValue for Cents {
///     const DB_TYPE: DbType = DbType::Int64;
///     fn to_db_value(&self) -> DbValue { DbValue::Int64(self.0) }
///     fn from_db_value(value: &DbValue) -> Result<Self> { i64::from_db_value(value).map(Cents) }
/// }
/// impl NonNullable for Cents {}
///
/// impl ConvertTo<f64> for Cents {
///     fn converter() -> ValueConverter<Self, f64> {
///         ValueConverter::new(|c: &Cents| c.0 as f64 / 100.0, |v| Ok(Cents((v * 100.0).round() as i64)))
///     }
/// }
/// ```
#[diagnostic::on_unimplemented(
    message = "there is no conversion from `{Self}` to `{S}`",
    note = "give `has_conversion_with` the functions that convert the values"
)]
pub trait ConvertTo<S: NonNullable>: NonNullable {
    /// The converter.
    fn converter() -> ValueConverter<Self, S>;
}

/// `System.Enum`: an enum whose variants have no fields.
/// `#[derive(PropertyValue)]` implements it.
pub trait EnumValue: NonNullable {
    /// `Enum.GetNames<T>()`: the names of the variants, in their order.
    const NAMES: &'static [&'static str];

    /// `ToString()`: the name of the variant.
    fn name(&self) -> &'static str;

    /// `(long)value`: the number of the variant.
    fn number(&self) -> i128;

    /// The variant with this name.
    fn from_name(name: &str) -> Option<Self>;

    /// `(T)number`: the variant with this number, or `None` if there is none.
    fn from_number(number: i128) -> Option<Self>;

    /// `Enum.Parse<T>(value)` as a converter does it: a name, if necessary
    /// without looking at upper and lower case, or a number. An empty text is
    /// the variant 0.
    fn parse(value: &str) -> Result<Self> {
        let trimmed = value.trim();
        let ignoring_case = || {
            let name = Self::NAMES.iter().find(|name| name.eq_ignore_ascii_case(trimmed))?;
            Self::from_name(name)
        };
        let number = || if value.is_empty() { Some(0) } else { trimmed.parse().ok() };
        Self::from_name(trimmed)
            .or_else(ignoring_case)
            .or_else(|| number().and_then(Self::from_number))
            // CoreStrings.CannotConvertEnumValue
            .ok_or_else(|| {
                Exception::invalid_operation(format!(
                    "Cannot convert string value '{value}' from the database to any value in the mapped '{}' enum.",
                    short_name(std::any::type_name::<Self>())
                ))
            })
    }
}

/// Reads a number that the database has for an enum; used by the derive.
#[doc(hidden)]
pub fn enum_from_db_value<T: EnumValue>(value: &DbValue) -> Result<T> {
    if let DbValue::String(text) = value {
        return T::parse(text);
    }
    let number = value.as_integer().ok_or_else(|| crate::value::cast_error(value, T::DB_TYPE))?;
    enum_from_number(number)
}

fn enum_from_number<T: EnumValue>(number: i128) -> Result<T> {
    T::from_number(number).ok_or_else(|| {
        Exception::invalid_operation(format!(
            "Cannot convert the value {number} from the database to any value in the mapped '{}' enum.",
            short_name(std::any::type_name::<T>())
        ))
    })
}

fn overflow(number: i128, type_name: &str) -> Exception {
    Exception::overflow_with_message(format!("Value {number} was either too large or too small for '{type_name}'."))
}

/// `EnumToStringConverter<T>`
impl<T: EnumValue> ConvertTo<String> for T {
    fn converter() -> ValueConverter<T, String> {
        ValueConverter::new(|value: &T| value.name().to_owned(), |name: String| T::parse(&name))
    }
}

macro_rules! to_integer {
    ($($integer:ty)*) => {$(
        /// `EnumToNumberConverter<T, S>`
        impl<T: EnumValue> ConvertTo<$integer> for T {
            fn converter() -> ValueConverter<T, $integer> {
                ValueConverter::try_new(
                    |value: &T| {
                        let number = value.number();
                        number.try_into().map_err(|_| overflow(number, stringify!($integer)))
                    },
                    |number: $integer| enum_from_number(number.into()),
                )
            }
        }

        /// `BoolToZeroOneConverter<S>`
        impl ConvertTo<$integer> for bool {
            fn converter() -> ValueConverter<bool, $integer> {
                ValueConverter::new(|value: &bool| <$integer>::from(*value), |number| Ok(number == 1))
            }
        }

        /// `NumberToStringConverter<T>`
        impl ConvertTo<String> for $integer {
            fn converter() -> ValueConverter<$integer, String> {
                number_to_string()
            }
        }
    )*};
}
to_integer!(i8 u8 i16 u16 i32 u32 i64 u64);

macro_rules! integers {
    ($($from:ty => $($to:ty)*;)*) => {$($(
        /// `CastingConverter<T, S>`. A number that doesn't fit is an error.
        impl ConvertTo<$to> for $from {
            fn converter() -> ValueConverter<$from, $to> {
                ValueConverter::try_new(
                    |number: &$from| <$to>::try_from(*number).map_err(|_| overflow((*number).into(), stringify!($to))),
                    |number: $to| <$from>::try_from(number).map_err(|_| overflow(number.into(), stringify!($from))),
                )
            }
        }
    )*)*};
}
integers! {
    i8 => u8 i16 u16 i32 u32 i64 u64;
    u8 => i8 i16 u16 i32 u32 i64 u64;
    i16 => i8 u8 u16 i32 u32 i64 u64;
    u16 => i8 u8 i16 i32 u32 i64 u64;
    i32 => i8 u8 i16 u16 u32 i64 u64;
    u32 => i8 u8 i16 u16 i32 i64 u64;
    i64 => i8 u8 i16 u16 i32 u32 u64;
    u64 => i8 u8 i16 u16 i32 u32 i64;
}

/// `StringNumberConverter`, with the formats of .NET.
fn number_to_string<T: NonNullable + INumberBase>() -> ValueConverter<T, String> {
    ValueConverter::try_new(
        |number: &T| {
            number.to_string_format(if matches!(T::DB_TYPE, DbType::Single | DbType::Double) { "R" } else { "" })
        },
        |text: String| T::parse_styles(&text, NumberStyles::ANY),
    )
}

macro_rules! numbers {
    ($($number:ty)*) => {$(
        /// `NumberToStringConverter<T>`
        impl ConvertTo<String> for $number {
            fn converter() -> ValueConverter<$number, String> {
                number_to_string()
            }
        }
    )*};
}
numbers!(f32 f64 Decimal);

/// `BoolToStringConverter("0", "1")`
impl ConvertTo<String> for bool {
    fn converter() -> ValueConverter<bool, String> {
        ValueConverter::new(|value: &bool| if *value { "1" } else { "0" }.to_owned(), |text: String| Ok(text == "1"))
    }
}

/// `GuidToStringConverter`
impl ConvertTo<String> for Guid {
    fn converter() -> ValueConverter<Guid, String> {
        ValueConverter::new(|value: &Guid| value.to_string(), |text: String| Guid::parse(&text))
    }
}

/// `GuidToBytesConverter`
impl ConvertTo<Vec<u8>> for Guid {
    fn converter() -> ValueConverter<Guid, Vec<u8>> {
        ValueConverter::new(
            |value: &Guid| value.to_byte_array().to_vec(),
            |bytes: Vec<u8>| Guid::from_byte_array(&bytes),
        )
    }
}

/// `StringToBytesConverter(Encoding.UTF8)`
impl ConvertTo<Vec<u8>> for String {
    fn converter() -> ValueConverter<String, Vec<u8>> {
        ValueConverter::new(
            |text: &String| text.clone().into_bytes(),
            |bytes: Vec<u8>| {
                String::from_utf8(bytes).map_err(|_| Exception::format("The stored bytes are not valid UTF-8."))
            },
        )
    }
}

/// `BytesToStringConverter`
impl ConvertTo<String> for Vec<u8> {
    fn converter() -> ValueConverter<Vec<u8>, String> {
        ValueConverter::new(
            |bytes: &Vec<u8>| Convert::to_base64_string(bytes),
            |text: String| Convert::from_base64_string(&text),
        )
    }
}

macro_rules! dates {
    ($($ty:ty: $format:expr;)*) => {$(
        impl ConvertTo<String> for $ty {
            fn converter() -> ValueConverter<$ty, String> {
                ValueConverter::try_new(
                    |value: &$ty| {
                        let format: fn(&$ty) -> &'static str = $format;
                        value.to_string_format(format(value))
                    },
                    |text: String| <$ty>::parse(&text),
                )
            }
        }
    )*};
}
dates! {
    DateTime: |_| r"yyyy\-MM\-dd HH\:mm\:ss.FFFFFFF";
    DateTimeOffset: |_| r"yyyy\-MM\-dd HH\:mm\:ss.FFFFFFFzzz";
    DateOnly: |_| r"yyyy\-MM\-dd";
    TimeOnly: |time| if time.ticks() % TimeSpan::TICKS_PER_SECOND == 0 { r"HH\:mm\:ss" } else { "o" };
}

/// `TimeSpanToStringConverter`
impl ConvertTo<String> for TimeSpan {
    fn converter() -> ValueConverter<TimeSpan, String> {
        ValueConverter::new(|value: &TimeSpan| value.to_string(), |text: String| TimeSpan::parse(&text))
    }
}

/// `TimeSpanToTicksConverter`
impl ConvertTo<i64> for TimeSpan {
    fn converter() -> ValueConverter<TimeSpan, i64> {
        ValueConverter::new(|value: &TimeSpan| value.ticks(), |ticks| Ok(TimeSpan::from_ticks(ticks)))
    }
}

const TICKS_MASK: i64 = 0x3FFF_FFFF_FFFF_FFFF;
const KIND_UTC: i64 = 0x4000_0000_0000_0000;

/// `DateTimeToBinaryConverter`
impl ConvertTo<i64> for DateTime {
    fn converter() -> ValueConverter<DateTime, i64> {
        // DateTime.ToBinary and DateTime.FromBinary
        ValueConverter::new(
            |value: &DateTime| match value.kind() {
                DateTimeKind::Unspecified => value.ticks(),
                DateTimeKind::Utc => value.ticks() | KIND_UTC,
                DateTimeKind::Local => value.to_universal_time().ticks() | i64::MIN,
            },
            |binary: i64| {
                let ticks = binary & TICKS_MASK;
                Ok(match binary & !TICKS_MASK {
                    0 => DateTime::from_ticks(ticks, DateTimeKind::Unspecified)?,
                    KIND_UTC => DateTime::from_ticks(ticks, DateTimeKind::Utc)?,
                    _ => DateTime::from_ticks(ticks, DateTimeKind::Utc)?.to_local_time(),
                })
            },
        )
    }
}

/// `DateTimeOffsetToBinaryConverter`
impl ConvertTo<i64> for DateTimeOffset {
    fn converter() -> ValueConverter<DateTimeOffset, i64> {
        ValueConverter::new(
            |value: &DateTimeOffset| {
                let minutes = value.offset().ticks() / TimeSpan::TICKS_PER_MINUTE;
                ((value.ticks() / 1000) << 11) | (minutes & 0x7FF)
            },
            |binary: i64| {
                let minutes = (binary << 53) >> 53;
                DateTimeOffset::from_ticks(
                    (binary >> 11) * 1000,
                    TimeSpan::from_ticks(minutes * TimeSpan::TICKS_PER_MINUTE),
                )
            },
        )
    }
}
