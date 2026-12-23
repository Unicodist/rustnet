//! Modular exponentiation with a fixed window: Montgomery multiplication for
//! odd moduli, division for even and very large ones.

use super::div::LimbDivisor;
use super::{add_mul, bit_length, cmp, div_rem, mul, rem_limb, sqr, sub_assign, trim, trimmed};
use std::cmp::Ordering;

/// Limbs from which a subquadratic division beats Montgomery reduction,
/// which is quadratic.
const MONTGOMERY_LIMIT: usize = 512;

/// `base ^ exponent % modulus` without high zero limbs. The modulus must not
/// be zero.
pub(crate) fn mod_pow(base: &[u64], exponent: &[u64], modulus: &[u64]) -> Vec<u64> {
    let (exponent, modulus) = (trimmed(exponent), trimmed(modulus));
    if modulus == [1] {
        return Vec::new();
    }
    if exponent.is_empty() {
        return vec![1];
    }
    if let [m] = *modulus {
        let r = mod_pow_limb(rem_limb(trimmed(base), m), exponent, m);
        return if r == 0 { Vec::new() } else { vec![r] };
    }
    let base = div_rem(base, modulus).1;
    if modulus[0] & 1 != 0 && modulus.len() < MONTGOMERY_LIMIT {
        let montgomery = Montgomery::new(modulus);
        let result = window_pow(
            montgomery.enter(&base),
            exponent,
            |x| montgomery.reduce(sqr(x)),
            |x, y| montgomery.reduce(mul(x, y)),
        );
        montgomery.reduce(result)
    } else {
        window_pow(base, exponent, |x| div_rem(&sqr(x), modulus).1, |x, y| div_rem(&mul(x, y), modulus).1)
    }
}

/// `base ^ exponent % modulus` for a single-limb modulus above `base`.
fn mod_pow_limb(base: u64, exponent: &[u64], modulus: u64) -> u64 {
    let divisor = LimbDivisor::new(modulus);
    // With `x` shifted like the divisor, `x * y % divisor` is the shifted
    // product, so only the end result is shifted back.
    let multiply = |x: u64, y: u64| {
        let p = u128::from(x) * u128::from(y >> divisor.shift);
        divisor.div_rem((p >> 64) as u64, p as u64).1
    };
    window_pow(base << divisor.shift, exponent, |&x| multiply(x, x), |&x, &y| multiply(x, y)) >> divisor.shift
}

/// `base ^ exponent` for a non-zero exponent, given squaring and
/// multiplication, reading the exponent in windows from the top.
fn window_pow<T: Clone>(base: T, exponent: &[u64], square: impl Fn(&T) -> T, multiply: impl Fn(&T, &T) -> T) -> T {
    let bits = bit_length(exponent);
    let window: u64 = match bits {
        0..=20 => 1,
        21..=80 => 3,
        81..=768 => 4,
        769..=4096 => 5,
        _ => 6,
    };
    let digit = |index: u64| {
        let start = index * window;
        let (limb, bit) = ((start / 64) as usize, start % 64);
        let low = exponent[limb] >> bit;
        let high = if bit == 0 { 0 } else { exponent.get(limb + 1).map_or(0, |x| x << (64 - bit)) };
        ((low | high) & ((1 << window) - 1)) as usize
    };

    // powers[i] = base ^ (i + 1)
    let mut powers = Vec::with_capacity((1 << window) - 1);
    powers.push(base);
    for i in 1..(1 << window) - 1 {
        let next = if i % 2 == 1 { square(&powers[i / 2]) } else { multiply(&powers[i - 1], &powers[0]) };
        powers.push(next);
    }

    let mut index = (bits - 1) / window;
    // The top window holds the exponent's top bit, so it is not zero.
    let mut result = powers[digit(index) - 1].clone();
    while index > 0 {
        index -= 1;
        for _ in 0..window {
            result = square(&result);
        }
        match digit(index) {
            0 => {}
            d => result = multiply(&result, &powers[d - 1]),
        }
    }
    result
}

/// Montgomery reduction by an odd modulus of `n` limbs, with `R = 2^(64 n)`.
struct Montgomery<'a> {
    modulus: &'a [u64],
    /// `-modulus^-1 mod 2^64`
    inverse: u64,
}

impl<'a> Montgomery<'a> {
    fn new(modulus: &'a [u64]) -> Self {
        // Newton's iteration doubles the correct low bits, from 3 to 96.
        let m = modulus[0];
        let mut inverse = m;
        for _ in 0..5 {
            inverse = inverse.wrapping_mul(2u64.wrapping_sub(m.wrapping_mul(inverse)));
        }
        Self { modulus, inverse: inverse.wrapping_neg() }
    }

    /// `x * R % modulus`
    fn enter(&self, x: &[u64]) -> Vec<u64> {
        let mut shifted = vec![0; self.modulus.len()];
        shifted.extend_from_slice(x);
        div_rem(&shifted, self.modulus).1
    }

    /// `x / R % modulus` for `x < modulus * R`.
    fn reduce(&self, mut x: Vec<u64>) -> Vec<u64> {
        let n = self.modulus.len();
        x.resize(2 * n, 0);
        let mut overflow = false;
        for i in 0..n {
            let q = x[i].wrapping_mul(self.inverse);
            let carry = add_mul(&mut x[i..], self.modulus, q);
            let (sum, c1) = x[i + n].overflowing_add(carry);
            let (sum, c2) = sum.overflowing_add(u64::from(overflow));
            x[i + n] = sum;
            overflow = c1 | c2;
        }
        x.drain(..n);
        if overflow || super::cmp_same_len(&x, self.modulus) != Ordering::Less {
            sub_assign(&mut x, self.modulus);
        }
        trim(&mut x);
        debug_assert_eq!(cmp(&x, self.modulus), Ordering::Less);
        x
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::Rng;

    #[test]
    fn matches_square_and_multiply_with_division() {
        let mut rng = Rng::new(4);
        for n in [1, 2, 3, 8, 20] {
            for e in [1, 2, 3, 14, 70] {
                for odd in [0, 1] {
                    let (base, exponent, mut modulus) = (rng.limbs(n + 1), rng.limbs(e), rng.runs(n));
                    modulus[0] = modulus[0] & !1 | odd;
                    if trimmed(&modulus).is_empty() {
                        continue;
                    }
                    let mut expected = div_rem(&[1], &modulus).1;
                    for bit in (0..bit_length(trimmed(&exponent))).rev() {
                        expected = div_rem(&sqr(&expected), &modulus).1;
                        if exponent[(bit / 64) as usize] >> (bit % 64) & 1 != 0 {
                            expected = div_rem(&mul(&expected, &base), &modulus).1;
                        }
                    }
                    assert_eq!(mod_pow(&base, &exponent, &modulus), expected);
                }
            }
        }
    }
}
