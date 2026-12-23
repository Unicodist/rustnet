//! The dates servers put in `Expires`.

use rustnet_system::globalization::DateTimeStyles;
use rustnet_system::{DateTime, DateTimeKind};

const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];

/// Parses an `Expires` value to UTC.
///
/// .NET hands it to `DateTime.TryParse`. This reads the same dates with the
/// algorithm browsers use (RFC 6265 section 5.1.1: find a time, a day, a
/// month name and a year, in any order and with any separators), then falls
/// back to `DateTime` parsing for all-numeric ones. A numeric offset is
/// applied, as in .NET; without one the time is UTC, as the RFC says.
pub(super) fn parse_cookie_date(s: &str) -> Option<DateTime> {
    let s = s.trim();
    // The weekday is not looked at, so it may be wrong.
    let s = match s.split_once(',') {
        Some((day, rest)) if day.bytes().all(|b| b.is_ascii_alphabetic()) => rest.trim_start(),
        _ => s,
    };
    let (rest, offset_minutes) = split_offset(s);
    if let Some(date) = parse_rfc6265(rest) {
        return match offset_minutes {
            0 => Some(date),
            minutes => date.add_minutes(-f64::from(minutes)).ok(),
        };
    }
    let styles =
        DateTimeStyles::ALLOW_WHITE_SPACES | DateTimeStyles::ADJUST_TO_UNIVERSAL | DateTimeStyles::ASSUME_UNIVERSAL;
    DateTime::try_parse_styles(s, styles).ok().flatten()
}

/// Splits off a trailing `+hhmm` or `-hh:mm`, returning it in minutes.
fn split_offset(s: &str) -> (&str, i32) {
    let none = (s, 0);
    let Some(space) = s.rfind([' ', '\t']) else { return none };
    let token = s[space + 1..].trim_start_matches("GMT").trim_start_matches("UTC");
    let (sign, digits) = match token.as_bytes() {
        [b'+', rest @ ..] => (1, rest),
        [b'-', rest @ ..] => (-1, rest),
        _ => return none,
    };
    let (h, m) = match digits {
        [a, b, c, d] | [a, b, b':', c, d] if [a, b, c, d].iter().all(|x| x.is_ascii_digit()) => {
            let n = |x: &u8, y: &u8| i32::from(x - b'0') * 10 + i32::from(y - b'0');
            (n(a, b), n(c, d))
        }
        _ => return none,
    };
    if h > 14 || m > 59 { none } else { (&s[..space], sign * (h * 60 + m)) }
}

fn parse_rfc6265(s: &str) -> Option<DateTime> {
    let (mut time, mut afternoon, mut day, mut month, mut year) = (None, None, None, None, None);
    for token in s.split(is_delimiter).filter(|t| !t.is_empty()) {
        if token.eq_ignore_ascii_case("am") || token.eq_ignore_ascii_case("pm") {
            // Not in the RFC, but .NET reads a 12-hour clock.
            afternoon = Some(token.eq_ignore_ascii_case("pm"));
            continue;
        }
        if time.is_none() {
            time = parse_time(token);
            if time.is_some() {
                continue;
            }
        }
        if day.is_none() {
            day = leading_number(token, 1, 2);
            if day.is_some() {
                continue;
            }
        }
        if month.is_none() {
            month = token.get(..3).and_then(|t| MONTHS.iter().position(|m| m.eq_ignore_ascii_case(t)));
            if month.is_some() {
                continue;
            }
        }
        if year.is_none() {
            year = leading_number(token, 2, 4);
        }
    }
    let (hour, minute, second) = time?;
    let hour = match afternoon {
        None => hour,
        Some(pm) if (1..=12).contains(&hour) => hour % 12 + if pm { 12 } else { 0 },
        Some(_) => return None,
    };
    let year = match year? {
        // .NET's invariant TwoDigitYearMax is 2049.
        y @ 0..=49 => y + 2000,
        y @ 50..=99 => y + 1900,
        y => y,
    };
    let date = DateTime::new_hms(year as i32, month? as u32 + 1, day?, hour, minute, second).ok()?;
    Some(date.specify_kind(DateTimeKind::Utc))
}

fn is_delimiter(c: char) -> bool {
    matches!(c, '\t' | ' '..='/' | ';'..='@' | '['..='`' | '{'..='~')
}

/// The number `token` starts with, if it has `min..=max` digits.
fn leading_number(token: &str, min: usize, max: usize) -> Option<u32> {
    let digits = token.bytes().take_while(u8::is_ascii_digit).count();
    if (min..=max).contains(&digits) { token[..digits].parse().ok() } else { None }
}

/// `h:m:s`, each of one or two digits.
fn parse_time(token: &str) -> Option<(u32, u32, u32)> {
    let mut parts = token.splitn(3, ':');
    let (h, m, s) = (parts.next()?, parts.next()?, parts.next()?);
    if h.len() > 2 || m.len() > 2 || !(h.bytes().chain(m.bytes())).all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((h.parse().ok()?, m.parse().ok()?, leading_number(s, 1, 2)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn iso(s: &str) -> Option<String> {
        parse_cookie_date(s).map(|d| {
            assert_eq!(d.kind(), DateTimeKind::Utc, "{s}");
            d.to_string_format("yyyy-MM-dd HH:mm:ss").unwrap()
        })
    }

    #[test]
    fn formats_seen_in_the_wild() {
        let expected = Some("2031-11-09 23:12:40".to_owned());
        for s in [
            "Sun, 09 Nov 2031 23:12:40 GMT",
            " 09 Nov 2031 23:12:40 GMT",
            "Sunday, 09-Nov-31 23:12:40 GMT",
            "Sun, 09-Nov-2031 23:12:40 GMT",
            "Sun Nov  9 23:12:40 2031",
            "9 November 2031 23:12:40",
            "09 Nov 2031 23:12:40 UTC",
            "Mon, 10 Nov 2031 00:12:40 +0100",
            "Mon, 10 Nov 2031 00:12:40 GMT+0100",
            "Sun, 09 Nov 2031 18:12:40 -05:00",
            "2031-11-09T23:12:40Z",
            "11/09/2031 23:12:40",
            // The wrong weekday.
            "Mon, 11/09/2031 23:12:40",
            "Mon, 09 Nov 2031 11:12:40 PM",
        ] {
            assert_eq!(iso(s), expected, "{s}");
        }
        assert_eq!(iso("Thu, 01-Jan-70 00:00:01 GMT").as_deref(), Some("1970-01-01 00:00:01"));
        assert_eq!(iso("Thu, 01 Jan 1970 00:00:00 GMT").as_deref(), Some("1970-01-01 00:00:00"));
    }

    #[test]
    fn rejects_what_is_not_a_date() {
        for s in ["", "0", "-1", "never", "Sun, 32 Nov 2031 23:12:40 GMT", "09 Nov 2031 25:00:00 GMT", "é é é"] {
            assert_eq!(iso(s), None, "{s}");
        }
    }
}
