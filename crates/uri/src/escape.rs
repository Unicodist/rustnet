//! Percent-encoding: ports of .NET's `UriHelper`, `IriHelper` and
//! `PercentEncodingHelper`, over the characters of the input.

/// `UriHelper.Unreserved`: `A-Z a-z 0-9 - . _ ~`.
pub(crate) fn is_unreserved(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_' | '~')
}

/// An ASCII membership table for `chars`.
const fn ascii_table(chars: &str) -> [bool; 128] {
    let bytes = chars.as_bytes();
    let mut table = [false; 128];
    let mut i = 0;
    while i < bytes.len() {
        table[bytes[i] as usize] = true;
        i += 1;
    }
    table
}

fn in_table(table: &[bool; 128], c: char) -> bool {
    (c as u32) < 128 && table[c as usize]
}

/// Characters other than the unreserved ones that `UnreservedReserved`
/// keeps.
static RESERVED: [bool; 128] = ascii_table("!#$&'()*+,/:;=?@[]");
/// The ASCII characters `IsNotSafeForUnescape` lists.
static NOT_SAFE_FOR_UNESCAPE: [bool; 128] = ascii_table(";/?:@&=+$,#[]!'()*%\\");

/// `UriHelper.UnreservedReserved`.
pub(crate) fn is_unreserved_reserved(c: char) -> bool {
    is_unreserved(c) || in_table(&RESERVED, c)
}

/// `UriHelper.UnreservedReservedExceptHash`.
pub(crate) fn is_unreserved_reserved_except_hash(c: char) -> bool {
    c != '#' && is_unreserved_reserved(c)
}

/// `UriHelper.UnreservedReservedExceptQuestionMarkHash`.
pub(crate) fn is_unreserved_reserved_except_question_hash(c: char) -> bool {
    c != '?' && c != '#' && is_unreserved_reserved(c)
}

/// `UriHelper.IsLWS`.
pub(crate) fn is_lws(c: char) -> bool {
    matches!(c, ' ' | '\n' | '\r' | '\t')
}

/// `UriHelper.IsNotSafeForUnescape`.
pub(crate) fn is_not_safe_for_unescape(c: char) -> bool {
    c <= '\u{1F}' || ('\u{7F}'..='\u{9F}').contains(&c) || in_table(&NOT_SAFE_FOR_UNESCAPE, c)
}

/// `UriHelper.IsBidiControlCharacter`.
pub(crate) fn is_bidi_control(c: char) -> bool {
    ('\u{200E}'..='\u{202E}').contains(&c) && !('\u{2010}'..='\u{2029}').contains(&c)
}

/// `DecodeHexChars`: the byte two hex digits encode, as a `char`.
pub(crate) fn decode_hex(a: char, b: char) -> Option<char> {
    Some(char::from((a.to_digit(16)? * 16 + b.to_digit(16)?) as u8))
}

/// The characters of `s` in one exactly sized allocation.
pub(crate) fn to_chars(s: &str) -> Vec<char> {
    if s.is_ascii() {
        s.bytes().map(char::from).collect()
    } else {
        let mut v = Vec::with_capacity(s.len());
        v.extend(s.chars());
        v
    }
}

/// `PercentEncodeByte`: `%XX` in upper case.
pub(crate) fn percent_encode_byte(b: u8, dest: &mut String) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    dest.push('%');
    dest.push(HEX[usize::from(b >> 4)] as char);
    dest.push(HEX[usize::from(b & 0xF)] as char);
}

/// `UriHelper.EscapeString`: percent-encodes every character for which
/// `no_escape` is false (non-ASCII as UTF-8). With
/// `check_existing_escaped`, valid `%XX` sequences are kept.
pub(crate) fn escape_string(
    input: &[char],
    dest: &mut String,
    check_existing_escaped: bool,
    no_escape: fn(char) -> bool,
) {
    let mut i = 0;
    while i < input.len() {
        let c = input[i];
        if !c.is_ascii() {
            let mut buf = [0u8; 4];
            for &b in c.encode_utf8(&mut buf).as_bytes() {
                percent_encode_byte(b, dest);
            }
        } else if !no_escape(c) {
            if c == '%'
                && check_existing_escaped
                && i + 2 < input.len()
                && input[i + 1].is_ascii_hexdigit()
                && input[i + 2].is_ascii_hexdigit()
            {
                dest.push('%');
                dest.push(input[i + 1]);
                dest.push(input[i + 2]);
                i += 3;
                continue;
            }
            percent_encode_byte(c as u8, dest);
        } else {
            dest.push(c);
        }
        i += 1;
    }
}

/// `UriHelper.Unescape`: decodes every valid `%XX` (UTF-8 sequences as a
/// whole; invalid ones stay escaped).
pub(crate) fn unescape(chars: &[char], dest: &mut String) {
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '%' && i + 2 < chars.len() {
            if let Some(c) = decode_hex(chars[i + 1], chars[i + 2]) {
                if c.is_ascii() {
                    dest.push(c);
                    i += 3;
                } else {
                    i += unescape_utf8_sequence(&chars[i..], dest, false, false);
                }
                continue;
            }
        }
        dest.push(chars[i]);
        i += 1;
    }
}

/// `UnescapeMode`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct UnescapeMode(u8);

impl UnescapeMode {
    pub(crate) const ESCAPE: Self = Self(1);
    pub(crate) const UNESCAPE: Self = Self(2);
    pub(crate) const ESCAPE_UNESCAPE: Self = Self(3);
    pub(crate) const V1_TO_STRING: Self = Self(4);
    pub(crate) fn has(self, flag: Self) -> bool {
        self.0 & flag.0 != 0
    }
    pub(crate) fn with(self, flag: Self) -> Self {
        Self(self.0 | flag.0)
    }
    pub(crate) fn without(self, flag: Self) -> Self {
        Self(self.0 & !flag.0)
    }
    pub(crate) fn is_none(self) -> bool {
        self.0 == 0
    }
}

/// A character that is never a reserved delimiter (.NET's `c_DummyChar`).
pub(crate) const DUMMY: char = '\u{FFFF}';

/// `UriHelper.UnescapeString`: the "safe" unescaping behind
/// `UriFormat.SafeUnescaped` and `ToString()`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn unescape_string(
    mut chars: &[char],
    dest: &mut String,
    rsvd: [char; 3],
    mode: UnescapeMode,
    iri_parsing: bool,
    is_query: bool,
) {
    let iri = iri_parsing && mode.0 & UnescapeMode::ESCAPE_UNESCAPE.0 == UnescapeMode::ESCAPE_UNESCAPE.0;
    let mut escape_reserved = false;
    while !chars.is_empty() {
        let mut i = 0;
        let mut ch = '\0';
        while i < chars.len() {
            ch = chars[i];
            if ch == '%' {
                if !mode.has(UnescapeMode::UNESCAPE) {
                    escape_reserved = true;
                } else if i + 2 < chars.len() {
                    match decode_hex(chars[i + 1], chars[i + 2]) {
                        None => {
                            if mode.has(UnescapeMode::ESCAPE) {
                                escape_reserved = true;
                            } else {
                                i += 1;
                                continue;
                            }
                        }
                        Some(d) => {
                            ch = d;
                            let keep = d == '%'
                                || rsvd.contains(&d)
                                || (!mode.has(UnescapeMode::V1_TO_STRING) && is_not_safe_for_unescape(d))
                                || (iri
                                    && if d <= '\u{9F}' {
                                        is_not_safe_for_unescape(d)
                                    } else {
                                        !check_iri_unicode_range(d as u32, is_query)
                                    });
                            if keep {
                                i += 3;
                                continue;
                            }
                        }
                    }
                } else {
                    escape_reserved = true;
                }
                break;
            } else if mode.has(UnescapeMode::ESCAPE)
                && (rsvd.contains(&ch)
                    || (!mode.has(UnescapeMode::V1_TO_STRING)
                        && (ch <= '\u{1F}' || ('\u{7F}'..='\u{9F}').contains(&ch))))
            {
                escape_reserved = true;
                break;
            }
            i += 1;
        }
        dest.extend(&chars[..i]);
        if i < chars.len() {
            if escape_reserved {
                // `EscapeAsciiChar((byte)c)`: .NET truncates U+0080..U+009F
                // to one byte too.
                percent_encode_byte(chars[i] as u32 as u8, dest);
                escape_reserved = false;
                i += 1;
            } else if ch.is_ascii() {
                dest.push(ch);
                i += 3;
            } else {
                i += unescape_utf8_sequence(&chars[i..], dest, is_query, iri);
            }
        }
        chars = &chars[i..];
    }
}

/// `IriHelper.CheckIriUnicodeRange`: whether a decoded code point may appear
/// unescaped in an IRI.
pub(crate) fn check_iri_unicode_range(value: u32, is_query: bool) -> bool {
    if value <= 0xFFFF {
        (0xA0..=0xD7FF).contains(&value)
            || (0xF900..=0xFDCF).contains(&value)
            || (0xFDF0..=0xFFEF).contains(&value)
            || (is_query && (0xE000..=0xF8FF).contains(&value))
    } else {
        (value & 0xFFFF) < 0xFFFE && !(0xE0000..=0xE0FFF).contains(&value) && (is_query || value < 0xF0000)
    }
}

/// `PercentEncodingHelper.UnescapePercentEncodedUTF8Sequence`: decodes the
/// run of `%XX` UTF-8 bytes at the start of `input` (bytes that do not form
/// a valid, allowed character stay escaped) and returns how many characters
/// it consumed.
pub(crate) fn unescape_utf8_sequence(input: &[char], dest: &mut String, is_query: bool, iri_parsing: bool) -> usize {
    // Collect the run of escaped non-ASCII bytes.
    let mut bytes = Vec::new();
    let mut i = 0;
    while i + 2 < input.len() && input[i] == '%' {
        match decode_hex(input[i + 1], input[i + 2]) {
            Some(c) if !c.is_ascii() => bytes.push(c as u32 as u8),
            _ => break,
        }
        i += 3;
    }
    let mut pos = 0;
    while pos < bytes.len() {
        let (decoded, len) = decode_utf8(&bytes[pos..]);
        match decoded {
            Some(c) if !iri_parsing || check_iri_unicode_range(c as u32, is_query) => dest.push(c),
            _ => dest.extend(&input[pos * 3..(pos + len) * 3]),
        }
        pos += len;
    }
    bytes.len() * 3
}

/// Decodes one UTF-8 scalar from the start of `bytes`: the character, or
/// `None` and the length of the invalid prefix to skip (as `Rune.DecodeFromUtf8`).
fn decode_utf8(bytes: &[u8]) -> (Option<char>, usize) {
    let first = bytes[0];
    let (len, min) = match first {
        0xC2..=0xDF => (2, 0x80),
        0xE0..=0xEF => (3, 0x800),
        0xF0..=0xF4 => (4, 0x10000),
        _ => return (None, 1),
    };
    let mut value = u32::from(first) & (0x7F >> len);
    for k in 1..len {
        match bytes.get(k) {
            Some(&b) if b & 0xC0 == 0x80 => value = (value << 6) | u32::from(b & 0x3F),
            _ => return (None, k),
        }
        // Reject overlong and out-of-range prefixes as early as .NET does.
        if k == 1 {
            let second = bytes[1];
            let bad = (first == 0xE0 && second < 0xA0)
                || (first == 0xED && second > 0x9F)
                || (first == 0xF0 && second < 0x90)
                || (first == 0xF4 && second > 0x8F);
            if bad {
                return (None, 1);
            }
        }
    }
    match char::from_u32(value) {
        Some(c) if value >= min => (Some(c), len),
        _ => (None, len),
    }
}

/// `IriHelper.EscapeUnescapeIri`: normalizes a path, query or fragment of
/// an IRI. Escaped characters that are safe (unreserved ASCII, allowed
/// Unicode) are decoded; Unicode characters outside the IRI ranges are
/// escaped.
pub(crate) fn escape_unescape_iri(span: &[char], dest: &mut String, is_query: bool) {
    let mut i = 0;
    while i < span.len() {
        let ch = span[i];
        if ch == '%' && i + 2 < span.len() {
            match decode_hex(span[i + 1], span[i + 2]) {
                Some(d) if !is_not_safe_for_unescape(d) => {
                    if d.is_ascii() {
                        dest.push(d);
                        i += 3;
                    } else {
                        i += unescape_utf8_sequence(&span[i..], dest, is_query, true);
                    }
                }
                _ => {
                    dest.extend(&span[i..i + 3]);
                    i += 3;
                }
            }
            continue;
        }
        if !ch.is_ascii() && !check_iri_unicode_range(ch as u32, is_query) {
            let mut buf = [0u8; 4];
            for &b in ch.encode_utf8(&mut buf).as_bytes() {
                percent_encode_byte(b, dest);
            }
        } else {
            dest.push(ch);
        }
        i += 1;
    }
}

/// `UriHelper.Compress`: removes `.` and `..` segments in place, with .NET's
/// rules (backslashes become slashes first when `convert_slashes`; with
/// `canonicalize_as_file_path`, segments of dots longer than two and dots at
/// the end of a segment are also dropped).
pub(crate) fn compress(span: &mut Vec<char>, start: usize, convert_slashes: bool, canonicalize_as_file_path: bool) {
    let len = span.len() - start;
    if len == 0 {
        return;
    }
    let s = &mut span[start..];
    if convert_slashes {
        for c in s.iter_mut() {
            if *c == '\\' {
                *c = '/';
            }
        }
    }
    let mut removed: Vec<(usize, usize)> = Vec::new();
    let mut slash_count = 0;
    let mut last_slash = 0usize;
    let mut dot_count = 0usize;
    let mut remove_segments = 0;
    for i in (0..len).rev() {
        let ch = s[i];
        if ch == '/' {
            slash_count += 1;
        } else {
            if slash_count > 1 {
                last_slash = i + 1;
            }
            slash_count = 0;
        }
        if ch == '.' {
            dot_count += 1;
            continue;
        } else if dot_count != 0 {
            let skip_segment = canonicalize_as_file_path && (dot_count > 2 || ch != '/');
            if !skip_segment
                && ch == '/'
                && (last_slash == i + dot_count + 1 || (last_slash == 0 && i + dot_count + 1 == len))
                && dot_count <= 2
            {
                removed.push((i + 1, dot_count + usize::from(last_slash != 0)));
                last_slash = i;
                if dot_count == 2 {
                    remove_segments += 1;
                }
                dot_count = 0;
                continue;
            }
            dot_count = 0;
        }
        if ch == '/' {
            if remove_segments != 0 {
                remove_segments -= 1;
                removed.push((i + 1, last_slash - i));
            }
            last_slash = i;
        }
    }
    if canonicalize_as_file_path && slash_count <= 1 {
        if remove_segments != 0 && s[0] != '/' {
            removed.push((0, last_slash + 1));
        } else if dot_count != 0 && (last_slash == dot_count || (last_slash == 0 && dot_count == len)) {
            removed.push((0, dot_count + usize::from(last_slash != 0)));
        }
    }
    if removed.is_empty() {
        return;
    }
    // `removed` was collected right to left; apply left to right.
    let mut out = Vec::with_capacity(len);
    let mut read = 0;
    for &(seg_start, seg_len) in removed.iter().rev() {
        if seg_start > read {
            out.extend_from_slice(&s[read..seg_start]);
        }
        read = read.max(seg_start + seg_len);
    }
    if read < len {
        out.extend_from_slice(&s[read..]);
    }
    span.truncate(start);
    span.extend(out);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chars(s: &str) -> Vec<char> {
        s.chars().collect()
    }

    fn compressed(s: &str, file: bool) -> String {
        let mut v = chars(s);
        compress(&mut v, 0, true, file);
        v.into_iter().collect()
    }

    #[test]
    fn compress_matches_dotnet() {
        assert_eq!(compressed("/a/b/../c", true), "/a/c");
        assert_eq!(compressed("/a/./b", true), "/a/b");
        assert_eq!(compressed("/a/b/..", true), "/a/");
        assert_eq!(compressed("/../a", true), "/a");
        assert_eq!(compressed("/a/b/c/../../d", true), "/a/d");
        assert_eq!(compressed("/a\\b/../c", true), "/a/c");
        assert_eq!(compressed("/a/.../b", true), "/a/.../b");
        assert_eq!(compressed("/a/b./c", true), "/a/b./c");
        assert_eq!(compressed("/a/./", false), "/a/");
        assert_eq!(compressed("/a//../b", true), "/a/b");
    }

    #[test]
    fn escaping() {
        let mut s = String::new();
        escape_string(&chars("a b/ü%41%zz"), &mut s, true, is_unreserved_reserved);
        assert_eq!(s, "a%20b/%C3%BC%41%25zz");
        let mut s = String::new();
        unescape(&chars("a%20b%C3%BC%2F%zz%E2%82"), &mut s);
        assert_eq!(s, "a bü/%zz%E2%82");
        let mut s = String::new();
        escape_unescape_iri(&chars("/%41%2F%C3%BC\u{E000}"), &mut s, false);
        assert_eq!(s, "/A%2Fü%EE%80%80");
    }
}
