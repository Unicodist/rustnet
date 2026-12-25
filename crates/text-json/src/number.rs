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
