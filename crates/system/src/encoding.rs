//! `System.Text.Encoding`: converting between text and bytes.
//!
//! .NET strings are UTF-16; Rust strings are UTF-8. [`Encoding`] converts a
//! `&str` to the bytes of a given encoding and back, with .NET's default
//! replacement behaviour for invalid input (U+FFFD for the Unicode encodings,
//! `?` for ASCII and Latin-1). [`Decoder`] does the same for input that
//! arrives in chunks, carrying incomplete sequences across calls, which is
//! what `StreamReader` builds on.

use crate::{Exception, Result};
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Kind {
    Utf8,
    Utf16Le,
    Utf16Be,
    Utf32Le,
    Utf32Be,
    Ascii,
    Latin1,
}

/// `System.Text.Encoding`: one of the built-in .NET encodings.
///
/// The associated constants mirror .NET's static properties. Like .NET,
/// [`Encoding::UTF8`] writes a byte order mark (its preamble) when a writer
/// asks for it, while [`Encoding::DEFAULT`] (and `File.WriteAllText`) does
/// not.
///
/// ```
/// use rustnet_system::Encoding;
///
/// let bytes = Encoding::UNICODE.get_bytes("hé");
/// assert_eq!(bytes, [0x68, 0x00, 0xE9, 0x00]);
/// assert_eq!(Encoding::UNICODE.get_string(&bytes), "hé");
/// assert_eq!(Encoding::ASCII.get_bytes("hé"), b"h?");
/// assert_eq!(Encoding::get_encoding("utf-16BE")?, Encoding::BIG_ENDIAN_UNICODE);
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Encoding {
    kind: Kind,
    emit_preamble: bool,
}

const UTF8_BOM: &[u8] = &[0xEF, 0xBB, 0xBF];
const UTF16LE_BOM: &[u8] = &[0xFF, 0xFE];
const UTF16BE_BOM: &[u8] = &[0xFE, 0xFF];
const UTF32LE_BOM: &[u8] = &[0xFF, 0xFE, 0x00, 0x00];
const UTF32BE_BOM: &[u8] = &[0x00, 0x00, 0xFE, 0xFF];

impl Encoding {
    /// `Encoding.UTF8`: UTF-8 with a byte order mark as its preamble.
    pub const UTF8: Encoding = Encoding { kind: Kind::Utf8, emit_preamble: true };
    /// `Encoding.Default` on .NET Core: UTF-8 without a byte order mark.
    pub const DEFAULT: Encoding = Encoding { kind: Kind::Utf8, emit_preamble: false };
    /// `Encoding.Unicode`: UTF-16 little endian, with a byte order mark.
    pub const UNICODE: Encoding = Encoding { kind: Kind::Utf16Le, emit_preamble: true };
    /// `Encoding.BigEndianUnicode`: UTF-16 big endian, with a byte order mark.
    pub const BIG_ENDIAN_UNICODE: Encoding = Encoding { kind: Kind::Utf16Be, emit_preamble: true };
    /// `Encoding.UTF32`: UTF-32 little endian, with a byte order mark.
    pub const UTF32: Encoding = Encoding { kind: Kind::Utf32Le, emit_preamble: true };
    /// `new UTF32Encoding(bigEndian: true, byteOrderMark: true)`.
    pub const UTF32_BIG_ENDIAN: Encoding = Encoding { kind: Kind::Utf32Be, emit_preamble: true };
    /// `Encoding.ASCII`: 7-bit US-ASCII; other characters become `?`.
    pub const ASCII: Encoding = Encoding { kind: Kind::Ascii, emit_preamble: false };
    /// `Encoding.Latin1`: ISO-8859-1; characters above U+00FF become `?`.
    pub const LATIN1: Encoding = Encoding { kind: Kind::Latin1, emit_preamble: false };

    /// `new UTF8Encoding(encoderShouldEmitUTF8Identifier)`
    pub const fn new_utf8(encoder_should_emit_utf8_identifier: bool) -> Encoding {
        Encoding { kind: Kind::Utf8, emit_preamble: encoder_should_emit_utf8_identifier }
    }

    /// `new UnicodeEncoding(bigEndian, byteOrderMark)`
    pub const fn new_unicode(big_endian: bool, byte_order_mark: bool) -> Encoding {
        Encoding { kind: if big_endian { Kind::Utf16Be } else { Kind::Utf16Le }, emit_preamble: byte_order_mark }
    }

    /// `new UTF32Encoding(bigEndian, byteOrderMark)`
    pub const fn new_utf32(big_endian: bool, byte_order_mark: bool) -> Encoding {
        Encoding { kind: if big_endian { Kind::Utf32Be } else { Kind::Utf32Le }, emit_preamble: byte_order_mark }
    }

    /// `Encoding.GetEncoding(name)`: looks an encoding up by its web name or
    /// one of its aliases, ignoring case.
    ///
    /// Throws `ArgumentException` for an unknown name.
    pub fn get_encoding(name: &str) -> Result<Encoding> {
        let lower = name.trim().to_ascii_lowercase();
        let encoding = match lower.as_str() {
            "utf-8" | "utf8" | "unicode-1-1-utf-8" | "unicode-2-0-utf-8" | "x-unicode20utf8" => Self::UTF8,
            "utf-16" | "utf-16le" | "unicode" | "ucs-2" | "iso-10646-ucs-2" | "unicodefeff" => Self::UNICODE,
            "utf-16be" | "unicodefffe" => Self::BIG_ENDIAN_UNICODE,
            "utf-32" | "utf-32le" => Self::UTF32,
            "utf-32be" => Self::UTF32_BIG_ENDIAN,
            "us-ascii" | "ascii" | "ansi_x3.4-1968" | "ansi_x3.4-1986" | "cp367" | "csascii" | "ibm367"
            | "iso-ir-6" | "iso646-us" | "iso_646.irv:1991" | "us" => Self::ASCII,
            "iso-8859-1" | "latin1" | "l1" | "cp819" | "csisolatin1" | "ibm819" | "iso-ir-100" | "iso8859-1"
            | "iso_8859-1" | "iso_8859-1:1987" => Self::LATIN1,
            _ => {
                return Err(Exception::argument(
                    "name",
                    format!(
                        "'{name}' is not a supported encoding name. For information on defining a custom \
                         encoding, see the documentation for the Encoding.RegisterProvider method."
                    ),
                ));
            }
        };
        Ok(encoding)
    }

    /// `Encoding.GetEncoding(codepage)`
    ///
    /// Throws `ArgumentOutOfRangeException` for a negative code page and
    /// `NotSupportedException` for one that is not built in.
    pub fn get_encoding_code_page(codepage: i32) -> Result<Encoding> {
        Ok(match codepage {
            0 => Self::DEFAULT,
            65001 => Self::UTF8,
            1200 => Self::UNICODE,
            1201 => Self::BIG_ENDIAN_UNICODE,
            12000 => Self::UTF32,
            12001 => Self::UTF32_BIG_ENDIAN,
            20127 => Self::ASCII,
            28591 => Self::LATIN1,
            cp if cp < 0 => {
                return Err(Exception::argument_out_of_range(
                    "codepage",
                    "Valid values are between 0 and 65535, inclusive.",
                ));
            }
            cp => {
                return Err(Exception::not_supported(format!(
                    "No data is available for encoding {cp}. For information on defining a custom encoding, \
                     see the documentation for the Encoding.RegisterProvider method."
                )));
            }
        })
    }

    /// `CodePage`
    pub fn code_page(&self) -> i32 {
        match self.kind {
            Kind::Utf8 => 65001,
            Kind::Utf16Le => 1200,
            Kind::Utf16Be => 1201,
            Kind::Utf32Le => 12000,
            Kind::Utf32Be => 12001,
            Kind::Ascii => 20127,
            Kind::Latin1 => 28591,
        }
    }

    /// `WebName`, the IANA name: `utf-8`, `utf-16`, `utf-16BE`, ...
    pub fn web_name(&self) -> &'static str {
        match self.kind {
            Kind::Utf8 => "utf-8",
            Kind::Utf16Le => "utf-16",
            Kind::Utf16Be => "utf-16BE",
            Kind::Utf32Le => "utf-32",
            Kind::Utf32Be => "utf-32BE",
            Kind::Ascii => "us-ascii",
            Kind::Latin1 => "iso-8859-1",
        }
    }

    /// `BodyName` (the same as [`web_name`](Self::web_name) for the built-in encodings).
    pub fn body_name(&self) -> &'static str {
        self.web_name()
    }

    /// `HeaderName` (the same as [`web_name`](Self::web_name) for the built-in encodings).
    pub fn header_name(&self) -> &'static str {
        self.web_name()
    }

    /// `EncodingName`, the human-readable name: `Unicode (UTF-8)`, ...
    pub fn encoding_name(&self) -> &'static str {
        match self.kind {
            Kind::Utf8 => "Unicode (UTF-8)",
            Kind::Utf16Le => "Unicode",
            Kind::Utf16Be => "Unicode (Big-Endian)",
            Kind::Utf32Le => "Unicode (UTF-32)",
            Kind::Utf32Be => "Unicode (UTF-32 Big-Endian)",
            Kind::Ascii => "US-ASCII",
            Kind::Latin1 => "Western European (ISO)",
        }
    }

    /// `IsSingleByte`
    pub fn is_single_byte(&self) -> bool {
        matches!(self.kind, Kind::Ascii | Kind::Latin1)
    }

    /// `GetPreamble()` / `Preamble`: the byte order mark a writer emits
    /// before the first character, or an empty slice.
    pub fn get_preamble(&self) -> &'static [u8] {
        if !self.emit_preamble {
            return &[];
        }
        match self.kind {
            Kind::Utf8 => UTF8_BOM,
            Kind::Utf16Le => UTF16LE_BOM,
            Kind::Utf16Be => UTF16BE_BOM,
            Kind::Utf32Le => UTF32LE_BOM,
            Kind::Utf32Be => UTF32BE_BOM,
            Kind::Ascii | Kind::Latin1 => &[],
        }
    }

    /// The encoding announced by a byte order mark at the start of `bytes`,
    /// and the mark's length, the way `StreamReader` and `File.ReadAllText`
    /// detect it. UTF-32 LE is checked before UTF-16 LE, as in .NET.
    ///
    /// The returned encoding writes a byte order mark too, like the one .NET
    /// reports as `CurrentEncoding`.
    pub fn detect_byte_order_mark(bytes: &[u8]) -> Option<(Encoding, usize)> {
        if bytes.starts_with(UTF8_BOM) {
            Some((Self::UTF8, 3))
        } else if bytes.starts_with(UTF32LE_BOM) {
            Some((Self::UTF32, 4))
        } else if bytes.starts_with(UTF16LE_BOM) {
            Some((Self::UNICODE, 2))
        } else if bytes.starts_with(UTF16BE_BOM) {
            Some((Self::BIG_ENDIAN_UNICODE, 2))
        } else if bytes.starts_with(UTF32BE_BOM) {
            Some((Self::UTF32_BIG_ENDIAN, 4))
        } else {
            None
        }
    }

    /// `GetBytes(string)`
    pub fn get_bytes(&self, s: &str) -> Vec<u8> {
        if self.kind == Kind::Utf8 {
            return s.as_bytes().to_vec();
        }
        let mut out = Vec::with_capacity(self.get_byte_count(s));
        self.get_bytes_into(s, &mut out);
        out
    }

    /// `GetBytes(string, byte[], ...)`: appends the encoded bytes of `s` to
    /// `out`, without a preamble.
    pub fn get_bytes_into(&self, s: &str, out: &mut Vec<u8>) {
        match self.kind {
            Kind::Utf8 => out.extend_from_slice(s.as_bytes()),
            Kind::Utf16Le => {
                out.reserve(s.len() * 2);
                for unit in s.encode_utf16() {
                    out.extend_from_slice(&unit.to_le_bytes());
                }
            }
            Kind::Utf16Be => {
                out.reserve(s.len() * 2);
                for unit in s.encode_utf16() {
                    out.extend_from_slice(&unit.to_be_bytes());
                }
            }
            Kind::Utf32Le => {
                out.reserve(s.len() * 4);
                for c in s.chars() {
                    out.extend_from_slice(&u32::from(c).to_le_bytes());
                }
            }
            Kind::Utf32Be => {
                out.reserve(s.len() * 4);
                for c in s.chars() {
                    out.extend_from_slice(&u32::from(c).to_be_bytes());
                }
            }
            Kind::Ascii => encode_single_byte(s, 0x7F, out),
            Kind::Latin1 => encode_single_byte(s, 0xFF, out),
        }
    }

    /// `GetByteCount(string)`
    pub fn get_byte_count(&self, s: &str) -> usize {
        match self.kind {
            Kind::Utf8 => s.len(),
            Kind::Utf16Le | Kind::Utf16Be => s.chars().map(char::len_utf16).sum::<usize>() * 2,
            Kind::Utf32Le | Kind::Utf32Be => s.chars().count() * 4,
            // Each UTF-16 code unit becomes one byte (a `?` for a surrogate).
            Kind::Ascii | Kind::Latin1 => s.chars().map(char::len_utf16).sum(),
        }
    }

    /// `GetMaxByteCount(charCount)`: the most bytes `char_count` UTF-16 code
    /// units can encode to (including one carried-over surrogate, as in .NET).
    ///
    /// Throws `ArgumentOutOfRangeException` when the result would overflow.
    pub fn get_max_byte_count(&self, char_count: usize) -> Result<usize> {
        let per_char = match self.kind {
            Kind::Utf8 => 3,
            Kind::Utf16Le | Kind::Utf16Be => 2,
            Kind::Utf32Le | Kind::Utf32Be => 4,
            Kind::Ascii | Kind::Latin1 => 1,
        };
        char_count
            .checked_add(1)
            .and_then(|n| n.checked_mul(per_char))
            .ok_or_else(|| Exception::argument_out_of_range("charCount", "Too many characters."))
    }

    /// `GetString(byte[])`: decodes `bytes`, replacing invalid sequences the
    /// way .NET's default decoder fallback does. A byte order mark is not
    /// stripped, as in .NET.
    pub fn get_string(&self, bytes: &[u8]) -> String {
        if self.kind == Kind::Utf8 {
            return String::from_utf8_lossy(bytes).into_owned();
        }
        let mut out = String::with_capacity(bytes.len());
        let mut decoder = self.get_decoder();
        decoder.get_chars(bytes, &mut out, true);
        out
    }

    /// Like [`get_string`](Self::get_string) but takes ownership of a UTF-8
    /// buffer, avoiding a copy when it is valid.
    pub fn get_string_from_vec(&self, bytes: Vec<u8>) -> String {
        if self.kind == Kind::Utf8 {
            return match String::from_utf8(bytes) {
                Ok(s) => s,
                Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned(),
            };
        }
        self.get_string(&bytes)
    }

    /// `GetCharCount(byte[])`: the number of UTF-16 code units the bytes
    /// decode to.
    pub fn get_char_count(&self, bytes: &[u8]) -> usize {
        self.get_string(bytes).chars().map(char::len_utf16).sum()
    }

    /// `GetDecoder()`: a stateful decoder for input that arrives in chunks.
    pub fn get_decoder(&self) -> Decoder {
        Decoder { kind: self.kind, pending: [0; 4], pending_len: 0, high_surrogate: None }
    }

    /// `Encoding.Convert(srcEncoding, dstEncoding, bytes)`
    pub fn convert(src_encoding: Encoding, dst_encoding: Encoding, bytes: &[u8]) -> Vec<u8> {
        dst_encoding.get_bytes(&src_encoding.get_string(bytes))
    }
}

impl Default for Encoding {
    /// [`Encoding::DEFAULT`]: UTF-8 without a byte order mark.
    fn default() -> Self {
        Self::DEFAULT
    }
}

impl fmt::Debug for Encoding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Encoding").field("web_name", &self.web_name()).field("preamble", &self.emit_preamble).finish()
    }
}

impl fmt::Display for Encoding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.encoding_name())
    }
}

fn encode_single_byte(s: &str, max: u32, out: &mut Vec<u8>) {
    out.reserve(s.len());
    for c in s.chars() {
        let code = u32::from(c);
        if code <= max {
            out.push(code as u8);
        } else {
            // .NET replaces each UTF-16 code unit, so a supplementary
            // character becomes "??".
            for _ in 0..c.len_utf16() {
                out.push(b'?');
            }
        }
    }
}

/// `System.Text.Decoder`: decodes bytes that arrive in chunks, keeping an
/// incomplete trailing sequence until the next call.
///
/// ```
/// use rustnet_system::Encoding;
///
/// let mut decoder = Encoding::UTF8.get_decoder();
/// let mut text = String::new();
/// decoder.get_chars(&[0xE2, 0x82], &mut text, false); // first two bytes of '€'
/// assert_eq!(text, "");
/// decoder.get_chars(&[0xAC, b'!'], &mut text, true);
/// assert_eq!(text, "€!");
/// ```
#[derive(Debug, Clone, Eq)]
pub struct Decoder {
    kind: Kind,
    pending: [u8; 4],
    pending_len: usize,
    high_surrogate: Option<u16>,
}

impl PartialEq for Decoder {
    /// Two decoders are equal when they use the same encoding and carry the
    /// same incomplete input.
    fn eq(&self, other: &Self) -> bool {
        self.kind == other.kind
            && self.pending[..self.pending_len] == other.pending[..other.pending_len]
            && self.high_surrogate == other.high_surrogate
    }
}

impl Decoder {
    /// `GetChars(bytes, chars, flush)`: decodes `bytes` and appends the text
    /// to `output`. With `flush`, an incomplete trailing sequence becomes
    /// U+FFFD (or `?`) instead of being kept for the next call.
    pub fn get_chars(&mut self, bytes: &[u8], output: &mut String, flush: bool) {
        match self.kind {
            Kind::Utf8 => self.decode_utf8(bytes, output),
            Kind::Utf16Le => self.decode_utf16(bytes, output, false),
            Kind::Utf16Be => self.decode_utf16(bytes, output, true),
            Kind::Utf32Le => self.decode_utf32(bytes, output, false),
            Kind::Utf32Be => self.decode_utf32(bytes, output, true),
            Kind::Ascii => output.extend(bytes.iter().map(|&b| if b < 0x80 { char::from(b) } else { '?' })),
            Kind::Latin1 => output.extend(bytes.iter().map(|&b| char::from(b))),
        }
        if flush {
            self.flush(output);
        }
    }

    /// Whether an incomplete sequence is being carried over to the next call.
    pub fn has_state(&self) -> bool {
        self.pending_len > 0 || self.high_surrogate.is_some()
    }

    /// `Reset()`: drops any carried-over state.
    pub fn reset(&mut self) {
        self.pending_len = 0;
        self.high_surrogate = None;
    }

    fn flush(&mut self, output: &mut String) {
        if self.pending_len > 0 || self.high_surrogate.is_some() {
            output.push(char::REPLACEMENT_CHARACTER);
        }
        self.reset();
    }

    fn decode_utf8(&mut self, mut bytes: &[u8], output: &mut String) {
        if self.pending_len > 0 {
            // Complete the carried-over sequence with up to three new bytes.
            let take = bytes.len().min(4 - self.pending_len);
            let mut tmp = [0u8; 8];
            tmp[..self.pending_len].copy_from_slice(&self.pending[..self.pending_len]);
            tmp[self.pending_len..self.pending_len + take].copy_from_slice(&bytes[..take]);
            let total = self.pending_len + take;
            let consumed = decode_utf8_chunk(&tmp[..total], output);
            if consumed < self.pending_len {
                // Still incomplete: all of `bytes` was too short to finish it.
                self.pending[..total].copy_from_slice(&tmp[..total]);
                self.pending_len = total;
                return;
            }
            bytes = &bytes[consumed - self.pending_len..];
            self.pending_len = 0;
        }
        let consumed = decode_utf8_chunk(bytes, output);
        let rest = &bytes[consumed..];
        self.pending[..rest.len()].copy_from_slice(rest);
        self.pending_len = rest.len();
    }

    fn decode_utf16(&mut self, mut bytes: &[u8], output: &mut String, big_endian: bool) {
        let unit_of = |b: [u8; 2]| if big_endian { u16::from_be_bytes(b) } else { u16::from_le_bytes(b) };
        output.reserve(bytes.len() / 2);
        if self.pending_len == 1 {
            let Some((&second, rest)) = bytes.split_first() else { return };
            self.push_utf16(unit_of([self.pending[0], second]), output);
            self.pending_len = 0;
            bytes = rest;
        }
        let mut chunks = bytes.chunks_exact(2);
        for pair in &mut chunks {
            self.push_utf16(unit_of([pair[0], pair[1]]), output);
        }
        if let [last] = chunks.remainder() {
            self.pending[0] = *last;
            self.pending_len = 1;
        }
    }

    fn push_utf16(&mut self, unit: u16, output: &mut String) {
        match (self.high_surrogate.take(), unit) {
            (Some(high), 0xDC00..=0xDFFF) => {
                let code = 0x10000 + ((u32::from(high) - 0xD800) << 10) + (u32::from(unit) - 0xDC00);
                output.push(char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER));
            }
            (high, _) => {
                if high.is_some() {
                    output.push(char::REPLACEMENT_CHARACTER);
                }
                match unit {
                    0xD800..=0xDBFF => self.high_surrogate = Some(unit),
                    0xDC00..=0xDFFF => output.push(char::REPLACEMENT_CHARACTER),
                    _ => output.push(char::from_u32(u32::from(unit)).unwrap_or(char::REPLACEMENT_CHARACTER)),
                }
            }
        }
    }

    fn decode_utf32(&mut self, mut bytes: &[u8], output: &mut String, big_endian: bool) {
        let push = |b: [u8; 4], output: &mut String| {
            let code = if big_endian { u32::from_be_bytes(b) } else { u32::from_le_bytes(b) };
            output.push(char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER));
        };
        output.reserve(bytes.len() / 4);
        if self.pending_len > 0 {
            let take = bytes.len().min(4 - self.pending_len);
            self.pending[self.pending_len..self.pending_len + take].copy_from_slice(&bytes[..take]);
            self.pending_len += take;
            bytes = &bytes[take..];
            if self.pending_len < 4 {
                return;
            }
            push(self.pending, output);
            self.pending_len = 0;
        }
        let mut chunks = bytes.chunks_exact(4);
        for quad in &mut chunks {
            push([quad[0], quad[1], quad[2], quad[3]], output);
        }
        let rest = chunks.remainder();
        self.pending[..rest.len()].copy_from_slice(rest);
        self.pending_len = rest.len();
    }
}

/// Decodes as much of `bytes` as possible, replacing invalid sequences with
/// U+FFFD, and returns how many bytes were consumed. Only an incomplete
/// sequence at the very end is left unconsumed.
fn decode_utf8_chunk(mut bytes: &[u8], output: &mut String) -> usize {
    let total = bytes.len();
    loop {
        match std::str::from_utf8(bytes) {
            Ok(s) => {
                output.push_str(s);
                return total;
            }
            Err(e) => {
                let valid = e.valid_up_to();
                // SAFETY: `from_utf8` validated the first `valid` bytes.
                output.push_str(unsafe { std::str::from_utf8_unchecked(&bytes[..valid]) });
                match e.error_len() {
                    Some(len) => {
                        output.push(char::REPLACEMENT_CHARACTER);
                        bytes = &bytes[valid + len..];
                    }
                    None => return total - (bytes.len() - valid),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Encoding; 7] = [
        Encoding::UTF8,
        Encoding::UNICODE,
        Encoding::BIG_ENDIAN_UNICODE,
        Encoding::UTF32,
        Encoding::UTF32_BIG_ENDIAN,
        Encoding::ASCII,
        Encoding::LATIN1,
    ];

    #[test]
    fn round_trips_unicode_encodings() {
        let text = "Hello, wörld € 😀 \u{FEFF}!";
        for enc in &ALL[..5] {
            let bytes = enc.get_bytes(text);
            assert_eq!(bytes.len(), enc.get_byte_count(text), "{enc:?}");
            assert_eq!(enc.get_string(&bytes), text, "{enc:?}");
            assert_eq!(enc.get_char_count(&bytes), text.encode_utf16().count(), "{enc:?}");
        }
    }

    #[test]
    fn single_byte_replacement_matches_dotnet() {
        assert_eq!(Encoding::ASCII.get_bytes("aé😀"), b"a???");
        assert_eq!(Encoding::ASCII.get_byte_count("aé😀"), 4);
        assert_eq!(Encoding::LATIN1.get_bytes("aé€"), [b'a', 0xE9, b'?']);
        assert_eq!(Encoding::ASCII.get_string(&[b'a', 0xE9]), "a?");
        assert_eq!(Encoding::LATIN1.get_string(&[b'a', 0xE9]), "aé");
    }

    #[test]
    fn invalid_input_is_replaced() {
        assert_eq!(Encoding::UTF8.get_string(&[b'a', 0xFF, b'b']), "a\u{FFFD}b");
        // Lone surrogates in UTF-16.
        assert_eq!(Encoding::UNICODE.get_string(&[0x00, 0xD8, b'a', 0]), "\u{FFFD}a");
        assert_eq!(Encoding::UNICODE.get_string(&[0x00, 0xDC]), "\u{FFFD}");
        assert_eq!(Encoding::UNICODE.get_string(&[0x00, 0xD8]), "\u{FFFD}");
        assert_eq!(Encoding::UNICODE.get_string(b"a"), "\u{FFFD}");
        // Out-of-range UTF-32.
        assert_eq!(Encoding::UTF32.get_string(&0x110000u32.to_le_bytes()), "\u{FFFD}");
        assert_eq!(Encoding::UTF32.get_string(&[1, 2]), "\u{FFFD}");
    }

    #[test]
    fn decoder_handles_every_split_point() {
        let text = "a€😀ÿz\u{10FFFF}";
        for enc in &ALL[..5] {
            let bytes = enc.get_bytes(text);
            for split in 0..=bytes.len() {
                for split2 in split..=bytes.len() {
                    let mut decoder = enc.get_decoder();
                    let mut out = String::new();
                    decoder.get_chars(&bytes[..split], &mut out, false);
                    decoder.get_chars(&bytes[split..split2], &mut out, false);
                    decoder.get_chars(&bytes[split2..], &mut out, true);
                    assert_eq!(out, text, "{enc:?} split at {split},{split2}");
                    assert!(!decoder.has_state());
                }
            }
        }
    }

    #[test]
    fn utf8_decoder_invalid_across_chunks() {
        let mut decoder = Encoding::UTF8.get_decoder();
        let mut out = String::new();
        decoder.get_chars(&[0xE2], &mut out, false);
        decoder.get_chars(b"x", &mut out, false);
        assert_eq!(out, "\u{FFFD}x");
        decoder.get_chars(&[0xF0, 0x9F], &mut out, false);
        decoder.get_chars(&[], &mut out, true);
        assert_eq!(out, "\u{FFFD}x\u{FFFD}");
        // A byte-at-a-time decode of invalid data matches the one-shot decode.
        let bad = [0xC0, 0x80, b'a', 0xED, 0xA0, 0x80, 0xF4, 0x90, 0x80, 0x80, b'z', 0xE2, 0x82];
        let mut piecewise = String::new();
        let mut decoder = Encoding::UTF8.get_decoder();
        for b in bad {
            decoder.get_chars(&[b], &mut piecewise, false);
        }
        decoder.get_chars(&[], &mut piecewise, true);
        assert_eq!(piecewise, String::from_utf8_lossy(&bad));
    }

    #[test]
    fn preambles_and_detection() {
        assert_eq!(Encoding::UTF8.get_preamble(), [0xEF, 0xBB, 0xBF]);
        assert!(Encoding::DEFAULT.get_preamble().is_empty());
        assert!(Encoding::new_unicode(false, false).get_preamble().is_empty());
        for enc in &ALL[..5] {
            let (detected, len) = Encoding::detect_byte_order_mark(enc.get_preamble()).unwrap();
            assert_eq!(detected, *enc);
            assert_eq!(len, enc.get_preamble().len());
        }
        assert_eq!(Encoding::detect_byte_order_mark(b"plain"), None);
    }

    #[test]
    fn names_and_lookup() {
        for enc in ALL {
            assert_eq!(Encoding::get_encoding(enc.web_name()).unwrap().code_page(), enc.code_page());
            assert_eq!(Encoding::get_encoding_code_page(enc.code_page()).unwrap(), enc);
        }
        assert_eq!(Encoding::get_encoding("UTF8").unwrap(), Encoding::UTF8);
        assert_eq!(Encoding::UTF8.encoding_name(), "Unicode (UTF-8)");
        let err = Encoding::get_encoding("klingon").unwrap_err();
        assert_eq!(err.kind(), &crate::ExceptionKind::ArgumentException);
        assert!(err.message().starts_with("'klingon' is not a supported encoding name."));
        assert_eq!(
            Encoding::get_encoding_code_page(1252).unwrap_err().kind(),
            &crate::ExceptionKind::NotSupportedException
        );
        assert_eq!(Encoding::UTF8.get_max_byte_count(10).unwrap(), 33);
        assert!(Encoding::UTF32.get_max_byte_count(usize::MAX).is_err());
    }

    #[test]
    fn convert_between_encodings() {
        let utf16 = Encoding::UNICODE.get_bytes("héllo");
        assert_eq!(Encoding::convert(Encoding::UNICODE, Encoding::UTF8, &utf16), "héllo".as_bytes());
        assert_eq!(Encoding::DEFAULT.get_string_from_vec(vec![b'o', b'k']), "ok");
        assert_eq!(Encoding::DEFAULT.get_string_from_vec(vec![0xFF]), "\u{FFFD}");
    }
}
