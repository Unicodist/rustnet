//! Structured log values: what a message template hole holds.

use rustnet_system::{DateTime, Decimal, Exception, Guid, IFormattable, TimeSpan};
use std::borrow::Cow;
use std::fmt;
use std::marker::PhantomData;
use std::rc::Rc;
use std::sync::Arc;

/// A value captured by a message template hole, kept typed so structured
/// providers (JSON, `log` key-values) see numbers as numbers.
///
/// The `object` of .NET's `KeyValuePair<string, object?>`. Borrowed and
/// `Copy`, so capturing values for a log call allocates nothing.
///
/// Formatting follows .NET's `LogValuesFormatter`: `Null` prints `(null)`,
/// booleans print `True`/`False`, sequences print their items separated by
/// `", "`, and floating-point numbers print like `double.ToString()`.
#[derive(Clone, Copy)]
#[non_exhaustive]
pub enum LogValue<'a> {
    /// `null` (`None`).
    Null,
    /// `bool`
    Bool(bool),
    /// `char`
    Char(char),
    /// `sbyte`
    I8(i8),
    /// `short`
    I16(i16),
    /// `int`
    I32(i32),
    /// `long` (also `isize`)
    I64(i64),
    /// `Int128`
    I128(i128),
    /// `byte`
    U8(u8),
    /// `ushort`
    U16(u16),
    /// `uint`
    U32(u32),
    /// `ulong` (also `usize`)
    U64(u64),
    /// `UInt128`
    U128(u128),
    /// `float`
    F32(f32),
    /// `double`
    F64(f64),
    /// `decimal`
    Decimal(Decimal),
    /// `string`
    Str(&'a str),
    /// `System.DateTime` (honours format specifiers such as `{When:yyyy-MM-dd}`).
    DateTime(DateTime),
    /// `System.TimeSpan`
    TimeSpan(TimeSpan),
    /// `System.Guid` (honours `N`, `D`, `B`, `P`, `X`).
    Guid(Guid),
    /// `IEnumerable`: formatted as `a, b, c`, written as an array by
    /// structured providers.
    Seq(LogValueSeq<'a>),
    /// Any other value, through its `Display` implementation.
    Display(&'a dyn fmt::Display),
    /// A value with only a `Debug` implementation.
    Debug(&'a dyn fmt::Debug),
}

impl<'a> LogValue<'a> {
    /// A value formatted through `Display`.
    pub fn display(value: &'a dyn fmt::Display) -> Self {
        LogValue::Display(value)
    }

    /// A value formatted through `Debug`.
    pub fn debug(value: &'a dyn fmt::Debug) -> Self {
        LogValue::Debug(value)
    }

    /// The value as an `i128` for every integer variant that fits.
    pub fn as_i128(&self) -> Option<i128> {
        Some(match *self {
            LogValue::I8(v) => v.into(),
            LogValue::I16(v) => v.into(),
            LogValue::I32(v) => v.into(),
            LogValue::I64(v) => v.into(),
            LogValue::I128(v) => v,
            LogValue::U8(v) => v.into(),
            LogValue::U16(v) => v.into(),
            LogValue::U32(v) => v.into(),
            LogValue::U64(v) => v.into(),
            LogValue::U128(v) => i128::try_from(v).ok()?,
            _ => return None,
        })
    }

    /// Whether this is [`LogValue::Null`].
    pub fn is_null(&self) -> bool {
        matches!(self, LogValue::Null)
    }

    /// The value as `IFormattable`, for the variants that have .NET format strings.
    fn as_formattable(&self) -> Option<&dyn IFormattable> {
        Some(match self {
            LogValue::I8(v) => v,
            LogValue::I16(v) => v,
            LogValue::I32(v) => v,
            LogValue::I64(v) => v,
            LogValue::I128(v) => v,
            LogValue::U8(v) => v,
            LogValue::U16(v) => v,
            LogValue::U32(v) => v,
            LogValue::U64(v) => v,
            LogValue::U128(v) => v,
            LogValue::F32(v) => v,
            LogValue::F64(v) => v,
            LogValue::Decimal(v) => v,
            LogValue::DateTime(v) => v,
            LogValue::Guid(v) => v,
            _ => return None,
        })
    }

    /// Writes the value with an optional .NET format string (the part after
    /// `:` in `{Amount:N2}`), in the invariant culture. Numbers, `DateTime`
    /// and `Guid` support every standard and custom format through
    /// [`IFormattable`]. Other values, and invalid formats, fall back to the
    /// default formatting, as `string.Format` does for types that are not
    /// `IFormattable`.
    pub fn write_formatted(&self, out: &mut dyn fmt::Write, format: Option<&str>) -> fmt::Result {
        if let (Some(format), Some(formattable)) = (format.filter(|f| !f.is_empty()), self.as_formattable()) {
            let mut text = String::new();
            if formattable.format_to(&mut text, format, None).is_ok() {
                return out.write_str(&text);
            }
        }
        write!(out, "{self}")
    }
}

/// `double.ToString()`: .NET's shortest round-trip form (`1E+15`, `∞`).
fn write_float(f: &mut fmt::Formatter<'_>, value: &dyn IFormattable) -> fmt::Result {
    let mut text = String::new();
    value.format_to(&mut text, "", None).map_err(|_| fmt::Error)?;
    f.write_str(&text)
}

impl fmt::Display for LogValue<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            LogValue::Null => f.write_str("(null)"),
            LogValue::Bool(v) => f.write_str(if v { "True" } else { "False" }),
            LogValue::Char(v) => fmt::Display::fmt(&v, f),
            LogValue::I8(v) => fmt::Display::fmt(&v, f),
            LogValue::I16(v) => fmt::Display::fmt(&v, f),
            LogValue::I32(v) => fmt::Display::fmt(&v, f),
            LogValue::I64(v) => fmt::Display::fmt(&v, f),
            LogValue::I128(v) => fmt::Display::fmt(&v, f),
            LogValue::U8(v) => fmt::Display::fmt(&v, f),
            LogValue::U16(v) => fmt::Display::fmt(&v, f),
            LogValue::U32(v) => fmt::Display::fmt(&v, f),
            LogValue::U64(v) => fmt::Display::fmt(&v, f),
            LogValue::U128(v) => fmt::Display::fmt(&v, f),
            LogValue::F32(v) => write_float(f, &v),
            LogValue::F64(v) => write_float(f, &v),
            LogValue::Decimal(v) => fmt::Display::fmt(&v, f),
            LogValue::Str(v) => f.write_str(v),
            LogValue::DateTime(v) => fmt::Display::fmt(&v, f),
            LogValue::TimeSpan(v) => fmt::Display::fmt(&v, f),
            LogValue::Guid(v) => fmt::Display::fmt(&v, f),
            LogValue::Seq(seq) => {
                for (i, item) in seq.iter().enumerate() {
                    if i > 0 {
                        f.write_str(", ")?;
                    }
                    fmt::Display::fmt(&item, f)?;
                }
                Ok(())
            }
            LogValue::Display(v) => fmt::Display::fmt(v, f),
            LogValue::Debug(v) => fmt::Debug::fmt(v, f),
        }
    }
}

impl fmt::Debug for LogValue<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            LogValue::Null => f.write_str("Null"),
            LogValue::Str(v) => fmt::Debug::fmt(v, f),
            _ => write!(f, "{self}"),
        }
    }
}

/// A borrowed sequence of values (`IEnumerable` in a template hole).
#[derive(Clone, Copy)]
pub struct LogValueSeq<'a> {
    data: *const (),
    len: usize,
    get: unsafe fn(*const (), usize) -> LogValue<'a>,
    _items: PhantomData<&'a ()>,
}

unsafe fn get_item<'a, T: ToLogValue + 'a>(data: *const (), index: usize) -> LogValue<'a> {
    // SAFETY: `data` points at a live `[T]` of more than `index` items for 'a
    // (checked by `LogValueSeq::get`).
    unsafe { (*(data as *const T).add(index)).to_log_value() }
}

impl<'a> LogValueSeq<'a> {
    /// A sequence over a slice.
    pub fn from_slice<T: ToLogValue + 'a>(items: &'a [T]) -> Self {
        Self { data: items.as_ptr() as *const (), len: items.len(), get: get_item::<'a, T>, _items: PhantomData }
    }

    /// The number of items.
    pub fn len(&self) -> usize {
        self.len
    }

    /// Whether there are no items.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The item at `index`.
    pub fn get(&self, index: usize) -> Option<LogValue<'a>> {
        // SAFETY: in bounds of the slice this was built from.
        (index < self.len).then(|| unsafe { (self.get)(self.data, index) })
    }

    /// Iterates the items.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = LogValue<'a>> + '_ {
        (0..self.len).map(|i| self.get(i).expect("in bounds"))
    }
}

/// Converts a value into a typed [`LogValue`].
///
/// Implemented for primitives, strings, `Option` (as `Null`), sequences and
/// the `System` types. The log macros fall back to `Display`, then `Debug`,
/// for every other type, so implement this only to keep a custom type
/// structured.
pub trait ToLogValue {
    /// The value, borrowed from `self`.
    fn to_log_value(&self) -> LogValue<'_>;
}

macro_rules! int_values {
    ($variant:ident: $($t:ty),*) => {$(
        impl ToLogValue for $t {
            #[inline]
            fn to_log_value(&self) -> LogValue<'_> {
                LogValue::$variant(*self as _)
            }
        }
    )*};
}
int_values!(I8: i8);
int_values!(I16: i16);
int_values!(I32: i32);
int_values!(I64: i64, isize);
int_values!(I128: i128);
int_values!(U8: u8);
int_values!(U16: u16);
int_values!(U32: u32);
int_values!(U64: u64, usize);
int_values!(U128: u128);
int_values!(F32: f32);
int_values!(F64: f64);
int_values!(Decimal: Decimal);
int_values!(Bool: bool);
int_values!(Char: char);
int_values!(DateTime: DateTime);
int_values!(TimeSpan: TimeSpan);
int_values!(Guid: Guid);

macro_rules! str_values {
    ($($t:ty),*) => {$(
        impl ToLogValue for $t {
            #[inline]
            fn to_log_value(&self) -> LogValue<'_> {
                LogValue::Str(self)
            }
        }
    )*};
}
str_values!(str, String, Cow<'_, str>);

impl ToLogValue for Exception {
    fn to_log_value(&self) -> LogValue<'_> {
        LogValue::Display(self)
    }
}

impl ToLogValue for LogValue<'_> {
    fn to_log_value(&self) -> LogValue<'_> {
        *self
    }
}

impl<T: ToLogValue> ToLogValue for Option<T> {
    fn to_log_value(&self) -> LogValue<'_> {
        match self {
            Some(v) => v.to_log_value(),
            None => LogValue::Null,
        }
    }
}

impl<T: ToLogValue + ?Sized> ToLogValue for &T {
    #[inline]
    fn to_log_value(&self) -> LogValue<'_> {
        (**self).to_log_value()
    }
}

impl<T: ToLogValue + ?Sized> ToLogValue for &mut T {
    #[inline]
    fn to_log_value(&self) -> LogValue<'_> {
        (**self).to_log_value()
    }
}

impl<T: ToLogValue + ?Sized> ToLogValue for Box<T> {
    #[inline]
    fn to_log_value(&self) -> LogValue<'_> {
        (**self).to_log_value()
    }
}

impl<T: ToLogValue + ?Sized> ToLogValue for Arc<T> {
    #[inline]
    fn to_log_value(&self) -> LogValue<'_> {
        (**self).to_log_value()
    }
}

impl<T: ToLogValue + ?Sized> ToLogValue for Rc<T> {
    #[inline]
    fn to_log_value(&self) -> LogValue<'_> {
        (**self).to_log_value()
    }
}

impl<T: ToLogValue> ToLogValue for [T] {
    fn to_log_value(&self) -> LogValue<'_> {
        LogValue::Seq(LogValueSeq::from_slice(self))
    }
}

impl<T: ToLogValue, const N: usize> ToLogValue for [T; N] {
    fn to_log_value(&self) -> LogValue<'_> {
        LogValue::Seq(LogValueSeq::from_slice(self.as_slice()))
    }
}

impl<T: ToLogValue> ToLogValue for Vec<T> {
    fn to_log_value(&self) -> LogValue<'_> {
        LogValue::Seq(LogValueSeq::from_slice(self.as_slice()))
    }
}

/// An owned [`LogValue`], kept by scopes and other states that outlive the
/// call that created them. Values without a typed form are formatted to a
/// string when captured.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum OwnedLogValue {
    /// `null`
    Null,
    /// `bool`
    Bool(bool),
    /// `char`
    Char(char),
    /// `sbyte`
    I8(i8),
    /// `short`
    I16(i16),
    /// `int`
    I32(i32),
    /// `long`
    I64(i64),
    /// `Int128`
    I128(i128),
    /// `byte`
    U8(u8),
    /// `ushort`
    U16(u16),
    /// `uint`
    U32(u32),
    /// `ulong`
    U64(u64),
    /// `UInt128`
    U128(u128),
    /// `float`
    F32(f32),
    /// `double`
    F64(f64),
    /// `decimal`
    Decimal(Decimal),
    /// A string, or any value formatted to one.
    String(Box<str>),
    /// `DateTime`
    DateTime(DateTime),
    /// `TimeSpan`
    TimeSpan(TimeSpan),
    /// `Guid`
    Guid(Guid),
    /// A sequence.
    Seq(Box<[OwnedLogValue]>),
}

impl OwnedLogValue {
    /// The borrowed form.
    pub fn as_log_value(&self) -> LogValue<'_> {
        match self {
            OwnedLogValue::Null => LogValue::Null,
            OwnedLogValue::Bool(v) => LogValue::Bool(*v),
            OwnedLogValue::Char(v) => LogValue::Char(*v),
            OwnedLogValue::I64(v) => LogValue::I64(*v),
            OwnedLogValue::U32(v) => LogValue::U32(*v),
            OwnedLogValue::U16(v) => LogValue::U16(*v),
            OwnedLogValue::U8(v) => LogValue::U8(*v),
            OwnedLogValue::I32(v) => LogValue::I32(*v),
            OwnedLogValue::I16(v) => LogValue::I16(*v),
            OwnedLogValue::I8(v) => LogValue::I8(*v),
            OwnedLogValue::U64(v) => LogValue::U64(*v),
            OwnedLogValue::I128(v) => LogValue::I128(*v),
            OwnedLogValue::U128(v) => LogValue::U128(*v),
            OwnedLogValue::F32(v) => LogValue::F32(*v),
            OwnedLogValue::F64(v) => LogValue::F64(*v),
            OwnedLogValue::Decimal(v) => LogValue::Decimal(*v),
            OwnedLogValue::String(v) => LogValue::Str(v),
            OwnedLogValue::DateTime(v) => LogValue::DateTime(*v),
            OwnedLogValue::TimeSpan(v) => LogValue::TimeSpan(*v),
            OwnedLogValue::Guid(v) => LogValue::Guid(*v),
            OwnedLogValue::Seq(v) => LogValue::Seq(LogValueSeq::from_slice(v)),
        }
    }
}

impl From<LogValue<'_>> for OwnedLogValue {
    fn from(value: LogValue<'_>) -> Self {
        match value {
            LogValue::Null => OwnedLogValue::Null,
            LogValue::Bool(v) => OwnedLogValue::Bool(v),
            LogValue::Char(v) => OwnedLogValue::Char(v),
            LogValue::I64(v) => OwnedLogValue::I64(v),
            LogValue::U32(v) => OwnedLogValue::U32(v),
            LogValue::U16(v) => OwnedLogValue::U16(v),
            LogValue::U8(v) => OwnedLogValue::U8(v),
            LogValue::I32(v) => OwnedLogValue::I32(v),
            LogValue::I16(v) => OwnedLogValue::I16(v),
            LogValue::I8(v) => OwnedLogValue::I8(v),
            LogValue::U64(v) => OwnedLogValue::U64(v),
            LogValue::I128(v) => OwnedLogValue::I128(v),
            LogValue::U128(v) => OwnedLogValue::U128(v),
            LogValue::F32(v) => OwnedLogValue::F32(v),
            LogValue::F64(v) => OwnedLogValue::F64(v),
            LogValue::Decimal(v) => OwnedLogValue::Decimal(v),
            LogValue::Str(v) => OwnedLogValue::String(v.into()),
            LogValue::DateTime(v) => OwnedLogValue::DateTime(v),
            LogValue::TimeSpan(v) => OwnedLogValue::TimeSpan(v),
            LogValue::Guid(v) => OwnedLogValue::Guid(v),
            LogValue::Seq(seq) => OwnedLogValue::Seq(seq.iter().map(OwnedLogValue::from).collect()),
            LogValue::Display(_) | LogValue::Debug(_) => OwnedLogValue::String(value.to_string().into()),
        }
    }
}

impl ToLogValue for OwnedLogValue {
    fn to_log_value(&self) -> LogValue<'_> {
        self.as_log_value()
    }
}

impl fmt::Display for OwnedLogValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.as_log_value(), f)
    }
}

/// Capture machinery for the log macros: picks `ToLogValue`, then
/// `Display`, then `Debug` for each argument by autoref specialisation.
#[doc(hidden)]
pub mod capture {
    use super::{LogValue, ToLogValue};
    use std::fmt;

    pub struct Wrap<'a, T: ?Sized>(pub &'a T);

    pub trait ViaToLogValue<'a> {
        fn __log_value(&self) -> LogValue<'a>;
    }
    impl<'a, T: ToLogValue + ?Sized> ViaToLogValue<'a> for &&Wrap<'a, T> {
        #[inline]
        fn __log_value(&self) -> LogValue<'a> {
            self.0.to_log_value()
        }
    }

    pub trait ViaDisplay<'a> {
        fn __log_value(&self) -> LogValue<'a>;
    }
    impl<'a, T: fmt::Display> ViaDisplay<'a> for &Wrap<'a, T> {
        #[inline]
        fn __log_value(&self) -> LogValue<'a> {
            LogValue::Display(self.0)
        }
    }

    pub trait ViaDebug<'a> {
        fn __log_value(&self) -> LogValue<'a>;
    }
    impl<'a, T: fmt::Debug> ViaDebug<'a> for Wrap<'a, T> {
        #[inline]
        fn __log_value(&self) -> LogValue<'a> {
            LogValue::Debug(self.0)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fmt(value: LogValue<'_>, format: &str) -> String {
        let mut s = String::new();
        value.write_formatted(&mut s, Some(format)).unwrap();
        s
    }

    #[test]
    fn dotnet_formatting() {
        assert_eq!(LogValue::F64(1e20).to_string(), "1E+20");
        assert_eq!(LogValue::F64(0.1).to_string(), "0.1");
        assert_eq!(LogValue::F32(0.1).to_string(), "0.1");
        assert_eq!(LogValue::F64(f64::INFINITY).to_string(), "Infinity");
        assert_eq!(LogValue::Bool(true).to_string(), "True");
        assert_eq!(LogValue::Null.to_string(), "(null)");
        assert_eq!(fmt(LogValue::F64(1234.5678), "N2"), "1,234.57");
        assert_eq!(fmt(LogValue::F64(0.5), "0.00"), "0.50");
        let price = rustnet_system::decimal!(1234.50);
        assert_eq!(price.to_log_value().to_string(), "1234.50");
        assert_eq!(fmt(price.to_log_value(), "N1"), "1,234.5");
        assert_eq!(OwnedLogValue::from(price.to_log_value()), OwnedLogValue::Decimal(price));
        assert_eq!(fmt(LogValue::I32(-1), "X"), "FFFFFFFF");
        assert_eq!(fmt(LogValue::I8(-1), "X"), "FF");
        assert_eq!(fmt(LogValue::I32(42), "D5"), "00042");
        assert_eq!(fmt(LogValue::Str("x"), "N2"), "x", "non-formattable values ignore the format");
        assert_eq!(fmt(LogValue::F64(1.5), "Q"), "1.5", "invalid formats fall back");
    }
}
