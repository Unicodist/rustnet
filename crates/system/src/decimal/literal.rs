//! The `decimal!` macro, C#'s `m` literal suffix.

use super::{Decimal, MAX_MANTISSA, MAX_SCALE};

/// A [`Decimal`](crate::Decimal) literal, like C#'s `19.99m`.
///
/// It is evaluated and checked at compile time and can be used in constants.
/// Trailing zeros count, as in C#: `decimal!(1.50)` prints as `1.50`. Digits
/// beyond the 28 or 29 that fit are rounded half to even.
///
/// ```
/// use rustnet_system::{Decimal, decimal};
///
/// const VAT: Decimal = decimal!(0.21);
/// assert_eq!(decimal!(100) * (1 + VAT), decimal!(121));
/// assert_eq!(decimal!(-1_000.50).to_string(), "-1000.50");
/// assert_eq!(decimal!(1.5e3), decimal!(1500));
/// ```
///
/// A number out of range doesn't compile, nor does anything but a number:
///
/// ```compile_fail
/// let too_large = rustnet_system::decimal!(79228162514264337593543950336);
/// ```
#[macro_export]
macro_rules! decimal {
    ($value:literal) => {
        $crate::decimal!(@text ::core::stringify!($value))
    };
    (- $value:literal) => {
        $crate::decimal!(@text ::core::concat!("-", ::core::stringify!($value)))
    };
    // A named constant is checked even where the value is never used.
    (@text $text:expr) => {{
        const VALUE: $crate::Decimal = $crate::Decimal::__from_literal($text);
        VALUE
    }};
}

impl Decimal {
    /// Parses the text of a Rust number literal, with an optional sign.
    #[doc(hidden)]
    pub const fn __from_literal(text: &str) -> Self {
        let text = text.as_bytes();
        let negative = !text.is_empty() && text[0] == b'-';
        let start = negative as usize;

        // Find the exponent and count the digits before the point first: they
        // say which digits fit.
        let mut end = start;
        let mut whole_digits = 0;
        let mut seen_point = false;
        while end < text.len() && !matches!(text[end], b'e' | b'E') {
            seen_point |= text[end] == b'.';
            whole_digits += (!seen_point && text[end] != b'_') as i32;
            end += 1;
        }
        let exponent = if end < text.len() { exponent(text, end + 1) } else { 0 };

        let mut mantissa: u128 = 0;
        let mut scale: u32 = 0;
        // The decimal place of the last digit read: 1 for tenths, 0 for ones.
        let mut place = -whole_digits - exponent;
        seen_point = false;
        let mut seen_digit = false;
        let mut full = false;
        let mut first_dropped = 0;
        let mut sticky = false;
        let mut i = start;
        while i < end {
            let c = text[i];
            i += 1;
            if c == b'_' {
                continue;
            }
            if c == b'.' && !seen_point {
                seen_point = true;
                continue;
            }
            assert!(c.is_ascii_digit(), "decimal! takes a decimal number, such as 19.99");
            let digit = (c - b'0') as u128;
            seen_digit = true;
            place += 1;
            if full {
                sticky |= digit != 0;
            } else if place <= MAX_SCALE as i32 && mantissa * 10 + digit <= MAX_MANTISSA {
                mantissa = mantissa * 10 + digit;
                scale = if place > 0 { place as u32 } else { 0 };
                continue;
            } else {
                full = true;
                if place > MAX_SCALE as i32 {
                    scale = MAX_SCALE;
                }
                // Further down it can't make up half a unit of the last place.
                if place <= MAX_SCALE as i32 + 1 {
                    first_dropped = digit;
                }
            }
            // A digit before the decimal point can't be dropped.
            assert!(place > 0, "the number is out of range for a Decimal");
        }
        assert!(seen_digit, "decimal! takes a decimal number, such as 19.99");

        if first_dropped > 5 || (first_dropped == 5 && (sticky || mantissa & 1 != 0)) {
            mantissa += 1;
            if mantissa > MAX_MANTISSA {
                assert!(scale > 0, "the number is out of range for a Decimal");
                // 2^96 ends in 6, which rounds up.
                mantissa = mantissa / 10 + 1;
                scale -= 1;
            }
        }
        while place < 0 && mantissa != 0 {
            mantissa *= 10;
            assert!(mantissa <= MAX_MANTISSA, "the number is out of range for a Decimal");
            place += 1;
        }
        Self::from_mantissa(mantissa, scale, negative)
    }
}

const fn exponent(text: &[u8], mut i: usize) -> i32 {
    let negative = i < text.len() && text[i] == b'-';
    if i < text.len() && matches!(text[i], b'-' | b'+') {
        i += 1;
    }
    let mut exponent = 0i32;
    while i < text.len() {
        if text[i] != b'_' {
            assert!(text[i].is_ascii_digit(), "decimal! takes a decimal number, such as 19.99");
            exponent = exponent * 10 + (text[i] - b'0') as i32;
            assert!(exponent < 1000, "the number is out of range for a Decimal");
        }
        i += 1;
    }
    if negative { -exponent } else { exponent }
}
