//! The decimal digit buffer shared by number formatting and parsing
//! (`System.Number.NumberBuffer`).

/// What produced the digits, which decides how rounding and `-0` behave.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NumberBufferKind {
    /// Exact digits of an integer; rounding is half away from zero and `-0`
    /// is never written.
    Integer,
    /// Digits of a binary floating-point value; standard formats request
    /// correctly rounded digits, and `-0` keeps its sign.
    FloatingPoint,
    /// Digits of a `Decimal`, whose trailing zeros count; rounding is half
    /// away from zero and `-0` is never written.
    Decimal,
}

/// A number as ASCII digits `d1 d2 d3 …` with value `0.d1d2d3… × 10^scale`.
///
/// Like .NET, the digit run is terminated by a `0` byte (not `b'0'`), never
/// has leading zeros, and reading past the buffer yields the terminator.
pub(crate) struct NumberBuffer<'a> {
    pub digits: &'a mut [u8],
    pub digits_count: usize,
    pub scale: i32,
    pub is_negative: bool,
    pub has_non_zero_tail: bool,
    pub kind: NumberBufferKind,
}

impl<'a> NumberBuffer<'a> {
    pub fn new(kind: NumberBufferKind, digits: &'a mut [u8]) -> Self {
        debug_assert!(!digits.is_empty());
        digits[0] = 0;
        Self { digits, digits_count: 0, scale: 0, is_negative: false, has_non_zero_tail: false, kind }
    }

    /// The digit at `i`, or the `0` terminator past the end.
    #[inline]
    pub fn dig(&self, i: usize) -> u8 {
        if i < self.digits_count { self.digits[i] } else { 0 }
    }

    /// Sets the digit run to `digits` (ASCII, no leading zeros) and
    /// terminates it.
    pub fn set_digits(&mut self, digits: &[u8]) {
        let n = digits.len().min(self.digits.len() - 1);
        self.digits[..n].copy_from_slice(&digits[..n]);
        self.digits[n] = 0;
        self.digits_count = n;
    }

    /// Drops trailing `b'0'` digits, which never change the value.
    pub fn trim_trailing_zeros(&mut self) {
        while self.digits_count > 0 && self.digits[self.digits_count - 1] == b'0' {
            self.digits_count -= 1;
        }
        self.digits[self.digits_count] = 0;
    }

    /// Fills the buffer with the decimal digits of `value`'s magnitude.
    pub fn set_u128(&mut self, value: u128) {
        let mut tmp = [0u8; 40];
        // Zero has no digits.
        let i = if value == 0 { tmp.len() } else { super::formatting::u128_to_ascii(value, &mut tmp) };
        let len = tmp.len() - i;
        self.scale = len as i32;
        // Integers keep their trailing zeros: `R` sizes its output from them.
        self.set_digits(&tmp[i..]);
    }

    /// `RoundNumber(ref number, pos, isCorrectlyRounded)`: keeps `pos`
    /// digits, rounding half away from zero unless the digits were already
    /// correctly rounded when generated.
    pub fn round(&mut self, pos: i32, is_correctly_rounded: bool) {
        let mut i: usize = 0;
        while (i as i64) < pos as i64 && self.dig(i) != 0 {
            i += 1;
        }

        if i as i64 == pos as i64 && self.should_round_up(i, is_correctly_rounded) {
            while i > 0 && self.digits[i - 1] == b'9' {
                i -= 1;
            }
            if i > 0 {
                self.digits[i - 1] += 1;
            } else {
                self.scale += 1;
                self.digits[0] = b'1';
                i = 1;
            }
        } else {
            while i > 0 && self.digits[i - 1] == b'0' {
                i -= 1;
            }
        }

        if i == 0 {
            if self.kind != NumberBufferKind::FloatingPoint {
                // Integers have no -0.
                self.is_negative = false;
            }
            self.scale = 0;
        }

        self.digits[i] = 0;
        self.digits_count = i;
    }

    fn should_round_up(&self, i: usize, is_correctly_rounded: bool) -> bool {
        // Standard formats of floating-point values generate exactly the
        // requested, correctly rounded digits, so `i` points at the
        // terminator. Custom formats generate a fixed number of digits and
        // rely on this half-up rounding (with .NET's double-rounding quirk).
        let digit = self.dig(i);
        digit != 0 && !is_correctly_rounded && digit >= b'5'
    }
}
