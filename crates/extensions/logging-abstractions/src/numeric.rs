//! .NET standard numeric format strings (`N2`, `F0`, `X8`, ...) with the
//! invariant culture, and `double.ToString()`'s shortest round-trip form.

use std::fmt::{self, Write};

/// Parses a standard numeric format: one letter plus an optional precision
/// of up to three digits. Anything else is a custom format.
fn parse_standard(format: &str) -> Option<(u8, Option<usize>)> {
    let bytes = format.as_bytes();
    let (&letter, digits) = bytes.split_first()?;
    if !letter.is_ascii_alphabetic() || digits.len() > 3 || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let precision = if digits.is_empty() { None } else { std::str::from_utf8(digits).ok()?.parse().ok() };
    Some((letter, precision))
}

/// Inserts `,` group separators into a string of ASCII digits.
fn write_grouped(out: &mut dyn Write, digits: &str) -> fmt::Result {
    let first = match digits.len() % 3 {
        0 => 3.min(digits.len()),
        n => n,
    };
    out.write_str(&digits[..first])?;
    let mut i = first;
    while i < digits.len() {
        out.write_char(',')?;
        out.write_str(&digits[i..i + 3])?;
        i += 3;
    }
    Ok(())
}

/// Writes a non-negative fixed-point number `int.frac` with the pattern for
/// `letter` (`F`, `N`, `P`, `C`), applying the sign pattern.
fn write_fixed_pattern(out: &mut dyn Write, negative: bool, fixed: &str, letter: u8) -> fmt::Result {
    let (int_part, frac_part) = match fixed.find('.') {
        Some(i) => (&fixed[..i], &fixed[i + 1..]),
        None => (fixed, ""),
    };
    let body = |out: &mut dyn Write, grouped: bool| -> fmt::Result {
        if grouped {
            write_grouped(out, int_part)?;
        } else {
            out.write_str(int_part)?;
        }
        if !frac_part.is_empty() {
            out.write_char('.')?;
            out.write_str(frac_part)?;
        }
        Ok(())
    };
    match letter {
        b'F' => {
            if negative {
                out.write_char('-')?;
            }
            body(out, false)
        }
        b'N' => {
            if negative {
                out.write_char('-')?;
            }
            body(out, true)
        }
        // Invariant culture: PercentPositivePattern 0 ("n %"), PercentNegativePattern 0 ("-n %").
        b'P' => {
            if negative {
                out.write_char('-')?;
            }
            body(out, true)?;
            out.write_str(" %")
        }
        // Invariant culture: CurrencyPositivePattern 0 ("¤n"), CurrencyNegativePattern 0 ("(¤n)").
        b'C' => {
            if negative {
                out.write_char('(')?;
            }
            out.write_char('¤')?;
            body(out, true)?;
            if negative {
                out.write_char(')')?;
            }
            Ok(())
        }
        _ => unreachable!("fixed patterns are F, N, P and C"),
    }
}

/// Whether a fixed-point string (`"0.00"`) is all zeros, so the sign is dropped.
fn is_zero(fixed: &str) -> bool {
    fixed.bytes().all(|b| b == b'0' || b == b'.')
}

/// Splits Rust's `{:e}` output (`"-1.2345e-7"`) into sign, digits without
/// the point and decimal exponent.
fn split_exponential(s: &str) -> (bool, String, i32) {
    let (negative, s) = match s.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, s),
    };
    let (mantissa, exponent) = s.split_once('e').unwrap_or((s, "0"));
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    (negative, digits, exponent.parse().unwrap_or(0))
}

/// Writes `d.ddd` followed by the exponent.
fn write_scientific(
    out: &mut dyn Write,
    negative: bool,
    digits: &str,
    exponent: i32,
    e: char,
    min_exponent_digits: usize,
) -> fmt::Result {
    if negative {
        out.write_char('-')?;
    }
    out.write_str(&digits[..1])?;
    if digits.len() > 1 {
        out.write_char('.')?;
        out.write_str(&digits[1..])?;
    }
    out.write_char(e)?;
    out.write_char(if exponent < 0 { '-' } else { '+' })?;
    write!(out, "{:0width$}", exponent.unsigned_abs(), width = min_exponent_digits)
}

/// .NET's general (`G`) layout of significant `digits` with decimal
/// `exponent`: fixed-point unless the exponent is at least `max_digits` or
/// below -4, then `d.dddE+XX`. Trailing zeros are dropped.
fn write_general(
    out: &mut dyn Write,
    negative: bool,
    digits: &str,
    exponent: i32,
    max_digits: usize,
    e: char,
) -> fmt::Result {
    let digits = digits.trim_end_matches('0');
    let digits = if digits.is_empty() { "0" } else { digits };
    if digits == "0" {
        return out.write_str(if negative { "-0" } else { "0" });
    }
    let scale = exponent + 1;
    if scale > max_digits as i32 || scale < -3 {
        return write_scientific(out, negative, digits, exponent, e, 2);
    }
    if negative {
        out.write_char('-')?;
    }
    if scale <= 0 {
        out.write_str("0.")?;
        for _ in 0..-scale {
            out.write_char('0')?;
        }
        out.write_str(digits)
    } else {
        let scale = scale as usize;
        if digits.len() <= scale {
            out.write_str(digits)?;
            for _ in digits.len()..scale {
                out.write_char('0')?;
            }
            Ok(())
        } else {
            out.write_str(&digits[..scale])?;
            out.write_char('.')?;
            out.write_str(&digits[scale..])
        }
    }
}

/// `double.ToString()` / `float.ToString()`: the shortest string that
/// round-trips, laid out like .NET (`1E+15`, `1E-05`, `NaN`, `∞`).
pub(crate) fn write_round_trip(out: &mut dyn Write, value: f64, is_f32: bool) -> fmt::Result {
    if value.is_nan() {
        return out.write_str("NaN");
    }
    if value.is_infinite() {
        return out.write_str(if value < 0.0 { "-∞" } else { "∞" });
    }
    let s = if is_f32 { format!("{:e}", value as f32) } else { format!("{value:e}") };
    let (negative, digits, exponent) = split_exponential(&s);
    let precision = if is_f32 { 7 } else { 15 };
    write_general(out, negative, &digits, exponent, precision.max(digits.len()), 'E')
}

/// Formats a float with a standard numeric format. Returns `Ok(false)` for
/// formats a float does not support (`D`, `X`) and custom formats.
pub(crate) fn write_float(out: &mut dyn Write, value: f64, is_f32: bool, format: &str) -> Result<bool, fmt::Error> {
    let Some((letter, precision)) = parse_standard(format) else { return Ok(false) };
    let upper = letter.to_ascii_uppercase();
    if !matches!(upper, b'C' | b'E' | b'F' | b'G' | b'N' | b'P' | b'R') {
        return Ok(false);
    }
    if value.is_nan() {
        out.write_str("NaN")?;
        return Ok(true);
    }
    if value.is_infinite() {
        out.write_str(if value < 0.0 { "-∞" } else { "∞" })?;
        return Ok(true);
    }
    let negative = value.is_sign_negative();
    let abs = value.abs();
    match upper {
        b'R' => write_round_trip(out, value, is_f32)?,
        b'G' => match precision {
            None | Some(0) => write_round_trip(out, value, is_f32)?,
            Some(p) => {
                let s = format!("{:.*e}", p - 1, abs);
                let (_, digits, exponent) = split_exponential(&s);
                let e = if letter == b'g' { 'e' } else { 'E' };
                write_general(out, negative, &digits, exponent, p, e)?;
            }
        },
        b'E' => {
            let s = format!("{:.*e}", precision.unwrap_or(6), abs);
            let (_, digits, exponent) = split_exponential(&s);
            let e = if letter == b'e' { 'e' } else { 'E' };
            write_scientific(out, negative, &digits, exponent, e, 3)?;
        }
        b'P' => {
            // Shift the exact decimal expansion instead of multiplying by 100.
            let p = precision.unwrap_or(2);
            let s = format!("{:.*}", p + 2, abs);
            let fixed = shift_point_right_2(&s);
            write_fixed_pattern(out, negative && !is_zero(&fixed), &fixed, b'P')?;
        }
        _ => {
            let fixed = format!("{:.*}", precision.unwrap_or(2), abs);
            write_fixed_pattern(out, negative && !is_zero(&fixed), &fixed, upper)?;
        }
    }
    Ok(true)
}

/// `"0.12345"` → `"12.345"` (multiplies a fixed-point string by 100).
fn shift_point_right_2(s: &str) -> String {
    let (int_part, frac) = s.split_once('.').unwrap_or((s, ""));
    let mut digits = String::with_capacity(s.len());
    digits.push_str(int_part);
    digits.push_str(&frac[..2.min(frac.len())]);
    for _ in frac.len()..2 {
        digits.push('0');
    }
    let trimmed = digits.trim_start_matches('0');
    let mut result = if trimmed.is_empty() { "0".to_owned() } else { trimmed.to_owned() };
    if frac.len() > 2 {
        result.push('.');
        result.push_str(&frac[2..]);
    }
    result
}

/// Formats an integer with a standard numeric format. `bits` is the width
/// used for the two's complement of negative numbers in `X`. Returns
/// `Ok(false)` for `R` and custom formats.
pub(crate) fn write_integer(out: &mut dyn Write, value: i128, bits: u32, format: &str) -> Result<bool, fmt::Error> {
    let Some((letter, precision)) = parse_standard(format) else { return Ok(false) };
    let negative = value < 0;
    let abs = value.unsigned_abs();
    match letter.to_ascii_uppercase() {
        b'D' => {
            if negative {
                out.write_char('-')?;
            }
            write!(out, "{:0width$}", abs, width = precision.unwrap_or(0))?;
        }
        b'X' => {
            let raw = if negative {
                (value as u128) & if bits >= 128 { u128::MAX } else { (1u128 << bits) - 1 }
            } else {
                abs
            };
            let width = precision.unwrap_or(0);
            if letter == b'x' {
                write!(out, "{raw:0width$x}")?;
            } else {
                write!(out, "{raw:0width$X}")?;
            }
        }
        b'G' => match precision {
            None | Some(0) => write!(out, "{value}")?,
            Some(p) => {
                let digits = abs.to_string();
                let (digits, exponent) = round_digits(&digits, p);
                let e = if letter == b'g' { 'e' } else { 'E' };
                write_general(out, negative, &digits, exponent, p, e)?;
            }
        },
        b'E' => {
            let p = precision.unwrap_or(6);
            let digits = abs.to_string();
            let (mut digits, exponent) = round_digits(&digits, p + 1);
            while digits.len() < p + 1 {
                digits.push('0');
            }
            let e = if letter == b'e' { 'e' } else { 'E' };
            write_scientific(out, negative, &digits, exponent, e, 3)?;
        }
        upper @ (b'F' | b'N' | b'C') => {
            let mut fixed = abs.to_string();
            let p = precision.unwrap_or(2);
            if p > 0 {
                fixed.push('.');
                fixed.extend(std::iter::repeat_n('0', p));
            }
            write_fixed_pattern(out, negative, &fixed, upper)?;
        }
        b'P' => {
            let mut fixed = abs.to_string();
            if fixed != "0" {
                fixed.push_str("00");
            }
            let p = precision.unwrap_or(2);
            if p > 0 {
                fixed.push('.');
                fixed.extend(std::iter::repeat_n('0', p));
            }
            write_fixed_pattern(out, negative, &fixed, b'P')?;
        }
        _ => return Ok(false),
    }
    Ok(true)
}

/// Rounds a digit string (no sign, no point) to `n` significant digits,
/// half away from zero (exact for integers). Returns the digits and the
/// decimal exponent of the first one.
fn round_digits(digits: &str, n: usize) -> (String, i32) {
    let mut exponent = digits.len() as i32 - 1;
    if digits.len() <= n {
        return (digits.to_owned(), exponent);
    }
    let mut kept: Vec<u8> = digits.as_bytes()[..n].to_vec();
    if digits.as_bytes()[n] >= b'5' {
        let mut i = n;
        loop {
            if i == 0 {
                kept.insert(0, b'1');
                kept.pop();
                exponent += 1;
                break;
            }
            i -= 1;
            if kept[i] == b'9' {
                kept[i] = b'0';
            } else {
                kept[i] += 1;
                break;
            }
        }
    }
    (String::from_utf8(kept).expect("ASCII digits"), exponent)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(value: f64, format: &str) -> String {
        let mut s = String::new();
        assert!(write_float(&mut s, value, false, format).unwrap(), "{format} unsupported");
        s
    }

    fn i(value: i128, format: &str) -> String {
        let mut s = String::new();
        assert!(write_integer(&mut s, value, 32, format).unwrap(), "{format} unsupported");
        s
    }

    fn rt(value: f64) -> String {
        let mut s = String::new();
        write_round_trip(&mut s, value, false).unwrap();
        s
    }

    #[test]
    fn round_trip_matches_dotnet() {
        assert_eq!(rt(1.5), "1.5");
        assert_eq!(rt(1.0), "1");
        assert_eq!(rt(-0.0), "-0");
        assert_eq!(rt(0.1), "0.1");
        assert_eq!(rt(1e15), "1E+15");
        assert_eq!(rt(123456789012345.0), "123456789012345");
        assert_eq!(rt(1.2345678901234568e20), "1.2345678901234568E+20");
        assert_eq!(rt(0.0001), "0.0001");
        assert_eq!(rt(0.00001), "1E-05");
        assert_eq!(rt(f64::NAN), "NaN");
        assert_eq!(rt(f64::NEG_INFINITY), "-∞");
        let mut s = String::new();
        write_round_trip(&mut s, 0.1f32 as f64, true).unwrap();
        assert_eq!(s, "0.1");
        s.clear();
        write_round_trip(&mut s, 1e7f32 as f64, true).unwrap();
        assert_eq!(s, "1E+07");
    }

    #[test]
    fn float_standard_formats() {
        assert_eq!(f(1234.5678, "F2"), "1234.57");
        assert_eq!(f(1234.5678, "N2"), "1,234.57");
        assert_eq!(f(1234567.5, "N0"), "1,234,568");
        assert_eq!(f(-1234.5, "N"), "-1,234.50");
        assert_eq!(f(0.1234, "P"), "12.34 %");
        assert_eq!(f(0.5, "P0"), "50 %");
        assert_eq!(f(1234.5678, "C"), "¤1,234.57");
        assert_eq!(f(-1234.5678, "C"), "(¤1,234.57)");
        assert_eq!(f(1234.5678, "E"), "1.234568E+003");
        assert_eq!(f(1234.5678, "e2"), "1.23e+003");
        assert_eq!(f(0.000123, "E1"), "1.2E-004");
        assert_eq!(f(1234.5678, "G3"), "1.23E+03");
        assert_eq!(f(1234.5678, "G6"), "1234.57");
        assert_eq!(f(0.5, "G"), "0.5");
        assert_eq!(f(-0.001, "F2"), "0.00");
        assert_eq!(f(f64::INFINITY, "F2"), "∞");
        let mut s = String::new();
        assert!(!write_float(&mut s, 1.0, false, "X").unwrap());
        assert!(!write_float(&mut s, 1.0, false, "0.00").unwrap());
    }

    #[test]
    fn integer_standard_formats() {
        assert_eq!(i(42, "D5"), "00042");
        assert_eq!(i(-42, "D5"), "-00042");
        assert_eq!(i(255, "X"), "FF");
        assert_eq!(i(255, "x4"), "00ff");
        assert_eq!(i(-1, "X"), "FFFFFFFF");
        assert_eq!(i(1234567, "N0"), "1,234,567");
        assert_eq!(i(1234567, "N"), "1,234,567.00");
        assert_eq!(i(-5, "F1"), "-5.0");
        assert_eq!(i(5, "P"), "500.00 %");
        assert_eq!(i(0, "P0"), "0 %");
        assert_eq!(i(12345, "E2"), "1.23E+004");
        assert_eq!(i(12355, "G3"), "1.24E+04");
        assert_eq!(i(999, "G2"), "1E+03");
        assert_eq!(i(12345, "G"), "12345");
        assert_eq!(i(123, "G5"), "123");
        assert_eq!(i(-9, "C0"), "(¤9)");
        let mut s = String::new();
        assert!(!write_integer(&mut s, 1, 32, "R").unwrap());
        assert!(!write_integer(&mut s, 1, 32, "#,##0").unwrap());
    }
}
