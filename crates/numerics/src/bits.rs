//! Bit counts, rotations and byte arrays.
//!
//! Some of .NET's results depend on the width of the words a value is stored
//! in: 32 bits for the counts and rotations and, since .NET 11, 64 bits for
//! `>>>`. They are the same on every platform here.

use crate::big_integer::{BigInteger, Magnitude};
use crate::limbs;
use crate::ops::shift_left_by;
use rustnet_system::{Exception, Result};

/// The magnitude as 32-bit words without high zeros; one zero word for zero.
fn words(value: &BigInteger) -> Vec<u32> {
    let mut words: Vec<u32> = value.limbs().iter().flat_map(|&x| [x as u32, (x >> 32) as u32]).collect();
    while words.len() > 1 && words[words.len() - 1] == 0 {
        words.pop();
    }
    if words.is_empty() {
        words.push(0);
    }
    words
}

/// Two's complement within the words.
fn negate_words(words: &mut [u32]) {
    let mut carry = true;
    for word in words {
        (*word, carry) = (!*word).overflowing_add(u32::from(carry));
    }
}

impl BigInteger {
    /// `BigInteger.GetBitLength()`: the bits of the shortest two's complement
    /// form, without the sign bit.
    ///
    /// ```
    /// use rustnet_runtime_numerics::BigInteger;
    ///
    /// assert_eq!(BigInteger::new(255).get_bit_length(), 8);
    /// assert_eq!(BigInteger::new(-256).get_bit_length(), 8);
    /// assert_eq!(BigInteger::ZERO.get_bit_length(), 0);
    /// ```
    pub fn get_bit_length(&self) -> i64 {
        let length = limbs::bit_length(self.limbs()) as i64;
        let power_of_two = || match self.limbs() {
            [low @ .., top] => top.is_power_of_two() && low.iter().all(|&x| x == 0),
            [] => false,
        };
        if self.negative && power_of_two() { length - 1 } else { length }
    }

    /// `BigInteger.PopCount(value)`: the number of set bits. A negative
    /// number counts those of its two's complement form in as many 32-bit
    /// words as its magnitude takes.
    pub fn pop_count(&self) -> i64 {
        let limbs = self.limbs();
        if !self.negative {
            return limbs.iter().map(|x| i64::from(x.count_ones())).sum();
        }
        // -x is !(x - 1), and x - 1 turns the lowest set bit and the zeros
        // below it around.
        let ones: i64 = limbs.iter().map(|x| i64::from(x.count_ones())).sum();
        let below = ones - 1 + limbs::trailing_zeros(limbs) as i64;
        let width = (limbs::bit_length(limbs) as i64 + 31) / 32 * 32;
        width - below
    }

    /// `BigInteger.TrailingZeroCount(value)`; 32 for zero.
    pub fn trailing_zero_count(&self) -> i64 {
        if self.is_zero() { 32 } else { limbs::trailing_zeros(self.limbs()) as i64 }
    }

    /// `BigInteger.LeadingZeroCount(value)`: the zeros above the highest set
    /// bit in its 32-bit word. 32 for zero and 0 for a negative number.
    pub fn leading_zero_count(&self) -> i64 {
        match limbs::bit_length(self.limbs()) as i64 {
            _ if self.negative => 0,
            0 => 32,
            bits => (32 - bits % 32) % 32,
        }
    }

    /// `BigInteger.RotateLeft(value, rotateAmount)`: rotates the bits within
    /// the 32-bit words the value takes in two's complement.
    #[must_use]
    pub fn rotate_left(&self, rotate_amount: i32) -> Self {
        self.rotate(i64::from(rotate_amount))
    }

    /// `BigInteger.RotateRight(value, rotateAmount)`
    #[must_use]
    pub fn rotate_right(&self, rotate_amount: i32) -> Self {
        self.rotate(-i64::from(rotate_amount))
    }

    fn rotate(&self, left: i64) -> Self {
        if left == 0 {
            return self.clone();
        }
        let mut words = words(self);
        if self.negative {
            let top = words[words.len() - 1];
            let is_minimum = top == 1 << 31 && words[..words.len() - 1].iter().all(|&x| x == 0);
            if top >> 31 != 0 && !is_minimum {
                // The sign needs another word.
                words.push(0);
            }
            negate_words(&mut words);
        }

        let count = words.len();
        let left = left.rem_euclid(count as i64 * 32) as usize;
        words.rotate_right(left / 32);
        let bits = left % 32;
        if bits != 0 {
            let mut carry = words[count - 1] >> (32 - bits);
            for word in &mut words {
                (*word, carry) = (*word << bits | carry, *word >> (32 - bits));
            }
        }

        let negative = self.negative && words[count - 1] >> 31 != 0;
        if negative {
            negate_words(&mut words);
        }
        let limbs = words.chunks(2).map(|pair| u64::from(pair[0]) | pair.get(1).map_or(0, |&x| u64::from(x) << 32));
        Self::from_limbs(negative, limbs.collect())
    }

    /// `value >>> shift`: shifts the two's complement form in 64-bit words
    /// right, filling with zeros. Like .NET, -1 when nothing of a negative
    /// number remains, and a negative shift goes left.
    #[must_use]
    pub fn unsigned_right_shift(&self, shift: i32) -> Self {
        if !self.negative || shift == 0 {
            return self >> shift;
        }
        if shift < 0 {
            return shift_left_by(self, shift.unsigned_abs());
        }
        let mut out = self.limbs().to_vec();
        let top = out.len() - 1;
        let is_minimum = out[top] == 1 << 63 && out[..top].iter().all(|&x| x == 0);
        if out[top] >> 63 != 0 && !is_minimum {
            // The sign needs another limb.
            out.push(0);
        }
        let (skipped, bits) = ((shift / 64) as usize, (shift % 64) as u32);
        if skipped >= out.len() {
            return Self::MINUS_ONE;
        }
        limbs::negate(&mut out);
        out.drain(..skipped);
        limbs::shr_bits(&mut out, bits);
        let negative = bits == 0;
        if negative {
            limbs::negate(&mut out);
        }
        Self::from_limbs(negative, out)
    }

    /// `new BigInteger(byte[])`: little-endian two's complement, the form
    /// [`to_byte_array`](Self::to_byte_array) writes.
    ///
    /// ```
    /// use rustnet_runtime_numerics::BigInteger;
    ///
    /// assert_eq!(BigInteger::from_byte_array(&[0xFE, 0x80, 0x00]), 33022);
    /// assert_eq!(BigInteger::from_byte_array(&[0xFE, 0x80]), -32514);
    /// ```
    pub fn from_byte_array(value: &[u8]) -> Self {
        Self::from_byte_array_with(value, false, false)
    }

    /// `new BigInteger(ReadOnlySpan<byte>, isUnsigned, isBigEndian)`
    pub fn from_byte_array_with(value: &[u8], is_unsigned: bool, is_big_endian: bool) -> Self {
        let top = if is_big_endian { value.first() } else { value.last() };
        let negative = !is_unsigned && top.is_some_and(|b| b >> 7 != 0);
        let fill = if negative { 0xFF } else { 0 };
        let limb = |bytes: &mut dyn Iterator<Item = u8>| {
            let mut limb = [fill; 8];
            for (target, b) in limb.iter_mut().zip(bytes) {
                *target = b;
            }
            u64::from_le_bytes(limb)
        };
        let mut limbs: Vec<u64> = if is_big_endian {
            value.rchunks(8).map(|chunk| limb(&mut chunk.iter().rev().copied())).collect()
        } else {
            value.chunks(8).map(|chunk| limb(&mut chunk.iter().copied())).collect()
        };
        if negative {
            limbs::negate(&mut limbs);
        }
        Self::from_limbs(negative, limbs)
    }

    /// `BigInteger.ToByteArray()`: the shortest little-endian two's
    /// complement form, at least one byte.
    pub fn to_byte_array(&self) -> Vec<u8> {
        self.bytes(false, false)
    }

    /// `BigInteger.ToByteArray(isUnsigned, isBigEndian)`. Fails with
    /// `OverflowException` for a negative number when `is_unsigned`.
    pub fn to_byte_array_with(&self, is_unsigned: bool, is_big_endian: bool) -> Result<Vec<u8>> {
        self.check_unsigned(is_unsigned)?;
        Ok(self.bytes(is_unsigned, is_big_endian))
    }

    /// `BigInteger.TryWriteBytes(destination, out bytesWritten, isUnsigned,
    /// isBigEndian)`: the number of bytes written, or `None` when
    /// `destination` is too short. Fails with `OverflowException` for a
    /// negative number when `is_unsigned`.
    pub fn try_write_bytes(
        &self,
        destination: &mut [u8],
        is_unsigned: bool,
        is_big_endian: bool,
    ) -> Result<Option<usize>> {
        let count = self.get_byte_count(is_unsigned)?;
        let Some(destination) = destination.get_mut(..count) else {
            return Ok(None);
        };
        self.write_bytes(destination);
        if is_big_endian {
            destination.reverse();
        }
        Ok(Some(count))
    }

    /// `BigInteger.GetByteCount(isUnsigned)`: the length of
    /// [`to_byte_array_with`](Self::to_byte_array_with). Fails with
    /// `OverflowException` for a negative number when `is_unsigned`.
    pub fn get_byte_count(&self, is_unsigned: bool) -> Result<usize> {
        self.check_unsigned(is_unsigned)?;
        Ok(self.byte_count(is_unsigned))
    }

    fn check_unsigned(&self, is_unsigned: bool) -> Result<()> {
        if is_unsigned && self.negative {
            return Err(Exception::overflow_with_message("Negative values do not have an unsigned representation."));
        }
        Ok(())
    }

    fn byte_count(&self, is_unsigned: bool) -> usize {
        // The sign takes one more bit.
        let bits = self.get_bit_length() as u64 + u64::from(!is_unsigned);
        (bits.div_ceil(8) as usize).max(1)
    }

    /// Fills `destination`, of [`byte_count`](Self::byte_count) bytes, in
    /// little-endian order.
    fn write_bytes(&self, destination: &mut [u8]) {
        let (sign, mut carry) = if self.negative { (u64::MAX, true) } else { (0, false) };
        let limbs = self.limbs().iter().copied().chain(std::iter::once(0));
        for (chunk, limb) in destination.chunks_mut(8).zip(limbs) {
            let (limb, overflow) = (limb ^ sign).overflowing_add(u64::from(carry));
            carry = overflow;
            chunk.copy_from_slice(&limb.to_le_bytes()[..chunk.len()]);
        }
    }

    fn bytes(&self, is_unsigned: bool, is_big_endian: bool) -> Vec<u8> {
        let mut bytes = vec![0; self.byte_count(is_unsigned)];
        self.write_bytes(&mut bytes);
        if is_big_endian {
            bytes.reverse();
        }
        bytes
    }

    /// The magnitude, if it fits, for the integer conversions.
    pub(crate) fn as_u128(&self) -> Option<u128> {
        match &self.magnitude {
            Magnitude::Small(value) => Some(u128::from(*value)),
            Magnitude::Large(limbs) => match limbs[..] {
                [low, high] => Some(u128::from(high) << 64 | u128::from(low)),
                _ => None,
            },
        }
    }
}
