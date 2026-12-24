//! `Decimal` as a JSON number with all its digits (`DecimalConverter.cs`).
//!
//! serde has no number type that holds a `Decimal`: an `f64` would lose
//! digits and the trailing zeros of `1.50`. `serde_json`'s raw values carry
//! the text of the number instead.

use super::{conversion_error, is_json, is_json_key, is_parameter, is_text_json, serialize_value};
use crate::globalization::NumberStyles;
use crate::{Decimal, INumberBase, Result};
#[cfg(feature = "json")]
use serde::de::MapAccess;
use serde::de::{self, Deserialize, Deserializer, Visitor};
use serde::ser::{Serialize, Serializer};
use std::any::type_name;
use std::fmt;

/// The newtype struct in which `rustnet-text-json` takes and gives the text
/// of a number. Has to be the same as there.
const NUMBER: &str = "$rustnet::json::Number";

/// Writes a JSON number with all the digits of the value, like
/// `System.Text.Json`: `1.50` stays `1.50`. A dictionary key, and any format
/// other than JSON, gets a string with the same digits.
///
/// `serde_json::to_value` keeps the digits only up to the precision of a
/// `serde_json::Number`.
///
/// Needs the `serde` feature, and `json` for the numbers of `serde_json`.
impl Serialize for Decimal {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.with_text(|text| {
            if is_json::<S::Error>() && !is_json_key::<S>() {
                if is_text_json::<S::Error>() {
                    return serializer.serialize_newtype_struct(NUMBER, text);
                }
                return json::write(text, serializer);
            }
            serialize_value(text, false, serializer)
        })
    }
}

/// Reads a JSON number exactly, or a string that holds one (as .NET's web
/// defaults allow). Digits beyond the 28 or 29 that fit are rounded.
///
/// Inside a `#[serde(flatten)]`, untagged or internally tagged type, serde
/// itself reads JSON numbers as `f64` first, which keeps 15 to 17 digits.
/// Number types of other formats, such as TOML's floats, hold no more either:
/// write a string there to keep every digit.
///
/// Needs the `serde` feature, and `json` for `serde_json`.
impl<'de> Deserialize<'de> for Decimal {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        if is_text_json::<D::Error>() {
            deserializer.deserialize_newtype_struct(NUMBER, DecimalVisitor)
        } else if is_json::<D::Error>() {
            json::read(deserializer)
        } else if is_buffered::<D>() {
            deserializer.deserialize_any(DecimalVisitor)
        } else {
            // Formats that guess types (YAML, CSV) then pass on the text, and
            // those with real numbers (TOML) still call the number visitors.
            deserializer.deserialize_str(DecimalVisitor)
        }
    }
}

/// Whether `D` holds a value that has been read already: what serde keeps for
/// flattened, untagged and internally tagged types, or something like
/// `serde_yaml::Value`. They know if it is a number and don't give it as a
/// string.
fn is_buffered<D>() -> bool {
    let name = type_name::<D>();
    name.contains("::ContentDeserializer<")
        || name.contains("::ContentRefDeserializer<")
        || name.ends_with("::value::Value")
}

/// Reads a sign, digits with a decimal point and an exponent, without white
/// space around them.
fn read_number<E: de::Error>(text: &str) -> Result<Decimal, E> {
    let styles = NumberStyles::ALLOW_LEADING_SIGN | NumberStyles::ALLOW_DECIMAL_POINT | NumberStyles::ALLOW_EXPONENT;
    Decimal::parse_styles(text, styles).map_err(|_| conversion_error("Decimal"))
}

struct DecimalVisitor;

impl<'de> Visitor<'de> for DecimalVisitor {
    type Value = Decimal;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a System.Decimal number")
    }

    fn visit_newtype_struct<D: Deserializer<'de>>(self, deserializer: D) -> Result<Decimal, D::Error> {
        deserializer.deserialize_any(self)
    }

    fn visit_str<E: de::Error>(self, s: &str) -> Result<Decimal, E> {
        if is_json::<E>() {
            return read_number(s);
        }
        // Without thousands separators but with exponents in .NET's
        // configuration binder; the other way around in ASP.NET Core.
        let styles = if is_parameter::<E>() { NumberStyles::NUMBER } else { NumberStyles::FLOAT };
        Decimal::parse_styles(s, styles).map_err(|_| conversion_error("Decimal"))
    }

    fn visit_i64<E: de::Error>(self, value: i64) -> Result<Decimal, E> {
        Ok(Decimal::from(value))
    }

    fn visit_u64<E: de::Error>(self, value: u64) -> Result<Decimal, E> {
        Ok(Decimal::from(value))
    }

    fn visit_i128<E: de::Error>(self, value: i128) -> Result<Decimal, E> {
        Decimal::try_from(value).map_err(|_| conversion_error("Decimal"))
    }

    fn visit_u128<E: de::Error>(self, value: u128) -> Result<Decimal, E> {
        Decimal::try_from(value).map_err(|_| conversion_error("Decimal"))
    }

    // The shortest digits that identify the float are the ones that were
    // written, if there were no more than it can hold.
    fn visit_f32<E: de::Error>(self, value: f32) -> Result<Decimal, E> {
        read_number(&format!("{value:e}"))
    }

    fn visit_f64<E: de::Error>(self, value: f64) -> Result<Decimal, E> {
        read_number(&format!("{value:e}"))
    }

    #[cfg(feature = "json")]
    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Decimal, A::Error> {
        json::read_map(map)
    }
}

/// `serde_json`'s raw values.
#[cfg(feature = "json")]
mod json {
    use super::*;
    use serde::de::{DeserializeSeed, Unexpected};
    use serde_json::value::RawValue;

    /// The name that asks `serde_json` for a `RawValue`. Other deserializers
    /// see an ordinary newtype.
    const RAW_VALUE: &str = "$serde_json::private::RawValue";
    /// What `serde_json` calls a number when its `arbitrary_precision`
    /// feature is on.
    const NUMBER: &str = "$serde_json::private::Number";

    pub(super) fn write<S: Serializer>(text: &str, serializer: S) -> Result<S::Ok, S::Error> {
        let number: &RawValue = serde_json::from_str(text).map_err(serde::ser::Error::custom)?;
        number.serialize(serializer)
    }

    pub(super) fn read<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Decimal, D::Error> {
        deserializer.deserialize_newtype_struct(RAW_VALUE, DecimalVisitor)
    }

    /// Reads the form raw values and arbitrary precision numbers come in: a
    /// map with one special key and the JSON text as its value.
    pub(super) fn read_map<'de, A: MapAccess<'de>>(mut map: A) -> Result<Decimal, A::Error> {
        match map.next_key_seed(Text(|key: &str| key == RAW_VALUE || key == NUMBER))? {
            Some(true) => map.next_value_seed(Text(read_text))?,
            _ => Err(de::Error::invalid_type(Unexpected::Map, &DecimalVisitor)),
        }
    }

    /// Reads the text of a JSON value.
    fn read_text<E: de::Error>(json: &str) -> Result<Decimal, E> {
        let unexpected = match json.as_bytes().first() {
            Some(b'"') => {
                return match json[1..].strip_suffix('"') {
                    Some(text) if !text.contains('\\') => read_number(text),
                    _ => read_number(&serde_json::from_str::<String>(json).map_err(E::custom)?),
                };
            }
            Some(b'n') => Unexpected::Unit,
            Some(b't') => Unexpected::Bool(true),
            Some(b'f') => Unexpected::Bool(false),
            Some(b'[') => Unexpected::Seq,
            Some(b'{') => Unexpected::Map,
            _ => return read_number(json),
        };
        Err(E::invalid_type(unexpected, &DecimalVisitor))
    }

    /// Passes a string to a function without copying it.
    struct Text<F>(F);

    impl<'de, T, F: FnOnce(&str) -> T> DeserializeSeed<'de> for Text<F> {
        type Value = T;

        fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<T, D::Error> {
            deserializer.deserialize_str(self)
        }
    }

    impl<T, F: FnOnce(&str) -> T> Visitor<'_> for Text<F> {
        type Value = T;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a string")
        }

        fn visit_str<E>(self, s: &str) -> Result<T, E> {
            Ok((self.0)(s))
        }
    }
}

/// Without `serde_json` a number would lose digits: fail instead.
#[cfg(not(feature = "json"))]
mod json {
    use super::*;

    const MESSAGE: &str = "turn on the `json` feature of rustnet (or rustnet-system) to use a System.Decimal in JSON";

    pub(super) fn write<S: Serializer>(_: &str, _: S) -> Result<S::Ok, S::Error> {
        Err(serde::ser::Error::custom(MESSAGE))
    }

    pub(super) fn read<'de, D: Deserializer<'de>>(_: D) -> Result<Decimal, D::Error> {
        Err(de::Error::custom(MESSAGE))
    }
}
