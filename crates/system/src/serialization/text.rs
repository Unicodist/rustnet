//! Short ASCII text on the stack.

use crate::TimeSpan;

/// The longest text is a [`Version`](crate::Version) with four `i32::MAX`.
const CAPACITY: usize = 43;

pub(super) struct Text {
    bytes: [u8; CAPACITY],
    len: usize,
}

impl Text {
    pub(super) const fn new() -> Self {
        Self { bytes: [0; CAPACITY], len: 0 }
    }

    pub(super) fn push(&mut self, byte: u8) {
        debug_assert!(byte.is_ascii());
        self.bytes[self.len] = byte;
        self.len += 1;
    }

    pub(super) fn push_str(&mut self, ascii: &[u8]) {
        debug_assert!(ascii.is_ascii());
        self.bytes[self.len..self.len + ascii.len()].copy_from_slice(ascii);
        self.len += ascii.len();
    }

    /// Writes `value` with leading zeros up to `min_digits`.
    pub(super) fn push_number(&mut self, mut value: u32, min_digits: usize) {
        let mut digits = min_digits;
        while digits < 10 && value >= 10u32.pow(digits as u32) {
            digits += 1;
        }
        for i in (self.len..self.len + digits).rev() {
            self.bytes[i] = b'0' + (value % 10) as u8;
            value /= 10;
        }
        self.len += digits;
    }

    /// `.fffffff` without trailing zeros; nothing for zero.
    pub(super) fn push_trimmed_fraction(&mut self, ticks: u32) {
        if ticks == 0 {
            return;
        }
        self.push(b'.');
        self.push_number(ticks, 7);
        while self.bytes[self.len - 1] == b'0' {
            self.len -= 1;
        }
    }

    pub(super) fn as_str(&self) -> &str {
        // Always ASCII.
        std::str::from_utf8(&self.bytes[..self.len]).unwrap_or_default()
    }
}

/// `TimeSpan.ToString("c")`: `[-][d.]hh:mm:ss[.fffffff]`.
pub(super) fn write_time_span(value: TimeSpan) -> Text {
    let mut text = Text::new();
    let ticks = value.ticks().unsigned_abs();
    let fraction = (ticks % TimeSpan::TICKS_PER_SECOND as u64) as u32;
    let seconds = ticks / TimeSpan::TICKS_PER_SECOND as u64;
    let days = (seconds / 86_400) as u32;
    let seconds = (seconds % 86_400) as u32;
    if value.ticks() < 0 {
        text.push(b'-');
    }
    if days != 0 {
        text.push_number(days, 1);
        text.push(b'.');
    }
    push_time(&mut text, seconds);
    if fraction != 0 {
        text.push(b'.');
        text.push_number(fraction, 7);
    }
    text
}

/// `HH:mm:ss` for the seconds since midnight.
pub(super) fn push_time(text: &mut Text, seconds: u32) {
    text.push_number(seconds / 3600, 2);
    text.push(b':');
    text.push_number(seconds / 60 % 60, 2);
    text.push(b':');
    text.push_number(seconds % 60, 2);
}
