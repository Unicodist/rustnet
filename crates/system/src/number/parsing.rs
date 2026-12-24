//! Number parsing with [`NumberStyles`] (`System.Number.Parsing`), ported
//! from .NET 11 to UTF-8 input.

use super::buffer::{NumberBuffer, NumberBufferKind};
use crate::globalization::{NumberFormatInfo, NumberStyles};

/// `Number.ParsingStatus`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ParsingStatus {
    Failed,
    Overflow,
}

/// `IsWhite`: the whitespace .NET's numeric parser skips (U+0009–U+000D, U+0020).
#[inline]
pub(crate) fn is_white(ch: char) -> bool {
    ch == ' ' || ('\u{9}'..='\u{D}').contains(&ch)
}

#[inline]
fn char_at(s: &str, p: usize) -> char {
    s[p..].chars().next().unwrap_or('\0')
}

#[inline]
fn next_pos(s: &str, p: usize) -> usize {
    p + s[p..].chars().next().map_or(1, char::len_utf8)
}

/// Normalises the no-break spaces some cultures use as separators, which a
/// user cannot easily type, to a plain space.
#[inline]
fn normalize_space(c: char) -> char {
    if matches!(c, '\u{00A0}' | '\u{202F}') { ' ' } else { c }
}

/// `MatchChars`: if `value` occurs at byte offset `p` of `s`, returns the
/// offset just past it.
fn match_chars(s: &str, p: usize, value: &str) -> Option<usize> {
    if value.is_empty() {
        return None;
    }
    let mut input = s[p..].chars();
    let mut pos = p;
    for expected in value.chars() {
        let actual = input.next()?;
        if actual != expected && normalize_space(actual) != normalize_space(expected) {
            return None;
        }
        pos += actual.len_utf8();
    }
    Some(pos)
}

fn match_negative_sign_chars(s: &str, p: usize, info: &NumberFormatInfo) -> Option<usize> {
    match_chars(s, p, &info.negative_sign)
        .or_else(|| (info.allow_hyphen_during_parsing() && s[p..].starts_with('-')).then_some(p + 1))
}

/// `MatchSignChars`: a positive or negative sign at `p`.
fn match_sign_chars(s: &str, p: usize, info: &NumberFormatInfo) -> Option<(usize, bool)> {
    if info.has_invariant_number_signs() {
        return match s.as_bytes().get(p) {
            Some(b'-') => Some((p + 1, true)),
            Some(b'+') => Some((p + 1, false)),
            _ => None,
        };
    }
    let positive = match_chars(s, p, &info.positive_sign);
    if let Some(pos) = positive.filter(|_| info.positive_sign.len() >= info.negative_sign.len()) {
        return Some((pos, false));
    }
    let negative = match_negative_sign_chars(s, p, info);
    match (positive, negative) {
        (None, n) => n.map(|n| (n, true)),
        (Some(pos), None) => Some((pos, false)),
        (Some(pos), Some(neg)) if pos >= neg => Some((pos, false)),
        (Some(_), Some(neg)) => Some((neg, true)),
    }
}

/// Skips the NUL characters .NET tolerates at the end of a number.
fn consume_trailing_nulls(s: &str, mut index: usize) -> usize {
    while s.as_bytes().get(index) == Some(&0) {
        index += 1;
    }
    index
}

/// `TryParseNumber`: parses `s` into `number` per `styles`. Hex and binary
/// styles are handled elsewhere.
pub(crate) fn try_parse_number(
    s: &str,
    styles: NumberStyles,
    number: &mut NumberBuffer<'_>,
    info: &NumberFormatInfo,
) -> bool {
    const STATE_SIGN: u32 = 0x0001;
    const STATE_PARENS: u32 = 0x0002;
    const STATE_DIGITS: u32 = 0x0004;
    const STATE_NON_ZERO: u32 = 0x0008;
    const STATE_DECIMAL: u32 = 0x0010;
    const STATE_CURRENCY: u32 = 0x0020;

    let mut curr_symbol: &str = "";
    let parsing_currency;
    let (dec_sep, group_sep): (&str, &str);
    if styles.any(NumberStyles::ALLOW_CURRENCY_SYMBOL) {
        curr_symbol = &info.currency_symbol;
        // Match the currency separators first, falling back to the number ones.
        dec_sep = &info.currency_decimal_separator;
        group_sep = &info.currency_group_separator;
        parsing_currency = true;
    } else {
        dec_sep = &info.number_decimal_separator;
        group_sep = &info.number_group_separator;
        parsing_currency = false;
    }

    let mut state = 0u32;
    let mut p = 0usize;
    let len = s.len();
    let mut ch = if p < len { char_at(s, p) } else { '\0' };

    loop {
        // Eat whitespace unless a sign not followed by a currency symbol was
        // already seen: "-Kr 1231.47" is legal but "- 1231.47" is not.
        if !is_white(ch)
            || !styles.any(NumberStyles::ALLOW_LEADING_WHITE)
            || (state & STATE_SIGN != 0 && state & STATE_CURRENCY == 0 && info.number_negative_pattern != 2)
        {
            let sign = if styles.any(NumberStyles::ALLOW_LEADING_SIGN) && state & STATE_SIGN == 0 {
                match_sign_chars(s, p, info)
            } else {
                None
            };
            if let Some((next, negative)) = sign {
                state |= STATE_SIGN;
                number.is_negative = negative;
                p = next;
                ch = if p < len { char_at(s, p) } else { '\0' };
                continue;
            } else if ch == '(' && styles.any(NumberStyles::ALLOW_PARENTHESES) && state & STATE_SIGN == 0 {
                state |= STATE_SIGN | STATE_PARENS;
                number.is_negative = true;
            } else if let Some(next) = (!curr_symbol.is_empty()).then(|| match_chars(s, p, curr_symbol)).flatten() {
                state |= STATE_CURRENCY;
                // Only one currency symbol is allowed.
                curr_symbol = "";
                p = next;
                ch = if p < len { char_at(s, p) } else { '\0' };
                continue;
            } else {
                break;
            }
        }
        p = if p < len { next_pos(s, p) } else { p + 1 };
        ch = if p < len { char_at(s, p) } else { '\0' };
    }

    let mut dig_count: usize = 0;
    let mut dig_end: usize = 0;
    let max_dig_count = number.digits.len() - 1;
    let mut number_of_trailing_zeros: usize = 0;

    loop {
        if ch.is_ascii_digit() {
            state |= STATE_DIGITS;
            if ch != '0' || state & STATE_NON_ZERO != 0 {
                if dig_count < max_dig_count {
                    number.digits[dig_count] = ch as u8;
                    if ch != '0' || number.kind != NumberBufferKind::Integer {
                        dig_end = dig_count + 1;
                    }
                } else if ch != '0' {
                    // Digits beyond the buffer only matter for rounding ties.
                    number.has_non_zero_tail = true;
                }
                if state & STATE_DECIMAL == 0 {
                    number.scale = number.scale.saturating_add(1);
                }
                if dig_count < max_dig_count {
                    // "53.0": trailing fractional zeros are dropped for floats below.
                    if ch == '0' {
                        number_of_trailing_zeros += 1;
                    } else {
                        number_of_trailing_zeros = 0;
                    }
                }
                dig_count += 1;
                state |= STATE_NON_ZERO;
            } else if state & STATE_DECIMAL != 0 {
                number.scale = number.scale.saturating_sub(1);
            }
            p += 1;
        } else {
            let decimal = if styles.any(NumberStyles::ALLOW_DECIMAL_POINT) && state & STATE_DECIMAL == 0 {
                match_chars(s, p, dec_sep).or_else(|| {
                    (parsing_currency && state & STATE_CURRENCY == 0)
                        .then(|| match_chars(s, p, &info.number_decimal_separator))
                        .flatten()
                })
            } else {
                None
            };
            if let Some(next) = decimal {
                state |= STATE_DECIMAL;
                p = next;
            } else {
                let group = if styles.any(NumberStyles::ALLOW_THOUSANDS)
                    && state & STATE_DIGITS != 0
                    && state & STATE_DECIMAL == 0
                {
                    match_chars(s, p, group_sep).or_else(|| {
                        (parsing_currency && state & STATE_CURRENCY == 0)
                            .then(|| match_chars(s, p, &info.number_group_separator))
                            .flatten()
                    })
                } else {
                    None
                };
                match group {
                    Some(next) => p = next,
                    None => break,
                }
            }
        }
        ch = if p < len { char_at(s, p) } else { '\0' };
    }

    number.digits_count = dig_end;
    number.digits[dig_end] = 0;
    if state & STATE_DIGITS != 0 {
        if (ch == 'E' || ch == 'e') && styles.any(NumberStyles::ALLOW_EXPONENT) {
            let temp = p;
            p += 1;
            ch = if p < len { char_at(s, p) } else { '\0' };
            let mut neg_exp = false;
            if let Some((next, negative)) = (p < len).then(|| match_sign_chars(s, p, info)).flatten() {
                neg_exp = negative;
                p = next;
                ch = if p < len { char_at(s, p) } else { '\0' };
            }
            if ch.is_ascii_digit() {
                let mut exp: i32 = 0;
                loop {
                    if exp >= 100_000_000 {
                        // Too large: the result is infinity/zero (or an overflow
                        // for integers), but the rest must still be well formed.
                        exp = i32::MAX;
                        number.scale = 0;
                        while ch.is_ascii_digit() {
                            p += 1;
                            ch = if p < len { char_at(s, p) } else { '\0' };
                        }
                        break;
                    }
                    exp = exp * 10 + (ch as i32 - '0' as i32);
                    p += 1;
                    ch = if p < len { char_at(s, p) } else { '\0' };
                    if !ch.is_ascii_digit() {
                        break;
                    }
                }
                if neg_exp {
                    exp = -exp;
                }
                number.scale = number.scale.saturating_add(exp);
            } else {
                p = temp;
                ch = if p < len { char_at(s, p) } else { '\0' };
            }
        }

        if number.kind == NumberBufferKind::FloatingPoint && !number.has_non_zero_tail {
            let fractional = dig_end as i64 - i64::from(number.scale);
            if fractional > 0 {
                let zeros = (number_of_trailing_zeros as i64).min(fractional) as usize;
                number.digits_count = dig_end - zeros;
                number.digits[number.digits_count] = 0;
            }
        }

        loop {
            if !is_white(ch) || !styles.any(NumberStyles::ALLOW_TRAILING_WHITE) {
                let sign = if styles.any(NumberStyles::ALLOW_TRAILING_SIGN) && state & STATE_SIGN == 0 && p < len {
                    match_sign_chars(s, p, info)
                } else {
                    None
                };
                if let Some((next, negative)) = sign {
                    state |= STATE_SIGN;
                    number.is_negative = negative;
                    p = next;
                    ch = if p < len { char_at(s, p) } else { '\0' };
                    continue;
                } else if ch == ')' && state & STATE_PARENS != 0 {
                    state &= !STATE_PARENS;
                } else if let Some(next) =
                    (!curr_symbol.is_empty() && p < len).then(|| match_chars(s, p, curr_symbol)).flatten()
                {
                    curr_symbol = "";
                    p = next;
                    ch = if p < len { char_at(s, p) } else { '\0' };
                    continue;
                } else {
                    break;
                }
            }
            p = if p < len { next_pos(s, p) } else { p + 1 };
            ch = if p < len { char_at(s, p) } else { '\0' };
        }

        if state & STATE_PARENS == 0 {
            if state & STATE_NON_ZERO == 0 {
                if number.kind != NumberBufferKind::Decimal {
                    number.scale = 0;
                }
                if number.kind == NumberBufferKind::Integer && state & STATE_DECIMAL == 0 {
                    number.is_negative = false;
                }
            }
            let index = consume_trailing_nulls(s, p.min(len));
            if index == len && p <= len {
                return true;
            }
        }
    }
    false
}

/// `TryNumberBufferToBinaryInteger`: the magnitude of an integer parsed by
/// [`try_parse_number`], checked against `limit` (the largest magnitude the
/// type can hold with this sign).
fn number_buffer_to_magnitude(
    number: &NumberBuffer<'_>,
    max_digit_count: i32,
    limit: u128,
    signed: bool,
) -> Option<u128> {
    let i = number.scale;
    if i > max_digit_count
        || (i as i64) < number.digits_count as i64
        || (!signed && number.is_negative)
        || number.has_non_zero_tail
    {
        return None;
    }
    let mut n: u128 = 0;
    for k in 0..i.max(0) as usize {
        n = n.checked_mul(10)?.checked_add(u128::from(number.dig(k).saturating_sub(b'0')))?;
    }
    (n <= limit).then_some(n)
}

/// The limits of one integer type.
#[derive(Clone, Copy)]
pub(crate) struct IntegerInfo {
    pub signed: bool,
    pub bits: u32,
    /// `MaxDigitCount`: decimal digits of the largest value.
    pub max_digit_count: i32,
    pub max_positive: u128,
    /// Largest magnitude of a negative value (0 for unsigned types).
    pub max_negative: u128,
}

/// The parsed value of an integer: a sign and magnitude (decimal styles) or
/// a raw bit pattern (hex and binary styles).
pub(crate) enum ParsedInteger {
    Magnitude { negative: bool, magnitude: u128 },
    Bits(u128),
}

/// Bytes that std's number grammar gives a meaning to.
fn is_std_number_byte(b: u8) -> bool {
    matches!(b, b'0'..=b'9' | b'+' | b'-' | b'.' | b'e' | b'E')
}

/// Whether a culture symbol could change how .NET reads text made only of
/// std number bytes: it is non-empty and contains one of those bytes.
fn symbol_conflicts(symbol: &str) -> bool {
    symbol.bytes().any(is_std_number_byte)
}

/// Whether std's `FromStr` may parse `s` in place of the full .NET parser.
///
/// std accepts `[+-]?digits` for integers and `[+-]?digits[.digits][e[+-]digits]`
/// for floats (plus `inf`/`nan`, which are excluded here by the byte check).
/// When every byte of `s` is a std number byte, the styles allow each
/// construct that appears, the culture's signs are `+`/`-`, its decimal
/// separator is `.` and no other symbol the styles enable contains one of
/// those bytes, .NET reads `s` exactly as std does. The caller still falls
/// back to the full parser when std rejects the text (whitespace, group
/// separators, overflow and so on), so this only ever skips work.
pub(crate) fn std_fast_path_allowed(s: &str, styles: NumberStyles, info: &NumberFormatInfo, float: bool) -> bool {
    let bytes = s.as_bytes();
    let Some(&first) = bytes.first() else {
        return false;
    };
    if styles.any(NumberStyles::ALLOW_HEX_SPECIFIER | NumberStyles::ALLOW_BINARY_SPECIFIER) {
        return false;
    }
    let mut has_sign = false;
    let mut has_point = false;
    let mut has_exponent = false;
    if float {
        for &b in bytes {
            match b {
                b'0'..=b'9' => {}
                b'+' | b'-' => has_sign = true,
                b'.' => has_point = true,
                b'e' | b'E' => has_exponent = true,
                _ => return false,
            }
        }
    } else if !(first.is_ascii_digit() || matches!(first, b'+' | b'-')) || !bytes[1..].iter().all(u8::is_ascii_digit) {
        return false;
    }
    has_sign |= matches!(first, b'+' | b'-');
    if has_sign
        && (!info.has_invariant_number_signs()
            || (matches!(first, b'+' | b'-') && !styles.any(NumberStyles::ALLOW_LEADING_SIGN)))
    {
        return false;
    }
    if has_point && (!styles.any(NumberStyles::ALLOW_DECIMAL_POINT) || info.number_decimal_separator != ".") {
        return false;
    }
    if has_exponent && !styles.any(NumberStyles::ALLOW_EXPONENT) {
        return false;
    }
    if std::ptr::eq(info, NumberFormatInfo::invariant_info()) {
        return true;
    }
    // A custom culture: make sure no enabled symbol can claim one of the bytes.
    if styles.any(NumberStyles::ALLOW_DECIMAL_POINT)
        && info.number_decimal_separator != "."
        && symbol_conflicts(&info.number_decimal_separator)
    {
        return false;
    }
    if styles.any(NumberStyles::ALLOW_THOUSANDS) && symbol_conflicts(&info.number_group_separator) {
        return false;
    }
    if styles.any(NumberStyles::ALLOW_CURRENCY_SYMBOL)
        && (symbol_conflicts(&info.currency_symbol)
            || symbol_conflicts(&info.currency_decimal_separator)
            || symbol_conflicts(&info.currency_group_separator))
    {
        return false;
    }
    true
}

/// `TryParseBinaryInteger`: dispatches on the styles.
pub(crate) fn try_parse_integer(
    s: &str,
    styles: NumberStyles,
    info: &NumberFormatInfo,
    int: IntegerInfo,
) -> Result<ParsedInteger, ParsingStatus> {
    if (styles & !NumberStyles::INTEGER) == NumberStyles::NONE {
        return try_parse_integer_style(s, styles, info, int);
    }
    if styles.any(NumberStyles::ALLOW_HEX_SPECIFIER) {
        return try_parse_hex_or_binary(s, styles, 4, int.bits.div_ceil(4) as usize).map(ParsedInteger::Bits);
    }
    if styles.any(NumberStyles::ALLOW_BINARY_SPECIFIER) {
        return try_parse_hex_or_binary(s, styles, 1, int.bits as usize).map(ParsedInteger::Bits);
    }
    let mut storage = [0u8; 41];
    let mut number = NumberBuffer::new(NumberBufferKind::Integer, &mut storage[..int.max_digit_count as usize + 1]);
    if !try_parse_number(s, styles, &mut number, info) {
        return Err(ParsingStatus::Failed);
    }
    let limit = if number.is_negative { int.max_negative } else { int.max_positive };
    number_buffer_to_magnitude(&number, int.max_digit_count, limit, int.signed)
        .map(|magnitude| ParsedInteger::Magnitude { negative: number.is_negative, magnitude })
        .ok_or(ParsingStatus::Overflow)
}

/// `TryParseBinaryIntegerStyle`: the fast path for subsets of
/// `NumberStyles.Integer`.
fn try_parse_integer_style(
    s: &str,
    styles: NumberStyles,
    info: &NumberFormatInfo,
    int: IntegerInfo,
) -> Result<ParsedInteger, ParsingStatus> {
    let bytes = s.as_bytes();
    let len = bytes.len();
    let mut index = 0usize;
    if len == 0 {
        return Err(ParsingStatus::Failed);
    }

    if styles.any(NumberStyles::ALLOW_LEADING_WHITE) {
        while index < len && is_white(bytes[index] as char) {
            index += 1;
        }
        if index >= len {
            return Err(ParsingStatus::Failed);
        }
    }

    let mut negative = false;
    if styles.any(NumberStyles::ALLOW_LEADING_SIGN) {
        if let Some((next, neg)) = match_sign_chars(s, index, info) {
            negative = neg;
            index = next;
            if index >= len {
                return Err(ParsingStatus::Failed);
            }
        }
    }

    if !bytes[index].is_ascii_digit() {
        return Err(ParsingStatus::Failed);
    }

    // Accumulate; `None` once the magnitude no longer fits a u128, which is
    // an overflow for every type (but a format error still wins).
    let mut magnitude: Option<u128> = Some(0);
    while index < len && bytes[index].is_ascii_digit() {
        let d = u128::from(bytes[index] - b'0');
        magnitude = magnitude.and_then(|m| m.checked_mul(10)).and_then(|m| m.checked_add(d));
        index += 1;
    }

    if index < len {
        // Trailing characters: only whitespace (if allowed) and NULs.
        if is_white(bytes[index] as char) {
            if !styles.any(NumberStyles::ALLOW_TRAILING_WHITE) {
                index = consume_trailing_nulls(s, index);
                if index != len {
                    return Err(ParsingStatus::Failed);
                }
            } else {
                while index < len && is_white(bytes[index] as char) {
                    index += 1;
                }
                if index < len {
                    index = consume_trailing_nulls(s, index);
                    if index != len {
                        return Err(ParsingStatus::Failed);
                    }
                }
            }
        } else {
            index = consume_trailing_nulls(s, index);
            if index != len {
                return Err(ParsingStatus::Failed);
            }
        }
    }

    let limit = if negative { int.max_negative } else { int.max_positive };
    match magnitude {
        // "-0" is fine for unsigned types.
        Some(m) if m <= limit || m == 0 => Ok(ParsedInteger::Magnitude { negative: negative && m != 0, magnitude: m }),
        _ => Err(ParsingStatus::Overflow),
    }
}

/// `TryParseBinaryIntegerHexOrBinaryNumberStyle`: digits in base 16 or 2
/// without a prefix or sign. Returns the bit pattern.
fn try_parse_hex_or_binary(
    s: &str,
    styles: NumberStyles,
    bits_per_digit: u32,
    max_digit_count: usize,
) -> Result<u128, ParsingStatus> {
    let bytes = s.as_bytes();
    let len = bytes.len();
    let digit = |b: u8| -> Option<u32> {
        let v = (b as char).to_digit(16)?;
        (v < (1 << bits_per_digit)).then_some(v)
    };
    if len == 0 {
        return Err(ParsingStatus::Failed);
    }
    let mut index = 0;
    if styles.any(NumberStyles::ALLOW_LEADING_WHITE) {
        while index < len && is_white(bytes[index] as char) {
            index += 1;
        }
        if index >= len {
            return Err(ParsingStatus::Failed);
        }
    }
    if digit(bytes[index]).is_none() {
        return Err(ParsingStatus::Failed);
    }
    while index < len && bytes[index] == b'0' {
        index += 1;
    }
    let mut answer: u128 = 0;
    let mut count = 0usize;
    let mut overflow = false;
    while index < len {
        let Some(d) = digit(bytes[index]) else { break };
        if count == max_digit_count {
            overflow = true;
        } else {
            answer = (answer << bits_per_digit) | u128::from(d);
            count += 1;
        }
        index += 1;
    }
    if index < len {
        if is_white(bytes[index] as char) && styles.any(NumberStyles::ALLOW_TRAILING_WHITE) {
            while index < len && is_white(bytes[index] as char) {
                index += 1;
            }
        }
        index = consume_trailing_nulls(s, index);
        if index != len {
            return Err(ParsingStatus::Failed);
        }
    }
    if overflow { Err(ParsingStatus::Overflow) } else { Ok(answer) }
}

/// Floating-point types the parser can produce.
pub(crate) trait ParseFloat: Copy + std::str::FromStr + std::ops::Neg<Output = Self> {
    const NUMBER_BUFFER_LENGTH: usize;
    const MIN_DECIMAL_EXPONENT: i32;
    const MAX_DECIMAL_EXPONENT: i32;
    const DENORMAL_MANTISSA_BITS: u32;
    const EXPONENT_BIAS: i64;
    const MAX_BINARY_EXPONENT: i64;
    const ZERO: Self;
    const INFINITY: Self;
    const NAN: Self;
    fn from_bits_u64(bits: u64) -> Self;
}

impl ParseFloat for f64 {
    const NUMBER_BUFFER_LENGTH: usize = 767 + 1 + 1;
    const MIN_DECIMAL_EXPONENT: i32 = -324;
    const MAX_DECIMAL_EXPONENT: i32 = 309;
    const DENORMAL_MANTISSA_BITS: u32 = 52;
    const EXPONENT_BIAS: i64 = 1023;
    const MAX_BINARY_EXPONENT: i64 = 1023;
    const ZERO: Self = 0.0;
    const INFINITY: Self = f64::INFINITY;
    const NAN: Self = f64::NAN;
    fn from_bits_u64(bits: u64) -> Self {
        f64::from_bits(bits)
    }
}

impl ParseFloat for f32 {
    const NUMBER_BUFFER_LENGTH: usize = 112 + 1 + 1;
    const MIN_DECIMAL_EXPONENT: i32 = -45;
    const MAX_DECIMAL_EXPONENT: i32 = 39;
    const DENORMAL_MANTISSA_BITS: u32 = 23;
    const EXPONENT_BIAS: i64 = 127;
    const MAX_BINARY_EXPONENT: i64 = 127;
    const ZERO: Self = 0.0;
    const INFINITY: Self = f32::INFINITY;
    const NAN: Self = f32::NAN;
    fn from_bits_u64(bits: u64) -> Self {
        f32::from_bits(bits as u32)
    }
}

/// `NumberToFloat`: the correctly rounded binary value of a digit buffer.
fn number_to_float<F: ParseFloat>(number: &NumberBuffer<'_>) -> F {
    let result = if number.digits_count == 0 || number.scale < F::MIN_DECIMAL_EXPONENT {
        F::ZERO
    } else if number.scale > F::MAX_DECIMAL_EXPONENT {
        F::INFINITY
    } else {
        // Rust's float parser is correctly rounded for any number of digits;
        // a non-zero tail beyond the buffer is represented by one extra digit,
        // which only matters for breaking ties.
        let mut text = String::with_capacity(number.digits_count + 16);
        text.push_str("0.");
        text.push_str(std::str::from_utf8(&number.digits[..number.digits_count]).unwrap_or("0"));
        if number.has_non_zero_tail {
            text.push('1');
        }
        text.push('e');
        text.push_str(&number.scale.to_string());
        text.parse::<F>().unwrap_or(F::ZERO)
    };
    if number.is_negative { -result } else { result }
}

fn eq_ignore_case(a: &str, b: &str) -> bool {
    fn upper(c: char) -> char {
        let mut u = c.to_uppercase();
        match (u.next(), u.next()) {
            (Some(x), None) => x,
            _ => c,
        }
    }
    let mut ai = a.chars();
    let mut bi = b.chars();
    loop {
        match (ai.next(), bi.next()) {
            (None, None) => return true,
            (Some(x), Some(y)) if x == y || upper(x) == upper(y) => {}
            _ => return false,
        }
    }
}

/// `TryMatchSpecialValueSymbol`: `candidate` is `symbol` (ignoring case)
/// followed only by whitespace.
fn matches_special(candidate: &str, symbol: &str) -> bool {
    if symbol.is_empty() {
        return false;
    }
    let count = symbol.chars().count();
    let split = candidate.char_indices().nth(count).map_or(candidate.len(), |(i, _)| i);
    if candidate.chars().count() < count {
        return false;
    }
    eq_ignore_case(&candidate[..split], symbol) && candidate[split..].trim_start().is_empty()
}

fn starts_with_ignore_case<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    if prefix.is_empty() {
        return Some(s);
    }
    let count = prefix.chars().count();
    let split = s.char_indices().nth(count).map_or(s.len(), |(i, _)| i);
    (s.chars().count() >= count && eq_ignore_case(&s[..split], prefix)).then(|| &s[split..])
}

/// `TryParseFloat`: `double`/`float` parsing, including hexadecimal floats
/// and the infinity and NaN symbols.
pub(crate) fn try_parse_float<F: ParseFloat>(s: &str, styles: NumberStyles, info: &NumberFormatInfo) -> Option<F> {
    if std_fast_path_allowed(s, styles, info, true) {
        if let Ok(value) = s.parse::<F>() {
            return Some(value);
        }
    }
    try_parse_float_full(s, styles, info)
}

/// The full `TryParseFloat` port, without the std fast path.
pub(crate) fn try_parse_float_full<F: ParseFloat>(s: &str, styles: NumberStyles, info: &NumberFormatInfo) -> Option<F> {
    if styles.any(NumberStyles::ALLOW_HEX_SPECIFIER) {
        if let Some(v) = try_parse_hex_float::<F>(s, styles, info) {
            return Some(v);
        }
    } else {
        let mut storage = [0u8; 769];
        let mut number = NumberBuffer::new(NumberBufferKind::FloatingPoint, &mut storage[..F::NUMBER_BUFFER_LENGTH]);
        if try_parse_number(s, styles, &mut number, info) {
            return Some(number_to_float::<F>(&number));
        }
    }

    // Infinity and NaN, with any surrounding whitespace.
    let value_trim = s.trim_start();
    if matches_special(value_trim, &info.positive_infinity_symbol) {
        return Some(F::INFINITY);
    }
    if matches_special(value_trim, &info.negative_infinity_symbol) {
        return Some(-F::INFINITY);
    }
    if matches_special(value_trim, &info.nan_symbol) {
        return Some(F::NAN);
    }
    if let Some(after) = starts_with_ignore_case(value_trim, &info.positive_sign) {
        if matches_special(after, &info.positive_infinity_symbol) {
            return Some(F::INFINITY);
        }
        if matches_special(after, &info.nan_symbol) {
            return Some(F::NAN);
        }
        return None;
    }
    if let Some(after) = starts_with_ignore_case(value_trim, &info.negative_sign) {
        if matches_special(after, &info.nan_symbol) {
            return Some(F::NAN);
        }
        if info.allow_hyphen_during_parsing()
            && value_trim.strip_prefix('-').is_some_and(|after| matches_special(after, &info.nan_symbol))
        {
            return Some(F::NAN);
        }
    }
    None
}

/// `TryParseHexFloatingPoint`: `[sign]0x hh.hh p[sign]dd` (IEEE 754 §5.12.3).
fn try_parse_hex_float<F: ParseFloat>(s: &str, styles: NumberStyles, info: &NumberFormatInfo) -> Option<F> {
    let bytes = s.as_bytes();
    let len = bytes.len();
    let mut index = 0usize;
    if styles.any(NumberStyles::ALLOW_LEADING_WHITE) {
        while index < len && is_white(bytes[index] as char) {
            index += 1;
        }
    }
    if index >= len {
        return None;
    }
    let mut negative = false;
    if styles.any(NumberStyles::ALLOW_LEADING_SIGN) {
        if let Some((next, neg)) = match_sign_chars(s, index, info) {
            negative = neg;
            index = next;
        }
    }
    if index + 1 >= len || bytes[index] != b'0' || bytes[index + 1] | 0x20 != b'x' {
        return None;
    }
    index += 2;
    if index >= len {
        return None;
    }

    let hex = |b: u8| (b as char).to_digit(16);
    let mut significand: u64 = 0;
    let mut significand_digits = 0;
    let mut overflow_integer_digits: i64 = 0;
    let mut sticky = false;

    let integer_start = index;
    while index < len {
        let Some(d) = hex(bytes[index]) else { break };
        if significand_digits < 16 || significand == 0 {
            if significand != 0 || d != 0 {
                significand = (significand << 4) | u64::from(d);
                significand_digits += 1;
            }
        } else {
            overflow_integer_digits += 1;
            sticky |= d != 0;
        }
        index += 1;
    }
    let has_integer_part = index > integer_start;

    let mut fractional_digits: i64 = 0;
    let mut has_fractional_part = false;
    if styles.any(NumberStyles::ALLOW_DECIMAL_POINT)
        && index < len
        && s[index..].starts_with(&*info.number_decimal_separator)
    {
        index += info.number_decimal_separator.len();
        let fraction_start = index;
        while index < len {
            let Some(d) = hex(bytes[index]) else { break };
            if significand_digits < 16 || significand == 0 {
                if significand != 0 || d != 0 {
                    significand = (significand << 4) | u64::from(d);
                    significand_digits += 1;
                }
                fractional_digits += 1;
            } else {
                sticky |= d != 0;
            }
            index += 1;
        }
        has_fractional_part = index > fraction_start;
    }
    if !has_integer_part && !has_fractional_part {
        return None;
    }

    // The binary exponent is required.
    if index >= len || bytes[index] | 0x20 != b'p' {
        return None;
    }
    index += 1;
    if index >= len {
        return None;
    }
    let mut exponent_negative = false;
    if let Some((next, neg)) = match_sign_chars(s, index, info) {
        exponent_negative = neg;
        index = next;
    }
    let exponent_start = index;
    let mut binary_exponent: i64 = 0;
    while index < len && bytes[index].is_ascii_digit() {
        let d = i64::from(bytes[index] - b'0');
        binary_exponent = if binary_exponent <= (i64::from(i32::MAX) - d) / 10 {
            binary_exponent * 10 + d
        } else {
            i64::from(i32::MAX)
        };
        index += 1;
    }
    if index == exponent_start {
        return None;
    }
    if exponent_negative {
        binary_exponent = -binary_exponent;
    }
    if styles.any(NumberStyles::ALLOW_TRAILING_WHITE) {
        while index < len && is_white(bytes[index] as char) {
            index += 1;
        }
    }
    if consume_trailing_nulls(s, index) != len {
        return None;
    }

    let signed = |v: F| if negative { -v } else { v };
    if significand == 0 {
        return Some(signed(F::ZERO));
    }

    let mut exp = binary_exponent - 4 * fractional_digits + 4 * overflow_integer_digits;
    let lz = significand.leading_zeros();
    significand <<= lz;
    exp -= i64::from(lz);
    let actual_exp = exp + 63;
    let mantissa_bits = F::DENORMAL_MANTISSA_BITS;
    if actual_exp > F::MAX_BINARY_EXPONENT {
        return Some(signed(F::INFINITY));
    }

    let mut shift_right = 63 - i64::from(mantissa_bits);
    let mut biased_exp = actual_exp + F::EXPONENT_BIAS;
    if biased_exp <= 0 {
        let denormal_shift = 1 - biased_exp;
        if denormal_shift > 64 - shift_right {
            return Some(signed(F::ZERO));
        }
        shift_right += denormal_shift;
        biased_exp = 0;
    }

    let denormal_mask = (1u64 << mantissa_bits) - 1;
    let infinity_exponent = 2 * F::EXPONENT_BIAS + 1;
    let mut mantissa: u64;
    if shift_right < 64 {
        let round_bit = 1u64 << (shift_right - 1);
        let sticky_bits = (significand & (round_bit - 1)) | u64::from(sticky);
        mantissa = significand >> shift_right;
        if significand & round_bit != 0 && (sticky_bits != 0 || mantissa & 1 != 0) {
            mantissa += 1;
            if biased_exp == 0 && mantissa > denormal_mask {
                biased_exp = 1;
                mantissa &= denormal_mask;
            } else if mantissa > (1u64 << (mantissa_bits + 1)) - 1 {
                mantissa >>= 1;
                biased_exp += 1;
                if biased_exp >= infinity_exponent {
                    return Some(signed(F::INFINITY));
                }
            }
        }
    } else {
        // Only the round bit (bit 63) and sticky bits remain.
        let round_bit = 1u64 << 63;
        let sticky_bits = (significand & (round_bit - 1)) | u64::from(sticky);
        mantissa = 0;
        if significand & round_bit != 0 && sticky_bits != 0 {
            mantissa = 1;
        }
    }
    mantissa &= denormal_mask;
    let bits = ((biased_exp as u64) << mantissa_bits) | mantissa;
    Some(signed(F::from_bits_u64(bits)))
}
