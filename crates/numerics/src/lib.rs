//! `System.Runtime.Numerics` for rustnet: [`BigInteger`], a signed integer of
//! any size.
//!
//! ```
//! use rustnet_runtime_numerics::BigInteger;
//! use rustnet_system::{IFormattable, IParsable};
//!
//! // From any integer, or from text of any length.
//! let small = BigInteger::new(18_446_744_073_709_551_615u64);
//! let big = BigInteger::parse("123456789012345678901234567890")?;
//!
//! assert_eq!((&small + 1).to_string(), "18446744073709551616");
//! assert_eq!((&big * &big).to_string(), "15241578753238836750495351562536198787501905199875019052100");
//! assert_eq!(&big % 97, 52);
//! assert_eq!(BigInteger::new(2).pow(100)?.to_string_format("N0")?, "1,267,650,600,228,229,401,496,703,205,376");
//!
//! let factorial: BigInteger = (1..=25).map(BigInteger::from).product();
//! assert_eq!(factorial.to_string(), "15511210043330985984000000");
//! # Ok::<(), rustnet_system::Exception>(())
//! ```
//!
//! # Speed
//!
//! A value whose magnitude fits a `u64` is stored inline, and arithmetic on
//! two such values is the processor's own, without an allocation. Larger
//! values are vectors of 64-bit digits, multiplied with the schoolbook,
//! Karatsuba or Toom-3 method and divided with Knuth's or Burnikel and
//! Ziegler's, by size. Converting to and from decimal text is subquadratic
//! too. The size is limited only by memory (.NET stops at 2³¹ bits).
//!
//! `a + b` works on values and references. An owned operand donates its
//! storage to the result, so `total += &x` and `total * 3` don't allocate
//! when the result fits.
//!
//! # Differences from .NET
//!
//! * Named methods that throw in .NET return [`Result`](rustnet_system::Result):
//!   [`BigInteger::divide`] fails with `DivideByZeroException`. The operators
//!   panic instead, like Rust's own integers: `a / 0`.
//! * Conversions .NET writes as casts are `From`, `TryFrom` and `Into`:
//!   `(long)big` is `i64::try_from(&big)?`, `(double)big` is
//!   `f64::from(&big)` and `(BigInteger)1e30` is `BigInteger::try_from(1e30)?`.
//! * In a comparison with a primitive integer the `BigInteger` goes on the
//!   left: `big > 5`.
//! * An exponent in parsed text adds at most a million zeros, so that a few
//!   bytes of untrusted input can't take minutes. Beyond that, parsing fails
//!   with `OverflowException`; multiply by a [`BigInteger::pow`] instead.
//! * `BigInteger.Max`, `Min` and `Clamp` come from [`Ord`]:
//!   `BigInteger::max(a, b)`.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod big_integer;
mod bits;
mod convert;
mod limbs;
mod ops;
mod text;

pub use big_integer::BigInteger;
pub use ops::BigIntegerOperand;

#[cfg(test)]
mod tests;
