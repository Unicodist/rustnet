//! Exact date and time parsing in the invariant culture: a port of .NET's
//! `DateTimeParse.DoStrictParse` / `ParseByFormat` and the time zone
//! post-processing (`DetermineTimeZoneAdjustments`,
//! `DateTimeOffsetTimeZonePostProcessing`). Shared by `DateTime`,
//! `DateTimeOffset`, `DateOnly` and `TimeOnly`.

use std::borrow::Cow;
use std::sync::LazyLock;

use crate::date_format::{DAY_NAMES, MONTH_NAMES, standard_pattern};
use crate::date_time::MAX_TICKS;
use crate::globalization::DateTimeStyles;
use crate::{DateTime, DateTimeKind, Exception, TimeSpan, TimeZoneInfo};

const MAX_OFFSET: i64 = 14 * TimeSpan::TICKS_PER_HOUR;

/// Flags the callers inspect (a subset of .NET's `ParseFlags`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct ParseFlags {
    pub time_zone_used: bool,
    pub time_zone_utc: bool,
    pub parsed_month_name: bool,
}

/// A successful parse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Parsed {
    pub date: DateTime,
    /// The offset in ticks (meaningful when parsing a `DateTimeOffset`).
    pub offset: i64,
    pub flags: ParseFlags,
}

/// Why a parse failed (.NET's `ParseFailureKind`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Failure {
    BadDateTime,
    BadFormatSpecifier(String),
    NoFormatSpecifier,
    BadQuote(char),
    RepeatPattern(char),
    BadDayOfWeek,
    BadCalendar,
    DateOutOfRange,
    OffsetOutOfRange,
    UtcOutOfRange,
    MissingIncompleteDate,
}

impl Failure {
    /// The `FormatException` .NET throws for this failure on `input`.
    pub(crate) fn to_exception(&self, input: &str) -> Exception {
        Exception::format(match self {
            Failure::BadDateTime => format!("String '{input}' was not recognized as a valid DateTime."),
            Failure::BadFormatSpecifier(f) => format!("Format specifier '{f}' was invalid."),
            Failure::NoFormatSpecifier => "No format specifiers were provided.".to_owned(),
            Failure::BadQuote(c) => format!("Cannot find a matching quote character for the character '{c}'."),
            Failure::RepeatPattern(c) => {
                format!("DateTime pattern '{c}' appears more than once with different values.")
            }
            Failure::BadDayOfWeek => format!(
                "String '{input}' was not recognized as a valid DateTime because the day of week was incorrect."
            ),
            Failure::BadCalendar => format!(
                "The DateTime represented by the string '{input}' is not supported in calendar 'System.Globalization.GregorianCalendar'."
            ),
            Failure::DateOutOfRange => format!("The DateTime represented by the string '{input}' is out of range."),
            Failure::OffsetOutOfRange => {
                format!("The time zone offset of string '{input}' must be within plus or minus 14 hours.")
            }
            Failure::UtcOutOfRange => {
                format!("The UTC representation of the date '{input}' falls outside the year range 1-9999.")
            }
            Failure::MissingIncompleteDate => {
                format!("There must be at least a partial date with a year present in the input string '{input}'.")
            }
        })
    }
}

/// The input being parsed, with .NET's `__DTString` cursor semantics: `index`
/// is the position of the current character, starting at -1.
struct Cursor<'a> {
    chars: Cow<'a, [char]>,
    index: isize,
}

impl<'a> Cursor<'a> {
    fn new(chars: &'a [char]) -> Self {
        Cursor { chars: Cow::Borrowed(chars), index: -1 }
    }
    fn len(&self) -> isize {
        self.chars.len() as isize
    }
    fn at(&self, i: isize) -> Option<char> {
        usize::try_from(i).ok().and_then(|i| self.chars.get(i).copied())
    }
    fn current(&self) -> char {
        self.at(self.index).unwrap_or('\0')
    }
    fn get_next(&mut self) -> bool {
        self.index += 1;
        self.index < self.len()
    }
    fn get_next_digit(&mut self) -> bool {
        self.index += 1;
        self.at(self.index).is_some_and(|c| c.is_ascii_digit())
    }
    fn digit(&self) -> i32 {
        self.current() as i32 - '0' as i32
    }
    /// `Match(char)`: a space in the pattern also matches U+00A0 and U+202F.
    fn match_char(&mut self, ch: char) -> bool {
        self.index += 1;
        match self.at(self.index) {
            Some(c) if c == ch || (ch == ' ' && matches!(c, '\u{00A0}' | '\u{202F}')) => true,
            Some(_) => {
                self.index -= 1;
                false
            }
            None => false,
        }
    }
    /// `Match(string)`: ordinal prefix match after the current position.
    fn match_str(&mut self, s: &str) -> bool {
        self.index += 1;
        let start = self.index;
        let mut end = start;
        for (i, c) in (start..).zip(s.chars()) {
            if self.at(i) != Some(c) {
                return false;
            }
            end = i + 1;
        }
        self.index = end - 1;
        true
    }
    /// `MatchSpecifiedWord`: case-insensitive match at the current position.
    fn match_word_here(&self, word: &str) -> bool {
        let mut i = self.index;
        for w in word.chars() {
            match self.at(i) {
                Some(c) if eq_ignore_case(c, w) => i += 1,
                _ => return false,
            }
        }
        true
    }
    fn skip_white_spaces(&mut self) {
        while self.at(self.index + 1).is_some_and(char::is_whitespace) {
            self.index += 1;
        }
    }
    fn trim_tail(&mut self) {
        let keep = self.chars.iter().rposition(|c| !c.is_whitespace()).map_or(0, |i| i + 1);
        match &mut self.chars {
            Cow::Borrowed(chars) => *chars = &chars[..keep],
            Cow::Owned(chars) => chars.truncate(keep),
        }
    }
    /// `GetRepeatCount`: how often the current character repeats; moves to
    /// the last repetition.
    fn repeat_count(&mut self) -> usize {
        let c = self.current();
        let mut pos = self.index + 1;
        while self.at(pos) == Some(c) {
            pos += 1;
        }
        let count = (pos - self.index) as usize;
        self.index = pos - 1;
        count
    }
    fn remove_trailing_in_quote_spaces(&mut self) {
        let n = self.chars.len();
        if n <= 2 {
            return;
        }
        let last = self.chars[n - 1];
        if (last == '\'' || last == '"') && self.chars[n - 2].is_whitespace() {
            let mut i = n - 2;
            while i >= 1 && self.chars[i - 1].is_whitespace() {
                i -= 1;
            }
            let chars = self.chars.to_mut();
            chars.truncate(i);
            chars.push(last);
        }
    }
    fn remove_leading_in_quote_spaces(&mut self) {
        if self.chars.len() <= 2 {
            return;
        }
        let first = self.chars[0];
        if first == '\'' || first == '"' {
            let mut i = 0;
            while i + 1 < self.chars.len() && self.chars[i + 1].is_whitespace() {
                i += 1;
            }
            if i != 0 {
                self.chars.to_mut().drain(1..=i);
            }
        }
    }
}

fn eq_ignore_case(a: char, b: char) -> bool {
    a == b
        || (a.is_ascii() && b.is_ascii() && a.eq_ignore_ascii_case(&b))
        || (!a.is_ascii() && a.to_lowercase().eq(b.to_lowercase()))
}

/// `ParseDigits(str, min, max)`.
fn parse_digits_range(str: &mut Cursor, min: usize, max: usize) -> Option<i32> {
    let start = str.index;
    let mut value = 0i32;
    let mut len = 0;
    while len < max {
        if !str.get_next_digit() {
            str.index -= 1;
            break;
        }
        value = value * 10 + str.digit();
        len += 1;
    }
    if len < min {
        str.index = start;
        return None;
    }
    Some(value)
}

/// `ParseDigits(str, len)`: `1` means one or two digits, otherwise exactly `len`.
fn parse_digits(str: &mut Cursor, len: usize) -> Option<i32> {
    if len == 1 { parse_digits_range(str, 1, 2) } else { parse_digits_range(str, len, len) }
}

/// `ParseFractionExact`: up to `max` digits; returns (ticks, complete).
fn parse_fraction_exact(str: &mut Cursor, max: usize) -> Option<(i64, bool)> {
    if !str.get_next_digit() {
        str.index -= 1;
        return None;
    }
    let mut value = i64::from(str.digit());
    let mut len = 1;
    while len < max {
        if !str.get_next_digit() {
            str.index -= 1;
            break;
        }
        value = value * 10 + i64::from(str.digit());
        len += 1;
    }
    // Seven digits are ticks; .NET computes a double and rounds, which is exact here.
    Some((value * 10i64.pow(7 - len as u32), len == max))
}

/// `ParseTimeZoneOffset`.
fn parse_time_zone_offset(str: &mut Cursor, len: usize) -> Option<i64> {
    if !str.get_next() {
        return None;
    }
    let positive = match str.current() {
        '+' => true,
        '-' => false,
        _ => return None,
    };
    let (hours, minutes) = if len <= 2 {
        (parse_digits(str, len)?, 0)
    } else {
        let hours = parse_digits(str, 1)?;
        // The ':' between hours and minutes is optional.
        str.match_char(':');
        (hours, parse_digits(str, 2)?)
    };
    if !(0..60).contains(&minutes) {
        return None;
    }
    let ticks = i64::from(hours) * TimeSpan::TICKS_PER_HOUR + i64::from(minutes) * TimeSpan::TICKS_PER_MINUTE;
    Some(if positive { ticks } else { -ticks })
}

/// Longest case-insensitive prefix match of `names` at the next position.
fn match_name(str: &mut Cursor, names: &[&str], abbreviated: bool) -> Option<usize> {
    if !str.get_next() {
        return None;
    }
    let mut best: Option<(usize, usize)> = None;
    for (i, name) in names.iter().enumerate() {
        let candidate = if abbreviated { &name[..3] } else { name };
        let len = candidate.len();
        if best.is_none_or(|(_, l)| len > l) && str.match_word_here(candidate) {
            best = Some((i, len));
        }
    }
    let (i, len) = best?;
    str.index += len as isize - 1;
    Some(i)
}

/// `MatchWord`: `target` (ignoring case) not followed by a letter.
fn match_word(str: &mut Cursor, target: &str) -> bool {
    if !str.match_word_here(target) {
        return false;
    }
    let next = str.index + target.chars().count() as isize;
    if str.at(next).is_some_and(char::is_alphabetic) {
        return false;
    }
    str.index = next;
    true
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TimeMark {
    NotSet,
    Am,
    Pm,
}

/// `DateTimeResult` plus `ParsingInfo`.
struct State {
    year: i32,
    month: i32,
    day: i32,
    hour: i32,
    minute: i32,
    second: i32,
    fraction: i64,
    day_of_week: i32,
    time_mark: TimeMark,
    use_hour12: bool,
    use_two_digit_year: bool,
    allow_inner_white: bool,
    allow_trailing_white: bool,
    offset: i64,
    flags: ParseFlags,
    capture_offset: bool,
    rfc1123: bool,
    utc_sort: bool,
    /// A general `Parse`: .NET's lexer reads `GMT` and `Z` (either case) as
    /// UTC designators wherever they appear.
    general: bool,
}

fn check_new(current: &mut i32, value: i32, ch: char) -> Result<(), Failure> {
    if *current == -1 {
        *current = value;
        Ok(())
    } else if *current != value {
        Err(Failure::RepeatPattern(ch))
    } else {
        Ok(())
    }
}

/// `TryParseQuoteString`: the literal and the quoted token's length.
fn quote_string(format: &[char], pos: usize) -> Option<(String, usize)> {
    let quote = format[pos];
    let mut out = String::new();
    let mut i = pos + 1;
    while i < format.len() {
        let c = format[i];
        i += 1;
        if c == quote {
            return Some((out, i - pos));
        }
        if c == '\\' {
            out.push(*format.get(i)?);
            i += 1;
        } else {
            out.push(c);
        }
    }
    None
}

/// `ParseByFormat`: one format token at `format.index`.
fn parse_by_format(str: &mut Cursor, format: &mut Cursor, st: &mut State) -> Result<(), Failure> {
    let ch = format.current();
    let bad = Failure::BadDateTime;
    match ch {
        'y' => {
            let len = format.repeat_count();
            if len <= 2 {
                st.use_two_digit_year = true;
            }
            let year = parse_digits(str, len).ok_or(bad)?;
            check_new(&mut st.year, year, ch)?;
        }
        'M' => {
            let len = format.repeat_count();
            let month = if len <= 2 {
                parse_digits(str, len).ok_or(bad)?
            } else {
                st.flags.parsed_month_name = true;
                match_name(str, &MONTH_NAMES, len == 3).ok_or(bad)? as i32 + 1
            };
            check_new(&mut st.month, month, ch)?;
        }
        'd' => {
            let len = format.repeat_count();
            if len <= 2 {
                let day = parse_digits(str, len).ok_or(bad)?;
                check_new(&mut st.day, day, ch)?;
            } else {
                let dow = match_name(str, &DAY_NAMES, len == 3).ok_or(bad)? as i32;
                check_new(&mut st.day_of_week, dow, ch)?;
            }
        }
        'g' => {
            format.repeat_count();
            if !str.get_next() {
                return Err(bad);
            }
            // The invariant culture's only era: "A.D." or "AD".
            let len = if str.match_word_here("A.D.") {
                4
            } else if str.match_word_here("AD") {
                2
            } else {
                return Err(bad);
            };
            str.index += len - 1;
        }
        'h' | 'H' | 'm' | 's' => {
            if ch == 'h' {
                st.use_hour12 = true;
            }
            let len = format.repeat_count();
            let value = parse_digits(str, if len < 2 { 1 } else { 2 }).ok_or(bad)?;
            let slot = match ch {
                'h' | 'H' => &mut st.hour,
                'm' => &mut st.minute,
                _ => &mut st.second,
            };
            check_new(slot, value, ch)?;
        }
        'f' | 'F' => {
            let len = format.repeat_count();
            if len > 7 {
                return Err(bad);
            }
            let fraction = match parse_fraction_exact(str, len) {
                Some((ticks, complete)) => {
                    if !complete && ch == 'f' {
                        return Err(bad);
                    }
                    ticks
                }
                None if ch == 'f' => return Err(bad),
                None => 0,
            };
            if st.fraction < 0 {
                st.fraction = fraction;
            } else if fraction != st.fraction {
                return Err(Failure::RepeatPattern(ch));
            }
        }
        't' => {
            let len = format.repeat_count();
            if !str.get_next() {
                return Err(bad);
            }
            let mark = if len == 1 {
                // Case-sensitive first letter of "AM"/"PM".
                match str.current() {
                    'A' => TimeMark::Am,
                    'P' => TimeMark::Pm,
                    _ => return Err(bad),
                }
            } else if str.match_word_here("AM") {
                str.index += 1;
                TimeMark::Am
            } else if str.match_word_here("PM") {
                str.index += 1;
                TimeMark::Pm
            } else {
                return Err(bad);
            };
            if st.time_mark == TimeMark::NotSet {
                st.time_mark = mark;
            } else if st.time_mark != mark {
                return Err(Failure::RepeatPattern(ch));
            }
        }
        'z' => {
            let len = format.repeat_count();
            let offset = parse_time_zone_offset(str, len).ok_or(bad)?;
            if st.flags.time_zone_used && offset != st.offset {
                return Err(Failure::RepeatPattern('z'));
            }
            st.offset = offset;
            st.flags.time_zone_used = true;
        }
        'Z' => {
            if st.flags.time_zone_used && st.offset != 0 {
                return Err(Failure::RepeatPattern('Z'));
            }
            st.flags.time_zone_used = true;
            st.flags.time_zone_utc = true;
            st.offset = 0;
            str.index += 1;
            if !match_word(str, "GMT") && !match_word(str, "Z") {
                return Err(bad);
            }
            str.index -= 1;
        }
        'K' => {
            if str.match_char('Z') || (st.general && str.match_char('z')) {
                if st.flags.time_zone_used && st.offset != 0 {
                    return Err(Failure::RepeatPattern('K'));
                }
                st.flags.time_zone_used = true;
                st.flags.time_zone_utc = true;
                st.offset = 0;
            } else if str.match_char('+') || str.match_char('-') {
                str.index -= 1;
                let offset = parse_time_zone_offset(str, 3).ok_or(bad)?;
                if st.flags.time_zone_used && offset != st.offset {
                    return Err(Failure::RepeatPattern('K'));
                }
                st.offset = offset;
                st.flags.time_zone_used = true;
            }
        }
        ':' | '/' => {
            if !str.match_char(ch) {
                return Err(bad);
            }
        }
        '"' | '\'' => {
            let pos = format.index as usize;
            let (literal, len) = quote_string(&format.chars, pos).ok_or(Failure::BadQuote(ch))?;
            format.index += len as isize - 1;
            for c in literal.chars() {
                if st.allow_inner_white && c.is_whitespace() {
                    str.skip_white_spaces();
                } else if !str.match_char(c) {
                    return Err(bad);
                }
            }
            if st.general && (literal == "GMT" || literal == "Z") {
                st.flags.time_zone_used = true;
                st.flags.time_zone_utc = true;
                st.offset = 0;
            } else if st.capture_offset && ((st.rfc1123 && literal == "GMT") || (st.utc_sort && literal == "Z")) {
                st.flags.time_zone_used = true;
                st.offset = 0;
            }
        }
        '%' => {
            let next = format.at(format.index + 1);
            if next.is_none() || next == Some('%') {
                return Err(Failure::BadFormatSpecifier(format.chars.iter().collect()));
            }
        }
        '\\' => {
            if format.get_next() {
                if !str.match_char(format.current()) {
                    return Err(bad);
                }
            } else {
                return Err(Failure::BadFormatSpecifier(format.chars.iter().collect()));
            }
        }
        '.' => {
            if !str.match_char('.') {
                // A missing '.' is fine when only optional fraction digits follow.
                if format.match_char('F') {
                    format.repeat_count();
                } else {
                    return Err(bad);
                }
            }
        }
        _ => {
            if st.allow_inner_white && ch.is_whitespace() {
                // Inner white space was skipped already.
            } else if format.match_word_here("GMT") {
                format.index += 2;
                st.flags.time_zone_used = true;
                st.offset = 0;
                if !str.match_str("GMT") {
                    return Err(bad);
                }
            } else if !str.match_char(ch) {
                if st.allow_trailing_white && ch.is_whitespace() && format.get_next() {
                    return parse_by_format(str, format, st);
                }
                return Err(bad);
            }
        }
    }
    Ok(())
}

/// Expands a one-character standard format (`ExpandPredefinedFormat`).
fn expand_standard(format: char, st: &mut State) -> Result<&'static str, Failure> {
    match format {
        'r' | 'R' => st.rfc1123 = st.capture_offset,
        'u' => st.utc_sort = st.capture_offset,
        'U' => {
            st.flags.time_zone_used = true;
            st.flags.time_zone_utc = true;
            st.offset = 0;
        }
        _ => {}
    }
    standard_pattern(format).ok_or_else(|| Failure::BadFormatSpecifier(format.to_string()))
}

/// `ToFourDigitYear` with the Gregorian `TwoDigitYearMax` of 2049.
fn four_digit_year(year: i32) -> i32 {
    const MAX: i32 = 2049;
    year + (MAX / 100 - i32::from(year > MAX % 100)) * 100
}

/// `DoStrictParse` for one format.
pub(crate) fn parse_exact(
    s: &str,
    format: &str,
    styles: DateTimeStyles,
    capture_offset: bool,
) -> Result<Parsed, Failure> {
    if s.is_empty() {
        return Err(Failure::BadDateTime);
    }
    if format.is_empty() {
        return Err(Failure::BadFormatSpecifier(String::new()));
    }
    let mut st = new_state(styles, capture_offset);
    let mut chars = format.chars();
    let pattern = match (chars.next(), chars.next()) {
        (Some('U'), None) if capture_offset => return Err(Failure::BadFormatSpecifier(format.to_owned())),
        (Some(c), None) => expand_standard(c, &mut st)?,
        _ => format,
    };
    if matches!(format, "o" | "O") {
        if let Some(parsed) = parse_iso(s.as_bytes(), true, st, styles) {
            return Ok(parsed);
        }
        st = new_state(styles, capture_offset);
    }
    with_chars(s, |input| with_chars(pattern, |pattern| parse_chars(input, pattern, st, styles)))
}

/// Runs `f` on the characters of `s`, on the stack when `s` is short (every
/// realistic date string and pattern is).
fn with_chars<R>(s: &str, f: impl FnOnce(&[char]) -> R) -> R {
    const INLINE: usize = 64;
    if s.len() <= INLINE {
        let mut buf = ['\0'; INLINE];
        let mut n = 0;
        for c in s.chars() {
            buf[n] = c;
            n += 1;
        }
        f(&buf[..n])
    } else {
        f(&s.chars().collect::<Vec<_>>())
    }
}

fn new_state(styles: DateTimeStyles, capture_offset: bool) -> State {
    State {
        year: -1,
        month: -1,
        day: -1,
        hour: -1,
        minute: -1,
        second: -1,
        fraction: -1,
        day_of_week: -1,
        time_mark: TimeMark::NotSet,
        use_hour12: false,
        use_two_digit_year: false,
        allow_inner_white: styles.has_flag(DateTimeStyles::ALLOW_INNER_WHITE),
        allow_trailing_white: styles.has_flag(DateTimeStyles::ALLOW_TRAILING_WHITE),
        offset: 0,
        flags: ParseFlags::default(),
        capture_offset,
        rfc1123: false,
        utc_sort: false,
        general: false,
    }
}

/// The body of `DoStrictParse`, on the input and an expanded pattern.
fn parse_chars(input: &[char], pattern: &[char], mut st: State, styles: DateTimeStyles) -> Result<Parsed, Failure> {
    let mut fmt = Cursor::new(pattern);
    let mut str = Cursor::new(input);
    if st.allow_trailing_white {
        fmt.trim_tail();
        fmt.remove_trailing_in_quote_spaces();
        str.trim_tail();
    }
    if styles.has_flag(DateTimeStyles::ALLOW_LEADING_WHITE) {
        fmt.skip_white_spaces();
        fmt.remove_leading_in_quote_spaces();
        str.skip_white_spaces();
    }
    while fmt.get_next() {
        if st.allow_inner_white {
            str.skip_white_spaces();
        }
        parse_by_format(&mut str, &mut fmt, &mut st)?;
    }
    if str.index < str.len() - 1 {
        return Err(Failure::BadDateTime);
    }
    finish(st, styles)
}

/// The checks and adjustments `DoStrictParse` makes once the pattern has
/// matched the whole input.
fn finish(mut st: State, styles: DateTimeStyles) -> Result<Parsed, Failure> {
    if st.use_two_digit_year {
        if st.year >= 100 {
            return Err(Failure::BadDateTime);
        }
        st.year = four_digit_year(st.year);
    }
    if st.use_hour12 {
        if st.time_mark == TimeMark::NotSet {
            st.time_mark = TimeMark::Am;
        }
        if st.hour > 12 {
            return Err(Failure::BadDateTime);
        }
        if st.time_mark == TimeMark::Am {
            if st.hour == 12 {
                st.hour = 0;
            }
        } else if st.hour != 12 {
            st.hour += 12;
        }
    } else if (st.time_mark == TimeMark::Am && st.hour >= 12) || (st.time_mark == TimeMark::Pm && st.hour < 12) {
        return Err(Failure::BadDateTime);
    }
    let time_only = st.year == -1 && st.month == -1 && st.day == -1;
    check_default_date_time(&mut st, styles)?;
    // .NET 11: per ISO 8601, 24:00:00 is the end of the day (the next day's
    // midnight), but only with zero minutes, seconds and fraction.
    let mut end_of_day = false;
    if st.hour == 24 {
        if st.minute != 0 || st.second != 0 || st.fraction > 0 {
            return Err(Failure::BadDateTime);
        }
        st.hour = 0;
        end_of_day = true;
    }
    let mut date =
        DateTime::new_hms(st.year, st.month as u32, st.day as u32, st.hour as u32, st.minute as u32, st.second as u32)
            .map_err(|_| Failure::BadCalendar)?;
    if st.fraction > 0 {
        date = date.add_ticks(st.fraction).map_err(|_| Failure::BadDateTime)?;
    }
    if end_of_day {
        date = date.add_ticks(TimeSpan::TICKS_PER_DAY).map_err(|_| Failure::BadDateTime)?;
    }
    if st.day_of_week != -1 && st.day_of_week != date.day_of_week() as i32 {
        return Err(Failure::BadDayOfWeek);
    }
    let (date, offset) = determine_time_zone_adjustments(date, &st, styles, time_only)?;
    Ok(Parsed { date, offset, flags: st.flags })
}

/// `TryParseExactMultiple`: the first format that matches wins.
pub(crate) fn parse_exact_multiple(
    s: &str,
    formats: &[&str],
    styles: DateTimeStyles,
    capture_offset: bool,
) -> Result<Parsed, Failure> {
    if s.is_empty() {
        return Err(Failure::BadDateTime);
    }
    if formats.is_empty() {
        return Err(Failure::NoFormatSpecifier);
    }
    for format in formats {
        if format.is_empty() {
            return Err(Failure::BadFormatSpecifier(String::new()));
        }
        if let Ok(parsed) = parse_exact(s, format, styles, capture_offset) {
            return Ok(parsed);
        }
    }
    Err(Failure::BadDateTime)
}

/// `GetDateTimeNow`, as in .NET 11: `AssumeUniversal` reads the UTC clock
/// for `DateTime` too.
fn now_for(st: &State, styles: DateTimeStyles) -> DateTime {
    if st.capture_offset && st.flags.time_zone_used {
        let ticks = (DateTime::utc_now().ticks() + st.offset).clamp(0, MAX_TICKS);
        return DateTime::from_raw(ticks, DateTimeKind::Unspecified);
    }
    if styles.has_flag(DateTimeStyles::ASSUME_UNIVERSAL) { DateTime::utc_now() } else { DateTime::now() }
}

/// `CheckDefaultDateTime`: fills in missing date parts.
fn check_default_date_time(st: &mut State, styles: DateTimeStyles) -> Result<(), Failure> {
    if st.capture_offset && (st.month != -1 || st.day != -1) && st.year == -1 && st.flags.time_zone_used {
        return Err(Failure::MissingIncompleteDate);
    }
    if st.year == -1 || st.month == -1 || st.day == -1 {
        // Only read the clock when a field actually defaults to today.
        if st.month == -1 && st.day == -1 {
            if st.year == -1 {
                if styles.has_flag(DateTimeStyles::NO_CURRENT_DATE_DEFAULT) {
                    (st.year, st.month, st.day) = (1, 1, 1);
                } else {
                    let now = now_for(st, styles);
                    (st.year, st.month, st.day) = (now.year(), now.month() as i32, now.day() as i32);
                }
            } else {
                (st.month, st.day) = (1, 1);
            }
        } else {
            if st.year == -1 {
                st.year = now_for(st, styles).year();
            }
            if st.month == -1 {
                st.month = 1;
            }
            if st.day == -1 {
                st.day = 1;
            }
        }
    }
    for v in [&mut st.hour, &mut st.minute, &mut st.second] {
        if *v == -1 {
            *v = 0;
        }
    }
    Ok(())
}

/// `DetermineTimeZoneAdjustments`: the parsed value's kind (and UTC or local
/// conversion), or for `DateTimeOffset` its offset.
fn determine_time_zone_adjustments(
    date: DateTime,
    st: &State,
    styles: DateTimeStyles,
    time_only: bool,
) -> Result<(DateTime, i64), Failure> {
    if st.capture_offset {
        return date_time_offset_post_processing(date, st, styles);
    }
    let mut offset = st.offset;
    if offset.abs() > MAX_OFFSET {
        return Err(Failure::OffsetOutOfRange);
    }
    if !st.flags.time_zone_used {
        if styles.has_flag(DateTimeStyles::ASSUME_LOCAL) {
            if styles.has_flag(DateTimeStyles::ADJUST_TO_UNIVERSAL) {
                offset = TimeZoneInfo::local_utc_offset(date).ticks();
            } else {
                return Ok((date.specify_kind(DateTimeKind::Local), 0));
            }
        } else if styles.has_flag(DateTimeStyles::ASSUME_UNIVERSAL) {
            if styles.has_flag(DateTimeStyles::ADJUST_TO_UNIVERSAL) {
                return Ok((date.specify_kind(DateTimeKind::Utc), 0));
            }
            offset = 0;
        } else {
            return Ok((date, 0));
        }
    }
    if styles.has_flag(DateTimeStyles::ROUNDTRIP_KIND) && st.flags.time_zone_utc {
        return Ok((date.specify_kind(DateTimeKind::Utc), 0));
    }
    if styles.has_flag(DateTimeStyles::ADJUST_TO_UNIVERSAL) {
        return adjust_to_universal(date, offset).map(|d| (d, 0));
    }
    adjust_to_local(date, offset, time_only).map(|d| (d, 0))
}

/// `AdjustTimeZoneToUniversal`.
fn adjust_to_universal(date: DateTime, offset: i64) -> Result<DateTime, Failure> {
    let mut ticks = date.ticks() - offset;
    if ticks < 0 {
        ticks += TimeSpan::TICKS_PER_DAY;
    }
    if !(0..=MAX_TICKS).contains(&ticks) {
        return Err(Failure::DateOutOfRange);
    }
    Ok(DateTime::from_raw(ticks, DateTimeKind::Utc))
}

/// `AdjustTimeZoneToLocal`.
fn adjust_to_local(date: DateTime, offset: i64, time_only: bool) -> Result<DateTime, Failure> {
    let mut ticks = date.ticks();
    let mut ambiguous_dst = false;
    if ticks < TimeSpan::TICKS_PER_DAY {
        ticks -= offset;
        ticks += TimeZoneInfo::local_utc_offset(if time_only { DateTime::now() } else { date }).ticks();
        if ticks < 0 {
            ticks += TimeSpan::TICKS_PER_DAY;
        }
    } else {
        ticks -= offset;
        if (0..=MAX_TICKS).contains(&ticks) {
            let (local, ambiguous) = TimeZoneInfo::utc_to_local_ticks(ticks);
            ticks = local;
            ambiguous_dst = ambiguous;
        } else {
            ticks += TimeZoneInfo::local_utc_offset(date).ticks();
        }
    }
    if !(0..=MAX_TICKS).contains(&ticks) {
        return Err(Failure::DateOutOfRange);
    }
    Ok(DateTime::local_with_ambiguity(ticks, ambiguous_dst))
}

/// `DateTimeOffsetTimeZonePostProcessing`.
fn date_time_offset_post_processing(
    date: DateTime,
    st: &State,
    styles: DateTimeStyles,
) -> Result<(DateTime, i64), Failure> {
    let offset = if st.flags.time_zone_used {
        st.offset
    } else if styles.has_flag(DateTimeStyles::ASSUME_UNIVERSAL) {
        0
    } else {
        TimeZoneInfo::local_utc_offset(date).ticks()
    };
    let utc = date.ticks() - offset;
    if !(0..=MAX_TICKS).contains(&utc) {
        return Err(Failure::UtcOutOfRange);
    }
    if offset.abs() > MAX_OFFSET {
        return Err(Failure::OffsetOutOfRange);
    }
    if styles.has_flag(DateTimeStyles::ADJUST_TO_UNIVERSAL) {
        if !st.flags.time_zone_used && !styles.has_flag(DateTimeStyles::ASSUME_UNIVERSAL) {
            return adjust_to_universal(date, offset).map(|d| (d, 0));
        }
        return Ok((DateTime::from_raw(utc, DateTimeKind::Utc), 0));
    }
    Ok((date, offset))
}

/// What a general `Parse` must produce.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Want {
    /// A date, a time or both (`DateTime`, `DateTimeOffset`).
    Any,
    /// A date without a time or offset (`DateOnly`).
    Date,
    /// A time without a date or offset (`TimeOnly`).
    Time,
}

const DATE: u8 = 1;
const TIME: u8 = 2;

/// The patterns `Parse` accepts, in order: ISO 8601 first, then every
/// standard pattern of the invariant culture and its common variants.
const GENERAL_PATTERNS: &[(&str, u8)] = &[
    ("yyyy'-'MM'-'dd'T'HH':'mm':'ss.FFFFFFFK", DATE | TIME),
    ("yyyy'-'MM'-'dd'T'HH':'mm':'ss.FFFFFFFzz", DATE | TIME),
    ("yyyy'-'MM'-'dd'T'HH':'mmK", DATE | TIME),
    ("yyyy'-'MM'-'dd'T'HH':'mmzz", DATE | TIME),
    ("yyyy'-'MM'-'dd HH':'mm':'ss.FFFFFFFK", DATE | TIME),
    ("yyyy'-'MM'-'dd HH':'mm':'ss.FFFFFFFzz", DATE | TIME),
    ("yyyy'-'MM'-'dd HH':'mmK", DATE | TIME),
    ("yyyy'-'MM'-'dd HH':'mmzz", DATE | TIME),
    ("yyyy'-'MM'-'dd", DATE),
    ("yyyy'-'MM'-'ddK", DATE | TIME),
    ("yyyy'/'M'/'d H':'mm':'ss.FFFFFFF", DATE | TIME),
    ("yyyy'/'M'/'d", DATE),
    ("M'/'d'/'yyyy H':'mm':'ss.FFFFFFF", DATE | TIME),
    ("M'/'d'/'yyyy H':'mm", DATE | TIME),
    ("M'/'d'/'yyyy h':'mm':'ss tt", DATE | TIME),
    ("M'/'d'/'yyyy h':'mm tt", DATE | TIME),
    ("M'/'d'/'yyyy", DATE),
    ("dddd, dd MMMM yyyy HH':'mm':'ss", DATE | TIME),
    ("dddd, dd MMMM yyyy HH':'mm", DATE | TIME),
    ("dddd, dd MMMM yyyy", DATE),
    ("ddd, dd MMM yyyy HH':'mm':'ss 'GMT'", DATE | TIME),
    ("ddd, d MMM yyyy HH':'mm':'ss zzz", DATE | TIME),
    ("ddd, dd MMM yyyy", DATE),
    ("yyyy'-'MM'-'dd HH':'mm':'ss'Z'", DATE | TIME),
    ("MMMM d, yyyy h':'mm tt", DATE | TIME),
    ("MMMM d, yyyy", DATE),
    ("MMM d, yyyy", DATE),
    ("d MMMM yyyy H':'mm", DATE | TIME),
    ("d MMMM yyyy", DATE),
    ("d MMM yyyy", DATE),
    ("yyyy MMMM", DATE),
    ("MMMM yyyy", DATE),
    ("MMMM dd", DATE),
    ("H':'mm':'ss.FFFFFFF", TIME),
    ("H':'mm", TIME),
    ("h':'mm':'ss tt", TIME),
    ("h':'mm tt", TIME),
    ("h tt", TIME),
];

/// The fast path for ISO 8601 text, the most common input by far:
/// `yyyy-MM-dd`, optionally followed by `THH:mm`, `:ss`, `.F` (one to seven
/// digits) and `Z` or `±HH:mm`. With `roundtrip`, only the `o` format's exact
/// shape (seven fraction digits) is accepted.
///
/// It fills the same state the general patterns would and shares their final
/// checks, so a success here is exactly what the patterns produce. Anything
/// else, including every failure, returns `None` and takes the full path,
/// which reports the precise error.
fn parse_iso(b: &[u8], roundtrip: bool, mut st: State, styles: DateTimeStyles) -> Option<Parsed> {
    fn digits(b: &[u8], at: usize, n: usize) -> Option<i32> {
        let mut value = 0;
        for &c in b.get(at..at + n)? {
            if !c.is_ascii_digit() {
                return None;
            }
            value = value * 10 + i32::from(c - b'0');
        }
        Some(value)
    }
    let sep = |at: usize, c: u8| b.get(at) == Some(&c);
    if !(sep(4, b'-') && sep(7, b'-')) {
        return None;
    }
    st.year = digits(b, 0, 4)?;
    st.month = digits(b, 5, 2)?;
    st.day = digits(b, 8, 2)?;
    let mut i = 10;
    if i == b.len() && !roundtrip {
        return finish(st, styles).ok();
    }
    if !(sep(10, b'T') && sep(13, b':')) {
        return None;
    }
    st.hour = digits(b, 11, 2)?;
    st.minute = digits(b, 14, 2)?;
    i = 16;
    if sep(16, b':') {
        st.second = digits(b, 17, 2)?;
        i = 19;
        if sep(19, b'.') {
            let start = 20;
            let mut end = start;
            let mut ticks = 0i64;
            while end < b.len() && b[end].is_ascii_digit() && end - start < 7 {
                ticks = ticks * 10 + i64::from(b[end] - b'0');
                end += 1;
            }
            let count = end - start;
            if count == 0 || (roundtrip && count != 7) {
                return None;
            }
            st.fraction = ticks * 10i64.pow(7 - count as u32);
            i = end;
        } else if roundtrip {
            return None;
        }
    } else if roundtrip {
        return None;
    }
    match b.get(i) {
        None => {}
        Some(b'Z') if i + 1 == b.len() => {
            st.flags.time_zone_used = true;
            st.flags.time_zone_utc = true;
            st.offset = 0;
        }
        Some(b'z') if i + 1 == b.len() && !roundtrip => {
            st.flags.time_zone_used = true;
            st.flags.time_zone_utc = true;
            st.offset = 0;
        }
        Some(&sign @ (b'+' | b'-')) if i + 6 == b.len() && b[i + 3] == b':' => {
            let hours = i64::from(digits(b, i + 1, 2)?);
            let minutes = i64::from(digits(b, i + 4, 2)?);
            if minutes >= 60 {
                return None;
            }
            let ticks = hours * TimeSpan::TICKS_PER_HOUR + minutes * TimeSpan::TICKS_PER_MINUTE;
            st.offset = if sign == b'+' { ticks } else { -ticks };
            st.flags.time_zone_used = true;
        }
        Some(_) => return None,
    }
    finish(st, styles).ok()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Lead {
    Digit,
    Other,
}

struct GeneralPattern {
    chars: Vec<char>,
    parts: u8,
    lead: Lead,
}

static GENERAL: LazyLock<Vec<GeneralPattern>> = LazyLock::new(|| {
    GENERAL_PATTERNS
        .iter()
        .map(|&(pattern, parts)| {
            let chars: Vec<char> = pattern.chars().collect();
            let first = chars[0];
            let run = chars.iter().take_while(|&&c| c == first).count();
            // `d`/`dd`, `M`/`MM`, `y…`, `H…`, `h…` are numbers; `ddd`+ and
            // `MMM`+ are names.
            let lead = match first {
                'y' | 'H' | 'h' => Lead::Digit,
                'd' | 'M' if run <= 2 => Lead::Digit,
                _ => Lead::Other,
            };
            GeneralPattern { chars, parts, lead }
        })
        .collect()
});

/// `Parse` in the invariant culture: ISO 8601 and the invariant culture's
/// standard patterns, with white space allowed anywhere. (.NET's free-form
/// lexer accepts more shapes; every string rustnet formats is accepted.)
pub(crate) fn parse_general(
    s: &str,
    styles: DateTimeStyles,
    capture_offset: bool,
    want: Want,
) -> Result<Parsed, Failure> {
    if s.trim().is_empty() {
        return Err(Failure::BadDateTime);
    }
    let styles = styles | DateTimeStyles::ALLOW_WHITE_SPACES;
    if want != Want::Time {
        if let Some(parsed) = parse_iso(s.as_bytes(), false, new_state(styles, capture_offset), styles)
            .filter(|_| want == Want::Any || !s.contains('T'))
        {
            return Ok(parsed);
        }
    }
    with_chars(s, |input| parse_patterns(input, styles, capture_offset, want))
}

/// The pattern loop of [`parse_general`].
fn parse_patterns(input: &[char], styles: DateTimeStyles, capture_offset: bool, want: Want) -> Result<Parsed, Failure> {
    let first = input.iter().copied().find(|c| !c.is_whitespace()).unwrap_or('\0');
    let starts = if first.is_ascii_digit() { Lead::Digit } else { Lead::Other };
    let mut first_error = None;
    for pattern in GENERAL.iter() {
        let fits = match want {
            Want::Any => true,
            Want::Date => pattern.parts == DATE,
            Want::Time => pattern.parts == TIME,
        };
        // A pattern that opens with a number can't match text that opens
        // with a letter, and the other way round.
        if !fits || pattern.lead != starts {
            continue;
        }
        let mut st = new_state(styles, capture_offset);
        st.general = true;
        match parse_chars(input, &pattern.chars, st, styles) {
            Ok(parsed) => return Ok(parsed),
            // A pattern that matched the text but failed a range or calendar
            // check reports that reason, as .NET's parser would.
            Err(e) if e != Failure::BadDateTime && first_error.is_none() => first_error = Some(e),
            Err(_) => {}
        }
    }
    Err(first_error.unwrap_or(Failure::BadDateTime))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exact(s: &str, f: &str) -> Result<DateTime, Failure> {
        parse_exact(s, f, DateTimeStyles::NONE, false).map(|p| p.date)
    }

    fn dt(y: i32, m: u32, d: u32, h: u32, mi: u32, s: u32) -> DateTime {
        DateTime::new_hms(y, m, d, h, mi, s).unwrap()
    }

    /// The ISO fast path must agree with the pattern path on every input it
    /// accepts.
    #[test]
    fn iso_fast_path_matches_patterns() {
        let inputs = [
            "2026-03-07",
            "2026-03-07T14:05",
            "2026-03-07T14:05Z",
            "2026-03-07T14:05+05:30",
            "2026-03-07T14:05:09",
            "2026-03-07T14:05:09Z",
            "2026-03-07T14:05:09.1",
            "2026-03-07T14:05:09.042-02:00",
            "2026-03-07T14:05:09.1234567Z",
            "2026-03-07T14:05:09.1234567+14:00",
            "2026-03-07T24:00:00",
            "0001-01-01T00:00:00.0000000-00:30",
            "9999-12-31T23:59:59.9999999+01:00",
            "2026-02-30",
            "2026-03-07T14:05:09.12345678",
            "2026-03-07T14:05:60",
            "2026-03-07T14:05+15:00",
            "2026-03-07T14:05:09.Z",
            "2026-03-07T14:05:09z",
            "2026-03-07T14:05z",
        ];
        let styles = [
            DateTimeStyles::NONE,
            DateTimeStyles::ROUNDTRIP_KIND,
            DateTimeStyles::ADJUST_TO_UNIVERSAL,
            DateTimeStyles::ASSUME_UNIVERSAL,
            DateTimeStyles::ASSUME_LOCAL | DateTimeStyles::ADJUST_TO_UNIVERSAL,
        ];
        let patterns = ["yyyy'-'MM'-'dd'T'HH':'mm':'ss.FFFFFFFK", "yyyy'-'MM'-'dd'T'HH':'mmK", "yyyy'-'MM'-'dd"];
        for input in inputs {
            for capture in [false, true] {
                for style in styles {
                    let style = style | DateTimeStyles::ALLOW_WHITE_SPACES;
                    let chars: Vec<char> = input.chars().collect();
                    let slow = patterns.iter().find_map(|p| {
                        let p: Vec<char> = p.chars().collect();
                        let mut st = new_state(style, capture);
                        st.general = true;
                        parse_chars(&chars, &p, st, style).ok()
                    });
                    let fast = parse_iso(input.as_bytes(), false, new_state(style, capture), style);
                    if let Some(fast) = fast {
                        assert_eq!(Some(fast), slow, "{input} {style} {capture}");
                    }
                    let exact = parse_iso(input.as_bytes(), true, new_state(style, capture), style);
                    let o: Vec<char> = standard_pattern('o').unwrap().chars().collect();
                    let slow_o = parse_chars(&chars, &o, new_state(style, capture), style).ok();
                    if let Some(exact) = exact {
                        assert_eq!(Some(exact), slow_o, "o: {input} {style} {capture}");
                    }
                }
            }
        }
        // The fast path does take the common shapes.
        let none = DateTimeStyles::NONE;
        assert!(parse_iso(b"2026-03-07T14:05:09.1234567Z", true, new_state(none, false), none).is_some());
        assert!(parse_iso(b"2026-03-07T14:05:09.042+02:00", false, new_state(none, true), none).is_some());
        assert!(parse_iso(b"2026-03-07", false, new_state(none, false), none).is_some());
    }

    #[test]
    fn custom_patterns() {
        assert_eq!(exact("2026-03-07", "yyyy-MM-dd").unwrap(), dt(2026, 3, 7, 0, 0, 0));
        assert_eq!(exact("7/3/26 9:05", "d/M/yy H:mm").unwrap(), dt(2026, 3, 7, 9, 5, 0));
        assert_eq!(exact("07 Mar 1999", "dd MMM yyyy").unwrap(), dt(1999, 3, 7, 0, 0, 0));
        assert_eq!(exact("SATURDAY, 07 march 2026", "dddd, dd MMMM yyyy").unwrap(), dt(2026, 3, 7, 0, 0, 0));
        assert_eq!(exact("12:30 AM", "hh:mm tt").unwrap().hour(), 0);
        assert_eq!(exact("12:30 PM", "hh:mm tt").unwrap().hour(), 12);
        assert_eq!(exact("1:30 P", "h:mm t").unwrap().hour(), 13);
        assert_eq!(exact("14:05:09.042", "HH:mm:ss.fff").unwrap().millisecond(), 42);
        assert_eq!(exact("14:05:09", "HH:mm:ss.FFF").unwrap().second(), 9);
        assert_eq!(exact("14:05:09.5", "HH:mm:ss.FFF").unwrap().millisecond(), 500);
        assert_eq!(exact("2026 A.D.", "yyyy g").unwrap().year(), 2026);
        assert_eq!(exact("2026'x", "yyyy\\'x").unwrap().year(), 2026);
        assert_eq!(exact("at 2026", "'at' yyyy").unwrap().year(), 2026);
        // Two-digit years: 00-49 are 20xx, 50-99 are 19xx.
        assert_eq!(exact("49", "yy").unwrap().year(), 2049);
        assert_eq!(exact("50", "yy").unwrap().year(), 1950);
        // Hour 24 is midnight of the next day.
        assert_eq!(exact("2026-03-07 24:00", "yyyy-MM-dd HH:mm").unwrap(), dt(2026, 3, 8, 0, 0, 0));
        // Time only: today's date; with NoCurrentDateDefault: 0001-01-01.
        let t = parse_exact("10:15", "HH:mm", DateTimeStyles::NO_CURRENT_DATE_DEFAULT, false).unwrap();
        assert_eq!(t.date, dt(1, 1, 1, 10, 15, 0));
        assert_eq!(exact("10:15", "HH:mm").unwrap().date(), DateTime::today());
        // Year only.
        assert_eq!(exact("2026", "yyyy").unwrap(), dt(2026, 1, 1, 0, 0, 0));
    }

    #[test]
    fn failures() {
        for (s, f) in [
            ("2026-3-07", "yyyy-MM-dd"),
            ("2026-03-07x", "yyyy-MM-dd"),
            ("2026-02-30", "yyyy-MM-dd"),
            ("09:00 PM", "HH:mm tt"),
            ("1:00", "h:mm:ss"),
            ("14:05:09.04", "HH:mm:ss.fff"),
            ("100", "yy"),
            ("24:01", "HH:mm"),
            ("", "yyyy"),
        ] {
            assert!(exact(s, f).is_err(), "{s} / {f}");
        }
        assert_eq!(exact("2026-02-30", "yyyy-MM-dd").unwrap_err(), Failure::BadCalendar);
        assert_eq!(exact("Fri, 07 Mar 2026", "ddd, dd MMM yyyy").unwrap_err(), Failure::BadDayOfWeek);
        assert_eq!(exact("7 8", "d d").unwrap_err(), Failure::RepeatPattern('d'));
        assert_eq!(exact("x", "'x").unwrap_err(), Failure::BadQuote('\''));
        assert_eq!(exact("x", "").unwrap_err(), Failure::BadFormatSpecifier(String::new()));
        assert_eq!(exact("x", "%").unwrap_err(), Failure::BadFormatSpecifier("%".into()));
        assert_eq!(exact("x", "Q").unwrap_err(), Failure::BadFormatSpecifier("Q".into()));
        assert_eq!(
            parse_exact_multiple("x", &[], DateTimeStyles::NONE, false).unwrap_err(),
            Failure::NoFormatSpecifier
        );
    }

    #[test]
    fn white_space_styles() {
        let s = DateTimeStyles::ALLOW_WHITE_SPACES;
        assert!(exact(" 2026-03-07", "yyyy-MM-dd").is_err());
        assert!(parse_exact("  2026 - 03-07  ", "yyyy-MM-dd", s, false).is_ok());
        assert!(parse_exact(" 2026-03-07", "yyyy-MM-dd", DateTimeStyles::ALLOW_LEADING_WHITE, false).is_ok());
        assert!(parse_exact("2026-03-07 ", "yyyy-MM-dd", DateTimeStyles::ALLOW_TRAILING_WHITE, false).is_ok());
        // Non-breaking spaces match a pattern space.
        assert!(exact("2026\u{00A0}03", "yyyy MM").is_ok());
    }

    /// .NET's general parser reads `GMT` and `Z`/`z` as UTC; exact `r`/`u`
    /// only mark an offset for `DateTimeOffset`.
    #[test]
    fn general_utc_designators() {
        let none = DateTimeStyles::NONE;
        let rt = DateTimeStyles::ROUNDTRIP_KIND;
        for s in ["Sat, 07 Mar 2026 14:05:09 GMT", "2026-03-07 14:05:09Z", "2026-03-07T14:05:09z", "2026-03-07T14:05z"]
        {
            let dto = parse_general(s, none, true, Want::Any).unwrap();
            assert_eq!(dto.offset, 0, "{s}");
            assert!(dto.flags.time_zone_used, "{s}");
            let utc = parse_general(s, rt, false, Want::Any).unwrap();
            assert_eq!(utc.date.kind(), DateTimeKind::Utc, "{s}");
            assert_eq!(utc.date.hour(), 14, "{s}");
            assert_eq!(parse_general(s, none, false, Want::Any).unwrap().date.kind(), DateTimeKind::Local, "{s}");
        }
        // Exact parsing keeps .NET's rules: `K` takes only an uppercase Z, and
        // `r` leaves a DateTime unspecified.
        assert!(parse_exact("2026-03-07T14:05:09z", "o", none, false).is_err());
        let r = parse_exact("Sat, 07 Mar 2026 14:05:09 GMT", "r", none, false).unwrap();
        assert_eq!(r.date.kind(), DateTimeKind::Unspecified);
        assert_eq!(parse_exact("Sat, 07 Mar 2026 14:05:09 GMT", "r", none, true).unwrap().offset, 0);
    }

    #[test]
    fn time_zones() {
        let roundtrip = DateTimeStyles::ROUNDTRIP_KIND;
        let utc = parse_exact("2026-03-07T10:00:00Z", "yyyy-MM-ddTHH:mm:ssK", roundtrip, false).unwrap();
        assert_eq!(utc.date.kind(), DateTimeKind::Utc);
        assert_eq!(utc.date.hour(), 10);
        // Without RoundtripKind an offset converts to local time.
        let local = exact("2026-03-07T10:00:00+02:00", "yyyy-MM-ddTHH:mm:sszzz").unwrap();
        assert_eq!(local.kind(), DateTimeKind::Local);
        assert_eq!(local.to_universal_time(), dt(2026, 3, 7, 8, 0, 0));
        let adjusted = parse_exact(
            "2026-03-07T10:00:00-0530",
            "yyyy-MM-ddTHH:mm:sszzz",
            DateTimeStyles::ADJUST_TO_UNIVERSAL,
            false,
        )
        .unwrap();
        assert_eq!(adjusted.date, dt(2026, 3, 7, 15, 30, 0));
        assert_eq!(adjusted.date.kind(), DateTimeKind::Utc);
        let assumed =
            parse_exact("2026-03-07 10:00", "yyyy-MM-dd HH:mm", DateTimeStyles::ASSUME_UNIVERSAL, false).unwrap();
        assert_eq!(assumed.date.kind(), DateTimeKind::Local);
        assert_eq!(assumed.date.to_universal_time(), dt(2026, 3, 7, 10, 0, 0));
        let assumed = parse_exact(
            "2026-03-07 10:00",
            "yyyy-MM-dd HH:mm",
            DateTimeStyles::ASSUME_UNIVERSAL | DateTimeStyles::ADJUST_TO_UNIVERSAL,
            false,
        )
        .unwrap();
        assert_eq!((assumed.date, assumed.date.kind()), (dt(2026, 3, 7, 10, 0, 0), DateTimeKind::Utc));
        let local = parse_exact("2026-03-07 10:00", "yyyy-MM-dd HH:mm", DateTimeStyles::ASSUME_LOCAL, false).unwrap();
        assert_eq!(local.date.kind(), DateTimeKind::Local);
        // DateTimeOffset capture keeps the offset.
        let dto = parse_exact("2026-03-07T10:00:00+05:45", "yyyy-MM-ddTHH:mm:ssK", DateTimeStyles::NONE, true).unwrap();
        assert_eq!(dto.offset, 5 * TimeSpan::TICKS_PER_HOUR + 45 * TimeSpan::TICKS_PER_MINUTE);
        assert_eq!(dto.date, dt(2026, 3, 7, 10, 0, 0));
        let r = parse_exact("Sat, 07 Mar 2026 10:00:00 GMT", "R", DateTimeStyles::NONE, true).unwrap();
        assert!(r.flags.time_zone_used);
        assert_eq!(r.offset, 0);
        let r = parse_exact("Sat, 07 Mar 2026 10:00:00 GMT", "R", DateTimeStyles::NONE, false).unwrap();
        assert_eq!(r.date.kind(), DateTimeKind::Unspecified);
        // One-digit offset hour and repeated offsets.
        assert!(parse_exact("10 +2:00", "HH K", DateTimeStyles::NONE, true).is_ok());
        assert_eq!(
            parse_exact("+01 +02", "zz zz", DateTimeStyles::NONE, true).unwrap_err(),
            Failure::RepeatPattern('z')
        );
        assert_eq!(
            parse_exact("2026-03-07 +15:00", "yyyy-MM-dd zzz", DateTimeStyles::NONE, false).unwrap_err(),
            Failure::OffsetOutOfRange
        );
        assert_eq!(
            parse_exact("03-07 +01:00", "MM-dd zzz", DateTimeStyles::NONE, true).unwrap_err(),
            Failure::MissingIncompleteDate
        );
        assert_eq!(
            parse_exact("0001-01-01 00:00 +01:00", "yyyy-MM-dd HH:mm zzz", DateTimeStyles::NONE, true).unwrap_err(),
            Failure::UtcOutOfRange
        );
    }

    #[test]
    fn standard_formats_round_trip() {
        let d = DateTime::new_hms_ms(2026, 12, 31, 23, 59, 58, 7).unwrap();
        for f in ["d", "D", "f", "F", "g", "G", "m", "s", "t", "T", "y", "u", "r", "o"] {
            let text = d.to_string_format(f).unwrap();
            let parsed = parse_exact(&text, f, DateTimeStyles::ROUNDTRIP_KIND, false)
                .unwrap_or_else(|e| panic!("{f} {text}: {e:?}"));
            match f {
                "o" => assert_eq!(parsed.date, d),
                "s" | "u" | "r" | "F" | "G" => assert_eq!(parsed.date, d.add_ticks(-70_000).unwrap()),
                // A time alone gets today's date.
                "T" => assert_eq!(parsed.date.time_of_day(), d.add_ticks(-70_000).unwrap().time_of_day()),
                _ => {}
            }
        }
    }

    #[test]
    fn four_digit_years() {
        assert_eq!(four_digit_year(0), 2000);
        assert_eq!(four_digit_year(49), 2049);
        assert_eq!(four_digit_year(50), 1950);
        assert_eq!(four_digit_year(99), 1999);
    }
}
