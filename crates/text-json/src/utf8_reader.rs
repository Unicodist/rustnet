//! `Utf8JsonReader`.

use crate::exception::reader_exception;
use crate::scan::{self, ScanError, Syntax};
use crate::token::Containers;
use crate::{JsonCommentHandling, JsonTokenType, error, value};
use rustnet_system::{DateTime, DateTimeOffset, Decimal, Exception, Guid, Result};
use std::borrow::Cow;
use std::ops::Range;

/// `JsonReaderOptions`: what a [`Utf8JsonReader`] accepts.
///
/// ```
/// use rustnet_text_json::{JsonCommentHandling, JsonReaderOptions, Utf8JsonReader};
///
/// let options = JsonReaderOptions {
///     comment_handling: JsonCommentHandling::Skip,
///     allow_trailing_commas: true,
///     ..Default::default()
/// };
/// let mut reader = Utf8JsonReader::with_options("[1, /* two */ 3,]", options);
/// while reader.read()? {}
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct JsonReaderOptions {
    /// `CommentHandling`: what to do with comments, an error by default.
    pub comment_handling: JsonCommentHandling,
    /// `AllowTrailingCommas`: accepts `[1, 2, ]`.
    pub allow_trailing_commas: bool,
    /// `AllowMultipleValues`: reads any number of values one after the other,
    /// with or without white space between them.
    pub allow_multiple_values: bool,
    /// `MaxDepth`: how deep arrays and objects may be nested. 0 stands for
    /// 64.
    pub max_depth: usize,
}

impl JsonReaderOptions {
    fn effective_max_depth(&self) -> usize {
        if self.max_depth == 0 { 64 } else { self.max_depth }
    }
}

/// What may come next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Next {
    /// The first value.
    #[default]
    Start,
    /// After a `[`.
    ElementOrEnd,
    /// After a `{`.
    NameOrEnd,
    /// After the name of a property.
    PropertyValue,
    /// After a comma. Whether an element or a name depends on the container.
    AfterComma,
    /// A comma or the end of the container.
    CommaOrEnd,
    /// The value that isn't in a container is complete.
    End,
}

/// `JsonReaderState`: where a [`Utf8JsonReader`] is, to go on with the next
/// block of the text.
#[derive(Debug, Clone, Default)]
pub struct JsonReaderState {
    options: JsonReaderOptions,
    token_type: JsonTokenType,
    next: Next,
    containers: Containers,
    line_number: u64,
    byte_position_in_line: u64,
}

impl JsonReaderState {
    /// `new JsonReaderState(options)`: the state before the first block.
    pub fn new(options: JsonReaderOptions) -> Self {
        Self { options, ..Self::default() }
    }

    /// `Options`
    pub fn options(&self) -> JsonReaderOptions {
        self.options
    }
}

/// `Utf8JsonReader`: goes through JSON text token by token, without
/// allocating.
///
/// ```
/// use rustnet_text_json::{JsonTokenType, Utf8JsonReader};
///
/// let mut reader = Utf8JsonReader::new(r#"{"name": "Ada", "tags": ["a", "b"], "born": 1815}"#);
/// let mut born = None;
/// while reader.read()? {
///     if reader.token_type() == JsonTokenType::PropertyName && reader.value_text_equals("born")? {
///         reader.read()?;
///         born = Some(reader.get_int32()?);
///     }
/// }
/// assert_eq!(born, Some(1815));
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
///
/// ## Text that comes in blocks
///
/// [`with_state`](Self::with_state) reads a part of a text. If
/// `is_final_block` is `false`, [`read`](Self::read) returns `false` at a
/// token that isn't complete. The next reader starts there, at
/// [`bytes_consumed`](Self::bytes_consumed), with the
/// [`current_state`](Self::current_state):
///
/// ```
/// use rustnet_text_json::{JsonReaderState, Utf8JsonReader};
///
/// let (mut unread, mut state) = (Vec::new(), JsonReaderState::default());
/// let mut sum = 0;
/// for (block, is_final_block) in [("[1, 2", false), ("0, 3", false), ("]", true)] {
///     unread.extend_from_slice(block.as_bytes());
///     let mut reader = Utf8JsonReader::with_state(&unread, is_final_block, state);
///     while reader.read()? {
///         if let rustnet_text_json::JsonTokenType::Number = reader.token_type() {
///             sum += reader.get_int32()?;
///         }
///     }
///     state = reader.current_state();
///     let consumed = reader.bytes_consumed();
///     unread.drain(..consumed);
/// }
/// assert_eq!(sum, 24);
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
///
/// ## Differences from .NET
///
/// - There is no `ReadOnlySequence`: a token is always in one piece.
/// - With [`JsonCommentHandling::Allow`], .NET accepts some invalid JSON next
///   to a comment, such as a missing comma in `[1 /**/ 2]`. That is an error
///   here.
#[derive(Debug, Clone)]
pub struct Utf8JsonReader<'a> {
    json: &'a [u8],
    is_final_block: bool,
    options: JsonReaderOptions,
    /// Where the next token is looked for.
    position: usize,
    token_start: usize,
    /// The text of the token, without the quotes.
    value: Range<usize>,
    value_is_escaped: bool,
    token_type: JsonTokenType,
    next: Next,
    containers: Containers,
    /// Where the block starts in the whole text.
    line_number: u64,
    byte_position_in_line: u64,
}

macro_rules! numbers {
    ($($get:ident, $try_get:ident: $t:ty, $name:literal;)*) => {$(
        #[doc = concat!("`Get", $name, "()`. Fails with `FormatException` if the number doesn't fit.")]
        pub fn $get(&self) -> Result<$t> {
            self.$try_get()?.ok_or_else(|| value::number_format_error($name))
        }

        #[doc = concat!("`TryGet", $name, "(out value)`: `None` if the number doesn't fit. Fails if the token")]
        /// isn't a number.
        pub fn $try_get(&self) -> Result<Option<$t>> {
            Ok(self.number_text()?.parse().ok())
        }
    )*};
}

macro_rules! texts {
    ($($get:ident, $try_get:ident: $t:ty, $name:literal;)*) => {$(
        #[doc = concat!("`Get", $name, "()`. Fails with `FormatException` if the string has another format.")]
        pub fn $get(&self) -> Result<$t> {
            self.$try_get()?.ok_or_else(|| value::text_format_error($name))
        }

        #[doc = concat!("`TryGet", $name, "(out value)`: `None` if the string has another format. Fails if the")]
        /// token isn't a string.
        pub fn $try_get(&self) -> Result<Option<$t>> {
            self.check_string()?;
            Ok(self.text().ok().and_then(|text| value::parse(&text)))
        }
    )*};
}

impl<'a> Utf8JsonReader<'a> {
    /// `new Utf8JsonReader(jsonData)`: reads a whole text, a `str` or UTF-8
    /// bytes.
    pub fn new<T: AsRef<[u8]> + ?Sized>(json: &'a T) -> Self {
        Self::with_options(json, JsonReaderOptions::default())
    }

    /// `new Utf8JsonReader(jsonData, options)`
    pub fn with_options<T: AsRef<[u8]> + ?Sized>(json: &'a T, options: JsonReaderOptions) -> Self {
        Self::with_state(json, true, JsonReaderState::new(options))
    }

    /// `new Utf8JsonReader(jsonData, isFinalBlock, state)`: reads a block of a
    /// text. `state` comes from the reader of the block before.
    pub fn with_state<T: AsRef<[u8]> + ?Sized>(json: &'a T, is_final_block: bool, state: JsonReaderState) -> Self {
        Self {
            json: json.as_ref(),
            is_final_block,
            options: state.options,
            position: 0,
            token_start: 0,
            value: 0..0,
            value_is_escaped: false,
            token_type: state.token_type,
            next: state.next,
            containers: state.containers,
            line_number: state.line_number,
            byte_position_in_line: state.byte_position_in_line,
        }
    }

    /// `TokenType`: the token that was read last.
    #[inline]
    pub fn token_type(&self) -> JsonTokenType {
        self.token_type
    }

    /// `ValueSpan`: the token as it is in the text, a string or name without
    /// its quotes and a comment without its delimiters.
    #[inline]
    pub fn value_span(&self) -> &'a [u8] {
        &self.json[self.value.clone()]
    }

    /// `ValueIsEscaped`: whether [`value_span`](Self::value_span) has escape
    /// sequences.
    pub fn value_is_escaped(&self) -> bool {
        self.value_is_escaped
    }

    /// `CurrentDepth`: how many arrays and objects are around the token.
    #[inline]
    pub fn current_depth(&self) -> usize {
        self.containers.depth() - usize::from(self.token_type.is_start())
    }

    /// `BytesConsumed`: how much of this block has been read.
    pub fn bytes_consumed(&self) -> usize {
        self.position
    }

    /// `TokenStartIndex`: where the token starts in this block.
    pub fn token_start_index(&self) -> usize {
        self.token_start
    }

    /// `IsFinalBlock`: whether the text ends with this block.
    pub fn is_final_block(&self) -> bool {
        self.is_final_block
    }

    /// `CurrentState`: what the reader of the next block has to know. Counts
    /// the lines read so far, so call it once for each block.
    pub fn current_state(&self) -> JsonReaderState {
        let (line_number, byte_position_in_line) = self.line_and_byte(self.position);
        JsonReaderState {
            options: self.options,
            token_type: self.token_type,
            next: self.next,
            containers: self.containers.clone(),
            line_number,
            byte_position_in_line,
        }
    }

    /// Where [`value_span`](Self::value_span) is.
    #[inline]
    pub(crate) fn value_range(&self) -> Range<usize> {
        self.value.clone()
    }

    pub(crate) fn options(&self) -> JsonReaderOptions {
        self.options
    }

    fn line_and_byte(&self, position: usize) -> (u64, u64) {
        let (lines, byte) = error::line_and_byte(self.json, position);
        let before = if lines == 0 { self.byte_position_in_line } else { 0 };
        (self.line_number + lines as u64, before + byte as u64)
    }

    #[cold]
    pub(crate) fn exception(&self, syntax: &Syntax, position: usize) -> Exception {
        let (line, byte) = self.line_and_byte(position);
        reader_exception(&syntax.to_string(), line, byte)
    }

    /// `Read()`: reads the next token. `false` at the end of the text, or
    /// where the next token isn't complete in a block that isn't the final
    /// one. Fails with `JsonException` if the text isn't valid JSON.
    pub fn read(&mut self) -> Result<bool> {
        self.value = 0..0;
        self.value_is_escaped = false;
        match self.next_token() {
            Ok(is_token) => Ok(is_token),
            Err(error) if error.is_incomplete && !self.is_final_block => Ok(false),
            Err(error) => Err(self.exception(&error.syntax, error.position)),
        }
    }

    /// Changes the reader only when a token is complete, but for the white
    /// space and comments before it.
    fn next_token(&mut self) -> scan::Result<bool> {
        let json = self.json;
        let mut position = self.position;
        let mut next = self.next;
        let mut comma = None;
        loop {
            position = scan::white_space(json, position);
            if comma.is_none() {
                self.position = position;
            }
            let Some(&byte) = json.get(position) else {
                return self.end_of_block(next, position, comma);
            };
            if byte == b'/' && self.options.comment_handling != JsonCommentHandling::Disallow {
                let comment = self.comment(position)?;
                if self.options.comment_handling == JsonCommentHandling::Allow {
                    self.token(JsonTokenType::Comment, position, position + 2..comment.text_end, comment.end);
                    self.next = next;
                    return Ok(true);
                }
                position = comment.end;
                continue;
            }
            match next {
                Next::Start | Next::ElementOrEnd | Next::NameOrEnd | Next::PropertyValue | Next::AfterComma
                    if byte == b',' && self.token_type == JsonTokenType::Comment =>
                {
                    return scan::invalid(Syntax::AfterComment(byte), position);
                }
                Next::CommaOrEnd => match byte {
                    b',' => {
                        comma = Some(position);
                        position += 1;
                        next = Next::AfterComma;
                    }
                    b'}' | b']' => return self.end_container(byte, position),
                    _ => return scan::invalid(Syntax::AfterValue(byte), position),
                },
                Next::NameOrEnd => return self.name(byte, position, next),
                Next::AfterComma if self.containers.in_object() => return self.name(byte, position, next),
                Next::ElementOrEnd if byte == b']' => return self.end_container(byte, position),
                Next::AfterComma if byte == b']' => {
                    if self.options.allow_trailing_commas {
                        return self.end_container(byte, position);
                    }
                    return scan::invalid(Syntax::TrailingCommaInArray, position);
                }
                Next::End if !self.options.allow_multiple_values => {
                    return scan::invalid(Syntax::AfterSingleValue(byte), position);
                }
                Next::Start | Next::ElementOrEnd | Next::PropertyValue | Next::AfterComma | Next::End => {
                    return self.value(byte, position);
                }
            }
        }
    }

    #[inline]
    fn token(&mut self, token_type: JsonTokenType, start: usize, value: Range<usize>, end: usize) {
        self.token_type = token_type;
        self.token_start = start;
        self.value = value;
        self.position = end;
    }

    fn end_of_block(&self, next: Next, position: usize, comma: Option<usize>) -> scan::Result<bool> {
        if !self.is_final_block {
            return Ok(false);
        }
        match next {
            Next::End => Ok(false),
            // A text may have nothing but comments if they are tokens.
            Next::Start if self.options.allow_multiple_values || self.token_type == JsonTokenType::Comment => Ok(false),
            Next::Start => scan::invalid(Syntax::NoTokens, position),
            Next::AfterComma => {
                // The comma itself, if nothing at all follows.
                let position = comma.filter(|comma| comma + 1 == position).unwrap_or(position);
                scan::invalid(Syntax::EndAfterComma, position)
            }
            Next::ElementOrEnd | Next::NameOrEnd | Next::PropertyValue | Next::CommaOrEnd => {
                scan::invalid(Syntax::Open, position)
            }
        }
    }

    fn comment(&self, position: usize) -> scan::Result<scan::Comment> {
        let comment = scan::comment(self.json, position).map_err(|error| {
            let syntax = match error.syntax {
                Syntax::CommentStart(_) | Syntax::EndAtCommentStart
                    if self.options.comment_handling == JsonCommentHandling::Skip =>
                {
                    Syntax::InvalidStart(b'/')
                }
                other => other,
            };
            ScanError { syntax, ..error }
        })?;
        if comment.is_open && !self.is_final_block {
            return scan::incomplete(Syntax::EndInComment, position);
        }
        Ok(comment)
    }

    /// Reads the name of a property and the colon, or the end of the object.
    #[inline]
    fn name(&mut self, byte: u8, position: usize, next: Next) -> scan::Result<bool> {
        match byte {
            b'"' => {}
            b'}' if next == Next::NameOrEnd || self.options.allow_trailing_commas => {
                return self.end_container(byte, position);
            }
            b'}' => return scan::invalid(Syntax::TrailingCommaInObject, position),
            _ => return scan::invalid(Syntax::PropertyStart(byte), position),
        }
        let name = scan::string(self.json, position + 1)?;
        let colon = scan::white_space(self.json, name.end + 1);
        match self.json.get(colon) {
            Some(b':') => {}
            Some(byte) => return scan::invalid(Syntax::AfterPropertyName(*byte), colon),
            None => return scan::incomplete(Syntax::EndAfterPropertyName, colon),
        }
        self.token(JsonTokenType::PropertyName, position, position + 1..name.end, colon + 1);
        self.value_is_escaped = name.has_escapes;
        self.next = Next::PropertyValue;
        Ok(true)
    }

    #[inline]
    fn value(&mut self, byte: u8, start: usize) -> scan::Result<bool> {
        match byte {
            b'"' => {
                let string = scan::string(self.json, start + 1)?;
                self.token(JsonTokenType::String, start, start + 1..string.end, string.end + 1);
                self.value_is_escaped = string.has_escapes;
            }
            b'-' | b'0'..=b'9' => {
                let end = scan::number(self.json, start)?.end;
                if end == self.json.len() && (!self.is_final_block || self.containers.depth() > 0) {
                    // More digits may follow.
                    return scan::incomplete(Syntax::EndOfNumber(self.json[end - 1]), end);
                }
                self.token(JsonTokenType::Number, start, start..end, end);
            }
            b'{' | b'[' => {
                let is_object = byte == b'{';
                if self.containers.depth() >= self.options.effective_max_depth() {
                    let syntax = if is_object { Syntax::ObjectDepth } else { Syntax::ArrayDepth };
                    return scan::invalid(syntax(self.options.effective_max_depth()), start);
                }
                self.containers.push(is_object);
                let (token_type, next) = if is_object {
                    (JsonTokenType::StartObject, Next::NameOrEnd)
                } else {
                    (JsonTokenType::StartArray, Next::ElementOrEnd)
                };
                self.token(token_type, start, start..start + 1, start + 1);
                self.next = next;
                return Ok(true);
            }
            b't' => self.literal("true", JsonTokenType::True, start)?,
            b'f' => self.literal("false", JsonTokenType::False, start)?,
            b'n' => self.literal("null", JsonTokenType::Null, start)?,
            _ => return scan::invalid(Syntax::InvalidStart(byte), start),
        }
        self.after_value();
        Ok(true)
    }

    fn literal(&mut self, literal: &'static str, token_type: JsonTokenType, start: usize) -> scan::Result<()> {
        let end = scan::literal(self.json, start, literal)?;
        self.token(token_type, start, start..end, end);
        Ok(())
    }

    #[inline]
    fn after_value(&mut self) {
        self.next = if self.containers.depth() == 0 { Next::End } else { Next::CommaOrEnd };
    }

    #[inline]
    fn end_container(&mut self, byte: u8, position: usize) -> scan::Result<bool> {
        let is_object = byte == b'}';
        if is_object != self.containers.in_object() {
            return scan::invalid(Syntax::Unmatched(byte), position);
        }
        self.containers.pop();
        let token_type = if is_object { JsonTokenType::EndObject } else { JsonTokenType::EndArray };
        self.token(token_type, position, position..position + 1, position + 1);
        self.after_value();
        Ok(true)
    }

    /// `Skip()`: moves on to the end of the array or object that starts here,
    /// or that is the value of the property whose name was read. Does nothing
    /// at other values. Fails if this isn't the final block: use
    /// [`try_skip`](Self::try_skip) then.
    pub fn skip(&mut self) -> Result<()> {
        if !self.is_final_block {
            return Err(Exception::invalid_operation(
                "Cannot skip tokens on partial JSON. Either get the whole payload and create a Utf8JsonReader \
                 instance where isFinalBlock is true or call TrySkip.",
            ));
        }
        self.skip_value().map(drop)
    }

    /// `TrySkip()`: like [`skip`](Self::skip), but if the value isn't
    /// complete in this block, returns `false` and stays where it is.
    pub fn try_skip(&mut self) -> Result<bool> {
        if self.is_final_block {
            return self.skip_value();
        }
        let before = self.clone();
        let result = self.skip_value();
        if let Ok(false) = result {
            *self = before;
        }
        result
    }

    fn skip_value(&mut self) -> Result<bool> {
        if self.token_type == JsonTokenType::PropertyName {
            // Not a comment before the value.
            loop {
                if !self.read()? {
                    return Ok(false);
                }
                if self.token_type != JsonTokenType::Comment {
                    break;
                }
            }
        }
        if self.token_type.is_start() {
            let depth = self.current_depth();
            loop {
                if !self.read()? {
                    return Ok(false);
                }
                if self.current_depth() <= depth {
                    break;
                }
            }
        }
        Ok(true)
    }

    /// The text of a value that is next or was just read, where the whole
    /// reader ends up behind it. `None` if it isn't complete in this block.
    /// Without a value, or when the reader fails, it stays where it is.
    pub(crate) fn take_value(&mut self) -> Result<Option<&'a [u8]>> {
        let before = self.clone();
        let result = self.take_value_or_fail();
        if !matches!(result, Ok(Some(_))) {
            *self = before;
        }
        result
    }

    fn take_value_or_fail(&mut self) -> Result<Option<&'a [u8]>> {
        if let JsonTokenType::None | JsonTokenType::PropertyName = self.token_type {
            if !self.read()? {
                return Ok(None);
            }
        }
        match self.token_type {
            JsonTokenType::StartObject | JsonTokenType::StartArray => {
                let start = self.token_start;
                Ok(self.skip_value()?.then(|| &self.json[start..self.position]))
            }
            JsonTokenType::String
            | JsonTokenType::Number
            | JsonTokenType::True
            | JsonTokenType::False
            | JsonTokenType::Null => Ok(Some(&self.json[self.token_start..self.position])),
            _ => {
                let byte = self.value_span().first().copied().unwrap_or_default();
                Err(self.exception(&Syntax::InvalidStart(byte), self.position))
            }
        }
    }

    /// Why [`take_value`](Self::take_value) had no value.
    #[cold]
    pub(crate) fn incomplete_value(&self) -> Exception {
        let mut reader = self.clone();
        let has_token = self.token_type.is_start() || matches!(reader.read(), Ok(true));
        let message = if has_token {
            "There is not enough data to read through the entire JSON array or object."
        } else {
            "The input does not contain any complete JSON tokens. Expected the input to have at least one valid, \
             complete, JSON token."
        };
        let (line, byte) = reader.line_and_byte(reader.position);
        reader_exception(message, line, byte)
    }

    #[cold]
    fn wrong_type(&self, expected: &str) -> Exception {
        Exception::invalid_operation(format!(
            "Cannot get the value of a token type '{:?}' as a {expected}.",
            self.token_type
        ))
    }

    /// `ValueTextEquals(text)`: whether the string or name is `text`, after
    /// its escape sequences are resolved. Faster than comparing the result of
    /// [`get_string`](Self::get_string). Fails at other tokens.
    pub fn value_text_equals(&self, text: impl AsRef<[u8]>) -> Result<bool> {
        if !matches!(self.token_type, JsonTokenType::String | JsonTokenType::PropertyName) {
            let message = format!("Cannot compare the value of a token type '{:?}' to text.", self.token_type);
            return Err(Exception::invalid_operation(message));
        }
        let text = text.as_ref();
        let value = self.value_span();
        if !self.value_is_escaped {
            return Ok(value == text);
        }
        // An escape sequence has at most six bytes for one.
        if !(value.len() / 6..=value.len()).contains(&text.len()) {
            return Ok(false);
        }
        let value = std::str::from_utf8(value).ok().and_then(|value| scan::unescape(value).ok());
        Ok(value.is_some_and(|value| value.as_bytes() == text))
    }

    /// The characters of a string or name.
    fn text(&self) -> Result<Cow<'a, str>> {
        let text = std::str::from_utf8(self.value_span()).map_err(|_| value::invalid_utf8())?;
        if !self.value_is_escaped {
            return Ok(Cow::Borrowed(text));
        }
        scan::unescape(text).map(Cow::Owned).map_err(|error| Exception::invalid_operation(error.to_string()))
    }

    /// `GetString()`: the characters of a string or name, without copying
    /// them if there are no escape sequences. `None` for `null`. Fails at
    /// other tokens, and if the string isn't valid UTF-8 or has half of a
    /// surrogate pair.
    pub fn get_string(&self) -> Result<Option<Cow<'a, str>>> {
        match self.token_type {
            JsonTokenType::Null => Ok(None),
            JsonTokenType::String | JsonTokenType::PropertyName => self.text().map(Some),
            _ => Err(self.wrong_type("string")),
        }
    }

    /// `CopyString(utf8Destination)`: writes the characters of a string or
    /// name as UTF-8 to the start of `destination` and returns their length in
    /// bytes. Fails with `ArgumentException` if it is too short.
    pub fn copy_string(&self, destination: &mut [u8]) -> Result<usize> {
        if !matches!(self.token_type, JsonTokenType::String | JsonTokenType::PropertyName) {
            return Err(self.wrong_type("string"));
        }
        let text = self.text()?;
        match destination.get_mut(..text.len()) {
            Some(destination) => destination.copy_from_slice(text.as_bytes()),
            None => return Err(Exception::argument("destination", "Destination is too short.")),
        }
        Ok(text.len())
    }

    /// `GetComment()`: the text between the delimiters of a comment.
    pub fn get_comment(&self) -> Result<&'a str> {
        if self.token_type != JsonTokenType::Comment {
            return Err(self.wrong_type("comment"));
        }
        std::str::from_utf8(self.value_span()).map_err(|_| value::invalid_utf8())
    }

    /// `GetBoolean()`: fails unless the token is `true` or `false`.
    pub fn get_boolean(&self) -> Result<bool> {
        match self.token_type {
            JsonTokenType::True => Ok(true),
            JsonTokenType::False => Ok(false),
            _ => Err(self.wrong_type("boolean")),
        }
    }

    /// The text of a number, which is ASCII.
    #[inline]
    fn number_text(&self) -> Result<&'a str> {
        if self.token_type != JsonTokenType::Number {
            return Err(self.wrong_type("number"));
        }
        std::str::from_utf8(self.value_span()).map_err(|_| value::invalid_utf8())
    }

    fn check_string(&self) -> Result<()> {
        if self.token_type == JsonTokenType::String { Ok(()) } else { Err(self.wrong_type("string")) }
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
        self.try_get_decimal()?.ok_or_else(|| value::number_format_error("Decimal"))
    }

    /// `TryGetDecimal(out value)`: `None` if the number is too large. Fails if
    /// the token isn't a number.
    pub fn try_get_decimal(&self) -> Result<Option<Decimal>> {
        self.number_text().map(value::parse)
    }

    texts! {
        get_date_time, try_get_date_time: DateTime, "DateTime";
        get_date_time_offset, try_get_date_time_offset: DateTimeOffset, "DateTimeOffset";
    }

    /// `GetGuid()`: only the format `D`, as in
    /// `0f8fad5b-d9cb-469f-a165-70867728950e`. Fails with `FormatException`
    /// if the string has another format.
    pub fn get_guid(&self) -> Result<Guid> {
        self.try_get_guid()?.ok_or_else(|| value::text_format_error("Guid"))
    }

    /// `TryGetGuid(out value)`: `None` if the string has another format. Fails
    /// if the token isn't a string.
    pub fn try_get_guid(&self) -> Result<Option<Guid>> {
        self.check_string()?;
        self.text().map(|text| value::parse(&text))
    }

    /// `GetBytesFromBase64()`: fails with `FormatException` if the string
    /// isn't Base64.
    pub fn get_bytes_from_base64(&self) -> Result<Vec<u8>> {
        self.try_get_bytes_from_base64()?.ok_or_else(value::base64_format_error)
    }

    /// `TryGetBytesFromBase64(out value)`: `None` if the string isn't Base64.
    /// Fails if the token isn't a string.
    pub fn try_get_bytes_from_base64(&self) -> Result<Option<Vec<u8>>> {
        self.check_string()?;
        self.text().map(|text| value::parse_base64(&text))
    }
}
