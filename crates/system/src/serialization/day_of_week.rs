//! `DayOfWeek` as `EnumConverter` treats an enum: a number in JSON, its
//! name everywhere else.

use super::{ENUM, conversion_error, is_json, is_json_key, is_text_json};
use crate::{DayOfWeek, Result};
use serde::de::{self, Deserialize, Deserializer, EnumAccess, VariantAccess, Visitor};
use serde::ser::{Serialize, Serializer};
use std::fmt;

const NAMES: &[&str] = &["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

/// Writes the number of the day in JSON (0 is Sunday), like
/// `System.Text.Json`, and its name as a dictionary key and in other formats.
///
/// Needs the `serde` feature.
impl Serialize for DayOfWeek {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let index = *self as u32;
        let (is_text_json, is_key) = (is_text_json::<S::Error>(), is_json_key::<S>());
        if is_text_json && !is_key {
            serializer.serialize_newtype_struct(ENUM, &index)
        } else if is_json::<S::Error>() && !is_key {
            serializer.serialize_u32(index)
        } else if serializer.is_human_readable() && !is_text_json {
            // As a key of a dictionary, only a variant gets the key policy.
            serializer.serialize_str(NAMES[index as usize])
        } else {
            serializer.serialize_unit_variant("DayOfWeek", index, NAMES[index as usize])
        }
    }
}

/// Reads the number or the name of a day, in any case. A text format with
/// enum values of its own, such as RON, has to hold a string.
///
/// Needs the `serde` feature.
impl<'de> Deserialize<'de> for DayOfWeek {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        if deserializer.is_human_readable() {
            deserializer.deserialize_any(DayVisitor)
        } else {
            deserializer.deserialize_enum("DayOfWeek", NAMES, DayVisitor)
        }
    }
}

struct DayVisitor;

impl<'de> Visitor<'de> for DayVisitor {
    type Value = DayOfWeek;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a System.DayOfWeek")
    }

    fn visit_u64<E: de::Error>(self, value: u64) -> Result<DayOfWeek, E> {
        match u32::try_from(value) {
            Ok(day @ 0..=6) => Ok(DayOfWeek::from_number(day)),
            _ => Err(conversion_error("DayOfWeek")),
        }
    }

    fn visit_i64<E: de::Error>(self, value: i64) -> Result<DayOfWeek, E> {
        self.visit_u64(u64::try_from(value).unwrap_or(u64::MAX))
    }

    fn visit_str<E: de::Error>(self, s: &str) -> Result<DayOfWeek, E> {
        let name = s.trim();
        if let Some(day) = NAMES.iter().position(|day| day.eq_ignore_ascii_case(name)) {
            return Ok(DayOfWeek::from_number(day as u32));
        }
        match name.parse() {
            Ok(day) => self.visit_u64(day),
            Err(_) => Err(conversion_error("DayOfWeek")),
        }
    }

    fn visit_enum<A: EnumAccess<'de>>(self, data: A) -> Result<DayOfWeek, A::Error> {
        let (day, variant) = data.variant_seed(self)?;
        variant.unit_variant()?;
        Ok(day)
    }
}

impl<'de> de::DeserializeSeed<'de> for DayVisitor {
    type Value = DayOfWeek;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<DayOfWeek, D::Error> {
        deserializer.deserialize_identifier(self)
    }
}
