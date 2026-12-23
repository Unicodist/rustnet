//! The grammar shared by every header parser: RFC 9110 tokens, quoted
//! strings, comments, list splitting and HTTP dates. A port of the parts of
//! .NET's `HttpRuleParser` and `HttpDateParser` the typed values need.

use rustnet_system::{DateTimeOffset, TimeSpan};

/// `tchar` from RFC 9110 section 5.6.2.
pub(crate) const fn is_token_char(b: u8) -> bool {
    matches!(b,
        b'!' | b'#' | b'$' | b'%' | b'&' | b'\'' | b'*' | b'+' | b'-' | b'.' | b'^' | b'_' | b'`' | b'|' | b'~'
        | b'0'..=b'9' | b'a'..=b'z' | b'A'..=b'Z')
}

/// Length of the token starting at `start` (0 if there is none).
pub(crate) fn token_length(s: &[u8], start: usize) -> usize {
    s[start.min(s.len())..].iter().take_while(|&&b| is_token_char(b)).count()
}

/// Whether the whole of `s` is a non-empty token.
pub(crate) fn is_token(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(is_token_char)
}

/// Length of optional whitespace (SP / HTAB) starting at `start`.
pub(crate) fn whitespace_length(s: &[u8], start: usize) -> usize {
    s[start.min(s.len())..].iter().take_while(|&&b| b == b' ' || b == b'\t').count()
}

/// Length of the quoted string (including both quotes) starting at `start`,
/// or `None` if there is no well-formed quoted string there.
pub(crate) fn quoted_string_length(s: &[u8], start: usize) -> Option<usize> {
    delimited_length(s, start, b'"', b'"', false)
}

/// Length of the (possibly nested) comment starting at `start`, or `None`.
pub(crate) fn comment_length(s: &[u8], start: usize) -> Option<usize> {
    delimited_length(s, start, b'(', b')', true)
}

fn delimited_length(s: &[u8], start: usize, open: u8, close: u8, nested: bool) -> Option<usize> {
    if s.get(start) != Some(&open) {
        return None;
    }
    let mut depth = 1usize;
    let mut i = start + 1;
    while i < s.len() {
        match s[i] {
            b'\\' => {
                // quoted-pair: a backslash escapes any visible char, SP or HTAB.
                if i + 1 >= s.len() || (s[i + 1] < b' ' && s[i + 1] != b'\t') || s[i + 1] == 0x7F {
                    return None;
                }
                i += 2;
                continue;
            }
            // Control characters (other than HTAB) are never allowed in a header.
            b if (b < b' ' && b != b'\t') || b == 0x7F => return None,
            b if nested && b == open => depth += 1,
            b if b == close => {
                depth -= 1;
                if depth == 0 {
                    return Some(i + 1 - start);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// Whether `s` is exactly one quoted string.
pub(crate) fn is_quoted_string(s: &str) -> bool {
    quoted_string_length(s.as_bytes(), 0) == Some(s.len())
}

/// Whether `s` is exactly one comment.
pub(crate) fn is_comment(s: &str) -> bool {
    comment_length(s.as_bytes(), 0) == Some(s.len())
}

/// Removes the quotes and quoted-pair escapes of a quoted string; any other
/// text is returned unchanged.
pub(crate) fn unquote(s: &str) -> String {
    if !(s.len() >= 2 && s.starts_with('"') && s.ends_with('"')) {
        return s.to_owned();
    }
    let inner = &s[1..s.len() - 1];
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(next) = chars.next() {
                out.push(next);
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Quotes `s` as a quoted string, escaping `"` and `\`.
pub(crate) fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        if c == '"' || c == '\\' {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    out
}

/// Whether `s` is a valid header value body: no CR, LF or NUL. .NET refuses
/// values with new lines, since they would smuggle in extra header lines.
pub(crate) fn contains_new_line_or_nul(s: &str) -> bool {
    s.bytes().any(|b| b == b'\r' || b == b'\n' || b == 0)
}

/// Splits a comma-separated header list into trimmed, non-empty elements,
/// ignoring commas inside quoted strings and comments (RFC 9110 section 5.6.1).
pub(crate) fn split_list(s: &str) -> Vec<&str> {
    let bytes = s.as_bytes();
    let mut out = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => i += quoted_string_length(bytes, i).unwrap_or(bytes.len() - i),
            b'(' => i += comment_length(bytes, i).unwrap_or(bytes.len() - i),
            b',' => {
                push_trimmed(&mut out, &s[start..i]);
                i += 1;
                start = i;
            }
            _ => i += 1,
        }
    }
    push_trimmed(&mut out, &s[start..]);
    out
}

fn push_trimmed<'a>(out: &mut Vec<&'a str>, s: &'a str) {
    let t = s.trim_matches(|c| c == ' ' || c == '\t');
    if !t.is_empty() {
        out.push(t);
    }
}

/// Parses `;`-separated `name[=value]` parameters (value: token or quoted
/// string) that follow the main value of a header element.
pub(crate) fn parse_parameters(s: &str) -> Option<Vec<(String, Option<String>)>> {
    let bytes = s.as_bytes();
    let mut out = Vec::new();
    let mut i = whitespace_length(bytes, 0);
    while i < bytes.len() {
        if bytes[i] != b';' {
            return None;
        }
        i += 1;
        i += whitespace_length(bytes, i);
        if i >= bytes.len() {
            // A trailing ';' is tolerated, as in .NET.
            break;
        }
        let (name, value, next) = parse_name_value(s, i)?;
        out.push((name, value));
        i = next + whitespace_length(bytes, next);
    }
    Some(out)
}

/// Parses `name[=value]` at `start`. Returns the name, the raw value (quotes
/// kept) and the index after it.
pub(crate) fn parse_name_value(s: &str, start: usize) -> Option<(String, Option<String>, usize)> {
    let bytes = s.as_bytes();
    let name_len = token_length(bytes, start);
    if name_len == 0 {
        return None;
    }
    let name = s[start..start + name_len].to_owned();
    let mut i = start + name_len;
    i += whitespace_length(bytes, i);
    if bytes.get(i) != Some(&b'=') {
        return Some((name, None, start + name_len));
    }
    i += 1;
    i += whitespace_length(bytes, i);
    let value_len = if bytes.get(i) == Some(&b'"') { quoted_string_length(bytes, i)? } else { token_length(bytes, i) };
    if value_len == 0 {
        return None;
    }
    Some((name, Some(s[i..i + value_len].to_owned()), i + value_len))
}

/// Whether `value` may be the value of a `name=value` pair: a token or a
/// quoted string.
pub(crate) fn is_parameter_value(value: &str) -> bool {
    is_token(value) || is_quoted_string(value)
}

/// Parses a quality value (`0` to `1` with up to 3 decimals). .NET accepts
/// any number in range here, so this does too.
pub(crate) fn parse_quality(s: &str) -> Option<f64> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        return None;
    }
    let q: f64 = s.parse().ok()?;
    (0.0..=1.0).contains(&q).then_some(q)
}

/// Formats a quality value the way .NET does (`0.5`, `1`, `0.001`).
pub(crate) fn format_quality(q: f64) -> String {
    let s = format!("{q:.3}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    s.to_owned()
}

/// Parses a non-negative decimal integer the way .NET's `HeaderUtilities`
/// does: digits only, at most 19 of them, no overflow.
pub(crate) fn parse_int64(s: &str) -> Option<i64> {
    if s.is_empty() || s.len() > 19 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

/// Parses a delta-seconds value into a [`TimeSpan`].
pub(crate) fn parse_delta_seconds(s: &str) -> Option<TimeSpan> {
    let n = parse_int64(s)?;
    let n = i32::try_from(n).unwrap_or(i32::MAX);
    Some(TimeSpan::from_ticks(i64::from(n) * TimeSpan::TICKS_PER_SECOND))
}

/// Formats a [`TimeSpan`] as delta-seconds.
pub(crate) fn format_delta_seconds(t: TimeSpan) -> String {
    (t.ticks() / TimeSpan::TICKS_PER_SECOND).to_string()
}

const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const LONG_DAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/// Formats an HTTP-date (`Sun, 06 Nov 1994 08:49:37 GMT`), the `"r"` format.
pub(crate) fn format_date(value: &DateTimeOffset) -> String {
    let utc = value.to_universal_time();
    format!(
        "{}, {:02} {} {:04} {:02}:{:02}:{:02} GMT",
        DAYS[utc.day_of_week() as usize],
        utc.day(),
        MONTHS[utc.month() as usize - 1],
        utc.year(),
        utc.hour(),
        utc.minute(),
        utc.second()
    )
}

/// Parses an HTTP-date in any of the three formats RFC 9110 section 5.6.7
/// requires recipients to accept (IMF-fixdate, RFC 850, asctime), plus the
/// lenient variants .NET's `HttpDateParser` accepts (single-digit days and
/// times, a missing weekday, `UTC` or a numeric `+0000` zone).
pub(crate) fn parse_date(s: &str) -> Option<DateTimeOffset> {
    let s = s.trim_matches(|c| c == ' ' || c == '\t');
    let mut parts: Vec<&str> = s.split([' ', '\t']).filter(|p| !p.is_empty()).collect();
    // Drop the weekday, with or without its comma.
    if let Some(first) = parts.first() {
        let day = first.trim_end_matches(',');
        if DAYS.iter().chain(LONG_DAYS.iter()).any(|d| d.eq_ignore_ascii_case(day)) {
            parts.remove(0);
        }
    }
    let (day, month, year, time, zone) = match parts.as_slice() {
        // 06 Nov 1994 08:49:37 GMT
        [d, m, y, t, z] => (*d, *m, *y, *t, Some(*z)),
        [d, m, y, t] if d.contains('-') => {
            // RFC 850: 06-Nov-94 08:49:37 GMT, split differently.
            let mut dmy = d.split('-');
            let (dd, mm, yy) = (dmy.next()?, dmy.next()?, dmy.next()?);
            return finish(dd, mm, yy, m, Some(y)).or_else(|| finish(dd, mm, yy, y, Some(t)));
        }
        // asctime: Nov  6 08:49:37 1994
        [m, d, t, y] if MONTHS.iter().any(|month| month.eq_ignore_ascii_case(m)) => (*d, *m, *y, *t, None),
        // A missing zone: 06 Nov 1994 08:49:37
        [d, m, y, t] => (*d, *m, *y, *t, None),
        [dmy, t, z] if dmy.contains('-') => {
            let mut it = dmy.split('-');
            let (dd, mm, yy) = (it.next()?, it.next()?, it.next()?);
            return finish(dd, mm, yy, t, Some(z));
        }
        _ => return None,
    };
    finish(day, month, year, time, zone)
}

fn finish(day: &str, month: &str, year: &str, time: &str, zone: Option<&str>) -> Option<DateTimeOffset> {
    if let Some(zone) = zone {
        let ok = ["GMT", "UTC", "UT", "Z", "+0000", "-0000", "+00:00"].iter().any(|z| z.eq_ignore_ascii_case(zone));
        if !ok {
            return None;
        }
    }
    let day: u32 = small_number(day, 2)?;
    let month = MONTHS.iter().position(|m| m.eq_ignore_ascii_case(month))? as u32 + 1;
    let mut year: i32 = small_number(year, 4)? as i32;
    if year < 100 {
        // RFC 9110: a two-digit year more than 50 years in the future is in the past century.
        year += if year < 50 { 2000 } else { 1900 };
    }
    let mut hms = time.split(':');
    let hour = small_number(hms.next()?, 2)?;
    let minute = small_number(hms.next()?, 2)?;
    let second = small_number(hms.next()?, 2)?;
    if hms.next().is_some() {
        return None;
    }
    DateTimeOffset::new_ymd_hms(year, month, day, hour, minute, second, TimeSpan::ZERO).ok()
}

fn small_number(s: &str, max_digits: usize) -> Option<u32> {
    if s.is_empty() || s.len() > max_digits || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_and_quotes() {
        assert!(is_token("text/plain".split('/').next().unwrap()));
        assert!(!is_token("a b"));
        assert_eq!(quoted_string_length(br#""a\"b" rest"#, 0), Some(6));
        assert_eq!(quoted_string_length(br#""open"#, 0), None);
        assert_eq!(comment_length(b"(a (nested) c) x", 0), Some(14));
        assert_eq!(unquote(r#""a\"b""#), "a\"b");
        assert_eq!(quote("a\"b"), r#""a\"b""#);
    }

    #[test]
    fn list_split_respects_quotes() {
        assert_eq!(split_list(r#"a, "b,c" , (x,y) d,, e"#), vec!["a", r#""b,c""#, "(x,y) d", "e"]);
        assert!(split_list(" , ").is_empty());
    }

    #[test]
    fn dates_round_trip() {
        let d = parse_date("Sun, 06 Nov 1994 08:49:37 GMT").unwrap();
        assert_eq!(format_date(&d), "Sun, 06 Nov 1994 08:49:37 GMT");
        assert_eq!(parse_date("Sunday, 06-Nov-94 08:49:37 GMT"), Some(d));
        assert_eq!(parse_date("Sun Nov  6 08:49:37 1994"), Some(d));
        assert_eq!(parse_date("6 Nov 1994 8:49:37 UTC"), Some(d));
        assert_eq!(parse_date("Sun, 06 Nov 1994 08:49:37 +0100"), None);
        assert_eq!(parse_date("garbage"), None);
    }

    #[test]
    fn quality() {
        assert_eq!(parse_quality("0.5"), Some(0.5));
        assert_eq!(parse_quality("1.5"), None);
        assert_eq!(format_quality(0.5), "0.5");
        assert_eq!(format_quality(1.0), "1");
        assert_eq!(format_quality(0.001), "0.001");
    }
}
