//! Reads JSON with the options.

use crate::document::{Data, duplicate_message};
use crate::error::{Code, Error, Result, Segment};
use crate::naming::upper;
use crate::reader::{RawString, Reader};
use crate::{
    ELEMENT, JsonNumberHandling, JsonSerializerOptions, JsonUnmappedMemberHandling, NUMBER, SERDE_JSON_RAW_VALUE,
};
use rustnet_system::Convert;
use serde::Deserialize;
use serde::de::value::{BorrowedStrDeserializer, StrDeserializer};
use serde::de::{self, DeserializeSeed, IntoDeserializer, Visitor};
use std::any::type_name;
use std::borrow::Cow;
use std::collections::HashSet;
use std::rc::Rc;

type Fields = &'static [&'static str];

pub(crate) struct Deserializer<'de, 'o> {
    reader: Reader<'de>,
    options: &'o JsonSerializerOptions,
    /// The JSON names of the structs seen so far.
    names: Vec<(Fields, Rc<[String]>)>,
}

impl<'de, 'o> Deserializer<'de, 'o> {
    pub(crate) fn new(json: &'de str, options: &'o JsonSerializerOptions) -> Self {
        Self { reader: Reader::new(json, options), options, names: Vec::new() }
    }

    /// Goes on with `reader`.
    #[cfg(feature = "threading")]
    pub(crate) fn resume(reader: Reader<'de>, options: &'o JsonSerializerOptions) -> Self {
        Self { reader, options, names: Vec::new() }
    }

    #[cfg(feature = "threading")]
    pub(crate) fn reader(&mut self) -> &mut Reader<'de> {
        &mut self.reader
    }

    /// The error for a value that is not the array of elements `T` it should
    /// be.
    #[cfg(feature = "threading")]
    pub(crate) fn not_an_array<T>(&mut self) -> Error {
        self.mismatch(shown_name::<Vec<T>>())
    }

    /// Reads the whole text as one value.
    pub(crate) fn read_document<T: Deserialize<'de>>(&mut self) -> Result<T> {
        let value = T::deserialize(&mut *self).and_then(|value| self.reader.end_of_document().map(|()| value));
        value.map_err(|error| error.or_at(self.reader.position()))
    }

    /// The names a naming policy gives `fields`.
    fn names(&mut self, fields: Fields) -> Option<Rc<[String]>> {
        let policy = self.options.property_naming_policy.as_ref()?;
        if let Some((_, names)) = self.names.iter().find(|(known, _)| std::ptr::eq(*known, fields)) {
            return Some(Rc::clone(names));
        }
        let names: Rc<[String]> = fields
            .iter()
            .map(|field| {
                let mut name = String::new();
                policy.append_member_name(field, &mut name);
                name
            })
            .collect();
        self.names.push((fields, Rc::clone(&names)));
        Some(names)
    }

    /// The error for a value of the wrong type. It is read, as in .NET,
    /// because it may not even be valid.
    #[cold]
    fn mismatch(&mut self, name: impl Into<Cow<'static, str>>) -> Error {
        let result = self.reader.value_start().and_then(|start| match start {
            b'"' => self.reader.string().map(drop),
            b'-' | b'0'..=b'9' => self.reader.number().map(drop),
            b't' => self.reader.literal("true"),
            b'f' => self.reader.literal("false"),
            b'n' => self.reader.literal("null"),
            b'[' => self.reader.begin("array"),
            b'{' => self.reader.begin("object"),
            other => Err(self.reader.invalid_start(other)),
        });
        result.err().unwrap_or_else(|| self.conversion(name))
    }

    /// The error for a value that has just been read.
    #[cold]
    fn conversion(&self, name: impl Into<Cow<'static, str>>) -> Error {
        Error::at(Code::Conversion(name.into()), self.reader.position())
    }

    fn decode(&self, string: &RawString<'de>) -> Result<Cow<'de, str>> {
        string.decode().ok_or_else(|| self.conversion("System.String"))
    }

    /// Reads a string, or fails with `name` as the wanted type.
    #[inline]
    fn string(&mut self, name: &'static str) -> Result<Cow<'de, str>> {
        if self.reader.value_start()? != b'"' {
            return Err(self.mismatch(name));
        }
        let string = self.reader.string()?;
        self.decode(&string)
    }

    fn allows(&self, handling: JsonNumberHandling) -> bool {
        self.options.number_handling.intersects(handling)
    }

    fn integer<T: std::str::FromStr>(&mut self, name: &'static str) -> Result<T> {
        let value = match self.reader.value_start()? {
            b'-' | b'0'..=b'9' => {
                let number = self.reader.number()?;
                if number.is_integer { number.text.parse().ok() } else { None }
            }
            b'"' if self.allows(JsonNumberHandling::ALLOW_READING_FROM_STRING) => self.string(name)?.parse().ok(),
            _ => return Err(self.mismatch(name)),
        };
        value.ok_or_else(|| self.conversion(name))
    }

    fn float<T: std::str::FromStr + Copy + Into<f64>>(&mut self, name: &'static str) -> Result<T> {
        const NAMED: JsonNumberHandling = JsonNumberHandling::ALLOW_NAMED_FLOATING_POINT_LITERALS;
        let value = match self.reader.value_start()? {
            b'-' | b'0'..=b'9' => self.reader.number()?.text.parse().ok(),
            b'"' if self.allows(JsonNumberHandling::ALLOW_READING_FROM_STRING) || self.allows(NAMED) => {
                let text = self.string(name)?;
                match &*text {
                    "NaN" | "Infinity" | "-Infinity" => text.parse().ok(),
                    _ if self.allows(JsonNumberHandling::ALLOW_READING_FROM_STRING) => parse_float(&text),
                    _ => None,
                }
            }
            _ => return Err(self.mismatch(name)),
        };
        value.ok_or_else(|| self.conversion(name))
    }

    fn array<V: Visitor<'de>>(&mut self, visitor: V) -> Result<V::Value> {
        if self.reader.value_start()? != b'[' {
            return Err(self.mismatch(shown_name::<V::Value>()));
        }
        self.reader.begin("array")?;
        let mut elements = Elements { deserializer: self, index: 0, is_done: false };
        let value = visitor.visit_seq(&mut elements)?;
        // A tuple stops after its last element.
        let Elements { index, is_done, .. } = elements;
        if !is_done && self.reader.next_element(index == 0)? {
            return Err(self.mismatch(shown_name::<V::Value>()));
        }
        Ok(value)
    }

    fn dictionary<V: Visitor<'de>>(&mut self, visitor: V) -> Result<V::Value> {
        self.object(visitor, None)
    }

    fn structure<V: Visitor<'de>>(&mut self, fields: Fields, visitor: V) -> Result<V::Value> {
        self.object(visitor, Some(fields)).map_err(|error| error.in_type(type_name::<V::Value>()))
    }

    fn object<V: Visitor<'de>>(&mut self, visitor: V, fields: Option<Fields>) -> Result<V::Value> {
        if self.reader.value_start()? != b'{' {
            return Err(self.mismatch(shown_name::<V::Value>()));
        }
        self.reader.begin("object")?;
        let fields = fields.map(|fields| Members { names: self.names(fields), fields, next: 0 });
        let keys = (fields.is_none() && !self.options.allow_duplicate_properties).then(HashSet::new);
        let mut properties =
            Properties { deserializer: self, fields, keys, name: None, is_first: true, is_done: false };
        let value = visitor.visit_map(&mut properties)?;
        if !properties.is_done && properties.deserializer.reader.next_property(properties.is_first)? {
            return Err(self.mismatch(shown_name::<V::Value>()));
        }
        Ok(value)
    }

    /// Hands the text of the next value to `visitor`, as `serde_json` does
    /// it for its `RawValue`.
    fn raw_value<V: Visitor<'de>>(&mut self, visitor: V) -> Result<V::Value> {
        let text = self.reader.skip_value()?;
        visitor.visit_map(RawValue { text: Some(self.reader.clean(text)) })
    }

    /// Hands the text of the next value to a `JsonElement`.
    fn element<V: Visitor<'de>>(&mut self, visitor: V) -> Result<V::Value> {
        let json = self.reader.skip_value()?;
        if !self.options.allow_duplicate_properties {
            let data = Data::parse_valid(json.to_owned()).map_err(de::Error::custom)?;
            if let Some(name) = data.duplicate() {
                return Err(de::Error::custom(duplicate_message(&name)));
            }
        }
        visitor.visit_borrowed_str(json)
    }

    /// Reads the text of a number for a `Decimal`.
    fn number_text<V: Visitor<'de>>(&mut self, visitor: V) -> Result<V::Value> {
        const NAME: &str = "System.Decimal";
        match self.reader.value_start()? {
            b'-' | b'0'..=b'9' => {
                let number = self.reader.number()?;
                visitor.visit_borrowed_str(number.text)
            }
            b'"' if self.allows(JsonNumberHandling::ALLOW_READING_FROM_STRING) => {
                visitor.visit_str(&self.string(NAME)?)
            }
            _ => Err(self.mismatch(NAME)),
        }
    }
}

/// The name of a type in a message: the one of .NET for strings and the
/// value types of `rustnet-system`.
#[cold]
fn shown_name<T>() -> Cow<'static, str> {
    let name = type_name::<T>();
    if matches!(name, "alloc::string::String" | "&str") {
        return "System.String".into();
    }
    match name.strip_prefix("rustnet_system::").and_then(|path| path.rsplit("::").next()) {
        Some(name) if !name.contains('>') => format!("System.{name}").into(),
        _ => name.into(),
    }
}

/// `Utf8Parser` for a float in quotes: only finite values, without the names
/// Rust's parser knows.
fn parse_float<T: std::str::FromStr + Copy + Into<f64>>(text: &str) -> Option<T> {
    if !text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'+' | b'-' | b'.' | b'e' | b'E')) {
        return None;
    }
    text.parse().ok().filter(|value: &T| (*value).into().is_finite())
}

fn visit_text<'de, V: Visitor<'de>>(visitor: V, text: Cow<'de, str>) -> Result<V::Value> {
    match text {
        Cow::Borrowed(text) => visitor.visit_borrowed_str(text),
        Cow::Owned(text) => visitor.visit_string(text),
    }
}

/// `String.Equals(a, b, StringComparison.OrdinalIgnoreCase)`
fn equals_ignore_case(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b) || (!(a.is_ascii() && b.is_ascii()) && a.chars().map(upper).eq(b.chars().map(upper)))
}

/// The variant that `name` means, in any case.
fn find_variant(variants: Fields, name: &str) -> Option<&'static str> {
    let exact = variants.iter().find(|variant| **variant == name);
    exact.or_else(|| variants.iter().find(|variant| equals_ignore_case(variant, name))).copied()
}

macro_rules! numbers {
    ($($method:ident => $read:ident, $visit:ident, $name:literal;)*) => {$(
        #[inline]
        fn $method<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
            let value = self.$read(concat!("System.", $name))?;
            visitor.$visit(value)
        }
    )*};
}

impl<'de> de::Deserializer<'de> for &mut Deserializer<'de, '_> {
    type Error = Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        match self.reader.value_start()? {
            b'"' => {
                let string = self.reader.string()?;
                visit_text(visitor, self.decode(&string)?)
            }
            b'-' | b'0'..=b'9' => {
                let number = self.reader.number()?;
                // -0 is only a float.
                if number.is_integer && number.text != "-0" {
                    if let Ok(value) = number.text.parse() {
                        return visitor.visit_u64(value);
                    }
                    if let Ok(value) = number.text.parse() {
                        return visitor.visit_i64(value);
                    }
                }
                match number.text.parse() {
                    Ok(value) => visitor.visit_f64(value),
                    Err(_) => Err(self.conversion("System.Double")),
                }
            }
            b't' => {
                self.reader.literal("true")?;
                visitor.visit_bool(true)
            }
            b'f' => {
                self.reader.literal("false")?;
                visitor.visit_bool(false)
            }
            b'n' => {
                self.reader.literal("null")?;
                visitor.visit_unit()
            }
            b'[' => self.array(visitor),
            b'{' => self.dictionary(visitor),
            other => Err(self.reader.invalid_start(other)),
        }
    }

    numbers! {
        deserialize_i8 => integer, visit_i8, "SByte";
        deserialize_i16 => integer, visit_i16, "Int16";
        deserialize_i32 => integer, visit_i32, "Int32";
        deserialize_i64 => integer, visit_i64, "Int64";
        deserialize_i128 => integer, visit_i128, "Int128";
        deserialize_u8 => integer, visit_u8, "Byte";
        deserialize_u16 => integer, visit_u16, "UInt16";
        deserialize_u32 => integer, visit_u32, "UInt32";
        deserialize_u64 => integer, visit_u64, "UInt64";
        deserialize_u128 => integer, visit_u128, "UInt128";
        deserialize_f32 => float, visit_f32, "Single";
        deserialize_f64 => float, visit_f64, "Double";
    }

    fn deserialize_bool<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        match self.reader.value_start()? {
            b't' => {
                self.reader.literal("true")?;
                visitor.visit_bool(true)
            }
            b'f' => {
                self.reader.literal("false")?;
                visitor.visit_bool(false)
            }
            _ => Err(self.mismatch("System.Boolean")),
        }
    }

    fn deserialize_char<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        const NAME: &str = "System.Char";
        let text = self.string(NAME)?;
        let mut chars = text.chars();
        match (chars.next(), chars.next()) {
            (Some(c), None) => visitor.visit_char(c),
            _ => Err(self.conversion(NAME)),
        }
    }

    fn deserialize_str<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        if self.reader.value_start()? == b'"' {
            let string = self.reader.string()?;
            return visit_text(visitor, self.decode(&string)?);
        }
        Err(self.mismatch(shown_name::<V::Value>()))
    }

    fn deserialize_string<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        self.deserialize_str(visitor)
    }

    /// Base64, like a `byte[]`, or an array of numbers.
    fn deserialize_bytes<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        const NAME: &str = "System.Byte[]";
        match self.reader.value_start()? {
            b'"' => {
                let text = self.string(NAME)?;
                match Convert::try_from_base64_string(&text) {
                    Some(bytes) => visitor.visit_byte_buf(bytes),
                    None => Err(self.conversion(NAME)),
                }
            }
            b'[' => self.array(visitor),
            _ => Err(self.mismatch(NAME)),
        }
    }

    fn deserialize_byte_buf<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        self.deserialize_bytes(visitor)
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        if self.reader.value_start()? == b'n' {
            self.reader.literal("null")?;
            return visitor.visit_none();
        }
        visitor.visit_some(self)
    }

    fn deserialize_unit<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        if self.reader.value_start()? != b'n' {
            return Err(self.mismatch(shown_name::<V::Value>()));
        }
        self.reader.literal("null")?;
        visitor.visit_unit()
    }

    fn deserialize_unit_struct<V: Visitor<'de>>(self, _: &'static str, visitor: V) -> Result<V::Value> {
        self.deserialize_unit(visitor)
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(self, name: &'static str, visitor: V) -> Result<V::Value> {
        match name {
            NUMBER => self.number_text(visitor),
            ELEMENT => self.element(visitor),
            SERDE_JSON_RAW_VALUE => self.raw_value(visitor),
            _ => visitor.visit_newtype_struct(self),
        }
    }

    fn deserialize_seq<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        self.array(visitor)
    }

    fn deserialize_tuple<V: Visitor<'de>>(self, _: usize, visitor: V) -> Result<V::Value> {
        self.array(visitor)
    }

    fn deserialize_tuple_struct<V: Visitor<'de>>(self, _: &'static str, _: usize, visitor: V) -> Result<V::Value> {
        self.array(visitor)
    }

    fn deserialize_map<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        self.dictionary(visitor)
    }

    fn deserialize_struct<V: Visitor<'de>>(self, _: &'static str, fields: Fields, visitor: V) -> Result<V::Value> {
        self.structure(fields, visitor)
    }

    fn deserialize_enum<V: Visitor<'de>>(self, _: &'static str, variants: Fields, visitor: V) -> Result<V::Value> {
        match self.reader.value_start()? {
            b'"' => {
                let string = self.reader.string()?;
                let name = self.decode(&string)?;
                visitor.visit_enum(Variant { deserializer: self, variants, name, has_value: false })
            }
            b'{' => {
                self.reader.begin("object")?;
                if !self.reader.next_property(true)? {
                    return Err(self.conversion(shown_name::<V::Value>()));
                }
                let name = self.reader.string()?;
                let name = self.decode(&name)?;
                self.reader.colon()?;
                let segment = name.clone();
                let variant = Variant { deserializer: self, variants, name, has_value: true };
                let value =
                    visitor.visit_enum(variant).map_err(|e| e.inside(Segment::Property(segment.into_owned())))?;
                if self.reader.next_property(false)? {
                    return Err(self.mismatch(shown_name::<V::Value>()));
                }
                Ok(value)
            }
            _ => Err(self.mismatch(shown_name::<V::Value>())),
        }
    }

    fn deserialize_identifier<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        self.deserialize_str(visitor)
    }

    fn deserialize_ignored_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        self.reader.skip_value()?;
        visitor.visit_unit()
    }
}

/// The elements of an array.
struct Elements<'a, 'de, 'o> {
    deserializer: &'a mut Deserializer<'de, 'o>,
    index: usize,
    is_done: bool,
}

impl<'de> de::SeqAccess<'de> for &mut Elements<'_, 'de, '_> {
    type Error = Error;

    fn next_element_seed<T: DeserializeSeed<'de>>(&mut self, seed: T) -> Result<Option<T::Value>> {
        if self.is_done {
            return Ok(None);
        }
        let result = match self.deserializer.reader.next_element(self.index == 0) {
            Ok(true) => seed.deserialize(&mut *self.deserializer).map(Some),
            Ok(false) => {
                self.is_done = true;
                return Ok(None);
            }
            Err(error) => Err(error),
        };
        if let Err(error) = result {
            return Err(error.or_at(self.deserializer.reader.position()).inside(Segment::Index(self.index)));
        }
        self.index += 1;
        result
    }
}

/// The fields of a struct.
struct Members {
    fields: Fields,
    /// Their JSON names, if there is a naming policy.
    names: Option<Rc<[String]>>,
    /// The field that probably comes next.
    next: usize,
}

impl Members {
    fn json_name(&self, index: usize) -> &str {
        match &self.names {
            Some(names) => &names[index],
            None => self.fields[index],
        }
    }

    /// The field that a property of this name is for.
    #[inline]
    fn find(&mut self, name: &str, ignore_case: bool) -> Option<&'static str> {
        let count = self.fields.len();
        let index = if self.next < count && self.json_name(self.next) == name {
            self.next
        } else {
            (0..count)
                .find(|&i| self.json_name(i) == name)
                .or_else(|| (0..count).find(|&i| ignore_case && equals_ignore_case(self.json_name(i), name)))
                // The name serde has: maybe the alias of a field.
                .or_else(|| (0..count).find(|&i| self.names.is_some() && self.fields[i] == name))?
        };
        self.next = index + 1;
        Some(self.fields[index])
    }
}

/// The properties of an object.
struct Properties<'a, 'de, 'o> {
    deserializer: &'a mut Deserializer<'de, 'o>,
    /// `None` for a dictionary.
    fields: Option<Members>,
    /// The keys so far, if none may come twice.
    keys: Option<HashSet<Cow<'de, str>>>,
    /// The last property whose name has been read, for the path of an error.
    name: Option<RawString<'de>>,
    is_first: bool,
    is_done: bool,
}

impl Properties<'_, '_, '_> {
    /// Adds where the error happened: at the last name that was read.
    #[cold]
    fn locate(&self, error: Error) -> Error {
        let error = error.or_at(self.deserializer.reader.position());
        match self.name.as_ref().and_then(RawString::decode) {
            Some(name) => error.inside(Segment::Property(name.into_owned())),
            None => error,
        }
    }
}

impl<'de> Properties<'_, 'de, '_> {
    fn key<K: DeserializeSeed<'de>>(&mut self, seed: K, key: Cow<'de, str>) -> Result<K::Value> {
        let options = self.deserializer.options;
        let Some(fields) = &mut self.fields else {
            if let Some(keys) = &mut self.keys {
                if !keys.insert(key.clone()) {
                    return Err(Error::new(Code::DuplicateKey));
                }
            }
            return seed.deserialize(Key { text: key });
        };
        let is_strict = options.unmapped_member_handling == JsonUnmappedMemberHandling::Disallow;
        let ignore_case = options.property_name_case_insensitive;
        if fields.names.is_none() && !ignore_case && !is_strict {
            // The type knows its own names.
            return seed.deserialize(StrDeserializer::new(&key));
        }
        if let Some(field) = fields.find(&key, ignore_case) {
            return seed.deserialize(BorrowedStrDeserializer::new(field));
        }
        if is_strict {
            return Err(Error::new(Code::UnknownProperty(key.into_owned())));
        }
        // The type decides, and usually skips the value.
        seed.deserialize(StrDeserializer::new(&key))
    }
}

impl<'de> de::MapAccess<'de> for &mut Properties<'_, 'de, '_> {
    type Error = Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(&mut self, seed: K) -> Result<Option<K::Value>> {
        if self.is_done {
            return Ok(None);
        }
        // An error here is shown at the property before.
        if !self.deserializer.reader.next_property(self.is_first).map_err(|error| self.locate(error))? {
            self.is_done = true;
            return Ok(None);
        }
        self.name = None;
        self.is_first = false;
        let name = self.deserializer.reader.string()?;
        let key = self.deserializer.decode(&name)?;
        self.deserializer.reader.colon()?;
        let position = self.deserializer.reader.position();
        let is_struct = self.fields.is_some();
        self.key(seed, key)
            .map(Some)
            .map_err(|error| {
                let error = error.or_at(position);
                // The struct reports what is wrong with its properties itself.
                match name.decode() {
                    Some(name) if !is_struct => error.inside(Segment::Property(name.into_owned())),
                    _ => error,
                }
            })
            .inspect(|_| self.name = Some(name))
    }

    #[inline]
    fn next_value_seed<T: DeserializeSeed<'de>>(&mut self, seed: T) -> Result<T::Value> {
        seed.deserialize(&mut *self.deserializer).map_err(|error| self.locate(error))
    }
}

/// The key of a dictionary: a string that may stand for something else.
struct Key<'de> {
    text: Cow<'de, str>,
}

impl Key<'_> {
    fn parse<T: std::str::FromStr>(&self, name: &'static str) -> Result<T> {
        self.text.parse().map_err(|_| Error::new(Code::Conversion(name.into())))
    }

    fn float<T: std::str::FromStr + Copy + Into<f64>>(&self, name: &'static str) -> Result<T> {
        parse_float(&self.text).ok_or_else(|| Error::new(Code::Conversion(name.into())))
    }
}

macro_rules! number_keys {
    ($($method:ident => $read:ident, $visit:ident, $name:literal;)*) => {$(
        fn $method<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
            visitor.$visit(self.$read(concat!("System.", $name))?)
        }
    )*};
}

impl<'de> de::Deserializer<'de> for Key<'de> {
    type Error = Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visit_text(visitor, self.text)
    }

    number_keys! {
        deserialize_i8 => parse, visit_i8, "SByte";
        deserialize_i16 => parse, visit_i16, "Int16";
        deserialize_i32 => parse, visit_i32, "Int32";
        deserialize_i64 => parse, visit_i64, "Int64";
        deserialize_i128 => parse, visit_i128, "Int128";
        deserialize_u8 => parse, visit_u8, "Byte";
        deserialize_u16 => parse, visit_u16, "UInt16";
        deserialize_u32 => parse, visit_u32, "UInt32";
        deserialize_u64 => parse, visit_u64, "UInt64";
        deserialize_u128 => parse, visit_u128, "UInt128";
        deserialize_f32 => float, visit_f32, "Single";
        deserialize_f64 => float, visit_f64, "Double";
    }

    fn deserialize_bool<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        if self.text.eq_ignore_ascii_case("true") {
            visitor.visit_bool(true)
        } else if self.text.eq_ignore_ascii_case("false") {
            visitor.visit_bool(false)
        } else {
            Err(Error::new(Code::Conversion("System.Boolean".into())))
        }
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_some(self)
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(self, name: &'static str, visitor: V) -> Result<V::Value> {
        if name == NUMBER { self.deserialize_any(visitor) } else { visitor.visit_newtype_struct(self) }
    }

    fn deserialize_enum<V: Visitor<'de>>(self, _: &'static str, variants: Fields, visitor: V) -> Result<V::Value> {
        match find_variant(variants, &self.text) {
            Some(name) => visitor.visit_enum(name.into_deserializer()),
            None => visitor.visit_enum(self.text.into_deserializer()),
        }
    }

    serde::forward_to_deserialize_any! {
        char str string bytes byte_buf unit unit_struct seq tuple tuple_struct map struct identifier ignored_any
    }
}

/// A variant of an enum: its name, or an object with its name and value.
struct Variant<'a, 'de, 'o> {
    deserializer: &'a mut Deserializer<'de, 'o>,
    variants: Fields,
    name: Cow<'de, str>,
    has_value: bool,
}

impl<'de> de::EnumAccess<'de> for Variant<'_, 'de, '_> {
    type Error = Error;
    type Variant = Self;

    fn variant_seed<V: DeserializeSeed<'de>>(self, seed: V) -> Result<(V::Value, Self)> {
        let name = find_variant(self.variants, &self.name).unwrap_or(&self.name);
        Ok((seed.deserialize(StrDeserializer::new(name))?, self))
    }
}

impl<'de> Variant<'_, 'de, '_> {
    /// Checks that there is a value.
    fn value<T>(self) -> Result<Self> {
        if self.has_value { Ok(self) } else { Err(self.deserializer.conversion(shown_name::<T>())) }
    }
}

impl<'de> de::VariantAccess<'de> for Variant<'_, 'de, '_> {
    type Error = Error;

    fn unit_variant(self) -> Result<()> {
        if self.has_value { <()>::deserialize(self.deserializer) } else { Ok(()) }
    }

    fn newtype_variant_seed<T: DeserializeSeed<'de>>(self, seed: T) -> Result<T::Value> {
        seed.deserialize(self.value::<T::Value>()?.deserializer)
    }

    fn tuple_variant<V: Visitor<'de>>(self, _: usize, visitor: V) -> Result<V::Value> {
        self.value::<V::Value>()?.deserializer.array(visitor)
    }

    fn struct_variant<V: Visitor<'de>>(self, fields: Fields, visitor: V) -> Result<V::Value> {
        self.value::<V::Value>()?.deserializer.structure(fields, visitor)
    }
}

/// What `serde_json::value::RawValue` expects: a map with its name as the
/// key and the JSON text as the value.
struct RawValue<'de> {
    text: Option<Cow<'de, str>>,
}

impl<'de> de::MapAccess<'de> for RawValue<'de> {
    type Error = Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(&mut self, seed: K) -> Result<Option<K::Value>> {
        if self.text.is_none() {
            return Ok(None);
        }
        seed.deserialize(BorrowedStrDeserializer::new(SERDE_JSON_RAW_VALUE)).map(Some)
    }

    fn next_value_seed<T: DeserializeSeed<'de>>(&mut self, seed: T) -> Result<T::Value> {
        match self.text.take().unwrap_or_default() {
            Cow::Borrowed(text) => seed.deserialize(BorrowedStrDeserializer::new(text)),
            Cow::Owned(text) => seed.deserialize(text.into_deserializer()),
        }
    }
}
