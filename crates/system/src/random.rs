//! `System.Random`: a port of .NET's `Random` (Xoshiro256** for unseeded
//! instances, the legacy subtractive generator for seeded ones, so seeded
//! sequences match .NET exactly).

use std::cell::RefCell;
use std::fmt;

use crate::{Exception, Result};

/// `System.Random`: a pseudo-random number generator.
///
/// [`Random::new`] seeds Xoshiro256** from the operating system, like .NET's
/// `new Random()`. [`Random::with_seed`] uses .NET's legacy subtractive
/// generator, so a seeded `Random` yields the same sequence as
/// `new Random(seed)` does in .NET. [`Random::shared`] is the thread-safe
/// `Random.Shared`.
///
/// Not suitable for cryptography; use a cryptographic generator for keys and
/// tokens.
///
/// ```
/// use rustnet_system::Random;
///
/// let mut rng = Random::with_seed(42);
/// assert_eq!(rng.next_max(100)?, 66); // same as `new Random(42).Next(100)` in .NET
///
/// let die = Random::shared().next_min_max(1, 7)?;
/// assert!((1..7).contains(&die));
///
/// let mut cards = [1, 2, 3, 4, 5];
/// Random::shared().shuffle(&mut cards);
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
pub struct Random {
    imp: Imp,
}

enum Imp {
    Xoshiro(Xoshiro),
    Compat(Box<CompatPrng>),
}

impl fmt::Debug for Random {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kind = match self.imp {
            Imp::Xoshiro(_) => "Xoshiro256**",
            Imp::Compat(_) => "seeded",
        };
        f.debug_struct("Random").field("algorithm", &kind).finish_non_exhaustive()
    }
}

impl Default for Random {
    fn default() -> Self {
        Self::new()
    }
}

fn negative(param: &str, value: impl fmt::Display) -> Exception {
    Exception::argument_out_of_range(param, format!("{param} ('{value}') must be a non-negative value."))
}

fn min_max_swapped() -> Exception {
    Exception::argument_out_of_range("minValue", "'minValue' cannot be greater than maxValue.")
}

fn empty_span(param: &str) -> Exception {
    Exception::argument(param, "Span may not be empty.")
}

impl Random {
    /// `new Random()`: seeded from the operating system's random source.
    ///
    /// # Panics
    ///
    /// If the operating system's random source fails, which it does not on
    /// supported platforms.
    pub fn new() -> Self {
        Random { imp: Imp::Xoshiro(Xoshiro::from_os()) }
    }

    /// `new Random(seed)`: a reproducible sequence, identical to .NET's for
    /// the same seed.
    pub fn with_seed(seed: i32) -> Self {
        Random { imp: Imp::Compat(Box::new(CompatPrng::new(seed))) }
    }

    /// `Random.Shared`: a thread-safe instance. Each thread uses its own
    /// generator, so calls never contend.
    pub fn shared() -> SharedRandom {
        SharedRandom(())
    }

    /// `Next()`: a non-negative `i32` less than `i32::MAX`.
    // The .NET name; `Random` is not an iterator.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> i32 {
        match &mut self.imp {
            Imp::Xoshiro(x) => loop {
                let result = x.next_u64() >> 33;
                if result != i32::MAX as u64 {
                    return result as i32;
                }
            },
            Imp::Compat(c) => c.internal_sample(),
        }
    }

    /// `Next(maxValue)`: a value in `[0, max_value)`, or 0 when `max_value`
    /// is 0. Fails with `ArgumentOutOfRangeException` if it is negative.
    pub fn next_max(&mut self, max_value: i32) -> Result<i32> {
        if max_value < 0 {
            return Err(negative("maxValue", max_value));
        }
        Ok(self.next_below(max_value))
    }

    fn next_below(&mut self, max_value: i32) -> i32 {
        match &mut self.imp {
            Imp::Xoshiro(x) => x.next_u32_below(max_value as u32) as i32,
            Imp::Compat(c) => (c.sample() * f64::from(max_value)) as i32,
        }
    }

    /// `Next(minValue, maxValue)`: a value in `[min_value, max_value)`, or
    /// `min_value` when they are equal. Fails with
    /// `ArgumentOutOfRangeException` if `min_value > max_value`.
    pub fn next_min_max(&mut self, min_value: i32, max_value: i32) -> Result<i32> {
        if min_value > max_value {
            return Err(min_max_swapped());
        }
        Ok(match &mut self.imp {
            Imp::Xoshiro(x) => {
                (x.next_u32_below(max_value.wrapping_sub(min_value) as u32) as i32).wrapping_add(min_value)
            }
            Imp::Compat(c) => {
                let range = i64::from(max_value) - i64::from(min_value);
                if range <= i64::from(i32::MAX) {
                    (c.sample() * range as f64) as i32 + min_value
                } else {
                    ((c.sample_for_large_range() * range as f64) as i64 + i64::from(min_value)) as i32
                }
            }
        })
    }

    /// `NextInt64()`: a non-negative `i64` less than `i64::MAX`.
    pub fn next_int64(&mut self) -> i64 {
        loop {
            let result = self.next_u64_raw() >> 1;
            if result != i64::MAX as u64 {
                return result as i64;
            }
        }
    }

    /// `NextInt64(maxValue)`: a value in `[0, max_value)`.
    pub fn next_int64_max(&mut self, max_value: i64) -> Result<i64> {
        if max_value < 0 {
            return Err(negative("maxValue", max_value));
        }
        Ok(self.next_int64_below(0, max_value))
    }

    /// `NextInt64(minValue, maxValue)`: a value in `[min_value, max_value)`.
    pub fn next_int64_min_max(&mut self, min_value: i64, max_value: i64) -> Result<i64> {
        if min_value > max_value {
            return Err(min_max_swapped());
        }
        Ok(self.next_int64_below(min_value, max_value))
    }

    fn next_int64_below(&mut self, min_value: i64, max_value: i64) -> i64 {
        let range = max_value.wrapping_sub(min_value) as u64;
        match &mut self.imp {
            Imp::Xoshiro(x) => (x.next_u64_below(range) as i64).wrapping_add(min_value),
            Imp::Compat(_) => {
                if range > 1 {
                    // The smallest power-of-two range covering the target,
                    // with rejection.
                    let bits = 64 - (range - 1).leading_zeros();
                    loop {
                        let result = self.next_u64_raw() >> (64 - bits);
                        if result < range {
                            return (result as i64).wrapping_add(min_value);
                        }
                    }
                }
                min_value
            }
        }
    }

    /// 64 random bits, the way each algorithm builds them for `NextInt64`.
    fn next_u64_raw(&mut self) -> u64 {
        match &mut self.imp {
            Imp::Xoshiro(x) => x.next_u64(),
            Imp::Compat(c) => {
                let mut part = |max: i32| (c.sample() * f64::from(max)) as u32 as u64;
                part(1 << 22) | (part(1 << 22) << 22) | (part(1 << 20) << 44)
            }
        }
    }

    /// `NextSingle()`: a value in `[0.0, 1.0)`.
    pub fn next_single(&mut self) -> f32 {
        match &mut self.imp {
            Imp::Xoshiro(x) => (x.next_u64() >> 40) as f32 * (1.0 / (1u32 << 24) as f32),
            Imp::Compat(c) => loop {
                // Rounding can produce 1.0, which is rejected.
                let f = c.sample() as f32;
                if f < 1.0 {
                    return f;
                }
            },
        }
    }

    /// `NextDouble()`: a value in `[0.0, 1.0)`.
    pub fn next_double(&mut self) -> f64 {
        match &mut self.imp {
            Imp::Xoshiro(x) => (x.next_u64() >> 11) as f64 * (1.0 / (1u64 << 53) as f64),
            Imp::Compat(c) => c.sample(),
        }
    }

    /// `NextBytes(buffer)`: fills `buffer` with random bytes.
    pub fn next_bytes(&mut self, buffer: &mut [u8]) {
        match &mut self.imp {
            Imp::Xoshiro(x) => x.fill_bytes(buffer),
            Imp::Compat(c) => {
                for b in buffer {
                    *b = c.internal_sample() as u8;
                }
            }
        }
    }

    /// `NextInteger<T>()`: a value in `[0, T::MAX]`.
    ///
    /// ```
    /// use rustnet_system::Random;
    /// let byte: u8 = Random::shared().next_integer();
    /// let wide: i128 = Random::shared().next_integer();
    /// assert!(wide >= 0);
    /// # let _ = byte;
    /// ```
    pub fn next_integer<T: RandomInteger>(&mut self) -> T {
        T::from_bits(self.next_masked_bits(T::MAX_BITS, |v| v <= T::MAX_BITS))
    }

    /// `NextInteger<T>(maxValue)`: a value in `[0, max_value)`.
    pub fn next_integer_max<T: RandomInteger>(&mut self, max_value: T) -> Result<T> {
        if max_value < T::ZERO {
            return Err(negative("maxValue", max_value));
        }
        Ok(T::in_range(self, max_value))
    }

    /// `NextInteger<T>(minValue, maxValue)`: a value in
    /// `[min_value, max_value)`.
    pub fn next_integer_min_max<T: RandomInteger>(&mut self, min_value: T, max_value: T) -> Result<T> {
        if min_value > max_value {
            return Err(min_max_swapped());
        }
        let range = T::wrapping_sub(max_value, min_value);
        Ok(if range < T::ZERO {
            // The range doesn't fit in T: draw over all of T and reject.
            loop {
                let value = T::from_bits(self.next_masked_bits(u128::MAX >> (128 - T::BITS), |_| true));
                if value >= min_value && value < max_value {
                    break value;
                }
            }
        } else {
            T::wrapping_add(T::in_range(self, range), min_value)
        })
    }

    /// Fills `ceil(bits/8)` little-endian bytes, masks the top byte to the
    /// bit length of `limit`, and repeats until `accept` holds.
    fn next_masked_bits(&mut self, limit: u128, accept: impl Fn(u128) -> bool) -> u128 {
        let bit_length = 128 - limit.leading_zeros() as usize;
        if bit_length == 0 {
            return 0;
        }
        let byte_count = bit_length.div_ceil(8);
        let top_bits = bit_length & 7;
        let top_mask = if top_bits == 0 { 0xFF } else { (1u8 << top_bits) - 1 };
        let mut bytes = [0u8; 16];
        loop {
            self.next_bytes(&mut bytes[..byte_count]);
            bytes[byte_count - 1] &= top_mask;
            let value = u128::from_le_bytes(bytes);
            if accept(value) {
                return value;
            }
        }
    }

    /// `NextBinaryFloat<T>()`: a value in `[0.0, 1.0)`.
    pub fn next_binary_float<T: RandomFloat>(&mut self) -> T {
        T::next(self)
    }

    /// `GetItems(choices, destination)`: fills `destination` with items
    /// picked at random from `choices`. Fails with `ArgumentException` if
    /// `choices` is empty.
    pub fn get_items_into<T: Clone>(&mut self, choices: &[T], destination: &mut [T]) -> Result<()> {
        if choices.is_empty() {
            return Err(empty_span("choices"));
        }
        // An unseeded generator can batch random bytes when every choice fits
        // in one; a seeded one must keep .NET's call sequence.
        if matches!(self.imp, Imp::Xoshiro(_)) && choices.len() <= 256 {
            let mut random = [0u8; 512];
            let mut destination = destination;
            if choices.len().is_power_of_two() {
                let mask = choices.len() - 1;
                while !destination.is_empty() {
                    let n = destination.len().min(random.len());
                    self.next_bytes(&mut random[..n]);
                    for (slot, &b) in destination[..n].iter_mut().zip(&random[..n]) {
                        *slot = choices[usize::from(b) & mask].clone();
                    }
                    destination = &mut destination[n..];
                }
            } else {
                let mask = choices.len().next_power_of_two() - 1;
                while !destination.is_empty() {
                    let n = (destination.len() * 2).min(random.len());
                    self.next_bytes(&mut random[..n]);
                    let mut i = 0;
                    for &b in &random[..n] {
                        if i >= destination.len() {
                            break;
                        }
                        let masked = usize::from(b) & mask;
                        if masked < choices.len() {
                            destination[i] = choices[masked].clone();
                            i += 1;
                        }
                    }
                    destination = &mut destination[i..];
                }
            }
        } else {
            for slot in destination {
                *slot = choices[self.index_below(choices.len())].clone();
            }
        }
        Ok(())
    }

    /// `GetItems(choices, length)`: `length` items picked at random from
    /// `choices`.
    pub fn get_items<T: Clone>(&mut self, choices: &[T], length: usize) -> Result<Vec<T>> {
        if choices.is_empty() {
            return Err(empty_span("choices"));
        }
        let mut items = vec![choices[0].clone(); length];
        self.get_items_into(choices, &mut items)?;
        Ok(items)
    }

    /// `Shuffle(values)`: a Fisher–Yates shuffle in place.
    pub fn shuffle<T>(&mut self, values: &mut [T]) {
        let n = values.len();
        for i in 0..n.saturating_sub(1) {
            // .NET's Next(i, n).
            let j = i + self.index_below(n - i);
            values.swap(i, j);
        }
    }

    /// An index in `[0, len)`: .NET's `Next(len)`, widened to `NextInt64`
    /// for lengths .NET's `int`-sized spans can't have.
    fn index_below(&mut self, len: usize) -> usize {
        match i32::try_from(len) {
            Ok(len) => self.next_below(len) as usize,
            Err(_) => self.next_int64_below(0, len as i64) as usize,
        }
    }

    /// `GetString(choices, length)`: a string of `length` characters picked
    /// at random from `choices`.
    pub fn get_string(&mut self, choices: &str, length: usize) -> Result<String> {
        if choices.is_empty() {
            return Err(empty_span("choices"));
        }
        if length == 0 {
            return Ok(String::new());
        }
        if choices.is_ascii() {
            let mut out = vec![0u8; length];
            self.get_items_into(choices.as_bytes(), &mut out)?;
            // ASCII bytes are valid UTF-8.
            return Ok(String::from_utf8(out).expect("ASCII choices"));
        }
        let chars: Vec<char> = choices.chars().collect();
        Ok(self.get_items(&chars, length)?.into_iter().collect())
    }

    /// `GetHexString(stringLength, lowercase)`: random hexadecimal digits.
    pub fn get_hex_string(&mut self, string_length: usize, lowercase: bool) -> String {
        self.get_string(hex_choices(lowercase), string_length).expect("hex choices are not empty")
    }

    /// `GetHexString(destination, lowercase)`: fills `destination` with
    /// random ASCII hexadecimal digits.
    pub fn get_hex_string_into(&mut self, destination: &mut [u8], lowercase: bool) {
        self.get_items_into(hex_choices(lowercase).as_bytes(), destination).expect("hex choices are not empty");
    }
}

fn hex_choices(lowercase: bool) -> &'static str {
    if lowercase { "0123456789abcdef" } else { "0123456789ABCDEF" }
}

/// Xoshiro256**, as in .NET's `XoshiroImpl`. Written in 2018 by David
/// Blackman and Sebastiano Vigna, public domain (CC0).
#[derive(Clone)]
struct Xoshiro {
    s: [u64; 4],
}

impl Xoshiro {
    fn from_os() -> Self {
        loop {
            let mut bytes = [0u8; 32];
            getrandom::fill(&mut bytes).expect("the operating system's random source failed");
            let s: [u64; 4] = std::array::from_fn(|i| u64::from_le_bytes(bytes[i * 8..i * 8 + 8].try_into().unwrap()));
            // At least one word must be non-zero.
            if s.iter().any(|&w| w != 0) {
                return Xoshiro { s };
            }
        }
    }

    #[inline]
    fn next_u64(&mut self) -> u64 {
        let [s0, s1, s2, s3] = &mut self.s;
        let result = s1.wrapping_mul(5).rotate_left(7).wrapping_mul(9);
        let t = *s1 << 17;
        *s2 ^= *s0;
        *s3 ^= *s1;
        *s1 ^= *s2;
        *s0 ^= *s3;
        *s2 ^= t;
        *s3 = s3.rotate_left(45);
        result
    }

    #[inline]
    fn next_u32(&mut self) -> u32 {
        (self.next_u64() >> 32) as u32
    }

    /// Lemire's nearly divisionless bounded integer.
    #[inline]
    fn next_u32_below(&mut self, max: u32) -> u32 {
        let mut product = u64::from(max) * u64::from(self.next_u32());
        let mut low = product as u32;
        if low < max {
            let remainder = max.wrapping_neg() % max;
            while low < remainder {
                product = u64::from(max) * u64::from(self.next_u32());
                low = product as u32;
            }
        }
        (product >> 32) as u32
    }

    #[inline]
    fn next_u64_below(&mut self, max: u64) -> u64 {
        let mut product = u128::from(max) * u128::from(self.next_u64());
        let mut low = product as u64;
        if low < max {
            let remainder = max.wrapping_neg() % max;
            while low < remainder {
                product = u128::from(max) * u128::from(self.next_u64());
                low = product as u64;
            }
        }
        (product >> 64) as u64
    }

    fn fill_bytes(&mut self, buffer: &mut [u8]) {
        let mut chunks = buffer.chunks_exact_mut(8);
        for chunk in &mut chunks {
            chunk.copy_from_slice(&self.next_u64().to_le_bytes());
        }
        let rest = chunks.into_remainder();
        if !rest.is_empty() {
            let next = self.next_u64().to_le_bytes();
            rest.copy_from_slice(&next[..rest.len()]);
        }
    }
}

/// .NET's legacy seeded generator (a modified Knuth subtractive generator),
/// kept bit-for-bit so seeded sequences match.
struct CompatPrng {
    seed_array: [i32; 56],
    inext: usize,
    inextp: usize,
}

impl CompatPrng {
    fn new(seed: i32) -> Self {
        let mut seed_array = [0i32; 56];
        let subtraction = if seed == i32::MIN { i32::MAX } else { seed.abs() };
        let mut mj = 161_803_398 - subtraction;
        seed_array[55] = mj;
        let mut mk = 1i32;
        let mut ii = 0;
        for _ in 1..55 {
            ii += 21;
            if ii >= 55 {
                ii -= 55;
            }
            seed_array[ii] = mk;
            mk = mj.wrapping_sub(mk);
            if mk < 0 {
                mk = mk.wrapping_add(i32::MAX);
            }
            mj = seed_array[ii];
        }
        for _ in 1..5 {
            for i in 1..56 {
                let mut n = i + 30;
                if n >= 55 {
                    n -= 55;
                }
                seed_array[i] = seed_array[i].wrapping_sub(seed_array[1 + n]);
                if seed_array[i] < 0 {
                    seed_array[i] = seed_array[i].wrapping_add(i32::MAX);
                }
            }
        }
        CompatPrng { seed_array, inext: 0, inextp: 21 }
    }

    fn internal_sample(&mut self) -> i32 {
        let mut inext = self.inext + 1;
        if inext >= 56 {
            inext = 1;
        }
        let mut inextp = self.inextp + 1;
        if inextp >= 56 {
            inextp = 1;
        }
        let mut ret = self.seed_array[inext].wrapping_sub(self.seed_array[inextp]);
        if ret == i32::MAX {
            ret -= 1;
        }
        if ret < 0 {
            ret = ret.wrapping_add(i32::MAX);
        }
        self.seed_array[inext] = ret;
        self.inext = inext;
        self.inextp = inextp;
        ret
    }

    fn sample(&mut self) -> f64 {
        f64::from(self.internal_sample()) * (1.0 / f64::from(i32::MAX))
    }

    fn sample_for_large_range(&mut self) -> f64 {
        let mut result = self.internal_sample();
        if self.internal_sample() % 2 == 0 {
            result = -result;
        }
        let mut d = f64::from(result);
        d += f64::from(i32::MAX - 1);
        d /= f64::from(2u32 * i32::MAX as u32 - 1);
        d
    }
}

thread_local! {
    static SHARED: RefCell<Random> = RefCell::new(Random::new());
}

/// Runs `f` on this thread's shared generator. A call made while it is in
/// use (from an item's `Clone` during `get_items`, say) gets a fresh
/// generator instead of failing.
fn with_shared<R>(f: impl FnOnce(&mut Random) -> R) -> R {
    SHARED.with(|cell| match cell.try_borrow_mut() {
        Ok(mut random) => f(&mut random),
        Err(_) => f(&mut Random::new()),
    })
}

/// `Random.Shared`: a thread-safe generator, from [`Random::shared`]. Each
/// thread has its own Xoshiro256** state, so calls never contend.
#[derive(Debug, Clone, Copy)]
pub struct SharedRandom(());

macro_rules! shared_methods {
    ($( $(#[$doc:meta])* fn $name:ident $(<$g:ident : $bound:path>)? ($($arg:ident : $ty:ty),*) -> $ret:ty; )*) => {
        impl SharedRandom {
            $(
                $(#[$doc])*
                pub fn $name $(<$g: $bound>)? (&self, $($arg: $ty),*) -> $ret {
                    with_shared(|r| r.$name($($arg),*))
                }
            )*
        }
    };
}

shared_methods! {
    /// See [`Random::next`].
    fn next() -> i32;
    /// See [`Random::next_max`].
    fn next_max(max_value: i32) -> Result<i32>;
    /// See [`Random::next_min_max`].
    fn next_min_max(min_value: i32, max_value: i32) -> Result<i32>;
    /// See [`Random::next_int64`].
    fn next_int64() -> i64;
    /// See [`Random::next_int64_max`].
    fn next_int64_max(max_value: i64) -> Result<i64>;
    /// See [`Random::next_int64_min_max`].
    fn next_int64_min_max(min_value: i64, max_value: i64) -> Result<i64>;
    /// See [`Random::next_single`].
    fn next_single() -> f32;
    /// See [`Random::next_double`].
    fn next_double() -> f64;
    /// See [`Random::next_bytes`].
    fn next_bytes(buffer: &mut [u8]) -> ();
    /// See [`Random::next_integer`].
    fn next_integer<T: RandomInteger>() -> T;
    /// See [`Random::next_integer_max`].
    fn next_integer_max<T: RandomInteger>(max_value: T) -> Result<T>;
    /// See [`Random::next_integer_min_max`].
    fn next_integer_min_max<T: RandomInteger>(min_value: T, max_value: T) -> Result<T>;
    /// See [`Random::next_binary_float`].
    fn next_binary_float<T: RandomFloat>() -> T;
    /// See [`Random::get_string`].
    fn get_string(choices: &str, length: usize) -> Result<String>;
    /// See [`Random::get_hex_string`].
    fn get_hex_string(string_length: usize, lowercase: bool) -> String;
    /// See [`Random::get_hex_string_into`].
    fn get_hex_string_into(destination: &mut [u8], lowercase: bool) -> ();
}

impl SharedRandom {
    /// See [`Random::get_items_into`].
    pub fn get_items_into<T: Clone>(&self, choices: &[T], destination: &mut [T]) -> Result<()> {
        with_shared(|r| r.get_items_into(choices, destination))
    }

    /// See [`Random::get_items`].
    pub fn get_items<T: Clone>(&self, choices: &[T], length: usize) -> Result<Vec<T>> {
        with_shared(|r| r.get_items(choices, length))
    }

    /// See [`Random::shuffle`].
    pub fn shuffle<T>(&self, values: &mut [T]) {
        with_shared(|r| r.shuffle(values))
    }
}

mod sealed {
    pub trait Sealed {}
}

/// The integer types [`Random::next_integer`] and friends accept (.NET's
/// `IBinaryInteger<T>` constraint): every primitive integer. Sealed.
pub trait RandomInteger: Copy + PartialOrd + fmt::Display + sealed::Sealed {
    #[doc(hidden)]
    const ZERO: Self;
    #[doc(hidden)]
    const BITS: u32;
    /// `T::MAX` as raw bits.
    #[doc(hidden)]
    const MAX_BITS: u128;
    #[doc(hidden)]
    fn from_bits(bits: u128) -> Self;
    #[doc(hidden)]
    fn wrapping_sub(a: Self, b: Self) -> Self;
    #[doc(hidden)]
    fn wrapping_add(a: Self, b: Self) -> Self;
    /// `NextBinaryIntegerInRange`: `[0, max)` for a non-negative `max`.
    #[doc(hidden)]
    fn in_range(r: &mut Random, max: Self) -> Self;
}

macro_rules! random_integer {
    ($($t:ty => $path:ident),*) => {$(
        impl sealed::Sealed for $t {}
        impl RandomInteger for $t {
            const ZERO: Self = 0;
            const BITS: u32 = <$t>::BITS;
            const MAX_BITS: u128 = <$t>::MAX as u128;
            #[inline]
            fn from_bits(bits: u128) -> Self {
                bits as $t
            }
            #[inline]
            fn wrapping_sub(a: Self, b: Self) -> Self {
                a.wrapping_sub(b)
            }
            #[inline]
            fn wrapping_add(a: Self, b: Self) -> Self {
                a.wrapping_add(b)
            }
            #[inline]
            fn in_range(r: &mut Random, max: Self) -> Self {
                random_integer!(@$path r, max, $t)
            }
        }
    )*};
    // Types that fit in `int`: .NET calls `Next(int)`.
    (@int $r:ident, $max:ident, $t:ty) => { $r.next_below($max as i32) as $t };
    // Types that fit in `long`: .NET calls `NextInt64(long)`.
    (@long $r:ident, $max:ident, $t:ty) => { $r.next_int64_below(0, $max as i64) as $t };
    // Wider types: `NextInt64` when the bound fits, else masked bytes.
    (@wide $r:ident, $max:ident, $t:ty) => {{
        let bits = $max as u128;
        if bits <= i64::MAX as u128 {
            $r.next_int64_below(0, bits as i64) as $t
        } else {
            $r.next_masked_bits(bits - 1, |v| v < bits) as $t
        }
    }};
}

random_integer!(i8 => int, u8 => int, i16 => int, u16 => int, i32 => int, u32 => long, i64 => long,
    u64 => wide, i128 => wide, u128 => wide);
#[cfg(target_pointer_width = "64")]
random_integer!(isize => long, usize => wide);
#[cfg(not(target_pointer_width = "64"))]
random_integer!(isize => int, usize => long);

/// The floating-point types [`Random::next_binary_float`] accepts. Sealed.
pub trait RandomFloat: Copy + sealed::Sealed {
    #[doc(hidden)]
    fn next(r: &mut Random) -> Self;
}

impl sealed::Sealed for f32 {}
impl RandomFloat for f32 {
    fn next(r: &mut Random) -> Self {
        r.next_single()
    }
}
impl sealed::Sealed for f64 {}
impl RandomFloat for f64 {
    fn next(r: &mut Random) -> Self {
        r.next_double()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ExceptionKind;

    /// Sequences produced by .NET 8+ for `new Random(seed)`.
    #[test]
    fn seeded_sequences_match_dotnet() {
        let mut r = Random::with_seed(42);
        let v: Vec<i32> = (0..5).map(|_| r.next()).collect();
        assert_eq!(v, [1434747710, 302596119, 269548474, 1122627734, 361709742]);
        let mut r = Random::with_seed(42);
        let v: Vec<i32> = (0..5).map(|_| r.next_max(100).unwrap()).collect();
        assert_eq!(v, [66, 14, 12, 52, 16]);
        let mut r = Random::with_seed(0);
        assert_eq!(r.next(), 1559595546);
        let mut r = Random::with_seed(i32::MIN);
        assert_eq!(r.next(), Random::with_seed(i32::MAX).next());
    }

    #[test]
    fn argument_validation() {
        let mut r = Random::new();
        let e = r.next_max(-1).unwrap_err();
        assert_eq!(*e.kind(), ExceptionKind::ArgumentOutOfRangeException);
        assert_eq!(e.message(), "maxValue ('-1') must be a non-negative value. (Parameter 'maxValue')");
        let e = r.next_min_max(5, 4).unwrap_err();
        assert_eq!(e.message(), "'minValue' cannot be greater than maxValue. (Parameter 'minValue')");
        assert!(r.next_int64_min_max(1, 0).is_err());
        assert!(r.next_integer_max(-1i8).is_err());
        assert_eq!(*r.get_items::<i32>(&[], 3).unwrap_err().kind(), ExceptionKind::ArgumentException);
        assert!(r.get_string("", 3).is_err());
        assert_eq!(r.next_max(0).unwrap(), 0);
        assert_eq!(r.next_min_max(7, 7).unwrap(), 7);
        assert_eq!(Random::with_seed(1).next_int64_min_max(7, 8).unwrap(), 7);
    }

    #[test]
    fn ranges_hold() {
        for mut r in [Random::new(), Random::with_seed(7)] {
            for _ in 0..2000 {
                let v = r.next_min_max(-5, 5).unwrap();
                assert!((-5..5).contains(&v));
                let v = r.next_min_max(i32::MIN, i32::MAX).unwrap();
                assert!(v < i32::MAX);
                let v = r.next_int64_min_max(i64::MIN, i64::MAX).unwrap();
                assert!(v < i64::MAX);
                let v = r.next_int64_max(1_000_000_000_000).unwrap();
                assert!((0..1_000_000_000_000).contains(&v));
                assert!((0.0..1.0).contains(&r.next_double()));
                assert!((0.0..1.0).contains(&r.next_single()));
                assert!(r.next() >= 0);
                assert!(r.next_int64() >= 0);
                let v: i8 = r.next_integer_min_max(-128, 127).unwrap();
                assert!(v < 127);
                let v: u128 = r.next_integer_max(u128::MAX).unwrap();
                assert!(v < u128::MAX);
                let v: i128 = r.next_integer_min_max(i128::MIN, i128::MAX).unwrap();
                assert!(v < i128::MAX);
                let v: u64 = r.next_integer_max(u64::MAX - 3).unwrap();
                assert!(v < u64::MAX - 3);
                let v: i16 = r.next_integer();
                assert!(v >= 0);
                let v: u8 = r.next_integer_max(3).unwrap();
                assert!(v < 3);
                let f: f32 = r.next_binary_float();
                assert!((0.0..1.0).contains(&f));
            }
        }
    }

    #[test]
    fn values_are_spread() {
        let mut r = Random::new();
        let mut seen = [0u32; 10];
        for _ in 0..10_000 {
            seen[r.next_max(10).unwrap() as usize] += 1;
        }
        assert!(seen.iter().all(|&n| n > 800), "{seen:?}");
        let mut bytes = [0u8; 37];
        r.next_bytes(&mut bytes);
        assert!(bytes.iter().any(|&b| b != 0));
    }

    #[test]
    fn items_shuffle_and_strings() {
        for mut r in [Random::new(), Random::with_seed(3)] {
            let items = r.get_items(&[1, 2, 3], 1000).unwrap();
            assert!(items.iter().all(|i| (1..=3).contains(i)));
            assert!((1..=3).all(|n| items.contains(&n)));
            let items = r.get_items(&['a', 'b', 'c', 'd'], 600).unwrap();
            assert!(items.iter().all(|c| "abcd".contains(*c)));
            let mut v: Vec<u32> = (0..100).collect();
            r.shuffle(&mut v);
            let mut sorted = v.clone();
            sorted.sort_unstable();
            assert_eq!(sorted, (0..100).collect::<Vec<_>>());
            assert_ne!(v, sorted);
            let hex = r.get_hex_string(32, true);
            assert_eq!(hex.len(), 32);
            assert!(hex.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
            let s = r.get_string("äöü", 10).unwrap();
            assert_eq!(s.chars().count(), 10);
            assert!(s.chars().all(|c| "äöü".contains(c)));
            assert_eq!(r.get_string("ab", 0).unwrap(), "");
        }
        let mut one = [0];
        Random::new().shuffle(&mut one);
        Random::new().shuffle::<u8>(&mut []);
    }

    #[test]
    fn shared_is_usable_across_threads() {
        let handles: Vec<_> = (0..4)
            .map(|_| std::thread::spawn(|| (0..1000).map(|_| Random::shared().next_max(10).unwrap()).sum::<i32>()))
            .collect();
        for h in handles {
            assert!(h.join().unwrap() > 0);
        }
        let mut buf = [0u8; 8];
        Random::shared().get_hex_string_into(&mut buf, false);
        // An item whose Clone uses the shared generator.
        #[derive(Debug, PartialEq)]
        struct Tagged(i32);
        impl Clone for Tagged {
            fn clone(&self) -> Self {
                assert!(Random::shared().next_max(10).unwrap() < 10);
                Tagged(self.0)
            }
        }
        assert_eq!(Random::shared().get_items(&[Tagged(1)], 3).unwrap(), vec![Tagged(1); 3]);
        assert!(buf.iter().all(|b| b.is_ascii_hexdigit()));
    }
}
