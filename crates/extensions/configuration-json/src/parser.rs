//! `JsonConfigurationFileParser`: flattens a JSON document into
//! configuration keys.
//!
//! Accepts what `System.Text.Json` accepts with
//! `JsonCommentHandling.Skip` and `AllowTrailingCommas = true`: RFC 8259
//! JSON plus `//` and `/* */` comments and trailing commas, with a maximum
//! nesting depth of 64 and an optional UTF-8 byte order mark.

use rustnet_extensions_configuration::ConfigurationData;
use rustnet_system::{Exception, Result};

const MAX_DEPTH: usize = 64;

/// Parses `bytes` into configuration data.
pub fn parse(bytes: &[u8]) -> Result<ConfigurationData> {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let mut p = Parser { bytes, pos: 0, data: ConfigurationData::new(), path: String::new() };
    p.document().map_err(|e| Exception::format("Could not parse the JSON file.").with_inner(e))?;
    Ok(p.data)
}

struct Parser<'a> {
    bytes: &'a [u8],
    pos: usize,
    data: ConfigurationData,
    /// The current key path; segments are appended and truncated as the
    /// parser descends and returns, so no stack of strings is needed.
    path: String,
}

impl Parser<'_> {
    fn error(&self, what: impl std::fmt::Display) -> Exception {
        let consumed = &self.bytes[..self.pos.min(self.bytes.len())];
        let line = consumed.iter().filter(|b| **b == b'\n').count();
        let column = consumed.iter().rev().take_while(|b| **b != b'\n').count();
        Exception::format(format!("{what} LineNumber: {line} | BytePositionInLine: {column}."))
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn skip_trivia(&mut self) -> Result<()> {
        loop {
            match self.peek() {
                Some(b' ' | b'\t' | b'\n' | b'\r') => self.pos += 1,
                Some(b'/') => match self.bytes.get(self.pos + 1) {
                    Some(b'/') => {
                        self.pos += 2;
                        while let Some(b) = self.peek() {
                            if b == b'\n' || b == b'\r' {
                                break;
                            }
                            self.pos += 1;
                        }
                    }
                    Some(b'*') => {
                        let start = self.pos;
                        self.pos += 2;
                        loop {
                            match self.peek() {
                                None => {
                                    self.pos = start;
                                    return Err(self.error("Expected end of comment, but instead reached end of data."));
                                }
                                Some(b'*') if self.bytes.get(self.pos + 1) == Some(&b'/') => {
                                    self.pos += 2;
                                    break;
                                }
                                _ => self.pos += 1,
                            }
                        }
                    }
                    _ => return Err(self.error("'/' is invalid after a value. Expected either ',', '}', or ']'.")),
                },
                _ => return Ok(()),
            }
        }
    }

    fn document(&mut self) -> Result<()> {
        self.skip_trivia()?;
        match self.peek() {
            Some(b'{') => {}
            None => return Err(self.error("The input does not contain any JSON tokens. Expected the input to start with a valid JSON token, while isFinalBlock is true.")),
            Some(_) => {
                let kind = self.value_kind();
                return Err(Exception::format(format!(
                    "Top-level JSON element must be an object. Instead, '{kind}' was found."
                )));
            }
        }
        self.object(0)?;
        self.skip_trivia()?;
        if self.pos < self.bytes.len() {
            return Err(self.error(format!(
                "'{}' is invalid after a single JSON value. Expected end of data.",
                self.bytes[self.pos] as char
            )));
        }
        Ok(())
    }

    fn value_kind(&self) -> &'static str {
        match self.peek() {
            Some(b'[') => "Array",
            Some(b'"') => "String",
            Some(b't') => "True",
            Some(b'f') => "False",
            Some(b'n') => "Null",
            _ => "Number",
        }
    }

    fn push(&mut self, segment: &str) -> usize {
        let len = self.path.len();
        if !self.path.is_empty() {
            self.path.push(':');
        }
        self.path.push_str(segment);
        len
    }

    fn set(&mut self, value: Option<String>) -> Result<()> {
        if self.data.contains_key(&self.path) {
            return Err(Exception::format(format!("A duplicate key '{}' was found.", self.path)));
        }
        self.data.insert(self.path.clone(), value);
        Ok(())
    }

    fn object(&mut self, depth: usize) -> Result<()> {
        if depth >= MAX_DEPTH {
            return Err(self.error(format!(
                "The maximum configured depth of {MAX_DEPTH} has been exceeded. Cannot read next JSON object."
            )));
        }
        self.pos += 1; // '{'
        let mut empty = true;
        loop {
            self.skip_trivia()?;
            match self.peek() {
                Some(b'}') => {
                    self.pos += 1;
                    break;
                }
                Some(b'"') => {}
                Some(c) => return Err(self.error(format!("'{}' is an invalid start of a property name. Expected a '\"'.", c as char))),
                None => return Err(self.error("Expected depth to be zero at the end of the JSON payload. There is an open JSON object or array that should be closed.")),
            }
            let key = self.string()?;
            self.skip_trivia()?;
            if self.peek() != Some(b':') {
                return Err(self.error("'\"' is invalid after a property name. Expected a ':'."));
            }
            self.pos += 1;
            let saved = self.push(&key);
            self.value(depth + 1)?;
            self.path.truncate(saved);
            empty = false;
            self.skip_trivia()?;
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    break;
                }
                Some(c) => return Err(self.error(format!("'{}' is invalid after a value. Expected either ',', '}}', or ']'.", c as char))),
                None => return Err(self.error("Expected depth to be zero at the end of the JSON payload. There is an open JSON object or array that should be closed.")),
            }
        }
        if empty && !self.path.is_empty() {
            self.set(None)?;
        }
        Ok(())
    }

    fn array(&mut self, depth: usize) -> Result<()> {
        if depth >= MAX_DEPTH {
            return Err(self.error(format!(
                "The maximum configured depth of {MAX_DEPTH} has been exceeded. Cannot read next JSON array."
            )));
        }
        self.pos += 1; // '['
        let mut index = 0usize;
        let mut buf = itoa_buf();
        loop {
            self.skip_trivia()?;
            if self.peek() == Some(b']') {
                self.pos += 1;
                break;
            }
            if self.peek().is_none() {
                return Err(self.error("Expected depth to be zero at the end of the JSON payload. There is an open JSON object or array that should be closed."));
            }
            let saved = self.push(format_index(&mut buf, index));
            self.value(depth + 1)?;
            self.path.truncate(saved);
            index += 1;
            self.skip_trivia()?;
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    break;
                }
                Some(c) => return Err(self.error(format!("'{}' is invalid after a value. Expected either ',', '}}', or ']'.", c as char))),
                None => return Err(self.error("Expected depth to be zero at the end of the JSON payload. There is an open JSON object or array that should be closed.")),
            }
        }
        if index == 0 && !self.path.is_empty() {
            self.set(Some(String::new()))?;
        }
        Ok(())
    }

    fn value(&mut self, depth: usize) -> Result<()> {
        self.skip_trivia()?;
        match self.peek() {
            Some(b'{') => self.object(depth),
            Some(b'[') => self.array(depth),
            Some(b'"') => {
                let s = self.string()?;
                self.set(Some(s))
            }
            Some(b't') => self.literal(b"true", Some("True")),
            Some(b'f') => self.literal(b"false", Some("False")),
            Some(b'n') => self.literal(b"null", None),
            Some(b'-' | b'0'..=b'9') => {
                let n = self.number()?;
                self.set(Some(n))
            }
            Some(c) => Err(self.error(format!("'{}' is an invalid start of a value.", c as char))),
            None => Err(self.error("Expected a value, but instead reached end of data.")),
        }
    }

    fn literal(&mut self, text: &[u8], value: Option<&str>) -> Result<()> {
        if self.bytes[self.pos..].starts_with(text) {
            self.pos += text.len();
            self.set(value.map(str::to_owned))
        } else {
            Err(self.error(format!(
                "'{}' is an invalid JSON literal. Expected the literal '{}'.",
                self.bytes[self.pos] as char,
                String::from_utf8_lossy(text)
            )))
        }
    }

    fn number(&mut self) -> Result<String> {
        let start = self.pos;
        let digits = |p: &mut Self| {
            let s = p.pos;
            while matches!(p.peek(), Some(b'0'..=b'9')) {
                p.pos += 1;
            }
            p.pos > s
        };
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        match self.peek() {
            Some(b'0') => self.pos += 1,
            Some(b'1'..=b'9') => {
                digits(self);
            }
            _ => return Err(self.error("Expected a digit ('0'-'9') at the start of a number.")),
        }
        if self.peek() == Some(b'.') {
            self.pos += 1;
            if !digits(self) {
                return Err(self.error("'.' must be followed by a digit ('0'-'9')."));
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if !digits(self) {
                return Err(self.error("An exponent must be followed by a digit ('0'-'9')."));
            }
        }
        if let Some(c) = self.peek().filter(|c| !matches!(c, b',' | b'}' | b']' | b' ' | b'\t' | b'\n' | b'\r' | b'/'))
        {
            return Err(self.error(format!("'{}' is invalid within a number, immediately after a digit.", c as char)));
        }
        // ASCII digits and signs only, so this is valid UTF-8.
        Ok(String::from_utf8_lossy(&self.bytes[start..self.pos]).into_owned())
    }

    fn string(&mut self) -> Result<String> {
        self.pos += 1; // opening quote
        let mut out: Vec<u8> = Vec::new();
        loop {
            let run_start = self.pos;
            while let Some(b) = self.peek() {
                if b == b'"' || b == b'\\' || b < 0x20 {
                    break;
                }
                self.pos += 1;
            }
            out.extend_from_slice(&self.bytes[run_start..self.pos]);
            match self.peek() {
                Some(b'"') => {
                    self.pos += 1;
                    return String::from_utf8(out)
                        .map_err(|_| self.error("Cannot read invalid UTF-8 JSON text as string."));
                }
                Some(b'\\') => {
                    self.pos += 1;
                    let c = self
                        .peek()
                        .ok_or_else(|| self.error("Expected end of string, but instead reached end of data."))?;
                    self.pos += 1;
                    match c {
                        b'"' => out.push(b'"'),
                        b'\\' => out.push(b'\\'),
                        b'/' => out.push(b'/'),
                        b'b' => out.push(0x08),
                        b'f' => out.push(0x0c),
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'u' => {
                            let ch = self.unicode_escape()?;
                            let mut buf = [0u8; 4];
                            out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                        }
                        _ => return Err(self.error(format!("'{}' is not a valid escapable character within a JSON string. The string should be correctly escaped.", c as char))),
                    }
                }
                Some(_) => {
                    return Err(
                        self.error("'0x' is invalid within a JSON string. The string should be correctly escaped.")
                    );
                }
                None => return Err(self.error("Expected end of string, but instead reached end of data.")),
            }
        }
    }

    fn hex4(&mut self) -> Result<u32> {
        let digits = self
            .bytes
            .get(self.pos..self.pos + 4)
            .ok_or_else(|| self.error("Expected end of string, but instead reached end of data."))?;
        let s = std::str::from_utf8(digits).ok().filter(|s| s.bytes().all(|b| b.is_ascii_hexdigit()));
        let v = s
            .and_then(|s| u32::from_str_radix(s, 16).ok())
            .ok_or_else(|| self.error("'\\u' must be followed by four hexadecimal digits."))?;
        self.pos += 4;
        Ok(v)
    }

    fn unicode_escape(&mut self) -> Result<char> {
        let first = self.hex4()?;
        let code = match first {
            0xD800..=0xDBFF => {
                if self.bytes.get(self.pos..self.pos + 2) != Some(b"\\u") {
                    return Err(self.error("Cannot read invalid UTF-16 JSON text as string. Invalid surrogate value."));
                }
                self.pos += 2;
                let second = self.hex4()?;
                if !(0xDC00..=0xDFFF).contains(&second) {
                    return Err(self.error("Cannot read invalid UTF-16 JSON text as string. Invalid surrogate value."));
                }
                0x10000 + ((first - 0xD800) << 10) + (second - 0xDC00)
            }
            0xDC00..=0xDFFF => {
                return Err(self.error("Cannot read invalid UTF-16 JSON text as string. Invalid surrogate value."));
            }
            c => c,
        };
        char::from_u32(code).ok_or_else(|| self.error("Cannot read invalid UTF-16 JSON text as string."))
    }
}

fn itoa_buf() -> String {
    String::with_capacity(8)
}

fn format_index(buf: &mut String, index: usize) -> &str {
    use std::fmt::Write;
    buf.clear();
    let _ = write!(buf, "{index}");
    buf
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pairs(json: &str) -> Vec<(String, Option<String>)> {
        let mut v: Vec<_> =
            parse(json.as_bytes()).unwrap().iter().map(|(k, v)| (k.to_owned(), v.map(str::to_owned))).collect();
        v.sort();
        v
    }

    fn err(json: &str) -> String {
        let e = parse(json.as_bytes()).unwrap_err();
        assert_eq!(e.message(), "Could not parse the JSON file.");
        e.inner_exception().unwrap().message()
    }

    #[test]
    fn flattens() {
        let p = pairs(
            r#"{ "a": { "b": 1, "c": [true, false, null, "x", { "d": -1.5e3 }] }, "e": {}, "f": [], "g": "\u00e9\ud83d\ude00\n" }"#,
        );
        let s = |k: &str, v: Option<&str>| (k.to_owned(), v.map(str::to_owned));
        assert_eq!(
            p,
            [
                s("a:b", Some("1")),
                s("a:c:0", Some("True")),
                s("a:c:1", Some("False")),
                s("a:c:2", None),
                s("a:c:3", Some("x")),
                s("a:c:4:d", Some("-1.5e3")),
                s("e", None),
                s("f", Some("")),
                s("g", Some("é😀\n")),
            ]
        );
    }

    #[test]
    fn comments_trailing_commas_and_bom() {
        let p = pairs("\u{feff}{ // line\n \"a\": 1, /* block */ \"b\": [1, 2,], }");
        assert_eq!(p.len(), 3);
    }

    #[test]
    fn errors() {
        assert_eq!(err("[1]"), "Top-level JSON element must be an object. Instead, 'Array' was found.");
        assert_eq!(err("{\"a\":1, \"A\":2}"), "A duplicate key 'A' was found.");
        assert!(err("{\"a\": tru}").contains("invalid JSON literal"));
        assert!(err("{\"a\": 01}").contains("invalid within a number"));
        assert!(err("{\"a\": 1").contains("open JSON object"));
        assert!(err("{\"a\": 1} x").contains("Expected end of data"));
        assert!(err("{\"a\": \"\\x\"}").contains("not a valid escapable character"));
        assert!(err("{\"a\": \"\\ud800\"}").contains("surrogate"));
        assert!(err("{a: 1}").contains("property name"));
        assert!(err("").contains("does not contain any JSON tokens"));
        assert!(err("{\n  \"a\": ?}").contains("LineNumber: 1 | BytePositionInLine: 7."));
        let deep = format!("{}{}", "{\"a\":".repeat(70), "}".repeat(70));
        assert!(err(&deep).contains("maximum configured depth of 64"));
    }
}
