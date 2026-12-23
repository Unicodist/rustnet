//! Lehmer's greatest common divisor.

use super::{bit_length, cmp, div_rem, rem_limb, trim, trimmed};
use std::cmp::Ordering;

/// The greatest common divisor, without high zero limbs.
pub(crate) fn gcd(a: &[u64], b: &[u64]) -> Vec<u64> {
    let (mut a, mut b) = (trimmed(a).to_vec(), trimmed(b).to_vec());
    if cmp(&a, &b) == Ordering::Less {
        std::mem::swap(&mut a, &mut b);
    }
    // Here `a >= b`, both without high zero limbs.
    while b.len() > 1 {
        match cofactors(&a, &b) {
            Some(m) => {
                apply(&mut a, &mut b, m);
                trim(&mut a);
                trim(&mut b);
                if cmp(&a, &b) == Ordering::Less {
                    std::mem::swap(&mut a, &mut b);
                }
            }
            None => {
                let (_, r) = div_rem(&a, &b);
                a = std::mem::replace(&mut b, r);
            }
        }
    }
    if b.is_empty() {
        return a;
    }
    vec![gcd_limb(b[0], rem_limb(&a, b[0]))]
}

/// The binary algorithm on single limbs, not both zero.
pub(crate) fn gcd_limb(mut a: u64, mut b: u64) -> u64 {
    if a == 0 || b == 0 {
        return a | b;
    }
    let shift = (a | b).trailing_zeros();
    a >>= a.trailing_zeros();
    while b != 0 {
        b >>= b.trailing_zeros();
        if a > b {
            std::mem::swap(&mut a, &mut b);
        }
        b -= a;
    }
    a << shift
}

/// Several steps of Euclid's algorithm folded into one matrix: the new pair
/// is `(m[0] a + m[1] b, m[2] a + m[3] b)`.
type Matrix = [i64; 4];

/// Runs Euclid's algorithm on the leading 62 bits of `a` and the matching
/// bits of `b` for as long as the quotients are certain (Knuth's algorithm
/// L). `None` when not even one step is.
fn cofactors(a: &[u64], b: &[u64]) -> Option<Matrix> {
    let shift = bit_length(a) - 62;
    let (mut x, mut y) = (bits_at(a, shift), bits_at(b, shift));
    let [mut m0, mut m1, mut m2, mut m3]: Matrix = [1, 0, 0, 1];
    // Every entry stays below 2^62 in magnitude, as `x` and `y` do.
    while y + m2 != 0 && y + m3 != 0 {
        let q = (x + m0) / (y + m2);
        if q != (x + m1) / (y + m3) {
            break;
        }
        (m0, m2) = (m2, m0 - q * m2);
        (m1, m3) = (m3, m1 - q * m3);
        (x, y) = (y, x - q * y);
    }
    (m1 != 0).then_some([m0, m1, m2, m3])
}

/// 62 bits of `x` from bit `shift` up.
fn bits_at(x: &[u64], shift: u64) -> i64 {
    let (limb, bit) = ((shift / 64) as usize, (shift % 64) as u32);
    let low = x.get(limb).copied().unwrap_or(0);
    let high = x.get(limb + 1).copied().unwrap_or(0);
    let pair = (u128::from(high) << 64) | u128::from(low);
    ((pair >> bit) as u64 & ((1 << 62) - 1)) as i64
}

/// Applies the matrix. Both results are non-negative and no longer than `a`.
fn apply(a: &mut [u64], b: &mut Vec<u64>, m: Matrix) {
    b.resize(a.len(), 0);
    let [m0, m1, m2, m3] = m.map(i128::from);
    let (mut carry_a, mut carry_b) = (0i128, 0i128);
    for (x, y) in a.iter_mut().zip(b.iter_mut()) {
        // Entries are below 2^62 and the two of a row differ in sign, so
        // these cannot overflow.
        let (u, v) = (i128::from(*x), i128::from(*y));
        carry_a += m0 * u + m1 * v;
        carry_b += m2 * u + m3 * v;
        *x = carry_a as u64;
        *y = carry_b as u64;
        carry_a >>= 64;
        carry_b >>= 64;
    }
    debug_assert!(carry_a == 0 && carry_b == 0);
}
