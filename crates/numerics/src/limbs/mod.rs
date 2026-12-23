//! Arithmetic on magnitudes: little-endian slices of 64-bit limbs
//! (`BigIntegerCalculator`).
//!
//! Unless a function says otherwise its inputs may have leading (high) zero
//! limbs, and its outputs may too.

mod div;
mod gcd;
mod mod_pow;
mod mul;
mod radix;

pub(crate) use div::{div_rem, div_rem_limb, rem_limb};
pub(crate) use gcd::gcd;
pub(crate) use mod_pow::mod_pow;
pub(crate) use mul::{mul, pow, sqr};
pub(crate) use radix::{CHUNK_DIGITS, from_decimal, to_decimal};

use std::cmp::Ordering;

pub(crate) const LIMB_BITS: usize = u64::BITS as usize;

/// `x` without its high zero limbs.
#[inline]
pub(crate) fn trimmed(x: &[u64]) -> &[u64] {
    let mut n = x.len();
    while n > 0 && x[n - 1] == 0 {
        n -= 1;
    }
    &x[..n]
}

/// Drops the high zero limbs of `x`.
#[inline]
pub(crate) fn trim(x: &mut Vec<u64>) {
    x.truncate(trimmed(x).len());
}

/// Compares two magnitudes without high zero limbs.
pub(crate) fn cmp(a: &[u64], b: &[u64]) -> Ordering {
    debug_assert!(a.last() != Some(&0) && b.last() != Some(&0));
    a.len().cmp(&b.len()).then_with(|| cmp_same_len(a, b))
}

/// Compares two magnitudes of the same length.
fn cmp_same_len(a: &[u64], b: &[u64]) -> Ordering {
    debug_assert_eq!(a.len(), b.len());
    a.iter().rev().cmp(b.iter().rev())
}

/// `a + b + carry`, updating `carry`.
#[inline(always)]
fn add_carry(a: u64, b: u64, carry: &mut bool) -> u64 {
    let (sum, c1) = a.overflowing_add(b);
    let (sum, c2) = sum.overflowing_add(u64::from(*carry));
    *carry = c1 | c2;
    sum
}

/// `a - b - borrow`, updating `borrow`.
#[inline(always)]
fn sub_borrow(a: u64, b: u64, borrow: &mut bool) -> u64 {
    let (diff, b1) = a.overflowing_sub(b);
    let (diff, b2) = diff.overflowing_sub(u64::from(*borrow));
    *borrow = b1 | b2;
    diff
}

/// `a += b`, returning the carry. `a` is at least as long as `b`.
pub(crate) fn add_assign(a: &mut [u64], b: &[u64]) -> bool {
    let (low, high) = a.split_at_mut(b.len());
    let mut carry = false;
    // Groups of four compile to a chain of add-with-carry instructions.
    let mut low = low.chunks_exact_mut(4);
    let mut b = b.chunks_exact(4);
    for (x, y) in (&mut low).zip(&mut b) {
        x[0] = add_carry(x[0], y[0], &mut carry);
        x[1] = add_carry(x[1], y[1], &mut carry);
        x[2] = add_carry(x[2], y[2], &mut carry);
        x[3] = add_carry(x[3], y[3], &mut carry);
    }
    for (x, &y) in low.into_remainder().iter_mut().zip(b.remainder()) {
        *x = add_carry(*x, y, &mut carry);
    }
    carry && add_one(high)
}

/// `a += 1`, returning the carry.
pub(crate) fn add_one(a: &mut [u64]) -> bool {
    for x in a {
        *x = x.wrapping_add(1);
        if *x != 0 {
            return false;
        }
    }
    true
}

/// `a -= b`, returning the borrow. `a` is at least as long as `b`.
pub(crate) fn sub_assign(a: &mut [u64], b: &[u64]) -> bool {
    let (low, high) = a.split_at_mut(b.len());
    let mut borrow = false;
    let mut low = low.chunks_exact_mut(4);
    let mut b = b.chunks_exact(4);
    for (x, y) in (&mut low).zip(&mut b) {
        x[0] = sub_borrow(x[0], y[0], &mut borrow);
        x[1] = sub_borrow(x[1], y[1], &mut borrow);
        x[2] = sub_borrow(x[2], y[2], &mut borrow);
        x[3] = sub_borrow(x[3], y[3], &mut borrow);
    }
    for (x, &y) in low.into_remainder().iter_mut().zip(b.remainder()) {
        *x = sub_borrow(*x, y, &mut borrow);
    }
    borrow && sub_one(high)
}

/// `a -= 1`, returning the borrow.
pub(crate) fn sub_one(a: &mut [u64]) -> bool {
    for x in a {
        let zero = *x == 0;
        *x = x.wrapping_sub(1);
        if !zero {
            return false;
        }
    }
    true
}

/// `a = b - a` for `a <= b` of the same length.
pub(crate) fn sub_from(a: &mut [u64], b: &[u64]) {
    debug_assert_eq!(a.len(), b.len());
    let mut borrow = false;
    for (x, &y) in a.iter_mut().zip(b) {
        *x = sub_borrow(y, *x, &mut borrow);
    }
    debug_assert!(!borrow);
}

/// `a = a * m + add`, returning the high limb.
pub(crate) fn mul_limb(a: &mut [u64], m: u64, add: u64) -> u64 {
    let mut carry = add;
    for x in a {
        let p = u128::from(*x) * u128::from(m) + u128::from(carry);
        *x = p as u64;
        carry = (p >> 64) as u64;
    }
    carry
}

/// `acc += b * m` over the low `b.len()` limbs of `acc`, returning the high
/// limb.
#[inline]
fn add_mul(acc: &mut [u64], b: &[u64], m: u64) -> u64 {
    let mut carry = 0u64;
    for (x, &y) in acc.iter_mut().zip(b) {
        let p = u128::from(y) * u128::from(m) + u128::from(*x) + u128::from(carry);
        *x = p as u64;
        carry = (p >> 64) as u64;
    }
    carry
}

/// `acc -= b * m` over the low `b.len()` limbs of `acc`, returning the
/// borrow.
#[inline]
fn sub_mul(acc: &mut [u64], b: &[u64], m: u64) -> u64 {
    let mut carry = 0u64;
    for (x, &y) in acc.iter_mut().zip(b) {
        let p = u128::from(y) * u128::from(m) + u128::from(carry);
        let (diff, borrow) = x.overflowing_sub(p as u64);
        *x = diff;
        carry = (p >> 64) as u64 + u64::from(borrow);
    }
    carry
}

/// `a <<= shift` for `shift < 64`, returning the bits shifted out.
pub(crate) fn shl_bits(a: &mut [u64], shift: u32) -> u64 {
    if shift == 0 {
        return 0;
    }
    let mut carry = 0;
    for x in a {
        let v = *x;
        *x = (v << shift) | carry;
        carry = v >> (64 - shift);
    }
    carry
}

/// `a >>= shift` for `shift < 64`, returning whether a set bit was shifted
/// out.
pub(crate) fn shr_bits(a: &mut [u64], shift: u32) -> bool {
    if shift == 0 {
        return false;
    }
    let mut carry = 0;
    for x in a.iter_mut().rev() {
        let v = *x;
        *x = (v >> shift) | carry;
        carry = v << (64 - shift);
    }
    carry != 0
}

/// The number of trailing zero bits of a non-zero magnitude.
pub(crate) fn trailing_zeros(a: &[u64]) -> u64 {
    let limbs = a.iter().take_while(|&&x| x == 0).count();
    limbs as u64 * 64 + a.get(limbs).map_or(0, |x| u64::from(x.trailing_zeros()))
}

/// The number of significant bits of a magnitude without high zero limbs.
pub(crate) fn bit_length(a: &[u64]) -> u64 {
    a.last().map_or(0, |top| a.len() as u64 * 64 - u64::from(top.leading_zeros()))
}

/// `a << shift` as a new magnitude.
pub(crate) fn shl(a: &[u64], shift: u64) -> Vec<u64> {
    // A limb count beyond `usize` (32-bit targets) fails to allocate.
    let zeros = usize::try_from(shift / 64).unwrap_or(usize::MAX);
    let len = zeros.saturating_add(a.len() + 1);
    let mut out = Vec::with_capacity(len);
    out.resize(zeros, 0);
    out.extend_from_slice(a);
    let carry = shl_bits(&mut out[zeros..], (shift % 64) as u32);
    if carry != 0 {
        out.push(carry);
    }
    out
}

/// Replaces `a` with its two's complement within its own length.
pub(crate) fn negate(a: &mut [u64]) {
    for x in a.iter_mut() {
        *x = !*x;
    }
    add_one(a);
}
