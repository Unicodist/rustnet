//! Database values and the Rust types that map to them.

use std::any::TypeId;
use std::cmp::Ordering;
use std::hash::{Hash, Hasher};

use rustnet_system::{
    DateOnly, DateTime, DateTimeOffset, Decimal, Exception, ExceptionKind, Guid, Result, TimeOnly, TimeSpan,
};

/// `System.Data.DbType`: the type of a database value, independent of the
/// database.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum DbType {
    /// `bool`
    Boolean,
    /// `i8`, C#'s `sbyte`
    SByte,
    /// `u8`, C#'s `byte`
    Byte,
    /// `i16`, C#'s `short`
    Int16,
    /// `u16`, C#'s `ushort`
    UInt16,
    /// `i32`, C#'s `int`
    Int32,
    /// `u32`, C#'s `uint`
    UInt32,
    /// `i64`, C#'s `long`
    Int64,
    /// `u64`, C#'s `ulong`
    UInt64,
    /// `f32`, C#'s `float`
    Single,
    /// `f64`, C#'s `double`
    Double,
    /// `Decimal`, C#'s `decimal`
    Decimal,
    /// `String`
    String,
    /// `Vec<u8>`, C#'s `byte[]`
    Binary,
    /// `Guid`
    Guid,
    /// `DateTime`
    DateTime,
    /// `DateTimeOffset`
    DateTimeOffset,
    /// `DateOnly`
    Date,
    /// `TimeOnly`
    Time,
    /// `TimeSpan`
    TimeSpan,
}

impl DbType {
    /// True for the signed and unsigned integer types.
    pub fn is_integer(self) -> bool {
        self.integer_range().is_some()
    }

    /// `default` of the type.
    pub fn default_value(self) -> DbValue {
        match self {
            Self::Boolean => DbValue::Boolean(false),
            Self::Single => DbValue::Single(0.0),
            Self::Double => DbValue::Double(0.0),
            Self::Decimal => DbValue::Decimal(Decimal::ZERO),
            Self::String => DbValue::String(String::new()),
            Self::Binary => DbValue::Binary(Vec::new()),
            Self::Guid => DbValue::Guid(Guid::default()),
            Self::DateTime => DbValue::DateTime(DateTime::default()),
            Self::DateTimeOffset => DbValue::DateTimeOffset(DateTimeOffset::default()),
            Self::Date => DbValue::Date(DateOnly::default()),
            Self::Time => DbValue::Time(TimeOnly::default()),
            Self::TimeSpan => DbValue::TimeSpan(TimeSpan::default()),
            _ => DbValue::from_integer(0, self).expect("the others are integers, which have a zero"),
        }
    }

    fn integer_range(self) -> Option<(i128, i128)> {
        Some(match self {
            Self::SByte => (i8::MIN.into(), i8::MAX.into()),
            Self::Byte => (0, u8::MAX.into()),
            Self::Int16 => (i16::MIN.into(), i16::MAX.into()),
            Self::UInt16 => (0, u16::MAX.into()),
            Self::Int32 => (i32::MIN.into(), i32::MAX.into()),
            Self::UInt32 => (0, u32::MAX.into()),
            Self::Int64 => (i64::MIN.into(), i64::MAX.into()),
            Self::UInt64 => (0, u64::MAX.into()),
            _ => return None,
        })
    }

    /// The `n`th temporary key of an integer type: counted up from the
    /// smallest value for signed types and down from the largest one for
    /// unsigned types, away from the keys a database hands out.
    pub(crate) fn temporary_value(self, n: u64) -> Option<DbValue> {
        let (min, max) = self.integer_range()?;
        let value = if min < 0 { min + i128::from(n) } else { max - i128::from(n) };
        // Signed values stop at -1: 0 means "no key yet".
        if (min < 0 && value >= 0) || (min == 0 && value <= 0) {
            return None;
        }
        DbValue::from_integer(value, self)
    }

    /// The name of the Rust type, for messages.
    pub fn type_name(self) -> &'static str {
        match self {
            Self::Boolean => "bool",
            Self::SByte => "i8",
            Self::Byte => "u8",
            Self::Int16 => "i16",
            Self::UInt16 => "u16",
            Self::Int32 => "i32",
            Self::UInt32 => "u32",
            Self::Int64 => "i64",
            Self::UInt64 => "u64",
            Self::Single => "f32",
            Self::Double => "f64",
            Self::Decimal => "Decimal",
            Self::String => "String",
            Self::Binary => "Vec<u8>",
            Self::Guid => "Guid",
            Self::DateTime => "DateTime",
            Self::DateTimeOffset => "DateTimeOffset",
            Self::Date => "DateOnly",
            Self::Time => "TimeOnly",
            Self::TimeSpan => "TimeSpan",
        }
    }
}

/// A value on its way to or from the database: what .NET passes around as
/// `object?`.
///
/// Equality is what change tracking needs, not IEEE or calendar equality:
/// `NaN` equals `NaN`, `1.0` equals `1.00`, and two `DateTimeOffset`s are equal when their offsets
/// are equal too.
#[derive(Debug, Clone)]
#[non_exhaustive]
#[allow(missing_docs)] // The variants are those of DbType.
pub enum DbValue {
    /// `null`
    Null,
    Boolean(bool),
    SByte(i8),
    Byte(u8),
    Int16(i16),
    UInt16(u16),
    Int32(i32),
    UInt32(u32),
    Int64(i64),
    UInt64(u64),
    Single(f32),
    Double(f64),
    Decimal(Decimal),
    String(String),
    Binary(Vec<u8>),
    Guid(Guid),
    DateTime(DateTime),
    DateTimeOffset(DateTimeOffset),
    Date(DateOnly),
    Time(TimeOnly),
    TimeSpan(TimeSpan),
}

/// Bits that are equal when .NET's `double.Equals` says the values are.
fn double_bits(value: f64) -> u64 {
    if value.is_nan() {
        f64::NAN.to_bits()
    } else if value == 0.0 {
        0
    } else {
        value.to_bits()
    }
}

impl PartialEq for DbValue {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Null, Self::Null) => true,
            (Self::Boolean(a), Self::Boolean(b)) => a == b,
            (Self::SByte(a), Self::SByte(b)) => a == b,
            (Self::Byte(a), Self::Byte(b)) => a == b,
            (Self::Int16(a), Self::Int16(b)) => a == b,
            (Self::UInt16(a), Self::UInt16(b)) => a == b,
            (Self::Int32(a), Self::Int32(b)) => a == b,
            (Self::UInt32(a), Self::UInt32(b)) => a == b,
            (Self::Int64(a), Self::Int64(b)) => a == b,
            (Self::UInt64(a), Self::UInt64(b)) => a == b,
            (Self::Single(a), Self::Single(b)) => a.equals_value(b),
            (Self::Double(a), Self::Double(b)) => a.equals_value(b),
            (Self::Decimal(a), Self::Decimal(b)) => a == b,
            (Self::String(a), Self::String(b)) => a == b,
            (Self::Binary(a), Self::Binary(b)) => a == b,
            (Self::Guid(a), Self::Guid(b)) => a == b,
            (Self::DateTime(a), Self::DateTime(b)) => a == b,
            (Self::DateTimeOffset(a), Self::DateTimeOffset(b)) => a.equals_exact(b),
            (Self::Date(a), Self::Date(b)) => a == b,
            (Self::Time(a), Self::Time(b)) => a == b,
            (Self::TimeSpan(a), Self::TimeSpan(b)) => a == b,
            _ => false,
        }
    }
}

impl Eq for DbValue {}

impl Hash for DbValue {
    fn hash<H: Hasher>(&self, state: &mut H) {
        std::mem::discriminant(self).hash(state);
        match self {
            Self::Null => {}
            Self::Boolean(v) => v.hash(state),
            Self::SByte(v) => v.hash(state),
            Self::Byte(v) => v.hash(state),
            Self::Int16(v) => v.hash(state),
            Self::UInt16(v) => v.hash(state),
            Self::Int32(v) => v.hash(state),
            Self::UInt32(v) => v.hash(state),
            Self::Int64(v) => v.hash(state),
            Self::UInt64(v) => v.hash(state),
            Self::Single(v) => double_bits(f64::from(*v)).hash(state),
            Self::Double(v) => double_bits(*v).hash(state),
            Self::Decimal(v) => v.hash(state),
            Self::String(v) => v.hash(state),
            Self::Binary(v) => v.hash(state),
            Self::Guid(v) => v.hash(state),
            Self::DateTime(v) => v.hash(state),
            Self::DateTimeOffset(v) => v.hash(state),
            Self::Date(v) => v.hash(state),
            Self::Time(v) => v.hash(state),
            Self::TimeSpan(v) => v.hash(state),
        }
    }
}

impl DbValue {
    /// True for [`Null`](Self::Null).
    pub fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }

    /// The type of the value, or `None` for null.
    pub fn db_type(&self) -> Option<DbType> {
        Some(match self {
            Self::Null => return None,
            Self::Boolean(_) => DbType::Boolean,
            Self::SByte(_) => DbType::SByte,
            Self::Byte(_) => DbType::Byte,
            Self::Int16(_) => DbType::Int16,
            Self::UInt16(_) => DbType::UInt16,
            Self::Int32(_) => DbType::Int32,
            Self::UInt32(_) => DbType::UInt32,
            Self::Int64(_) => DbType::Int64,
            Self::UInt64(_) => DbType::UInt64,
            Self::Single(_) => DbType::Single,
            Self::Double(_) => DbType::Double,
            Self::Decimal(_) => DbType::Decimal,
            Self::String(_) => DbType::String,
            Self::Binary(_) => DbType::Binary,
            Self::Guid(_) => DbType::Guid,
            Self::DateTime(_) => DbType::DateTime,
            Self::DateTimeOffset(_) => DbType::DateTimeOffset,
            Self::Date(_) => DbType::Date,
            Self::Time(_) => DbType::Time,
            Self::TimeSpan(_) => DbType::TimeSpan,
        })
    }

    /// True for null and for the default of the type (`0`, `false`, `""`,
    /// the empty `Guid`, ...). [`Property::is_unset`](crate::metadata::Property::is_unset)
    /// says whether that means that a value has to be generated.
    pub fn is_default(&self) -> bool {
        match self {
            Self::Null => true,
            Self::Boolean(v) => !v,
            Self::SByte(v) => *v == 0,
            Self::Byte(v) => *v == 0,
            Self::Int16(v) => *v == 0,
            Self::UInt16(v) => *v == 0,
            Self::Int32(v) => *v == 0,
            Self::UInt32(v) => *v == 0,
            Self::Int64(v) => *v == 0,
            Self::UInt64(v) => *v == 0,
            Self::Single(v) => *v == 0.0,
            Self::Double(v) => *v == 0.0,
            Self::Decimal(v) => *v == Decimal::ZERO,
            Self::String(v) => v.is_empty(),
            Self::Binary(v) => v.is_empty(),
            Self::Guid(v) => *v == Guid::default(),
            Self::DateTime(v) => *v == DateTime::default(),
            Self::DateTimeOffset(v) => *v == DateTimeOffset::default(),
            Self::Date(v) => *v == DateOnly::default(),
            Self::Time(v) => *v == TimeOnly::default(),
            Self::TimeSpan(v) => *v == TimeSpan::default(),
        }
    }

    /// `IComparable.CompareTo`, for sorting values of the same type: null comes
    /// first, `NaN` before all other numbers, and texts are compared by the
    /// numbers of their characters.
    pub fn compare_to(&self, other: &Self) -> Ordering {
        fn compare_floats(a: f64, b: f64) -> Ordering {
            a.partial_cmp(&b).unwrap_or_else(|| b.is_nan().cmp(&a.is_nan()))
        }
        match (self, other) {
            (Self::Null, _) | (_, Self::Null) => other.is_null().cmp(&self.is_null()),
            (Self::Boolean(a), Self::Boolean(b)) => a.cmp(b),
            (Self::Single(a), Self::Single(b)) => compare_floats((*a).into(), (*b).into()),
            (Self::Double(a), Self::Double(b)) => compare_floats(*a, *b),
            (Self::Decimal(a), Self::Decimal(b)) => a.cmp(b),
            (Self::String(a), Self::String(b)) => a.cmp(b),
            (Self::Binary(a), Self::Binary(b)) => a.cmp(b),
            (Self::Guid(a), Self::Guid(b)) => a.to_be_bytes().cmp(&b.to_be_bytes()),
            (Self::DateTime(a), Self::DateTime(b)) => a.ticks().cmp(&b.ticks()),
            (Self::DateTimeOffset(a), Self::DateTimeOffset(b)) => a.utc_ticks().cmp(&b.utc_ticks()),
            (Self::Date(a), Self::Date(b)) => a.day_number().cmp(&b.day_number()),
            (Self::Time(a), Self::Time(b)) => a.ticks().cmp(&b.ticks()),
            (Self::TimeSpan(a), Self::TimeSpan(b)) => a.ticks().cmp(&b.ticks()),
            _ => self.as_integer().cmp(&other.as_integer()),
        }
    }

    /// The value of an integer variant.
    pub fn as_integer(&self) -> Option<i128> {
        Some(match self {
            Self::SByte(v) => i128::from(*v),
            Self::Byte(v) => i128::from(*v),
            Self::Int16(v) => i128::from(*v),
            Self::UInt16(v) => i128::from(*v),
            Self::Int32(v) => i128::from(*v),
            Self::UInt32(v) => i128::from(*v),
            Self::Int64(v) => i128::from(*v),
            Self::UInt64(v) => i128::from(*v),
            _ => return None,
        })
    }

    /// An integer as a value of `db_type`, or `None` if it doesn't fit or the
    /// type isn't an integer type.
    pub fn from_integer(value: i128, db_type: DbType) -> Option<Self> {
        Some(match db_type {
            DbType::SByte => Self::SByte(value.try_into().ok()?),
            DbType::Byte => Self::Byte(value.try_into().ok()?),
            DbType::Int16 => Self::Int16(value.try_into().ok()?),
            DbType::UInt16 => Self::UInt16(value.try_into().ok()?),
            DbType::Int32 => Self::Int32(value.try_into().ok()?),
            DbType::UInt32 => Self::UInt32(value.try_into().ok()?),
            DbType::Int64 => Self::Int64(value.try_into().ok()?),
            DbType::UInt64 => Self::UInt64(value.try_into().ok()?),
            _ => return None,
        })
    }
}

impl std::fmt::Display for DbValue {
    /// The value as it appears in messages when sensitive data logging is on.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Null => f.write_str("<null>"),
            Self::Boolean(true) => f.write_str("True"),
            Self::Boolean(false) => f.write_str("False"),
            Self::SByte(v) => v.fmt(f),
            Self::Byte(v) => v.fmt(f),
            Self::Int16(v) => v.fmt(f),
            Self::UInt16(v) => v.fmt(f),
            Self::Int32(v) => v.fmt(f),
            Self::UInt32(v) => v.fmt(f),
            Self::Int64(v) => v.fmt(f),
            Self::UInt64(v) => v.fmt(f),
            Self::Single(v) => v.fmt(f),
            Self::Double(v) => v.fmt(f),
            Self::Decimal(v) => v.fmt(f),
            Self::String(v) => v.fmt(f),
            Self::Binary(v) => {
                f.write_str("0x")?;
                v.iter().try_for_each(|b| write!(f, "{b:02X}"))
            }
            Self::Guid(v) => v.fmt(f),
            Self::DateTime(v) => v.fmt(f),
            Self::DateTimeOffset(v) => v.fmt(f),
            Self::Date(v) => v.fmt(f),
            Self::Time(v) => v.fmt(f),
            Self::TimeSpan(v) => v.fmt(f),
        }
    }
}

/// A type that a property of an entity can have: the primitives, `Decimal`,
/// `String`, `Vec<u8>`, `Guid`, the date and time types, and `Option` of them for
/// nullable columns.
///
/// ## Enums
///
/// An enum without fields gets it with a derive. As in .NET, its number is
/// stored, an `i32` unless there is a `#[repr(...)]`:
///
/// ```
/// use rustnet_entity_framework_core::{DbSet, DbValue, Entity, PropertyValue, Queryable};
///
/// #[derive(Debug, Clone, Copy, PartialEq, PropertyValue)]
/// enum Status { Draft, Published = 10 }
///
/// #[derive(Entity)]
/// struct Post { id: i32, status: Status, previous: Option<Status> }
///
/// fn published(posts: &DbSet<Post>) -> Queryable<Post> {
///     posts.where_(|p| p.status.eq(Status::Published))
/// }
/// # assert_eq!(Status::Published.to_db_value(), DbValue::Int32(10));
/// ```
///
/// `#[has_conversion(String)]` on the enum stores the names instead, wherever it
/// is used. For one property, use
/// [`has_conversion`](crate::metadata::PropertyBuilder::has_conversion):
///
/// ```
/// use rustnet_entity_framework_core::{DbValue, PropertyValue};
///
/// #[derive(PropertyValue)]
/// #[has_conversion(String)]
/// enum Color { Red, Green }
/// assert_eq!(Color::Green.to_db_value(), DbValue::String("Green".into()));
/// ```
///
/// Reading a number or a name that no variant has is an error. The default of a
/// property that isn't set is the variant 0.
///
/// ## Types of your own
///
/// Implement it to store a type of your own as one of the built-in ones, in
/// every entity that has it. [`NonNullable`](crate::query::NonNullable) lets
/// queries and conversions use it:
///
/// ```
/// use rustnet_entity_framework_core::query::NonNullable;
/// use rustnet_entity_framework_core::{DbType, DbValue, PropertyValue};
/// use rustnet_system::Result;
///
/// #[derive(Debug, Clone, Copy, PartialEq)]
/// struct ProductId(i32);
///
/// impl PropertyValue for ProductId {
///     const DB_TYPE: DbType = DbType::Int32;
///     fn to_db_value(&self) -> DbValue {
///         DbValue::Int32(self.0)
///     }
///     fn from_db_value(value: &DbValue) -> Result<Self> {
///         i32::from_db_value(value).map(Self)
///     }
/// }
/// impl NonNullable for ProductId {}
/// assert_eq!(ProductId::from_db_value(&ProductId(7).to_db_value())?, ProductId(7));
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
#[diagnostic::on_unimplemented(
    message = "`{Self}` cannot be stored in a database column",
    label = "not a property type",
    note = "for a struct with `#[derive(ComplexType)]`, mark the field `#[complex_property]`",
    note = "implement `PropertyValue` for `{Self}`, or mark the field `#[not_mapped]`"
)]
pub trait PropertyValue: Sized + Send + Sync + 'static {
    /// The type of the stored value.
    const DB_TYPE: DbType;
    /// Whether the type has a value for null.
    const IS_NULLABLE: bool = false;
    /// Whether the type only has a few fixed values, so that a key of this type
    /// isn't generated by convention.
    const IS_ENUM: bool = false;

    /// The value to store.
    fn to_db_value(&self) -> DbValue;

    /// Reads a stored value. Integers convert between sizes when the value fits.
    fn from_db_value(value: &DbValue) -> Result<Self>;

    /// The same as [`from_db_value`](Self::from_db_value), for a value that
    /// isn't needed afterwards. Override it when that avoids a copy.
    fn from_owned_db_value(value: DbValue) -> Result<Self> {
        Self::from_db_value(&value)
    }

    /// Whether this is the given stored value. Change detection calls this
    /// for every property, so override it when it can avoid a copy.
    fn equals_db_value(&self, value: &DbValue) -> bool {
        self.to_db_value() == *value
    }

    /// The value that means "not set" if that isn't the default of
    /// [`DB_TYPE`](Self::DB_TYPE).
    fn sentinel() -> Option<DbValue> {
        None
    }

    /// The value for a row that has none, or `None` if the type can't read the
    /// default of [`DB_TYPE`](Self::DB_TYPE), such as an enum without the number
    /// 0. An `Option` returns the one of its type.
    #[doc(hidden)]
    fn unset_value() -> Option<DbValue> {
        let value = Self::sentinel().unwrap_or(Self::DB_TYPE.default_value());
        Self::from_db_value(&value).is_ok().then_some(value)
    }

    /// The type without `Option`.
    #[doc(hidden)]
    fn non_null_type() -> TypeId {
        TypeId::of::<Self>()
    }
}

/// .NET's `Equals`, where it differs from `==`.
trait EqualsValue {
    fn equals_value(&self, other: &Self) -> bool;
}

impl EqualsValue for f32 {
    fn equals_value(&self, other: &Self) -> bool {
        self == other || (self.is_nan() && other.is_nan())
    }
}

impl EqualsValue for f64 {
    fn equals_value(&self, other: &Self) -> bool {
        self == other || (self.is_nan() && other.is_nan())
    }
}

pub(crate) fn cast_error(value: &DbValue, target: DbType) -> Exception {
    match value.db_type() {
        // SqlNullValueException's message.
        None => Exception::invalid_cast("Data is Null. This method or property cannot be called on Null values."),
        Some(source) => Exception::invalid_cast(format!(
            "Unable to cast a value of type '{}' to type '{}'.",
            source.type_name(),
            target.type_name()
        )),
    }
}

macro_rules! integer_property {
    ($($ty:ty => $variant:ident),*) => {$(
        impl PropertyValue for $ty {
            const DB_TYPE: DbType = DbType::$variant;

            fn to_db_value(&self) -> DbValue {
                DbValue::$variant(*self)
            }

            fn from_db_value(value: &DbValue) -> Result<Self> {
                if let DbValue::$variant(v) = value {
                    return Ok(*v);
                }
                let integer = value.as_integer().ok_or_else(|| cast_error(value, Self::DB_TYPE))?;
                integer.try_into().map_err(|_| {
                    Exception::overflow_with_message(format!(
                        "Value was either too large or too small for '{}'.", stringify!($ty)
                    ))
                })
            }

            fn equals_db_value(&self, value: &DbValue) -> bool {
                matches!(value, DbValue::$variant(v) if v == self)
            }
        }
    )*};
}
integer_property!(i8 => SByte, u8 => Byte, i16 => Int16, u16 => UInt16, i32 => Int32, u32 => UInt32, i64 => Int64, u64 => UInt64);

macro_rules! copy_property {
    ($($ty:ty => $variant:ident, $eq:expr;)*) => {$(
        impl PropertyValue for $ty {
            const DB_TYPE: DbType = DbType::$variant;

            fn to_db_value(&self) -> DbValue {
                DbValue::$variant(*self)
            }

            fn from_db_value(value: &DbValue) -> Result<Self> {
                match value {
                    DbValue::$variant(v) => Ok(*v),
                    _ => Err(cast_error(value, Self::DB_TYPE)),
                }
            }

            fn equals_db_value(&self, value: &DbValue) -> bool {
                let equals: fn(&$ty, &$ty) -> bool = $eq;
                matches!(value, DbValue::$variant(v) if equals(self, v))
            }
        }
    )*};
}
copy_property! {
    bool => Boolean, PartialEq::eq;
    f32 => Single, EqualsValue::equals_value;
    f64 => Double, EqualsValue::equals_value;
    Decimal => Decimal, PartialEq::eq;
    Guid => Guid, PartialEq::eq;
    DateTime => DateTime, PartialEq::eq;
    DateTimeOffset => DateTimeOffset, DateTimeOffset::equals_exact;
    DateOnly => Date, PartialEq::eq;
    TimeOnly => Time, PartialEq::eq;
    TimeSpan => TimeSpan, PartialEq::eq;
}

macro_rules! clone_property {
    ($($ty:ty => $variant:ident),*) => {$(
        impl PropertyValue for $ty {
            const DB_TYPE: DbType = DbType::$variant;

            fn to_db_value(&self) -> DbValue {
                DbValue::$variant(self.clone())
            }

            fn from_db_value(value: &DbValue) -> Result<Self> {
                match value {
                    DbValue::$variant(v) => Ok(v.clone()),
                    _ => Err(cast_error(value, Self::DB_TYPE)),
                }
            }

            fn from_owned_db_value(value: DbValue) -> Result<Self> {
                match value {
                    DbValue::$variant(v) => Ok(v),
                    _ => Err(cast_error(&value, Self::DB_TYPE)),
                }
            }

            fn equals_db_value(&self, value: &DbValue) -> bool {
                matches!(value, DbValue::$variant(v) if v == self)
            }
        }
    )*};
}
clone_property!(String => String, Vec<u8> => Binary);

impl<T: PropertyValue> PropertyValue for Option<T> {
    const DB_TYPE: DbType = T::DB_TYPE;
    const IS_NULLABLE: bool = true;
    const IS_ENUM: bool = T::IS_ENUM;

    fn to_db_value(&self) -> DbValue {
        self.as_ref().map_or(DbValue::Null, T::to_db_value)
    }

    fn from_db_value(value: &DbValue) -> Result<Self> {
        if value.is_null() { Ok(None) } else { T::from_db_value(value).map(Some) }
    }

    fn from_owned_db_value(value: DbValue) -> Result<Self> {
        if value.is_null() { Ok(None) } else { T::from_owned_db_value(value).map(Some) }
    }

    fn equals_db_value(&self, value: &DbValue) -> bool {
        match self {
            Some(v) => v.equals_db_value(value),
            None => value.is_null(),
        }
    }

    fn unset_value() -> Option<DbValue> {
        T::unset_value()
    }

    fn non_null_type() -> TypeId {
        T::non_null_type()
    }
}

/// A value for a property of type `T`: the type itself, a value for an
/// `Option` of it, or a `&str` for a `String`.
#[diagnostic::on_unimplemented(message = "`{Self}` can't be used as the value of a `{T}`")]
pub trait IntoPropertyValue<T> {
    /// The value to store.
    fn into_property_value(self) -> DbValue;
}

impl<T: PropertyValue> IntoPropertyValue<T> for T {
    fn into_property_value(self) -> DbValue {
        self.to_db_value()
    }
}

impl<T: PropertyValue> IntoPropertyValue<Option<T>> for T {
    fn into_property_value(self) -> DbValue {
        self.to_db_value()
    }
}

impl IntoPropertyValue<String> for &str {
    fn into_property_value(self) -> DbValue {
        DbValue::String(self.to_owned())
    }
}

impl IntoPropertyValue<Option<String>> for &str {
    fn into_property_value(self) -> DbValue {
        DbValue::String(self.to_owned())
    }
}

/// The primary key passed to `find_async`: one value, or a tuple in the order
/// of the key's properties for a composite key.
///
/// Integers convert to the type of the key when they fit, so `find_async(7)`
/// also finds an `i64` key.
pub trait KeyValues {
    /// The values in order.
    fn into_key_values(self) -> Vec<DbValue>;
}

impl<T: PropertyValue> KeyValues for T {
    fn into_key_values(self) -> Vec<DbValue> {
        vec![self.to_db_value()]
    }
}

impl KeyValues for &str {
    fn into_key_values(self) -> Vec<DbValue> {
        vec![DbValue::String(self.to_owned())]
    }
}

/// One value of a composite key.
#[doc(hidden)]
pub trait KeyPart {
    fn into_db_value(self) -> DbValue;
}

impl<T: PropertyValue> KeyPart for T {
    fn into_db_value(self) -> DbValue {
        self.to_db_value()
    }
}

impl KeyPart for &str {
    fn into_db_value(self) -> DbValue {
        DbValue::String(self.to_owned())
    }
}

impl KeyPart for Option<&str> {
    fn into_db_value(self) -> DbValue {
        self.map_or(DbValue::Null, |text| DbValue::String(text.to_owned()))
    }
}

macro_rules! tuple_keys {
    ($($name:ident)+) => {
        impl<$($name: KeyPart),+> KeyValues for ($($name,)+) {
            #[allow(non_snake_case)]
            fn into_key_values(self) -> Vec<DbValue> {
                let ($($name,)+) = self;
                vec![$($name.into_db_value()),+]
            }
        }
    };
}
tuple_keys!(A B);
tuple_keys!(A B C);
tuple_keys!(A B C D);
tuple_keys!(A B C D E);
tuple_keys!(A B C D E F);

/// Gives an integer the type that it should have. Databases with fewer integer
/// types than Rust return wider ones. Returns whether the value has the type.
pub(crate) fn normalize(value: &mut DbValue, target: DbType) -> bool {
    if value.db_type() == Some(target) {
        return true;
    }
    match value.as_integer().and_then(|v| DbValue::from_integer(v, target)) {
        Some(converted) => {
            *value = converted;
            true
        }
        None => false,
    }
}

/// Converts a key value to the type of its property.
pub(crate) fn convert_key(value: DbValue, target: DbType) -> std::result::Result<DbValue, DbValue> {
    if value.db_type() == Some(target) {
        return Ok(value);
    }
    match value.as_integer().filter(|_| target.is_integer()) {
        // An integer that doesn't fit can't be the key of any row, but the
        // caller has to know: it is not the same as a mismatched type.
        Some(integer) => DbValue::from_integer(integer, target).ok_or(value),
        None => Err(value),
    }
}

/// `DbUpdateException` and `DbUpdateConcurrencyException` name the entries
/// they are about in the exception's `Data`, under this key.
pub(crate) const ENTRIES_DATA_KEY: &str = "Entries";

pub(crate) fn update_exception(kind: ExceptionKind, message: String, ids: &[u64]) -> Exception {
    let list = ids.iter().map(u64::to_string).collect::<Vec<_>>().join(",");
    Exception::of_kind(kind, message).with_data(ENTRIES_DATA_KEY, list)
}

#[cfg(test)]
mod tests {
    use rustnet_system::IParsable;

    use super::*;

    #[test]
    fn values_round_trip() {
        fn check<T: PropertyValue + PartialEq + std::fmt::Debug>(value: T) {
            let db = value.to_db_value();
            assert_eq!(db.db_type().unwrap_or(T::DB_TYPE), T::DB_TYPE);
            assert!(value.equals_db_value(&db));
            assert_eq!(T::from_db_value(&db).unwrap(), value);
        }
        check(true);
        check(-5i8);
        check(5u8);
        check(-5i16);
        check(5u16);
        check(-5i32);
        check(5u32);
        check(i64::MIN);
        check(u64::MAX);
        check(1.5f32);
        check(-1.5f64);
        check(Decimal::parse("-1.50").unwrap());
        check("text".to_owned());
        check(vec![1u8, 2]);
        check(Guid::new_guid());
        check(DateTime::utc_now());
        check(DateTimeOffset::utc_now());
        check(DateOnly::new(2026, 2, 3).unwrap());
        check(TimeOnly::default());
        check(TimeSpan::from_hms(1, 2, 3));
        check(Some(3i32));
        check(None::<String>);
    }

    #[test]
    fn integers_convert_when_they_fit() {
        assert_eq!(i32::from_db_value(&DbValue::Int64(7)).unwrap(), 7);
        assert_eq!(u64::from_db_value(&DbValue::SByte(7)).unwrap(), 7);
        let error = u8::from_db_value(&DbValue::Int64(300)).unwrap_err();
        assert!(error.is(&ExceptionKind::OverflowException));
        assert!(i32::from_db_value(&DbValue::Null).unwrap_err().is(&ExceptionKind::InvalidCastException));
        assert!(i32::from_db_value(&DbValue::String("1".into())).is_err());
    }

    #[test]
    fn equality_is_that_of_dotnet_equals() {
        assert_eq!(DbValue::Double(f64::NAN), DbValue::Double(-f64::NAN));
        assert_eq!(DbValue::Double(0.0), DbValue::Double(-0.0));
        assert!(f32::NAN.equals_db_value(&DbValue::Single(f32::NAN)));
        assert_ne!(DbValue::Int32(1), DbValue::Int64(1));
        let decimal = |text| DbValue::Decimal(Decimal::parse(text).unwrap());
        assert_eq!(decimal("1.0"), decimal("1.00"));
        let hash = |v: &DbValue| {
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            v.hash(&mut hasher);
            hasher.finish()
        };
        assert_eq!(hash(&decimal("1.0")), hash(&decimal("1.00")));
        assert_eq!(hash(&DbValue::Double(0.0)), hash(&DbValue::Double(-0.0)));
        assert_eq!(hash(&DbValue::Double(f64::NAN)), hash(&DbValue::Double(-f64::NAN)));
    }

    #[test]
    fn offsets_are_part_of_equality() {
        let utc = DateTimeOffset::parse("2026-01-01T12:00:00+00:00").unwrap();
        let paris = DateTimeOffset::parse("2026-01-01T13:00:00+01:00").unwrap();
        assert_eq!(utc, paris);
        assert_ne!(DbValue::DateTimeOffset(utc), DbValue::DateTimeOffset(paris));
        assert!(!utc.equals_db_value(&DbValue::DateTimeOffset(paris)));
    }

    #[test]
    fn temporary_values_stay_clear_of_real_keys() {
        assert_eq!(DbType::Int32.temporary_value(1), Some(DbValue::Int32(i32::MIN + 1)));
        assert_eq!(DbType::UInt64.temporary_value(1), Some(DbValue::UInt64(u64::MAX - 1)));
        assert_eq!(DbType::SByte.temporary_value(127), Some(DbValue::SByte(-1)));
        assert_eq!(DbType::SByte.temporary_value(128), None);
        assert_eq!(DbType::Byte.temporary_value(255), None);
        assert_eq!(DbType::String.temporary_value(1), None);
    }
}
