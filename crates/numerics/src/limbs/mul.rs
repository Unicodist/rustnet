//! Multiplication and squaring: schoolbook, Karatsuba and Toom-3.

use super::{add_assign, add_mul, cmp_same_len, shl, shl_bits, sub_assign, sub_from, trailing_zeros, trim, trimmed};
use std::cmp::Ordering;

/// Limbs in the smaller factor from which Karatsuba beats schoolbook.
const KARATSUBA_THRESHOLD: usize = 32;
/// The same for squaring, whose schoolbook form does half the work.
const KARATSUBA_SQR_THRESHOLD: usize = 48;
/// Limbs in the smaller factor from which Toom-3 beats Karatsuba.
const TOOM3_THRESHOLD: usize = 256;

/// `a * b` without high zero limbs.
pub(crate) fn mul(a: &[u64], b: &[u64]) -> Vec<u64> {
    let (a, b) = (trimmed(a), trimmed(b));
    let mut out = vec![0; a.len() + b.len()];
    mul_to(&mut out, a, b);
    trim(&mut out);
    out
}

/// `a * a` without high zero limbs.
pub(crate) fn sqr(a: &[u64]) -> Vec<u64> {
    let a = trimmed(a);
    let mut out = vec![0; a.len() * 2];
    sqr_to(&mut out, a);
    trim(&mut out);
    out
}

/// `a` raised to `exponent > 0`, by repeated squaring of its odd part.
pub(crate) fn pow(a: &[u64], exponent: u32) -> Vec<u64> {
    debug_assert!(exponent > 0);
    let a = trimmed(a);
    if a.is_empty() {
        return Vec::new();
    }
    let zeros = trailing_zeros(a);
    let mut odd = a[(zeros / 64) as usize..].to_vec();
    super::shr_bits(&mut odd, (zeros % 64) as u32);
    trim(&mut odd);

    let mut result = odd.clone();
    if odd != [1] {
        for bit in (0..exponent.ilog2()).rev() {
            result = sqr(&result);
            if exponent >> bit & 1 != 0 {
                result = mul(&result, &odd);
            }
        }
    }
    if zeros == 0 { result } else { shl(&result, zeros * u64::from(exponent)) }
}

/// Scratch limbs [`mul_rec`] and [`sqr_rec`] need when the larger factor has
/// `n` limbs. A Karatsuba level keeps `2h` limbs for halves of `h` while it
/// recurses and needs `2h + 1` more once it is done, and splitting an
/// unbalanced product keeps twice the smaller factor, at most half the
/// larger one. The halves add up to `2n`, plus rounding at each level.
fn scratch_len(n: usize) -> usize {
    2 * n + 2 * usize::BITS as usize
}

/// `out = a * b`, where `out` has exactly `a.len() + b.len()` limbs.
pub(super) fn mul_to(out: &mut [u64], a: &[u64], b: &[u64]) {
    if a.len().min(b.len()) < KARATSUBA_THRESHOLD {
        mul_schoolbook(out, a, b);
    } else {
        let mut scratch = vec![0; scratch_len(a.len().max(b.len()))];
        mul_rec(out, a, b, &mut scratch);
    }
}

/// `out = a * a`, where `out` has exactly `2 * a.len()` limbs.
pub(super) fn sqr_to(out: &mut [u64], a: &[u64]) {
    if a.len() < KARATSUBA_SQR_THRESHOLD {
        sqr_schoolbook(out, a);
    } else {
        let mut scratch = vec![0; scratch_len(a.len())];
        sqr_rec(out, a, &mut scratch);
    }
}

fn mul_schoolbook(out: &mut [u64], a: &[u64], b: &[u64]) {
    debug_assert_eq!(out.len(), a.len() + b.len());
    let (a, b) = if a.len() >= b.len() { (a, b) } else { (b, a) };
    out.fill(0);
    for (i, &m) in b.iter().enumerate() {
        out[i + a.len()] = add_mul(&mut out[i..], a, m);
    }
}

fn sqr_schoolbook(out: &mut [u64], a: &[u64]) {
    let n = a.len();
    debug_assert_eq!(out.len(), 2 * n);
    out.fill(0);
    // Each product of two different limbs once, then doubled.
    for (i, &m) in a.iter().enumerate() {
        out[i + n] = add_mul(&mut out[2 * i + 1..], &a[i + 1..], m);
    }
    shl_bits(out, 1);
    let mut carry = false;
    for (pair, &x) in out.chunks_exact_mut(2).zip(a) {
        let p = u128::from(x) * u128::from(x);
        pair[0] = super::add_carry(pair[0], p as u64, &mut carry);
        pair[1] = super::add_carry(pair[1], (p >> 64) as u64, &mut carry);
    }
    debug_assert!(!carry);
}

fn mul_rec(out: &mut [u64], a: &[u64], b: &[u64], scratch: &mut [u64]) {
    debug_assert_eq!(out.len(), a.len() + b.len());
    let (a, b) = if a.len() >= b.len() { (a, b) } else { (b, a) };
    let (n, m) = (a.len(), b.len());
    if m < KARATSUBA_THRESHOLD {
        return mul_schoolbook(out, a, b);
    }
    let half = n.div_ceil(2);
    if m <= half {
        // Unbalanced: multiply `b` by slices of `a` of its own size.
        out.fill(0);
        let (product, scratch) = scratch.split_at_mut(2 * m);
        for (i, part) in a.chunks(m).enumerate() {
            let product = &mut product[..part.len() + m];
            mul_rec(product, part, b, scratch);
            add_assign(&mut out[i * m..], product);
        }
        return;
    }
    let third = n.div_ceil(3);
    if m >= TOOM3_THRESHOLD && m > 2 * third {
        return toom3(out, a, Some(b), third);
    }

    // Karatsuba: a1*b0 + a0*b1 = a0*b0 + a1*b1 - (a0 - a1)*(b0 - b1).
    let (a0, a1) = a.split_at(half);
    let (b0, b1) = b.split_at(half);
    let (middle, scratch) = scratch.split_at_mut(2 * half);
    let (da, db) = out[..2 * half].split_at_mut(half);
    let negative = abs_diff(da, a0, a1) != abs_diff(db, b0, b1);
    mul_rec(middle, da, db, scratch);
    let (low, high) = out.split_at_mut(2 * half);
    mul_rec(low, a0, b0, scratch);
    mul_rec(high, a1, b1, scratch);
    karatsuba_combine(out, half, middle, negative, scratch);
}

fn sqr_rec(out: &mut [u64], a: &[u64], scratch: &mut [u64]) {
    let n = a.len();
    debug_assert_eq!(out.len(), 2 * n);
    if n < KARATSUBA_SQR_THRESHOLD {
        return sqr_schoolbook(out, a);
    }
    if n >= TOOM3_THRESHOLD {
        return toom3(out, a, None, n.div_ceil(3));
    }
    let half = n.div_ceil(2);
    let (a0, a1) = a.split_at(half);
    let (middle, scratch) = scratch.split_at_mut(2 * half);
    let da = &mut out[..half];
    abs_diff(da, a0, a1);
    sqr_rec(middle, da, scratch);
    let (low, high) = out.split_at_mut(2 * half);
    sqr_rec(low, a0, scratch);
    sqr_rec(high, a1, scratch);
    karatsuba_combine(out, half, middle, false, scratch);
}

/// Adds the middle term to `out`, which holds the low product and, from
/// limb `2 * half`, the high one: `low + high - middle` (or `+` when the
/// product of the differences was negative) at limb `half`.
fn karatsuba_combine(out: &mut [u64], half: usize, middle: &[u64], negative: bool, scratch: &mut [u64]) {
    let sum = &mut scratch[..2 * half + 1];
    let (low, high) = out.split_at(2 * half);
    sum[..2 * half].copy_from_slice(low);
    sum[2 * half] = 0;
    add_assign(sum, high);
    if negative {
        add_assign(sum, middle);
    } else {
        sub_assign(sum, middle);
    }
    add_assign(&mut out[half..], trimmed(sum));
}

/// `out = |a - b|` for `a` at least as long as `b`; returns whether `a < b`.
fn abs_diff(out: &mut [u64], a: &[u64], b: &[u64]) -> bool {
    out.copy_from_slice(a);
    let less = trimmed(&a[b.len()..]).is_empty() && cmp_same_len(&a[..b.len()], b) == Ordering::Less;
    if less {
        // The limbs of `a` above `b` are zero.
        sub_from(&mut out[..b.len()], b);
    } else {
        sub_assign(out, b);
    }
    less
}

/// Toom-3 with `third`-limb parts: evaluates both factors at 0, 1, -1, -2
/// and infinity, multiplies pointwise and interpolates (Bodrato's sequence).
/// Squares `a` when `b` is `None`.
///
/// Intermediate values can be negative, so they are kept in two's complement
/// in `width` limbs, enough for every value that occurs.
fn toom3(out: &mut [u64], a: &[u64], b: Option<&[u64]>, third: usize) {
    let width = 2 * third + 2;
    let product = |x: &Point, y: Option<&Point>| -> Vec<u64> {
        let mut p = vec![0; width];
        match y {
            Some(y) => mul_to(&mut p, &x.magnitude, &y.magnitude),
            None => sqr_to(&mut p, &x.magnitude),
        }
        if y.is_some_and(|y| x.negative != y.negative) {
            super::negate(&mut p);
        }
        p
    };

    let [a1, am1, am2] = evaluate(a, third);
    let (mut r1, rm1, rm2) = match b.map(|b| evaluate(b, third)) {
        Some([b1, bm1, bm2]) => (product(&a1, Some(&b1)), product(&am1, Some(&bm1)), product(&am2, Some(&bm2))),
        None => (product(&a1, None), product(&am1, None), product(&am2, None)),
    };
    let (low, rest) = out.split_at_mut(2 * third);
    let (middle, high) = rest.split_at_mut(2 * third);
    match b {
        Some(b) => {
            mul_to(low, &a[..third], &b[..third]);
            mul_to(high, &a[2 * third..], &b[2 * third..]);
        }
        None => {
            sqr_to(low, &a[..third]);
            sqr_to(high, &a[2 * third..]);
        }
    }
    middle.fill(0);

    // r3 = (r(-2) - r(1)) / 3
    let mut r3 = rm2;
    sub_assign(&mut r3, &r1);
    divide_exact_by_3(&mut r3);
    // r1 = (r(1) - r(-1)) / 2
    sub_assign(&mut r1, &rm1);
    halve(&mut r1);
    // r2 = r(-1) - r(0)
    let mut r2 = rm1;
    sub_assign(&mut r2, low);
    // r3 = (r2 - r3) / 2 + 2 r(inf)
    super::negate(&mut r3);
    add_assign(&mut r3, &r2);
    halve(&mut r3);
    add_assign(&mut r3, high);
    add_assign(&mut r3, high);
    // r2 = r2 + r1 - r(inf)
    add_assign(&mut r2, &r1);
    sub_assign(&mut r2, high);
    // r1 = r1 - r3
    sub_assign(&mut r1, &r3);

    // The coefficients are non-negative now.
    add_assign(&mut out[third..], trimmed(&r1));
    add_assign(&mut out[2 * third..], trimmed(&r2));
    add_assign(&mut out[3 * third..], trimmed(&r3));
}

/// A Toom-3 evaluation: a sign and a magnitude of `third + 1` limbs.
struct Point {
    negative: bool,
    magnitude: Vec<u64>,
}

/// `x0 + x1 t + x2 t²` at 1, -1 and -2.
fn evaluate(x: &[u64], third: usize) -> [Point; 3] {
    let (x0, x1, x2) = (&x[..third], &x[third..2 * third], &x[2 * third..]);
    let mut sum = vec![0; third + 1];
    sum[..third].copy_from_slice(x0);
    add_assign(&mut sum, x2);

    let mut at_1 = sum.clone();
    add_assign(&mut at_1, x1);

    // One spare limb keeps the sign of the two's complement values.
    let mut at_minus_1 = sum;
    sub_assign(&mut at_minus_1, x1);

    let mut at_minus_2 = at_minus_1.clone();
    add_assign(&mut at_minus_2, x2);
    shl_bits(&mut at_minus_2, 1);
    sub_assign(&mut at_minus_2, x0);

    let signed = |mut magnitude: Vec<u64>| {
        let negative = magnitude[third] >> 63 != 0;
        if negative {
            super::negate(&mut magnitude);
        }
        Point { negative, magnitude }
    };
    [Point { negative: false, magnitude: at_1 }, signed(at_minus_1), signed(at_minus_2)]
}

/// Halves an even two's complement value.
fn halve(x: &mut [u64]) {
    let sign = x[x.len() - 1] & (1 << 63);
    super::shr_bits(x, 1);
    let top = x.len() - 1;
    x[top] |= sign;
}

/// Divides a two's complement multiple of 3 by 3, limb by limb from the low
/// end with the inverse of 3 modulo 2^64.
fn divide_exact_by_3(x: &mut [u64]) {
    const INVERSE: u64 = 0xAAAA_AAAA_AAAA_AAAB;
    let mut borrow = 0;
    for limb in x {
        let (value, under) = limb.overflowing_sub(borrow);
        let quotient = value.wrapping_mul(INVERSE);
        *limb = quotient;
        borrow = ((u128::from(quotient) * 3) >> 64) as u64 + u64::from(under);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::Rng;

    fn schoolbook(a: &[u64], b: &[u64]) -> Vec<u64> {
        let mut out = vec![0; a.len() + b.len()];
        mul_schoolbook(&mut out, a, b);
        out
    }

    #[test]
    fn every_algorithm_agrees_with_schoolbook() {
        let mut rng = Rng::new(1);
        for (n, m) in [
            (1, 1),
            (40, 3),
            (32, 32),
            (33, 32),
            (63, 32),
            (64, 32),
            (65, 33),
            (127, 65),
            (200, 170),
            (500, 33),
            (256, 256),
            (257, 256),
            (400, 266),
            (400, 268),
            (769, 513),
            (800, 800),
            (1500, 300),
        ] {
            for _ in 0..4 {
                let (a, b) = (rng.limbs(n), rng.limbs(m));
                let mut out = vec![7; n + m];
                mul_to(&mut out, &a, &b);
                assert_eq!(out, schoolbook(&a, &b), "{n} x {m}");
                mul_to(&mut out, &b, &a);
                assert_eq!(out, schoolbook(&a, &b), "{m} x {n}");
            }
        }
        for n in [1, 2, 47, 48, 49, 97, 255, 256, 257, 258, 900] {
            for _ in 0..4 {
                let a = rng.limbs(n);
                let mut out = vec![7; 2 * n];
                sqr_to(&mut out, &a);
                assert_eq!(out, schoolbook(&a, &a), "{n} squared");
            }
        }
    }

    /// Every shape up to a few recursion levels fits the scratch space.
    #[test]
    fn scratch_is_enough_for_every_shape() {
        let mut rng = Rng::new(8);
        let (a, b) = (rng.limbs(300), rng.limbs(300));
        for n in KARATSUBA_THRESHOLD..300 {
            for m in (KARATSUBA_THRESHOLD..=n).step_by(5) {
                let mut out = vec![0; n + m];
                mul_to(&mut out, &a[..n], &b[..m]);
                // The product modulo 2^64 - 1.
                let fold = |x: &[u64]| {
                    x.iter().fold(0u64, |sum, &x| {
                        let (sum, carry) = sum.overflowing_add(x);
                        sum + u64::from(carry)
                    })
                };
                let product = u128::from(fold(&a[..n])) * u128::from(fold(&b[..m]));
                assert_eq!(fold(&out) % u64::MAX, fold(&[product as u64, (product >> 64) as u64]) % u64::MAX);
            }
        }
    }

    #[test]
    fn all_ones_and_sparse_factors() {
        for n in [31, 32, 48, 100, 256, 257, 600] {
            let ones = vec![u64::MAX; n];
            let mut sparse = vec![0; n];
            sparse[0] = 1;
            sparse[n - 1] = 1 << 63;
            for (a, b) in [(&ones, &ones), (&ones, &sparse), (&sparse, &sparse)] {
                let mut out = vec![0; 2 * n];
                mul_to(&mut out, a, b);
                assert_eq!(out, schoolbook(a, b));
            }
            let mut out = vec![0; 2 * n];
            sqr_to(&mut out, &ones);
            assert_eq!(out, schoolbook(&ones, &ones));
        }
    }
}
