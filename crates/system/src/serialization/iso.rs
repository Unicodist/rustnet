//! ISO 8601 dates as `System.Text.Json` writes them
//! (`JsonWriterHelper.Date.cs`) and reads them (`JsonHelpers.Date.cs`).

use super::text::{Text, push_time};
use crate::date_time::{date_to_days, days_to_date};
use crate::{DateOnly, DateTime, DateTimeKind, DateTimeOffset, TimeSpan, TimeZoneInfo};

/// `MaximumDateTimeOffsetParseLength`: 33 characters and 9 more fraction digits.
const MAX_LENGTH: usize = 42;
/// `DateTimeParseNumFractionDigits`: digits after the seventh are dropped.
const MAX_FRACTION_DIGITS: usize = 16;

fn push_date(text: &mut Text, days: i64) {
    let (year, month, day) = days_to_date(days);
    text.push_number(year.unsigned_abs(), 4);
    text.push(b'-');
    text.push_number(month, 2);
    text.push(b'-');
    text.push_number(day, 2);
}

fn push_date_time(text: &mut Text, ticks: i64) {
    push_date(text, ticks / TimeSpan::TICKS_PER_DAY);
    text.push(b'T');
    push_time(text, (ticks % TimeSpan::TICKS_PER_DAY / TimeSpan::TICKS_PER_SECOND) as u32);
    text.push_trimmed_fraction((ticks % TimeSpan::TICKS_PER_SECOND) as u32);
}

fn push_offset(text: &mut Text, offset: TimeSpan) {
    let minutes = (offset.ticks().unsigned_abs() / TimeSpan::TICKS_PER_MINUTE as u64) as u32;
    text.push(if offset.ticks() >= 0 { b'+' } else { b'-' });
    text.push_number(minutes / 60, 2);
    text.push(b':');
    text.push_number(minutes % 60, 2);
}

pub(super) fn write_date_only(value: DateOnly) -> Text {
    let mut text = Text::new();
    push_date(&mut text, i64::from(value.day_number()));
    text
}

pub(super) fn write_date_time(value: DateTime) -> Text {
    let mut text = Text::new();
    push_date_time(&mut text, value.ticks());
    match value.kind() {
        DateTimeKind::Utc => text.push(b'Z'),
        DateTimeKind::Local => push_offset(&mut text, TimeZoneInfo::local_utc_offset(value)),
        DateTimeKind::Unspecified => {}
    }
    text
}

pub(super) fn write_date_time_offset(value: DateTimeOffset) -> Text {
    let mut text = Text::new();
    push_date_time(&mut text, value.ticks());
    push_offset(&mut text, value.offset());
    text
}

enum Zone {
    /// Nothing after the time.
    None,
    Utc,
    /// The offset in ticks, not validated.
    Offset(i64),
}

struct Parsed {
    /// Clock time in ticks.
    ticks: i64,
    zone: Zone,
    date_only: bool,
}

fn two_digits(b: &[u8], at: usize) -> Option<u32> {
    let digit = |b: u8| b.is_ascii_digit().then(|| u32::from(b - b'0'));
    Some(digit(*b.get(at)?)? * 10 + digit(*b.get(at + 1)?)?)
}

/// `yyyy-MM-dd[THH:mm[:ss[.f...]][Z|±hh[:mm]]]` with up to 16 fraction digits.
fn parse(s: &str) -> Option<Parsed> {
    let b = s.as_bytes();
    if !(10..=MAX_LENGTH).contains(&b.len()) || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let year = two_digits(b, 0)? * 100 + two_digits(b, 2)?;
    let days = date_to_days(year as i32, two_digits(b, 5)?, two_digits(b, 8)?).ok()?;
    let mut ticks = days * TimeSpan::TICKS_PER_DAY;
    if b.len() == 10 {
        return Some(Parsed { ticks, zone: Zone::None, date_only: true });
    }

    if b[10] != b'T' || b.get(13) != Some(&b':') {
        return None;
    }
    let (hour, minute) = (two_digits(b, 11)?, two_digits(b, 14)?);
    let mut second = 0;
    let mut fraction = 0;
    let mut at = 16;
    if b.get(at) == Some(&b':') {
        second = two_digits(b, 17)?;
        at = 19;
        if b.get(at) == Some(&b'.') {
            // .NET takes a point without digits if an offset follows.
            if b.len() < 21 {
                return None;
            }
            at += 1;
            let digits = b[at..].iter().take(MAX_FRACTION_DIGITS).take_while(|b| b.is_ascii_digit()).count();
            for i in 0..7 {
                fraction = fraction * 10 + if i < digits { i64::from(b[at + i] - b'0') } else { 0 };
            }
            at += digits;
        }
    }
    if hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    ticks += i64::from(hour * 3600 + minute * 60 + second) * TimeSpan::TICKS_PER_SECOND + fraction;

    let zone = match b[at..] {
        [] => Zone::None,
        [b'Z'] => Zone::Utc,
        [sign @ (b'+' | b'-'), ref offset @ ..] => {
            let hours = two_digits(offset, 0)?;
            let minutes = match offset.len() {
                2 => 0,
                5 if offset[2] == b':' => two_digits(offset, 3)?,
                _ => return None,
            };
            if minutes > 59 {
                return None;
            }
            let offset = i64::from(hours * 60 + minutes) * TimeSpan::TICKS_PER_MINUTE;
            Zone::Offset(if sign == b'-' { -offset } else { offset })
        }
        _ => return None,
    };
    Some(Parsed { ticks, zone, date_only: false })
}

pub(super) fn read_date_only(s: &str) -> Option<DateOnly> {
    let parsed = parse(s).filter(|parsed| parsed.date_only)?;
    Some(DateOnly::from_date_time(DateTime::from_raw(parsed.ticks, DateTimeKind::Unspecified)))
}

pub(super) fn read_date_time(s: &str) -> Option<DateTime> {
    let Parsed { ticks, zone, .. } = parse(s)?;
    Some(match zone {
        Zone::None => DateTime::from_raw(ticks, DateTimeKind::Unspecified),
        Zone::Utc => DateTime::from_raw(ticks, DateTimeKind::Utc),
        Zone::Offset(offset) => with_offset(ticks, offset)?.local_date_time(),
    })
}

pub(super) fn read_date_time_offset(s: &str) -> Option<DateTimeOffset> {
    let Parsed { ticks, zone, .. } = parse(s)?;
    match zone {
        Zone::None => DateTimeOffset::new(DateTime::from_raw(ticks, DateTimeKind::Local)).ok(),
        Zone::Utc => with_offset(ticks, 0),
        Zone::Offset(offset) => with_offset(ticks, offset),
    }
}

/// `None` for an offset over 14 hours or a UTC time outside years 1 to 9999.
fn with_offset(ticks: i64, offset: i64) -> Option<DateTimeOffset> {
    DateTimeOffset::from_ticks(ticks, TimeSpan::from_ticks(offset)).ok()
}
