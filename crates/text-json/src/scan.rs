//! Finds where the tokens of JSON end, for both readers, and has the messages
//! of `Utf8JsonReader`.

use std::fmt;

/// What is wrong with a JSON text. Shown as the message of .NET.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Syntax {
    NoTokens,
    /// The end comes inside of an array or object.
    Open,
    InvalidStart(u8),
    AfterSingleValue(u8),
    AfterValue(u8),
    AfterComment(u8),
    Unmatched(u8),
    ArrayDepth(usize),
    ObjectDepth(usize),
    TrailingCommaInArray,
    TrailingCommaInObject,
    /// The end comes after a comma.
    EndAfterComma,
    PropertyStart(u8),
    AfterPropertyName(u8),
    /// The end comes after the name of a property.
    EndAfterPropertyName,
    /// What was found, and the literal it should be.
    Literal(Box<(String, &'static str)>),
    LeadingZero(u8),
    EndOfNumber(u8),
    EndOfFraction(u8),
    NoDigitAfterSign(u8),
    NoDigitAfterPoint(u8),
    EndInNumber,
    InvalidInString(u8),
    InvalidEscape(u8),
    InvalidHexDigit(u8),
    EndInString,
    CommentStart(u8),
    EndAtCommentStart,
    EndInComment,
    LineSeparatorInComment,
}

/// A byte as .NET shows it in a message.
struct Shown(u8);

impl fmt::Display for Shown {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if (0x20..0x7f).contains(&self.0) {
            write!(f, "'{}'", char::from(self.0))
        } else {
            write!(f, "'0x{:02X}'", self.0)
        }
    }
}

impl fmt::Display for Syntax {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        const ESCAPED: &str = "The string should be correctly escaped.";
        const TRAILING_COMMA: &str = "contains a trailing comma at the end which is not supported in this mode. \
                                      Change the reader options.";
        match self {
            Self::NoTokens => f.write_str(
                "The input does not contain any JSON tokens. Expected the input to start with a valid JSON token, \
                 when isFinalBlock is true.",
            ),
            Self::Open => f.write_str(
                "Expected depth to be zero at the end of the JSON payload. There is an open JSON object or array \
                 that should be closed.",
            ),
            Self::InvalidStart(byte) => write!(f, "{} is an invalid start of a value.", Shown(*byte)),
            Self::AfterSingleValue(byte) => {
                write!(f, "{} is invalid after a single JSON value. Expected end of data.", Shown(*byte))
            }
            Self::AfterValue(byte) => {
                write!(f, "{} is invalid after a value. Expected either ',', '}}', or ']'.", Shown(*byte))
            }
            Self::AfterComment(byte) => {
                write!(f, "{} is an invalid start of a property name or value, after a comment.", Shown(*byte))
            }
            Self::Unmatched(byte) => write!(f, "{} is invalid without a matching open.", Shown(*byte)),
            Self::ArrayDepth(max) => {
                write!(f, "The maximum configured depth of {max} has been exceeded. Cannot read next JSON array.")
            }
            Self::ObjectDepth(max) => {
                write!(f, "The maximum configured depth of {max} has been exceeded. Cannot read next JSON object.")
            }
            Self::TrailingCommaInArray => write!(f, "The JSON array {TRAILING_COMMA}"),
            Self::TrailingCommaInObject => write!(f, "The JSON object {TRAILING_COMMA}"),
            Self::EndAfterComma => {
                f.write_str("Expected start of a property name or value, but instead reached end of data.")
            }
            Self::PropertyStart(byte) => {
                write!(f, "{} is an invalid start of a property name. Expected a '\"'.", Shown(*byte))
            }
            Self::AfterPropertyName(byte) => {
                write!(f, "{} is invalid after a property name. Expected a ':'.", Shown(*byte))
            }
            Self::EndAfterPropertyName => f.write_str("Expected a value, but instead reached end of data."),
            Self::Literal(literal) => {
                let (found, expected) = &**literal;
                write!(f, "'{found}' is an invalid JSON literal. Expected the literal '{expected}'.")
            }
            Self::LeadingZero(byte) => write!(f, "Invalid leading zero before {}.", Shown(*byte)),
            Self::EndOfNumber(byte) => {
                write!(f, "{} is an invalid end of a number. Expected a delimiter.", Shown(*byte))
            }
            Self::EndOfFraction(byte) => {
                write!(f, "{} is an invalid end of a number. Expected 'E' or 'e'.", Shown(*byte))
            }
            Self::NoDigitAfterSign(byte) => write!(
                f,
                "{} is invalid within a number, immediately after a sign character ('+' or '-'). Expected a digit \
                 ('0'-'9').",
                Shown(*byte)
            ),
            Self::NoDigitAfterPoint(byte) => write!(
                f,
                "{} is invalid within a number, immediately after a decimal point ('.'). Expected a digit ('0'-'9').",
                Shown(*byte)
            ),
            Self::EndInNumber => f.write_str("Expected a digit ('0'-'9'), but instead reached end of data."),
            Self::InvalidInString(byte) => {
                write!(f, "{} is invalid within a JSON string. {ESCAPED}", Shown(*byte))
            }
            Self::InvalidEscape(byte) => {
                write!(f, "{} is an invalid escapable character within a JSON string. {ESCAPED}", Shown(*byte))
            }
            Self::InvalidHexDigit(byte) => {
                write!(f, "{} is not a hex digit following '\\u' within a JSON string. {ESCAPED}", Shown(*byte))
            }
            Self::EndInString => f.write_str("Expected end of string, but instead reached end of data."),
            Self::CommentStart(byte) => write!(
                f,
                "{} is invalid after '/' at the beginning of the comment. Expected either '/' or '*'.",
                Shown(*byte)
            ),
            Self::EndAtCommentStart => f.write_str("Unexpected end of data while reading a comment."),
            Self::EndInComment => f.write_str("Expected end of comment, but instead reached end of data."),
            Self::LineSeparatorInComment => {
                f.write_str("Found invalid line or paragraph separator character while reading a comment.")
            }
        }
    }
}

#[derive(Debug)]
pub(crate) struct ScanError {
    pub(crate) syntax: Syntax,
    pub(crate) position: usize,
    /// The text only ends too early: more of it could make it valid.
    pub(crate) is_incomplete: bool,
}

pub(crate) type Result<T> = std::result::Result<T, ScanError>;

#[cold]
pub(crate) fn invalid<T>(syntax: Syntax, position: usize) -> Result<T> {
    Err(ScanError { syntax, position, is_incomplete: false })
}

#[cold]
pub(crate) fn incomplete<T>(syntax: Syntax, position: usize) -> Result<T> {
    Err(ScanError { syntax, position, is_incomplete: true })
}

/// Skips white space.
#[inline]
pub(crate) fn white_space(json: &[u8], mut position: usize) -> usize {
    while let Some(b' ' | b'\n' | b'\r' | b'\t') = json.get(position) {
        position += 1;
    }
    position
}

/// `true`, `false` or `null`, of which the first letter is known. Returns
/// its end.
#[inline]
pub(crate) fn literal(json: &[u8], start: usize, literal: &'static str) -> Result<usize> {
    if json[start..].starts_with(literal.as_bytes()) {
        return Ok(start + literal.len());
    }
    invalid_literal(&json[start..], start, literal)
}

#[cold]
fn invalid_literal(rest: &[u8], start: usize, literal: &'static str) -> Result<usize> {
    let same = rest.iter().zip(literal.as_bytes()).take_while(|(a, b)| a == b).count();
    // Not more than fits the message.
    let found = String::from_utf8_lossy(&rest[..rest.len().min(64)]);
    let found = found.chars().take_while(|c| c.is_alphanumeric()).take(10).collect();
    let syntax = Syntax::Literal(Box::new((found, literal)));
    if same == rest.len() { incomplete(syntax, start + same) } else { invalid(syntax, start + same) }
}

pub(crate) struct Number {
    pub(crate) end: usize,
    pub(crate) is_integer: bool,
}

#[inline]
fn digits(json: &[u8], mut position: usize) -> usize {
    while let Some(b'0'..=b'9') = json.get(position) {
        position += 1;
    }
    position
}

/// The number that starts with a digit or a minus sign at `start`. More
/// digits may follow if it ends with the text.
#[inline]
pub(crate) fn number(json: &[u8], start: usize) -> Result<Number> {
    let mut position = start;
    let mut is_integer = true;
    if json.get(position) == Some(&b'-') {
        position += 1;
        expect_digit(json, position, Syntax::NoDigitAfterSign)?;
    }
    if json.get(position) == Some(&b'0') {
        position += 1;
        if let Some(digit @ b'0'..=b'9') = json.get(position) {
            return invalid(Syntax::LeadingZero(*digit), position);
        }
    } else {
        position = digits(json, position);
    }
    if json.get(position) == Some(&b'.') {
        is_integer = false;
        position += 1;
        expect_digit(json, position, Syntax::NoDigitAfterPoint)?;
        position = digits(json, position);
    }
    let has_exponent = matches!(json.get(position), Some(b'e' | b'E'));
    if has_exponent {
        position += 1;
        if let Some(b'+' | b'-') = json.get(position) {
            position += 1;
        }
        expect_digit(json, position, Syntax::NoDigitAfterSign)?;
        position = digits(json, position);
    }
    match json.get(position) {
        None | Some(b',' | b']' | b'}' | b' ' | b'\n' | b'\r' | b'\t' | b'/') => {
            Ok(Number { end: position, is_integer: is_integer && !has_exponent })
        }
        Some(byte) if is_integer || has_exponent => invalid(Syntax::EndOfNumber(*byte), position),
        Some(byte) => invalid(Syntax::EndOfFraction(*byte), position),
    }
}

#[inline]
fn expect_digit(json: &[u8], position: usize, syntax: fn(u8) -> Syntax) -> Result<()> {
    match json.get(position) {
        Some(b'0'..=b'9') => Ok(()),
        Some(byte) => invalid(syntax(*byte), position),
        None => incomplete(Syntax::EndInNumber, position),
    }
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

pub(crate) struct Text {
    /// Where its last quote is.
    pub(crate) end: usize,
    pub(crate) has_escapes: bool,
}

/// The string whose first character, after the quote, is at `start`.
#[inline]
pub(crate) fn string(json: &[u8], start: usize) -> Result<Text> {
    let mut position = start;
    let mut has_escapes = false;
    loop {
        while let Some(chunk) = json.get(position..position + 8) {
            // The slice has 8 bytes.
            let plain = plain_bytes(chunk.try_into().unwrap_or_default());
            position += plain;
            if plain < 8 {
                break;
            }
        }
        match json.get(position) {
            Some(b'"') => return Ok(Text { end: position, has_escapes }),
            Some(b'\\') => {
                has_escapes = true;
                position = escape(json, position + 1)?;
            }
            Some(byte @ 0..0x20) => return invalid(Syntax::InvalidInString(*byte), position),
            Some(_) => position += 1,
            None => return incomplete(Syntax::EndInString, position),
        }
    }
}

/// Skips the rest of an escape sequence, after its backslash.
fn escape(json: &[u8], position: usize) -> Result<usize> {
    match json.get(position) {
        Some(b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't') => Ok(position + 1),
        Some(b'u') => {
            for position in position + 1..position + 5 {
                match json.get(position) {
                    Some(byte) if byte.is_ascii_hexdigit() => {}
                    Some(byte) => return invalid(Syntax::InvalidHexDigit(*byte), position),
                    None => return incomplete(Syntax::EndInString, position),
                }
            }
            Ok(position + 5)
        }
        Some(byte) => invalid(Syntax::InvalidEscape(*byte), position),
        None => incomplete(Syntax::EndInString, position),
    }
}

pub(crate) struct Comment {
    /// Where the text between its delimiters ends. It starts two bytes after
    /// the comment.
    pub(crate) text_end: usize,
    /// Behind the comment, and the line break after a `//` comment.
    pub(crate) end: usize,
    /// It is a `//` comment that the end of the text may have cut off.
    pub(crate) is_open: bool,
}

/// The comment that starts with the slash at `start`.
pub(crate) fn comment(json: &[u8], start: usize) -> Result<Comment> {
    let text_start = start + 2;
    match json.get(start + 1) {
        Some(b'/') => {
            let text = &json[text_start..];
            let len = text.iter().position(|b| matches!(b, b'\n' | b'\r'));
            let text_end = text_start + len.unwrap_or(text.len());
            let is_separator = |bytes: &[u8]| matches!(bytes, [0xe2, 0x80, 0xa8 | 0xa9]);
            if json[text_start..text_end].windows(3).any(is_separator) {
                return invalid(Syntax::LineSeparatorInComment, start);
            }
            let (line_break, is_open) = match json[text_end..] {
                [b'\r', b'\n', ..] => (2, false),
                [b'\r'] => (1, true),
                [_, ..] => (1, false),
                [] => (0, true),
            };
            Ok(Comment { text_end, end: text_end + line_break, is_open })
        }
        Some(b'*') => match json[text_start..].windows(2).position(|bytes| bytes == b"*/") {
            Some(len) => Ok(Comment { text_end: text_start + len, end: text_start + len + 2, is_open: false }),
            None => incomplete(Syntax::EndInComment, start),
        },
        Some(byte) => invalid(Syntax::CommentStart(*byte), start),
        None => incomplete(Syntax::EndAtCommentStart, start),
    }
}

/// Half of a surrogate pair in a string: no characters stand for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BadSurrogate {
    /// Nothing follows the first half.
    Incomplete,
    /// This is not a second half, or one without a first.
    Invalid(u16),
}

impl fmt::Display for BadSurrogate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Incomplete => {
                f.write_str("Cannot read incomplete UTF-16 JSON text as string with missing low surrogate.")
            }
            Self::Invalid(unit) => {
                write!(f, "Cannot read invalid UTF-16 JSON text as string. Invalid surrogate value: '0x{unit:02X}'.")
            }
        }
    }
}

/// The characters of a string. `text` has been checked: each escape is
/// complete.
pub(crate) fn unescape(text: &str) -> std::result::Result<String, BadSurrogate> {
    // The escapes have been checked, so none of these defaults is used.
    let unit = |part: &str| part.get(1..5).and_then(|hex| u16::from_str_radix(hex, 16).ok()).unwrap_or_default();
    let mut out = String::with_capacity(text.len());
    let mut parts = text.split('\\');
    out.push_str(parts.next().unwrap_or_default());
    while let Some(part) = parts.next() {
        let Some(&kind) = part.as_bytes().first() else {
            // Two backslashes: the text up to the next one is plain.
            out.push('\\');
            out.push_str(parts.next().unwrap_or_default());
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
        let high = unit(part);
        if let 0xd800..=0xdfff = high {
            if high >= 0xdc00 {
                return Err(BadSurrogate::Invalid(high));
            }
            // The other half has to follow at once.
            let Some(next) = parts.next().filter(|next| part.len() == 5 && next.starts_with('u')) else {
                return Err(BadSurrogate::Incomplete);
            };
            let low = unit(next);
            let pair = char::decode_utf16([high, low]).next().and_then(|c| c.ok());
            out.push(pair.ok_or(BadSurrogate::Invalid(low))?);
            out.push_str(&next[5..]);
        } else {
            out.push(char::from_u32(u32::from(high)).unwrap_or(char::REPLACEMENT_CHARACTER));
            out.push_str(&part[5..]);
        }
    }
    Ok(out)
}
