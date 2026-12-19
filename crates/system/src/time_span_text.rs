//! `TimeSpan` formatting and parsing, ported from .NET 11
//! `System.Globalization.TimeSpanFormat` and `TimeSpanParse` (MIT, see
//! `THIRD-PARTY-NOTICES.md`).
//!
//! rustnet has no cultures, so the "localized" patterns of .NET are those of
//! the invariant culture (`d:hh:mm:ss.FFFFFFF`), with the decimal separator
//! taken from the provider's [`NumberFormatInfo`] when one is passed, as
//! .NET takes it from the culture.

use crate::date_format::{invalid_format, quoted};
use crate::globalization::{IFormatProvider, NumberFormatInfo};
use crate::{Exception, Result, TimeSpan};

const MAX_FRACTION_DIGITS: usize = 7;
const MAX_DAYS: i32 = 10_675_199;
const MAX_HOURS: i32 = 23;
const MAX_MINUTES: i32 = 59;
const MAX_SECONDS: i32 = 59;
const MAX_FRACTION: i32 = 9_999_999;

/// `System.Globalization.TimeSpanStyles`: how
/// [`TimeSpan::parse_exact_styles`] reads a custom format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum TimeSpanStyles {
    /// The parsed value is positive unless the input has a `-` the format
    /// matches.
    #[default]
    None,
    /// With a custom format (which has no sign), the parsed value is
    /// negated.
    AssumeNegative,
}

fn decimal_separator(provider: Option<&dyn IFormatProvider>) -> &str {
    NumberFormatInfo::get_instance(provider).number_decimal_separator()
}

// ---- formatting -----------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum Standard {
    C,
    LongG,
    ShortG,
}

/// `TimeSpanFormat.Format`: appends `value` to `out`, leaving `out`
/// untouched on error.
pub(crate) fn format(
    out: &mut String,
    value: TimeSpan,
    format: &str,
    provider: Option<&dyn IFormatProvider>,
) -> Result<()> {
    let mut chars = format.chars();
    match (chars.next(), chars.next()) {
        (None, _) | (Some('c' | 't' | 'T'), None) => {
            format_standard(out, value, Standard::C, ".");
            Ok(())
        }
        (Some('g'), None) => {
            format_standard(out, value, Standard::ShortG, decimal_separator(provider));
            Ok(())
        }
        (Some('G'), None) => {
            format_standard(out, value, Standard::LongG, decimal_separator(provider));
            Ok(())
        }
        (Some(_), None) => Err(invalid_format()),
        _ => {
            let start = out.len();
            let chars: Vec<char> = format.chars().collect();
            format_custom(out, value, &chars).inspect_err(|_| out.truncate(start))
        }
    }
}

fn push_digits(out: &mut String, value: u64, min_digits: usize) {
    let mut buf = [0u8; 20];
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
    for _ in (buf.len() - i)..min_digits {
        out.push('0');
    }
    // The buffer holds ASCII digits only.
    out.push_str(std::str::from_utf8(&buf[i..]).unwrap_or_default());
}

/// `TryFormatStandard` for `c`, `g` and `G`.
fn format_standard(out: &mut String, value: TimeSpan, format: Standard, decimal_separator: &str) {
    let ticks = value.ticks();
    let abs = ticks.unsigned_abs();
    let total_seconds = abs / TimeSpan::TICKS_PER_SECOND as u64;
    let mut fraction = abs % TimeSpan::TICKS_PER_SECOND as u64;
    let mut fraction_digits = 0;
    match format {
        Standard::C => {
            if fraction != 0 {
                fraction_digits = MAX_FRACTION_DIGITS;
            }
        }
        Standard::LongG => fraction_digits = MAX_FRACTION_DIGITS,
        Standard::ShortG => {
            if fraction != 0 {
                let mut trailing = 0;
                while fraction % 10 == 0 {
                    fraction /= 10;
                    trailing += 1;
                }
                fraction_digits = MAX_FRACTION_DIGITS - trailing;
            }
        }
    }
    let seconds = total_seconds % 60;
    let total_minutes = total_seconds / 60;
    let minutes = total_minutes % 60;
    let total_hours = total_minutes / 60;
    let hours = total_hours % 24;
    let days = total_hours / 24;

    if ticks < 0 {
        out.push('-');
    }
    if days > 0 || format == Standard::LongG {
        push_digits(out, days, 1);
        out.push(if format == Standard::C { '.' } else { ':' });
    }
    push_digits(out, hours, if format == Standard::ShortG { 1 } else { 2 });
    out.push(':');
    push_digits(out, minutes, 2);
    out.push(':');
    push_digits(out, seconds, 2);
    if fraction_digits != 0 {
        out.push_str(if format == Standard::C { "." } else { decimal_separator });
        push_digits(out, fraction, fraction_digits);
    }
}

fn repeat(chars: &[char], i: usize) -> usize {
    chars[i..].iter().take_while(|&&c| c == chars[i]).count()
}

/// `FormatCustomized`.
fn format_custom(out: &mut String, value: TimeSpan, format: &[char]) -> Result<()> {
    // Custom formats print magnitudes; a sign must be a literal (`'-'`).
    let ticks = value.ticks();
    let day = (ticks / TimeSpan::TICKS_PER_DAY).unsigned_abs();
    let time = (ticks % TimeSpan::TICKS_PER_DAY).unsigned_abs();
    let hours = time / TimeSpan::TICKS_PER_HOUR as u64 % 24;
    let minutes = time / TimeSpan::TICKS_PER_MINUTE as u64 % 60;
    let seconds = time / TimeSpan::TICKS_PER_SECOND as u64 % 60;
    let fraction = time % TimeSpan::TICKS_PER_SECOND as u64;

    let mut i = 0;
    while i < format.len() {
        let ch = format[i];
        let token_len = match ch {
            'h' | 'm' | 's' => {
                let len = repeat(format, i);
                if len > 2 {
                    return Err(invalid_format());
                }
                push_digits(
                    out,
                    if ch == 'h' {
                        hours
                    } else if ch == 'm' {
                        minutes
                    } else {
                        seconds
                    },
                    len,
                );
                len
            }
            'f' | 'F' => {
                let len = repeat(format, i);
                if len > MAX_FRACTION_DIGITS {
                    return Err(invalid_format());
                }
                let mut tmp = fraction / 10u64.pow((MAX_FRACTION_DIGITS - len) as u32);
                let mut digits = len;
                if ch == 'F' {
                    while digits > 0 && tmp % 10 == 0 {
                        tmp /= 10;
                        digits -= 1;
                    }
                }
                if digits > 0 {
                    push_digits(out, tmp, digits);
                }
                len
            }
            'd' => {
                let len = repeat(format, i);
                if len > 8 {
                    return Err(invalid_format());
                }
                push_digits(out, day, len);
                len
            }
            '\'' | '"' => quoted(out, format, i)?,
            '%' => match format.get(i + 1) {
                Some(&next) if next != '%' => {
                    format_custom(out, value, &[next])?;
                    2
                }
                _ => return Err(invalid_format()),
            },
            '\\' => match format.get(i + 1) {
                Some(&next) => {
                    out.push(next);
                    2
                }
                None => return Err(invalid_format()),
            },
            _ => return Err(invalid_format()),
        };
        i += token_len;
    }
    Ok(())
}

// ---- parsing --------------------------------------------------------------

/// Why a parse failed; turned into the .NET exception on demand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Failure {
    BadTimeSpan,
    Overflow,
    InvalidString,
    BadQuote(char),
    BadFormatSpecifier(Option<char>),
    NoFormatSpecifier,
}

impl Failure {
    pub(crate) fn into_exception(self, input: &str) -> Exception {
        match self {
            Failure::BadTimeSpan => {
                Exception::format(format!("String '{input}' was not recognized as a valid TimeSpan."))
            }
            Failure::Overflow => Exception::overflow_with_message(format!(
                "The TimeSpan string '{input}' could not be parsed because at least one of the numeric components is out of range or contains too many digits."
            )),
            Failure::InvalidString => invalid_format(),
            Failure::BadQuote(c) => {
                Exception::format(format!("Cannot find a matching quote character for the character '{c}'."))
            }
            Failure::BadFormatSpecifier(c) => Exception::format(format!(
                "Format specifier '{}' was invalid.",
                c.map(String::from).unwrap_or_default()
            )),
            Failure::NoFormatSpecifier => Exception::format("No format specifiers were provided."),
        }
    }
}

type ParseResult<T> = std::result::Result<T, Failure>;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Ttt {
    None,
    End,
    Num,
    Sep,
    NumOverflow,
}

#[derive(Clone, Copy, Debug)]
struct Token<'a> {
    ttt: Ttt,
    num: i32,
    zeroes: i32,
    sep: &'a str,
}

impl Token<'_> {
    const fn num(num: i32) -> Self {
        Token { ttt: Ttt::Num, num, zeroes: 0, sep: "" }
    }

    const fn fraction(num: i32, zeroes: i32) -> Self {
        Token { ttt: Ttt::Num, num, zeroes, sep: "" }
    }

    /// `NormalizeAndValidateFraction`: scales the digits to 7 places,
    /// rounding half up when there are more.
    fn normalize_fraction(&mut self) -> bool {
        if self.num == 0 {
            return true;
        }
        if self.zeroes == 0 && self.num > MAX_FRACTION {
            return false;
        }
        let total = self.num.unsigned_abs().checked_ilog10().map_or(1, |d| d + 1) as i32 + self.zeroes;
        let max = MAX_FRACTION_DIGITS as i32;
        if total == max {
            return true;
        }
        if total < max {
            self.num *= 10i32.pow((max - total) as u32);
            return true;
        }
        if self.zeroes > max {
            self.num = 0;
            return true;
        }
        let power = 10u64.pow((total - max) as u32);
        self.num = ((self.num as u64 + power / 2) / power) as i32;
        true
    }
}

/// `TimeSpanTokenizer.GetNextToken` over the bytes of the input (digits are
/// ASCII, so separators always end on character boundaries).
struct Tokenizer<'a> {
    value: &'a str,
    pos: usize,
}

impl<'a> Tokenizer<'a> {
    fn next_token(&mut self) -> Token<'a> {
        let bytes = self.value.as_bytes();
        let start = self.pos;
        let mut pos = start;
        if pos >= bytes.len() {
            return Token { ttt: Ttt::End, num: 0, zeroes: 0, sep: "" };
        }
        let digit = |b: u8| b.is_ascii_digit().then(|| i32::from(b - b'0'));
        if let Some(mut num) = digit(bytes[pos]) {
            let mut zeroes = 0;
            if num == 0 {
                zeroes = 1;
                loop {
                    pos += 1;
                    match bytes.get(pos).copied().and_then(digit) {
                        None => {
                            self.pos = pos;
                            return Token::fraction(0, zeroes);
                        }
                        Some(0) => zeroes += 1,
                        Some(d) => {
                            num = d;
                            break;
                        }
                    }
                }
            }
            loop {
                pos += 1;
                let Some(d) = bytes.get(pos).copied().and_then(digit) else {
                    break;
                };
                // C# lets `num * 10 + d` wrap and then tests the high bits; a
                // checked step rejects exactly the same inputs without the
                // debug-build overflow panic.
                num = match num.checked_mul(10).and_then(|n| n.checked_add(d)) {
                    Some(n) => n,
                    None => i32::MIN,
                };
                if num & (0xF000_0000u32 as i32) != 0 {
                    self.pos = pos;
                    return Token { ttt: Ttt::NumOverflow, num: 0, zeroes: 0, sep: "" };
                }
            }
            self.pos = pos;
            return Token::fraction(num, zeroes);
        }
        pos += 1;
        while pos < bytes.len() && !bytes[pos].is_ascii_digit() {
            pos += 1;
        }
        self.pos = pos;
        Token { ttt: Ttt::Sep, num: 0, zeroes: 0, sep: &self.value[start..pos] }
    }
}

/// `TimeSpanFormat.FormatLiterals`.
struct Literals<'a> {
    start: &'a str,
    day_hour: &'a str,
    hour_minute: &'a str,
    minute_second: &'a str,
    second_fraction: &'a str,
    end: &'a str,
    app_compat: &'a str,
}

const POSITIVE_INVARIANT: Literals<'static> = Literals {
    start: "",
    day_hour: ".",
    hour_minute: ":",
    minute_second: ":",
    second_fraction: ".",
    end: "",
    app_compat: ":.",
};

const NEGATIVE_INVARIANT: Literals<'static> = Literals { start: "-", ..POSITIVE_INVARIANT };

/// The literals of `d':'h':'mm':'ss'<decimal separator>'FFFFFFF`.
fn localized<'a>(negative: bool, decimal_separator: &'a str, app_compat: &'a str) -> Literals<'a> {
    Literals {
        start: if negative { "-" } else { "" },
        day_hour: ":",
        hour_minute: ":",
        minute_second: ":",
        second_fraction: decimal_separator,
        end: "",
        app_compat,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct StandardStyles {
    invariant: bool,
    localized: bool,
    require_full: bool,
}

const ANY: StandardStyles = StandardStyles { invariant: true, localized: true, require_full: false };

/// `TimeSpanRawInfo`.
struct Raw<'a> {
    last_seen: Ttt,
    token_count: usize,
    sep_count: usize,
    num_count: usize,
    numbers: [Token<'a>; 5],
    literals: [&'a str; 6],
}

impl<'a> Raw<'a> {
    fn new() -> Self {
        Raw {
            last_seen: Ttt::None,
            token_count: 0,
            sep_count: 0,
            num_count: 0,
            numbers: [Token::num(0); 5],
            literals: [""; 6],
        }
    }

    fn process_token(&mut self, tok: Token<'a>) -> ParseResult<()> {
        match tok.ttt {
            Ttt::Num => {
                if self.token_count == 0 {
                    self.add_sep("")?;
                }
                self.add_num(tok)?;
            }
            Ttt::Sep => self.add_sep(tok.sep)?,
            Ttt::NumOverflow => return Err(Failure::Overflow),
            _ => return Err(Failure::BadTimeSpan),
        }
        self.last_seen = tok.ttt;
        Ok(())
    }

    fn add_sep(&mut self, sep: &'a str) -> ParseResult<()> {
        if self.sep_count >= 6 || self.token_count >= 11 {
            return Err(Failure::BadTimeSpan);
        }
        self.literals[self.sep_count] = sep;
        self.sep_count += 1;
        self.token_count += 1;
        Ok(())
    }

    fn add_num(&mut self, num: Token<'a>) -> ParseResult<()> {
        if self.num_count >= 5 || self.token_count >= 11 {
            return Err(Failure::BadTimeSpan);
        }
        self.numbers[self.num_count] = num;
        self.num_count += 1;
        self.token_count += 1;
        Ok(())
    }

    fn lits(&self, sep_count: usize, num_count: usize, expected: &[&str]) -> bool {
        self.sep_count == sep_count
            && self.num_count == num_count
            && expected.iter().zip(self.literals.iter()).all(|(e, l)| e == l)
    }

    fn full_app_compat(&self, p: &Literals<'_>) -> bool {
        self.lits(5, 4, &[p.start, p.day_hour, p.hour_minute, p.app_compat, p.end])
    }
    fn partial_app_compat(&self, p: &Literals<'_>) -> bool {
        self.lits(4, 3, &[p.start, p.hour_minute, p.app_compat, p.end])
    }
    fn full(&self, p: &Literals<'_>) -> bool {
        self.lits(6, 5, &[p.start, p.day_hour, p.hour_minute, p.minute_second, p.second_fraction, p.end])
    }
    fn full_d(&self, p: &Literals<'_>) -> bool {
        self.lits(2, 1, &[p.start, p.end])
    }
    fn full_hm(&self, p: &Literals<'_>) -> bool {
        self.lits(3, 2, &[p.start, p.hour_minute, p.end])
    }
    fn full_dhm(&self, p: &Literals<'_>) -> bool {
        self.lits(4, 3, &[p.start, p.day_hour, p.hour_minute, p.end])
    }
    fn full_hms(&self, p: &Literals<'_>) -> bool {
        self.lits(4, 3, &[p.start, p.hour_minute, p.minute_second, p.end])
    }
    fn full_dhms(&self, p: &Literals<'_>) -> bool {
        self.lits(5, 4, &[p.start, p.day_hour, p.hour_minute, p.minute_second, p.end])
    }
    fn full_hmsf(&self, p: &Literals<'_>) -> bool {
        self.lits(5, 4, &[p.start, p.hour_minute, p.minute_second, p.second_fraction, p.end])
    }

    fn matches(&self, shape: Shape, p: &Literals<'_>) -> bool {
        match shape {
            Shape::D => self.full_d(p),
            Shape::Hm => self.full_hm(p),
            Shape::Full => self.full(p),
            Shape::Hms => self.full_hms(p),
            Shape::Dhm => self.full_dhm(p),
            Shape::PartialAppCompat => self.partial_app_compat(p),
            Shape::Hmsf => self.full_hmsf(p),
            Shape::Dhms => self.full_dhms(p),
            Shape::FullAppCompat => self.full_app_compat(p),
        }
    }
}

/// The `Full*Match` / `*AppCompatMatch` literal patterns.
#[derive(Clone, Copy)]
enum Shape {
    D,
    Hm,
    Full,
    Hms,
    Dhm,
    PartialAppCompat,
    Hmsf,
    Dhms,
    FullAppCompat,
}

/// `TryTimeToTicks`.
fn time_to_ticks(
    positive: bool,
    d: Token<'_>,
    h: Token<'_>,
    m: Token<'_>,
    s: Token<'_>,
    mut f: Token<'_>,
) -> Option<i64> {
    if d.num > MAX_DAYS || h.num > MAX_HOURS || m.num > MAX_MINUTES || s.num > MAX_SECONDS || !f.normalize_fraction() {
        return None;
    }
    let ms = (i64::from(d.num) * 3600 * 24 + i64::from(h.num) * 3600 + i64::from(m.num) * 60 + i64::from(s.num)) * 1000;
    if !(i64::MIN / TimeSpan::TICKS_PER_MILLISECOND..=i64::MAX / TimeSpan::TICKS_PER_MILLISECOND).contains(&ms) {
        return None;
    }
    // `ms` is in range, so the multiply cannot overflow; the fraction may push the
    // sum past `i64::MAX`, which wraps like the C# original (`-…05.4775808` is MinValue).
    let ticks = (ms * TimeSpan::TICKS_PER_MILLISECOND).wrapping_add(i64::from(f.num));
    if positive && ticks < 0 {
        return None;
    }
    Some(ticks)
}

fn finish(positive: bool, ticks: i64) -> ParseResult<TimeSpan> {
    if positive {
        return Ok(TimeSpan::from_ticks(ticks));
    }
    let negated = ticks.wrapping_neg();
    if negated > 0 { Err(Failure::Overflow) } else { Ok(TimeSpan::from_ticks(negated)) }
}

/// `TryParseTimeSpan`: the general `Parse` and the `g`/`G` exact formats.
fn parse_general(input: &str, style: StandardStyles, decimal_separator: &str) -> ParseResult<TimeSpan> {
    let input = input.trim();
    if input.is_empty() {
        return Err(Failure::BadTimeSpan);
    }
    let mut tokenizer = Tokenizer { value: input, pos: 0 };
    let mut raw = Raw::new();
    loop {
        let tok = tokenizer.next_token();
        if tok.ttt == Ttt::End {
            break;
        }
        raw.process_token(tok)?;
    }
    if raw.last_seen == Ttt::Num {
        raw.process_token(Token { ttt: Ttt::Sep, num: 0, zeroes: 0, sep: "" })?;
    }
    let app_compat = format!(":{decimal_separator}");
    let pos_loc = localized(false, decimal_separator, &app_compat);
    let neg_loc = localized(true, decimal_separator, &app_compat);
    // The literal sets to try, in .NET's order.
    let mut sets: Vec<(&Literals<'_>, bool)> = Vec::with_capacity(4);
    if style.invariant {
        sets.push((&POSITIVE_INVARIANT, true));
        sets.push((&NEGATIVE_INVARIANT, false));
    }
    if style.localized {
        sets.push((&pos_loc, true));
        sets.push((&neg_loc, false));
    }
    let n = raw.numbers;
    let zero = Token::num(0);
    match raw.num_count {
        // D, HM and DHMSF: the first literal match decides; numbers out of
        // range are an overflow.
        1 | 2 | 5 => {
            let (sep_count, shape) = match raw.num_count {
                1 => (2, Shape::D),
                2 => (3, Shape::Hm),
                _ => (6, Shape::Full),
            };
            if raw.sep_count != sep_count || (raw.num_count != 5 && style.require_full) {
                return Err(Failure::BadTimeSpan);
            }
            let Some(&(_, positive)) = sets.iter().find(|(lits, _)| raw.matches(shape, lits)) else {
                return Err(Failure::BadTimeSpan);
            };
            let ticks = match raw.num_count {
                1 => time_to_ticks(positive, n[0], zero, zero, zero, zero),
                2 => time_to_ticks(positive, zero, n[0], n[1], zero, zero),
                _ => time_to_ticks(positive, n[0], n[1], n[2], n[3], n[4]),
            };
            finish(positive, ticks.ok_or(Failure::Overflow)?)
        }
        // HM_S_D and HMS_F_D: every literal match is tried until the
        // numbers fit; a match that did not fit makes the failure an overflow.
        3 | 4 => {
            if raw.sep_count != raw.num_count + 1 || style.require_full {
                return Err(Failure::BadTimeSpan);
            }
            // Index 5 means "zero"; otherwise the raw number to use for
            // days, hours, minutes, seconds, fraction.
            let shapes: [(Shape, [usize; 5]); 3] = if raw.num_count == 3 {
                [
                    (Shape::Hms, [5, 0, 1, 2, 5]),
                    (Shape::Dhm, [0, 1, 2, 5, 5]),
                    (Shape::PartialAppCompat, [5, 0, 1, 5, 2]),
                ]
            } else {
                [
                    (Shape::Hmsf, [5, 0, 1, 2, 3]),
                    (Shape::Dhms, [0, 1, 2, 3, 5]),
                    (Shape::FullAppCompat, [0, 1, 2, 5, 3]),
                ]
            };
            let pick = |i: usize| if i == 5 { zero } else { n[i] };
            let mut overflow = false;
            for (lits, positive) in &sets {
                for (shape, map) in &shapes {
                    if raw.matches(*shape, lits) {
                        match time_to_ticks(
                            *positive,
                            pick(map[0]),
                            pick(map[1]),
                            pick(map[2]),
                            pick(map[3]),
                            pick(map[4]),
                        ) {
                            Some(ticks) => return finish(*positive, ticks),
                            None => overflow = true,
                        }
                    }
                }
            }
            Err(if overflow { Failure::Overflow } else { Failure::BadTimeSpan })
        }
        _ => Err(Failure::BadTimeSpan),
    }
}

/// `StringParser`: the strict `c` format, `[ws][-]{ d | [d.]hh:mm[:ss[.ff]] }[ws]`.
fn parse_constant(input: &str) -> ParseResult<TimeSpan> {
    struct P<'a> {
        s: &'a [u8],
        pos: usize,
        ch: u8,
    }
    impl P<'_> {
        fn next(&mut self) {
            if self.pos < self.s.len() {
                self.pos += 1;
            }
            self.ch = self.s.get(self.pos).copied().unwrap_or(0);
        }
        fn next_non_digit(&self) -> u8 {
            self.s[self.pos.min(self.s.len())..].iter().copied().find(|b| !b.is_ascii_digit()).unwrap_or(0)
        }
        fn skip_blanks(&mut self) {
            while self.ch == b' ' || self.ch == b'\t' {
                self.next();
            }
        }
        fn parse_int(&mut self, max: i32) -> ParseResult<i32> {
            let mut i: i32 = 0;
            let start = self.pos;
            while self.ch.is_ascii_digit() {
                if i & (0xF000_0000u32 as i32) != 0 {
                    return Err(Failure::Overflow);
                }
                // C# wraps here and tests `i < 0`; checked arithmetic is equivalent.
                i = i
                    .checked_mul(10)
                    .and_then(|n| n.checked_add(i32::from(self.ch - b'0')))
                    .ok_or(Failure::Overflow)?;
                self.next();
            }
            if start == self.pos {
                return Err(Failure::BadTimeSpan);
            }
            if i > max {
                return Err(Failure::Overflow);
            }
            Ok(i)
        }
        fn parse_time(&mut self) -> ParseResult<i64> {
            let mut time = i64::from(self.parse_int(23)?) * TimeSpan::TICKS_PER_HOUR;
            if self.ch != b':' {
                return Err(Failure::BadTimeSpan);
            }
            self.next();
            time += i64::from(self.parse_int(59)?) * TimeSpan::TICKS_PER_MINUTE;
            if self.ch == b':' {
                self.next();
                if self.ch != b'.' {
                    time += i64::from(self.parse_int(59)?) * TimeSpan::TICKS_PER_SECOND;
                }
                if self.ch == b'.' {
                    self.next();
                    let mut f = TimeSpan::TICKS_PER_SECOND;
                    while f > 1 && self.ch.is_ascii_digit() {
                        f /= 10;
                        time += i64::from(self.ch - b'0') * f;
                        self.next();
                    }
                }
            }
            Ok(time)
        }
    }
    let s = input.as_bytes();
    let mut p = P { s, pos: 0, ch: s.first().copied().unwrap_or(0) };
    p.skip_blanks();
    let negative = p.ch == b'-';
    if negative {
        p.next();
    }
    let mut time = if p.next_non_digit() == b':' {
        p.parse_time()?
    } else {
        let days = p.parse_int((i64::MAX / TimeSpan::TICKS_PER_DAY) as i32)?;
        let mut time = i64::from(days) * TimeSpan::TICKS_PER_DAY;
        if p.ch == b'.' {
            p.next();
            // Unchecked in C#: `-10675199.02:48:05.4775808` wraps to MinValue.
            time = time.wrapping_add(p.parse_time()?);
        }
        time
    };
    if negative {
        time = time.wrapping_neg();
        if time > 0 {
            return Err(Failure::Overflow);
        }
    } else if time < 0 {
        return Err(Failure::Overflow);
    }
    p.skip_blanks();
    if p.pos < s.len() {
        return Err(Failure::BadTimeSpan);
    }
    Ok(TimeSpan::from_ticks(time))
}

/// The per-character tokenizer of `TryParseByFormat` (`NextChar` /
/// `BackOne`, starting before the first character).
struct CharCursor {
    chars: Vec<char>,
    pos: isize,
}

impl CharCursor {
    fn next_char(&mut self) -> char {
        self.pos += 1;
        usize::try_from(self.pos).ok().and_then(|p| self.chars.get(p).copied()).unwrap_or('\0')
    }

    fn back_one(&mut self) {
        if self.pos > 0 {
            self.pos -= 1;
        }
    }

    fn eol(&self) -> bool {
        self.pos >= self.chars.len() as isize - 1
    }

    /// `ParseExactDigits`: `(digits read >= min, leading zeroes, value)`.
    fn digits(&mut self, min: usize, max: usize) -> (bool, i32, i32) {
        let (mut value, mut zeroes, mut len) = (0i32, 0i32, 0usize);
        while len < max {
            let ch = self.next_char();
            if !ch.is_ascii_digit() {
                self.back_one();
                break;
            }
            value = value * 10 + (ch as i32 - '0' as i32);
            if value == 0 {
                zeroes += 1;
            }
            len += 1;
        }
        (len >= min, zeroes, value)
    }
}

/// `TryParseByFormat`: a custom format such as `hh\:mm` or `d'd 'h'h'`.
fn parse_by_format(input: &str, format: &str, styles: TimeSpanStyles) -> ParseResult<TimeSpan> {
    let format: Vec<char> = format.chars().collect();
    let mut cursor = CharCursor { chars: input.chars().collect(), pos: -1 };
    let (mut seen_dd, mut seen_hh, mut seen_mm, mut seen_ss, mut seen_ff) = (false, false, false, false, false);
    let (mut dd, mut hh, mut mm, mut ss, mut ff, mut leading_zeroes) = (0, 0, 0, 0, 0, 0);
    let mut i = 0;
    while i < format.len() {
        let ch = format[i];
        let token_len = match ch {
            'h' | 'm' | 's' => {
                let len = repeat(&format, i);
                let seen = match ch {
                    'h' => &mut seen_hh,
                    'm' => &mut seen_mm,
                    _ => &mut seen_ss,
                };
                if len > 2 || *seen {
                    return Err(Failure::InvalidString);
                }
                let (ok, _, value) = cursor.digits(len, if len == 1 { 2 } else { len });
                if !ok {
                    return Err(Failure::InvalidString);
                }
                *seen = true;
                match ch {
                    'h' => hh = value,
                    'm' => mm = value,
                    _ => ss = value,
                }
                len
            }
            'f' | 'F' => {
                let len = repeat(&format, i);
                if len > MAX_FRACTION_DIGITS || seen_ff {
                    return Err(Failure::InvalidString);
                }
                let (ok, zeroes, value) = cursor.digits(len, len);
                if ch == 'f' && !ok {
                    return Err(Failure::InvalidString);
                }
                (leading_zeroes, ff) = (zeroes, value);
                seen_ff = true;
                len
            }
            'd' => {
                let len = repeat(&format, i);
                if len > 8 || seen_dd {
                    return Err(Failure::InvalidString);
                }
                let (ok, _, value) = cursor.digits(if len < 2 { 1 } else { len }, if len < 2 { 8 } else { len });
                if !ok {
                    return Err(Failure::InvalidString);
                }
                dd = value;
                seen_dd = true;
                len
            }
            '\'' | '"' => {
                let mut literal = String::new();
                let len = quoted(&mut literal, &format, i).map_err(|_| Failure::BadQuote(ch))?;
                if !literal.chars().all(|c| c == cursor.next_char()) {
                    return Err(Failure::InvalidString);
                }
                len
            }
            '%' => match format.get(i + 1) {
                Some(&next) if next != '%' => 1,
                _ => return Err(Failure::InvalidString),
            },
            '\\' => match format.get(i + 1) {
                Some(&next) if cursor.next_char() == next => 2,
                _ => return Err(Failure::InvalidString),
            },
            _ => return Err(Failure::InvalidString),
        };
        i += token_len;
    }
    if !cursor.eol() {
        return Err(Failure::BadTimeSpan);
    }
    let positive = styles != TimeSpanStyles::AssumeNegative;
    let ticks = time_to_ticks(
        positive,
        Token::num(dd),
        Token::num(hh),
        Token::num(mm),
        Token::num(ss),
        Token::fraction(ff, leading_zeroes),
    )
    .ok_or(Failure::Overflow)?;
    finish(positive, ticks)
}

/// `TimeSpanParse.Parse` / `TryParse`.
pub(crate) fn parse(input: &str, provider: Option<&dyn IFormatProvider>) -> ParseResult<TimeSpan> {
    parse_general(input, ANY, decimal_separator(provider))
}

/// `TryParseExactTimeSpan`.
pub(crate) fn parse_exact(
    input: &str,
    format: &str,
    provider: Option<&dyn IFormatProvider>,
    styles: TimeSpanStyles,
) -> ParseResult<TimeSpan> {
    let mut chars = format.chars();
    match (chars.next(), chars.next()) {
        (None, _) => Err(Failure::BadFormatSpecifier(None)),
        (Some('c' | 't' | 'T'), None) => parse_constant(input),
        (Some('g'), None) => parse_general(
            input,
            StandardStyles { invariant: false, localized: true, require_full: false },
            decimal_separator(provider),
        ),
        (Some('G'), None) => parse_general(
            input,
            StandardStyles { invariant: false, localized: true, require_full: true },
            decimal_separator(provider),
        ),
        (Some(c), None) => Err(Failure::BadFormatSpecifier(Some(c))),
        _ => parse_by_format(input, format, styles),
    }
}

/// `TryParseExactMultipleTimeSpan`.
pub(crate) fn parse_exact_multiple(
    input: &str,
    formats: &[&str],
    provider: Option<&dyn IFormatProvider>,
    styles: TimeSpanStyles,
) -> ParseResult<TimeSpan> {
    if input.is_empty() {
        return Err(Failure::BadTimeSpan);
    }
    if formats.is_empty() {
        return Err(Failure::NoFormatSpecifier);
    }
    for format in formats {
        if format.is_empty() {
            return Err(Failure::BadFormatSpecifier(None));
        }
        if let Ok(value) = parse_exact(input, format, provider, styles) {
            return Ok(value);
        }
    }
    Err(Failure::BadTimeSpan)
}

#[cfg(test)]
mod tests {
    use crate::globalization::TimeSpanStyles;
    use crate::{ExceptionKind, IFormattable, TimeSpan};

    fn sample() -> TimeSpan {
        TimeSpan::from_dhms_ms(1, 2, 3, 4, 5)
    }

    fn fmt(t: TimeSpan, f: &str) -> String {
        t.to_string_format(f).unwrap()
    }

    #[test]
    fn standard_formats() {
        let t = sample();
        assert_eq!(fmt(t, ""), "1.02:03:04.0050000");
        assert_eq!(fmt(t, "c"), "1.02:03:04.0050000");
        assert_eq!(fmt(t, "t"), "1.02:03:04.0050000");
        assert_eq!(fmt(t, "T"), "1.02:03:04.0050000");
        assert_eq!(fmt(t, "g"), "1:2:03:04.005");
        assert_eq!(fmt(t, "G"), "1:02:03:04.0050000");
        assert_eq!(fmt(TimeSpan::ZERO, "c"), "00:00:00");
        assert_eq!(fmt(TimeSpan::ZERO, "g"), "0:00:00");
        assert_eq!(fmt(TimeSpan::ZERO, "G"), "0:00:00:00.0000000");
        assert_eq!(fmt(TimeSpan::from_hms(-1, -30, 0), "c"), "-01:30:00");
        assert_eq!(fmt(TimeSpan::from_hms(-1, -30, 0), "g"), "-1:30:00");
        assert_eq!(fmt(TimeSpan::from_hms(-1, -30, 0), "G"), "-0:01:30:00.0000000");
        assert_eq!(fmt(TimeSpan::MAX_VALUE, "c"), "10675199.02:48:05.4775807");
        assert_eq!(fmt(TimeSpan::MIN_VALUE, "c"), "-10675199.02:48:05.4775808");
        assert_eq!(fmt(TimeSpan::MAX_VALUE, "g"), "10675199:2:48:05.4775807");
        assert_eq!(fmt(TimeSpan::from_ticks(1), "g"), "0:00:00.0000001");
        assert_eq!(sample().to_string(), "1.02:03:04.0050000");
        let err = sample().to_string_format("x").unwrap_err();
        assert_eq!(err.kind(), &ExceptionKind::FormatException);
    }

    #[test]
    fn standard_g_uses_provider_decimal_separator() {
        use crate::globalization::NumberFormatInfo;
        let mut nfi = NumberFormatInfo::new();
        nfi.set_number_decimal_separator(",").unwrap();
        assert_eq!(sample().to_string_format_provider("g", Some(&nfi)).unwrap(), "1:2:03:04,005");
        assert_eq!(sample().to_string_format_provider("c", Some(&nfi)).unwrap(), "1.02:03:04.0050000");
        assert_eq!(TimeSpan::parse_with_provider("1:2:03:04,005", Some(&nfi)).unwrap(), sample());
    }

    #[test]
    fn custom_formats() {
        let t = sample();
        assert_eq!(fmt(t, r"hh\:mm\:ss"), "02:03:04");
        assert_eq!(fmt(t, r"d\.hh"), "1.02");
        assert_eq!(fmt(t, "%d"), "1");
        assert_eq!(fmt(t, "%h"), "2");
        assert_eq!(fmt(t, "fff"), "005");
        assert_eq!(fmt(t, "FFF"), "005");
        assert_eq!(fmt(t, "FF"), "");
        assert_eq!(fmt(t, "fffffff"), "0050000");
        assert_eq!(fmt(t, "FFFFFFF"), "005");
        assert_eq!(fmt(t, "dddddddd"), "00000001");
        assert_eq!(fmt(t, "'Day 'd"), "Day 1");
        assert_eq!(fmt(t, "\"h\"h"), "h2");
        // Custom formats never print the sign.
        assert_eq!(fmt(TimeSpan::from_hms(-1, 0, 0), "hh"), "01");
        for bad in ["hhh", "mmm", "sss", "ffffffff", "FFFFFFFF", "ddddddddd", "'abc", "\\", "%", "x", "h:mm", "%%"] {
            let mut out = String::from("keep");
            let err = t.format_to(&mut out, bad, None).unwrap_err();
            assert_eq!(err.kind(), &ExceptionKind::FormatException, "{bad}");
            assert_eq!(out, "keep", "{bad} must leave the buffer untouched");
        }
    }

    #[test]
    fn general_parse() {
        let p = |s: &str| TimeSpan::parse(s).unwrap();
        assert_eq!(p(" 1.02:03:04.5 "), TimeSpan::from_dhms_ms(1, 2, 3, 4, 500));
        assert_eq!(p("1:2:03:04.005"), sample());
        assert_eq!(p("-0:0:0.1"), TimeSpan::from_ticks(-1_000_000));
        assert_eq!(p("1:2:.5"), TimeSpan::from_dhms_ms(0, 1, 2, 0, 500));
        assert_eq!(p("24:00:00"), TimeSpan::from_dhms(24, 0, 0, 0));
        assert_eq!(p("10675199.02:48:05.4775807"), TimeSpan::MAX_VALUE);
        assert_eq!(p("-10675199.02:48:05.4775808"), TimeSpan::MIN_VALUE);
        assert_eq!(p("0:00:00.0000001"), TimeSpan::from_ticks(1));
        assert_eq!(p("00:00:00.00000010"), TimeSpan::from_ticks(1));

        let overflow = TimeSpan::parse("10675199.02:48:05.4775808").unwrap_err();
        assert_eq!(overflow.kind(), &ExceptionKind::OverflowException);
        assert!(overflow.message().contains("'10675199.02:48:05.4775808'"));
        for s in ["1:60", "99999999999", "10675200", "0:0:0.12345678"] {
            assert_eq!(TimeSpan::parse(s).unwrap_err().kind(), &ExceptionKind::OverflowException, "{s}");
        }
        for s in ["", "   ", "abc", "1:2:3:4:5", "1::2", "1.2.3", "--1", "1:2 x"] {
            let err = TimeSpan::parse(s).unwrap_err();
            assert_eq!(err.kind(), &ExceptionKind::FormatException, "{s}");
        }
        assert_eq!(
            TimeSpan::parse("abc").unwrap_err().message(),
            "String 'abc' was not recognized as a valid TimeSpan."
        );
        assert_eq!(TimeSpan::try_parse("nope"), None);
        // Digit runs past i32 must report overflow, never panic on the multiply.
        for s in ["2500000000", "1:2147483650", "0:0:0.99999999999", "99999999999999999999"] {
            assert_eq!(TimeSpan::parse(s).unwrap_err().kind(), &ExceptionKind::OverflowException, "{s}");
            for f in ["c", "g", "G"] {
                assert!(TimeSpan::try_parse_exact(s, f).is_none(), "{f} {s}");
            }
        }
        assert!(TimeSpan::try_parse_exact("1:2500000000", "c").is_none());
    }

    #[test]
    fn parse_exact_standard() {
        assert_eq!(TimeSpan::parse_exact("1.02:03:04.0050000", "c").unwrap(), sample());
        assert_eq!(TimeSpan::parse_exact("-01:30:00", "c").unwrap(), TimeSpan::from_hms(-1, -30, 0));
        assert_eq!(TimeSpan::parse_exact("1:2:03:04.005", "g").unwrap(), sample());
        assert_eq!(TimeSpan::parse_exact("1:02:03:04.0050000", "G").unwrap(), sample());
        assert_eq!(
            TimeSpan::parse_exact("10675199.02:48:05.4775808", "c").unwrap_err().kind(),
            &ExceptionKind::OverflowException
        );
        assert_eq!(TimeSpan::parse_exact("-10675199.02:48:05.4775808", "c").unwrap(), TimeSpan::MIN_VALUE);
        // G needs every component.
        assert!(TimeSpan::parse_exact("02:03:04", "G").is_err());
        assert!(TimeSpan::parse_exact("02:03:04", "g").is_ok());
        let err = TimeSpan::parse_exact("1", "x").unwrap_err();
        assert_eq!(err.message(), "Format specifier 'x' was invalid.");
        assert_eq!(TimeSpan::parse_exact("1", "").unwrap_err().kind(), &ExceptionKind::FormatException);
        // AssumeNegative only affects custom formats.
        assert_eq!(
            TimeSpan::parse_exact_styles("01:00:00", "c", TimeSpanStyles::AssumeNegative).unwrap(),
            TimeSpan::from_hms(1, 0, 0)
        );
    }

    #[test]
    fn parse_exact_custom() {
        assert_eq!(TimeSpan::parse_exact("02:03", r"hh\:mm").unwrap(), TimeSpan::from_hms(2, 3, 0));
        assert!(TimeSpan::parse_exact("2:03", r"hh\:mm").is_err());
        assert_eq!(TimeSpan::parse_exact("2:03", r"h\:mm").unwrap(), TimeSpan::from_hms(2, 3, 0));
        assert_eq!(TimeSpan::parse_exact("1.5", r"d\.f").unwrap(), TimeSpan::from_dhms_ms(1, 0, 0, 0, 500));
        assert_eq!(TimeSpan::parse_exact("005", "fff").unwrap(), TimeSpan::from_dhms_ms(0, 0, 0, 0, 5));
        assert_eq!(TimeSpan::parse_exact("12", "%d").unwrap(), TimeSpan::from_dhms(12, 0, 0, 0));
        assert_eq!(TimeSpan::parse_exact("Day 3", "'Day 'd").unwrap(), TimeSpan::from_dhms(3, 0, 0, 0));
        assert_eq!(
            TimeSpan::parse_exact_styles("01:00", r"hh\:mm", TimeSpanStyles::AssumeNegative).unwrap(),
            TimeSpan::from_hms(-1, 0, 0)
        );
        assert!(TimeSpan::parse_exact("24", "hh").is_err());
        assert!(TimeSpan::parse_exact("02:03 ", r"hh\:mm").is_err());
        assert!(TimeSpan::try_parse_exact("02-03", r"hh\:mm").is_none());
        let err = TimeSpan::parse_exact("abc", "'abc").unwrap_err();
        assert_eq!(err.message(), "Cannot find a matching quote character for the character '''.");
    }

    #[test]
    fn parse_exact_multiple() {
        let formats = [r"hh\:mm", "c"];
        assert_eq!(
            TimeSpan::parse_exact_multiple("1.02:03:04", &formats, TimeSpanStyles::None).unwrap(),
            TimeSpan::from_dhms(1, 2, 3, 4)
        );
        assert_eq!(
            TimeSpan::parse_exact_multiple("02:03", &formats, TimeSpanStyles::None).unwrap(),
            TimeSpan::from_hms(2, 3, 0)
        );
        assert!(TimeSpan::try_parse_exact_multiple("zz", &formats, TimeSpanStyles::None).is_none());
        assert_eq!(
            TimeSpan::parse_exact_multiple("1", &[], TimeSpanStyles::None).unwrap_err().message(),
            "No format specifiers were provided."
        );
    }

    #[test]
    fn round_trips() {
        let values = [
            TimeSpan::ZERO,
            TimeSpan::MAX_VALUE,
            TimeSpan::MIN_VALUE,
            TimeSpan::from_ticks(1),
            TimeSpan::from_ticks(-1),
            sample(),
            TimeSpan::from_hms(-1, -30, 0),
            TimeSpan::from_ticks(1_234_567_890_123),
        ];
        for v in values {
            for f in ["c", "g", "G"] {
                let s = fmt(v, f);
                assert_eq!(TimeSpan::parse_exact(&s, f).unwrap(), v, "{f} {s}");
                assert_eq!(TimeSpan::parse(&s).unwrap(), v, "parse {s}");
            }
        }
        let custom = r"d\.hh\:mm\:ss\.fffffff";
        let v = TimeSpan::from_ticks(1_234_567_890_123);
        assert_eq!(TimeSpan::parse_exact(&fmt(v, custom), custom).unwrap(), v);
    }

    #[test]
    fn random_inputs_never_panic() {
        const ALPHABET: &[u8] = b"0123456789999:::...--  ,'%\\dhmsfFx\"";
        let mut state = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let formats = ["c", "g", "G", r"hh\:mm\:ss", r"d\.hh\:mm\:ss\.fffffff", "FFFFFFF", "%d"];
        for _ in 0..20_000 {
            let len = (next() % 24) as usize;
            let input: String = (0..len).map(|_| ALPHABET[(next() % ALPHABET.len() as u64) as usize] as char).collect();
            let _ = TimeSpan::try_parse(&input);
            for f in formats {
                let _ = TimeSpan::try_parse_exact(&input, f);
            }
            // The input doubles as a custom format.
            let _ = sample().to_string_format(&input);
            let _ = TimeSpan::try_parse_exact("1", &input);
        }
    }
}
