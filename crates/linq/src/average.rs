//! What `Average` can average.

use rustnet_system::{Decimal, Result};

/// The number types `average` and `average_by` accept, with the type of
/// their average: `Decimal` for `Decimal`, `f64` for the others.
pub trait Averageable: Sized {
    /// The type of the average.
    type Average: Default;

    /// Adds `self` to a sum that starts at the default value. Fails with
    /// `OverflowException` when a `Decimal` sum gets out of range.
    fn add_to(self, sum: &mut Self::Average) -> Result<()>;

    /// `sum / count`, for a count above zero.
    fn divide(sum: Self::Average, count: usize) -> Self::Average;
}

macro_rules! average_as_f64 {
    ($($t:ty)*) => {$(
        impl Averageable for $t {
            type Average = f64;
            #[inline]
            fn add_to(self, sum: &mut f64) -> Result<()> {
                *sum += self as f64;
                Ok(())
            }
            #[inline]
            fn divide(sum: f64, count: usize) -> f64 {
                sum / count as f64
            }
        }
    )*};
}

average_as_f64!(i8 u8 i16 u16 i32 u32 i64 u64 isize usize f32 f64);

impl Averageable for Decimal {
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
