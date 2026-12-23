//! Conversion to and from decimal digits, in chunks of 19 (the most a limb
//! holds). Large values split at powers `10^(19 * 2^i)`, so the cost follows
//! that of multiplication and division.

use super::div::LimbDivisor;
use super::{add_assign, div_rem, mul_limb, sqr, trim, trimmed};
use super::{cmp, mul::mul_to};
use std::cmp::Ordering;

/// Decimal digits per chunk.
pub(crate) const CHUNK_DIGITS: usize = 19;
/// `10^CHUNK_DIGITS`
const CHUNK: u64 = 10_000_000_000_000_000_000;

/// Chunks up to which parsing multiplies limb by limb.
const PARSE_THRESHOLD: usize = 96;
/// Limbs up to which formatting divides limb by limb.
const FORMAT_THRESHOLD: usize = 32;

/// `10^(19 * 2^i)` without its low zero limbs.
struct Power {
    zeros: usize,
    limbs: Vec<u64>,
}

impl Power {
    fn first() -> Self {
        Self { zeros: 0, limbs: vec![CHUNK] }
    }

    fn next(&self) -> Self {
        let mut limbs = sqr(&self.limbs);
        let zeros = limbs.iter().take_while(|&&x| x == 0).count();
        limbs.drain(..zeros);
        Self { zeros: 2 * self.zeros + zeros, limbs }
    }

    fn len(&self) -> usize {
        self.zeros + self.limbs.len()
    }
}

/// The value of a run of ASCII digits followed by `zeros` more zeros, without
/// high zero limbs.
pub(crate) fn from_decimal(digits: &[u8], zeros: usize) -> Vec<u64> {
    let total = digits.len() + zeros;
    // From the right, so that all chunks but the first are full.
    let mut chunks = Vec::with_capacity(total.div_ceil(CHUNK_DIGITS));
    chunks.resize(zeros / CHUNK_DIGITS, 0u64);
    let mut rest = digits;
    if zeros % CHUNK_DIGITS != 0 {
        // The chunk where the digits end and the zeros begin.
        let split = rest.len().saturating_sub(CHUNK_DIGITS - zeros % CHUNK_DIGITS);
        chunks.push(chunk_value(&rest[split..]) * 10u64.pow((zeros % CHUNK_DIGITS) as u32));
        rest = &rest[..split];
    }
    chunks.extend(rest.rchunks(CHUNK_DIGITS).map(chunk_value));
    trim(&mut chunks);

    let mut powers = vec![Power::first()];
    if chunks.len() > PARSE_THRESHOLD {
        while 2 << (powers.len() - 1) < chunks.len() {
            powers.push(powers[powers.len() - 1].next());
        }
    }
    let mut out = from_chunks(&chunks, &powers);
    trim(&mut out);
    out
}

fn chunk_value(digits: &[u8]) -> u64 {
    digits.iter().fold(0, |value, d| value * 10 + u64::from(d - b'0'))
}

fn from_chunks(chunks: &[u64], powers: &[Power]) -> Vec<u64> {
    let chunks = trimmed(chunks);
    if chunks.len() <= PARSE_THRESHOLD {
        let mut out = Vec::with_capacity(chunks.len());
        for &chunk in chunks.iter().rev() {
            let carry = mul_limb(&mut out, CHUNK, chunk);
            if carry != 0 {
                out.push(carry);
            }
        }
        return out;
    }
    // The largest power that leaves chunks on both sides.
    let i = (chunks.len() - 1).ilog2() as usize;
    let power = &powers[i];
    let high = from_chunks(&chunks[1 << i..], &powers[..i]);
    let low = from_chunks(&chunks[..1 << i], &powers[..i]);
    let mut out = vec![0; power.len() + high.len()];
    mul_to(&mut out[power.zeros..], &high, &power.limbs);
    let carry = add_assign(&mut out, trimmed(&low));
    debug_assert!(!carry);
    out
}

/// Appends the ASCII decimal digits of `value` without leading zeros;
/// nothing for zero.
pub(crate) fn to_decimal(out: &mut Vec<u8>, value: &[u64]) {
    let value = trimmed(value);
    let mut powers = vec![Power::first()];
    if value.len() > FORMAT_THRESHOLD {
        while 2 * powers[powers.len() - 1].len() <= value.len() + 1 {
            powers.push(powers[powers.len() - 1].next());
        }
    }
    let mut chunks = Vec::with_capacity(value.len() * 65 / 63 + 2);
    to_chunks(value.to_vec(), &powers, &mut chunks);
    trim(&mut chunks);

    let Some((&first, rest)) = chunks.split_last() else { return };
    let digits = first.ilog10() as usize + 1;
    let start = out.len();
    out.resize(start + digits + rest.len() * CHUNK_DIGITS, b'0');
    let (head, tail) = out[start..].split_at_mut(digits);
    write_digits(head, first);
    for (chunk, target) in rest.iter().rev().zip(tail.chunks_exact_mut(CHUNK_DIGITS)) {
        write_digits(target, *chunk);
    }
}

/// Right-aligns the digits of `value` in `target`, which holds zeros.
fn write_digits(target: &mut [u8], mut value: u64) {
    for pair in target.rchunks_mut(2) {
        let two = (value % 100) as u8;
        value /= 100;
        if let [tens, ones] = pair {
            *tens = b'0' + two / 10;
            *ones = b'0' + two % 10;
        } else {
            pair[0] = b'0' + two;
        }
    }
}

/// Appends the base `10^19` digits of `value`, lowest first.
fn to_chunks(mut value: Vec<u64>, powers: &[Power], out: &mut Vec<u64>) {
    trim(&mut value);
    if value.len() <= FORMAT_THRESHOLD {
        let divisor = LimbDivisor::new(CHUNK);
        while !value.is_empty() {
            out.push(divisor.div_assign(&mut value));
            // Dividing by nearly 2^64 drops at most the top limb.
            trim(&mut value);
        }
        return;
    }
    // The largest power not above the value. There always is one, since the
    // first has a single limb.
    let mut i = powers.len() - 1;
    while powers[i].len() > value.len()
        || (powers[i].len() == value.len() && cmp(&value[powers[i].zeros..], &powers[i].limbs) == Ordering::Less)
    {
        i -= 1;
    }
    let power = &powers[i];
    let (high, low) = div_rem(&value[power.zeros..], &power.limbs);
    value.truncate(power.zeros);
    value.extend_from_slice(&low);

    let start = out.len();
    to_chunks(value, &powers[..i.max(1)], out);
    out.resize(start + (1 << i), 0);
    to_chunks(high, &powers[..=i], out);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::Rng;

    #[test]
    fn decimal_round_trips_at_every_size() {
        let mut rng = Rng::new(5);
        for n in (0..40).chain([63, 64, 65, 100, 129, 200, 300, 513, 1200]) {
            for value in [rng.limbs(n), rng.runs(n)] {
                let mut digits = Vec::new();
                to_decimal(&mut digits, &value);
                assert_ne!(digits.first(), Some(&b'0'));
                assert_eq!(from_decimal(&digits, 0), trimmed(&value), "{n} limbs");
            }
        }
    }

    #[test]
    fn powers_of_ten_and_their_neighbours() {
        for zeros in (0..60).chain([607, 608, 609, 1215, 1216, 1217, 2432, 4864, 20_000]) {
            let value = from_decimal(b"1", zeros);
            let mut text = vec![b'1'];
            text.resize(zeros + 1, b'0');
            let mut digits = Vec::new();
            to_decimal(&mut digits, &value);
            assert_eq!(digits, text);
            assert_eq!(from_decimal(&text, 0), value);

            let mut below = value;
            crate::limbs::sub_one(&mut below);
            let mut digits = Vec::new();
            to_decimal(&mut digits, &below);
            assert_eq!(digits, vec![b'9'; zeros]);
        }
        assert_eq!(from_decimal(b"12345678901234567890", 3), from_decimal(b"12345678901234567890000", 0));
    }
}
