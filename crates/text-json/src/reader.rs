//! The tokens of a JSON text, with the checks and messages of
//! `Utf8JsonReader`.

use crate::error::{Code, Error, Result};
use crate::{JsonCommentHandling, JsonSerializerOptions};
use std::borrow::Cow;

pub(crate) struct Reader<'de> {
    json: &'de str,
    position: usize,
    depth: usize,
    max_depth: usize,
    skip_comments: bool,
    allow_trailing_commas: bool,
}

/// The text of a string without its quotes.
pub(crate) struct RawString<'de> {
    text: &'de str,
    has_escapes: bool,
}

pub(crate) struct Number<'de> {
    pub(crate) text: &'de str,
    pub(crate) is_integer: bool,
}

const OPEN_DEPTH: &str = "Expected depth to be zero at the end of the JSON payload. \
     There is an open JSON object or array that should be closed.";

/// A byte as .NET shows it in a message.
fn show(byte: u8) -> String {
    if (0x20..0x7f).contains(&byte) { char::from(byte).to_string() } else { format!("0x{byte:02X}") }
}

/// How many of 8 bytes are plain characters in a string, before a quote, a
/// backslash or a control character.
#[inline]
pub(crate) fn plain_bytes(bytes: [u8; 8]) -> usize {
    const ONES: u64 = u64::from_ne_bytes([1; 8]);
    const HIGH: u64 = u64::from_ne_bytes([0x80; 8]);
    // Subtracting borrows only from later bytes, so the first hit is right.
    let word = u64::from_le_bytes(bytes);
    let zero = |x: u64| x.wrapping_sub(ONES) & !x;
    let quote = zero(word ^ (ONES * b'"' as u64));
    let backslash = zero(word ^ (ONES * b'\\' as u64));
    let control = word.wrapping_sub(ONES * 0x20) & !word;
    ((quote | backslash | control) & HIGH).trailing_zeros() as usize / 8
}

impl<'de> Reader<'de> {
    pub(crate) fn new(json: &'de str, options: &JsonSerializerOptions) -> Self {
        Self {
            json,
            position: 0,
            depth: 0,
            max_depth: options.effective_max_depth(),
            skip_comments: options.read_comment_handling == JsonCommentHandling::Skip,
            allow_trailing_commas: options.allow_trailing_commas,
        }
    }

    /// Goes on at `position` of `json`, inside of `depth` arrays and objects.
    #[cfg(feature = "threading")]
    pub(crate) fn resume(json: &'de str, position: usize, depth: usize, options: &JsonSerializerOptions) -> Self {
        Self { position, depth, ..Self::new(json, options) }
    }

    /// Whether the text ends right after a digit.
    #[cfg(feature = "threading")]
    pub(crate) fn is_at_cut_number(&self) -> bool {
        self.position == self.json.len() && self.json.ends_with(|last: char| last.is_ascii_digit())
    }

    pub(crate) fn position(&self) -> usize {
        self.position
    }

    #[inline]
    fn byte(&self) -> Option<u8> {
        self.json.as_bytes().get(self.position).copied()
    }

    #[cold]
    fn error(&self, message: impl Into<Cow<'static, str>>) -> Error {
        Error::at(Code::Message(message.into()), self.position)
    }

    #[inline]
    fn skip_white_space(&mut self) -> Option<u8> {
        loop {
            match self.byte() {
                Some(b' ' | b'\n' | b'\r' | b'\t') => self.position += 1,
                other => return other,
            }
        }
    }

    /// The first byte of the next token, `None` at the end.
    #[inline]
    pub(crate) fn peek(&mut self) -> Result<Option<u8>> {
        loop {
            match self.skip_white_space() {
                Some(b'/') if self.skip_comments => self.comment()?,
                other => return Ok(other),
            }
        }
    }

    fn comment(&mut self) -> Result<()> {
        let text = &self.json[self.position + 1..];
        if let Some(comment) = text.strip_prefix('/') {
            let comment = comment.split(['\n', '\r']).next().unwrap_or_default();
            if comment.contains(['\u{2028}', '\u{2029}']) {
                return Err(self.error("Found invalid line or paragraph separator character while reading a comment."));
            }
            self.position += 2 + comment.len();
        } else if let Some(comment) = text.strip_prefix('*') {
            let Some(len) = comment.find("*/") else {
                return Err(self.error("Expected end of comment, but instead reached end of data."));
            };
            self.position += 4 + len;
        } else {
            return Err(self.invalid_start(b'/'));
        }
        Ok(())
    }

    #[cold]
    pub(crate) fn invalid_start(&self, byte: u8) -> Error {
        self.error(format!("'{}' is an invalid start of a value.", show(byte)))
    }

    /// The first byte of a value. It may not be a valid one.
    #[inline]
    pub(crate) fn value_start(&mut self) -> Result<u8> {
        match self.peek()? {
            Some(byte) => Ok(byte),
            None if self.depth == 0 => Err(self.error(
                "The input does not contain any JSON tokens. Expected the input to start with a valid JSON token, \
                 when isFinalBlock is true.",
            )),
            None => Err(self.error(OPEN_DEPTH)),
        }
    }

    /// Checks that nothing follows the value.
    pub(crate) fn end_of_document(&mut self) -> Result<()> {
        match self.peek()? {
            None => Ok(()),
            Some(byte) => {
                Err(self.error(format!("'{}' is invalid after a single JSON value. Expected end of data.", show(byte))))
            }
        }
    }

    /// `true`, `false` or `null`, of which the first letter is known.
    #[inline]
    pub(crate) fn literal(&mut self, literal: &'static str) -> Result<()> {
        if self.json.as_bytes()[self.position..].starts_with(literal.as_bytes()) {
            self.position += literal.len();
            return Ok(());
        }
        Err(self.invalid_literal(literal))
    }

    #[cold]
    fn invalid_literal(&mut self, literal: &str) -> Error {
        let rest = &self.json[self.position..];
        let same = rest.bytes().zip(literal.bytes()).take_while(|(a, b)| a == b).count();
        // Not more than fits the message.
        let found: String = rest.chars().take_while(|c| c.is_alphanumeric()).take(10).collect();
        self.position += same;
        self.error(format!("'{found}' is an invalid JSON literal. Expected the literal '{literal}'."))
    }

    /// Reads the number that starts here, with a digit or a minus sign.
    pub(crate) fn number(&mut self) -> Result<Number<'de>> {
        let start = self.position;
        let mut is_integer = true;
        if self.byte() == Some(b'-') {
            self.position += 1;
            self.expect_digit("a sign character ('+' or '-')")?;
        }
        if self.byte() == Some(b'0') {
            self.position += 1;
            if let Some(digit @ b'0'..=b'9') = self.byte() {
                return Err(self.error(format!("Invalid leading zero before '{}'.", show(digit))));
            }
        } else {
            self.digits();
        }
        if self.byte() == Some(b'.') {
            is_integer = false;
            self.position += 1;
            self.expect_digit("a decimal point ('.')")?;
            self.digits();
        }
        let has_exponent = matches!(self.byte(), Some(b'e' | b'E'));
        if has_exponent {
            self.position += 1;
            if let Some(b'+' | b'-') = self.byte() {
                self.position += 1;
            }
            self.expect_digit("a sign character ('+' or '-')")?;
            self.digits();
        }
        match self.byte() {
            None | Some(b',' | b']' | b'}' | b' ' | b'\n' | b'\r' | b'\t' | b'/') => {
                Ok(Number { text: &self.json[start..self.position], is_integer: is_integer && !has_exponent })
            }
            Some(byte) => {
                let expected = if is_integer || has_exponent { "a delimiter" } else { "'E' or 'e'" };
                Err(self.error(format!("'{}' is an invalid end of a number. Expected {expected}.", show(byte))))
            }
        }
    }

    #[inline]
    fn digits(&mut self) {
        while let Some(b'0'..=b'9') = self.byte() {
            self.position += 1;
        }
    }

    #[inline]
    fn expect_digit(&self, after: &str) -> Result<()> {
        match self.byte() {
            Some(b'0'..=b'9') => Ok(()),
            Some(byte) => Err(self.error(format!(
                "'{}' is invalid within a number, immediately after {after}. Expected a digit ('0'-'9').",
                show(byte)
            ))),
            None => Err(self.error("Expected a digit ('0'-'9'), but instead reached end of data.")),
        }
    }

    /// Reads the string that starts here with a quote.
    pub(crate) fn string(&mut self) -> Result<RawString<'de>> {
        let bytes = self.json.as_bytes();
        self.position += 1;
        let start = self.position;
        let mut has_escapes = false;
        loop {
            while let Some(chunk) = bytes.get(self.position..self.position + 8) {
                // The slice has 8 bytes.
                let plain = plain_bytes(chunk.try_into().unwrap_or_default());
                self.position += plain;
                if plain < 8 {
                    break;
                }
            }
            match self.byte() {
                Some(b'"') => {
                    let text = &self.json[start..self.position];
                    self.position += 1;
                    return Ok(RawString { text, has_escapes });
                }
                Some(b'\\') => {
                    has_escapes = true;
                    self.escape()?;
                }
                Some(byte @ 0..0x20) => {
                    return Err(self.error(format!(
                        "'{}' is invalid within a JSON string. The string should be correctly escaped.",
                        show(byte)
                    )));
                }
                Some(_) => self.position += 1,
                None => return Err(self.end_in_string()),
            }
        }
    }

    #[cold]
    fn end_in_string(&self) -> Error {
        self.error("Expected end of string, but instead reached end of data.")
    }

    fn escape(&mut self) -> Result<()> {
        self.position += 1;
        match self.byte() {
            Some(b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't') => {
                self.position += 1;
                Ok(())
            }
            Some(b'u') => {
                self.position += 1;
                for _ in 0..4 {
                    match self.byte() {
                        Some(byte) if byte.is_ascii_hexdigit() => self.position += 1,
                        Some(byte) => {
                            return Err(self.error(format!(
                                "'{}' is not a hex digit following '\\u' within a JSON string. The string should be \
                                 correctly escaped.",
                                show(byte)
                            )));
                        }
                        None => return Err(self.end_in_string()),
                    }
                }
                Ok(())
            }
            Some(byte) => Err(self.error(format!(
                "'{}' is an invalid escapable character within a JSON string. The string should be correctly escaped.",
                show(byte)
            ))),
            None => Err(self.end_in_string()),
        }
    }

    /// Enters the array or object that starts here.
    pub(crate) fn begin(&mut self, kind: &str) -> Result<()> {
        if self.depth == self.max_depth {
            return Err(self.error(format!(
                "The maximum configured depth of {} has been exceeded. Cannot read next JSON {kind}.",
                self.max_depth
            )));
        }
        self.depth += 1;
        self.position += 1;
        Ok(())
    }

    #[inline]
    fn end(&mut self) -> Result<bool> {
        self.position += 1;
        self.depth -= 1;
        Ok(false)
    }

    /// Moves on to the next element of an array. `false` if there is none,
    /// and then the array is left.
    pub(crate) fn next_element(&mut self, is_first: bool) -> Result<bool> {
        match self.peek()? {
            Some(b']') => self.end(),
            _ if is_first => Ok(true),
            Some(b',') => match self.after_comma()? {
                b']' if self.allow_trailing_commas => self.end(),
                b']' => Err(self.trailing_comma("array")),
                _ => Ok(true),
            },
            other => Err(self.invalid_after_value(other, b'}')),
        }
    }

    /// Moves on to the next name in an object. `false` if there is none, and
    /// then the object is left.
    pub(crate) fn next_property(&mut self, is_first: bool) -> Result<bool> {
        let start = match self.peek()? {
            Some(b'}') => return self.end(),
            Some(b',') if !is_first => match self.after_comma()? {
                b'}' if self.allow_trailing_commas => return self.end(),
                b'}' => return Err(self.trailing_comma("object")),
                byte => byte,
            },
            Some(byte) if is_first => byte,
            None if is_first => return Err(self.error(OPEN_DEPTH)),
            other => return Err(self.invalid_after_value(other, b']')),
        };
        if start == b'"' {
            return Ok(true);
        }
        Err(self.error(format!("'{}' is an invalid start of a property name. Expected a '\"'.", show(start))))
    }

    /// Skips a comma and gives the first byte of what follows.
    fn after_comma(&mut self) -> Result<u8> {
        let comma = self.position;
        self.position += 1;
        self.peek()?.ok_or_else(|| {
            let message = "Expected start of a property name or value, but instead reached end of data.";
            Error::at(Code::Message(message.into()), comma)
        })
    }

    #[cold]
    fn trailing_comma(&self, kind: &str) -> Error {
        self.error(format!(
            "The JSON {kind} contains a trailing comma at the end which is not supported in this mode. Change the \
             reader options."
        ))
    }

    #[cold]
    fn invalid_after_value(&self, found: Option<u8>, wrong_end: u8) -> Error {
        match found {
            None => self.error(OPEN_DEPTH),
            Some(byte) if byte == wrong_end => {
                self.error(format!("'{}' is invalid without a matching open.", show(byte)))
            }
            Some(byte) => {
                self.error(format!("'{}' is invalid after a value. Expected either ',', '}}', or ']'.", show(byte)))
            }
        }
    }

    /// Skips the colon after a name. As in .NET, no comment may come before
    /// it.
    #[inline]
    pub(crate) fn colon(&mut self) -> Result<()> {
        match self.skip_white_space() {
            Some(b':') => {
                self.position += 1;
                Ok(())
            }
            Some(byte) => {
                Err(self.error(format!("'{}' is invalid after a property name. Expected a ':'.", show(byte))))
            }
            None => Err(self.error("Expected a value, but instead reached end of data.")),
        }
    }

    /// Skips a value and returns its text. Uses no stack space for nested
    /// values.
    pub(crate) fn skip_value(&mut self) -> Result<&'de str> {
        // Whether each of the containers around the value is an object.
        let mut containers: Vec<bool> = Vec::new();
        let first = self.value_start()?;
        let start = self.position;
        let mut byte = first;
        loop {
            let mut is_first = false;
            match byte {
                b'"' => {
                    self.string()?;
                }
                b'-' | b'0'..=b'9' => {
                    self.number()?;
                }
                b't' => self.literal("true")?,
                b'f' => self.literal("false")?,
                b'n' => self.literal("null")?,
                b'[' => {
                    self.begin("array")?;
                    containers.push(false);
                    is_first = true;
                }
                b'{' => {
                    self.begin("object")?;
                    containers.push(true);
                    is_first = true;
                }
                other => return Err(self.invalid_start(other)),
            }
            // Leave all containers that end here.
            loop {
                let Some(&is_object) = containers.last() else {
                    return Ok(&self.json[start..self.position]);
                };
                if !is_object && self.next_element(is_first)? {
                    break;
                }
                if is_object && self.next_property(is_first)? {
                    self.string()?;
                    self.colon()?;
                    break;
                }
                containers.pop();
                is_first = false;
            }
            byte = self.value_start()?;
        }
    }

    /// Takes the comments and trailing commas out of the text of a value that has
    /// been read, so that it is JSON for others too.
    pub(crate) fn clean<'a>(&self, json: &'a str) -> Cow<'a, str> {
        if !self.skip_comments && !self.allow_trailing_commas {
            return Cow::Borrowed(json);
        }
        let mut out = String::with_capacity(json.len());
        // Where the last comma is, until a value follows.
        let mut comma: Option<usize> = None;
        let mut rest = json;
        while let Some(c) = rest.chars().next() {
            let len = match c {
                '/' if rest.starts_with("//") => rest.find(['\n', '\r']).unwrap_or(rest.len()),
                '/' => rest[2..].find("*/").map_or(rest.len(), |end| end + 4),
                '"' => string_len(rest),
                _ => c.len_utf8(),
            };
            match c {
                '/' => {}
                ',' => {
                    comma = Some(out.len());
                    out.push(',');
                }
                ']' | '}' => {
                    if let Some(at) = comma.take() {
                        out.remove(at);
                    }
                    out.push(c);
                }
                _ => {
                    if !c.is_ascii_whitespace() {
                        comma = None;
                    }
                    out.push_str(&rest[..len]);
                }
            }
            rest = &rest[len..];
        }
        if out.len() == json.len() { Cow::Borrowed(json) } else { Cow::Owned(out) }
    }
}

/// The length of the string that `text` starts with, with its quotes.
fn string_len(text: &str) -> usize {
    let mut is_escaped = false;
    for (i, byte) in text.bytes().enumerate().skip(1) {
        match byte {
            _ if is_escaped => is_escaped = false,
            b'\\' => is_escaped = true,
            b'"' => return i + 1,
            _ => {}
        }
    }
    text.len()
}

impl<'de> RawString<'de> {
    /// The characters of the string. `None` if it has half of a surrogate
    /// pair.
    #[inline]
    pub(crate) fn decode(&self) -> Option<Cow<'de, str>> {
        if self.has_escapes { unescape(self.text).map(Cow::Owned) } else { Some(Cow::Borrowed(self.text)) }
    }
}

/// `text` has been checked: each escape is complete.
fn unescape(text: &str) -> Option<String> {
    let mut out = String::with_capacity(text.len());
    let mut parts = text.split('\\');
    out.push_str(parts.next()?);
    while let Some(part) = parts.next() {
        let Some(&kind) = part.as_bytes().first() else {
            // Two backslashes: the text up to the next one is plain.
            out.push('\\');
            out.push_str(parts.next()?);
            continue;
        };
        if kind != b'u' {
            out.push(match kind {
                b'b' => '\u{8}',
                b'f' => '\u{c}',
                b'n' => '\n',
                b'r' => '\r',
                b't' => '\t',
                other => char::from(other),
            });
            out.push_str(&part[1..]);
            continue;
        }
        let unit = |part: &str| u16::from_str_radix(part.get(1..5)?, 16).ok();
        let high = unit(part)?;
        if let 0xd800..=0xdfff = high {
            // The other half has to follow at once.
            let next = parts.next().filter(|next| part.len() == 5 && next.starts_with('u'))?;
            out.push(char::decode_utf16([high, unit(next)?]).next()?.ok()?);
            out.push_str(&next[5..]);
        } else {
            out.push(char::from_u32(u32::from(high))?);
            out.push_str(&part[5..]);
        }
    }
    Some(out)
}
