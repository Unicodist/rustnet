//! `Utf8JsonWriter`.

use crate::error::{Error, NON_FINITE_FLOAT};
use crate::number::{Float, append_float};
use crate::options::check_indentation;
use crate::scan::Syntax;
use crate::ser::{self, Serializer};
use crate::token::Containers;
use crate::{JavaScriptEncoder, JsonEncodedText, JsonSerializerOptions, JsonTokenType, Utf8JsonReader};
#[cfg(feature = "threading")]
use rustnet_io::{IoFuture, Stream};
use rustnet_system::{
    Convert, DateTime, DateTimeOffset, Decimal, Environment, Exception, ExceptionKind, Guid, IDisposable, Result,
};
#[cfg(feature = "threading")]
use rustnet_system::{DisposeAsyncFuture, IAsyncDisposable};
use serde::Serialize;
use std::borrow::Cow;
use std::fmt;
use std::io::Write;

/// `JsonWriterOptions`: how a [`Utf8JsonWriter`] writes.
///
/// ```
/// use rustnet_text_json::{JsonWriterOptions, Utf8JsonWriter};
///
/// let options = JsonWriterOptions { indented: true, new_line: "\n", ..Default::default() };
/// let mut writer = Utf8JsonWriter::with_options(Vec::new(), options)?;
/// writer.write_start_array()?;
/// writer.write_number_value(1)?;
/// writer.write_end_array()?;
/// assert_eq!(writer.into_inner()?, b"[\n  1\n]");
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JsonWriterOptions {
    /// `Encoder`: which characters are escaped in strings.
    pub encoder: JavaScriptEncoder,
    /// `Indented`: writes each value on a line of its own.
    pub indented: bool,
    /// `IndentCharacter`: a space (the default) or a tab.
    pub indent_character: char,
    /// `IndentSize`: how many of them for each level, 2 by default and at
    /// most 127.
    pub indent_size: usize,
    /// `NewLine`: `"\n"` or `"\r\n"`, by default the one of the operating
    /// system.
    pub new_line: &'static str,
    /// `MaxDepth`: how deep arrays and objects may be nested. 0 stands for
    /// 1000.
    pub max_depth: usize,
    /// `SkipValidation`: doesn't check that the calls make valid JSON. The
    /// checks cost little.
    pub skip_validation: bool,
}

impl Default for JsonWriterOptions {
    fn default() -> Self {
        Self {
            encoder: JavaScriptEncoder::DEFAULT,
            indented: false,
            indent_character: ' ',
            indent_size: 2,
            new_line: Environment::NEW_LINE,
            max_depth: 0,
            skip_validation: false,
        }
    }
}

impl JsonWriterOptions {
    pub(crate) fn effective_max_depth(&self) -> usize {
        if self.max_depth == 0 { 1000 } else { self.max_depth }
    }
}

mod sealed {
    use super::*;

    pub trait Name {
        /// Appends the escaped name.
        fn append(&self, encoder: JavaScriptEncoder, out: &mut String);
    }

    pub trait StringValue {
        /// Appends the JSON string or `null`.
        fn append(&self, encoder: JavaScriptEncoder, out: &mut String) -> JsonTokenType;
    }

    pub trait NumberValue {
        fn check(&self) -> Result<()> {
            Ok(())
        }

        fn append(&self, out: &mut String);
    }
}

/// What can be the name of a property: a string or a [`JsonEncodedText`].
pub trait JsonPropertyName: sealed::Name {}

/// What [`Utf8JsonWriter::write_string`] accepts: strings, `char`,
/// [`JsonEncodedText`], `DateTime`, `DateTimeOffset`, `Guid`, and an `Option`
/// of them, where `None` is `null`.
pub trait JsonStringValue: sealed::StringValue {}

/// What [`Utf8JsonWriter::write_number`] accepts: integers, floats and
/// `Decimal`.
pub trait JsonNumberValue: sealed::NumberValue {}

impl<T: sealed::Name + ?Sized> JsonPropertyName for T {}
impl<T: sealed::StringValue + ?Sized> JsonStringValue for T {}
impl<T: sealed::NumberValue + ?Sized> JsonNumberValue for T {}

impl sealed::Name for str {
    #[inline]
    fn append(&self, encoder: JavaScriptEncoder, out: &mut String) {
        encoder.append(self, out);
    }
}

impl sealed::Name for String {
    #[inline]
    fn append(&self, encoder: JavaScriptEncoder, out: &mut String) {
        encoder.append(self, out);
    }
}

impl sealed::Name for Cow<'_, str> {
    fn append(&self, encoder: JavaScriptEncoder, out: &mut String) {
        encoder.append(self, out);
    }
}

impl sealed::Name for JsonEncodedText {
    #[inline]
    fn append(&self, _: JavaScriptEncoder, out: &mut String) {
        out.push_str(self.value());
    }
}

impl<T: sealed::Name + ?Sized> sealed::Name for &T {
    #[inline]
    fn append(&self, encoder: JavaScriptEncoder, out: &mut String) {
        (**self).append(encoder, out);
    }
}

macro_rules! texts {
    ($($t:ty),*) => {$(
        impl sealed::StringValue for $t {
            #[inline]
            fn append(&self, encoder: JavaScriptEncoder, out: &mut String) -> JsonTokenType {
                out.push('"');
                sealed::Name::append(self, encoder, out);
                out.push('"');
                JsonTokenType::String
            }
        }
    )*};
}

texts!(str, String, Cow<'_, str>, JsonEncodedText);

impl sealed::StringValue for char {
    fn append(&self, encoder: JavaScriptEncoder, out: &mut String) -> JsonTokenType {
        sealed::StringValue::append(&*self.encode_utf8(&mut [0; 4]), encoder, out)
    }
}

macro_rules! value_types {
    ($($t:ty),*) => {$(
        impl sealed::StringValue for $t {
            fn append(&self, _: JavaScriptEncoder, out: &mut String) -> JsonTokenType {
                ser::append(self, out);
                JsonTokenType::String
            }
        }
    )*};
}

value_types!(DateTime, DateTimeOffset, Guid);

impl<T: sealed::StringValue> sealed::StringValue for Option<T> {
    fn append(&self, encoder: JavaScriptEncoder, out: &mut String) -> JsonTokenType {
        match self {
            Some(value) => value.append(encoder, out),
            None => {
                out.push_str("null");
                JsonTokenType::Null
            }
        }
    }
}

impl<T: sealed::StringValue + ?Sized> sealed::StringValue for &T {
    #[inline]
    fn append(&self, encoder: JavaScriptEncoder, out: &mut String) -> JsonTokenType {
        (**self).append(encoder, out)
    }
}

macro_rules! integers {
    ($($t:ty),*) => {$(
        impl sealed::NumberValue for $t {
            #[inline]
            fn append(&self, out: &mut String) {
                out.push_str(itoa::Buffer::new().format(*self));
            }
        }
    )*};
}

integers!(i8, i16, i32, i64, i128, isize, u8, u16, u32, u64, u128, usize);

macro_rules! floats {
    ($($t:ty),*) => {$(
        impl sealed::NumberValue for $t {
            fn check(&self) -> Result<()> {
                if Float::is_finite(*self) {
                    return Ok(());
                }
                Err(Exception::of_kind(ExceptionKind::ArgumentException, NON_FINITE_FLOAT))
            }

            fn append(&self, out: &mut String) {
                append_float(*self, out);
            }
        }
    )*};
}

floats!(f32, f64);

impl sealed::NumberValue for Decimal {
    fn append(&self, out: &mut String) {
        ser::append(self, out);
    }
}

impl<T: sealed::NumberValue + ?Sized> sealed::NumberValue for &T {
    fn check(&self) -> Result<()> {
        (**self).check()
    }

    #[inline]
    fn append(&self, out: &mut String) {
        (**self).append(out);
    }
}

/// What the segments of an unfinished string are made of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Segments {
    Utf8,
    Utf16,
    Base64,
}

impl Segments {
    fn name(self) -> &'static str {
        match self {
            Self::Utf8 => "UTF-8",
            Self::Utf16 => "UTF-16",
            Self::Base64 => "Base64",
        }
    }
}

/// `Utf8JsonWriter`: writes JSON text token by token, and checks that the
/// calls make valid JSON.
///
/// It writes to any [`std::io::Write`]: a `Vec<u8>`, a `&mut Vec<u8>`, a file
/// or a `rustnet` stream.
///
/// ```
/// use rustnet_text_json::Utf8JsonWriter;
///
/// let mut writer = Utf8JsonWriter::new(Vec::new());
/// writer.write_start_object()?;
/// writer.write_string("name", "Ada")?;
/// writer.write_number("born", 1815)?;
/// writer.write_start_array_with_name("tags")?;
/// writer.write_string_value("math")?;
/// writer.write_null_value()?;
/// writer.write_end_array()?;
/// writer.write_end_object()?;
/// let json = writer.into_inner()?;
/// assert_eq!(json, br#"{"name":"Ada","born":1815,"tags":["math",null]}"#);
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
///
/// As with a .NET `Stream`, the text is kept in memory until
/// [`flush`](Self::flush). Call it now and then for a long text, and at the
/// end: dropping or disposing the writer flushes too, but can't report an
/// error.
///
/// | .NET | here |
/// |---|---|
/// | `WriteStartArray(name)`, `WriteStartObject(name)` | [`write_start_array_with_name`](Self::write_start_array_with_name), [`write_start_object_with_name`](Self::write_start_object_with_name) |
/// | `WriteStringValueSegment(utf8Value, isFinal)` | [`write_utf8_string_value_segment`](Self::write_utf8_string_value_segment) |
/// | `WriteRawValue(json, skipInputValidation: true)` | [`write_raw_value_unchecked`](Self::write_raw_value_unchecked) |
/// | `Reset(stream)` | [`reset_with_output`](Self::reset_with_output) |
///
/// A call that fails with `InvalidOperationException` or `ArgumentException`
/// writes nothing.
pub struct Utf8JsonWriter<W: Write> {
    /// `None` once the writer is disposed.
    output: Option<W>,
    text: Text,
    bytes_committed: u64,
}

/// All that doesn't depend on the type of the output.
struct Text {
    buffer: String,
    /// How much of the buffer the output has already, after a flush that
    /// failed.
    flushed: usize,
    /// An asynchronous flush is running, or stopped halfway.
    is_flushing: bool,
    options: JsonWriterOptions,
    is_disposed: bool,
    /// Not known with `skip_validation`.
    containers: Containers,
    depth: usize,
    /// The last token that isn't a comment.
    token_type: JsonTokenType,
    needs_comma: bool,
    /// A comment came before the first value, or between a name and its
    /// value.
    comment_before_value: bool,
    segments: Option<Segments>,
    /// The end of the last segment, if it has only a part of a character or
    /// of three bytes.
    partial: [u8; 3],
    partial_len: usize,
}

impl Text {
    fn new(options: JsonWriterOptions) -> Self {
        Self {
            buffer: String::new(),
            flushed: 0,
            is_flushing: false,
            options,
            is_disposed: false,
            containers: Containers::default(),
            depth: 0,
            token_type: JsonTokenType::None,
            needs_comma: false,
            comment_before_value: false,
            segments: None,
            partial: [0; 3],
            partial_len: 0,
        }
    }

    fn reset(&mut self) {
        let mut buffer = std::mem::take(&mut self.buffer);
        buffer.clear();
        *self = Self { buffer, ..Self::new(self.options) };
    }

    #[inline]
    fn can_write_value(&self) -> bool {
        let is_place = self.containers.in_array()
            || self.token_type
                == if self.containers.depth() == 0 { JsonTokenType::None } else { JsonTokenType::PropertyName };
        is_place && self.segments.is_none()
    }

    #[inline]
    fn check_value(&self) -> Result<()> {
        if !self.is_disposed && (self.options.skip_validation || self.can_write_value()) {
            return Ok(());
        }
        Err(self.value_error("a JSON value within an object", "a JSON value"))
    }

    #[cold]
    fn value_error(&self, in_object: &str, at_end: &str) -> Exception {
        if self.is_disposed {
            return disposed();
        }
        if self.segments.is_some() {
            return within_string();
        }
        let token_type = self.token_type;
        Exception::invalid_operation(if self.containers.depth() > 0 {
            format!("Cannot write {in_object} without a property name. Current token type is '{token_type:?}'.")
        } else {
            format!(
                "Cannot write {at_end} after a single JSON value or outside of an existing closed object/array. \
                 Current token type is '{token_type:?}'."
            )
        })
    }

    #[inline]
    fn check_name(&self) -> Result<()> {
        if !self.is_disposed
            && (self.options.skip_validation
                || self.containers.in_object()
                    && self.token_type != JsonTokenType::PropertyName
                    && self.segments.is_none())
        {
            return Ok(());
        }
        Err(self.name_error())
    }

    #[cold]
    fn name_error(&self) -> Exception {
        if self.is_disposed {
            disposed()
        } else if self.segments.is_some() {
            within_string()
        } else if self.token_type == JsonTokenType::PropertyName {
            Exception::invalid_operation(
                "Cannot write a JSON property name following another property name. A JSON value is missing.",
            )
        } else {
            Exception::invalid_operation(format!(
                "Cannot write a JSON property within an array or as the first JSON token. Current token type is \
                 '{:?}'.",
                self.token_type
            ))
        }
    }

    fn check_depth(&self) -> Result<()> {
        let max_depth = self.options.effective_max_depth();
        if self.depth < max_depth {
            return Ok(());
        }
        Err(Exception::invalid_operation(format!(
            "CurrentDepth ({}) is equal to or larger than the maximum allowed depth of {max_depth}. Cannot write the \
             next JSON object or array.",
            self.depth
        )))
    }

    fn new_line(&mut self) {
        self.buffer.push_str(self.options.new_line);
        self.indentation(self.depth);
    }

    fn indentation(&mut self, depth: usize) {
        let count = depth * self.options.indent_size;
        self.buffer.extend(std::iter::repeat_n(self.options.indent_character, count));
    }

    #[inline]
    fn comma(&mut self) {
        if self.needs_comma {
            self.buffer.push(',');
        }
    }

    /// What comes before a value.
    #[inline]
    fn begin_value(&mut self) {
        self.comma();
        if self.options.indented && !matches!(self.token_type, JsonTokenType::PropertyName | JsonTokenType::None) {
            self.new_line();
        }
    }

    #[inline]
    fn end_value(&mut self, token_type: JsonTokenType) {
        self.needs_comma = true;
        self.token_type = token_type;
    }

    #[inline]
    fn name<N: JsonPropertyName + ?Sized>(&mut self, name: &N) {
        self.comma();
        if self.options.indented && self.token_type != JsonTokenType::None {
            self.new_line();
        }
        self.buffer.push('"');
        name.append(self.options.encoder, &mut self.buffer);
        self.buffer.push_str(if self.options.indented { "\": " } else { "\":" });
        self.needs_comma = false;
        self.token_type = JsonTokenType::PropertyName;
        self.comment_before_value = false;
    }

    fn check_start(&self) -> Result<()> {
        self.check_depth()?;
        if !self.is_disposed && (self.options.skip_validation || self.can_write_value()) {
            return Ok(());
        }
        Err(self.value_error("the start of an object or array", "the start of an object/array"))
    }

    #[inline]
    fn start(&mut self, is_object: bool) {
        self.begin_value();
        if self.options.indented && self.comment_before_value && self.is_before_value() {
            self.new_line();
        }
        self.push_start(is_object);
    }

    fn is_before_value(&self) -> bool {
        matches!(self.token_type, JsonTokenType::PropertyName | JsonTokenType::None)
    }

    #[inline]
    fn push_start(&mut self, is_object: bool) {
        self.buffer.push(if is_object { '{' } else { '[' });
        if !self.options.skip_validation {
            self.containers.push(is_object);
        }
        self.depth += 1;
        self.needs_comma = false;
        self.token_type = if is_object { JsonTokenType::StartObject } else { JsonTokenType::StartArray };
    }

    #[inline]
    fn end(&mut self, is_object: bool) -> Result<()> {
        let bracket = if is_object { '}' } else { ']' };
        if !self.options.skip_validation || self.is_disposed {
            self.check_end(is_object, bracket)?;
            self.containers.pop();
        }
        self.depth = self.depth.saturating_sub(1);
        if self.options.indented && !self.token_type.is_start() {
            self.new_line();
        }
        self.buffer.push(bracket);
        self.end_value(if is_object { JsonTokenType::EndObject } else { JsonTokenType::EndArray });
        Ok(())
    }

    #[inline]
    fn check_end(&self, is_object: bool, bracket: char) -> Result<()> {
        if self.is_disposed {
            return Err(disposed());
        }
        if self.token_type == JsonTokenType::PropertyName {
            return Err(Exception::invalid_operation(format!("'{bracket}' is invalid following a property name.")));
        }
        let is_open = if is_object { self.containers.in_object() } else { self.containers.in_array() };
        if !is_open || self.segments.is_some() {
            return Err(Exception::invalid_operation(format!("'{bracket}' is invalid without a matching open.")));
        }
        Ok(())
    }

    fn comment(&mut self, value: &str) -> Result<()> {
        if self.is_disposed {
            return Err(disposed());
        }
        if value.contains("*/") {
            let message = "Cannot write a comment value which contains the end of comment delimiter.";
            return Err(Exception::of_kind(ExceptionKind::ArgumentException, message));
        }
        if self.segments.is_some() && !self.options.skip_validation {
            return Err(within_string());
        }
        if self.options.indented && (self.token_type != JsonTokenType::None || self.comment_before_value) {
            self.new_line();
        }
        self.buffer.push_str("/*");
        self.buffer.push_str(value);
        self.buffer.push_str("*/");
        self.comment_before_value |= self.is_before_value();
        Ok(())
    }

    /// Goes on with a string of these segments, or starts one.
    fn begin_segment(&mut self, segments: Segments) -> Result<()> {
        if self.segments == Some(segments) && !self.is_disposed {
            return Ok(());
        }
        if let (Some(previous), false) = (self.segments, self.options.skip_validation) {
            return Err(Exception::invalid_operation(format!(
                "Mixing UTF encodings in a single multi-segment JSON string is not supported. The previous segment's \
                 encoding was '{}' and the current segment's encoding is '{}'.",
                previous.name(),
                segments.name()
            )));
        }
        self.check_value()?;
        self.begin_value();
        self.buffer.push('"');
        self.segments = Some(segments);
        self.partial_len = 0;
        Ok(())
    }

    fn end_segment(&mut self, is_final_segment: bool) {
        if is_final_segment {
            self.buffer.push('"');
            self.segments = None;
            self.end_value(JsonTokenType::String);
        }
    }

    fn append(&mut self, text: &str) {
        self.options.encoder.append(text, &mut self.buffer);
    }

    /// Escaped by all encoders, unlike U+FFFD itself.
    fn invalid_utf8(&mut self) {
        self.buffer.push_str("\\uFFFD");
    }

    fn keep_partial(&mut self, bytes: &[u8]) {
        self.partial[..bytes.len()].copy_from_slice(bytes);
        self.partial_len = bytes.len();
    }

    /// Joins the kept bytes with the start of `value`, up to the length of
    /// `buffer`.
    fn join_partial<'b>(&mut self, value: &[u8], buffer: &'b mut [u8]) -> &'b [u8] {
        let kept = std::mem::take(&mut self.partial_len);
        let added = value.len().min(buffer.len() - kept);
        buffer[..kept].copy_from_slice(&self.partial[..kept]);
        buffer[kept..kept + added].copy_from_slice(&value[..added]);
        &buffer[..kept + added]
    }

    fn utf8_segment(&mut self, mut value: &[u8], is_final_segment: bool) {
        let kept = self.partial_len;
        if kept > 0 {
            let mut buffer = [0; 4];
            let joined = self.join_partial(value, &mut buffer);
            match joined.utf8_chunks().next() {
                Some(chunk) if chunk.valid().is_empty() => {
                    if !is_final_segment && is_cut(joined) {
                        self.keep_partial(joined);
                        return;
                    }
                    self.invalid_utf8();
                    value = &value[chunk.invalid().len() - kept..];
                }
                Some(chunk) => {
                    let len = chunk.valid().chars().next().map_or(0, char::len_utf8);
                    self.append(&chunk.valid()[..len]);
                    value = &value[len - kept..];
                }
                None => {}
            }
        }
        for chunk in value.utf8_chunks() {
            self.append(chunk.valid());
            let invalid = chunk.invalid();
            if invalid.is_empty() {
                continue;
            }
            let is_last = invalid.as_ptr_range().end == value.as_ptr_range().end;
            if is_last && !is_final_segment && is_cut(invalid) {
                self.keep_partial(invalid);
            } else {
                self.invalid_utf8();
            }
        }
    }

    fn base64_segment(&mut self, mut value: &[u8], is_final_segment: bool) {
        let kept = self.partial_len;
        if kept > 0 {
            let mut buffer = [0; 3];
            let joined = self.join_partial(value, &mut buffer);
            if joined.len() < 3 && !is_final_segment {
                self.keep_partial(joined);
                return;
            }
            self.buffer.push_str(&Convert::to_base64_string(joined));
            value = &value[joined.len() - kept..];
        }
        if !is_final_segment {
            let (whole, rest) = value.split_at(value.len() - value.len() % 3);
            self.keep_partial(rest);
            value = whole;
        }
        self.buffer.push_str(&Convert::to_base64_string(value));
    }

    fn check_raw_value(&self, json: &str) -> Result<()> {
        self.check_value()?;
        if json.is_empty() {
            return Err(Exception::of_kind(ExceptionKind::ArgumentException, Syntax::NoTokens.to_string()));
        }
        Ok(())
    }

    /// .NET puts it on the line of the value before.
    fn raw_value(&mut self, json: &str, token_type: JsonTokenType) {
        self.comma();
        self.buffer.push_str(json);
        self.end_value(token_type);
    }
}

/// Whether more bytes could make this a character.
fn is_cut(bytes: &[u8]) -> bool {
    std::str::from_utf8(bytes).is_err_and(|error| error.valid_up_to() == 0 && error.error_len().is_none())
}

#[cold]
fn disposed() -> Exception {
    Exception::object_disposed("Utf8JsonWriter")
}

#[cold]
fn incomplete_output() -> Exception {
    Exception::invalid_operation(
        "An asynchronous flush failed or was canceled, so a part of the JSON text may be missing in the output. Call \
         reset to start a new text.",
    )
}

#[cold]
fn within_string() -> Exception {
    Exception::invalid_operation(
        "Writing a JSON property or value before writing the final string value segment is not supported.",
    )
}

impl<W: Write> Utf8JsonWriter<W> {
    /// `new Utf8JsonWriter(utf8Json)`
    pub fn new(output: W) -> Self {
        Self { output: Some(output), text: Text::new(JsonWriterOptions::default()), bytes_committed: 0 }
    }

    /// `new Utf8JsonWriter(utf8Json, options)`. Fails with
    /// `ArgumentOutOfRangeException` if the indentation isn't one that JSON
    /// allows.
    pub fn with_options(output: W, options: JsonWriterOptions) -> Result<Self> {
        check_indentation(options.indent_character, options.indent_size, options.new_line)?;
        Ok(Self { output: Some(output), text: Text::new(options), bytes_committed: 0 })
    }

    /// `Options`
    pub fn options(&self) -> JsonWriterOptions {
        self.text.options
    }

    /// `CurrentDepth`: how many arrays and objects are open.
    pub fn current_depth(&self) -> usize {
        self.text.depth
    }

    /// `BytesPending`: how much has been written since the last flush.
    pub fn bytes_pending(&self) -> usize {
        self.text.buffer.len() - self.text.flushed
    }

    /// `BytesCommitted`: how much has been flushed to the output.
    pub fn bytes_committed(&self) -> u64 {
        self.bytes_committed
    }

    /// `Flush()`: hands what was written so far to the output and flushes it.
    /// If that fails, a later call goes on with what is left.
    pub fn flush(&mut self) -> Result<()> {
        let Some(output) = &mut self.output else { return Err(disposed()) };
        let text = &mut self.text;
        if text.is_flushing {
            return Err(incomplete_output());
        }
        while let Some(rest @ [_, ..]) = text.buffer.as_bytes().get(text.flushed..) {
            match output.write(rest) {
                Ok(0) => return Err(std::io::Error::from(std::io::ErrorKind::WriteZero).into()),
                Ok(count) => {
                    text.flushed += count;
                    self.bytes_committed += count as u64;
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error.into()),
            }
        }
        text.buffer.clear();
        text.flushed = 0;
        Ok(output.flush()?)
    }

    /// Flushes and returns the output.
    pub fn into_inner(mut self) -> Result<W> {
        self.flush()?;
        self.output.take().ok_or_else(disposed)
    }

    /// `Reset()`: starts a new text. What wasn't flushed is lost.
    pub fn reset(&mut self) -> Result<()> {
        if self.output.is_none() {
            return Err(disposed());
        }
        self.text.reset();
        self.bytes_committed = 0;
        Ok(())
    }

    /// `Reset(utf8Json)`: starts a new text in another output, and returns the
    /// one before. What wasn't flushed is lost.
    pub fn reset_with_output(&mut self, output: W) -> Result<W> {
        self.reset()?;
        self.output.replace(output).ok_or_else(disposed)
    }

    /// `WriteStartObject()`: `{`
    pub fn write_start_object(&mut self) -> Result<()> {
        self.text.check_start()?;
        self.text.start(true);
        Ok(())
    }

    /// `WriteStartArray()`: `[`
    pub fn write_start_array(&mut self) -> Result<()> {
        self.text.check_start()?;
        self.text.start(false);
        Ok(())
    }

    /// `WriteStartObject(propertyName)`: `"name":{`
    pub fn write_start_object_with_name<N: JsonPropertyName + ?Sized>(&mut self, name: &N) -> Result<()> {
        self.start_with_name(name, true)
    }

    /// `WriteStartArray(propertyName)`: `"name":[`
    pub fn write_start_array_with_name<N: JsonPropertyName + ?Sized>(&mut self, name: &N) -> Result<()> {
        self.start_with_name(name, false)
    }

    fn start_with_name<N: JsonPropertyName + ?Sized>(&mut self, name: &N, is_object: bool) -> Result<()> {
        self.text.check_depth()?;
        self.text.check_name()?;
        self.text.name(name);
        self.text.push_start(is_object);
        Ok(())
    }

    /// `WriteEndObject()`: `}`
    pub fn write_end_object(&mut self) -> Result<()> {
        self.text.end(true)
    }

    /// `WriteEndArray()`: `]`
    pub fn write_end_array(&mut self) -> Result<()> {
        self.text.end(false)
    }

    /// `WritePropertyName(propertyName)`: `"name":`, of which the value has to
    /// follow.
    #[inline]
    pub fn write_property_name<N: JsonPropertyName + ?Sized>(&mut self, name: &N) -> Result<()> {
        self.text.check_name()?;
        self.text.name(name);
        Ok(())
    }

    /// `WriteStringValue(value)`
    #[inline]
    pub fn write_string_value(&mut self, value: impl JsonStringValue) -> Result<()> {
        self.text.check_value()?;
        self.text.begin_value();
        self.string(&value);
        Ok(())
    }

    /// `WriteString(propertyName, value)`
    #[inline]
    pub fn write_string<N: JsonPropertyName + ?Sized>(&mut self, name: &N, value: impl JsonStringValue) -> Result<()> {
        self.write_property_name(name)?;
        self.string(&value);
        Ok(())
    }

    #[inline]
    fn string(&mut self, value: &impl JsonStringValue) {
        let token_type = value.append(self.text.options.encoder, &mut self.text.buffer);
        self.text.end_value(token_type);
    }

    /// `WriteNumberValue(value)`. Fails with `ArgumentException` if a float is
    /// NaN or infinite.
    #[inline]
    pub fn write_number_value(&mut self, value: impl JsonNumberValue) -> Result<()> {
        value.check()?;
        self.text.check_value()?;
        self.text.begin_value();
        value.append(&mut self.text.buffer);
        self.text.end_value(JsonTokenType::Number);
        Ok(())
    }

    /// `WriteNumber(propertyName, value)`. Fails with `ArgumentException` if a
    /// float is NaN or infinite.
    #[inline]
    pub fn write_number<N: JsonPropertyName + ?Sized>(&mut self, name: &N, value: impl JsonNumberValue) -> Result<()> {
        value.check()?;
        self.write_property_name(name)?;
        value.append(&mut self.text.buffer);
        self.text.end_value(JsonTokenType::Number);
        Ok(())
    }

    fn literal_value(&mut self, (literal, token_type): (&str, JsonTokenType)) -> Result<()> {
        self.text.check_value()?;
        self.text.begin_value();
        self.text.buffer.push_str(literal);
        self.text.end_value(token_type);
        Ok(())
    }

    /// `WriteBooleanValue(value)`
    pub fn write_boolean_value(&mut self, value: bool) -> Result<()> {
        self.literal_value(boolean(value))
    }

    /// `WriteBoolean(propertyName, value)`
    pub fn write_boolean<N: JsonPropertyName + ?Sized>(&mut self, name: &N, value: bool) -> Result<()> {
        self.write_property_name(name)?;
        self.literal_value(boolean(value))
    }

    /// `WriteNullValue()`
    pub fn write_null_value(&mut self) -> Result<()> {
        self.literal_value(NULL)
    }

    /// `WriteNull(propertyName)`
    pub fn write_null<N: JsonPropertyName + ?Sized>(&mut self, name: &N) -> Result<()> {
        self.write_property_name(name)?;
        self.literal_value(NULL)
    }

    /// `WriteBase64StringValue(bytes)`
    pub fn write_base64_string_value(&mut self, bytes: &[u8]) -> Result<()> {
        self.text.check_value()?;
        self.text.begin_value();
        self.text.buffer.push('"');
        self.text.buffer.push_str(&Convert::to_base64_string(bytes));
        self.text.buffer.push('"');
        self.text.end_value(JsonTokenType::String);
        Ok(())
    }

    /// `WriteBase64String(propertyName, bytes)`
    pub fn write_base64_string<N: JsonPropertyName + ?Sized>(&mut self, name: &N, bytes: &[u8]) -> Result<()> {
        self.write_property_name(name)?;
        self.write_base64_string_value(bytes)
    }

    /// `WriteCommentValue(value)`: `/*value*/`. JSON has no comments, so not
    /// every reader accepts it. Fails with `ArgumentException` if `value` has
    /// a `*/`.
    pub fn write_comment_value(&mut self, value: &str) -> Result<()> {
        self.text.comment(value)
    }

    /// `WriteRawValue(json)`: writes JSON as it is, without indentation. Fails
    /// with `JsonException` if it isn't one valid value.
    pub fn write_raw_value(&mut self, json: &str) -> Result<()> {
        self.text.check_raw_value(json)?;
        let mut reader = Utf8JsonReader::new(json);
        while reader.read()? {}
        self.text.raw_value(json, reader.token_type());
        Ok(())
    }

    /// `WriteRawValue(json, skipInputValidation: true)`: doesn't check that
    /// `json` is valid.
    pub fn write_raw_value_unchecked(&mut self, json: &str) -> Result<()> {
        self.text.check_raw_value(json)?;
        self.text.raw_value(json, JsonTokenType::String);
        Ok(())
    }

    /// `WriteStringValueSegment(value, isFinalSegment)`: writes a long string
    /// piece by piece.
    ///
    /// ```
    /// use rustnet_text_json::Utf8JsonWriter;
    ///
    /// let mut writer = Utf8JsonWriter::new(Vec::new());
    /// writer.write_string_value_segment("Hello, ", false)?;
    /// writer.write_string_value_segment("World!", true)?;
    /// assert_eq!(writer.into_inner()?, br#""Hello, World!""#);
    /// # Ok::<(), rustnet_system::Exception>(())
    /// ```
    pub fn write_string_value_segment(&mut self, value: &str, is_final_segment: bool) -> Result<()> {
        self.text.begin_segment(Segments::Utf16)?;
        self.text.append(value);
        self.text.end_segment(is_final_segment);
        Ok(())
    }

    /// `WriteStringValueSegment(utf8Value, isFinalSegment)`: the same with
    /// UTF-8, where a segment may end inside of a character. Invalid bytes
    /// become U+FFFD.
    pub fn write_utf8_string_value_segment(&mut self, value: &[u8], is_final_segment: bool) -> Result<()> {
        self.text.begin_segment(Segments::Utf8)?;
        self.text.utf8_segment(value, is_final_segment);
        self.text.end_segment(is_final_segment);
        Ok(())
    }

    /// `WriteBase64StringSegment(value, isFinalSegment)`: writes many bytes as
    /// one Base64 string, piece by piece.
    pub fn write_base64_string_segment(&mut self, value: &[u8], is_final_segment: bool) -> Result<()> {
        self.text.begin_segment(Segments::Base64)?;
        self.text.base64_segment(value, is_final_segment);
        self.text.end_segment(is_final_segment);
        Ok(())
    }

    /// Writes a value with the serializer.
    pub(crate) fn serialize<T: Serialize + ?Sized>(
        &mut self,
        value: &T,
        options: &JsonSerializerOptions,
    ) -> Result<()> {
        let text = &mut self.text;
        text.check_value()?;
        let start = text.buffer.len();
        text.begin_value();
        let options = JsonSerializerOptions {
            write_indented: text.options.indented,
            indent_character: text.options.indent_character,
            indent_size: text.options.indent_size,
            new_line: text.options.new_line,
            encoder: text.options.encoder,
            max_depth: options.effective_max_depth().min(text.options.effective_max_depth()),
            ..options.clone()
        };
        let mut serializer = Serializer::resume(std::mem::take(&mut text.buffer), text.depth, &options);
        let result = value.serialize(&mut serializer);
        text.buffer = serializer.into_json();
        if let Err(error) = result {
            text.buffer.truncate(start);
            return Err(Error::into_write_exception(error, &options));
        }
        // Only an open array or object, or a name, would matter.
        text.end_value(JsonTokenType::String);
        Ok(())
    }

    /// Writes the text of a number.
    pub(crate) fn write_number_text(&mut self, number: &str) -> Result<()> {
        self.literal_value((number, JsonTokenType::Number))
    }
}

const NULL: (&str, JsonTokenType) = ("null", JsonTokenType::Null);

fn boolean(value: bool) -> (&'static str, JsonTokenType) {
    if value { ("true", JsonTokenType::True) } else { ("false", JsonTokenType::False) }
}

/// Members for the streams of `rustnet-io`. They need the feature `threading`.
#[cfg(feature = "threading")]
impl<W: Stream> Utf8JsonWriter<W> {
    /// `FlushAsync()`: hands what was written so far to the stream and flushes
    /// it, without blocking. For the overload with a `CancellationToken`, add
    /// `.with_token(&token)`.
    ///
    /// If writing fails or is canceled on the way, a part of the text may be in
    /// the stream, and nobody knows how much. It isn't written again, and every
    /// later flush fails with `InvalidOperationException` until
    /// [`reset`](Self::reset).
    ///
    /// ```
    /// use rustnet_io::MemoryStream;
    /// use rustnet_text_json::Utf8JsonWriter;
    ///
    /// # rustnet_threading::Task::run(async {
    /// let mut stream = MemoryStream::new();
    /// let mut writer = Utf8JsonWriter::new(&mut stream);
    /// writer.write_start_array()?;
    /// for number in 1..=3 {
    ///     writer.write_number_value(number)?;
    ///     writer.flush_async().await?;
    /// }
    /// writer.write_end_array()?;
    /// writer.flush_async().await?;
    /// drop(writer);
    /// assert_eq!(stream.to_array(), b"[1,2,3]");
    /// # Ok(()) }).result().unwrap();
    /// ```
    pub fn flush_async(&mut self) -> IoFuture<'_, ()> {
        IoFuture::new(async move {
            let Some(output) = &mut self.output else { return Err(disposed()) };
            let text = &mut self.text;
            if text.is_flushing {
                return Err(incomplete_output());
            }
            if text.flushed < text.buffer.len() {
                let start = std::mem::replace(&mut text.flushed, text.buffer.len());
                text.is_flushing = true;
                output.write_async(&text.buffer.as_bytes()[start..]).await?;
                text.is_flushing = false;
                self.bytes_committed += (text.buffer.len() - start) as u64;
            }
            text.buffer.clear();
            text.flushed = 0;
            output.flush_async().await
        })
    }
}

/// Flushes without blocking, but can't report an error: call
/// [`Utf8JsonWriter::flush_async`] first to see it.
#[cfg(feature = "threading")]
impl<W: Stream> IAsyncDisposable for Utf8JsonWriter<W> {
    fn dispose_async(&mut self) -> DisposeAsyncFuture<'_> {
        Box::pin(async move {
            if self.output.is_some() {
                let _ = self.flush_async().await;
                self.output = None;
                self.text.is_disposed = true;
            }
        })
    }
}

/// Flushes, but can't report an error: call [`Utf8JsonWriter::flush`] first
/// to see it.
impl<W: Write> IDisposable for Utf8JsonWriter<W> {
    fn dispose(&mut self) {
        if self.output.is_some() {
            let _ = self.flush();
            self.output = None;
            self.text.is_disposed = true;
        }
    }
}

impl<W: Write> Drop for Utf8JsonWriter<W> {
    fn drop(&mut self) {
        // As `BufWriter`: a panic may come from the output itself.
        if !std::thread::panicking() {
            self.dispose();
        }
    }
}

impl<W: Write> fmt::Debug for Utf8JsonWriter<W> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Utf8JsonWriter")
            .field("bytes_committed", &self.bytes_committed)
            .field("bytes_pending", &self.bytes_pending())
            .field("current_depth", &self.current_depth())
            .finish()
    }
}
