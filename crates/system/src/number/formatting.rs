//! Standard and custom numeric format strings
//! (`System.Number.Formatting`), ported from .NET 11 and specialised for
//! UTF-8 output.

use super::buffer::{NumberBuffer, NumberBufferKind};
use crate::globalization::NumberFormatInfo;
use crate::{Exception, Result};
use std::fmt::Write as _;

const DEFAULT_PRECISION_EXPONENTIAL_FORMAT: i32 = 6;

pub(crate) fn bad_format_specifier() -> Exception {
    Exception::format("Format specifier was invalid.")
}

/// `ParseFormatSpecifier`: splits a standard format such as `"N2"` into its
/// letter and precision (`-1` when absent). Returns `(0, -1)` for a custom
/// format and `(b'G', -1)` for an empty one.
pub(crate) fn parse_format_specifier(format: &str) -> Result<(u8, i32)> {
    let b = format.as_bytes();
    let mut c = 0u8;
    if let Some(&first) = b.first() {
        c = first;
        if c.is_ascii_alphabetic() {
            if b.len() == 1 {
                return Ok((c, -1));
            }
            let mut n: i32 = 0;
            let mut i = 1;
            while i < b.len() && b[i].is_ascii_digit() {
                if n >= 100_000_000 {
                    return Err(bad_format_specifier());
                }
                n = n * 10 + i32::from(b[i] - b'0');
                i += 1;
            }
            if i >= b.len() || b[i] == 0 {
                return Ok((c, n));
            }
        }
    }
    // An empty format means "G"; for compatibility a leading NUL also ends the specifier.
    Ok((if b.is_empty() || c == 0 { b'G' } else { 0 }, -1))
}

#[inline]
fn push_byte(out: &mut String, b: u8) {
    debug_assert!(b.is_ascii());
    out.push(b as char);
}

fn push_zeros(out: &mut String, count: usize) {
    out.extend(std::iter::repeat_n('0', count));
}

/// Writes `value` with at least `min_digits` digits.
pub(crate) fn push_u128_digits(out: &mut String, value: u128, min_digits: i32) {
    let mut tmp = [0u8; 40];
    let start = u128_to_ascii(value, &mut tmp);
    let len = tmp.len() - start;
    if (min_digits as i64) > len as i64 {
        push_zeros(out, min_digits as usize - len);
    }
    // ASCII digits are valid UTF-8.
    out.push_str(std::str::from_utf8(&tmp[start..]).unwrap_or_default());
}

const DIGIT_PAIRS: &[u8; 200] = b"0001020304050607080910111213141516171819\
2021222324252627282930313233343536373839\
4041424344454647484950515253545556575859\
6061626364656667686970717273747576777879\
8081828384858687888990919293949596979899";

/// Writes the decimal digits of `value` right-aligned in `buf[..end]` two at
/// a time, returning the index of the first digit.
#[inline]
fn u64_to_ascii(mut value: u64, buf: &mut [u8], mut end: usize) -> usize {
    while value >= 100 {
        let pair = (value % 100) as usize * 2;
        value /= 100;
        end -= 2;
        buf[end..end + 2].copy_from_slice(&DIGIT_PAIRS[pair..pair + 2]);
    }
    if value >= 10 {
        let pair = value as usize * 2;
        end -= 2;
        buf[end..end + 2].copy_from_slice(&DIGIT_PAIRS[pair..pair + 2]);
    } else {
        end -= 1;
        buf[end] = b'0' + value as u8;
    }
    end
}

/// Writes the decimal digits of `value` right-aligned in `buf`, returning the
/// index of the first digit. Values above `u64::MAX` are split into 19-digit
/// chunks so that only one slow 128-bit division runs per chunk.
pub(crate) fn u128_to_ascii(mut value: u128, buf: &mut [u8; 40]) -> usize {
    const TEN_POW_19: u128 = 10_000_000_000_000_000_000;
    let mut end = buf.len();
    while value > u64::MAX as u128 {
        let chunk = (value % TEN_POW_19) as u64;
        value /= TEN_POW_19;
        let start = u64_to_ascii(chunk, buf, end);
        // Pad the chunk to exactly 19 digits.
        let chunk_start = end - 19;
        buf[chunk_start..start].fill(b'0');
        end = chunk_start;
    }
    u64_to_ascii(value as u64, buf, end)
}

/// Writes `value` in base 16 or 2 with at least `min_digits` digits.
pub(crate) fn push_radix_digits(out: &mut String, value: u128, radix_bits: u32, upper: bool, min_digits: i32) {
    const UPPER: &[u8; 16] = b"0123456789ABCDEF";
    const LOWER: &[u8; 16] = b"0123456789abcdef";
    let table = if upper { UPPER } else { LOWER };
    let mask = (1u128 << radix_bits) - 1;
    let mut tmp = [0u8; 128];
    let mut i = tmp.len();
    let mut v = value;
    loop {
        i -= 1;
        tmp[i] = table[(v & mask) as usize];
        v >>= radix_bits;
        if v == 0 {
            break;
        }
    }
    let len = tmp.len() - i;
    if (min_digits as i64) > len as i64 {
        push_zeros(out, min_digits as usize - len);
    }
    out.push_str(std::str::from_utf8(&tmp[i..]).unwrap_or_default());
}

/// `NumberToString`: the standard formats `C`, `E`, `F`, `G`, `N`, `P` and
/// `R` applied to a digit buffer.
pub(crate) fn number_to_string(
    out: &mut String,
    number: &mut NumberBuffer<'_>,
    format: u8,
    mut n_max_digits: i32,
    info: &NumberFormatInfo,
) -> Result<()> {
    let is_correctly_rounded = number.kind == NumberBufferKind::FloatingPoint;
    match format {
        b'C' | b'c' => {
            if n_max_digits < 0 {
                n_max_digits = info.currency_decimal_digits as i32;
            }
            number.round(number.scale.saturating_add(n_max_digits), is_correctly_rounded);
            format_currency(out, number, n_max_digits, info);
        }
        b'F' | b'f' => {
            if n_max_digits < 0 {
                n_max_digits = info.number_decimal_digits as i32;
            }
            number.round(number.scale.saturating_add(n_max_digits), is_correctly_rounded);
            if number.is_negative {
                out.push_str(&info.negative_sign);
            }
            format_fixed(out, number, n_max_digits, None, &info.number_decimal_separator, "");
        }
        b'N' | b'n' => {
            if n_max_digits < 0 {
                n_max_digits = info.number_decimal_digits as i32;
            }
            number.round(number.scale.saturating_add(n_max_digits), is_correctly_rounded);
            format_number(out, number, n_max_digits, info);
        }
        b'E' | b'e' => {
            if n_max_digits < 0 {
                n_max_digits = DEFAULT_PRECISION_EXPONENTIAL_FORMAT;
            }
            n_max_digits = n_max_digits.saturating_add(1);
            number.round(n_max_digits, is_correctly_rounded);
            if number.is_negative {
                out.push_str(&info.negative_sign);
            }
            format_scientific(out, number, n_max_digits, info, format);
        }
        b'G' | b'g' | b'R' | b'r' => {
            let format = if format | 0x20 == b'r' { format - (b'R' - b'G') } else { format };
            // Without a precision a decimal keeps its trailing zeros and gets
            // no exponent.
            let as_is = number.kind == NumberBufferKind::Decimal && n_max_digits == -1;
            if as_is {
                number.is_negative &= number.digits_count != 0;
            } else {
                if n_max_digits < 1 {
                    // Pads to the digits actually present when no precision is given.
                    n_max_digits = number.digits_count as i32;
                }
                number.round(n_max_digits, is_correctly_rounded);
            }
            if number.is_negative {
                out.push_str(&info.negative_sign);
            }
            format_general(out, number, n_max_digits, info, format - (b'G' - b'E'), as_is);
        }
        b'P' | b'p' => {
            if n_max_digits < 0 {
                n_max_digits = info.percent_decimal_digits as i32;
            }
            number.scale = number.scale.saturating_add(2);
            number.round(number.scale.saturating_add(n_max_digits), is_correctly_rounded);
            format_percent(out, number, n_max_digits, info);
        }
        _ => return Err(bad_format_specifier()),
    }
    Ok(())
}

fn currency_pattern(negative: bool, index: u32) -> &'static [u8] {
    if negative {
        const N: [&[u8]; 17] = [
            b"($#)", b"-$#", b"$-#", b"$#-", b"(#$)", b"-#$", b"#-$", b"#$-", b"-# $", b"-$ #", b"# $-", b"$ #-",
            b"$ -#", b"#- $", b"($ #)", b"(# $)", b"$- #",
        ];
        N[index as usize]
    } else {
        const P: [&[u8]; 4] = [b"$#", b"#$", b"$ #", b"# $"];
        P[index as usize]
    }
}

fn percent_pattern(negative: bool, index: u32) -> &'static [u8] {
    if negative {
        const N: [&[u8]; 12] =
            [b"-# %", b"-#%", b"-%#", b"%-#", b"%#-", b"#-%", b"#%-", b"-% #", b"# %-", b"% #-", b"% -#", b"#- %"];
        N[index as usize]
    } else {
        const P: [&[u8]; 4] = [b"# %", b"#%", b"%#", b"% #"];
        P[index as usize]
    }
}

fn number_pattern(negative: bool, index: u32) -> &'static [u8] {
    if !negative {
        return b"#";
    }
    const N: [&[u8]; 5] = [b"(#)", b"-#", b"- #", b"#-", b"# -"];
    N[index as usize]
}

fn format_currency(out: &mut String, number: &NumberBuffer<'_>, n_max_digits: i32, info: &NumberFormatInfo) {
    let pattern = currency_pattern(
        number.is_negative,
        if number.is_negative { info.currency_negative_pattern } else { info.currency_positive_pattern },
    );
    for &ch in pattern {
        match ch {
            b'#' => format_fixed(
                out,
                number,
                n_max_digits,
                Some(&info.currency_group_sizes),
                &info.currency_decimal_separator,
                &info.currency_group_separator,
            ),
            b'-' => out.push_str(&info.negative_sign),
            b'$' => out.push_str(&info.currency_symbol),
            other => push_byte(out, other),
        }
    }
}

fn format_number(out: &mut String, number: &NumberBuffer<'_>, n_max_digits: i32, info: &NumberFormatInfo) {
    for &ch in number_pattern(number.is_negative, info.number_negative_pattern) {
        match ch {
            b'#' => format_fixed(
                out,
                number,
                n_max_digits,
                Some(&info.number_group_sizes),
                &info.number_decimal_separator,
                &info.number_group_separator,
            ),
            b'-' => out.push_str(&info.negative_sign),
            other => push_byte(out, other),
        }
    }
}

fn format_percent(out: &mut String, number: &NumberBuffer<'_>, n_max_digits: i32, info: &NumberFormatInfo) {
    let pattern = percent_pattern(
        number.is_negative,
        if number.is_negative { info.percent_negative_pattern } else { info.percent_positive_pattern },
    );
    for &ch in pattern {
        match ch {
            b'#' => format_fixed(
                out,
                number,
                n_max_digits,
                Some(&info.percent_group_sizes),
                &info.percent_decimal_separator,
                &info.percent_group_separator,
            ),
            b'-' => out.push_str(&info.negative_sign),
            b'%' => out.push_str(&info.percent_symbol),
            other => push_byte(out, other),
        }
    }
}

/// `FormatFixed`: integer digits (grouped when `group_digits` is given), the
/// decimal separator and exactly `n_max_digits` fractional digits.
fn format_fixed(
    out: &mut String,
    number: &NumberBuffer<'_>,
    mut n_max_digits: i32,
    group_digits: Option<&[u32]>,
    s_decimal: &str,
    s_group: &str,
) {
    let mut dig_pos = number.scale;
    let mut dig: usize = 0;

    if dig_pos > 0 {
        match group_digits {
            Some(group_digits) => {
                let dig_pos = dig_pos as usize;
                let dig_start = dig_pos.min(number.digits_count);
                // Walk the integer digits from the right, inserting a separator
                // after each completed group, then reverse. The separator's
                // bytes are pushed reversed so the final reversal restores them.
                let mut rev: Vec<u8> = Vec::with_capacity(dig_pos + dig_pos / 3 * s_group.len() + 1);
                let mut group_index = 0usize;
                let mut group_size = group_digits.first().copied().unwrap_or(0) as usize;
                let mut digit_count = 0usize;
                for i in (0..dig_pos).rev() {
                    rev.push(if i < dig_start { number.digits[i] } else { b'0' });
                    if group_size > 0 {
                        digit_count += 1;
                        if digit_count == group_size && i != 0 {
                            rev.extend(s_group.bytes().rev());
                            if group_index < group_digits.len() - 1 {
                                group_index += 1;
                                group_size = group_digits[group_index] as usize;
                            }
                            digit_count = 0;
                        }
                    }
                }
                rev.reverse();
                out.push_str(std::str::from_utf8(&rev).unwrap_or_default());
                dig = dig_start;
            }
            None => loop {
                let d = number.dig(dig);
                if d != 0 {
                    push_byte(out, d);
                    dig += 1;
                } else {
                    push_byte(out, b'0');
                }
                dig_pos -= 1;
                if dig_pos <= 0 {
                    break;
                }
            },
        }
        dig_pos = 0;
    } else {
        push_byte(out, b'0');
    }

    if n_max_digits > 0 {
        out.push_str(s_decimal);
        if dig_pos < 0 {
            let zeroes = (-dig_pos).min(n_max_digits);
            push_zeros(out, zeroes as usize);
            n_max_digits -= zeroes;
        }
        while n_max_digits > 0 {
            let d = number.dig(dig);
            if d != 0 {
                push_byte(out, d);
                dig += 1;
            } else {
                // Everything left is padding.
                push_zeros(out, n_max_digits as usize);
                break;
            }
            n_max_digits -= 1;
        }
    }
}

fn format_scientific(
    out: &mut String,
    number: &NumberBuffer<'_>,
    mut n_max_digits: i32,
    info: &NumberFormatInfo,
    exp_char: u8,
) {
    let mut dig = 0usize;
    let first = number.dig(dig);
    if first != 0 {
        push_byte(out, first);
        dig += 1;
    } else {
        push_byte(out, b'0');
    }
    if n_max_digits != 1 {
        // E0 suppresses the decimal point.
        out.push_str(&info.number_decimal_separator);
    }
    while {
        n_max_digits -= 1;
        n_max_digits > 0
    } {
        let d = number.dig(dig);
        if d != 0 {
            push_byte(out, d);
            dig += 1;
        } else {
            push_zeros(out, n_max_digits as usize);
            break;
        }
    }
    let e = if number.dig(0) == 0 { 0 } else { number.scale - 1 };
    format_exponent(out, info, e, exp_char, 3, true);
}

fn format_exponent(
    out: &mut String,
    info: &NumberFormatInfo,
    value: i32,
    exp_char: u8,
    min_digits: i32,
    positive_sign: bool,
) {
    push_byte(out, exp_char);
    if value < 0 {
        out.push_str(&info.negative_sign);
    } else if positive_sign {
        out.push_str(&info.positive_sign);
    }
    push_u128_digits(out, u128::from(value.unsigned_abs()), min_digits);
}

fn format_general(
    out: &mut String,
    number: &NumberBuffer<'_>,
    n_max_digits: i32,
    info: &NumberFormatInfo,
    exp_char: u8,
    suppress_scientific: bool,
) {
    let mut dig_pos = number.scale;
    let mut scientific = false;
    if !suppress_scientific && (dig_pos > n_max_digits || dig_pos < -3) {
        dig_pos = 1;
        scientific = true;
    }

    let mut dig = 0usize;
    if dig_pos > 0 {
        loop {
            let d = number.dig(dig);
            if d != 0 {
                push_byte(out, d);
                dig += 1;
            } else {
                push_byte(out, b'0');
            }
            dig_pos -= 1;
            if dig_pos <= 0 {
                break;
            }
        }
    } else {
        push_byte(out, b'0');
    }

    if number.dig(dig) != 0 || dig_pos < 0 {
        out.push_str(&info.number_decimal_separator);
        if dig_pos < 0 {
            push_zeros(out, (-dig_pos) as usize);
        }
        while number.dig(dig) != 0 {
            push_byte(out, number.dig(dig));
            dig += 1;
        }
    }

    if scientific {
        format_exponent(out, info, number.scale - 1, exp_char, 2, true);
    }
}

/// `FindSection`: the byte offset of section `section` (0 = positive,
/// 1 = negative, 2 = zero) of a `;`-separated custom format, or 0 when the
/// section is absent or empty.
fn find_section(format: &[u8], mut section: usize) -> usize {
    if section == 0 {
        return 0;
    }
    let mut src = 0usize;
    loop {
        if src >= format.len() {
            return 0;
        }
        let ch = format[src];
        src += 1;
        match ch {
            b'\'' | b'"' => {
                while src < format.len() && format[src] != 0 {
                    let c = format[src];
                    src += 1;
                    if c == ch {
                        break;
                    }
                }
            }
            b'\\' => {
                if src < format.len() && format[src] != 0 {
                    src += 1;
                }
            }
            b';' => {
                section -= 1;
                if section != 0 {
                    continue;
                }
                if src < format.len() && format[src] != 0 && format[src] != b';' {
                    return src;
                }
                return 0;
            }
            0 => return 0,
            _ => {}
        }
    }
}

fn has_negative_section(format: &[u8]) -> bool {
    find_section(format, 1) != 0
}

const PER_MILLE: &[u8] = "\u{2030}".as_bytes();

/// Length of the UTF-8 character starting at `format[i]`.
#[inline]
fn char_len(format: &[u8], i: usize) -> usize {
    match format[i] {
        b if b < 0x80 => 1,
        b if b >= 0xF0 => 4,
        b if b >= 0xE0 => 3,
        _ => 2,
    }
    .min(format.len() - i)
}

/// Copies the (possibly multi-byte) character at `format[i]` and returns
/// its length.
fn push_char_at(out: &mut String, format: &str, i: usize) -> usize {
    let len = char_len(format.as_bytes(), i);
    out.push_str(&format[i..i + len]);
    len
}

/// `NumberToStringFormat`: custom numeric format strings (`0`, `#`, `.`,
/// `,`, `%`, `‰`, `E0`, `'…'`, `\c`, `;` sections).
pub(crate) fn number_to_string_format(
    out: &mut String,
    number: &mut NumberBuffer<'_>,
    format_str: &str,
    info: &NumberFormatInfo,
) {
    let format = format_str.as_bytes();
    let start_len = out.len();

    let mut digit_count: i32;
    let mut decimal_pos: i32;
    let mut first_digit: i32;
    let mut last_digit: i32;
    let mut scientific: bool;
    let mut thousand_pos: i32;
    let mut thousand_count: i32 = 0;
    let mut thousand_seps: bool;
    let mut scale_adjust: i32;

    let mut section = find_section(
        format,
        if number.dig(0) == 0 {
            2
        } else if number.is_negative {
            1
        } else {
            0
        },
    );

    loop {
        digit_count = 0;
        decimal_pos = -1;
        first_digit = 0x7FFF_FFFF;
        last_digit = 0;
        scientific = false;
        thousand_pos = -1;
        thousand_seps = false;
        scale_adjust = 0;
        let mut src = section;

        while src < format.len() && format[src] != 0 && format[src] != b';' {
            let ch = format[src];
            src += 1;
            match ch {
                b'#' => digit_count += 1,
                b'0' => {
                    if first_digit == 0x7FFF_FFFF {
                        first_digit = digit_count;
                    }
                    digit_count += 1;
                    last_digit = digit_count;
                }
                b'.' => {
                    if decimal_pos < 0 {
                        decimal_pos = digit_count;
                    }
                }
                b',' => {
                    if digit_count > 0 && decimal_pos < 0 {
                        if thousand_pos >= 0 {
                            if thousand_pos == digit_count {
                                thousand_count += 1;
                                continue;
                            }
                            thousand_seps = true;
                        }
                        thousand_pos = digit_count;
                        thousand_count = 1;
                    }
                }
                b'%' => scale_adjust += 2,
                0xE2 if format[src - 1..].starts_with(PER_MILLE) => {
                    scale_adjust += 3;
                    src += PER_MILLE.len() - 1;
                }
                b'\'' | b'"' => {
                    while src < format.len() && format[src] != 0 {
                        let c = format[src];
                        src += 1;
                        if c == ch {
                            break;
                        }
                    }
                }
                b'\\' => {
                    if src < format.len() && format[src] != 0 {
                        src += char_len(format, src);
                    }
                }
                b'E' | b'e'
                    if (src < format.len() && format[src] == b'0')
                        || (src + 1 < format.len()
                            && (format[src] == b'+' || format[src] == b'-')
                            && format[src + 1] == b'0') =>
                {
                    loop {
                        src += 1;
                        if !(src < format.len() && format[src] == b'0') {
                            break;
                        }
                    }
                    scientific = true;
                }
                _ => {}
            }
        }

        if decimal_pos < 0 {
            decimal_pos = digit_count;
        }

        if thousand_pos >= 0 {
            if thousand_pos == decimal_pos {
                scale_adjust -= thousand_count * 3;
            } else {
                thousand_seps = true;
            }
        }

        if number.dig(0) != 0 {
            number.scale = number.scale.saturating_add(scale_adjust);
            let pos = if scientific {
                digit_count
            } else {
                number.scale.saturating_add(digit_count).saturating_sub(decimal_pos)
            };
            number.round(pos, false);
            if number.dig(0) == 0 {
                let zero_section = find_section(format, 2);
                if zero_section != section {
                    section = zero_section;
                    continue;
                }
            }
        } else {
            if number.kind != NumberBufferKind::FloatingPoint {
                number.is_negative = false;
            }
            number.scale = 0;
        }
        break;
    }

    first_digit = if first_digit < decimal_pos { decimal_pos - first_digit } else { 0 };
    last_digit = if last_digit > decimal_pos { decimal_pos - last_digit } else { 0 };
    let mut dig_pos: i32;
    let mut adjust: i32;
    if scientific {
        dig_pos = decimal_pos;
        adjust = 0;
    } else {
        dig_pos = if number.scale > decimal_pos { number.scale } else { decimal_pos };
        adjust = number.scale - decimal_pos;
    }
    let mut src = section;

    // Precomputed positions (counted from the right of the integer part)
    // after which a group separator is written, walked from the top down.
    let mut thousands_sep_pos: Vec<i32> = Vec::new();
    if thousand_seps && !info.number_group_separator.is_empty() {
        let group_digits = &info.number_group_sizes;
        let mut group_size_index = 0usize;
        let mut group_total_size_count: i64 = 0;
        if !group_digits.is_empty() {
            group_total_size_count = i64::from(group_digits[0]);
        }
        let mut group_size = group_total_size_count;
        let total_digits = i64::from(dig_pos) + if adjust < 0 { i64::from(adjust) } else { 0 };
        let num_digits = if i64::from(first_digit) > total_digits { i64::from(first_digit) } else { total_digits };
        while num_digits > group_total_size_count {
            if group_size == 0 {
                break;
            }
            thousands_sep_pos.push(group_total_size_count as i32);
            if group_size_index < group_digits.len() - 1 {
                group_size_index += 1;
                group_size = i64::from(group_digits[group_size_index]);
            }
            group_total_size_count += group_size;
        }
    }
    let mut thousands_sep_ctr: isize = thousands_sep_pos.len() as isize - 1;

    if number.is_negative && section == 0 && number.scale != 0 && !has_negative_section(format) {
        out.push_str(&info.negative_sign);
    }

    let mut decimal_written = false;
    let digits_len = number.digits_count;
    let mut cur_index = 0usize;

    let maybe_group = |out: &mut String, dig_pos: i32, ctr: &mut isize| {
        if thousand_seps && dig_pos > 1 && *ctr >= 0 && dig_pos == thousands_sep_pos[*ctr as usize] + 1 {
            out.push_str(&info.number_group_separator);
            *ctr -= 1;
        }
    };

    while src < format.len() && format[src] != 0 && format[src] != b';' {
        let ch = format[src];
        src += 1;

        if adjust > 0 && matches!(ch, b'#' | b'0' | b'.') {
            // Write the integer digits the format has no placeholders for.
            let real = (adjust as usize).min(digits_len);
            for &digit in &number.digits[..real] {
                push_byte(out, digit);
                maybe_group(out, dig_pos, &mut thousands_sep_ctr);
                dig_pos -= 1;
                adjust -= 1;
            }
            cur_index = real;
            while adjust > 0 {
                push_byte(out, b'0');
                maybe_group(out, dig_pos, &mut thousands_sep_ctr);
                dig_pos -= 1;
                adjust -= 1;
            }
        }

        match ch {
            b'#' | b'0' => {
                let c = if adjust < 0 {
                    adjust += 1;
                    if dig_pos <= first_digit { b'0' } else { 0 }
                } else if cur_index < digits_len {
                    let d = number.digits[cur_index];
                    cur_index += 1;
                    d
                } else if dig_pos > last_digit {
                    b'0'
                } else {
                    0
                };
                if c != 0 {
                    push_byte(out, c);
                    maybe_group(out, dig_pos, &mut thousands_sep_ctr);
                }
                dig_pos -= 1;
            }
            b'.' => {
                if dig_pos != 0 || decimal_written {
                    // Repeated decimal points are not echoed.
                    continue;
                }
                if last_digit < 0 || (decimal_pos < digit_count && cur_index < digits_len) {
                    out.push_str(&info.number_decimal_separator);
                    decimal_written = true;
                }
            }
            0xE2 if format[src - 1..].starts_with(PER_MILLE) => {
                out.push_str(&info.per_mille_symbol);
                src += PER_MILLE.len() - 1;
            }
            b'%' => out.push_str(&info.percent_symbol),
            b',' => {}
            b'\'' | b'"' => {
                let begin = src;
                while src < format.len() && format[src] != 0 && format[src] != ch {
                    src += 1;
                }
                out.push_str(&format_str[begin..src]);
                if src < format.len() && format[src] != 0 {
                    src += 1;
                }
            }
            b'\\' => {
                if src < format.len() && format[src] != 0 {
                    src += push_char_at(out, format_str, src);
                }
            }
            b'E' | b'e' => {
                let mut positive_sign = false;
                let mut i = 0i32;
                if scientific {
                    let exponent_char = format.get(src).copied().unwrap_or(0);
                    let exponent_next = format.get(src + 1).copied().unwrap_or(0);
                    if exponent_char == b'0' {
                        i += 1;
                    } else if matches!(exponent_char, b'+' | b'-') && exponent_next == b'0' {
                        positive_sign = exponent_char == b'+';
                    } else {
                        push_byte(out, ch);
                        continue;
                    }
                    loop {
                        src += 1;
                        if !(src < format.len() && format[src] == b'0') {
                            break;
                        }
                        i += 1;
                    }
                    if i > 10 {
                        i = 10;
                    }
                    let exp = if number.dig(0) == 0 { 0 } else { number.scale - decimal_pos };
                    format_exponent(out, info, exp, ch, i, positive_sign);
                    scientific = false;
                } else {
                    push_byte(out, ch);
                    if src < format.len() {
                        if matches!(format[src], b'+' | b'-') {
                            push_byte(out, format[src]);
                            src += 1;
                        }
                        while src < format.len() && format[src] == b'0' {
                            push_byte(out, b'0');
                            src += 1;
                        }
                    }
                }
            }
            _ => {
                src += push_char_at(out, format_str, src - 1) - 1;
            }
        }
    }

    if number.is_negative && section == 0 && number.scale == 0 && out.len() > start_len && !has_negative_section(format)
    {
        out.insert_str(start_len, &info.negative_sign);
    }
}

/// A fixed-size `fmt::Write` sink, so float digit generation never
/// allocates.
pub(crate) struct StackWriter<const N: usize> {
    pub buf: [u8; N],
    pub len: usize,
}

impl<const N: usize> StackWriter<N> {
    pub fn new() -> Self {
        Self { buf: [0; N], len: 0 }
    }
    pub fn as_bytes(&self) -> &[u8] {
        &self.buf[..self.len]
    }
}

impl<const N: usize> std::fmt::Write for StackWriter<N> {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        let end = self.len + s.len();
        if end > N {
            return Err(std::fmt::Error);
        }
        self.buf[self.len..end].copy_from_slice(s.as_bytes());
        self.len = end;
        Ok(())
    }
}

/// Writes `value`'s decimal digits into `number` the way .NET's Dragon4 and
/// Grisu do, using the correctly rounded output of Rust's formatter:
///
/// * `precision == -1`: the shortest digits that round-trip;
/// * `is_significant_digits`: `precision` significant digits;
/// * otherwise: `precision` digits after the decimal point.
///
/// Ties round to even, as in .NET's standard formats.
pub(crate) fn float_to_number<F: FloatDigits>(
    value: F,
    precision: i32,
    is_significant_digits: bool,
    number: &mut NumberBuffer<'_>,
) {
    // Exact expansions of f64 have at most 767 significant digits and 1074
    // fractional digits; requesting more only adds zeros, which the
    // formatters pad themselves.
    const MAX_SIGNIFICANT: i32 = 800;
    const MAX_FRACTIONAL: i32 = 1100;
    let mut text = StackWriter::<1536>::new();
    let abs = value.abs_value();
    let written = if precision == -1 {
        write!(text, "{abs:e}")
    } else if is_significant_digits {
        write!(text, "{:.*e}", (precision.clamp(1, MAX_SIGNIFICANT) - 1) as usize, abs)
    } else {
        write!(text, "{:.*}", precision.clamp(0, MAX_FRACTIONAL) as usize, abs)
    };
    debug_assert!(written.is_ok());

    // Parse "d.ddde±x" or "ddd.ddd" into digits and a decimal exponent.
    let bytes = text.as_bytes();
    let (mantissa, exponent) = match bytes.iter().position(|&b| b == b'e') {
        Some(e) => {
            let exp = std::str::from_utf8(&bytes[e + 1..]).ok().and_then(|s| s.parse::<i32>().ok()).unwrap_or(0);
            (&bytes[..e], exp)
        }
        None => (bytes, 0),
    };
    let int_len = mantissa.iter().position(|&b| b == b'.').unwrap_or(mantissa.len()) as i32;

    let mut scale = int_len + exponent;
    let mut n = 0usize;
    let mut leading = true;
    for &b in mantissa {
        if b == b'.' {
            continue;
        }
        if leading {
            if b == b'0' {
                scale -= 1;
                continue;
            }
            leading = false;
        }
        if n < number.digits.len() - 1 {
            number.digits[n] = b;
            n += 1;
        }
    }
    number.digits[n] = 0;
    number.digits_count = n;
    number.scale = if n == 0 { 0 } else { scale };
    number.trim_trailing_zeros();
}

/// The per-type facts float formatting and parsing need.
#[doc(hidden)]
pub trait FloatDigits: Copy + std::fmt::LowerExp + std::fmt::Display {
    /// `MaxPrecisionCustomFormat`: digits generated for custom formats.
    const MAX_PRECISION_CUSTOM_FORMAT: i32;
    /// `MaxRoundTripDigits`
    const MAX_ROUND_TRIP_DIGITS: i32;
    /// Explicit mantissa bits (52 or 23).
    const DENORMAL_MANTISSA_BITS: u32;
    fn abs_value(self) -> Self;
    fn is_finite_value(self) -> bool;
    fn is_nan_value(self) -> bool;
    fn is_negative_value(self) -> bool;
    fn is_zero_value(self) -> bool;
    /// `ExtractFractionAndBiasedExponent`: `|value| = fraction × 2^exponent`.
    fn fraction_and_exponent(self) -> (u64, i32);
}

impl FloatDigits for f64 {
    const MAX_PRECISION_CUSTOM_FORMAT: i32 = 15;
    const MAX_ROUND_TRIP_DIGITS: i32 = 17;
    const DENORMAL_MANTISSA_BITS: u32 = 52;
    fn abs_value(self) -> Self {
        self.abs()
    }
    fn is_finite_value(self) -> bool {
        self.is_finite()
    }
    fn is_nan_value(self) -> bool {
        self.is_nan()
    }
    fn is_negative_value(self) -> bool {
        self.is_sign_negative()
    }
    fn is_zero_value(self) -> bool {
        self == 0.0
    }
    fn fraction_and_exponent(self) -> (u64, i32) {
        let bits = self.to_bits();
        let fraction = bits & ((1 << 52) - 1);
        let biased = ((bits >> 52) & 0x7FF) as i32;
        if biased != 0 { (fraction | (1 << 52), biased - 1075) } else { (fraction, -1074) }
    }
}

impl FloatDigits for f32 {
    const MAX_PRECISION_CUSTOM_FORMAT: i32 = 7;
    const MAX_ROUND_TRIP_DIGITS: i32 = 9;
    const DENORMAL_MANTISSA_BITS: u32 = 23;
    fn abs_value(self) -> Self {
        self.abs()
    }
    fn is_finite_value(self) -> bool {
        self.is_finite()
    }
    fn is_nan_value(self) -> bool {
        self.is_nan()
    }
    fn is_negative_value(self) -> bool {
        self.is_sign_negative()
    }
    fn is_zero_value(self) -> bool {
        self == 0.0
    }
    fn fraction_and_exponent(self) -> (u64, i32) {
        let bits = self.to_bits();
        let fraction = u64::from(bits & ((1 << 23) - 1));
        let biased = ((bits >> 23) & 0xFF) as i32;
        if biased != 0 { (fraction | (1 << 23), biased - 150) } else { (fraction, -149) }
    }
}

/// `GetFloatingPointMaxDigitsAndPrecision`: maps a standard format to the
/// digit-generation request. Returns `(n_max_digits, is_significant_digits)`.
fn float_max_digits_and_precision(fmt: u8, precision: &mut i32, info: &NumberFormatInfo) -> Result<(i32, bool)> {
    if fmt == 0 {
        return Ok((*precision, true));
    }
    let max_digits = *precision;
    match fmt | 0x20 {
        b'g' => {
            if *precision == 0 {
                *precision = -1;
                return Ok((0, true));
            }
            Ok((*precision, true))
        }
        b'c' => {
            if *precision == -1 {
                *precision = info.currency_decimal_digits as i32;
            }
            Ok((max_digits, false))
        }
        b'e' => {
            if *precision == -1 {
                *precision = DEFAULT_PRECISION_EXPONENTIAL_FORMAT;
            }
            *precision = precision.saturating_add(1);
            Ok((max_digits, true))
        }
        b'f' | b'n' => {
            if *precision == -1 {
                *precision = info.number_decimal_digits as i32;
            }
            Ok((max_digits, false))
        }
        b'p' => {
            if *precision == -1 {
                *precision = info.percent_decimal_digits as i32;
            }
            *precision = precision.saturating_add(2);
            Ok((max_digits, false))
        }
        b'r' => {
            *precision = -1;
            Ok((max_digits, true))
        }
        _ => Err(bad_format_specifier()),
    }
}

/// `Number.FormatFloat`: `double`/`float` `ToString(format, provider)`.
pub(crate) fn format_float<F: FloatDigits>(
    out: &mut String,
    value: F,
    format: &str,
    info: &NumberFormatInfo,
) -> Result<()> {
    if !value.is_finite_value() {
        out.push_str(if value.is_nan_value() {
            &info.nan_symbol
        } else if value.is_negative_value() {
            &info.negative_infinity_symbol
        } else {
            &info.positive_infinity_symbol
        });
        return Ok(());
    }

    let (fmt, mut precision) = parse_format_specifier(format)?;

    if fmt | 0x20 == b'x' {
        format_float_as_hex(out, value, fmt, precision, info);
        return Ok(());
    }

    if fmt == 0 {
        precision = F::MAX_PRECISION_CUSTOM_FORMAT;
    }

    let mut storage = [0u8; 800];
    let mut number = NumberBuffer::new(NumberBufferKind::FloatingPoint, &mut storage);
    number.is_negative = value.is_negative_value();

    let (mut n_max_digits, is_significant_digits) = float_max_digits_and_precision(fmt, &mut precision, info)?;

    if !value.is_zero_value() {
        float_to_number(value, precision, is_significant_digits, &mut number);
    }

    if fmt != 0 {
        if precision == -1 {
            // Shortest round-trip: format "pretty" values such as -60 without
            // switching to scientific notation.
            n_max_digits = (number.digits_count as i32).max(F::MAX_ROUND_TRIP_DIGITS);
        }
        number_to_string(out, &mut number, fmt, n_max_digits, info)
    } else {
        number_to_string_format(out, &mut number, format, info);
        Ok(())
    }
}

/// `FormatFloatingPointAsHex`: the `X`/`x` format of `double`/`float`
/// (IEEE 754 hexadecimal significand and binary exponent, e.g. `0X1.8P+1`).
fn format_float_as_hex<F: FloatDigits>(out: &mut String, value: F, fmt: u8, precision: i32, info: &NumberFormatInfo) {
    let upper = fmt == b'X';
    if value.is_negative_value() {
        out.push_str(&info.negative_sign);
    }
    push_byte(out, b'0');
    push_byte(out, fmt);

    let (mut fraction, mut exponent) = value.fraction_and_exponent();
    let p = if upper { b'P' } else { b'p' };

    if fraction == 0 {
        push_byte(out, b'0');
        if precision > 0 {
            out.push_str(&info.number_decimal_separator);
            push_zeros(out, precision as usize);
        }
        push_byte(out, p);
        out.push_str(&info.positive_sign);
        push_byte(out, b'0');
        return;
    }

    let mantissa_bits = F::DENORMAL_MANTISSA_BITS;
    if fraction < (1u64 << mantissa_bits) {
        // Subnormal: normalise the leading one into the implicit bit.
        let lz = fraction.leading_zeros() as i32 - (63 - mantissa_bits as i32);
        fraction <<= lz;
        exponent -= lz;
    }

    let mut actual_exponent = exponent + mantissa_bits as i32;
    let mut significand_bits = fraction & ((1u64 << mantissa_bits) - 1);
    let mut leading_digit = 1u8;
    let default_hex_digits = mantissa_bits.div_ceil(4) as i32;

    if precision == 0 {
        let half = 1u64 << (mantissa_bits - 1);
        if significand_bits > half || (significand_bits == half && leading_digit & 1 != 0) {
            leading_digit += 1;
        }
        significand_bits = 0;
    }

    push_byte(out, b'0' + leading_digit);
    let hex = |nibble: u64| -> u8 {
        let n = nibble as u8;
        match n {
            0..=9 => b'0' + n,
            _ if upper => b'A' + n - 10,
            _ => b'a' + n - 10,
        }
    };

    if precision > 0 {
        let mut shifted = significand_bits << (64 - mantissa_bits);
        if precision < default_hex_digits {
            let bits_to_keep = precision as u32 * 4;
            let bits_to_discard = mantissa_bits - bits_to_keep;
            let round_bit = 1u64 << (bits_to_discard - 1);
            let discarded = significand_bits & ((1u64 << bits_to_discard) - 1);
            let round_up =
                discarded > round_bit || (discarded == round_bit && (significand_bits >> bits_to_discard) & 1 != 0);
            if round_up {
                significand_bits = (significand_bits >> bits_to_discard) + 1;
                if significand_bits >= (1u64 << bits_to_keep) {
                    significand_bits = 0;
                    actual_exponent += 1;
                }
            } else {
                significand_bits >>= bits_to_discard;
            }
            shifted = if bits_to_keep == 0 { 0 } else { significand_bits << (64 - bits_to_keep) };
        }
        out.push_str(&info.number_decimal_separator);
        let real_digits = precision.min(default_hex_digits);
        for _ in 0..real_digits {
            push_byte(out, hex(shifted >> 60));
            shifted <<= 4;
        }
        if precision > real_digits {
            push_zeros(out, (precision - real_digits) as usize);
        }
    } else if precision < 0 && significand_bits != 0 {
        // Default precision: the significant hex digits, trailing zeros trimmed.
        let padding_bits = default_hex_digits as u32 * 4 - mantissa_bits;
        let nibble_aligned = significand_bits << padding_bits;
        let trimmed = default_hex_digits - (nibble_aligned.trailing_zeros() / 4) as i32;
        if trimmed > 0 {
            out.push_str(&info.number_decimal_separator);
            let mut shifted = significand_bits << (64 - mantissa_bits);
            for _ in 0..trimmed {
                push_byte(out, hex(shifted >> 60));
                shifted <<= 4;
            }
        }
    }

    push_byte(out, p);
    if actual_exponent >= 0 {
        out.push_str(&info.positive_sign);
    } else {
        out.push_str(&info.negative_sign);
    }
    push_u128_digits(out, u128::from(actual_exponent.unsigned_abs()), 1);
}

/// `Number.FormatInt32/Int64/Int128/...`: integer `ToString(format, provider)`.
///
/// `magnitude` is `|value|`, `bits` the two's-complement bit pattern masked
/// to the type's width (for `X` and `B`).
pub(crate) fn format_integer(
    out: &mut String,
    is_negative: bool,
    magnitude: u128,
    bits: u128,
    format: &str,
    info: &NumberFormatInfo,
) -> Result<()> {
    if format.is_empty() {
        if is_negative {
            out.push_str(&info.negative_sign);
        }
        push_u128_digits(out, magnitude, 1);
        return Ok(());
    }

    let (fmt, digits) = parse_format_specifier(format)?;
    let fmt_upper = fmt & 0xDF;
    if if fmt_upper == b'G' { digits < 1 } else { fmt_upper == b'D' } {
        if is_negative {
            out.push_str(&info.negative_sign);
        }
        push_u128_digits(out, magnitude, digits);
        Ok(())
    } else if fmt_upper == b'X' {
        push_radix_digits(out, bits, 4, fmt == b'X', digits);
        Ok(())
    } else if fmt_upper == b'B' {
        push_radix_digits(out, bits, 1, true, digits);
        Ok(())
    } else {
        let mut storage = [0u8; 41];
        let mut number = NumberBuffer::new(NumberBufferKind::Integer, &mut storage);
        number.set_u128(magnitude);
        number.is_negative = is_negative;
        if fmt != 0 {
            number_to_string(out, &mut number, fmt, digits, info)
        } else {
            number_to_string_format(out, &mut number, format, info);
            Ok(())
        }
    }
}
