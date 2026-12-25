//! Finds out whether a buffer has the whole next value, without reading it
//! again when more bytes have come.

use crate::reader::plain_bytes;
use crate::{JsonCommentHandling, JsonSerializerOptions};

/// Looks only at strings, brackets and comments. Wherever that is not enough,
/// because the text is not JSON, [`scan`](Self::scan) says that the value is
/// there, or waits for the end of the data: then the reader finds the error.
pub(crate) struct ValueScanner {
    offset: usize,
    state: State,
    /// How many brackets are open in the value.
    depth: usize,
    /// More open brackets are an error for the reader.
    max_depth: usize,
    skip_comments: bool,
    /// A comma may come before the value.
    allows_comma: bool,
    has_comma: bool,
    has_comment: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    /// Before the value, or between the tokens of an array or object.
    Between,
    /// In a number, `true`, `false` or `null`.
    Scalar,
    String,
    LineComment,
    BlockComment,
}

impl ValueScanner {
    /// `outer_depth`: the arrays around the values.
    pub(crate) fn new(options: &JsonSerializerOptions, outer_depth: usize) -> Self {
        Self {
            offset: 0,
            state: State::Between,
            depth: 0,
            max_depth: options.effective_max_depth() - outer_depth,
            skip_comments: options.read_comment_handling == JsonCommentHandling::Skip,
            allows_comma: false,
            has_comma: false,
            has_comment: false,
        }
    }

    /// How far it has looked.
    pub(crate) fn offset(&self) -> usize {
        self.offset
    }

    /// Starts to look for another value.
    pub(crate) fn restart(&mut self, offset: usize, allows_comma: bool) {
        *self = Self {
            offset,
            state: State::Between,
            depth: 0,
            allows_comma,
            has_comma: false,
            has_comment: false,
            ..*self
        };
    }

    /// The first `count` bytes have been taken out of the buffer.
    pub(crate) fn shift(&mut self, count: usize) {
        self.offset -= count;
    }

    /// Whether there was only white space so far, which the reader doesn't
    /// need to see. It does check comments.
    pub(crate) fn has_only_white_space(&self) -> bool {
        self.state == State::Between && self.depth == 0 && !self.has_comma && !self.has_comment
    }

    /// Skips white space and comments. The first byte after them, if it is
    /// in the buffer.
    pub(crate) fn skip_trivia(&mut self, bytes: &[u8]) -> Option<u8> {
        loop {
            let byte = *bytes.get(self.offset)?;
            match self.state {
                State::LineComment | State::BlockComment => self.comment(bytes)?,
                _ => match byte {
                    b' ' | b'\n' | b'\r' | b'\t' => self.offset += 1,
                    b'/' if self.skip_comments => {
                        if !self.begin_comment(bytes)? {
                            return Some(byte);
                        }
                    }
                    _ => return Some(byte),
                },
            }
        }
    }

    /// Whether the buffer has the whole value and, after a number, the byte
    /// that ends it.
    pub(crate) fn scan(&mut self, bytes: &[u8]) -> bool {
        self.try_scan(bytes).is_some()
    }

    /// `None` if more bytes are needed.
    fn try_scan(&mut self, bytes: &[u8]) -> Option<()> {
        loop {
            match self.state {
                State::Between => {
                    let byte = self.skip_trivia(bytes)?;
                    match byte {
                        b'"' => {
                            self.offset += 1;
                            self.state = State::String;
                        }
                        b'[' | b'{' => {
                            self.offset += 1;
                            self.depth += 1;
                            if self.depth > self.max_depth {
                                return Some(());
                            }
                        }
                        b']' | b'}' if self.depth > 0 => {
                            self.offset += 1;
                            self.depth -= 1;
                            if self.depth == 0 {
                                return Some(());
                            }
                        }
                        _ if self.depth > 0 => self.offset += 1,
                        b',' if self.allows_comma && !self.has_comma => {
                            self.offset += 1;
                            self.has_comma = true;
                        }
                        b',' | b']' | b'}' | b':' | b'/' => {
                            self.offset += 1;
                            return Some(());
                        }
                        _ => self.state = State::Scalar,
                    }
                }
                State::Scalar => {
                    let is_end = |byte: &u8| {
                        matches!(
                            byte,
                            b' ' | b'\n' | b'\r' | b'\t' | b',' | b':' | b'"' | b'/' | b'[' | b']' | b'{' | b'}'
                        )
                    };
                    match bytes[self.offset..].iter().position(is_end) {
                        Some(len) => {
                            self.offset += len;
                            return Some(());
                        }
                        None => {
                            self.offset = bytes.len();
                            return None;
                        }
                    }
                }
                State::String => {
                    self.string(bytes)?;
                    self.state = State::Between;
                    if self.depth == 0 {
                        return Some(());
                    }
                }
                State::LineComment | State::BlockComment => self.comment(bytes)?,
            }
        }
    }

    /// Goes behind the quote that ends the string.
    fn string(&mut self, bytes: &[u8]) -> Option<()> {
        loop {
            while let Some(chunk) = bytes.get(self.offset..self.offset + 8) {
                let plain = plain_bytes(chunk.try_into().unwrap_or_default());
                self.offset += plain;
                if plain < 8 {
                    break;
                }
            }
            match bytes.get(self.offset)? {
                b'"' => {
                    self.offset += 1;
                    return Some(());
                }
                b'\\' => {
                    // Stays before the backslash until the next byte is there.
                    bytes.get(self.offset + 1)?;
                    self.offset += 2;
                }
                _ => self.offset += 1,
            }
        }
    }

    /// Whether a comment starts at the slash here.
    fn begin_comment(&mut self, bytes: &[u8]) -> Option<bool> {
        self.state = match bytes.get(self.offset + 1)? {
            b'/' => State::LineComment,
            b'*' => State::BlockComment,
            _ => return Some(false),
        };
        self.offset += 2;
        self.has_comment = true;
        Some(true)
    }

    /// Goes to the end of the comment.
    fn comment(&mut self, bytes: &[u8]) -> Option<()> {
        let is_line = self.state == State::LineComment;
        let rest = &bytes[self.offset..];
        let end = if is_line {
            rest.iter().position(|byte| matches!(byte, b'\n' | b'\r'))
        } else {
            rest.windows(2).position(|pair| pair == b"*/").map(|star| star + 2)
        };
        let Some(end) = end else {
            // The last byte may be the star.
            self.offset = if is_line { bytes.len() } else { self.offset.max(bytes.len().saturating_sub(1)) };
            return None;
        };
        self.offset += end;
        self.state = State::Between;
        Some(())
    }
}
