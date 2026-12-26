//! What can be done in a query with the types of properties.

use rustnet_system::{DateOnly, DateTime, DateTimeOffset, Decimal, Guid, TimeOnly, TimeSpan};

use crate::value::PropertyValue;

/// A property type that isn't an `Option`. Implement it for a
/// [`PropertyValue`] of your own.
pub trait NonNullable: PropertyValue {}

/// How the type of an expression follows from its operand: `length()` of a
/// `String` is an `i32`, and that of an `Option<String>` an `Option<i32>`.
pub trait Nullability: PropertyValue {
    /// The type without `Option`.
    type NonNull: NonNullable;
    /// The type as an `Option`.
    type Nullable: PropertyValue;
    /// `U`, or `Option<U>` if this type is an `Option`.
    type With<U: NonNullable>: PropertyValue;
}

impl<T: NonNullable> Nullability for T {
    type NonNull = T;
    type Nullable = Option<T>;
    type With<U: NonNullable> = U;
}

impl<T: NonNullable> Nullability for Option<T> {
    type NonNull = T;
    type Nullable = Option<T>;
    type With<U: NonNullable> = Option<U>;
}

/// A type whose values have an order, for `lt`, `gt`, `min_async` and
/// `max_async`.
#[diagnostic::on_unimplemented(message = "values of type `{Self}` can't be compared with `<` in a query")]
pub trait OrderedValue: PropertyValue {}

/// A type that `+`, `-`, `*`, `/` and `cast` work on.
#[diagnostic::on_unimplemented(message = "`{Self}` is not a number that a query can calculate with")]
pub trait NumericValue: Nullability {}

/// A type that `%` works on.
#[diagnostic::on_unimplemented(message = "`%` in a query needs integers, not `{Self}`")]
pub trait IntegerValue: NumericValue {}

/// A type that `+` works on: a number, or a `String`.
#[diagnostic::on_unimplemented(
    message = "values of type `{Self}` can't be added in a query",
    note = "for an `Option<String>`, use `get_value_or_default(\"\")` first"
)]
pub trait AddableValue: PropertyValue {}

/// A type that `sum_async` and `average_async` work on.
#[diagnostic::on_unimplemented(
    message = "values of type `{Self}` can't be summed up in a query",
    note = "`cast` converts the values to another type"
)]
pub trait SummableValue: NumericValue {
    /// The type of the sum: at least an `i32`, as in C#. The sum of no values
    /// is 0.
    type Sum: PropertyValue;
    /// The type of the average: an `Option` if there can be no values without
    /// that being an error.
    type Average: PropertyValue;
}

/// `String` or `Option<String>`.
#[diagnostic::on_unimplemented(message = "`{Self}` is not a string")]
pub trait TextValue: Nullability {}

/// A type with a date.
#[diagnostic::on_unimplemented(message = "`{Self}` has no date")]
pub trait DateValue: Nullability {}

/// A type with a time of day.
#[diagnostic::on_unimplemented(message = "`{Self}` has no time of day")]
pub trait TimeValue: Nullability {}

macro_rules! implement {
    ($($trait:ident: $($ty:ty),*;)*) => {$($(
        impl $trait for $ty {}
        impl $trait for Option<$ty> {}
    )*)*};
}
implement! {
    NumericValue: i8, u8, i16, u16, i32, u32, i64, u64, f32, f64, Decimal;
    IntegerValue: i8, u8, i16, u16, i32, u32, i64, u64;
    AddableValue: i8, u8, i16, u16, i32, u32, i64, u64, f32, f64, Decimal;
    TextValue: String;
    DateValue: DateTime, DateTimeOffset, DateOnly;
    TimeValue: DateTime, DateTimeOffset, TimeOnly;
}
impl AddableValue for String {}

macro_rules! ordered {
    ($($ty:ty),*) => {$(impl OrderedValue for $ty {})*};
}
ordered!(i8, u8, i16, u16, i32, u32, i64, u64, f32, f64, Decimal, String, Guid);
ordered!(DateTime, DateTimeOffset, DateOnly, TimeOnly, TimeSpan);
impl<T: OrderedValue + NonNullable> OrderedValue for Option<T> {}

macro_rules! non_nullable {
    ($($ty:ty),*) => {$(impl NonNullable for $ty {})*};
}
non_nullable!(bool, i8, u8, i16, u16, i32, u32, i64, u64, f32, f64, Decimal, String, Vec<u8>);
non_nullable!(Guid, DateTime, DateTimeOffset, DateOnly, TimeOnly, TimeSpan);

macro_rules! summable {
    ($($ty:ty => $sum:ty, $average:ty;)*) => {$(
        impl SummableValue for $ty {
            type Sum = $sum;
            type Average = $average;
        }
        impl SummableValue for Option<$ty> {
            type Sum = $sum;
            type Average = Option<$average>;
        }
    )*};
}
summable! {
    i8 => i32, f64;
    u8 => i32, f64;
    i16 => i32, f64;
    u16 => i32, f64;
    i32 => i32, f64;
    u32 => i64, f64;
    i64 => i64, f64;
    f32 => f32, f32;
    f64 => f64, f64;
    Decimal => Decimal, Decimal;
}
