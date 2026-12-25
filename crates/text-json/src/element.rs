//! `JsonElement` and `JsonProperty`.

use crate::document::{Cursor, Data, JsonDocument, Row};
use crate::{
    JsonDocumentOptions, JsonSerializer, JsonSerializerOptions, JsonTokenType, JsonValueKind, Utf8JsonReader,
    Utf8JsonWriter, number, value,
};
use rustnet_system::{DateTime, DateTimeOffset, Decimal, Exception, ExceptionKind, Guid, Result};
use serde::Deserialize;
use std::borrow::Cow;
use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::io::Write;
use std::iter::FusedIterator;
use std::sync::Arc;

/// `JsonElement`: a value in a [`JsonDocument`]. Cheap to clone.
///
/// It keeps the whole document in memory. [`detach`](Self::detach) copies the
/// value alone.
///
/// It can also be a field or element of a type for
/// [`JsonSerializer`](crate::JsonSerializer), for JSON of any form:
///
/// ```
/// use rustnet_text_json::{JsonElement, JsonSerializer, JsonValueKind};
///
/// #[derive(serde::Deserialize, serde::Serialize)]
/// struct Event {
///     id: u32,
///     data: JsonElement,
/// }
///
/// let json = r#"{"id":1,"data":{"x":[1.50,null]}}"#;
/// let event: Event = JsonSerializer::deserialize(json)?;
/// assert_eq!(event.data.value_kind(), JsonValueKind::Object);
/// assert_eq!(event.data.get_property("x")?.get(0)?.get_double()?, 1.5);
/// assert_eq!(JsonSerializer::serialize(&event)?, json);
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
///
/// It works with other formats of serde too. With `serde_json`, turn on the
/// feature `json` to write numbers with all their digits and not as an `f64`.
/// An object whose only property is `$serde_json::private::Number`, with a
/// number as text, is read as that number, because `serde_json` can hand over
/// its numbers like that. [`JsonSerializer`](crate::JsonSerializer) keeps such
/// an object.
///
/// - `==` is `DeepEquals`: it compares the values, not the text.
/// - `to_string()` is `ToString()`: the characters of a string, nothing for
///   `null`, and the JSON text of all others.
/// - `JsonElement::default()` has the kind
///   [`Undefined`](JsonValueKind::Undefined). Its methods fail with
///   `InvalidOperationException`.
#[derive(Clone, Default)]
pub struct JsonElement {
    data: Option<Arc<Data>>,
    index: usize,
}

macro_rules! numbers {
    ($($get:ident, $try_get:ident: $t:ty, $name:literal;)*) => {$(
        #[doc = concat!("`Get", $name, "()`. Fails with `FormatException` if the number doesn't fit.")]
        pub fn $get(&self) -> Result<$t> {
            self.$try_get()?.ok_or_else(value::format_error)
        }

        #[doc = concat!("`TryGet", $name, "(out value)`: `None` if the number doesn't fit. Fails if this isn't a")]
        /// number.
        pub fn $try_get(&self) -> Result<Option<$t>> {
            Ok(self.number()?.parse().ok())
        }
    )*};
}

macro_rules! texts {
    ($($get:ident, $try_get:ident: $t:ty, $name:literal;)*) => {$(
        #[doc = concat!("`Get", $name, "()`. Fails with `FormatException` if the string has another format.")]
        pub fn $get(&self) -> Result<$t> {
            self.$try_get()?.ok_or_else(value::format_error)
        }

        #[doc = concat!("`TryGet", $name, "(out value)`: `None` if the string has another format. Fails if this")]
        /// isn't a string.
        pub fn $try_get(&self) -> Result<Option<$t>> {
            let (data, row) = self.string_row()?;
            Ok(data.string(row).ok().and_then(|text| value::parse(&text)))
        }
    )*};
}

impl JsonElement {
    pub(crate) fn new(data: Arc<Data>, index: usize) -> Self {
        Self { data: Some(data), index }
    }

    /// `JsonElement.Parse(json)`. Fails with `JsonException` if the text isn't
    /// valid JSON.
    pub fn parse(json: impl Into<String>) -> Result<Self> {
        JsonDocument::parse(json).map(|document| document.root_element())
    }

    /// `JsonElement.Parse(json, options)`
    pub fn parse_with_options(json: impl Into<String>, options: &JsonDocumentOptions) -> Result<Self> {
        JsonDocument::parse_with_options(json, options).map(|document| document.root_element())
    }

    /// `JsonElement.Parse(utf8Json)`
    pub fn parse_utf8_bytes(utf8_json: impl Into<Vec<u8>>) -> Result<Self> {
        JsonDocument::parse_utf8_bytes(utf8_json).map(|document| document.root_element())
    }

    /// `JsonElement.Parse(utf8Json, options)`
    pub fn parse_utf8_bytes_with_options(utf8_json: impl Into<Vec<u8>>, options: &JsonDocumentOptions) -> Result<Self> {
        JsonDocument::parse_utf8_bytes_with_options(utf8_json, options).map(|document| document.root_element())
    }

    /// `JsonElement.ParseValue(ref reader)`: see
    /// [`JsonDocument::parse_value`].
    pub fn parse_value(reader: &mut Utf8JsonReader<'_>) -> Result<Self> {
        JsonDocument::parse_value(reader).map(|document| document.root_element())
    }

    /// `JsonElement.TryParseValue(ref reader, out element)`: see
    /// [`JsonDocument::try_parse_value`].
    pub fn try_parse_value(reader: &mut Utf8JsonReader<'_>) -> Result<Option<Self>> {
        Ok(JsonDocument::try_parse_value(reader)?.map(|document| document.root_element()))
    }

    pub(crate) fn parts(&self) -> Option<(&Data, usize)> {
        self.data.as_deref().map(|data| (data, self.index))
    }

    fn data(&self) -> Result<&Arc<Data>> {
        self.data.as_ref().ok_or_else(undefined)
    }

    /// The row of this value, which has to be of this type.
    #[inline]
    fn row(&self, token_type: JsonTokenType) -> Result<(&Arc<Data>, Row)> {
        let data = self.data()?;
        let row = data.row(self.index);
        if row.token_type() != token_type {
            return Err(self.wrong_type(token_type.value_kind()));
        }
        Ok((data, row))
    }

    fn string_row(&self) -> Result<(&Arc<Data>, Row)> {
        self.row(JsonTokenType::String)
    }

    fn number(&self) -> Result<&str> {
        let (data, row) = self.row(JsonTokenType::Number)?;
        Ok(data.text(row))
    }

    #[cold]
    fn wrong_type(&self, expected: impl fmt::Debug) -> Exception {
        Exception::invalid_operation(format!(
            "The requested operation requires an element of type '{expected:?}', but the target element has type '{:?}'.",
            self.value_kind()
        ))
    }

    fn at(&self, index: usize) -> Self {
        Self { data: self.data.clone(), index }
    }

    /// `ValueKind`
    pub fn value_kind(&self) -> JsonValueKind {
        self.data.as_ref().map_or(JsonValueKind::Undefined, |data| data.row(self.index).token_type().value_kind())
    }

    /// `element[index]`: an element of an array. Fails with
    /// `IndexOutOfRangeException` if the array is too short.
    ///
    /// If the array has other arrays or objects in it, those before the
    /// element are stepped over one by one. Use
    /// [`enumerate_array`](Self::enumerate_array) to go through all.
    pub fn get(&self, index: usize) -> Result<Self> {
        let (data, _) = self.row(JsonTokenType::StartArray)?;
        match data.element(self.index, index) {
            Some(index) => Ok(self.at(index)),
            None => Err(Exception::with_default_message(ExceptionKind::IndexOutOfRangeException)),
        }
    }

    /// `GetArrayLength()`
    pub fn get_array_length(&self) -> Result<usize> {
        self.row(JsonTokenType::StartArray).map(|(_, row)| row.length())
    }

    /// `GetPropertyCount()`
    pub fn get_property_count(&self) -> Result<usize> {
        self.row(JsonTokenType::StartObject).map(|(_, row)| row.length())
    }

    /// `GetProperty(propertyName)`: the last property of this name, in the
    /// same case. Fails with `KeyNotFoundException` if there is none.
    ///
    /// The properties are looked at one by one. Use
    /// [`enumerate_object`](Self::enumerate_object) if you want most of them.
    pub fn get_property(&self, name: &str) -> Result<Self> {
        self.try_get_property(name)?.ok_or_else(|| Exception::with_default_message(ExceptionKind::KeyNotFoundException))
    }

    /// `TryGetProperty(propertyName, out value)`: `None` if the object has no
    /// property of this name. Fails if this isn't an object.
    pub fn try_get_property(&self, name: &str) -> Result<Option<Self>> {
        let (data, _) = self.row(JsonTokenType::StartObject)?;
        Ok(data.property(self.index, name).map(|index| self.at(index)))
    }

    /// `EnumerateArray()`: the elements of an array.
    pub fn enumerate_array(&self) -> Result<ArrayEnumerator> {
        let (data, row) = self.row(JsonTokenType::StartArray)?;
        Ok(ArrayEnumerator { data: Arc::clone(data), cursor: Cursor::new(self.index, row, false) })
    }

    /// `EnumerateObject()`: the properties of an object, also those of the
    /// same name.
    pub fn enumerate_object(&self) -> Result<ObjectEnumerator> {
        let (data, row) = self.row(JsonTokenType::StartObject)?;
        Ok(ObjectEnumerator { data: Arc::clone(data), cursor: Cursor::new(self.index, row, true) })
    }

    /// `GetString()`: the characters of a string, or `None` for `null`. Fails
    /// for all others, and if the string has half of a surrogate pair. Use
    /// [`value_equals`](Self::value_equals) to only compare it.
    pub fn get_string(&self) -> Result<Option<String>> {
        if self.value_kind() == JsonValueKind::Null {
            return Ok(None);
        }
        let (data, row) = self.string_row()?;
        data.string(row).map(|text| Some(text.into_owned()))
    }

    /// `GetBoolean()`
    pub fn get_boolean(&self) -> Result<bool> {
        match self.value_kind() {
            JsonValueKind::True => Ok(true),
            JsonValueKind::False => Ok(false),
            _ => Err(self.wrong_type(format_args!("Boolean"))),
        }
    }

    numbers! {
        get_byte, try_get_byte: u8, "Byte";
        get_sbyte, try_get_sbyte: i8, "SByte";
        get_int16, try_get_int16: i16, "Int16";
        get_int32, try_get_int32: i32, "Int32";
        get_int64, try_get_int64: i64, "Int64";
        get_uint16, try_get_uint16: u16, "UInt16";
        get_uint32, try_get_uint32: u32, "UInt32";
        get_uint64, try_get_uint64: u64, "UInt64";
        get_single, try_get_single: f32, "Single";
        get_double, try_get_double: f64, "Double";
    }

    /// `GetDecimal()`: with all digits, as far as they fit. Fails with
    /// `FormatException` if the number is too large.
    pub fn get_decimal(&self) -> Result<Decimal> {
        self.try_get_decimal()?.ok_or_else(value::format_error)
    }

    /// `TryGetDecimal(out value)`: `None` if the number is too large. Fails if
    /// this isn't a number.
    pub fn try_get_decimal(&self) -> Result<Option<Decimal>> {
        self.number().map(value::parse)
    }

    texts! {
        get_date_time, try_get_date_time: DateTime, "DateTime";
        get_date_time_offset, try_get_date_time_offset: DateTimeOffset, "DateTimeOffset";
    }

    /// `GetGuid()`: only the format `D`, as in
    /// `0f8fad5b-d9cb-469f-a165-70867728950e`. Fails with `FormatException`
    /// if the string has another format.
    pub fn get_guid(&self) -> Result<Guid> {
        self.try_get_guid()?.ok_or_else(value::format_error)
    }

    /// `TryGetGuid(out value)`: `None` if the string has another format. Fails
    /// if this isn't a string.
    pub fn try_get_guid(&self) -> Result<Option<Guid>> {
        let (data, row) = self.string_row()?;
        data.string(row).map(|text| value::parse(&text))
    }

    /// `GetBytesFromBase64()`: fails with `FormatException` if the string
    /// isn't Base64.
    pub fn get_bytes_from_base64(&self) -> Result<Vec<u8>> {
        self.try_get_bytes_from_base64()?.ok_or_else(value::format_error)
    }

    /// `TryGetBytesFromBase64(out value)`: `None` if the string isn't Base64.
    /// Fails if this isn't a string.
    pub fn try_get_bytes_from_base64(&self) -> Result<Option<Vec<u8>>> {
        let (data, row) = self.string_row()?;
        data.string(row).map(|text| value::parse_base64(&text))
    }

    /// `GetRawText()`: the JSON text of the value, as it was read.
    pub fn get_raw_text(&self) -> Result<String> {
        self.data().map(|data| data.raw_text(self.index).to_owned())
    }

    /// `ValueEquals(text)`: whether the string has these characters. Faster
    /// than comparing the result of [`get_string`](Self::get_string). `null`
    /// equals none. Fails for all other values.
    pub fn value_equals(&self, text: &str) -> Result<bool> {
        if self.value_kind() == JsonValueKind::Null {
            return Ok(false);
        }
        let (data, row) = self.string_row()?;
        Ok(data.text_equals(row, text))
    }

    /// `JsonElement.DeepEquals(element1, element2)`: whether both are the same
    /// JSON, as `==`. The order of properties doesn't matter, and neither does
    /// how a number or string is written: `10` equals `1e1`.
    pub fn deep_equals(&self, other: &Self) -> bool {
        match (&self.data, &other.data) {
            (Some(a), Some(b)) => {
                Arc::ptr_eq(a, b) && self.index == other.index || deep_equals((a, self.index), (b, other.index))
            }
            (None, None) => true,
            _ => false,
        }
    }

    /// `Clone()`: a copy that doesn't keep the document in memory. (Rust's
    /// `clone()` does.)
    pub fn detach(&self) -> Self {
        match &self.data {
            Some(data) if self.index > 0 => Self::new(Arc::new(data.detach(self.index)), 0),
            _ => self.clone(),
        }
    }

    /// `WriteTo(writer)`: writes the value with the indentation and encoder of
    /// the writer.
    pub fn write_to<W: Write>(&self, writer: &mut Utf8JsonWriter<W>) -> Result<()> {
        self.data()?.write_to(self.index, writer)
    }

    /// `JsonSerializer.Deserialize<T>(element)`, in .NET an extension method:
    /// reads the value into a type. It can borrow from the element.
    ///
    /// ```
    /// use rustnet_text_json::JsonElement;
    ///
    /// let element = JsonElement::parse(r#"{"scores": [1, 2, 3]}"#)?;
    /// let scores: Vec<u32> = element.get_property("scores")?.deserialize()?;
    /// assert_eq!(scores, [1, 2, 3]);
    /// # Ok::<(), rustnet_system::Exception>(())
    /// ```
    pub fn deserialize<'a, T: Deserialize<'a>>(&'a self) -> Result<T> {
        self.deserialize_with_options(&JsonSerializerOptions::new())
    }

    /// `JsonSerializer.Deserialize<T>(element, options)`
    pub fn deserialize_with_options<'a, T: Deserialize<'a>>(&'a self, options: &JsonSerializerOptions) -> Result<T> {
        JsonSerializer::deserialize_with_options(self.data()?.raw_text(self.index), options)
    }
}

/// `new InvalidOperationException()`
#[cold]
fn undefined() -> Exception {
    Exception::with_default_message(ExceptionKind::InvalidOperationException)
}

/// Without recursion, as documents may be nested deep.
fn deep_equals((a_data, a): (&Data, usize), (b_data, b): (&Data, usize)) -> bool {
    let mut left = Vec::new();
    // Compares two values, and leaves arrays and objects for later.
    let compare = |a: usize, b: usize, left: &mut Vec<(usize, usize)>| {
        let (a_row, b_row) = (a_data.row(a), b_data.row(b));
        if a_row.token_type() != b_row.token_type() {
            return false;
        }
        match a_row.token_type() {
            JsonTokenType::Number => number::are_equal(a_data.text(a_row), b_data.text(b_row)),
            JsonTokenType::String => a_data.string_key(a_row) == b_data.string_key(b_row),
            JsonTokenType::StartArray | JsonTokenType::StartObject => {
                left.push((a, b));
                a_row.length() == b_row.length()
            }
            _ => true,
        }
    };
    if !compare(a, b, &mut left) {
        return false;
    }
    while let Some((a, b)) = left.pop() {
        match a_data.row(a).token_type() {
            JsonTokenType::StartArray => {
                if !a_data.children(a).zip(b_data.children(b)).all(|(a, b)| compare(a, b, &mut left)) {
                    return false;
                }
            }
            JsonTokenType::StartObject => {
                let (mut a_values, mut b_values) = (a_data.children(a), b_data.children(b));
                // Usually the order is the same.
                let mut differ = None;
                for (a, b) in a_values.by_ref().zip(b_values.by_ref()) {
                    if a_data.name_key(a) != b_data.name_key(b) {
                        differ = Some((a, b));
                        break;
                    }
                    if !compare(a, b, &mut left) {
                        return false;
                    }
                }
                let Some((a, b)) = differ else { continue };
                let mut by_name: HashMap<_, VecDeque<usize>> = HashMap::new();
                for b in std::iter::once(b).chain(b_values) {
                    by_name.entry(b_data.name_key(b)).or_default().push_back(b);
                }
                for a in std::iter::once(a).chain(a_values) {
                    let b = by_name.get_mut(&a_data.name_key(a)).and_then(VecDeque::pop_front);
                    if !b.is_some_and(|b| compare(a, b, &mut left)) {
                        return false;
                    }
                }
            }
            _ => {}
        }
    }
    true
}

impl PartialEq for JsonElement {
    fn eq(&self, other: &Self) -> bool {
        self.deep_equals(other)
    }
}

impl Eq for JsonElement {}

/// `ToString()`: the characters of a string, nothing for `null` and
/// [`Undefined`](JsonValueKind::Undefined), `True` or `False`, and the JSON
/// text of all others. A string with half of a surrogate pair is shown with
/// its escape sequences.
impl fmt::Display for JsonElement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Some((data, index)) = self.parts() else { return Ok(()) };
        let row = data.row(index);
        match row.token_type() {
            JsonTokenType::Null => Ok(()),
            JsonTokenType::True => f.pad("True"),
            JsonTokenType::False => f.pad("False"),
            JsonTokenType::String => f.pad(&data.string_key(row).unwrap_or_else(Cow::Borrowed)),
            _ => f.pad(data.raw_text(index)),
        }
    }
}

/// The kind of the value and its JSON text.
impl fmt::Debug for JsonElement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.parts() {
            Some((data, index)) => write!(f, "{:?}({})", self.value_kind(), data.raw_text(index)),
            None => f.write_str("Undefined"),
        }
    }
}

/// `JsonProperty`: a property of an object, from
/// [`JsonElement::enumerate_object`].
#[derive(Clone)]
pub struct JsonProperty {
    value: JsonElement,
}

/// Whether the names and values are the same.
impl PartialEq for JsonProperty {
    fn eq(&self, other: &Self) -> bool {
        match (self.parts(), other.parts()) {
            (Ok((a_data, a)), Ok((b_data, b))) => a_data.name_key(a) == b_data.name_key(b) && self.value == other.value,
            _ => false,
        }
    }
}

impl Eq for JsonProperty {}

impl JsonProperty {
    fn parts(&self) -> Result<(&Data, usize)> {
        self.value.parts().ok_or_else(undefined)
    }

    /// `Name`. Fails if it has half of a surrogate pair. Use
    /// [`name_equals`](Self::name_equals) to only compare it.
    pub fn name(&self) -> Result<Cow<'_, str>> {
        let (data, index) = self.parts()?;
        data.string(data.row(index - 1))
    }

    /// `Value`
    pub fn value(&self) -> &JsonElement {
        &self.value
    }

    /// The value, without cloning it.
    pub fn into_value(self) -> JsonElement {
        self.value
    }

    /// `NameEquals(text)`
    pub fn name_equals(&self, text: &str) -> bool {
        self.parts().is_ok_and(|(data, index)| data.text_equals(data.row(index - 1), text))
    }

    /// `WriteTo(writer)`: writes the name and the value.
    pub fn write_to<W: Write>(&self, writer: &mut Utf8JsonWriter<W>) -> Result<()> {
        let (data, index) = self.parts()?;
        data.write_row(data.row(index - 1), writer)?;
        data.write_to(index, writer)
    }
}

/// `ToString()`: the JSON text of the property.
impl fmt::Display for JsonProperty {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.parts().map_or(Ok(()), |(data, index)| f.pad(data.property_raw_text(index)))
    }
}

impl fmt::Debug for JsonProperty {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "JsonProperty({self})")
    }
}

macro_rules! enumerators {
    ($($(#[$doc:meta])* $name:ident: $item:ty, $new:expr;)*) => {$(
        $(#[$doc])*
        #[derive(Clone)]
        pub struct $name {
            data: Arc<Data>,
            cursor: Cursor,
        }

        impl Iterator for $name {
            type Item = $item;

            #[inline]
            fn next(&mut self) -> Option<$item> {
                let index = self.cursor.next(&self.data)?;
                Some($new(JsonElement::new(Arc::clone(&self.data), index)))
            }

            fn size_hint(&self) -> (usize, Option<usize>) {
                (self.cursor.remaining(), Some(self.cursor.remaining()))
            }
        }

        impl ExactSizeIterator for $name {}
        impl FusedIterator for $name {}

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_struct(stringify!($name)).field("remaining", &self.cursor.remaining()).finish_non_exhaustive()
            }
        }
    )*};
}

enumerators! {
    /// `JsonElement.ArrayEnumerator`: the elements of an array.
    ArrayEnumerator: JsonElement, |value| value;
    /// `JsonElement.ObjectEnumerator`: the properties of an object.
    ObjectEnumerator: JsonProperty, |value| JsonProperty { value };
}
