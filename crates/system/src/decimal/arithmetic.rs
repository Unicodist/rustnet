//! The arithmetic of [`Decimal`] (`Decimal.DecCalc.cs`).
//!
//! .NET works in 32-bit steps. This does the same operations on a 96-bit
//! integer held in a `u128`, and on 192 bits where a product or an aligned
//! operand needs them, and gives the same bits: the same scale, the same
//! rounding (half to even, once) and the same sign of zero.

use super::{Decimal, MAX_MANTISSA, MAX_SCALE};
use crate::MidpointRounding;
use std::cmp::Ordering;

/// Powers of ten that fit a `u64`.
const POW10_U64: [u64; 20] = {
    let mut table = [1; 20];
    let mut i = 1;
    while i < 20 {
        table[i] = table[i - 1] * 10;
        i += 1;
    }
    table
};

/// Every power of ten a scale can stand for.
pub(super) const POW10: [u128; MAX_SCALE as usize + 1] = {
    let mut table = [1; MAX_SCALE as usize + 1];
    let mut i = 1;
    while i < table.len() {
        table[i] = table[i - 1] * 10;
        i += 1;
    }
    table
};

/// The largest mantissas that can be multiplied by each power of ten.
const MAX_BEFORE_SCALING: [u128; 20] = {
    let mut table = [MAX_MANTISSA; 20];
    let mut i = 1;
    while i < 20 {
        table[i] = MAX_MANTISSA / POW10[i];
        i += 1;
    }
    table
};

/// Division by a constant `u64` with multiplications: "Improved division by
/// invariant integers" (Möller and Granlund, 2011).
#[derive(Clone, Copy)]
struct Reciprocal {
    /// The divisor, shifted so that its top bit is set.
    divisor: u64,
    shift: u32,
    /// `floor((2^128 - 1) / divisor) - 2^64`
    inverse: u64,
}

impl Reciprocal {
    const fn new(divisor: u64) -> Self {
        let shift = divisor.leading_zeros();
        let divisor = divisor << shift;
        // 2^64 divisors less in the dividend: the quotient fits, and is
        // quicker to find.
        Self { divisor, shift, inverse: (join(u64::MAX, !divisor) / divisor as u128) as u64 }
    }

    /// `(high * 2^64 + low) / divisor` for `high < divisor`.
    #[inline]
    fn div_rem_normalized(&self, high: u64, low: u64) -> (u64, u64) {
        let estimate =
            (u128::from(self.inverse) * u128::from(high)).wrapping_add((u128::from(high) << 64) | u128::from(low));
        let mut quotient = ((estimate >> 64) as u64).wrapping_add(1);
        let mut remainder = low.wrapping_sub(quotient.wrapping_mul(self.divisor));
        if remainder > estimate as u64 {
            quotient = quotient.wrapping_sub(1);
            remainder = remainder.wrapping_add(self.divisor);
        }
        if remainder >= self.divisor {
            quotient = quotient.wrapping_add(1);
            remainder -= self.divisor;
        }
        (quotient, remainder)
    }

    /// Divides `limbs` (lowest first) in place and returns the remainder.
    #[inline]
    fn div_rem<const N: usize>(&self, limbs: &mut [u64; N]) -> u64 {
        // `x >> (64 - shift)`, also for a shift of zero.
        let carried = |x: u64| (x >> 1) >> (63 - self.shift);
        let mut remainder = carried(limbs[N - 1]);
        for i in (0..N).rev() {
            let below = if i == 0 { 0 } else { carried(limbs[i - 1]) };
            let (quotient, rest) = self.div_rem_normalized(remainder, (limbs[i] << self.shift) | below);
            limbs[i] = quotient;
            remainder = rest;
        }
        remainder >> self.shift
    }
}

/// Repeated division by the same number of up to 128 bits, three limbs by
/// two (the same paper). The remainders stay shifted like the divisor.
struct Divisor {
    /// The divisor, shifted so that its top bit is set.
    normalized: u128,
    shift: u32,
    /// `floor((2^192 - 1) / normalized) - 2^64`
    inverse: u64,
}

impl Divisor {
    #[inline]
    fn new(divisor: u128) -> Self {
        let shift = divisor.leading_zeros();
        let normalized = divisor << shift;
        let (high, low) = ((normalized >> 64) as u64, normalized as u64);
        let mut inverse = Reciprocal::new(high).inverse;
        let mut p = high.wrapping_mul(inverse).wrapping_add(low);
        if p < low {
            inverse -= 1;
            if p >= high {
                inverse -= 1;
                p -= high;
            }
            p = p.wrapping_sub(high);
        }
        let t = u128::from(inverse) * u128::from(low);
        let (p, carry) = p.overflowing_add((t >> 64) as u64);
        if carry {
            inverse -= 1;
            if join(t as u64, p) >= normalized {
                inverse -= 1;
            }
        }
        Self { normalized, shift, inverse }
    }

    /// `remainder * power / divisor`, for a shifted remainder.
    #[inline]
    fn div_rem(&self, remainder: u128, power: u64) -> (u64, u128) {
        debug_assert!(remainder < self.normalized);
        let low = u128::from(remainder as u64) * u128::from(power);
        // Below 2^64 times the divisor, so the quotient has one limb.
        let high = (remainder >> 64) * u128::from(power) + (low >> 64);
        let estimate = u128::from(self.inverse) * (high >> 64) + high;
        let quotient = (estimate >> 64) as u64;
        let (d1, d0) = ((self.normalized >> 64) as u64, self.normalized as u64);
        let r1 = (high as u64).wrapping_sub(quotient.wrapping_mul(d1));
        let mut rest =
            join(low as u64, r1).wrapping_sub(u128::from(d0) * u128::from(quotient)).wrapping_sub(self.normalized);
        let mut quotient = quotient.wrapping_add(1);
        if (rest >> 64) as u64 >= estimate as u64 {
            quotient = quotient.wrapping_sub(1);
            rest = rest.wrapping_add(self.normalized);
        }
        if rest >= self.normalized {
            quotient = quotient.wrapping_add(1);
            rest -= self.normalized;
        }
        (quotient, rest)
    }
}

const RECIPROCALS: [Reciprocal; 20] = {
    let mut table = [Reciprocal::new(1); 20];
    let mut i = 1;
    while i < 20 {
        table[i] = Reciprocal::new(POW10_U64[i]);
        i += 1;
    }
    table
};

/// `value / 10^digits` and the remainder, for up to 19 digits.
#[inline]
fn div_rem_pow10(value: u128, digits: u32) -> (u128, u64) {
    let mut limbs = [value as u64, (value >> 64) as u64];
    let remainder = RECIPROCALS[digits as usize].div_rem(&mut limbs);
    (join(limbs[0], limbs[1]), remainder)
}

#[inline]
const fn join(low: u64, high: u64) -> u128 {
    low as u128 | (high as u128) << 64
}

/// The full product of two factors below 2^96.
#[inline]
fn widening_mul(a: u128, b: u128) -> [u64; 3] {
    let (a0, a1) = (u128::from(a as u64), a >> 64);
    let (b0, b1) = (u128::from(b as u64), b >> 64);
    let low = a0 * b0;
    // Below 2^96 each, so the sum cannot overflow.
    let middle = a0 * b1 + a1 * b0 + (low >> 64);
    let high = a1 * b1 + (middle >> 64);
    [low as u64, middle as u64, high as u64]
}

/// `DecCalc.ScaleResult`: the nearest `Decimal` to `value / 10^scale`, with
/// as many decimal places as fit. `None` when it is out of range.
fn from_wide(value: [u64; 3], scale: u32, negative: bool) -> Option<Decimal> {
    let bits =
        if value[2] != 0 { 192 - value[2].leading_zeros() } else { 128 - join(value[0], value[1]).leading_zeros() };
    // Enough digits to bring the value to 96 bits, or one too few: the
    // excess bits times log10(2).
    let excess = if bits > 96 { (((bits - 97) * 77) >> 8) + 1 } else { 0 };
    if excess > scale {
        return None;
    }
    let drop = excess.max(scale.saturating_sub(MAX_SCALE));
    if drop == 0 {
        return Some(Decimal::from_mantissa(join(value[0], value[1]), scale, negative));
    }

    let mut limbs = value;
    let mut sticky = false;
    let mut last = drop;
    if drop > 19 {
        sticky = RECIPROCALS[19].div_rem(&mut limbs) != 0;
        last -= 19;
    }
    let remainder = RECIPROCALS[last as usize].div_rem(&mut limbs);
    let half = POW10_U64[last as usize] / 2;
    let quotient = join(limbs[0], limbs[1]);
    if quotient <= MAX_MANTISSA {
        let round_up = remainder > half || (remainder == half && (sticky || quotient & 1 != 0));
        return round(quotient, round_up, scale - drop, negative);
    }
    drop_digit(quotient, sticky || remainder != 0, scale - drop, negative)
}

/// Adds the rounding, which may carry past the largest mantissa.
#[inline]
fn round(mantissa: u128, round_up: bool, scale: u32, negative: bool) -> Option<Decimal> {
    let mantissa = mantissa + u128::from(round_up);
    if mantissa <= MAX_MANTISSA {
        return Some(Decimal::from_mantissa(mantissa, scale, negative));
    }
    drop_digit(mantissa, false, scale, negative)
}

/// Rounds away the last digit of a mantissa just over the limit. `sticky`
/// says that something nonzero follows it.
#[cold]
fn drop_digit(mantissa: u128, sticky: bool, scale: u32, negative: bool) -> Option<Decimal> {
    let scale = scale.checked_sub(1)?;
    let (quotient, remainder) = div_rem_pow10(mantissa, 1);
    let round_up = remainder > 5 || (remainder == 5 && (sticky || quotient & 1 != 0));
    Some(Decimal::from_mantissa(quotient + u128::from(round_up), scale, negative))
}

/// `left + right`, or `left - right` when `subtract`.
#[inline]
pub(super) fn add(left: Decimal, right: Decimal, subtract: bool) -> Option<Decimal> {
    let (a_negative, b_negative) = (left.is_negative(), right.is_negative() != subtract);
    let (a, b) = (left.mantissa(), right.mantissa());
    if left.scale_bits() == right.scale_bits() {
        let (sum, negative) = add_signed(a, a_negative, b, b_negative);
        if sum <= MAX_MANTISSA {
            return Some(Decimal::from_mantissa(sum, left.scale_bits(), negative));
        }
        return from_wide([sum as u64, (sum >> 64) as u64, 0], left.scale_bits(), negative);
    }
    let ((coarse, coarse_negative), (fine, fine_negative)) = if left.scale_bits() < right.scale_bits() {
        ((left, a_negative), (right, b_negative))
    } else {
        ((right, b_negative), (left, a_negative))
    };
    let digits = fine.scale_bits() - coarse.scale_bits();
    if digits < 20 && coarse.high == 0 && fine.high == 0 {
        // Amounts of money and such: all in 64 bits.
        if let Some(scaled) = coarse.low.checked_mul(POW10_U64[digits as usize]).filter(|&scaled| scaled != 0) {
            let (sum, negative) = if coarse_negative == fine_negative {
                (u128::from(scaled) + u128::from(fine.low), coarse_negative)
            } else if scaled >= fine.low {
                (u128::from(scaled - fine.low), coarse_negative)
            } else {
                (u128::from(fine.low - scaled), fine_negative)
            };
            return Some(Decimal::from_mantissa(sum, fine.scale_bits(), negative));
        }
    }
    add_unaligned(coarse, coarse_negative, fine, fine_negative)
}

/// The sum of two signed magnitudes. A zero takes the sign of `a`.
#[inline]
fn add_signed(a: u128, a_negative: bool, b: u128, b_negative: bool) -> (u128, bool) {
    if a_negative == b_negative {
        (a + b, a_negative)
    } else if a >= b {
        (a - b, a_negative)
    } else {
        (b - a, b_negative)
    }
}

/// The sum of two numbers, of which `fine` has the larger scale.
fn add_unaligned(coarse: Decimal, coarse_negative: bool, fine: Decimal, fine_negative: bool) -> Option<Decimal> {
    let scale = fine.scale_bits();
    let (coarse, digits, fine) = (coarse.mantissa(), scale - coarse.scale_bits(), fine.mantissa());
    if coarse == 0 {
        // Not just faster: the sign may be that of a zero.
        return Some(Decimal::from_mantissa(fine, scale, fine_negative));
    }
    let power = POW10[digits as usize];
    // The scaled operand stays below 2^127, with room for the other one.
    if coarse.leading_zeros() + power.leading_zeros() > 128 {
        let (sum, negative) = add_signed(coarse * power, coarse_negative, fine, fine_negative);
        if sum <= MAX_MANTISSA {
            return Some(Decimal::from_mantissa(sum, scale, negative));
        }
        return from_wide([sum as u64, (sum >> 64) as u64, 0], scale, negative);
    }

    let scaled = widening_mul(coarse, power);
    let low = join(scaled[0], scaled[1]);
    let (low, high) = if coarse_negative == fine_negative {
        let (sum, carry) = low.overflowing_add(fine);
        (sum, scaled[2] + u64::from(carry))
    } else {
        // The scaled operand is at least 2^126 here, so it is the larger one.
        let (difference, borrow) = low.overflowing_sub(fine);
        (difference, scaled[2] - u64::from(borrow))
    };
    from_wide([low as u64, (low >> 64) as u64, high], scale, coarse_negative)
}

/// `left * right`
#[inline]
pub(super) fn multiply(left: Decimal, right: Decimal) -> Option<Decimal> {
    let (a, b) = (left.mantissa(), right.mantissa());
    let scale = left.scale_bits() + right.scale_bits();
    let negative = left.is_negative() != right.is_negative();
    if left.high == 0 && right.high == 0 {
        let product = u128::from(left.low) * u128::from(right.low);
        // .NET drops the scale and sign of some zeros: unless both factors
        // have 32 bits, and if those can't reach the last decimal place.
        let small = (left.low | right.low) >> 32 == 0;
        if if small { scale > MAX_SCALE + 19 } else { product == 0 } {
            return Some(Decimal::ZERO);
        }
        if scale <= MAX_SCALE && product <= MAX_MANTISSA {
            return Some(Decimal::from_mantissa(product, scale, negative));
        }
        return from_wide([product as u64, (product >> 64) as u64, 0], scale, negative);
    }
    if a == 0 || b == 0 {
        return Some(Decimal::ZERO);
    }
    from_wide(widening_mul(a, b), scale, negative)
}

/// `left / right`. The divisor must not be zero.
pub(super) fn divide(left: Decimal, right: Decimal) -> Option<Decimal> {
    let divisor = right.mantissa();
    let negative = left.is_negative() != right.is_negative();
    let mut scale = left.scale_bits() as i32 - right.scale_bits() as i32;
    let (mut quotient, remainder) = div_rem(left.mantissa(), divisor);
    if remainder == 0 {
        // Exact: the scale stays as it is, unless it is negative.
        if scale < 0 {
            let digits = scale.unsigned_abs();
            if quotient != 0 {
                quotient = quotient.checked_mul(POW10[digits as usize]).filter(|&q| q <= MAX_MANTISSA)?;
            }
            scale = 0;
        }
        return Some(Decimal::from_mantissa(quotient, scale as u32, negative));
    }

    // Append digits until the division comes out even or no more fit.
    let divisor = Divisor::new(divisor);
    let mut remainder = remainder << divisor.shift;
    let mut round_up = false;
    while remainder != 0 {
        let digits = room(quotient).min((MAX_SCALE as i32 - scale) as u32);
        if digits == 0 {
            if scale < 0 {
                return None;
            }
            // Twice the remainder against the divisor, without overflow.
            let rest = divisor.normalized - remainder;
            round_up = remainder > rest || (remainder == rest && quotient & 1 != 0);
            break;
        }
        let power = POW10_U64[digits as usize];
        let (part, rest) = divisor.div_rem(remainder, power);
        quotient = quotient * u128::from(power) + u128::from(part);
        remainder = rest;
        scale += digits as i32;
        if quotient > MAX_MANTISSA {
            // The new digits carried past the limit.
            let scale = u32::try_from(scale).ok()?;
            return drop_digit(quotient, remainder != 0, scale, negative).map(trim_zeros);
        }
    }
    let scale = u32::try_from(scale).map_or_else(
        |_| {
            // It came out even above the decimal point.
            quotient = quotient.checked_mul(POW10[scale.unsigned_abs() as usize]).filter(|&q| q <= MAX_MANTISSA)?;
            Some(0)
        },
        Some,
    )?;
    round(quotient, round_up, scale, negative).map(trim_zeros)
}

/// How many digits, up to 19, can be appended to `mantissa`.
#[inline]
fn room(mantissa: u128) -> u32 {
    // At least the spare bits times log10(2); then at most one more.
    let spare = mantissa.leading_zeros() - 32;
    let digits = ((spare * 77) >> 8).min(19);
    if digits < 19 && mantissa <= MAX_BEFORE_SCALING[digits as usize + 1] { digits + 1 } else { digits }
}

#[inline]
fn div_rem(value: u128, divisor: u128) -> (u128, u128) {
    if let (Ok(value), Ok(divisor)) = (u64::try_from(value), u64::try_from(divisor)) {
        return (u128::from(value / divisor), u128::from(value % divisor));
    }
    let quotient = value / divisor;
    (quotient, value - quotient * divisor)
}

/// `left % right`, with the sign of `left`. The divisor must not be zero.
pub(super) fn remainder(left: Decimal, right: Decimal) -> Decimal {
    let (a, b) = (left.mantissa(), right.mantissa());
    let (a_scale, b_scale) = (left.scale_bits(), right.scale_bits());
    if a == 0 || cmp_magnitude(left, right) == Ordering::Less {
        return left;
    }
    let scale = a_scale.max(b_scale);
    let rest = if a_scale >= b_scale {
        // Not above the dividend, so it fits.
        div_rem(a, b * POW10[(a_scale - b_scale) as usize]).1
    } else {
        let divisor = Divisor::new(b);
        let mut rest = div_rem(a, b).1 << divisor.shift;
        let mut digits = b_scale - a_scale;
        while digits != 0 && rest != 0 {
            let now = digits.min(19);
            rest = divisor.div_rem(rest, POW10_U64[now as usize]).1;
            digits -= now;
        }
        rest >> divisor.shift
    };
    Decimal::from_mantissa(rest, scale, left.is_negative())
}

/// Compares the absolute values.
pub(super) fn cmp_magnitude(left: Decimal, right: Decimal) -> Ordering {
    let (a, b) = (left.mantissa(), right.mantissa());
    let (a_scale, b_scale) = (left.scale_bits(), right.scale_bits());
    match a_scale.cmp(&b_scale) {
        Ordering::Equal => a.cmp(&b),
        Ordering::Less => cmp_scaled(a, b_scale - a_scale, b),
        Ordering::Greater => cmp_scaled(b, a_scale - b_scale, a).reverse(),
    }
}

/// `a * 10^digits` against `b`.
#[inline]
fn cmp_scaled(a: u128, digits: u32, b: u128) -> Ordering {
    a.checked_mul(POW10[digits as usize]).map_or(Ordering::Greater, |scaled| scaled.cmp(&b))
}

/// Drops the trailing zeros after the decimal point.
pub(super) fn trim_zeros(value: Decimal) -> Decimal {
    trim_some_zeros(value, MAX_SCALE)
}

/// Drops up to `most` trailing zeros after the decimal point.
pub(super) fn trim_some_zeros(value: Decimal, most: u32) -> Decimal {
    if value.low & 1 != 0 || value.scale_bits() == 0 {
        return value;
    }
    let mut mantissa = value.mantissa();
    if mantissa == 0 {
        return Decimal::from_mantissa(0, 0, value.is_negative());
    }
    let mut scale = value.scale_bits();
    let least = scale.saturating_sub(most);
    // A multiple of 10^n is a multiple of 2^n.
    for digits in [16, 8, 4, 2, 1] {
        while scale >= least + digits && mantissa.trailing_zeros() >= digits {
            let (quotient, remainder) = div_rem_pow10(mantissa, digits);
            if remainder != 0 {
                break;
            }
            mantissa = quotient;
            scale -= digits;
        }
    }
    Decimal::from_mantissa(mantissa, scale, value.is_negative())
}

/// Rounds to at most `digits` decimal places.
pub(super) fn round_to(value: Decimal, digits: u32, mode: MidpointRounding) -> Decimal {
    let Some(drop) = value.scale_bits().checked_sub(digits).filter(|&drop| drop != 0) else {
        return value;
    };
    let negative = value.is_negative();
    let mut quotient = value.mantissa();
    let mut sticky = false;
    let mut last = drop;
    if last > 19 {
        let (rest, dropped) = div_rem_pow10(quotient, 19);
        quotient = rest;
        sticky = dropped != 0;
        last -= 19;
    }
    let (quotient, remainder) = div_rem_pow10(quotient, last);
    let below = if sticky { Ordering::Greater } else { Ordering::Equal };
    let midpoint = remainder.cmp(&(POW10_U64[last as usize] / 2)).then(below);
    let inexact = remainder != 0 || sticky;
    let round_up = match mode {
        MidpointRounding::ToEven => midpoint.is_gt() || (midpoint.is_eq() && quotient & 1 != 0),
        MidpointRounding::AwayFromZero => midpoint.is_ge(),
        MidpointRounding::ToZero => false,
        MidpointRounding::ToNegativeInfinity => negative && inexact,
        MidpointRounding::ToPositiveInfinity => !negative && inexact,
    };
    // At least one digit is gone, so there is room for the carry.
    Decimal::from_mantissa(quotient + u128::from(round_up), digits, negative)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reciprocals_divide_exactly() {
        let mut x = 0x1234_5678_9ABC_DEF1u64;
        let mut next = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        for (digits, power) in POW10_U64.iter().enumerate() {
            let power = u128::from(*power);
            let edges = [0, 1, power - 1, power, power + 1, u128::MAX, u128::MAX - 1, power * power - 1];
            for value in edges.into_iter().chain((0..500).map(|i| join(next(), next()) >> (i % 128))) {
                let (quotient, remainder) = div_rem_pow10(value, digits as u32);
                assert_eq!((quotient, u128::from(remainder)), (value / power, value % power), "{value} / {power}");
            }
        }
    }

    #[test]
    fn divisors_divide_exactly() {
        let mut x = 0x0F1E_2D3C_4B5A_6978u64;
        let mut next = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        let mut divisors =
            vec![1, 2, 3, 10, (1 << 64) - 1, 1 << 64, (1 << 64) + 1, MAX_MANTISSA, 1 << 95, (1 << 95) + 1];
        divisors.extend((0..2000).map(|i| (join(next(), next()) >> (32 + i % 96)).max(1)));
        for divisor in divisors {
            let by = Divisor::new(divisor);
            for value in [divisor - 1, divisor / 2, 0, join(next(), next()) % divisor] {
                // Digit by digit, in a `u128`, as the reference.
                let (mut quotient, mut rest) = (0, value);
                for _ in 0..19 {
                    quotient = quotient * 10 + rest * 10 / divisor;
                    rest = rest * 10 % divisor;
                }
                let (q, r) = by.div_rem(value << by.shift, POW10_U64[19]);
                assert_eq!((u128::from(q), r >> by.shift), (quotient, rest), "{value} * 10^19 / {divisor}");
            }
        }
    }

    #[test]
    fn room_is_exact() {
        for digits in 0..19 {
            let limit = MAX_BEFORE_SCALING[digits as usize];
            assert_eq!(room(limit), digits);
            if digits > 0 {
                assert_eq!(room(limit + 1), digits - 1);
            }
        }
        assert_eq!(room(0), 19);
        assert_eq!(room(MAX_BEFORE_SCALING[19]), 19);
    }
}
