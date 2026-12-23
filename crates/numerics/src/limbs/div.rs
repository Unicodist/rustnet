//! Division: Knuth's algorithm D with precomputed reciprocals (Möller and
//! Granlund, "Improved division by invariant integers") and Burnikel-Ziegler
//! recursion for large operands.

use super::mul::mul_to;
use super::{add_assign, cmp_same_len, shl_bits, shr_bits, sub_assign, sub_mul, sub_one, trim, trimmed};
use std::cmp::Ordering;

/// Quotient and divisor limbs from which the recursive division pays off.
const RECURSIVE_THRESHOLD: usize = 64;

/// `floor((2^128 - 1) / d) - 2^64` for `d >= 2^63`.
fn reciprocal(d: u64) -> u64 {
    debug_assert!(d >> 63 != 0);
    (((u128::from(!d) << 64) | u128::from(u64::MAX)) / u128::from(d)) as u64
}

/// A single-limb divisor, normalized to have its top bit set.
#[derive(Clone, Copy)]
pub(super) struct LimbDivisor {
    pub shift: u32,
    divisor: u64,
    reciprocal: u64,
}

impl LimbDivisor {
    pub fn new(divisor: u64) -> Self {
        let shift = divisor.leading_zeros();
        let divisor = divisor << shift;
        Self { shift, divisor, reciprocal: reciprocal(divisor) }
    }

    /// `(high:low) / divisor` for `high < divisor` (normalized).
    #[inline(always)]
    pub fn div_rem(&self, high: u64, low: u64) -> (u64, u64) {
        debug_assert!(high < self.divisor);
        let q = u128::from(self.reciprocal) * u128::from(high) + ((u128::from(high) << 64) | u128::from(low));
        let (mut q1, q0) = (((q >> 64) as u64).wrapping_add(1), q as u64);
        let mut r = low.wrapping_sub(q1.wrapping_mul(self.divisor));
        if r > q0 {
            q1 = q1.wrapping_sub(1);
            r = r.wrapping_add(self.divisor);
        }
        if r >= self.divisor {
            q1 = q1.wrapping_add(1);
            r -= self.divisor;
        }
        (q1, r)
    }

    /// Divides `a` in place, returning the remainder.
    pub fn div_assign(&self, a: &mut [u64]) -> u64 {
        // Feed the dividend shifted left by `shift`, one limb at a time.
        let Some(&top) = a.last() else { return 0 };
        let high_bits = |x: u64| if self.shift == 0 { 0 } else { x >> (64 - self.shift) };
        let mut r = high_bits(top);
        for i in (0..a.len()).rev() {
            let next = if i == 0 { 0 } else { a[i - 1] };
            let (q, rest) = self.div_rem(r, (a[i] << self.shift) | high_bits(next));
            a[i] = q;
            r = rest;
        }
        r >> self.shift
    }

    pub fn rem(&self, a: &[u64]) -> u64 {
        let Some(&top) = a.last() else { return 0 };
        let high_bits = |x: u64| if self.shift == 0 { 0 } else { x >> (64 - self.shift) };
        let mut r = high_bits(top);
        for i in (0..a.len()).rev() {
            let next = if i == 0 { 0 } else { a[i - 1] };
            r = self.div_rem(r, (a[i] << self.shift) | high_bits(next)).1;
        }
        r >> self.shift
    }
}

/// Divides `a` in place by a non-zero limb, returning the remainder.
pub(crate) fn div_rem_limb(a: &mut [u64], divisor: u64) -> u64 {
    LimbDivisor::new(divisor).div_assign(a)
}

/// `a % divisor` for a non-zero limb.
pub(crate) fn rem_limb(a: &[u64], divisor: u64) -> u64 {
    LimbDivisor::new(divisor).rem(a)
}

/// The quotient and remainder of `a / b`, without high zero limbs. `b` must
/// not be zero.
pub(crate) fn div_rem(a: &[u64], b: &[u64]) -> (Vec<u64>, Vec<u64>) {
    let (a, b) = (trimmed(a), trimmed(b));
    let n = b.len();
    debug_assert!(n > 0);
    if a.len() < n {
        return (Vec::new(), a.to_vec());
    }
    if n == 1 {
        let mut q = a.to_vec();
        let r = div_rem_limb(&mut q, b[0]);
        trim(&mut q);
        return (q, if r == 0 { Vec::new() } else { vec![r] });
    }

    let shift = b[n - 1].leading_zeros();
    let mut divisor = b.to_vec();
    shl_bits(&mut divisor, shift);
    // The extra limb is below the divisor's top one, so every block's high
    // part is below the divisor and its quotient fits the block.
    let mut rest = Vec::with_capacity(a.len() + 1);
    rest.extend_from_slice(a);
    let carry = shl_bits(&mut rest, shift);
    rest.push(carry);

    let mut quotient = vec![0; rest.len() - n];
    div_normalized(&mut quotient, &mut rest, &divisor);
    rest.truncate(n);
    shr_bits(&mut rest, shift);
    trim(&mut rest);
    trim(&mut quotient);
    (quotient, rest)
}

/// Divides `u` by the normalized `d`, leaving the remainder in the low limbs
/// of `u`. The high `d.len()` limbs of `u` must be below `d`.
fn div_normalized(q: &mut [u64], u: &mut [u64], d: &[u64]) {
    let n = d.len();
    let reciprocal = reciprocal_3by2(d[n - 1], d[n - 2]);
    if q.len() < RECURSIVE_THRESHOLD || n < RECURSIVE_THRESHOLD {
        let high = div_schoolbook(q, u, d, reciprocal);
        debug_assert!(!high);
        return;
    }
    // Quotient blocks of up to `n` limbs, from the top.
    let mut scratch = vec![0; n];
    let mut end = q.len();
    while end > 0 {
        let size = match end % n {
            0 => n,
            partial => partial,
        };
        let start = end - size;
        let high = div_block(&mut q[start..end], &mut u[start..end + n], d, reciprocal, &mut scratch);
        debug_assert!(!high);
        end = start;
    }
}

/// Divides the `k + n` limbs of `u` by the `n >= k` limbs of `d`. Returns
/// the quotient's extra high bit; the remainder is left in `u[..n]`.
///
/// Estimates the quotient from the top `2k` limbs of `u` and `k` of `d`,
/// which can only be slightly too large, then corrects it with the rest of
/// `d`.
fn div_block(q: &mut [u64], u: &mut [u64], d: &[u64], reciprocal: Reciprocal, scratch: &mut [u64]) -> bool {
    let (k, n) = (q.len(), d.len());
    debug_assert!(k <= n && u.len() == n + k);
    if k < RECURSIVE_THRESHOLD {
        return div_schoolbook(q, u, d, reciprocal);
    }
    if k == n {
        // Two halves of the quotient, each with a divisor twice as long.
        let low = n / 2;
        let high_bit = div_block(&mut q[low..], &mut u[low..], d, reciprocal, scratch);
        let low_high_bit = div_block(&mut q[..low], &mut u[..n + low], d, reciprocal, scratch);
        debug_assert!(!low_high_bit);
        return high_bit;
    }
    let skipped = n - k;
    let mut high = div_block(q, &mut u[skipped..], &d[skipped..], reciprocal, scratch);
    let product = &mut scratch[..n];
    mul_to(product, q, &d[..skipped]);
    // The remainder so far occupies `u[..n]`; count what is borrowed from
    // above it.
    let mut borrowed = u8::from(sub_assign(&mut u[..n], product));
    if high {
        borrowed += u8::from(sub_assign(&mut u[k..n], &d[..skipped]));
    }
    while borrowed != 0 {
        high ^= sub_one(q);
        borrowed -= u8::from(add_assign(&mut u[..n], d));
    }
    high
}

/// The two-limb reciprocal used by [`div_3by2`], with the limbs it is for.
#[derive(Clone, Copy)]
struct Reciprocal {
    d1: u64,
    d0: u64,
    value: u64,
}

fn reciprocal_3by2(d1: u64, d0: u64) -> Reciprocal {
    let mut v = reciprocal(d1);
    let mut p = d1.wrapping_mul(v).wrapping_add(d0);
    if p < d0 {
        v -= 1;
        if p >= d1 {
            v -= 1;
            p -= d1;
        }
        p = p.wrapping_sub(d1);
    }
    let t = u128::from(v) * u128::from(d0);
    let (t1, t0) = ((t >> 64) as u64, t as u64);
    p = p.wrapping_add(t1);
    if p < t1 {
        v -= 1;
        if (p, t0) >= (d1, d0) {
            v -= 1;
        }
    }
    Reciprocal { d1, d0, value: v }
}

/// The quotient of three limbs by two, for `(u2, u1) < (d1, d0)`.
#[inline(always)]
fn div_3by2(u2: u64, u1: u64, u0: u64, d: Reciprocal) -> u64 {
    let divisor = (u128::from(d.d1) << 64) | u128::from(d.d0);
    let q = (u128::from(d.value) * u128::from(u2)).wrapping_add((u128::from(u2) << 64) | u128::from(u1));
    let (mut q1, q0) = ((q >> 64) as u64, q as u64);
    let r1 = u1.wrapping_sub(q1.wrapping_mul(d.d1));
    let mut r =
        ((u128::from(r1) << 64) | u128::from(u0)).wrapping_sub(u128::from(d.d0) * u128::from(q1)).wrapping_sub(divisor);
    q1 = q1.wrapping_add(1);
    if (r >> 64) as u64 >= q0 {
        q1 = q1.wrapping_sub(1);
        r = r.wrapping_add(divisor);
    }
    if r >= divisor {
        q1 = q1.wrapping_add(1);
    }
    q1
}

/// Knuth's algorithm D. Returns the quotient's extra high bit; the remainder
/// is left in `u[..d.len()]`.
fn div_schoolbook(q: &mut [u64], u: &mut [u64], d: &[u64], reciprocal: Reciprocal) -> bool {
    let n = d.len();
    debug_assert!(n >= 2 && u.len() == q.len() + n);
    let top = &mut u[q.len()..];
    let high = cmp_same_len(top, d) != Ordering::Less;
    if high {
        sub_assign(top, d);
    }
    for j in (0..q.len()).rev() {
        let (u2, u1, u0) = (u[j + n], u[j + n - 1], u[j + n - 2]);
        // The partial remainder is below `d`, so its top limbs are at most
        // equal to the divisor's.
        let mut digit =
            if (u2, u1) == (reciprocal.d1, reciprocal.d0) { u64::MAX } else { div_3by2(u2, u1, u0, reciprocal) };
        let borrow = sub_mul(&mut u[j..j + n], d, digit);
        if u2 < borrow {
            digit -= 1;
            add_assign(&mut u[j..j + n], d);
        }
        u[j + n] = 0;
        q[j] = digit;
    }
    high
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::limbs::{cmp, mul};
    use crate::tests::Rng;

    fn check(a: &[u64], b: &[u64]) {
        let (q, r) = div_rem(a, b);
        assert_eq!(cmp(&r, trimmed(b)), Ordering::Less, "remainder below divisor");
        let mut back = mul(&q, b);
        back.resize(a.len().max(back.len()) + 1, 0);
        assert!(!add_assign(&mut back, &r));
        assert_eq!(trimmed(&back), trimmed(a), "{} / {}", a.len(), b.len());
    }

    #[test]
    fn quotient_times_divisor_plus_remainder() {
        let mut rng = Rng::new(2);
        for (n, m) in [
            (1, 1),
            (2, 2),
            (3, 2),
            (5, 1),
            (10, 4),
            (128, 64),
            (129, 64),
            (127, 64),
            (130, 65),
            (300, 100),
            (260, 129),
            (500, 65),
            (500, 400),
            (1000, 333),
            (1024, 512),
        ] {
            for _ in 0..20 {
                check(&rng.limbs(n), &rng.limbs(m));
                // Runs of zeros and ones hit the correction steps.
                check(&rng.runs(n), &rng.runs(m));
                check(&rng.runs(n), &rng.limbs(m));
            }
        }
    }

    #[test]
    fn dividends_just_around_a_multiple() {
        let mut rng = Rng::new(3);
        for (n, m) in [(2, 2), (4, 3), (70, 66), (150, 80), (128, 128), (200, 130)] {
            for _ in 0..20 {
                let (q, b) = (rng.runs(n), rng.runs(m));
                let mut a = mul(&q, &b);
                check(&a, &b);
                a.push(0);
                super::super::add_one(&mut a);
                check(&a, &b);
                sub_one(&mut a);
                sub_one(&mut a);
                check(&a, &b);
            }
        }
    }
}
