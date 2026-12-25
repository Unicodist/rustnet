//! Writes JSON with the options.

use crate::error::{Code, Error, Result};
use crate::number::{Float, append_float};
use crate::{
    DEFAULT_VALUE, ELEMENT, ENUM, JavaScriptEncoder, JsonIgnoreCondition, JsonNamingPolicy, JsonNumberHandling,
    JsonSerializerOptions, NUMBER, RAW, SERDE_JSON_NUMBER, SERDE_JSON_RAW_VALUE, UNDEFINED, VALUE,
};
use rustnet_system::Convert;
use serde::ser::{self, Impossible, Serialize};
use std::any::type_name;
use std::io::Write;
use std::ops::Range;

/// What was written last, for `default_ignore_condition`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Last {
    Null,
    /// Zero, `false` or the default of another value type.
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
    /// It is a number that is never put in quotes.
    Enum,
    /// It is the text of a value type such as a date.
    Value,
}

pub(crate) struct Serializer<'o> {
    out: String,
    /// Takes `out` whenever it is longer than `flush_at`.
    sink: Option<&'o mut dyn Write>,
    flush_at: usize,
    options: &'o JsonSerializerOptions,
    depth: usize,
    max_depth: usize,
    last: Last,
    text: Text,
    names: NameCache,
    /// Names are written as serde has them, because reading can only find
    /// those.
    keeps_names: bool,
    /// Inside of a `JsonElement`, which is written as it is.
    in_element: bool,
    /// The next value is that of a field, and not in an `Option`.
    is_field: bool,
}

/// Property names after the naming policy, quoted and escaped. Conversion
/// takes much longer than writing the name, and lists repeat it.
struct NameCache {
    text: String,
    /// Where each converted name is in `text`.
    names: Vec<Range<usize>>,
    /// The fields seen so far and the index of their name.
    fields: Vec<(&'static str, usize)>,
    /// Where to look for a field first: one more than its index, by address.
    slots: [u16; 64],
}

impl NameCache {
    fn new() -> Self {
        Self { text: String::new(), names: Vec::new(), fields: Vec::new(), slots: [0; 64] }
    }

    /// The index of the converted name of a field.
    #[inline]
    fn find(&mut self, field: &'static str, policy: &JsonNamingPolicy, encoder: JavaScriptEncoder) -> usize {
        // Names are often next to each other in memory.
        let slot = (field.as_ptr() as usize ^ (field.len() << 3)) % self.slots.len();
        match self.fields.get(usize::from(self.slots[slot]).wrapping_sub(1)) {
            Some(&(known, name)) if std::ptr::eq(known, field) => name,
            _ => self.find_or_add(field, slot, policy, encoder),
        }
    }

    fn find_or_add(
        &mut self,
        field: &'static str,
        slot: usize,
        policy: &JsonNamingPolicy,
        encoder: JavaScriptEncoder,
    ) -> usize {
        let index = self.fields.iter().position(|(known, _)| std::ptr::eq(*known, field)).unwrap_or_else(|| {
            let mut converted = String::new();
            policy.append_member_name(field, &mut converted);
            let start = self.text.len();
            self.text.push('"');
            encoder.append(&converted, &mut self.text);
            self.text.push('"');
            let (known, new) = self.text.split_at(start);
            let name = self.names.iter().position(|range| known[range.clone()] == *new);
            if name.is_some() {
                self.text.truncate(start);
            } else {
                self.names.push(start..self.text.len());
            }
            self.fields.push((field, name.unwrap_or(self.names.len() - 1)));
            self.fields.len() - 1
        });
        self.slots[slot] = u16::try_from(index + 1).unwrap_or(0);
        self.fields[index].1
    }

    fn text(&self, name: usize) -> &str {
        &self.text[self.names[name].clone()]
    }
}

/// The names of the properties an object has so far, by their index.
#[derive(Default)]
struct UsedNames {
    first: u128,
    others: Vec<usize>,
}

impl UsedNames {
    /// `false` if the name has been used.
    #[inline]
    fn insert(&mut self, name: usize) -> bool {
        if name < 128 {
            let bit = 1 << name;
            let is_new = self.first & bit == 0;
            self.first |= bit;
            return is_new;
        }
        let is_new = !self.others.contains(&name);
        self.others.push(name);
        is_new
    }
}

impl<'o> Serializer<'o> {
    pub(crate) fn new(options: &'o JsonSerializerOptions) -> Self {
        Self::resume(String::with_capacity(128), 0, options)
    }

    /// Appends to `out`, inside of `depth` arrays and objects.
    pub(crate) fn resume(out: String, depth: usize, options: &'o JsonSerializerOptions) -> Self {
        Self::resume_with_names(out, NameCache::new(), depth, options)
    }

    fn resume_with_names(out: String, names: NameCache, depth: usize, options: &'o JsonSerializerOptions) -> Self {
        Self {
            out,
            sink: None,
            flush_at: usize::MAX,
            options,
            depth,
            max_depth: options.effective_max_depth(),
            last: Last::Other,
            text: Text::String,
            names,
            keeps_names: false,
            in_element: false,
            is_field: false,
        }
    }

    /// Writes to `sink` in pieces of about `default_buffer_size`. Has to be
    /// ended with [`finish`](Self::finish).
    pub(crate) fn with_sink(options: &'o JsonSerializerOptions, sink: &'o mut dyn Write) -> Self {
        Self { sink: Some(sink), flush_at: options.default_buffer_size, ..Self::new(options) }
    }

    pub(crate) fn into_json(self) -> String {
        self.out
    }

    /// Writes the last piece to the sink.
    pub(crate) fn finish(mut self) -> Result<()> {
        self.write_out()
    }

    /// Called after a value that stays: `Compound::field` takes only values
    /// back that are written in one go, such as `null`.
    #[inline]
    fn flush_if_full(&mut self) -> Result<()> {
        if self.out.len() >= self.flush_at { self.write_out() } else { Ok(()) }
    }

    #[cold]
    fn write_out(&mut self) -> Result<()> {
        if let Some(sink) = &mut self.sink {
            sink.write_all(self.out.as_bytes()).map_err(|error| Error::new(Code::Stream(error.into())))?;
            self.out.clear();
        }
        Ok(())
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

    /// The text of a value type. The offset of a date is `+01:00`, although
    /// the encoder escapes a `+`. All other text goes through the encoder.
    fn value(&mut self, value: &str) {
        let is_offset = |c: u8| matches!(c, b'0'..=b'9' | b'-' | b':' | b'.' | b'T' | b'+');
        if value.as_bytes().get(10) == Some(&b'T') && value.bytes().all(is_offset) {
            self.verbatim(value);
        } else {
            self.string(value);
        }
    }

    /// A string without anything to escape.
    fn verbatim(&mut self, value: &str) {
        self.out.push('"');
        self.out.push_str(value);
        self.out.push('"');
    }

    fn plain(&mut self, json: &str, last: Last) {
        self.out.push_str(json);
        self.last = last;
    }

    /// Writes a number with `write`.
    #[inline]
    fn number(&mut self, is_zero: bool, write: impl FnOnce(&mut String)) {
        let quoted =
            self.options.number_handling.intersects(JsonNumberHandling::WRITE_AS_STRING) && self.text != Text::Enum;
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
        if self.depth >= self.max_depth {
            return Err(Error::new(Code::WriteDepth));
        }
        self.depth += 1;
        self.is_field = false;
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
        let kept_names = self.keeps_names;
        Ok(Compound {
            serializer: self,
            is_first: true,
            is_variant,
            is_raw: false,
            names: Names::Keys,
            kept_names,
            used_names: UsedNames::default(),
        })
    }
}

/// Appends a value type of `rustnet-system` that always has a JSON form.
pub(crate) fn append<T: Serialize>(value: &T, out: &mut String) {
    let options = JsonSerializerOptions::new();
    let mut serializer = Serializer::resume(std::mem::take(out), 0, &options);
    let result = value.serialize(&mut serializer);
    debug_assert!(result.is_ok());
    *out = serializer.into_json();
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
            Text::String | Text::Enum => {
                self.string(value);
                self.last = Last::Other;
            }
            Text::Number => {
                let is_zero = value.bytes().all(|b| matches!(b, b'0' | b'.' | b'-'));
                self.number(is_zero, |out| out.push_str(value));
            }
            Text::Raw => self.plain(value, Last::Other),
            Text::Value => {
                self.value(value);
                self.last = Last::Other;
            }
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
        self.is_field = false;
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
        self.text = match name {
            NUMBER => Text::Number,
            ENUM => Text::Enum,
            RAW => Text::Raw,
            VALUE => Text::Value,
            ELEMENT => {
                let outer = std::mem::replace(&mut self.in_element, true);
                value.serialize(&mut *self)?;
                self.in_element = outer;
                // It is never the default, not even with `null` in it.
                self.last = Last::Other;
                return Ok(());
            }
            UNDEFINED => {
                // It can only be left out.
                let is_ignored = self.options.default_ignore_condition == JsonIgnoreCondition::WhenWritingDefault;
                if !(self.is_field && is_ignored) {
                    return Err(Error::new(Code::Undefined));
                }
                self.last = Last::Default;
                return Ok(());
            }
            DEFAULT_VALUE => {
                self.text = Text::Value;
                value.serialize(&mut *self)?;
                self.text = Text::String;
                self.last = Last::Default;
                return Ok(());
            }
            _ => return value.serialize(self),
        };
        value.serialize(&mut *self)?;
        self.text = Text::String;
        Ok(())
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

    /// serde writes a struct with a `#[serde(flatten)]` field as a map without
    /// a length. A dictionary gives its length, unless it is a filtered
    /// iterator. Those can't be told apart by their keys, as all the fields of
    /// a struct may be skipped.
    fn serialize_map(self, len: Option<usize>) -> Result<Compound<'a, 'o>> {
        let mut map = self.compound('{', false)?;
        if len.is_none() {
            map.names = Names::Flattened;
            map.serializer.keeps_names = true;
        }
        Ok(map)
    }

    fn serialize_struct(self, name: &'static str, _: usize) -> Result<Compound<'a, 'o>> {
        if name == SERDE_JSON_RAW_VALUE || name == SERDE_JSON_NUMBER {
            self.text = if name == SERDE_JSON_NUMBER { Text::Number } else { Text::Raw };
            let kept_names = self.keeps_names;
            return Ok(Compound {
                serializer: self,
                is_first: true,
                is_variant: false,
                is_raw: true,
                names: Names::Keys,
                kept_names,
                used_names: UsedNames::default(),
            });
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

/// An array whose elements come one at a time, with waiting in between. It
/// keeps only what can be moved to another thread meanwhile.
#[cfg(feature = "threading")]
pub(crate) struct ArrayWriter {
    out: String,
    names: NameCache,
    is_first: bool,
}

#[cfg(feature = "threading")]
impl ArrayWriter {
    /// Begins the array.
    pub(crate) fn new() -> Self {
        Self { out: "[".to_owned(), names: NameCache::new(), is_first: true }
    }

    /// What was written since the last [`clear`](Self::clear).
    pub(crate) fn text(&self) -> &str {
        &self.out
    }

    pub(crate) fn clear(&mut self) {
        self.out.clear();
    }

    pub(crate) fn element<T: Serialize + ?Sized>(&mut self, value: &T, options: &JsonSerializerOptions) -> Result<()> {
        let mut is_first = self.is_first;
        self.write(options, |serializer| {
            serializer.separate(&mut is_first);
            value.serialize(serializer)
        })?;
        self.is_first = false;
        Ok(())
    }

    pub(crate) fn end(&mut self, options: &JsonSerializerOptions) -> Result<()> {
        let is_empty = self.is_first;
        self.write(options, |serializer| {
            serializer.end(is_empty, ']');
            Ok(())
        })
    }

    fn write(
        &mut self,
        options: &JsonSerializerOptions,
        write: impl FnOnce(&mut Serializer<'_>) -> Result<()>,
    ) -> Result<()> {
        let names = std::mem::replace(&mut self.names, NameCache::new());
        let mut serializer = Serializer::resume_with_names(std::mem::take(&mut self.out), names, 1, options);
        let result = write(&mut serializer);
        self.out = serializer.out;
        self.names = serializer.names;
        result
    }
}

/// What the keys of a map are.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Names {
    /// The keys of a dictionary.
    Keys,
    /// The names of fields and extension data.
    Flattened,
    /// `str`s are the tag of an enum and the variant of an enum in it, all
    /// others the keys of a dictionary.
    Tagged,
}

/// An array or object that is being written.
pub(crate) struct Compound<'a, 'o> {
    serializer: &'a mut Serializer<'o>,
    is_first: bool,
    /// It is in an object that says which variant it is.
    is_variant: bool,
    /// It is a struct that `serde_json` wraps around JSON text.
    is_raw: bool,
    names: Names,
    /// `keeps_names` outside of it.
    kept_names: bool,
    used_names: UsedNames,
}

impl Compound<'_, '_> {
    fn element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
        self.serializer.separate(&mut self.is_first);
        value.serialize(&mut *self.serializer)?;
        self.serializer.flush_if_full()
    }

    /// Writes a property, unless `default_ignore_condition` leaves it out.
    #[inline]
    fn field<T: Serialize + ?Sized>(&mut self, name: &'static str, value: &T) -> Result<()> {
        if self.is_raw {
            return value.serialize(&mut *self.serializer);
        }
        if self.is_first && is_tag::<T>() {
            self.serializer.keeps_names = true;
        }
        let (start, was_first) = (self.serializer.out.len(), self.is_first);
        self.serializer.separate(&mut self.is_first);
        self.field_name(name)?;
        self.serializer.colon();
        self.serializer.is_field = true;
        value.serialize(&mut *self.serializer)?;
        self.serializer.is_field = false;
        // Only the value itself knows if it is null, so it is taken back.
        let is_ignored = match self.serializer.options.default_ignore_condition {
            JsonIgnoreCondition::Never => false,
            JsonIgnoreCondition::WhenWritingNull => self.serializer.last == Last::Null,
            JsonIgnoreCondition::WhenWritingDefault => self.serializer.last != Last::Other,
        };
        if is_ignored {
            self.serializer.out.truncate(start);
            self.is_first = was_first;
        }
        self.serializer.flush_if_full()
    }

    #[inline]
    fn field_name(&mut self, name: &'static str) -> Result<()> {
        let serializer = &mut *self.serializer;
        let options = serializer.options;
        match &options.property_naming_policy {
            Some(policy) if !serializer.keeps_names => {
                let index = serializer.names.find(name, policy, options.encoder);
                if !self.used_names.insert(index) {
                    return Err(Error::new(Code::NameCollision(name)));
                }
                serializer.out.push_str(serializer.names.text(index));
            }
            _ => serializer.string(name),
        }
        Ok(())
    }

    fn key<K: Serialize + ?Sized>(&mut self, key: &K) -> Result<()> {
        let is_key = match self.names {
            Names::Keys => true,
            // As in .NET, the policy isn't for extension data.
            Names::Flattened => false,
            Names::Tagged => !is_str::<K>(),
        };
        let policy =
            self.serializer.options.dictionary_key_policy.as_ref().filter(|_| is_key && !self.serializer.in_element);
        key.serialize(KeySerializer { serializer: self.serializer, policy, is_value: false })
    }

    fn finish(self, bracket: char) -> Result<()> {
        self.serializer.keeps_names = self.kept_names;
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

fn is_str<T: ?Sized>() -> bool {
    type_name::<T>() == "str"
}

/// Whether a value of type `T`, as the first in an object, is the tag that
/// serde adds to a type with `#[serde(tag = "...")]`. It is a `str`, which
/// derived code never has as the value of a field. serde reads such an enum,
/// and all that is in it, from a copy in memory, where only its own names are
/// known.
fn is_tag<T: ?Sized>() -> bool {
    is_str::<T>() || type_name::<T>().ends_with("::AdjacentlyTaggedEnumVariant")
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
                self.field(name, value)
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
        self.key(key)?;
        self.serializer.colon();
        Ok(())
    }

    fn serialize_entry<K: Serialize + ?Sized, V: Serialize + ?Sized>(&mut self, key: &K, value: &V) -> Result<()> {
        if self.is_first && self.names == Names::Keys && is_str::<K>() && is_str::<V>() {
            self.names = Names::Tagged;
            self.serializer.keeps_names = true;
        }
        self.serialize_key(key)?;
        self.serialize_value(value)
    }

    #[inline]
    fn serialize_value<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
        value.serialize(&mut *self.serializer)?;
        self.serializer.flush_if_full()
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
    policy: Option<&'o JsonNamingPolicy>,
    /// It is the text of a value type such as a date.
    is_value: bool,
}

impl KeySerializer<'_, '_> {
    fn plain(self, key: &str) -> Result<()> {
        self.serializer.string(key);
        Ok(())
    }

    fn with_policy(self, key: &str) -> Result<()> {
        match self.policy {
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
        self.serializer.verbatim(&key);
        Ok(())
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
        if self.is_value {
            self.serializer.value(value);
            return Ok(());
        }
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

    fn serialize_newtype_struct<T: Serialize + ?Sized>(self, name: &'static str, value: &T) -> Result<()> {
        // The text of a date, a Guid or a Decimal is not a name.
        // From one of serde's copies in memory, a Decimal comes as a NUMBER.
        let is_value = [VALUE, DEFAULT_VALUE, NUMBER].contains(&name);
        value.serialize(KeySerializer { is_value: is_value || self.is_value, ..self })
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
