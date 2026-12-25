//! `System.Text.Encodings.Web.JavaScriptEncoder`.

use crate::relaxed_ranges::ALLOWED;
use std::cmp::Ordering;

/// `JavaScriptEncoder`: decides which characters of a string are escaped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct JavaScriptEncoder {
    relaxed: bool,
}

impl Default for JavaScriptEncoder {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// For each byte whether it can be written as it is.
const fn plain(escaped: &[u8]) -> [bool; 256] {
    let mut table = [false; 256];
    let mut byte = 0x20;
    while byte < 0x7f {
        table[byte] = true;
        byte += 1;
    }
    let mut i = 0;
    while i < escaped.len() {
        table[escaped[i] as usize] = false;
        i += 1;
    }
    table
}

static DEFAULT_PLAIN: [bool; 256] = plain(b"\"\\<>&'+`");
static RELAXED_PLAIN: [bool; 256] = plain(b"\"\\");

const HEX: &[u8; 16] = b"0123456789ABCDEF";

impl JavaScriptEncoder {
    /// `JavaScriptEncoder.Default`: escapes everything but ASCII, and also
    /// `<`, `>`, `&`, `'`, `+` and `` ` ``, so that the JSON is safe inside
    /// HTML.
    pub const DEFAULT: Self = Self { relaxed: false };

    /// `JavaScriptEncoder.UnsafeRelaxedJsonEscaping`: leaves most characters
    /// as they are. Don't put the result into an HTML page or a `<script>`.
    ///
    /// As in .NET, characters past U+FFFF, such as emoji, are still escaped.
    pub const UNSAFE_RELAXED_JSON_ESCAPING: Self = Self { relaxed: true };

    /// `Encode(value)`: escapes `value`, without quotes around it.
    ///
    /// ```
    /// use rustnet_text_json::JavaScriptEncoder;
    ///
    /// assert_eq!(JavaScriptEncoder::DEFAULT.encode("<é>"), r"\u003C\u00E9\u003E");
    /// assert_eq!(JavaScriptEncoder::UNSAFE_RELAXED_JSON_ESCAPING.encode("<é>"), "<é>");
    /// ```
    pub fn encode(self, value: &str) -> String {
        let mut out = String::with_capacity(value.len());
        self.append(value, &mut out);
        out
    }

    pub(crate) fn append(self, value: &str, out: &mut String) {
        let plain = if self.relaxed { &RELAXED_PLAIN } else { &DEFAULT_PLAIN };
        let bytes = value.as_bytes();
        let mut start = 0;
        let mut i = 0;
        loop {
            // Without a branch for each byte.
            while let Some(chunk) = bytes.get(i..i + 8) {
                if !chunk.iter().fold(true, |all, byte| all & plain[*byte as usize]) {
                    break;
                }
                i += 8;
            }
            let Some(&byte) = bytes.get(i) else { break };
            if plain[byte as usize] {
                i += 1;
                continue;
            }
            // `i` is always at the start of a character.
            let Some(c) = value[i..].chars().next() else { break };
            let next = i + c.len_utf8();
            if !(self.relaxed && is_allowed(c)) {
                out.push_str(&value[start..i]);
                self.append_escaped(c, out);
                start = next;
            }
            i = next;
        }
        out.push_str(&value[start..]);
    }

    fn append_escaped(self, c: char, out: &mut String) {
        let short = match c {
            '\\' => "\\\\",
            '\n' => "\\n",
            '\r' => "\\r",
            '\t' => "\\t",
            '\u{8}' => "\\b",
            '\u{c}' => "\\f",
            '"' if self.relaxed => "\\\"",
            _ => {
                for unit in c.encode_utf16(&mut [0; 2]) {
                    out.push_str("\\u");
                    for shift in [12, 8, 4, 0] {
                        out.push(char::from(HEX[usize::from(*unit >> shift & 0xf)]));
                    }
                }
                return;
            }
        };
        out.push_str(short);
    }
}

fn is_allowed(c: char) -> bool {
    let Ok(unit) = u16::try_from(u32::from(c)) else { return false };
    ALLOWED
        .binary_search_by(|&(first, last)| {
            if last < unit {
                Ordering::Less
            } else if first > unit {
                Ordering::Greater
            } else {
                Ordering::Equal
            }
        })
        .is_ok()
}
