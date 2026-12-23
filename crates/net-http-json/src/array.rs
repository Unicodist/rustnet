//! Splits the text of a JSON array into its elements as it arrives.

use std::ops::Range;

use bytes::{Buf, BytesMut};
use rustnet_system::Result;

use crate::content::BYTE_ORDER_MARK;
use crate::error::{Position, json_exception};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    /// Before the array, where a byte order mark may be.
    Start,
    /// Before the `[`.
    BeforeArray,
    /// After the `[`: an element or `]`.
    First,
    /// After a `,`: an element.
    Next,
    /// In a number, `true`, `false` or `null`.
    Scalar,
    /// In an object or array, `depth` levels deep.
    Nested { depth: usize },
    /// In a string, inside `depth` objects and arrays.
    Text { depth: usize, escaped: bool },
    /// After an element: `,` or `]`.
    AfterElement,
    /// After the `]`.
    End,
}

/// An element's text and where it is.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Element {
    /// In [`ArraySplitter::text`].
    pub(crate) range: Range<usize>,
    pub(crate) index: usize,
    pub(crate) start: Position,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Step {
    Element(Element),
    /// More text is needed.
    More,
    End,
}

/// Finds where each element starts and ends; whether the text in between is
/// valid is left to the parser that reads it.
pub(crate) struct ArraySplitter {
    buffer: BytesMut,
    state: State,
    /// The next byte to look at.
    scan: usize,
    /// Where the current element starts; earlier text is done with.
    start: usize,
    start_position: Position,
    index: usize,
    /// The position of `scan`.
    at: Position,
}

fn is_white_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\n')
}

impl ArraySplitter {
    pub(crate) fn new() -> Self {
        ArraySplitter {
            buffer: BytesMut::new(),
            state: State::Start,
            scan: 0,
            start: 0,
            start_position: Position::default(),
            index: 0,
            at: Position::default(),
        }
    }

    pub(crate) fn push(&mut self, text: &[u8]) {
        let done = self.scan - self.pending();
        self.buffer.advance(done);
        self.scan -= done;
        self.start = 0;
        self.buffer.extend_from_slice(text);
    }

    /// How many bytes of an unfinished element there are.
    pub(crate) fn pending(&self) -> usize {
        match self.state {
            State::Scalar | State::Nested { .. } | State::Text { .. } => self.scan - self.start,
            _ => 0,
        }
    }

    pub(crate) fn text(&self) -> &[u8] {
        &self.buffer
    }

    fn step_over(&mut self, b: u8) {
        self.scan += 1;
        if b == b'\n' {
            self.at.line += 1;
            self.at.byte = 0;
        } else {
            self.at.byte += 1;
        }
    }

    fn finish_element(&mut self) -> Step {
        self.state = State::AfterElement;
        self.index += 1;
        Step::Element(Element { range: self.start..self.scan, index: self.index - 1, start: self.start_position })
    }

    fn unexpected(&self, b: u8, expected: &str) -> rustnet_system::Exception {
        // Bytes past ASCII are part of a character that may not be here yet.
        let what = if b.is_ascii_graphic() { format!("'{}'", char::from(b)) } else { format!("0x{b:02X}") };
        let path = match self.state {
            State::First | State::Next => format!("$[{}]", self.index),
            _ => "$".to_owned(),
        };
        json_exception(&format!("{what} is invalid here. Expected {expected}."), &path, self.at)
    }

    /// The next element in the text so far. `last` says no more will come.
    pub(crate) fn step(&mut self, last: bool) -> Result<Step> {
        if self.state == State::Start {
            let n = self.buffer.len().min(BYTE_ORDER_MARK.len());
            if self.buffer[..n] == BYTE_ORDER_MARK[..n] {
                if n < BYTE_ORDER_MARK.len() && !last {
                    return Ok(Step::More);
                }
                if n == BYTE_ORDER_MARK.len() {
                    self.scan = n;
                }
            }
            self.state = State::BeforeArray;
        }
        while let Some(&b) = self.buffer.get(self.scan) {
            match &mut self.state {
                State::Text { escaped: escaped @ true, .. } => *escaped = false,
                State::Text { depth, escaped } => match b {
                    b'\\' => *escaped = true,
                    b'"' if *depth == 0 => {
                        self.step_over(b);
                        return Ok(self.finish_element());
                    }
                    b'"' => self.state = State::Nested { depth: *depth },
                    _ => {}
                },
                State::Nested { depth } => match b {
                    b'"' => self.state = State::Text { depth: *depth, escaped: false },
                    b'{' | b'[' => *depth += 1,
                    b'}' | b']' => {
                        *depth -= 1;
                        if *depth == 0 {
                            self.step_over(b);
                            return Ok(self.finish_element());
                        }
                    }
                    _ => {}
                },
                State::Scalar => {
                    // The delimiter is looked at again after the element.
                    if is_white_space(b) || matches!(b, b',' | b']' | b'}' | b'[' | b'{' | b'"') {
                        return Ok(self.finish_element());
                    }
                }
                _ if is_white_space(b) => {}
                State::Start | State::BeforeArray => {
                    if b != b'[' {
                        return Err(self.unexpected(b, "an array"));
                    }
                    self.state = State::First;
                }
                State::First if b == b']' => self.state = State::End,
                State::First | State::Next => {
                    let state = match b {
                        b'{' | b'[' => State::Nested { depth: 1 },
                        b'"' => State::Text { depth: 0, escaped: false },
                        b',' | b']' | b'}' => return Err(self.unexpected(b, "a value")),
                        _ => State::Scalar,
                    };
                    self.start = self.scan;
                    self.start_position = self.at;
                    self.state = state;
                }
                State::AfterElement => match b {
                    b',' => self.state = State::Next,
                    b']' => self.state = State::End,
                    _ => return Err(self.unexpected(b, "',' or ']'")),
                },
                State::End => return Err(self.unexpected(b, "the end of the text after a single JSON value")),
            }
            self.step_over(b);
        }
        match self.state {
            State::End if last => Ok(Step::End),
            _ if last => Err(json_exception("The text ended before the JSON array did.", &self.path_at_end(), self.at)),
            _ => Ok(Step::More),
        }
    }

    fn path_at_end(&self) -> String {
        match self.state {
            State::Next | State::Scalar | State::Nested { .. } | State::Text { .. } => format!("$[{}]", self.index),
            _ => "$".to_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::JsonExceptionExt;

    /// Splits `text` given in pieces of `size` bytes.
    fn split(text: &str, size: usize) -> Result<Vec<String>> {
        let mut splitter = ArraySplitter::new();
        let mut chunks = text.as_bytes().chunks(size);
        let mut out = Vec::new();
        let mut last = false;
        loop {
            match splitter.step(last)? {
                Step::End => return Ok(out),
                Step::Element(e) => {
                    assert_eq!(e.index, out.len());
                    out.push(String::from_utf8(splitter.text()[e.range].to_vec()).unwrap());
                }
                Step::More => match chunks.next() {
                    Some(c) => splitter.push(c),
                    None => last = true,
                },
            }
        }
    }

    #[test]
    fn elements_at_every_chunk_size() {
        let text = "\u{feff} [1, -2.5e3 ,true,null,\n \"a\\\"],\\\\\", {\"k\\\\\": [\"]}\", {}]}, [[], [1]], \"é\"]\n ";
        let expected =
            ["1", "-2.5e3", "true", "null", "\"a\\\"],\\\\\"", "{\"k\\\\\": [\"]}\", {}]}", "[[], [1]]", "\"é\""];
        for size in 1..=text.len() {
            assert_eq!(split(text, size).unwrap(), expected, "{size}");
        }
        assert!(split("[]", 1).unwrap().is_empty());
        assert!(split(" [ \n ] ", 2).unwrap().is_empty());
    }

    #[test]
    fn malformed_arrays() {
        for (text, path, line, byte) in [
            ("", "$", 0, 0),
            ("{}", "$", 0, 0),
            ("null", "$", 0, 0),
            ("[", "$", 0, 1),
            ("[1", "$[0]", 0, 2),
            ("[1,", "$[1]", 0, 3),
            ("[1,\n]", "$[1]", 1, 0),
            ("[,1]", "$[0]", 0, 1),
            ("[1 2]", "$", 0, 3),
            ("[\"a\"\n\"b\"]", "$", 1, 0),
            ("[1}", "$", 0, 2),
            ("[1]]", "$", 0, 3),
            ("[{\"a\"", "$[0]", 0, 5),
            ("[\"a", "$[0]", 0, 3),
        ] {
            for size in [1, 100] {
                let ex = split(text, size).unwrap_err();
                assert_eq!(
                    (ex.path(), ex.line_number(), ex.byte_position_in_line()),
                    (Some(path), Some(line), Some(byte)),
                    "{text}"
                );
            }
        }
    }

    #[test]
    fn finished_text_is_dropped() {
        let mut splitter = ArraySplitter::new();
        splitter.push(b"[");
        for _ in 0..1000 {
            splitter.push(b"123456789,");
            assert!(matches!(splitter.step(false).unwrap(), Step::Element(_)));
            assert_eq!(splitter.step(false).unwrap(), Step::More);
            assert!(splitter.text().len() <= 20);
        }
    }
}
