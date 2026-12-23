//! The operators, on every mix of values and references and with every
//! primitive integer on either side.

use crate::big_integer::{BigInteger, Magnitude};
use crate::convert::Primitive;
use crate::limbs;
use std::borrow::Borrow;
use std::cmp::Ordering;
use std::iter::{Product, Sum};
use std::ops::{
    Add, AddAssign, BitAnd, BitAndAssign, BitOr, BitOrAssign, BitXor, BitXorAssign, Div, DivAssign, Mul, MulAssign,
    Neg, Not, Rem, RemAssign, Shl, ShlAssign, Shr, ShrAssign, Sub, SubAssign,
};

/// `|a| + |b|`, or `|a| - |b|` when the signs differ, with one allocation.
fn add_new(a: &BigInteger, b: &BigInteger, b_negative: bool) -> BigInteger {
    if let (&Magnitude::Small(x), &Magnitude::Small(y)) = (&a.magnitude, &b.magnitude) {
        return add_small(a.negative, x, b_negative, y);
    }
    // Copy the longer operand, with room for a carry.
    let a_longer = a.magnitude >= b.magnitude;
    let ((long, negative), short) = if a_longer { ((a, a.negative), b) } else { ((b, b_negative), a) };
    let mut out = Vec::with_capacity(long.limbs().len() + 1);
    out.extend_from_slice(long.limbs());
    if a.negative == b_negative {
        if limbs::add_assign(&mut out, short.limbs()) {
            out.push(1);
        }
    } else {
        limbs::sub_assign(&mut out, short.limbs());
    }
    BigInteger::from_limbs(negative, out)
}

/// The native case: both magnitudes fit a `u64`.
#[inline]
fn add_small(a_negative: bool, a: u64, b_negative: bool, b: u64) -> BigInteger {
    if a_negative == b_negative {
        match a.checked_add(b) {
            Some(sum) => BigInteger::from_u64(a_negative, sum),
            None => BigInteger::from_u128(a_negative, u128::from(a) + u128::from(b)),
        }
    } else if a >= b {
        BigInteger::from_u64(a_negative, a - b)
    } else {
        BigInteger::from_u64(b_negative, b - a)
    }
}

/// `a += b`, or `a -= b` when `b_negative` is flipped, in `a`'s storage.
fn add_in_place(a: &mut BigInteger, b: &BigInteger, b_negative: bool) {
    let Magnitude::Large(out) = &mut a.magnitude else {
        *a = add_new(a, b, b_negative);
        return;
    };
    let short = b.limbs();
    if a.negative == b_negative {
        if out.len() < short.len() {
            out.resize(short.len(), 0);
        }
        if limbs::add_assign(out, short) {
            out.push(1);
        }
        return;
    }
    match limbs::cmp(out, short) {
        Ordering::Less => {
            out.resize(short.len(), 0);
            limbs::sub_from(out, short);
            a.negative = b_negative;
        }
        _ => {
            limbs::sub_assign(out, short);
        }
    }
    normalize(a);
}

/// Restores the invariants after the limbs of a large value changed.
fn normalize(value: &mut BigInteger) {
    if let Magnitude::Large(limbs) = &mut value.magnitude {
        *value = BigInteger::from_limbs(value.negative, std::mem::take(limbs));
    }
}

fn mul_new(a: &BigInteger, b: &BigInteger) -> BigInteger {
    let negative = a.negative != b.negative;
    match (&a.magnitude, &b.magnitude) {
        (&Magnitude::Small(x), &Magnitude::Small(y)) => BigInteger::from_u128(negative, u128::from(x) * u128::from(y)),
        (Magnitude::Large(long), &Magnitude::Small(m)) | (&Magnitude::Small(m), Magnitude::Large(long)) => {
            let mut out = Vec::with_capacity(long.len() + 1);
            out.extend_from_slice(long);
            let carry = limbs::mul_limb(&mut out, m, 0);
            out.push(carry);
            BigInteger::from_limbs(negative, out)
        }
        (Magnitude::Large(x), Magnitude::Large(y)) => {
            // Squaring is cheaper, and `&x * &x` is how one writes it.
            let product = if std::ptr::eq(x, y) { limbs::sqr(x) } else { limbs::mul(x, y) };
            BigInteger::from_limbs(negative, product)
        }
    }
}

fn mul_in_place(a: &mut BigInteger, b: &BigInteger) {
    match (&mut a.magnitude, &b.magnitude) {
        (Magnitude::Large(out), &Magnitude::Small(m)) => {
            let carry = limbs::mul_limb(out, m, 0);
            if carry != 0 {
                out.push(carry);
            }
            a.negative ^= b.negative;
            normalize(a);
        }
        _ => *a = mul_new(a, b),
    }
}

#[cold]
#[inline(never)]
#[track_caller]
fn panic_divide_by_zero() -> ! {
    panic!("attempted to divide a BigInteger by zero")
}

#[inline]
#[track_caller]
fn div_new(a: &BigInteger, b: &BigInteger) -> BigInteger {
    if b.is_zero() {
        panic_divide_by_zero();
    }
    match (&a.magnitude, &b.magnitude) {
        (Magnitude::Small(x), Magnitude::Small(y)) => BigInteger::from_u64(a.negative != b.negative, x / y),
        _ => a.div_rem(b).map_or(BigInteger::ZERO, |(quotient, _)| quotient),
    }
}

#[inline]
#[track_caller]
fn rem_new(a: &BigInteger, b: &BigInteger) -> BigInteger {
    match (&a.magnitude, &b.magnitude) {
        (_, Magnitude::Small(0)) => panic_divide_by_zero(),
        (Magnitude::Small(x), Magnitude::Small(y)) => BigInteger::from_u64(a.negative, x % y),
        (Magnitude::Large(x), &Magnitude::Small(y)) => BigInteger::from_u64(a.negative, limbs::rem_limb(x, y)),
        _ => a.div_rem(b).map_or(BigInteger::ZERO, |(_, rest)| rest),
    }
}

#[track_caller]
fn div_in_place(a: &mut BigInteger, b: &BigInteger) {
    match (&mut a.magnitude, &b.magnitude) {
        (Magnitude::Large(quotient), &Magnitude::Small(divisor)) if divisor != 0 => {
            limbs::div_rem_limb(quotient, divisor);
            a.negative ^= b.negative;
            normalize(a);
        }
        _ => *a = div_new(a, b),
    }
}

/// The right operand of the [`BigInteger`] operators: a `BigInteger`, a
/// reference to one, or any primitive integer.
///
/// One implementation of each operator over this trait, rather than one per
/// type, lets the compiler see that `value + 1` is a `BigInteger` before it
/// knows the type of `1`.
pub trait BigIntegerOperand: sealed::Sealed {
    /// The operand as something to borrow a `BigInteger` from.
    #[doc(hidden)]
    fn into_operand(self) -> impl Borrow<BigInteger>;
}

mod sealed {
    pub trait Sealed {}
}

impl sealed::Sealed for BigInteger {}
impl BigIntegerOperand for BigInteger {
    #[inline]
    fn into_operand(self) -> impl Borrow<BigInteger> {
        self
    }
}

impl sealed::Sealed for &BigInteger {}
impl BigIntegerOperand for &BigInteger {
    #[inline]
    fn into_operand(self) -> impl Borrow<BigInteger> {
        self
    }
}

macro_rules! primitive_operands {
    ($($t:ty)*) => {$(
        impl sealed::Sealed for $t {}
        impl BigIntegerOperand for $t {
            #[inline]
            fn into_operand(self) -> impl Borrow<BigInteger> {
                BigInteger::from(self)
            }
        }
    )*};
}

primitive_operands!(i8 u8 i16 u16 i32 u32 i64 u64 i128 u128 isize usize);

/// Implements a binary operator and its assigning form for values,
/// references and primitives from a function on references and one in place.
macro_rules! binary_operator {
    ($op:ident $method:ident, $assign:ident $assign_method:ident, $new:expr, $in_place:expr) => {
        impl<T: BigIntegerOperand> $op<T> for BigInteger {
            type Output = BigInteger;
            #[inline]
            #[track_caller]
            fn $method(mut self, right: T) -> BigInteger {
                $in_place(&mut self, right.into_operand().borrow());
                self
            }
        }

        impl<T: BigIntegerOperand> $op<T> for &BigInteger {
            type Output = BigInteger;
            #[inline]
            #[track_caller]
            fn $method(self, right: T) -> BigInteger {
                $new(self, right.into_operand().borrow())
            }
        }

        impl<T: BigIntegerOperand> $assign<T> for BigInteger {
            #[inline]
            #[track_caller]
            fn $assign_method(&mut self, right: T) {
                $in_place(self, right.into_operand().borrow());
            }
        }

        binary_operator!(@primitive_left $op $method, $new;
            i8 u8 i16 u16 i32 u32 i64 u64 i128 u128 isize usize);
    };
    (@primitive_left $op:ident $method:ident, $new:expr; $($t:ty)*) => {$(
        impl $op<BigInteger> for $t {
            type Output = BigInteger;
            #[inline]
            #[track_caller]
            fn $method(self, right: BigInteger) -> BigInteger {
                $new(&BigInteger::from(self), &right)
            }
        }

        impl $op<&BigInteger> for $t {
            type Output = BigInteger;
            #[inline]
            #[track_caller]
            fn $method(self, right: &BigInteger) -> BigInteger {
                $new(&BigInteger::from(self), right)
            }
        }
    )*};
}

binary_operator!(
    Add add, AddAssign add_assign,
    |a: &BigInteger, b: &BigInteger| add_new(a, b, b.negative),
    |a: &mut BigInteger, b: &BigInteger| add_in_place(a, b, b.negative)
);
// Subtracting zero is adding a "negative zero": harmless, as only its
// magnitude is added.
binary_operator!(
    Sub sub, SubAssign sub_assign,
    |a: &BigInteger, b: &BigInteger| add_new(a, b, !b.negative),
    |a: &mut BigInteger, b: &BigInteger| add_in_place(a, b, !b.negative)
);
binary_operator!(Mul mul, MulAssign mul_assign, mul_new, mul_in_place);
binary_operator!(Div div, DivAssign div_assign, div_new, div_in_place);
binary_operator!(Rem rem, RemAssign rem_assign, rem_new, |a: &mut BigInteger, b: &BigInteger| *a = rem_new(a, b));
binary_operator!(BitAnd bitand, BitAndAssign bitand_assign, and_new, |a: &mut BigInteger, b: &BigInteger| {
    *a = and_new(a, b)
});
binary_operator!(BitOr bitor, BitOrAssign bitor_assign, or_new, |a: &mut BigInteger, b: &BigInteger| {
    *a = or_new(a, b)
});
binary_operator!(BitXor bitxor, BitXorAssign bitxor_assign, xor_new, |a: &mut BigInteger, b: &BigInteger| {
    *a = xor_new(a, b)
});

/// The limbs of the infinite two's complement form, lowest first.
fn twos_complement(value: &BigInteger) -> impl Iterator<Item = u64> + '_ {
    let mut carry = value.negative;
    let sign = if value.negative { u64::MAX } else { 0 };
    value.limbs().iter().copied().chain(std::iter::repeat(0)).map(move |limb| {
        let (limb, overflow) = (limb ^ sign).overflowing_add(u64::from(carry));
        carry = overflow;
        limb
    })
}

/// A bitwise operator on two's complement forms, as .NET defines it for
/// negative numbers.
#[inline]
fn bitwise(a: &BigInteger, b: &BigInteger, op: impl Fn(u64, u64) -> u64) -> BigInteger {
    if let (&Magnitude::Small(x), &Magnitude::Small(y), false, false) =
        (&a.magnitude, &b.magnitude, a.negative, b.negative)
    {
        return BigInteger::from_u64(false, op(x, y));
    }
    // One limb more than the longer operand holds the result's sign.
    let len = a.limbs().len().max(b.limbs().len()) + 1;
    let mut out = Vec::with_capacity(len);
    out.extend(twos_complement(a).zip(twos_complement(b)).take(len).map(|(x, y)| op(x, y)));
    let negative = out[len - 1] >> 63 != 0;
    if negative {
        limbs::negate(&mut out);
    }
    BigInteger::from_limbs(negative, out)
}

fn and_new(a: &BigInteger, b: &BigInteger) -> BigInteger {
    bitwise(a, b, |x, y| x & y)
}

fn or_new(a: &BigInteger, b: &BigInteger) -> BigInteger {
    bitwise(a, b, |x, y| x | y)
}

fn xor_new(a: &BigInteger, b: &BigInteger) -> BigInteger {
    bitwise(a, b, |x, y| x ^ y)
}

impl Neg for BigInteger {
    type Output = BigInteger;
    #[inline]
    fn neg(mut self) -> BigInteger {
        self.negative = !self.negative && !self.is_zero();
        self
    }
}

impl Neg for &BigInteger {
    type Output = BigInteger;
    #[inline]
    fn neg(self) -> BigInteger {
        -self.clone()
    }
}

/// `~value`, which is `-value - 1`.
impl Not for BigInteger {
    type Output = BigInteger;
    #[inline]
    fn not(self) -> BigInteger {
        -self - 1
    }
}

impl Not for &BigInteger {
    type Output = BigInteger;
    #[inline]
    fn not(self) -> BigInteger {
        -(self + 1)
    }
}

/// `value << shift`; a negative shift goes right.
fn shift_left(value: &BigInteger, shift: i32) -> BigInteger {
    if shift < 0 {
        return shift_right_by(value, shift.unsigned_abs());
    }
    shift_left_by(value, shift.unsigned_abs())
}

/// `value >> shift`, rounding toward negative infinity; a negative shift
/// goes left.
fn shift_right(value: &BigInteger, shift: i32) -> BigInteger {
    if shift < 0 {
        return shift_left_by(value, shift.unsigned_abs());
    }
    shift_right_by(value, shift.unsigned_abs())
}

pub(crate) fn shift_left_by(value: &BigInteger, shift: u32) -> BigInteger {
    match value.magnitude {
        Magnitude::Small(0) => BigInteger::ZERO,
        Magnitude::Small(x) if shift <= x.leading_zeros() && shift < 64 => {
            BigInteger::from_u64(value.negative, x << shift)
        }
        _ => BigInteger::from_limbs(value.negative, limbs::shl(value.limbs(), u64::from(shift))),
    }
}

pub(crate) fn shift_right_by(value: &BigInteger, shift: u32) -> BigInteger {
    let limbs = value.limbs();
    let (skipped, bits) = ((shift / 64) as usize, shift % 64);
    if skipped >= limbs.len() {
        return if value.negative { BigInteger::MINUS_ONE } else { BigInteger::ZERO };
    }
    if let (&Magnitude::Small(x), false) = (&value.magnitude, value.negative) {
        return BigInteger::from_u64(false, x >> bits);
    }
    let mut out = limbs[skipped..].to_vec();
    let lost = limbs::shr_bits(&mut out, bits) || limbs[..skipped].iter().any(|&x| x != 0);
    // The magnitude was rounded down; a negative number rounds the other way.
    if value.negative && lost && limbs::add_one(&mut out) {
        out.push(1);
    }
    BigInteger::from_limbs(value.negative, out)
}

macro_rules! shift_operator {
    ($op:ident $method:ident, $assign:ident $assign_method:ident, $function:ident, $doc:expr) => {
        #[doc = $doc]
        impl $op<i32> for &BigInteger {
            type Output = BigInteger;
            #[inline]
            fn $method(self, shift: i32) -> BigInteger {
                $function(self, shift)
            }
        }

        #[doc = $doc]
        impl $op<i32> for BigInteger {
            type Output = BigInteger;
            #[inline]
            fn $method(self, shift: i32) -> BigInteger {
                $function(&self, shift)
            }
        }

        #[doc = $doc]
        impl $assign<i32> for BigInteger {
            #[inline]
            fn $assign_method(&mut self, shift: i32) {
                *self = $function(self, shift);
            }
        }
    };
}

shift_operator!(Shl shl, ShlAssign shl_assign, shift_left, "Like .NET, a negative shift goes right.");
shift_operator!(
    Shr shr, ShrAssign shr_assign, shift_right,
    "Rounds toward negative infinity. Like .NET, a negative shift goes left."
);

impl Sum for BigInteger {
    fn sum<I: Iterator<Item = BigInteger>>(iter: I) -> Self {
        iter.fold(Self::ZERO, |sum, x| sum + x)
    }
}

impl<'a> Sum<&'a BigInteger> for BigInteger {
    fn sum<I: Iterator<Item = &'a BigInteger>>(iter: I) -> Self {
        iter.fold(Self::ZERO, |sum, x| sum + x)
    }
}

impl Product for BigInteger {
    fn product<I: Iterator<Item = BigInteger>>(iter: I) -> Self {
        iter.fold(Self::ONE, |product, x| product * x)
    }
}

impl<'a> Product<&'a BigInteger> for BigInteger {
    fn product<I: Iterator<Item = &'a BigInteger>>(iter: I) -> Self {
        iter.fold(Self::ONE, |product, x| product * x)
    }
}

/// Comparisons with primitive integers.
macro_rules! compare_with {
    ($($t:ty)*) => {$(
        impl PartialEq<$t> for BigInteger {
            #[inline]
            fn eq(&self, other: &$t) -> bool {
                self.negative == other.below_zero() && self.as_u128() == Some(other.unsigned_abs_u128())
            }
        }

        impl PartialEq<BigInteger> for $t {
            #[inline]
            fn eq(&self, other: &BigInteger) -> bool {
                other == self
            }
        }

        impl PartialOrd<$t> for BigInteger {
            #[inline]
            fn partial_cmp(&self, other: &$t) -> Option<Ordering> {
                Some(self.cmp(&BigInteger::from(*other)))
            }
        }

        impl PartialOrd<BigInteger> for $t {
            #[inline]
            fn partial_cmp(&self, other: &BigInteger) -> Option<Ordering> {
                Some(BigInteger::from(*self).cmp(other))
            }
        }
    )*};
}

compare_with!(i8 u8 i16 u16 i32 u32 i64 u64 i128 u128 isize usize);
