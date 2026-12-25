//! `serde` support for the value types: the text `System.Text.Json` writes
//! and reads by default.
//!
//! JSON follows .NET's converters to the letter: dates are ISO 8601,
//! `TimeSpan` and `TimeOnly` use the `c` format, a [`Decimal`](crate::Decimal)
//! is a number with all its digits (with the feature `json`) and a [`DayOfWeek`](crate::DayOfWeek) is its number.
//! Reading accepts exactly what .NET accepts.
//!
//! Everywhere else (configuration, route and query values, YAML, ...) the
//! same text is written, and reading takes whatever the type's `Parse` does.

pub mod collections;
mod day_of_week;
mod decimal;
mod iso;
#[cfg(all(test, feature = "json"))]
mod tests;
mod text;

use crate::globalization::DateTimeStyles;
use crate::{DateOnly, DateTime, DateTimeOffset, Guid, Result, TimeOnly, TimeSpan, Version};
use serde::de::{self, Deserialize, Deserializer, Visitor};
use serde::ser::{Impossible, Serialize, Serializer};
use std::any::type_name;
use std::fmt;
use std::marker::PhantomData;
use text::Text;

/// Whether a serializer or deserializer with the error type `E` is one of
/// `serde_json`'s (or wraps one, as `serde_path_to_error` does) or belongs to
/// rustnet's `JsonSerializer`.
///
/// By name, because this crate doesn't always depend on `serde_json`. The
/// tests would notice if a name changed.
#[inline]
fn is_json<E>() -> bool {
    type_name::<E>() == "serde_json::error::Error" || is_text_json::<E>()
}

/// Whether `E` is the error of `JsonSerializer`, in `rustnet-text-json`.
#[inline]
fn is_text_json<E>() -> bool {
    type_name::<E>() == "rustnet_text_json::error::Error"
}

/// The newtype structs in which value types hand their text to
/// `JsonSerializer`, which has to tell them from other strings. The names
/// have to be the same as in `rustnet-text-json`.
const VALUE: &str = "$rustnet::json::Value";
/// The same for the default of the type: all zero.
const DEFAULT_VALUE: &str = "$rustnet::json::DefaultValue";
/// The number of an enum.
const ENUM: &str = "$rustnet::json::Enum";

/// Writes the text of a value type.
pub fn serialize_value<S: Serializer>(text: &str, is_default: bool, serializer: S) -> Result<S::Ok, S::Error> {
    if !is_text_json::<S::Error>() {
        return serializer.serialize_str(text);
    }
    serializer.serialize_newtype_struct(if is_default { DEFAULT_VALUE } else { VALUE }, text)
}

/// Whether `S` writes the keys of a JSON object, which have to be strings:
/// it has no way to write a struct.
#[inline]
fn is_json_key<S: Serializer>() -> bool {
    is_json::<S::Error>() && typeid::of::<S::SerializeStruct>() == typeid::of::<Impossible<S::Ok, S::Error>>()
}

/// Whether `E` is the error of ASP.NET Core's parameter binding (route
/// values, queries and headers), which parses with styles of its own. By the
/// error, because serde passes it on where it buffers values, as for
/// `#[serde(flatten)]`. The tests of `rustnet-aspnetcore-http` would notice
/// if the name changed.
#[inline]
fn is_parameter<E>() -> bool {
    type_name::<E>() == "rustnet_aspnetcore_http::values::BindError"
}

/// The message of .NET's `JsonException`. It leaves the value out, which may
/// be a secret in a configuration.
pub fn conversion_error<E: de::Error>(type_name: &str) -> E {
    let json = if is_json::<E>() { "JSON " } else { "" };
    E::custom(format_args!("The {json}value could not be converted to System.{type_name}"))
}

/// A type that is a string in JSON.
trait JsonString: Sized {
    const NAME: &'static str;

    fn write(&self) -> Text;

    /// Whether this is the type's `default` in .NET.
    fn is_default(&self) -> bool;

    /// Reads what .NET's `JsonConverter` for the type reads.
    fn read_json(s: &str) -> Option<Self>;

    /// `Parse`, for text that isn't JSON.
    fn read_text(s: &str) -> Result<Self>;

    /// Reads a route, query or header value with the styles of
    /// `ParameterBindingMethodCache.cs`.
    fn read_parameter(s: &str) -> Result<Self> {
        Self::read_text(s)
    }
}

struct StringVisitor<T>(PhantomData<T>);

impl<T: JsonString> Visitor<'_> for StringVisitor<T> {
    type Value = T;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "a System.{} string", T::NAME)
    }

    fn visit_str<E: de::Error>(self, s: &str) -> Result<T, E> {
        let value = if is_json::<E>() {
            T::read_json(s)
        } else if is_parameter::<E>() {
            T::read_parameter(s).ok()
        } else {
            T::read_text(s).ok()
        };
        value.ok_or_else(|| conversion_error(T::NAME))
    }
}

macro_rules! json_strings {
    ($($t:ty: $format:literal;)*) => {$(
        #[doc = concat!("Writes ", $format, ", like `System.Text.Json`.")]
        ///
        /// Needs the `serde` feature.
        impl Serialize for $t {
            #[inline]
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serialize_value(self.write().as_str(), self.is_default(), serializer)
            }
        }

        /// Reads the strings `System.Text.Json` reads. Outside JSON
        /// (configuration, for example) `Parse` reads the text.
        ///
        /// Needs the `serde` feature.
        impl<'de> Deserialize<'de> for $t {
            #[inline]
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                deserializer.deserialize_str(StringVisitor(PhantomData))
            }
        }
    )*};
}

json_strings! {
    DateTime: "`2026-12-24T10:32:09.042Z`: ISO 8601 without trailing zeros, with `Z` for `Utc`, \
               the offset for `Local` and neither for `Unspecified`";
    DateTimeOffset: "`2026-12-24T10:32:09.042+05:45`: ISO 8601 without trailing zeros";
    DateOnly: "`2026-12-24`";
    TimeOnly: "`10:32:09` or `10:32:09.0420000`";
    TimeSpan: "`1.02:03:04` or `1.02:03:04.5000000` (the format `c`)";
    Guid: "`0f8fad5b-d9cb-469f-a165-70867728950e` (the format `D`)";
    Version: "`1.2.3`";
}

impl JsonString for DateTime {
    const NAME: &'static str = "DateTime";

    fn write(&self) -> Text {
        iso::write_date_time(*self)
    }

    fn is_default(&self) -> bool {
        self.ticks() == 0
    }

    fn read_json(s: &str) -> Option<Self> {
        iso::read_date_time(s)
    }

    /// Unlike in `Parse`, `Z` stays UTC, so that a written value reads back
    /// the same.
    fn read_text(s: &str) -> Result<Self> {
        match iso::read_date_time(s) {
            Some(value) => Ok(value),
            None => DateTime::parse_styles(s, DateTimeStyles::ROUNDTRIP_KIND),
        }
    }

    /// A value with an offset becomes UTC.
    fn read_parameter(s: &str) -> Result<Self> {
        DateTime::parse_styles(s, DateTimeStyles::ALLOW_WHITE_SPACES | DateTimeStyles::ADJUST_TO_UNIVERSAL)
    }
}

impl JsonString for DateTimeOffset {
    const NAME: &'static str = "DateTimeOffset";

    fn write(&self) -> Text {
        iso::write_date_time_offset(*self)
    }

    fn is_default(&self) -> bool {
        self.utc_ticks() == 0
    }

    fn read_json(s: &str) -> Option<Self> {
        iso::read_date_time_offset(s)
    }

    fn read_text(s: &str) -> Result<Self> {
        match iso::read_date_time_offset(s) {
            Some(value) => Ok(value),
            None => DateTimeOffset::parse(s),
        }
    }

    /// A value without an offset is UTC, whatever the server's time zone.
    fn read_parameter(s: &str) -> Result<Self> {
        DateTimeOffset::parse_styles(s, DateTimeStyles::ALLOW_WHITE_SPACES | DateTimeStyles::ASSUME_UNIVERSAL)
    }
}

impl JsonString for DateOnly {
    const NAME: &'static str = "DateOnly";

    fn write(&self) -> Text {
        iso::write_date_only(*self)
    }

    fn is_default(&self) -> bool {
        *self == Self::MIN_VALUE
    }

    fn read_json(s: &str) -> Option<Self> {
        iso::read_date_only(s)
    }

    fn read_text(s: &str) -> Result<Self> {
        DateOnly::parse(s)
    }
}

/// `Utf8Parser.TryParse(source, out TimeSpan, out consumed, 'c')`, given
/// that all of `s` has to be used and can't start with white space.
fn read_constant_time_span(s: &str) -> Option<TimeSpan> {
    // The `c` format of `TimeSpan.ParseExact` also takes white space and a
    // point without digits on both sides.
    let digits = s.strip_prefix('-').unwrap_or(s).as_bytes();
    let mut after_digit = false;
    for &b in digits {
        match b {
            b'0'..=b'9' => after_digit = true,
            b':' | b'.' if after_digit => after_digit = false,
            _ => return None,
        }
    }
    if !after_digit {
        return None;
    }
    TimeSpan::try_parse_exact(s, "c")
}

impl JsonString for TimeOnly {
    const NAME: &'static str = "TimeOnly";

    fn write(&self) -> Text {
        text::write_time_span(self.to_time_span())
    }

    fn is_default(&self) -> bool {
        *self == Self::MIN_VALUE
    }

    fn read_json(s: &str) -> Option<Self> {
        // No sign and no days.
        let separator = s.bytes().find(|b| !b.is_ascii_digit());
        if separator != Some(b':') {
            return None;
        }
        TimeOnly::from_time_span(read_constant_time_span(s)?).ok()
    }

    fn read_text(s: &str) -> Result<Self> {
        TimeOnly::parse(s)
    }
}

impl JsonString for TimeSpan {
    const NAME: &'static str = "TimeSpan";

    fn write(&self) -> Text {
        text::write_time_span(*self)
    }

    fn is_default(&self) -> bool {
        *self == Self::ZERO
    }

    fn read_json(s: &str) -> Option<Self> {
        read_constant_time_span(s)
    }

    fn read_text(s: &str) -> Result<Self> {
        TimeSpan::parse(s)
    }
}

impl JsonString for Guid {
    const NAME: &'static str = "Guid";

    fn write(&self) -> Text {
        let mut text = Text::new();
        text.push_str(&self.hyphenated());
        text
    }

    fn is_default(&self) -> bool {
        *self == Self::EMPTY
    }

    fn read_json(s: &str) -> Option<Self> {
        Guid::from_hyphenated(s.as_bytes().try_into().ok()?)
    }

    fn read_text(s: &str) -> Result<Self> {
        Guid::parse(s)
    }
}

impl JsonString for Version {
    const NAME: &'static str = "Version";

    fn write(&self) -> Text {
        let mut text = Text::new();
        text.push_number(self.major().unsigned_abs(), 1);
        for part in [self.minor(), self.build(), self.revision()] {
            if part >= 0 {
                text.push(b'.');
                text.push_number(part.unsigned_abs(), 1);
            }
        }
        text
    }

    fn is_default(&self) -> bool {
        false
    }

    fn read_json(s: &str) -> Option<Self> {
        // .NET refuses white space around the version, but not inside.
        let bytes = s.as_bytes();
        if !(bytes.first()?.is_ascii_digit() && bytes.last()?.is_ascii_digit()) {
            return None;
        }
        Version::try_parse(s)
    }

    fn read_text(s: &str) -> Result<Self> {
        Version::parse(s)
    }
}

#[cfg(all(test, not(feature = "json")))]
mod tests_without_json {
    use crate::{DateTime, DayOfWeek, Decimal, decimal};
    use serde::Deserialize;
    use serde::de::IntoDeserializer;
    use serde::de::value::{Error, StrDeserializer};

    /// A Decimal fails loudly, the rest doesn't need the feature.
    #[test]
    fn json() {
        assert!(serde_json::to_string(&decimal!(1.50)).unwrap_err().to_string().contains("`json` feature"));
        assert!(serde_json::from_str::<Decimal>("1.50").unwrap_err().to_string().contains("`json` feature"));
        assert!(serde_json::from_str::<DateTime>("\"12/24/2026\"").is_err());
        assert_eq!(serde_json::to_string(&DayOfWeek::Monday).unwrap(), "1");
        let text: StrDeserializer<'_, Error> = "1.50".into_deserializer();
        assert_eq!(Decimal::deserialize(text).unwrap().to_string(), "1.50");
    }
}
