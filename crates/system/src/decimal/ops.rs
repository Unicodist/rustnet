//! The operators, between decimals and with integers on either side.

use super::{Decimal, OVERFLOW, arithmetic};
use std::cmp::Ordering;
use std::iter::{Product, Sum};
use std::ops::{Add, AddAssign, Div, DivAssign, Mul, MulAssign, Neg, Rem, RemAssign, Sub, SubAssign};

#[cold]
#[inline(never)]
#[track_caller]
fn panic_overflow() -> ! {
    panic!("{OVERFLOW}")
}

#[cold]
#[inline(never)]
#[track_caller]
fn panic_divide_by_zero() -> ! {
    panic!("attempted to divide a Decimal by zero")
}

#[inline]
#[track_caller]
fn or_panic(result: Option<Decimal>) -> Decimal {
    match result {
        Some(value) => value,
        None => panic_overflow(),
    }
}

/// The right operand of the [`Decimal`] operators: a `Decimal`, a reference
/// to one, or an integer of up to 64 bits, which C# converts implicitly.
///
/// There is no implementation for `f32` and `f64`, as C# has no such operators
/// either.
#[diagnostic::on_unimplemented(
    message = "a `Decimal` can't be combined with `{Self}`",
    note = "write number literals as `decimal!(1.5)`, and convert floating-point values with `Decimal::try_from(value)?`"
)]
pub trait DecimalOperand: sealed::Sealed {
    #[doc(hidden)]
    fn into_decimal(self) -> Decimal;
}

mod sealed {
    pub trait Sealed {}
}

impl sealed::Sealed for Decimal {}
impl DecimalOperand for Decimal {
    #[inline]
    fn into_decimal(self) -> Decimal {
        self
    }
}

impl sealed::Sealed for &Decimal {}
impl DecimalOperand for &Decimal {
    #[inline]
    fn into_decimal(self) -> Decimal {
        *self
    }
}

#[inline]
#[track_caller]
fn add(left: Decimal, right: Decimal) -> Decimal {
    or_panic(arithmetic::add(left, right, false))
}

#[inline]
#[track_caller]
fn sub(left: Decimal, right: Decimal) -> Decimal {
    or_panic(arithmetic::add(left, right, true))
}

#[inline]
#[track_caller]
fn mul(left: Decimal, right: Decimal) -> Decimal {
    or_panic(arithmetic::multiply(left, right))
}

#[inline]
#[track_caller]
fn div(left: Decimal, right: Decimal) -> Decimal {
    if right.is_zero() {
        panic_divide_by_zero();
    }
    or_panic(arithmetic::divide(left, right))
}

#[inline]
#[track_caller]
fn rem(left: Decimal, right: Decimal) -> Decimal {
    if right.is_zero() {
        panic_divide_by_zero();
    }
    arithmetic::remainder(left, right)
}

macro_rules! binary_operator {
    ($op:ident $method:ident, $assign:ident $assign_method:ident) => {
        impl<T: DecimalOperand> $op<T> for Decimal {
            type Output = Decimal;
            #[inline]
            #[track_caller]
            fn $method(self, right: T) -> Decimal {
                $method(self, right.into_decimal())
            }
        }

        impl<T: DecimalOperand> $op<T> for &Decimal {
            type Output = Decimal;
            #[inline]
            #[track_caller]
            fn $method(self, right: T) -> Decimal {
                $method(*self, right.into_decimal())
            }
        }

        impl<T: DecimalOperand> $assign<T> for Decimal {
            #[inline]
            #[track_caller]
            fn $assign_method(&mut self, right: T) {
                *self = $method(*self, right.into_decimal());
            }
        }

        binary_operator!(@integer_left $op $method; i8 u8 i16 u16 i32 u32 i64 u64 isize usize);
    };
    (@integer_left $op:ident $method:ident; $($t:ty)*) => {$(
        impl $op<Decimal> for $t {
            type Output = Decimal;
            #[inline]
            #[track_caller]
            fn $method(self, right: Decimal) -> Decimal {
                $method(Decimal::from(self), right)
            }
        }

        impl $op<&Decimal> for $t {
            type Output = Decimal;
            #[inline]
            #[track_caller]
            fn $method(self, right: &Decimal) -> Decimal {
                $method(Decimal::from(self), *right)
            }
        }
    )*};
}

binary_operator!(Add add, AddAssign add_assign);
binary_operator!(Sub sub, SubAssign sub_assign);
binary_operator!(Mul mul, MulAssign mul_assign);
binary_operator!(Div div, DivAssign div_assign);
binary_operator!(Rem rem, RemAssign rem_assign);

impl Neg for Decimal {
    type Output = Decimal;
    #[inline]
    fn neg(self) -> Decimal {
        self.negate()
    }
}

impl Neg for &Decimal {
    type Output = Decimal;
    #[inline]
    fn neg(self) -> Decimal {
        self.negate()
    }
}

/// Integers as operands, and compared with a `Decimal` on the left.
///
/// The other way around, `i32: PartialEq<Decimal>` would make
/// `n == text.parse().unwrap()` ambiguous for every `i32` in a program.
macro_rules! integers {
    ($($t:ty)*) => {$(
        impl sealed::Sealed for $t {}
        impl DecimalOperand for $t {
            #[inline]
            fn into_decimal(self) -> Decimal {
                Decimal::from(self)
            }
        }

        impl PartialEq<$t> for Decimal {
            #[inline]
            fn eq(&self, other: &$t) -> bool {
                *self == Decimal::from(*other)
            }
        }

        impl PartialOrd<$t> for Decimal {
            #[inline]
            fn partial_cmp(&self, other: &$t) -> Option<Ordering> {
                Some(self.cmp(&Decimal::from(*other)))
            }
        }
    )*};
}

integers!(i8 u8 i16 u16 i32 u32 i64 u64 isize usize);

/// `Enumerable.Sum`: panics on overflow, like `+`.
impl Sum for Decimal {
    fn sum<I: Iterator<Item = Decimal>>(iter: I) -> Self {
        iter.fold(Self::ZERO, |sum, x| sum + x)
    }
}

impl<'a> Sum<&'a Decimal> for Decimal {
    fn sum<I: Iterator<Item = &'a Decimal>>(iter: I) -> Self {
        iter.fold(Self::ZERO, |sum, x| sum + x)
    }
}

impl Product for Decimal {
    fn product<I: Iterator<Item = Decimal>>(iter: I) -> Self {
        iter.fold(Self::ONE, |product, x| product * x)
    }
}

impl<'a> Product<&'a Decimal> for Decimal {
    fn product<I: Iterator<Item = &'a Decimal>>(iter: I) -> Self {
        iter.fold(Self::ONE, |product, x| product * x)
    }
}
