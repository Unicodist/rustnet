//! The tokens of a JSON text, with the checks and messages of
//! `Utf8JsonReader`.

use crate::error::{Code, Error, Result};
use crate::scan::{self, ScanError, Syntax};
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
    fn error(&self, syntax: Syntax) -> Error {
        Error::at(Code::Message(syntax.to_string().into()), self.position)
    }

    #[cold]
    fn scan_error(&mut self, error: ScanError) -> Error {
        self.position = error.position;
        self.error(error.syntax)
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
        let comment = scan::comment(self.json.as_bytes(), self.position).map_err(|mut error| {
            // As in .NET, where comments aren't tokens.
            if let Syntax::CommentStart(_) | Syntax::EndAtCommentStart = error.syntax {
                error.syntax = Syntax::InvalidStart(b'/');
            }
            self.scan_error(error)
        })?;
        self.position = comment.end;
        Ok(())
    }

    #[cold]
    pub(crate) fn invalid_start(&self, byte: u8) -> Error {
        self.error(Syntax::InvalidStart(byte))
    }

    /// The first byte of a value. It may not be a valid one.
    #[inline]
    pub(crate) fn value_start(&mut self) -> Result<u8> {
        match self.peek()? {
            Some(byte) => Ok(byte),
            None if self.depth == 0 => Err(self.error(Syntax::NoTokens)),
            None => Err(self.error(Syntax::Open)),
        }
    }

    /// Checks that nothing follows the value.
    pub(crate) fn end_of_document(&mut self) -> Result<()> {
        match self.peek()? {
            None => Ok(()),
            Some(byte) => Err(self.error(Syntax::AfterSingleValue(byte))),
        }
    }

    /// `true`, `false` or `null`, of which the first letter is known.
    #[inline]
    pub(crate) fn literal(&mut self, literal: &'static str) -> Result<()> {
        let end = scan::literal(self.json.as_bytes(), self.position, literal);
        self.position = end.map_err(|error| self.scan_error(error))?;
        Ok(())
    }

    /// Reads the number that starts here, with a digit or a minus sign.
    pub(crate) fn number(&mut self) -> Result<Number<'de>> {
        let start = self.position;
        let number = scan::number(self.json.as_bytes(), start).map_err(|error| self.scan_error(error))?;
        self.position = number.end;
        if self.depth > 0 && number.end == self.json.len() {
            return Err(self.error(Syntax::EndOfNumber(self.json.as_bytes()[number.end - 1])));
        }
        Ok(Number { text: &self.json[start..number.end], is_integer: number.is_integer })
    }

    /// Reads the string that starts here with a quote.
    pub(crate) fn string(&mut self) -> Result<RawString<'de>> {
        let start = self.position + 1;
        let string = scan::string(self.json.as_bytes(), start).map_err(|error| self.scan_error(error))?;
        self.position = string.end + 1;
        Ok(RawString { text: &self.json[start..string.end], has_escapes: string.has_escapes })
    }

    /// Enters the array or object that starts here.
    pub(crate) fn begin(&mut self, kind: &str) -> Result<()> {
        if self.depth == self.max_depth {
            let syntax = if kind == "array" { Syntax::ArrayDepth } else { Syntax::ObjectDepth };
            return Err(self.error(syntax(self.max_depth)));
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
                b']' => Err(self.error(Syntax::TrailingCommaInArray)),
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
                b'}' => return Err(self.error(Syntax::TrailingCommaInObject)),
                byte => byte,
            },
            Some(byte) if is_first => byte,
            None if is_first => return Err(self.error(Syntax::Open)),
            other => return Err(self.invalid_after_value(other, b']')),
        };
        if start == b'"' {
            return Ok(true);
        }
        Err(self.error(Syntax::PropertyStart(start)))
    }

    /// Skips a comma and gives the first byte of what follows.
    fn after_comma(&mut self) -> Result<u8> {
        self.position += 1;
        if self.position == self.json.len() {
            self.position -= 1;
            return Err(self.error(Syntax::EndAfterComma));
        }
        self.peek()?.ok_or_else(|| self.error(Syntax::EndAfterComma))
    }

    #[cold]
    fn invalid_after_value(&self, found: Option<u8>, wrong_end: u8) -> Error {
        match found {
            None => self.error(Syntax::Open),
            Some(byte) if byte == wrong_end => self.error(Syntax::Unmatched(byte)),
            Some(byte) => self.error(Syntax::AfterValue(byte)),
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
            Some(byte) => Err(self.error(Syntax::AfterPropertyName(byte))),
            None => Err(self.error(Syntax::EndAfterPropertyName)),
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
        if self.has_escapes { scan::unescape(self.text).ok().map(Cow::Owned) } else { Some(Cow::Borrowed(self.text)) }
    }
}
