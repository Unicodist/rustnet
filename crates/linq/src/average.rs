//! What `Average` can average.

use rustnet_system::{Decimal, Result};

/// The number types `average` and `average_by` accept, with the type of
/// their average: `Decimal` for `Decimal`, `f64` for the others.
///
/// Implement it to average a type of your own, or select a number from it with
/// `average_by`. Like in .NET, `bool` has no average; select `f64::from(flag)`
/// for the share of `true`.
pub trait Averageable: Sized {
    /// The running sum, starting at its default.
    type Sum: Default;
    /// The type of the average.
    type Average;

    /// Adds `self` to the sum. Fails with `OverflowException` when a
    /// `Decimal` sum gets out of range.
    fn add_to(self, sum: &mut Self::Sum) -> Result<()>;

    /// `sum / count`, for a count above zero.
    fn divide(sum: Self::Sum, count: usize) -> Self::Average;
}

macro_rules! average_as_f64 {
    ($($t:ty, $sum:ty;)*) => {$(
        impl Averageable for $t {
            type Sum = $sum;
            type Average = f64;
            #[inline]
            fn add_to(self, sum: &mut $sum) -> Result<()> {
                *sum += self as $sum;
                Ok(())
            }
            #[inline]
            fn divide(sum: $sum, count: usize) -> f64 {
                sum as f64 / count as f64
            }
        }
    )*};
}

// Integers add up exactly, in a type too large for any real sequence to
// overflow: that takes 2^47 items of the 16-bit types, 2^63 of the others.
average_as_f64! {
    i8, i64;
    u8, i64;
    i16, i64;
    u16, i64;
    i32, i128;
    u32, i128;
    i64, i128;
    u64, i128;
    isize, i128;
    usize, i128;
    f32, f64;
    f64, f64;
}

impl Averageable for Decimal {
    type Sum = Decimal;
    type Average = Decimal;
    #[inline]
    fn add_to(self, sum: &mut Decimal) -> Result<()> {
        *sum = sum.add(self)?;
        Ok(())
    }
    #[inline]
    fn divide(sum: Decimal, count: usize) -> Decimal {
        sum / count
    }
}
