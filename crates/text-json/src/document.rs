//! `JsonDocument`, and the rows it is made of.

use crate::exception::reader_exception;
use crate::scan::{self, Syntax};
use crate::serializer::BYTE_ORDER_MARK;
#[cfg(feature = "threading")]
use crate::serializer_async::read_to_end;
use crate::{
    JsonCommentHandling, JsonElement, JsonReaderOptions, JsonTokenType, Utf8JsonReader, Utf8JsonWriter, error,
};
#[cfg(feature = "threading")]
use rustnet_io::{IoFuture, Stream};
use rustnet_system::{Exception, Result};
use std::borrow::Cow;
use std::collections::HashSet;
use std::fmt;
use std::io::{Read, Write};
use std::sync::Arc;

/// `JsonDocumentOptions`: what a [`JsonDocument`] accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JsonDocumentOptions {
    /// `CommentHandling`: whether comments are an error, as by default, or
    /// skipped. A document can't keep them.
    pub comment_handling: JsonCommentHandling,
    /// `AllowTrailingCommas`: accepts `[1, 2, ]`.
    pub allow_trailing_commas: bool,
    /// `AllowDuplicateProperties`: whether an object may have two properties
    /// of the same name, as by default. The last one is found by its name.
    pub allow_duplicate_properties: bool,
    /// `MaxDepth`: how deep arrays and objects may be nested. 0 stands for
    /// 64.
    pub max_depth: usize,
}

impl JsonDocumentOptions {
    /// .NET checks this when it is set.
    fn check(&self) -> Result<()> {
        if self.comment_handling == JsonCommentHandling::Allow {
            return Err(Exception::argument_out_of_range(
                "comment_handling",
                "Comments cannot be stored in a JsonDocument, only the Skip and Disallow comment handling modes are \
                 supported.",
            ));
        }
        Ok(())
    }
}

impl Default for JsonDocumentOptions {
    fn default() -> Self {
        Self {
            comment_handling: JsonCommentHandling::Disallow,
            allow_trailing_commas: false,
            allow_duplicate_properties: true,
            max_depth: 0,
        }
    }
}

impl JsonDocumentOptions {
    fn reader_options(&self) -> JsonReaderOptions {
        JsonReaderOptions {
            comment_handling: self.comment_handling,
            allow_trailing_commas: self.allow_trailing_commas,
            max_depth: self.max_depth,
            allow_multiple_values: false,
        }
    }
}

/// `DbRow`: a token. 12 bytes, as there is one for each value and name.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Row {
    /// Where the token starts in the text, after the quote of a string.
    location: u32,
    /// The length of the token, or how many values the array or object has.
    /// The highest bit is the flag.
    length: u32,
    /// The highest four bits are the type, the others how many rows the value
    /// has.
    type_and_rows: u32,
}

const FLAG: u32 = 1 << 31;
const ROWS_BITS: u32 = 28;
const MAX_ROWS: usize = (1 << ROWS_BITS) - 1;

impl Row {
    fn new(token_type: JsonTokenType, location: usize, length: usize) -> Self {
        // `parse` checks that the text is short enough.
        let mut row = Self { location: location as u32, length: length as u32, type_and_rows: 1 };
        row.type_and_rows |= (token_type as u32) << ROWS_BITS;
        row
    }

    #[inline]
    pub(crate) fn token_type(self) -> JsonTokenType {
        const TYPES: [JsonTokenType; 16] = {
            let mut types = [JsonTokenType::None; 16];
            types[JsonTokenType::StartObject as usize] = JsonTokenType::StartObject;
            types[JsonTokenType::EndObject as usize] = JsonTokenType::EndObject;
            types[JsonTokenType::StartArray as usize] = JsonTokenType::StartArray;
            types[JsonTokenType::EndArray as usize] = JsonTokenType::EndArray;
            types[JsonTokenType::PropertyName as usize] = JsonTokenType::PropertyName;
            types[JsonTokenType::String as usize] = JsonTokenType::String;
            types[JsonTokenType::Number as usize] = JsonTokenType::Number;
            types[JsonTokenType::True as usize] = JsonTokenType::True;
            types[JsonTokenType::False as usize] = JsonTokenType::False;
            types[JsonTokenType::Null as usize] = JsonTokenType::Null;
            types
        };
        TYPES[(self.type_and_rows >> ROWS_BITS) as usize]
    }

    #[inline]
    pub(crate) fn length(self) -> usize {
        (self.length & !FLAG) as usize
    }

    /// Of a string or name, whether it has escape sequences. Of an array,
    /// whether it has other arrays or objects in it.
    #[inline]
    fn has_flag(self) -> bool {
        self.length & FLAG != 0
    }

    /// How many rows the value has. The same at its end, to go backwards.
    #[inline]
    pub(crate) fn rows(self) -> usize {
        self.type_and_rows as usize & MAX_ROWS
    }

    fn set_rows(&mut self, rows: usize) {
        self.type_and_rows = self.type_and_rows & !(MAX_ROWS as u32) | rows as u32;
    }
}

/// A JSON text and its tokens. The name of a property is right before its
/// value.
pub(crate) struct Data {
    json: String,
    rows: Vec<Row>,
}

/// The first buffer for a stream, which grows.
#[cfg(feature = "threading")]
const READ_SIZE: usize = 4096;

/// For text that is known to be valid.
pub(crate) const VALID: JsonReaderOptions = JsonReaderOptions {
    comment_handling: JsonCommentHandling::Skip,
    allow_trailing_commas: true,
    allow_multiple_values: false,
    max_depth: usize::MAX,
};

#[cold]
fn too_large() -> Exception {
    Exception::argument("json", "The JSON value is too large and not supported.")
}

impl Data {
    /// Reads one value.
    pub(crate) fn parse(json: String, options: JsonReaderOptions) -> Result<Self> {
        if json.len() >= FLAG as usize {
            return Err(too_large());
        }
        let mut rows: Vec<Row> = Vec::with_capacity((json.len() / 8 + 1).min(1 << 14));
        // The rows of the open arrays and objects.
        let mut open: Vec<usize> = Vec::new();
        let mut reader = Utf8JsonReader::with_options(&json, options);
        while reader.read()? {
            let token_type = reader.token_type();
            let is_end = matches!(token_type, JsonTokenType::EndObject | JsonTokenType::EndArray);
            let value = reader.value_range();
            let mut row = Row::new(token_type, value.start, value.len());
            if is_end {
                let start = open.pop().unwrap_or_default();
                let count = rows.len() + 1 - start;
                if count > MAX_ROWS {
                    return Err(too_large());
                }
                rows[start].set_rows(count);
                row.set_rows(count);
            } else if token_type == JsonTokenType::PropertyName {
                row.length |= u32::from(reader.value_is_escaped()) << 31;
            } else {
                if let Some(parent) = open.last() {
                    let parent = &mut rows[*parent];
                    parent.length += 1;
                    if token_type.is_start() {
                        parent.length |= FLAG;
                    }
                }
                if token_type.is_start() {
                    open.push(rows.len());
                    row.length = 0;
                } else {
                    row.length |= u32::from(reader.value_is_escaped()) << 31;
                }
            }
            rows.push(row);
        }
        rows.shrink_to_fit();
        Ok(Self { json, rows })
    }

    /// Text that is known to be valid.
    pub(crate) fn parse_valid(json: String) -> Result<Self> {
        Self::parse(json, VALID)
    }

    fn parse_utf8(json: Vec<u8>, options: &JsonDocumentOptions) -> Result<Self> {
        options.check()?;
        let json = String::from_utf8(json).map_err(|error| {
            let position = error.utf8_error().valid_up_to();
            let (line, byte) = error::line_and_byte(error.as_bytes(), position);
            reader_exception("The JSON text is not valid UTF-8.", line as u64, byte as u64)
        })?;
        let data = Self::parse(json, options.reader_options())?;
        if !options.allow_duplicate_properties {
            data.check_duplicates()?;
        }
        Ok(data)
    }

    pub(crate) fn check_duplicates(&self) -> Result<()> {
        match self.duplicate() {
            None => Ok(()),
            Some(name) => Err(Exception::of_kind(
                rustnet_system::ExceptionKind::JsonException,
                format!("{}.", duplicate_message(&name)),
            )),
        }
    }

    /// The name of a property that comes twice in its object.
    pub(crate) fn duplicate(&self) -> Option<Cow<'_, str>> {
        for (index, row) in self.rows.iter().enumerate() {
            if row.token_type() != JsonTokenType::StartObject || row.length() < 2 {
                continue;
            }
            let mut names = HashSet::with_capacity(row.length());
            for value in self.children(index) {
                let name = self.name_key(value);
                if !names.insert(name.clone()) {
                    return Some(name.unwrap_or_else(Cow::Borrowed));
                }
            }
        }
        None
    }

    #[inline]
    pub(crate) fn row(&self, index: usize) -> Row {
        self.rows[index]
    }

    /// The text of a token, without quotes.
    #[inline]
    pub(crate) fn text(&self, row: Row) -> &str {
        let start = row.location as usize;
        &self.json[start..start + row.length()]
    }

    /// The JSON text of a value.
    pub(crate) fn raw_text(&self, index: usize) -> &str {
        let row = self.row(index);
        let start = row.location as usize;
        match row.token_type() {
            JsonTokenType::String | JsonTokenType::PropertyName => &self.json[start - 1..start + row.length() + 1],
            token_type if token_type.is_start() => {
                let end = self.row(index + row.rows() - 1);
                &self.json[start..end.location as usize + 1]
            }
            _ => self.text(row),
        }
    }

    /// The JSON text of a property.
    pub(crate) fn property_raw_text(&self, value: usize) -> &str {
        let start = self.row(value - 1).location as usize - 1;
        let raw_value = self.raw_text(value);
        let value_start =
            self.row(value).location as usize - usize::from(self.row(value).token_type() == JsonTokenType::String);
        &self.json[start..value_start + raw_value.len()]
    }

    /// The characters of a string or name.
    pub(crate) fn string(&self, row: Row) -> Result<Cow<'_, str>> {
        let text = self.text(row);
        if !row.has_flag() {
            return Ok(Cow::Borrowed(text));
        }
        scan::unescape(text).map(Cow::Owned).map_err(|error| Exception::invalid_operation(error.to_string()))
    }

    /// Whether a string or name has these characters.
    #[inline]
    pub(crate) fn text_equals(&self, row: Row, other: &str) -> bool {
        let text = self.text(row);
        if !row.has_flag() {
            return text == other;
        }
        self.escaped_equals(text, other)
    }

    fn escaped_equals(&self, text: &str, other: &str) -> bool {
        // An escape sequence has at most six bytes for one.
        (text.len() / 6..=text.len()).contains(&other.len()) && scan::unescape(text).is_ok_and(|text| text == other)
    }

    /// Identifies the name of a property. A name with half of a surrogate
    /// pair has no characters, only its text.
    pub(crate) fn name_key(&self, value: usize) -> std::result::Result<Cow<'_, str>, &str> {
        self.string_key(self.row(value - 1))
    }

    pub(crate) fn string_key(&self, row: Row) -> std::result::Result<Cow<'_, str>, &str> {
        self.string(row).map_err(|_| self.text(row))
    }

    /// The rows of the values in an array or object.
    #[inline]
    pub(crate) fn children(&self, index: usize) -> Children<'_> {
        let row = self.row(index);
        let is_object = row.token_type() == JsonTokenType::StartObject;
        Children { data: self, cursor: Cursor::new(index, row, is_object) }
    }

    /// The row of an element of an array.
    pub(crate) fn element(&self, array: usize, index: usize) -> Option<usize> {
        let row = self.row(array);
        if index >= row.length() {
            return None;
        }
        if row.has_flag() { self.children(array).nth(index) } else { Some(array + 1 + index) }
    }

    /// The row of the value of the last property of this name.
    pub(crate) fn property(&self, object: usize, name: &str) -> Option<usize> {
        let mut last = object + self.row(object).rows() - 2;
        while last > object {
            // From the end of the value to its start.
            let value = last + 1 - self.row(last).rows();
            if self.text_equals(self.row(value - 1), name) {
                return Some(value);
            }
            last = value - 2;
        }
        None
    }

    /// A copy of a value alone.
    pub(crate) fn detach(&self, index: usize) -> Self {
        let json = self.raw_text(index).to_owned();
        let first = self.row(index);
        let offset = first.location - u32::from(first.token_type() == JsonTokenType::String);
        let rows = self.rows[index..index + first.rows()].iter();
        let rows = rows.map(|row| Row { location: row.location - offset, ..*row }).collect();
        Self { json, rows }
    }

    pub(crate) fn write_to<W: Write>(&self, index: usize, writer: &mut Utf8JsonWriter<W>) -> Result<()> {
        for row in &self.rows[index..index + self.row(index).rows()] {
            self.write_row(*row, writer)?;
        }
        Ok(())
    }

    pub(crate) fn write_row<W: Write>(&self, row: Row, writer: &mut Utf8JsonWriter<W>) -> Result<()> {
        match row.token_type() {
            JsonTokenType::StartObject => writer.write_start_object(),
            JsonTokenType::EndObject => writer.write_end_object(),
            JsonTokenType::StartArray => writer.write_start_array(),
            JsonTokenType::EndArray => writer.write_end_array(),
            JsonTokenType::PropertyName => writer.write_property_name(&self.string(row)?),
            JsonTokenType::String => writer.write_string_value(self.string(row)?),
            JsonTokenType::Number => writer.write_number_text(self.text(row)),
            JsonTokenType::True => writer.write_boolean_value(true),
            JsonTokenType::False => writer.write_boolean_value(false),
            JsonTokenType::Null => writer.write_null_value(),
            JsonTokenType::None | JsonTokenType::Comment => Ok(()),
        }
    }
}

/// .NET shows the start of the name only.
pub(crate) fn duplicate_message(name: &str) -> String {
    let mut shown: String = name.chars().take(15).collect();
    if shown.len() < name.len() {
        shown.push_str("...");
    }
    format!("Duplicate property '{shown}' encountered during deserialization")
}

/// Goes through the values in an array or object.
#[derive(Clone, Copy)]
pub(crate) struct Cursor {
    /// The row of the next value.
    next: usize,
    remaining: usize,
    is_object: bool,
}

impl Cursor {
    pub(crate) fn new(index: usize, row: Row, is_object: bool) -> Self {
        Self { next: index + 1 + usize::from(is_object), remaining: row.length(), is_object }
    }

    #[inline]
    pub(crate) fn next(&mut self, data: &Data) -> Option<usize> {
        self.remaining = self.remaining.checked_sub(1)?;
        let value = self.next;
        self.next += data.row(value).rows() + usize::from(self.is_object);
        Some(value)
    }

    pub(crate) fn remaining(&self) -> usize {
        self.remaining
    }
}

pub(crate) struct Children<'a> {
    data: &'a Data,
    cursor: Cursor,
}

impl Iterator for Children<'_> {
    type Item = usize;

    #[inline]
    fn next(&mut self) -> Option<usize> {
        self.cursor.next(self.data)
    }
}

/// `JsonDocument`: the values of a JSON text, to look at without a type for
/// them.
///
/// ```
/// use rustnet_text_json::JsonDocument;
///
/// let document = JsonDocument::parse(r#"{"name": "Ada", "languages": [{"name": "Rust", "year": 2015}]}"#)?;
/// let root = document.root_element();
/// assert_eq!(root.get_property("name")?.get_string()?.as_deref(), Some("Ada"));
/// for language in root.get_property("languages")?.enumerate_array()? {
///     assert_eq!(language.get_property("year")?.get_int32()?, 2015);
/// }
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
///
/// It has a copy of the text and 12 bytes for each token in it. The text is
/// checked at once, and values are converted when you ask for them.
///
/// There is no `Dispose`: the memory is freed with the document and the last
/// [`JsonElement`] of it.
#[derive(Clone, PartialEq, Eq)]
pub struct JsonDocument {
    root: JsonElement,
}

impl JsonDocument {
    pub(crate) fn from_data(data: Data) -> Self {
        Self { root: JsonElement::new(Arc::new(data), 0) }
    }

    pub(crate) fn from_element(root: JsonElement) -> Self {
        Self { root }
    }

    /// `JsonDocument.Parse(json)`. Doesn't copy a `String`. Fails with
    /// `JsonException` if the text isn't valid JSON.
    pub fn parse(json: impl Into<String>) -> Result<Self> {
        Self::parse_with_options(json, &JsonDocumentOptions::default())
    }

    /// `JsonDocument.Parse(json, options)`
    pub fn parse_with_options(json: impl Into<String>, options: &JsonDocumentOptions) -> Result<Self> {
        Self::parse_utf8_bytes_with_options(json.into(), options)
    }

    /// `JsonDocument.Parse(utf8Json)`. Doesn't copy a `Vec<u8>`.
    pub fn parse_utf8_bytes(utf8_json: impl Into<Vec<u8>>) -> Result<Self> {
        Self::parse_utf8_bytes_with_options(utf8_json, &JsonDocumentOptions::default())
    }

    /// `JsonDocument.Parse(utf8Json, options)`
    pub fn parse_utf8_bytes_with_options(utf8_json: impl Into<Vec<u8>>, options: &JsonDocumentOptions) -> Result<Self> {
        Data::parse_utf8(utf8_json.into(), options).map(Self::from_data)
    }

    /// `JsonDocument.Parse(stream)`: reads all of a file, a stream or another
    /// [`Read`]. Skips a byte order mark, unlike the others.
    pub fn parse_stream(utf8_json: impl Read) -> Result<Self> {
        Self::parse_stream_with_options(utf8_json, &JsonDocumentOptions::default())
    }

    /// `JsonDocument.Parse(stream, options)`
    pub fn parse_stream_with_options(mut utf8_json: impl Read, options: &JsonDocumentOptions) -> Result<Self> {
        options.check()?;
        let mut json = Vec::new();
        utf8_json.read_to_end(&mut json)?;
        Self::parse_drained(json, options)
    }

    /// `JsonDocument.ParseAsync(utf8Json)`: reads all of a stream of
    /// `rustnet-io`. Skips a byte order mark. Needs the feature `threading`.
    /// For the overload with a `CancellationToken`, add `.with_token(&token)`.
    ///
    /// ```
    /// use rustnet_io::MemoryStream;
    /// use rustnet_text_json::JsonDocument;
    ///
    /// # rustnet_threading::Task::run(async {
    /// let mut stream = MemoryStream::from(&br#"{"id":7}"#[..]);
    /// let document = JsonDocument::parse_async(&mut stream).await?;
    /// assert_eq!(document.root_element().get_property("id")?.get_int32()?, 7);
    /// # Ok(()) }).result().unwrap();
    /// ```
    #[cfg(feature = "threading")]
    pub fn parse_async(utf8_json: &mut (impl Stream + ?Sized)) -> IoFuture<'_, Self> {
        Self::parse_async_with_options(utf8_json, &JsonDocumentOptions::default())
    }

    /// `JsonDocument.ParseAsync(utf8Json, options)`
    #[cfg(feature = "threading")]
    pub fn parse_async_with_options<'a>(
        utf8_json: &'a mut (impl Stream + ?Sized),
        options: &JsonDocumentOptions,
    ) -> IoFuture<'a, Self> {
        if let Err(error) = options.check() {
            return IoFuture::from_exception(error);
        }
        let options = *options;
        IoFuture::new(async move { Self::parse_drained(read_to_end(utf8_json, READ_SIZE).await?, &options) })
    }

    /// Text that was read from a stream.
    fn parse_drained(mut json: Vec<u8>, options: &JsonDocumentOptions) -> Result<Self> {
        if json.starts_with(BYTE_ORDER_MARK) {
            json.drain(..BYTE_ORDER_MARK.len());
        }
        Self::parse_utf8_bytes_with_options(json, options)
    }

    /// `JsonDocument.ParseValue(ref reader)`: the value that starts at the
    /// token of the reader, or the next one if nothing or the name of a
    /// property was read. The reader then is at the end of the value. If this
    /// fails, it stays where it was.
    pub fn parse_value(reader: &mut Utf8JsonReader<'_>) -> Result<Self> {
        let before = reader.clone();
        match Self::try_parse_value(reader)? {
            Some(document) => Ok(document),
            None => Err(before.exception(&Syntax::NoTokens, before.bytes_consumed())),
        }
    }

    /// `JsonDocument.TryParseValue(ref reader, out document)`: `None` if the
    /// value isn't complete in this block. Fails if it isn't valid.
    pub fn try_parse_value(reader: &mut Utf8JsonReader<'_>) -> Result<Option<Self>> {
        let options = reader.options();
        if options.comment_handling == JsonCommentHandling::Allow {
            return Err(Exception::argument(
                "reader",
                "Comments cannot be stored in a JsonDocument, only the Skip and Disallow comment handling modes are \
                 supported.",
            ));
        }
        let before = reader.clone();
        let Some(json) = reader.take_value()? else { return Ok(None) };
        let options = JsonDocumentOptions {
            comment_handling: options.comment_handling,
            allow_trailing_commas: options.allow_trailing_commas,
            allow_duplicate_properties: true,
            max_depth: options.max_depth,
        };
        match Self::parse_utf8_bytes_with_options(json, &options) {
            Ok(document) => Ok(Some(document)),
            Err(error) => {
                *reader = before;
                Err(error)
            }
        }
    }

    /// `RootElement`
    pub fn root_element(&self) -> JsonElement {
        self.root.clone()
    }

    /// `WriteTo(writer)`
    pub fn write_to<W: Write>(&self, writer: &mut Utf8JsonWriter<W>) -> Result<()> {
        self.root.write_to(writer)
    }
}

/// The JSON text of the document.
impl fmt::Debug for JsonDocument {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("JsonDocument").field(&self.root).finish()
    }
}
