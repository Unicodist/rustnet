//! Floats as `Utf8JsonWriter` writes them.

/// The digits of a float, as the shortest text that identifies it.
pub(crate) trait Float: zmij::Float + Copy + PartialEq + Default {
    /// Exponents from this one on are written as `1E+17`.
    const MAX_PLAIN_EXPONENT: i32;

    fn is_finite(self) -> bool;
    /// `"NaN"`, `"Infinity"` or `"-Infinity"`
    fn name(self) -> &'static str;
}

macro_rules! floats {
    ($($t:ident: $exponent:literal;)*) => {$(
        impl Float for $t {
            const MAX_PLAIN_EXPONENT: i32 = $exponent;

            fn is_finite(self) -> bool {
                $t::is_finite(self)
            }

            fn name(self) -> &'static str {
                if self.is_nan() {
                    "NaN"
                } else if self > 0.0 {
                    "Infinity"
                } else {
                    "-Infinity"
                }
            }
        }
    )*};
}

floats! {
    f32: 9;
    f64: 17;
}

/// Appends a finite float: `1.5`, `100`, `1E+20`, `1E-05`.
pub(crate) fn append_float<F: Float>(value: F, out: &mut String) {
    let mut buffer = zmij::Buffer::new();
    let text = buffer.format_finite(value);
    let unsigned = text.strip_prefix('-').unwrap_or(text);
    // Most floats look the same, but for the `.0` of whole ones. An exponent
    // is in the last five bytes, as in `e-324`.
    let has_exponent = unsigned.bytes().rev().take(5).any(|b| b == b'e');
    let is_plain = !has_exponent && !unsigned.starts_with("0.0000");
    if is_plain && unsigned.bytes().position(|b| b == b'.').unwrap_or(unsigned.len()) <= F::MAX_PLAIN_EXPONENT as usize
    {
        out.push_str(text.strip_suffix(".0").unwrap_or(text));
        return;
    }
    if unsigned.len() < text.len() {
        out.push('-');
    }
    let (number, exponent) = match unsigned.split_once(['e', 'E']) {
        Some((number, exponent)) => (number, exponent.parse().unwrap_or(0)),
        None => (unsigned, 0),
    };
    let (whole, fraction) = number.split_once('.').unwrap_or((number, ""));

    // All digits, and how many of them are before the decimal point.
    let mut digits = [0u8; 40];
    let mut len = 0;
    for &digit in whole.as_bytes().iter().chain(fraction.as_bytes()) {
        digits[len] = digit;
        len += 1;
    }
    let mut point = whole.len() as i32 + exponent;
    let zeros = digits[..len].iter().take_while(|d| **d == b'0').count();
    let digits = &digits[zeros..len];
    let digits = &digits[..digits.iter().rposition(|d| *d != b'0').map_or(0, |last| last + 1)];
    if digits.is_empty() {
        out.push('0');
        return;
    }
    point -= zeros as i32;

    let push = |out: &mut String, digits: &[u8]| out.extend(digits.iter().map(|d| char::from(*d)));
    let zero = |out: &mut String, count: i32| (0..count).for_each(|_| out.push('0'));
    let exponent = point - 1;
    if exponent >= F::MAX_PLAIN_EXPONENT || exponent < -4 {
        push(out, &digits[..1]);
        if digits.len() > 1 {
            out.push('.');
            push(out, &digits[1..]);
        }
        out.push_str(if exponent < 0 { "E-" } else { "E+" });
        let exponent = exponent.unsigned_abs();
        if exponent < 10 {
            out.push('0');
        }
        out.push_str(itoa::Buffer::new().format(exponent));
    } else if point <= 0 {
        out.push_str("0.");
        zero(out, -point);
        push(out, digits);
    } else if point as usize >= digits.len() {
        push(out, digits);
        zero(out, point - digits.len() as i32);
    } else {
        push(out, &digits[..point as usize]);
        out.push('.');
        push(out, &digits[point as usize..]);
    }
}

/// `JsonHelpers.AreEqualJsonNumbers`: whether two JSON numbers have the same
/// value, whatever their size.
pub(crate) fn are_equal(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    match (Normalized::new(a), Normalized::new(b)) {
        (Some(a), Some(b)) => a.is_negative == b.is_negative && a.exponent == b.exponent && a.digits().eq(b.digits()),
        // An exponent of more than 18 digits.
        _ => false,
    }
}

/// `0.digits * 10^exponent`, where the digits have no zeros around them.
struct Normalized<'a> {
    is_negative: bool,
    whole: &'a [u8],
    fraction: &'a [u8],
    exponent: i64,
}

impl<'a> Normalized<'a> {
    fn new(number: &'a str) -> Option<Self> {
        let (is_negative, number) = match number.strip_prefix('-') {
            Some(number) => (true, number),
            None => (false, number),
        };
        let (digits, exponent) = number.split_once(['e', 'E']).unwrap_or((number, "0"));
        let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
        let mut whole = whole.trim_start_matches('0');
        let mut fraction = fraction.trim_end_matches('0');
        let mut point = whole.len() as i64;
        if fraction.is_empty() {
            whole = whole.trim_end_matches('0');
        }
        if whole.is_empty() {
            let digits = fraction.trim_start_matches('0');
            point -= (fraction.len() - digits.len()) as i64;
            fraction = digits;
            if fraction.is_empty() {
                return Some(Self { is_negative: false, whole: b"", fraction: b"", exponent: 0 });
            }
        }
        let exponent = exponent.parse::<i64>().ok()?.checked_add(point)?;
        Some(Self { is_negative, whole: whole.as_bytes(), fraction: fraction.as_bytes(), exponent })
    }

    fn digits(&self) -> impl Iterator<Item = &'a u8> {
        self.whole.iter().chain(self.fraction)
    }
}

#[cfg(test)]
mod tests {
    use super::are_equal;

    #[test]
    fn equal_numbers() {
        for group in [
            &["0", "-0", "0.0", "0e5", "-0.00E-3", "0e99999999999999999999"][..],
            &["1", "1.0", "10e-1", "0.1e1", "0.001E+3", "1E0", "1e00000"],
            &["1200", "1.2e3", "12E+2", "1200.00", "0.0012e6"],
            &["-3.14", "-314e-2", "-0.314e1", "-3.140"],
            &["1.05", "105e-2", "0.105e1"],
            &["123456789012345678901234567890", "12345678901234567890123456789e1", "1.2345678901234567890123456789e29"],
            &["1e400", "10e399"],
            &["1e99999999999999999999"],
        ] {
            for a in group {
                assert!(group.iter().all(|b| are_equal(a, b)), "{a}");
            }
        }
        for (a, b) in [
            ("1", "-1"),
            ("1", "10"),
            ("1.05", "1.5"),
            ("0.1", "0.01"),
            ("101", "11"),
            ("0", "1"),
            ("1e99999999999999999999", "1e99999999999999999998"),
            ("9007199254740993", "9007199254740992"),
        ] {
            assert!(!are_equal(a, b) && !are_equal(b, a), "{a} {b}");
        }
    }
}
