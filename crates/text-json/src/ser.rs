//! Writes JSON with the options.

use crate::error::{Code, Error, Result};
use crate::number::{Float, append_float};
use crate::{
    JavaScriptEncoder, JsonIgnoreCondition, JsonNamingPolicy, JsonNumberHandling, JsonSerializerOptions, NUMBER,
    SERDE_JSON_NUMBER, SERDE_JSON_RAW_VALUE,
};
use rustnet_system::Convert;
use serde::ser::{self, Impossible, Serialize};
use std::any::type_name;

/// What was written last, for `default_ignore_condition`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Last {
    Null,
    /// Zero or `false`.
    Default,
    Other,
}

/// How the next string is written.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Text {
    String,
    /// It is the text of a JSON number.
    Number,
    /// It is JSON.
    Raw,
}

pub(crate) struct Serializer<'o> {
    out: String,
    options: &'o JsonSerializerOptions,
    depth: usize,
    max_depth: usize,
    last: Last,
    text: Text,
    names: NameCache,
}

/// Property names after the naming policy, quoted and escaped. Conversion
/// takes much longer than writing the name, and lists repeat it.
struct NameCache {
    text: String,
    /// The name of a field and where it is in `text`, by its address.
    slots: Vec<(&'static str, usize, usize)>,
}

impl NameCache {
    const SLOTS: usize = 64;
    /// Names that share a slot replace each other, and `text` grows.
    const MAX_TEXT: usize = 16 * 1024;

    fn get(&mut self, name: &'static str, policy: &JsonNamingPolicy, encoder: JavaScriptEncoder) -> &str {
        if self.slots.is_empty() || self.text.len() > Self::MAX_TEXT {
            self.text.clear();
            self.slots.clear();
            self.slots.resize(Self::SLOTS, ("", 0, 0));
        }
        // Names are often next to each other in memory.
        let slot = &mut self.slots[(name.as_ptr() as usize ^ name.len() << 3) % Self::SLOTS];
        if !std::ptr::eq(slot.0, name) || name.is_empty() {
            let mut converted = String::new();
            policy.append_member_name(name, &mut converted);
            let start = self.text.len();
            self.text.push('"');
            encoder.append(&converted, &mut self.text);
            self.text.push('"');
            *slot = (name, start, self.text.len());
        }
        &self.text[slot.1..slot.2]
    }
}

impl<'o> Serializer<'o> {
    pub(crate) fn new(options: &'o JsonSerializerOptions) -> Self {
        Self {
            out: String::with_capacity(128),
            options,
            depth: 0,
            max_depth: options.effective_max_depth(),
            last: Last::Other,
            text: Text::String,
            names: NameCache { text: String::new(), slots: Vec::new() },
        }
    }

    pub(crate) fn into_json(self) -> String {
        self.out
    }

    #[inline]
    fn encoder(&self) -> JavaScriptEncoder {
        self.options.encoder
    }

    fn string(&mut self, value: &str) {
        self.out.push('"');
        self.encoder().append(value, &mut self.out);
        self.out.push('"');
    }

    fn plain(&mut self, json: &str, last: Last) {
        self.out.push_str(json);
        self.last = last;
    }

    /// Writes a number with `write`.
    #[inline]
    fn number(&mut self, is_zero: bool, write: impl FnOnce(&mut String)) {
        let quoted = self.options.number_handling.intersects(JsonNumberHandling::WRITE_AS_STRING);
        if quoted {
            self.out.push('"');
        }
        write(&mut self.out);
        if quoted {
            self.out.push('"');
        }
        self.last = if is_zero { Last::Default } else { Last::Other };
    }

    fn float<F: Float>(&mut self, value: F) -> Result<()> {
        if value.is_finite() {
            self.number(value == F::default(), |out| append_float(value, out));
            return Ok(());
        }
        let named = JsonNumberHandling::WRITE_AS_STRING | JsonNumberHandling::ALLOW_NAMED_FLOATING_POINT_LITERALS;
        if !self.options.number_handling.intersects(named) {
            return Err(Error::new(Code::NonFiniteFloat));
        }
        self.string(value.name());
        self.last = Last::Other;
        Ok(())
    }

    fn begin(&mut self, bracket: char) -> Result<()> {
        if self.depth == self.max_depth {
            return Err(Error::new(Code::WriteDepth));
        }
        self.depth += 1;
        self.out.push(bracket);
        Ok(())
    }

    fn end(&mut self, is_empty: bool, bracket: char) {
        self.depth -= 1;
        if !is_empty {
            self.new_line();
        }
        self.plain("", Last::Other);
        self.out.push(bracket);
    }

    #[inline]
    fn new_line(&mut self) {
        if self.options.write_indented {
            self.out.push_str(self.options.new_line);
            let indentation = self.depth * self.options.indent_size;
            self.out.extend(std::iter::repeat_n(self.options.indent_character, indentation));
        }
    }

    /// What comes before an element or a property.
    #[inline]
    fn separate(&mut self, is_first: &mut bool) {
        if !*is_first {
            self.out.push(',');
        }
        *is_first = false;
        self.new_line();
    }

    #[inline]
    fn colon(&mut self) {
        self.out.push_str(if self.options.write_indented { ": " } else { ":" });
    }

    /// The name of a struct field.
    #[inline]
    fn member_name(&mut self, name: &'static str) {
        match &self.options.property_naming_policy {
            Some(policy) => self.out.push_str(self.names.get(name, policy, self.options.encoder)),
            None => self.string(name),
        }
    }

    /// `{"Variant":`
    fn begin_variant(&mut self, variant: &str) -> Result<()> {
        self.begin('{')?;
        self.new_line();
        self.string(variant);
        self.colon();
        Ok(())
    }

    fn compound(&mut self, bracket: char, is_variant: bool) -> Result<Compound<'_, 'o>> {
        self.begin(bracket)?;
        Ok(Compound { serializer: self, is_first: true, is_variant, is_raw: false })
    }
}

/// The text of the default of a value type of `rustnet-system`, which serde
/// only shows as a string. The tests would notice if a name changed.
fn default_text(type_name: &str) -> Option<&'static str> {
    Some(match type_name.strip_prefix("rustnet_system::")?.rsplit("::").next()? {
        "Guid" => "\"00000000-0000-0000-0000-000000000000\"",
        "DateTime" => "\"0001-01-01T00:00:00\"",
        "DateTimeOffset" => "\"0001-01-01T00:00:00\\u002B00:00\"",
        "DateOnly" => "\"0001-01-01\"",
        "TimeOnly" | "TimeSpan" => "\"00:00:00\"",
        _ => return None,
    })
}

macro_rules! integers {
    ($($method:ident: $t:ty,)*) => {$(
        #[inline]
        fn $method(self, value: $t) -> Result<()> {
            self.number(value == 0, |out| out.push_str(itoa::Buffer::new().format(value)));
            Ok(())
        }
    )*};
}

impl<'a, 'o> ser::Serializer for &'a mut Serializer<'o> {
    type Ok = ();
    type Error = Error;
    type SerializeSeq = Compound<'a, 'o>;
    type SerializeTuple = Compound<'a, 'o>;
    type SerializeTupleStruct = Compound<'a, 'o>;
    type SerializeTupleVariant = Compound<'a, 'o>;
    type SerializeMap = Compound<'a, 'o>;
    type SerializeStruct = Compound<'a, 'o>;
    type SerializeStructVariant = Compound<'a, 'o>;

    integers! {
        serialize_i8: i8,
        serialize_i16: i16,
        serialize_i32: i32,
        serialize_i64: i64,
        serialize_i128: i128,
        serialize_u8: u8,
        serialize_u16: u16,
        serialize_u32: u32,
        serialize_u64: u64,
        serialize_u128: u128,
    }

    fn serialize_bool(self, value: bool) -> Result<()> {
        if value {
            self.plain("true", Last::Other)
        } else {
            self.plain("false", Last::Default)
        }
        Ok(())
    }

    fn serialize_f32(self, value: f32) -> Result<()> {
        self.float(value)
    }

    fn serialize_f64(self, value: f64) -> Result<()> {
        self.float(value)
    }

    fn serialize_char(self, value: char) -> Result<()> {
        self.string(value.encode_utf8(&mut [0; 4]));
        self.last = if value == '\0' { Last::Default } else { Last::Other };
        Ok(())
    }

    #[inline]
    fn serialize_str(self, value: &str) -> Result<()> {
        match self.text {
            Text::String => {
                self.string(value);
                self.last = Last::Other;
            }
            Text::Number => {
                let is_zero = value.bytes().all(|b| matches!(b, b'0' | b'.' | b'-'));
                self.number(is_zero, |out| out.push_str(value));
            }
            Text::Raw => self.plain(value, Last::Other),
        }
        Ok(())
    }

    /// Base64, like a `byte[]`.
    fn serialize_bytes(self, value: &[u8]) -> Result<()> {
        self.out.push('"');
        self.out.push_str(&Convert::to_base64_string(value));
        self.plain("\"", Last::Other);
        Ok(())
    }

    fn serialize_none(self) -> Result<()> {
        self.serialize_unit()
    }

    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Result<()> {
        value.serialize(&mut *self)?;
        // Some(0) isn't the default of an `int?`.
        if self.last == Last::Default {
            self.last = Last::Other;
        }
        Ok(())
    }

    fn serialize_unit(self) -> Result<()> {
        self.plain("null", Last::Null);
        Ok(())
    }

    fn serialize_unit_struct(self, _: &'static str) -> Result<()> {
        self.serialize_unit()
    }

    fn serialize_unit_variant(self, _: &'static str, _: u32, variant: &'static str) -> Result<()> {
        self.string(variant);
        self.last = Last::Other;
        Ok(())
    }

    fn serialize_newtype_struct<T: Serialize + ?Sized>(self, name: &'static str, value: &T) -> Result<()> {
        if name != NUMBER {
            return value.serialize(self);
        }
        self.text = Text::Number;
        let result = value.serialize(&mut *self);
        self.text = Text::String;
        result
    }

    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        value: &T,
    ) -> Result<()> {
        self.begin_variant(variant)?;
        value.serialize(&mut *self)?;
        self.end(false, '}');
        Ok(())
    }

    fn serialize_seq(self, _: Option<usize>) -> Result<Compound<'a, 'o>> {
        self.compound('[', false)
    }

    fn serialize_tuple(self, _: usize) -> Result<Compound<'a, 'o>> {
        self.compound('[', false)
    }

    fn serialize_tuple_struct(self, _: &'static str, _: usize) -> Result<Compound<'a, 'o>> {
        self.compound('[', false)
    }

    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        _: usize,
    ) -> Result<Compound<'a, 'o>> {
        self.begin_variant(variant)?;
        self.compound('[', true)
    }

    fn serialize_map(self, _: Option<usize>) -> Result<Compound<'a, 'o>> {
        self.compound('{', false)
    }

    fn serialize_struct(self, name: &'static str, _: usize) -> Result<Compound<'a, 'o>> {
        if name == SERDE_JSON_RAW_VALUE || name == SERDE_JSON_NUMBER {
            self.text = if name == SERDE_JSON_NUMBER { Text::Number } else { Text::Raw };
            return Ok(Compound { serializer: self, is_first: true, is_variant: false, is_raw: true });
        }
        self.compound('{', false)
    }

    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        _: usize,
    ) -> Result<Compound<'a, 'o>> {
        self.begin_variant(variant)?;
        self.compound('{', true)
    }
}

/// An array or object that is being written.
pub(crate) struct Compound<'a, 'o> {
    serializer: &'a mut Serializer<'o>,
    is_first: bool,
    /// It is in an object that says which variant it is.
    is_variant: bool,
    /// It is a struct that `serde_json` wraps around JSON text.
    is_raw: bool,
}

impl Compound<'_, '_> {
    fn element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
        self.serializer.separate(&mut self.is_first);
        value.serialize(&mut *self.serializer)
    }

    fn property<T: Serialize + ?Sized>(&mut self, name: &'static str, value: &T) -> Result<()> {
        if self.is_raw {
            return value.serialize(&mut *self.serializer);
        }
        let serializer = &mut *self.serializer;
        let options = serializer.options;
        let (start, was_first) = (serializer.out.len(), self.is_first);
        serializer.separate(&mut self.is_first);
        serializer.member_name(name);
        serializer.colon();
        let value_start = serializer.out.len();
        value.serialize(&mut *serializer)?;
        // Only the value itself knows if it is null, so it is taken back.
        let is_ignored = match options.default_ignore_condition {
            JsonIgnoreCondition::Never => false,
            JsonIgnoreCondition::WhenWritingNull => serializer.last == Last::Null,
            JsonIgnoreCondition::WhenWritingDefault => {
                serializer.last != Last::Other
                    || default_text(type_name::<T>()).is_some_and(|text| {
                        // An encoder may leave the plus sign as it is.
                        let written = &serializer.out[value_start..];
                        written == text || written.replace('+', "\\u002B") == text
                    })
            }
        };
        if is_ignored {
            serializer.out.truncate(start);
            self.is_first = was_first;
        }
        Ok(())
    }

    fn finish(self, bracket: char) -> Result<()> {
        if self.is_raw {
            self.serializer.text = Text::String;
            return Ok(());
        }
        self.serializer.end(self.is_first, bracket);
        if self.is_variant {
            self.serializer.end(false, '}');
        }
        Ok(())
    }
}

macro_rules! arrays {
    ($($trait:ident::$method:ident,)*) => {$(
        impl ser::$trait for Compound<'_, '_> {
            type Ok = ();
            type Error = Error;

            #[inline]
            fn $method<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
                self.element(value)
            }

            fn end(self) -> Result<()> {
                self.finish(']')
            }
        }
    )*};
}

arrays! {
    SerializeSeq::serialize_element,
    SerializeTuple::serialize_element,
    SerializeTupleStruct::serialize_field,
    SerializeTupleVariant::serialize_field,
}

macro_rules! structs {
    ($($trait:ident,)*) => {$(
        impl ser::$trait for Compound<'_, '_> {
            type Ok = ();
            type Error = Error;

            #[inline]
            fn serialize_field<T: Serialize + ?Sized>(&mut self, name: &'static str, value: &T) -> Result<()> {
                self.property(name, value)
            }

            fn end(self) -> Result<()> {
                self.finish('}')
            }
        }
    )*};
}

structs! { SerializeStruct, SerializeStructVariant, }

impl ser::SerializeMap for Compound<'_, '_> {
    type Ok = ();
    type Error = Error;

    fn serialize_key<T: Serialize + ?Sized>(&mut self, key: &T) -> Result<()> {
        self.serializer.separate(&mut self.is_first);
        // Dates and other value types write strings, but .NET applies the
        // policy only to real ones.
        let is_value_type = type_name::<T>().trim_start_matches('&').starts_with("rustnet_system::");
        key.serialize(KeySerializer { serializer: self.serializer, is_value_type })?;
        self.serializer.colon();
        Ok(())
    }

    #[inline]
    fn serialize_value<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
        value.serialize(&mut *self.serializer)
    }

    fn end(self) -> Result<()> {
        self.finish('}')
    }
}

/// Writes the key of a dictionary, which has to be a string. That
/// `SerializeStruct` is `Impossible` tells the types of `rustnet-system`
/// that they are one.
struct KeySerializer<'a, 'o> {
    serializer: &'a mut Serializer<'o>,
    is_value_type: bool,
}

impl KeySerializer<'_, '_> {
    fn plain(self, key: &str) -> Result<()> {
        self.serializer.string(key);
        Ok(())
    }

    fn with_policy(self, key: &str) -> Result<()> {
        let policy = self.serializer.options.dictionary_key_policy.as_ref().filter(|_| !self.is_value_type);
        match policy {
            Some(policy) => self.plain(&policy.convert_name(key)),
            None => self.plain(key),
        }
    }

    fn float<F: Float>(self, value: F) -> Result<()> {
        if !value.is_finite() {
            return Err(Error::new(Code::NonFiniteFloat));
        }
        let mut key = String::new();
        append_float(value, &mut key);
        self.plain(&key)
    }
}

#[cold]
fn not_a_key<T>(kind: &str) -> Result<T> {
    Err(Error::new(Code::NotSupported(format!("{kind} is not a supported dictionary key").into())))
}

macro_rules! integer_keys {
    ($($method:ident: $t:ty,)*) => {$(
        fn $method(self, value: $t) -> Result<()> {
            self.plain(itoa::Buffer::new().format(value))
        }
    )*};
}

impl ser::Serializer for KeySerializer<'_, '_> {
    type Ok = ();
    type Error = Error;
    type SerializeSeq = Impossible<(), Error>;
    type SerializeTuple = Impossible<(), Error>;
    type SerializeTupleStruct = Impossible<(), Error>;
    type SerializeTupleVariant = Impossible<(), Error>;
    type SerializeMap = Impossible<(), Error>;
    type SerializeStruct = Impossible<(), Error>;
    type SerializeStructVariant = Impossible<(), Error>;

    integer_keys! {
        serialize_i8: i8,
        serialize_i16: i16,
        serialize_i32: i32,
        serialize_i64: i64,
        serialize_i128: i128,
        serialize_u8: u8,
        serialize_u16: u16,
        serialize_u32: u32,
        serialize_u64: u64,
        serialize_u128: u128,
    }

    fn serialize_bool(self, value: bool) -> Result<()> {
        self.plain(if value { "True" } else { "False" })
    }

    fn serialize_f32(self, value: f32) -> Result<()> {
        self.float(value)
    }

    fn serialize_f64(self, value: f64) -> Result<()> {
        self.float(value)
    }

    fn serialize_char(self, value: char) -> Result<()> {
        self.plain(value.encode_utf8(&mut [0; 4]))
    }

    fn serialize_str(self, value: &str) -> Result<()> {
        self.with_policy(value)
    }

    fn serialize_bytes(self, _: &[u8]) -> Result<()> {
        not_a_key("A byte array")
    }

    fn serialize_none(self) -> Result<()> {
        not_a_key("null")
    }

    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Result<()> {
        value.serialize(self)
    }

    fn serialize_unit(self) -> Result<()> {
        not_a_key("null")
    }

    fn serialize_unit_struct(self, name: &'static str) -> Result<()> {
        not_a_key(name)
    }

    fn serialize_unit_variant(self, _: &'static str, _: u32, variant: &'static str) -> Result<()> {
        self.with_policy(variant)
    }

    fn serialize_newtype_struct<T: Serialize + ?Sized>(self, _: &'static str, value: &T) -> Result<()> {
        value.serialize(self)
    }

    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        name: &'static str,
        _: u32,
        _: &'static str,
        _: &T,
    ) -> Result<()> {
        not_a_key(name)
    }

    fn serialize_seq(self, _: Option<usize>) -> Result<Self::SerializeSeq> {
        not_a_key("A list")
    }

    fn serialize_tuple(self, _: usize) -> Result<Self::SerializeTuple> {
        not_a_key("A tuple")
    }

    fn serialize_tuple_struct(self, name: &'static str, _: usize) -> Result<Self::SerializeTupleStruct> {
        not_a_key(name)
    }

    fn serialize_tuple_variant(
        self,
        name: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeTupleVariant> {
        not_a_key(name)
    }

    fn serialize_map(self, _: Option<usize>) -> Result<Self::SerializeMap> {
        not_a_key("A dictionary")
    }

    fn serialize_struct(self, name: &'static str, _: usize) -> Result<Self::SerializeStruct> {
        not_a_key(name)
    }

    fn serialize_struct_variant(
        self,
        name: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeStructVariant> {
        not_a_key(name)
    }
}
