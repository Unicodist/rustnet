//! `serde` for `JsonElement` and `JsonDocument`.
//!
//! `JsonSerializer` hands over the text of a value and knows an element when
//! it writes one: numbers keep their digits, and the options that change
//! names, numbers or what is left out don't apply. Every other format works
//! too, as far as its values have a JSON form.

use crate::document::Data;
use crate::error::Error;
use crate::number::{Float, append_float};
use crate::{ELEMENT, JavaScriptEncoder, JsonDocument, JsonElement, JsonTokenType, RAW, UNDEFINED};
use rustnet_system::Convert;
use serde::de::{self, Deserialize, DeserializeSeed, Deserializer, MapAccess, SeqAccess, Visitor};
use serde::ser::{Error as _, Serialize, SerializeMap, SerializeSeq, Serializer};
use std::any::type_name;
use std::fmt;
use std::sync::Arc;

/// Whether `E` is the error of `JsonSerializer`. serde passes it on where it
/// has a copy of the values in memory.
fn is_own<E>() -> bool {
    type_name::<E>() == type_name::<Error>()
}

impl Serialize for JsonElement {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let Some((data, index)) = self.parts() else {
            if is_own::<S::Error>() {
                return serializer.serialize_newtype_struct(UNDEFINED, &());
            }
            return Err(S::Error::custom("a JsonElement without a value can't be written"));
        };
        let value = Value { data, index };
        if is_own::<S::Error>() {
            return serializer.serialize_newtype_struct(ELEMENT, &value);
        }
        value.serialize(serializer)
    }
}

impl Serialize for JsonDocument {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.root_element().serialize(serializer)
    }
}

/// A value in a document.
struct Value<'a> {
    data: &'a Data,
    index: usize,
}

impl Serialize for Value<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let Self { data, index } = *self;
        let row = data.row(index);
        match row.token_type() {
            JsonTokenType::StartArray => {
                let mut array = serializer.serialize_seq(Some(row.length()))?;
                for index in data.children(index) {
                    array.serialize_element(&Value { data, index })?;
                }
                array.end()
            }
            JsonTokenType::StartObject => {
                let mut object = serializer.serialize_map(Some(row.length()))?;
                for index in data.children(index) {
                    let name = data.string(data.row(index - 1)).map_err(S::Error::custom)?;
                    object.serialize_entry(&*name, &Value { data, index })?;
                }
                object.end()
            }
            JsonTokenType::String => serializer.serialize_str(&data.string(row).map_err(S::Error::custom)?),
            JsonTokenType::Number => serialize_number(data.text(row), serializer),
            JsonTokenType::True => serializer.serialize_bool(true),
            JsonTokenType::False => serializer.serialize_bool(false),
            _ => serializer.serialize_unit(),
        }
    }
}

fn serialize_number<S: Serializer>(number: &str, serializer: S) -> Result<S::Ok, S::Error> {
    if is_own::<S::Error>() {
        return serializer.serialize_newtype_struct(RAW, number);
    }
    // -0 is only a float.
    if number != "-0" {
        if let Ok(value) = number.parse() {
            return serializer.serialize_u64(value);
        }
        if let Ok(value) = number.parse() {
            return serializer.serialize_i64(value);
        }
    }
    match number.parse::<f64>() {
        Ok(value) if value.is_finite() => serializer.serialize_f64(value),
        _ => Err(S::Error::custom("the JSON number is too large")),
    }
}

impl<'de> Deserialize<'de> for JsonElement {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        if is_own::<D::Error>() {
            return deserializer.deserialize_newtype_struct(ELEMENT, TextVisitor);
        }
        from_values(deserializer)
    }
}

impl<'de> Deserialize<'de> for JsonDocument {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        <JsonElement as Deserialize>::deserialize(deserializer).map(Self::from_element)
    }
}

fn from_text<E: de::Error>(json: String) -> Result<JsonElement, E> {
    Data::parse_valid(json).map(|data| JsonElement::new(Arc::new(data), 0)).map_err(E::custom)
}

fn from_values<'de, D: Deserializer<'de>>(deserializer: D) -> Result<JsonElement, D::Error> {
    let mut json = String::new();
    deserializer.deserialize_any(Builder { json: &mut json })?;
    from_text(json)
}

/// Gets the text of a value from `JsonSerializer`, or the values serde has in
/// memory.
struct TextVisitor;

impl<'de> Visitor<'de> for TextVisitor {
    type Value = JsonElement;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON value")
    }

    fn visit_str<E: de::Error>(self, json: &str) -> Result<JsonElement, E> {
        from_text(json.to_owned())
    }

    fn visit_newtype_struct<D: Deserializer<'de>>(self, deserializer: D) -> Result<JsonElement, D::Error> {
        from_values(deserializer)
    }
}

/// Writes the values of any format as JSON.
struct Builder<'a> {
    json: &'a mut String,
}

impl Builder<'_> {
    fn string(self, text: &str) {
        self.json.push('"');
        JavaScriptEncoder::UNSAFE_RELAXED_JSON_ESCAPING.append(text, self.json);
        self.json.push('"');
    }
}

impl<'de> DeserializeSeed<'de> for Builder<'_> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_any(self)
    }
}

macro_rules! integers {
    ($($method:ident: $t:ty,)*) => {$(
        fn $method<E: de::Error>(self, value: $t) -> Result<(), E> {
            self.json.push_str(itoa::Buffer::new().format(value));
            Ok(())
        }
    )*};
}

impl<'de> Visitor<'de> for Builder<'_> {
    type Value = ();

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a value with a JSON form")
    }

    integers! {
        visit_i64: i64,
        visit_i128: i128,
        visit_u64: u64,
        visit_u128: u128,
    }

    fn visit_f64<E: de::Error>(self, value: f64) -> Result<(), E> {
        if !Float::is_finite(value) {
            return Err(E::custom("a float that is NaN or infinite has no JSON form"));
        }
        append_float(value, self.json);
        Ok(())
    }

    fn visit_bool<E: de::Error>(self, value: bool) -> Result<(), E> {
        self.json.push_str(if value { "true" } else { "false" });
        Ok(())
    }

    fn visit_str<E: de::Error>(self, value: &str) -> Result<(), E> {
        self.string(value);
        Ok(())
    }

    fn visit_bytes<E: de::Error>(self, value: &[u8]) -> Result<(), E> {
        self.string(&Convert::to_base64_string(value));
        Ok(())
    }

    fn visit_unit<E: de::Error>(self) -> Result<(), E> {
        self.json.push_str("null");
        Ok(())
    }

    fn visit_none<E: de::Error>(self) -> Result<(), E> {
        self.visit_unit()
    }

    fn visit_some<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_any(self)
    }

    fn visit_newtype_struct<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_any(self)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut elements: A) -> Result<(), A::Error> {
        self.json.push('[');
        let start = self.json.len();
        loop {
            let end = self.json.len();
            if end > start {
                self.json.push(',');
            }
            if elements.next_element_seed(Builder { json: self.json })?.is_none() {
                self.json.truncate(end);
                self.json.push(']');
                return Ok(());
            }
        }
    }

    fn visit_map<A: MapAccess<'de>>(self, mut entries: A) -> Result<(), A::Error> {
        self.json.push('{');
        let start = self.json.len();
        loop {
            let end = self.json.len();
            if end > start {
                self.json.push(',');
            }
            let name = self.json.len();
            if entries.next_key_seed(Builder { json: self.json })?.is_none() {
                self.json.truncate(end);
                self.json.push('}');
                return Ok(());
            }
            match self.json.as_bytes()[name] {
                b'"' => {}
                b'[' | b'{' => return Err(de::Error::custom("the key of a JSON object has to be a string")),
                _ => {
                    self.json.insert(name, '"');
                    self.json.push('"');
                }
            }
            self.json.push(':');
            entries.next_value_seed(Builder { json: self.json })?;
        }
    }
}
