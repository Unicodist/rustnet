//! Date and time formatting in the invariant culture: a port of .NET's
//! `DateTimeFormat.FormatCustomized` and its fast paths for the `o`, `r`,
//! `s`, `u` and invariant `G` formats. Shared by `DateTime` and
//! `DateTimeOffset` (whose offset is passed explicitly).

use crate::{DateTime, DateTimeKind, Exception, Result, TimeSpan, TimeZoneInfo};

pub(crate) const MONTH_NAMES: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
pub(crate) const DAY_NAMES: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

pub(crate) fn invalid_format() -> Exception {
    Exception::format("Input string was not in a correct format.")
}

/// The invariant culture's patterns for the standard formats that expand.
pub(crate) fn standard_pattern(format: char) -> Option<&'static str> {
    Some(match format {
        'd' => "MM/dd/yyyy",
        'D' => "dddd, dd MMMM yyyy",
        'f' => "dddd, dd MMMM yyyy HH:mm",
        'F' | 'U' => "dddd, dd MMMM yyyy HH:mm:ss",
        'g' => "MM/dd/yyyy HH:mm",
        'G' => "MM/dd/yyyy HH:mm:ss",
        'm' | 'M' => "MMMM dd",
        'o' | 'O' => "yyyy'-'MM'-'dd'T'HH':'mm':'ss'.'fffffffK",
        'r' | 'R' => "ddd, dd MMM yyyy HH':'mm':'ss 'GMT'",
        's' => "yyyy'-'MM'-'dd'T'HH':'mm':'ss",
        't' => "HH:mm",
        'T' => "HH:mm:ss",
        'u' => "yyyy'-'MM'-'dd HH':'mm':'ss'Z'",
        'y' | 'Y' => "yyyy MMMM",
        _ => return None,
    })
}

/// Broken-down clock fields of a tick count.
struct Fields {
    year: i32,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
    second: u32,
    fraction: u32,
    day_of_week: usize,
}

fn fields(ticks: i64) -> Fields {
    let days = ticks / TimeSpan::TICKS_PER_DAY;
    let (year, month, day) = crate::date_time::days_to_date(days);
    let time = ticks % TimeSpan::TICKS_PER_DAY;
    Fields {
        year,
        month,
        day,
        hour: (time / TimeSpan::TICKS_PER_HOUR) as u32,
        minute: (time / TimeSpan::TICKS_PER_MINUTE % 60) as u32,
        second: (time / TimeSpan::TICKS_PER_SECOND % 60) as u32,
        fraction: (ticks % TimeSpan::TICKS_PER_SECOND) as u32,
        // 0001-01-01 was a Monday.
        day_of_week: ((days + 1) % 7) as usize,
    }
}

fn push_digits(out: &mut String, value: u32, min_digits: usize) {
    let mut buf = [0u8; 10];
    let mut i = buf.len();
    let mut v = value;
    loop {
        i -= 1;
        buf[i] = b'0' + (v % 10) as u8;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    for _ in buf.len() - i..min_digits {
        out.push('0');
    }
    // ASCII digits are valid UTF-8.
    out.push_str(std::str::from_utf8(&buf[i..]).unwrap_or_default());
}

fn push2(out: &mut String, value: u32) {
    out.push((b'0' + (value / 10 % 10) as u8) as char);
    out.push((b'0' + (value % 10) as u8) as char);
}

/// `+hh:mm` / `-hh:mm`.
fn push_offset(out: &mut String, offset: i64) {
    out.push(if offset >= 0 { '+' } else { '-' });
    let minutes = (offset.unsigned_abs() / TimeSpan::TICKS_PER_MINUTE as u64) as u32;
    push2(out, minutes / 60);
    out.push(':');
    push2(out, minutes % 60);
}

/// Formats `date_time` (a clock time) with `format`. `offset` is `None` for
/// a `DateTime` and the offset in ticks for a `DateTimeOffset`.
/// On error `out` is left as it was, like .NET's `TryFormat` writing nothing.
pub(crate) fn format(out: &mut String, date_time: DateTime, format: &str, offset: Option<i64>) -> Result<()> {
    let len = out.len();
    let result = format_unchecked(out, date_time, format, offset);
    if result.is_err() {
        out.truncate(len);
    }
    result
}

fn format_unchecked(out: &mut String, date_time: DateTime, format: &str, offset: Option<i64>) -> Result<()> {
    let mut chars = format.chars();
    let single = match (chars.next(), chars.next()) {
        (None, _) => {
            // `ToString()`: invariant "G", plus " zzz" for DateTimeOffset.
            format_general(out, date_time.ticks());
            if let Some(offset) = offset {
                out.push(' ');
                push_offset(out, offset);
            }
            return Ok(());
        }
        (Some(c), None) => c,
        _ => return format_custom(out, date_time, format, offset),
    };
    match single {
        'o' | 'O' => {
            let f = fields(date_time.ticks());
            push_iso_date_time(out, &f);
            out.push('.');
            push_digits(out, f.fraction, 7);
            match offset {
                Some(offset) => push_offset(out, offset),
                None => match date_time.kind() {
                    DateTimeKind::Utc => out.push('Z'),
                    DateTimeKind::Local => push_offset(out, TimeZoneInfo::local_utc_offset(date_time).ticks()),
                    DateTimeKind::Unspecified => {}
                },
            }
        }
        'r' | 'R' => {
            let f = fields(date_time.ticks() - offset.unwrap_or(0));
            out.push_str(&DAY_NAMES[f.day_of_week][..3]);
            out.push_str(", ");
            push2(out, f.day);
            out.push(' ');
            out.push_str(&MONTH_NAMES[f.month as usize - 1][..3]);
            out.push(' ');
            push_digits(out, f.year as u32, 4);
            out.push(' ');
            push_time(out, &f);
            out.push_str(" GMT");
        }
        's' => push_iso_date_time(out, &fields(date_time.ticks())),
        'u' => {
            let f = fields(date_time.ticks() - offset.unwrap_or(0));
            push_iso_date(out, &f);
            out.push(' ');
            push_time(out, &f);
            out.push('Z');
        }
        'G' if offset.is_none() => format_general(out, date_time.ticks()),
        'U' => {
            if offset.is_some() {
                return Err(invalid_format());
            }
            let utc = date_time.to_universal_time();
            format_custom(out, utc, "dddd, dd MMMM yyyy HH:mm:ss", None)?;
        }
        c => format_custom(out, date_time, standard_pattern(c).ok_or_else(invalid_format)?, offset)?,
    }
    Ok(())
}

fn push_iso_date(out: &mut String, f: &Fields) {
    push_digits(out, f.year as u32, 4);
    out.push('-');
    push2(out, f.month);
    out.push('-');
    push2(out, f.day);
}

fn push_time(out: &mut String, f: &Fields) {
    push2(out, f.hour);
    out.push(':');
    push2(out, f.minute);
    out.push(':');
    push2(out, f.second);
}

fn push_iso_date_time(out: &mut String, f: &Fields) {
    push_iso_date(out, f);
    out.push('T');
    push_time(out, f);
}

/// Invariant `G`: `MM/dd/yyyy HH:mm:ss`.
fn format_general(out: &mut String, ticks: i64) {
    let f = fields(ticks);
    push2(out, f.month);
    out.push('/');
    push2(out, f.day);
    out.push('/');
    push_digits(out, f.year as u32, 4);
    out.push(' ');
    push_time(out, &f);
}

/// `FormatCustomized`.
pub(crate) fn format_custom(out: &mut String, date_time: DateTime, format: &str, offset: Option<i64>) -> Result<()> {
    let chars: Vec<char> = format.chars().collect();
    format_chars(out, date_time, &chars, offset)
}

fn repeat(chars: &[char], i: usize) -> usize {
    chars[i..].iter().take_while(|&&c| c == chars[i]).count()
}

fn format_chars(out: &mut String, date_time: DateTime, chars: &[char], offset: Option<i64>) -> Result<()> {
    let ticks = date_time.ticks();
    let f = fields(ticks);
    let mut time_only = true;
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        let token_len;
        match ch {
            'g' => {
                token_len = repeat(chars, i);
                out.push_str("A.D.");
            }
            'h' => {
                token_len = repeat(chars, i);
                let hour12 = match f.hour {
                    0 => 12,
                    h if h > 12 => h - 12,
                    h => h,
                };
                push_digits(out, hour12, token_len.min(2));
            }
            'H' | 'm' | 's' => {
                token_len = repeat(chars, i);
                let value = match ch {
                    'H' => f.hour,
                    'm' => f.minute,
                    _ => f.second,
                };
                push_digits(out, value, token_len.min(2));
            }
            'f' | 'F' => {
                token_len = repeat(chars, i);
                if token_len > 7 {
                    return Err(invalid_format());
                }
                let mut fraction = f.fraction / 10u32.pow(7 - token_len as u32);
                if ch == 'f' {
                    push_digits(out, fraction, token_len);
                } else {
                    let mut digits = token_len;
                    while digits > 0 && fraction % 10 == 0 {
                        fraction /= 10;
                        digits -= 1;
                    }
                    if digits > 0 {
                        push_digits(out, fraction, digits);
                    } else if out.ends_with('.') {
                        out.pop();
                    }
                }
            }
            't' => {
                token_len = repeat(chars, i);
                let designator = if f.hour < 12 { "AM" } else { "PM" };
                out.push_str(if token_len == 1 { &designator[..1] } else { designator });
            }
            'd' => {
                token_len = repeat(chars, i);
                if token_len <= 2 {
                    push_digits(out, f.day, token_len);
                } else {
                    let name = DAY_NAMES[f.day_of_week];
                    out.push_str(if token_len == 3 { &name[..3] } else { name });
                }
                time_only = false;
            }
            'M' => {
                token_len = repeat(chars, i);
                if token_len <= 2 {
                    push_digits(out, f.month, token_len);
                } else {
                    let name = MONTH_NAMES[f.month as usize - 1];
                    out.push_str(if token_len == 3 { &name[..3] } else { name });
                }
                time_only = false;
            }
            'y' => {
                token_len = repeat(chars, i);
                if token_len <= 2 {
                    push_digits(out, f.year as u32 % 100, token_len);
                } else {
                    push_digits(out, f.year as u32, token_len);
                }
                time_only = false;
            }
            'z' => {
                token_len = repeat(chars, i);
                let offset = match offset {
                    Some(offset) => offset,
                    None if time_only && ticks < TimeSpan::TICKS_PER_DAY => {
                        TimeZoneInfo::local_utc_offset(DateTime::now()).ticks()
                    }
                    None if date_time.kind() == DateTimeKind::Utc => 0,
                    None => TimeZoneInfo::local_utc_offset(date_time).ticks(),
                };
                out.push(if offset >= 0 { '+' } else { '-' });
                let minutes = (offset.unsigned_abs() / TimeSpan::TICKS_PER_MINUTE as u64) as u32;
                match token_len {
                    1 => push_digits(out, minutes / 60, 1),
                    2 => push2(out, minutes / 60),
                    _ => {
                        push2(out, minutes / 60);
                        out.push(':');
                        push2(out, minutes % 60);
                    }
                }
            }
            'K' => {
                token_len = 1;
                match offset {
                    Some(offset) => push_offset(out, offset),
                    None => match date_time.kind() {
                        DateTimeKind::Local => push_offset(out, TimeZoneInfo::local_utc_offset(date_time).ticks()),
                        DateTimeKind::Utc => out.push('Z'),
                        DateTimeKind::Unspecified => {}
                    },
                }
            }
            ':' => {
                token_len = 1;
                out.push(':');
            }
            '/' => {
                token_len = 1;
                out.push('/');
            }
            '\'' | '"' => {
                token_len = quoted(out, chars, i)?;
            }
            '%' => match chars.get(i + 1) {
                Some(&next) if next != '%' => {
                    format_chars(out, date_time, &[next], offset)?;
                    token_len = 2;
                }
                _ => return Err(invalid_format()),
            },
            '\\' => match chars.get(i + 1) {
                Some(&next) => {
                    out.push(next);
                    token_len = 2;
                }
                None => return Err(invalid_format()),
            },
            other => {
                token_len = 1;
                out.push(other);
            }
        }
        i += token_len;
    }
    Ok(())
}

/// `ParseQuoteString`: copies a quoted literal (with `\` escapes) and returns
/// its length including the quotes.
pub(crate) fn quoted(out: &mut String, chars: &[char], start: usize) -> Result<usize> {
    let quote = chars[start];
    let mut i = start + 1;
    while i < chars.len() {
        let c = chars[i];
        i += 1;
        if c == quote {
            return Ok(i - start);
        }
        if c == '\\' {
            let escaped = *chars.get(i).ok_or_else(invalid_format)?;
            out.push(escaped);
            i += 1;
        } else {
            out.push(c);
        }
    }
    Err(Exception::format(format!("Cannot find a matching quote character for the character '{quote}'.")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fmt(dt: DateTime, pattern: &str, offset: Option<i64>) -> Result<String> {
        let mut out = String::new();
        format(&mut out, dt, pattern, offset).map(|()| out)
    }

    #[test]
    fn standard_formats_expand_like_the_invariant_culture() {
        let d = DateTime::new_hms_ms(2026, 12, 31, 23, 59, 58, 7).unwrap();
        let cases = [
            ("d", "12/31/2026"),
            ("D", "Thursday, 31 December 2026"),
            ("f", "Thursday, 31 December 2026 23:59"),
            ("F", "Thursday, 31 December 2026 23:59:58"),
            ("g", "12/31/2026 23:59"),
            ("G", "12/31/2026 23:59:58"),
            ("m", "December 31"),
            ("t", "23:59"),
            ("T", "23:59:58"),
            ("y", "2026 December"),
            ("o", "2026-12-31T23:59:58.0070000"),
            ("r", "Thu, 31 Dec 2026 23:59:58 GMT"),
        ];
        for (format, expected) in cases {
            assert_eq!(fmt(d, format, None).unwrap(), expected, "{format}");
            // The fast paths agree with their custom patterns.
            if let Some(pattern) = standard_pattern(format.chars().next().unwrap()) {
                if !matches!(format, "o" | "O") {
                    assert_eq!(fmt(d, pattern, None).unwrap(), expected, "{pattern}");
                }
            }
        }
        for single in ["a", "b", "c", "e", "h", "H", "K", "z", "Z", "x", "1", " "] {
            assert!(fmt(d, single, None).is_err(), "{single}");
        }
    }

    #[test]
    fn custom_tokens() {
        let d = DateTime::new_hms_ms(5, 1, 2, 0, 7, 3, 450).unwrap();
        assert_eq!(fmt(d, "y yy yyy yyyy yyyyy", None).unwrap(), "5 05 005 0005 00005");
        assert_eq!(fmt(d, "h hh hhh H HH HHH", None).unwrap(), "12 12 12 0 00 00");
        assert_eq!(fmt(d, "t tt", None).unwrap(), "A AM");
        assert_eq!(fmt(d, "f ff FFF FFFF fffffff", None).unwrap(), "4 45 45 45 4500000");
        assert_eq!(fmt(d, "d dd ddd dddd", None).unwrap(), "2 02 Sun Sunday");
        assert_eq!(fmt(d, "M MM MMM MMMM MMMMM", None).unwrap(), "1 01 Jan January January");
        assert_eq!(fmt(d, "gg", None).unwrap(), "A.D.");
        assert_eq!(fmt(d, "\"q\\\"uoted\" 'it''s'", None).unwrap(), "q\"uoted its");
        assert_eq!(fmt(d, "\\d\\M", None).unwrap(), "dM");
        assert_eq!(fmt(d, "HH.FFF", None).unwrap(), "00.45");
        let whole = DateTime::new_hms(2026, 1, 1, 13, 0, 0).unwrap();
        assert_eq!(fmt(whole, "HH:mm:ss.FFF", None).unwrap(), "13:00:00");
        assert_eq!(fmt(whole, "h tt", None).unwrap(), "1 PM");
        assert!(fmt(d, "'unterminated", None).is_err());
        assert!(fmt(d, "\"x\\", None).is_err());
        assert!(fmt(d, "%%", None).is_err());
        // A failed format leaves the buffer untouched.
        let mut buf = String::from("ts=");
        assert!(format(&mut buf, d, "yyyy-MM-dd 'oops", None).is_err());
        assert_eq!(buf, "ts=");
    }

    #[test]
    fn offsets() {
        let d = DateTime::new_hms(2026, 6, 1, 8, 0, 0).unwrap();
        let five_45 = 5 * TimeSpan::TICKS_PER_HOUR + 45 * TimeSpan::TICKS_PER_MINUTE;
        assert_eq!(fmt(d, "z zz zzz K", Some(five_45)).unwrap(), "+5 +05 +05:45 +05:45");
        assert_eq!(fmt(d, "z zz zzz K", Some(-five_45)).unwrap(), "-5 -05 -05:45 -05:45");
        assert_eq!(fmt(d, "%K", None).unwrap(), "");
        let utc = d.specify_kind(DateTimeKind::Utc);
        assert_eq!(fmt(utc, "zzz|K", None).unwrap(), "+00:00|Z");
        // Unspecified values use the local offset for 'z', as .NET does.
        let local = TimeZoneInfo::local().get_utc_offset(d).ticks();
        let mut expected = String::new();
        push_offset(&mut expected, local);
        assert_eq!(fmt(d, "zzz", None).unwrap(), expected);
    }
}
