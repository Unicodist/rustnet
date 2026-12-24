use crate::BigInteger;
use rustnet_system::globalization::{NumberFormatInfo, NumberStyles};
use rustnet_system::{ExceptionKind, IFormattable, INumberBase, IParsable, Result, string_format};
use std::collections::HashSet;
use std::hash::{BuildHasher, RandomState};

/// xorshift64*, enough to vary test inputs reproducibly.
pub(crate) struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// `n` random limbs, the top one not zero.
    pub fn limbs(&mut self, n: usize) -> Vec<u64> {
        let mut limbs: Vec<u64> = (0..n).map(|_| self.next()).collect();
        if let Some(top) = limbs.last_mut() {
            *top |= 1;
        }
        limbs
    }

    /// `n` limbs that are mostly all zeros or all ones, the top one not
    /// zero.
    pub fn runs(&mut self, n: usize) -> Vec<u64> {
        let mut limbs: Vec<u64> = (0..n)
            .map(|_| match self.next() % 8 {
                0..=2 => 0,
                3..=5 => u64::MAX,
                6 => 1 << 63,
                _ => self.next(),
            })
            .collect();
        if let Some(top) = limbs.last_mut() {
            *top |= 1 << (self.next() % 64);
        }
        limbs
    }
}

fn big(text: &str) -> BigInteger {
    text.parse().unwrap()
}

/// A sign and hexadecimal digits, the form of the numbers in
/// `dotnet_cases.txt`.
fn hex(text: &str) -> BigInteger {
    let (negative, digits) = match text.strip_prefix('-') {
        Some(digits) => (true, digits),
        None => (false, text),
    };
    let value = BigInteger::parse_styles(&format!("0{digits}"), NumberStyles::HEX_NUMBER).unwrap();
    if negative { -value } else { value }
}

fn kind_name<T>(result: Result<T>) -> String {
    match result {
        Ok(_) => "no exception".into(),
        Err(e) => e.kind().name().into(),
    }
}

/// Tab-separated inputs and results recorded from .NET 10's BigInteger for
/// random and boundary values. `!` marks an exception.
#[test]
fn results_match_dotnet() {
    for line in include_str!("dotnet_cases.txt").lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        match fields[..] {
            ["fmt", value, format, expected] => {
                let result = hex(value).to_string_format(format);
                match expected.strip_prefix('!') {
                    Some(exception) => assert_eq!(kind_name(result), exception, "{line}"),
                    None => assert_eq!(result.unwrap(), expected, "{line}"),
                }
            }
            ["parse", text, styles, expected] => {
                let styles = NumberStyles::from_bits(styles.parse().unwrap());
                let result = BigInteger::parse_styles(&text.replace("\\0", "\0"), styles);
                match expected.strip_prefix('!') {
                    Some(exception) => assert_eq!(kind_name(result), exception, "{line}"),
                    None => assert_eq!(result.unwrap(), hex(expected), "{line}"),
                }
            }
            ["pow", value, exponent, power] => {
                assert_eq!(hex(value).pow(exponent.parse().unwrap()).unwrap(), hex(power), "{line}");
            }
            ["modpow", value, exponent, modulus, power] => {
                assert_eq!(hex(value).mod_pow(&hex(exponent), &hex(modulus)).unwrap(), hex(power), "{line}");
            }
            ["bin", a, b, sum, difference, product, quotient, rest, and, or, xor, order, gcd, max, min, sign] => {
                let (a, b) = (hex(a), hex(b));
                assert_eq!(&a + &b, hex(sum), "{line}");
                assert_eq!(&a - &b, hex(difference), "{line}");
                assert_eq!(&a * &b, hex(product), "{line}");
                if !b.is_zero() {
                    assert_eq!(a.div_rem(&b).unwrap(), (hex(quotient), hex(rest)), "{line}");
                }
                assert_eq!(&a & &b, hex(and), "{line}");
                assert_eq!(&a | &b, hex(or), "{line}");
                assert_eq!(&a ^ &b, hex(xor), "{line}");
                assert_eq!((a.cmp(&b) as i32).to_string(), order, "{line}");
                assert_eq!(a.greatest_common_divisor(&b), hex(gcd), "{line}");
                assert_eq!(a.max_magnitude(&b), hex(max), "{line}");
                assert_eq!(a.min_magnitude(&b), hex(min), "{line}");
                assert_eq!(a.copy_sign(&b), hex(sign), "{line}");
            }
            _ => panic!("unknown case: {line}"),
        }
    }
}

/// Values around every representation boundary, with both signs.
fn boundary_values() -> Vec<BigInteger> {
    let mut values = vec![BigInteger::ZERO];
    for shift in [0, 1, 7, 31, 32, 63, 64, 65, 127, 128, 129, 191, 192] {
        for offset in -1..=1 {
            let value = (BigInteger::ONE << shift) + offset;
            values.push(-&value);
            values.push(value);
        }
    }
    values
}

#[test]
fn every_operator_form_agrees() {
    let values = boundary_values();
    for a in &values {
        for b in &values {
            macro_rules! check {
                ($op:tt $assign:tt) => {
                    let expected = a $op b;
                    assert_eq!(a.clone() $op b, expected);
                    assert_eq!(a $op b.clone(), expected);
                    assert_eq!(a.clone() $op b.clone(), expected);
                    let mut assigned = a.clone();
                    assigned $assign b;
                    assert_eq!(assigned, expected);
                    // The one representation of each value.
                    assert_eq!(BigInteger::from_byte_array(&expected.to_byte_array()), expected);
                };
            }
            check!(+ +=);
            check!(- -=);
            check!(* *=);
            check!(& &=);
            check!(| |=);
            check!(^ ^=);
            if !b.is_zero() {
                check!(/ /=);
                check!(% %=);
                assert_eq!(&(a / b * b) + &(a % b), *a);
                assert_eq!(a.divide(b).unwrap(), a / b);
                assert_eq!(a.remainder(b).unwrap(), a % b);
            }
            assert_eq!(&(a + b) - b, *a);
            assert_eq!(&(a & b) + &(a | b), a + b);
            assert_eq!(&(a | b) - &(a & b), a ^ b);
            assert_eq!(a.cmp(b), (a - b).sign().cmp(&0));
        }
        assert_eq!(!a, -a - 1);
        assert_eq!(!a.clone(), !a);
        assert_eq!(a * a, a * &a.clone(), "squaring");
    }
}

#[test]
fn small_values_match_native_arithmetic() {
    for a in -40i64..40 {
        for b in -40i64..40 {
            let (x, y) = (BigInteger::new(a), BigInteger::new(b));
            assert_eq!(&x + &y, a + b);
            assert_eq!(&x - &y, a - b);
            assert_eq!(&x * &y, a * b);
            assert_eq!(&x & &y, a & b);
            assert_eq!(&x | &y, a | b);
            assert_eq!(&x ^ &y, a ^ b);
            if b != 0 {
                assert_eq!(&x / &y, a / b);
                assert_eq!(&x % &y, a % b);
            }
            assert_eq!(x.cmp(&y), a.cmp(&b));
        }
        for shift in 0..20 {
            assert_eq!(BigInteger::new(a) << shift, a << shift);
            assert_eq!(BigInteger::new(a) >> shift, a >> shift);
        }
    }
}

#[test]
fn primitives_on_either_side() {
    let value = big("100000000000000000000");
    assert_eq!((&value + 1).to_string(), "100000000000000000001");
    assert_eq!((1i32 + &value).to_string(), "100000000000000000001");
    assert_eq!((1u8 - value.clone()).to_string(), "-99999999999999999999");
    assert_eq!(&value * -2i128, big("-200000000000000000000"));
    assert_eq!(i128::MIN + BigInteger::ZERO, i128::MIN);
    assert_eq!(value.clone() / 3u64 * 3usize + &value % 3, value);
    assert_eq!(7 / BigInteger::new(-2), -3);
    let mut total = value;
    total += u64::MAX;
    total -= i64::MIN;
    total %= 1_000_000_007;
    assert_eq!(total, (100_000_000_000_000_000_000i128 + i128::from(u64::MAX) - i128::from(i64::MIN)) % 1_000_000_007);
    assert!(total > 5 && total != 5u8 && total < u128::MAX);
    assert!(BigInteger::new(-1) < 0u64);
}

#[test]
fn sums_and_products() {
    let numbers: Vec<BigInteger> = (1..=30).map(BigInteger::new).collect();
    assert_eq!(numbers.iter().sum::<BigInteger>(), 465);
    assert_eq!(numbers.iter().product::<BigInteger>().to_string(), "265252859812191058636308480000000");
    assert_eq!(numbers.into_iter().sum::<BigInteger>(), 465);
}

#[test]
fn division_by_zero() {
    let (zero, large) = (BigInteger::ZERO, BigInteger::ONE << 100);
    for value in [&zero, &BigInteger::ONE, &large] {
        assert_eq!(kind_name(value.divide(&zero)), "DivideByZeroException");
        assert_eq!(kind_name(value.remainder(&zero)), "DivideByZeroException");
        assert_eq!(kind_name(value.div_rem(&zero)), "DivideByZeroException");
        assert_eq!(kind_name(value.mod_pow(&zero, &zero)), "DivideByZeroException");
        assert!(std::panic::catch_unwind(|| value / 0).is_err());
        assert!(std::panic::catch_unwind(|| value % 0).is_err());
        assert!(std::panic::catch_unwind(|| value.clone() / 0).is_err());
    }
}

#[test]
fn powers() {
    assert_eq!(BigInteger::ZERO.pow(0).unwrap(), 1);
    assert_eq!(BigInteger::ZERO.pow(5).unwrap(), 0);
    assert_eq!(BigInteger::MINUS_ONE.pow(i32::MAX).unwrap(), -1);
    assert_eq!(BigInteger::new(-2).pow(64).unwrap(), 1u128 << 64);
    assert_eq!(BigInteger::new(-2).pow(65).unwrap(), -(1i128 << 65));
    assert_eq!(BigInteger::new(10).pow(300).unwrap().to_string(), format!("1{}", "0".repeat(300)));
    assert_eq!(kind_name(BigInteger::ONE.pow(-1)), "ArgumentOutOfRangeException");
    assert_eq!(
        kind_name(BigInteger::ONE.mod_pow(&BigInteger::MINUS_ONE, &BigInteger::ONE)),
        "ArgumentOutOfRangeException"
    );
    // Fermat, for the Mersenne prime 2^521 - 1.
    let prime = (BigInteger::ONE << 521) - 1;
    assert_eq!(BigInteger::new(3).mod_pow(&(&prime - 1), &prime).unwrap(), 1);
    assert_eq!(BigInteger::new(5).mod_pow(&BigInteger::ZERO, &BigInteger::ONE).unwrap(), 0);
    assert_eq!(BigInteger::new(-5).mod_pow(&BigInteger::new(3), &BigInteger::new(7)).unwrap(), -6);
}

#[test]
fn greatest_common_divisors() {
    let zero = BigInteger::ZERO;
    assert_eq!(zero.greatest_common_divisor(&zero), 0);
    assert_eq!(zero.greatest_common_divisor(&BigInteger::new(-6)), 6);
    let mut rng = Rng::new(6);
    for n in [1, 2, 3, 5, 20] {
        for _ in 0..20 {
            let [a, b, common] = [n, n + 1, n].map(|n| BigInteger::from_limbs(rng.next() % 2 == 0, rng.runs(n)));
            let gcd = a.greatest_common_divisor(&b);
            assert_eq!((&a % &gcd, &b % &gcd), (BigInteger::ZERO, BigInteger::ZERO));
            assert_eq!((&a / &gcd).greatest_common_divisor(&(&b / &gcd)), 1);
            assert_eq!((&a * &common).greatest_common_divisor(&(&b * &common)), gcd * common.abs());
        }
    }
    // Consecutive Fibonacci numbers take the most steps.
    let (mut a, mut b) = (BigInteger::ZERO, BigInteger::ONE);
    for _ in 0..1000 {
        (a, b) = (b.clone(), a + b);
    }
    assert_eq!(a.greatest_common_divisor(&b), 1);
}

#[test]
fn shifts() {
    let value = big("-123456789012345678901234567890");
    assert_eq!(&value >> 1000, -1);
    assert_eq!(value.abs() >> 1000, 0);
    assert_eq!(&value << -3, &value >> 3);
    assert_eq!(&value >> -200, &value << 200);
    assert_eq!((&value << 200) >> 200, value);
    assert_eq!(&value >> i32::MAX, -1);
    assert_eq!(&value << i32::MIN, -1);
    assert_eq!(BigInteger::ZERO << i32::MAX, 0);
    assert_eq!(BigInteger::ZERO >> i32::MIN, 0);
    // Rounding carries into a new limb.
    let ones = -((BigInteger::ONE << 128) - 1);
    assert_eq!(ones >> 64, -(1i128 << 64));
    let mut assigned = BigInteger::new(5);
    assigned <<= 70;
    assigned >>= 69;
    assert_eq!(assigned, 10);
}

#[test]
fn unsigned_right_shift_fills_with_zeros() {
    let shifted = |value: BigInteger, shift| value.unsigned_right_shift(shift);
    assert_eq!(shifted(BigInteger::new(-1), 0), -1);
    assert_eq!(shifted(BigInteger::new(-1), 1), u64::MAX >> 1);
    assert_eq!(shifted(BigInteger::new(-1), 63), 1);
    assert_eq!(shifted(BigInteger::new(-1), 64), -1);
    assert_eq!(shifted(BigInteger::new(i64::MIN), 4), 1u64 << 59);
    assert_eq!(shifted(BigInteger::new(i64::MIN) - 1, 64), -1);
    assert_eq!(shifted(BigInteger::new(i64::MIN) - 1, 65), u64::MAX >> 1);
    assert_eq!(shifted(BigInteger::new(-8), -2), -32);
    assert_eq!(shifted(BigInteger::new(80), 2), 20);
    assert_eq!(shifted(-(BigInteger::ONE << 127), 64), i64::MIN);
}

#[test]
fn rotations_and_bit_counts() {
    // The 32-bit words a value takes form the ring.
    assert_eq!(BigInteger::new(1).rotate_left(31), 1u32 << 31);
    assert_eq!(BigInteger::new(1).rotate_left(32), 1);
    assert_eq!(BigInteger::new(1).rotate_right(1), 1u32 << 31);
    assert_eq!(BigInteger::new(-2).rotate_right(1), i32::MAX);
    assert_eq!(BigInteger::new(1u64 << 32).rotate_left(32), 1);
    assert_eq!(BigInteger::ZERO.rotate_left(5), 0);
    let value = BigInteger::new(0xF000_0000_1234_5678u64);
    assert_eq!(value.rotate_left(8), 0x0000_0012_3456_78F0u64);
    assert_eq!(value.rotate_left(40), 0x3456_78F0_0000_0012u64);
    assert_eq!(value.rotate_right(24), value.rotate_left(40));
    for value in boundary_values() {
        for shift in [1, 31, 32, 33, 100, i32::MAX, i32::MIN] {
            if !value.is_negative() {
                assert_eq!(value.rotate_left(shift).pop_count(), value.pop_count(), "{value} by {shift}");
            }
        }
    }

    let counts = |value: BigInteger| (value.pop_count(), value.leading_zero_count(), value.trailing_zero_count());
    assert_eq!(counts(BigInteger::ZERO), (0, 32, 32));
    assert_eq!(counts(BigInteger::new(1)), (1, 31, 0));
    assert_eq!(counts(BigInteger::new(-1)), (32, 0, 0));
    assert_eq!(counts(BigInteger::new(1u64 << 32)), (1, 31, 32));
    assert_eq!(counts(BigInteger::new(-(1i64 << 31))), (1, 0, 31));
    assert_eq!(BigInteger::new(1023).log2().unwrap(), 9);
    assert_eq!(BigInteger::ZERO.log2().unwrap(), 0);
    assert_eq!(kind_name(BigInteger::MINUS_ONE.log2()), "ArgumentOutOfRangeException");
}

#[test]
fn properties() {
    let (minus, zero, one) = (BigInteger::MINUS_ONE, BigInteger::ZERO, BigInteger::ONE);
    assert_eq!([minus.sign(), zero.sign(), one.sign()], [-1, 0, 1]);
    assert_eq!([minus.is_one(), zero.is_one(), one.is_one()], [false, false, true]);
    assert_eq!([minus.is_positive(), zero.is_positive(), one.is_positive()], [false, true, true]);
    assert!(zero.is_even() && zero.is_zero() && one.is_odd_integer() && minus.is_odd_integer());
    let power = BigInteger::ONE << 200;
    assert!(power.is_power_of_two() && !(-&power).is_power_of_two() && !(&power + 1).is_power_of_two());
    assert!(!zero.is_power_of_two() && one.is_power_of_two());
    assert_eq!((-zero.clone()).sign(), 0);
    assert_eq!(BigInteger::default(), zero);
    assert_eq!(BigInteger::max(one.clone(), minus.clone()), one);
    assert_eq!(BigInteger::new(5).clamp(minus, one), 1);
}

#[test]
fn equal_values_hash_alike() {
    let state = RandomState::new();
    let values: HashSet<BigInteger> = boundary_values().into_iter().collect();
    for value in &values {
        let mut shrunk = (value << 200) + 1;
        shrunk -= 1;
        shrunk >>= 200;
        assert_eq!(&shrunk, value);
        assert_eq!(state.hash_one(&shrunk), state.hash_one(value));
        assert!(values.contains(&shrunk));
    }
}

#[test]
fn logarithms() {
    assert_eq!(BigInteger::ZERO.log(), f64::NEG_INFINITY);
    assert!(BigInteger::MINUS_ONE.log().is_nan());
    assert!(BigInteger::new(3).log_base(1.0).is_nan());
    assert!(BigInteger::new(3).log_base(0.0).is_nan());
    assert!(BigInteger::new(3).log_base(f64::INFINITY).is_nan());
    assert_eq!(BigInteger::ONE.log_base(f64::INFINITY), 0.0);
    assert!((BigInteger::new(10).pow(1000).unwrap().log10() - 1000.0).abs() < 1e-9);
}

#[test]
fn integer_conversions() {
    macro_rules! check {
        ($($t:ty)*) => {$(
            for value in [<$t>::MIN, <$t>::MAX, 0, 1] {
                let converted = BigInteger::from(value);
                assert_eq!(converted.to_string(), value.to_string());
                assert_eq!(<$t>::try_from(&converted).unwrap(), value);
                assert_eq!(converted, value);
            }
            assert_eq!(kind_name(<$t>::try_from(BigInteger::from(<$t>::MAX) + 1)), "OverflowException");
            assert_eq!(kind_name(<$t>::try_from(BigInteger::from(<$t>::MIN) - 1)), "OverflowException");
            assert_eq!(kind_name(<$t>::try_from(BigInteger::ONE << 500)), "OverflowException");
            assert_eq!(kind_name(<$t>::try_from(-(BigInteger::ONE << 500))), "OverflowException");
        )*};
    }
    check!(i8 u8 i16 u16 i32 u32 i64 u64 i128 u128 isize usize);
}

#[test]
fn float_conversions() {
    for (value, expected) in [(0.0, "0"), (-0.9, "0"), (-1.5, "-1"), (1e20, "100000000000000000000")] {
        assert_eq!(BigInteger::try_from(value).unwrap().to_string(), expected);
    }
    for value in [1e300, -f64::MAX, 2f64.powi(64), 2f64.powi(63), 123_456_789.0] {
        assert_eq!(f64::from(BigInteger::try_from(value).unwrap()), value);
    }
    assert_eq!(f32::from(BigInteger::try_from(f32::MAX).unwrap()), f32::MAX);
    for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert_eq!(kind_name(BigInteger::try_from(value)), "OverflowException");
    }

    // Ties round to even, and one bit far below breaks them.
    let tie = (BigInteger::ONE << 200) + (BigInteger::ONE << 147);
    let next = f64::from_bits(2f64.powi(200).to_bits() + 1);
    assert_eq!(f64::from(&tie), 2f64.powi(200));
    assert_eq!(f64::from(&tie + 1), next);
    assert_eq!(f64::from(-(tie + 1)), -next);
    // The largest finite value and what rounds beyond it.
    let limit = BigInteger::ONE << 1024;
    assert_eq!(f64::from(&limit - (BigInteger::ONE << 971)), f64::MAX);
    assert_eq!(f64::from(&limit - 1), f64::INFINITY);
    assert_eq!(f64::from(-limit), f64::NEG_INFINITY);
    assert_eq!(f32::from((BigInteger::ONE << 128) - 1), f32::INFINITY);
    assert_eq!(f32::from(BigInteger::ONE << 1000), f32::INFINITY);
}

#[test]
fn byte_arrays() {
    // The examples of .NET's documentation.
    let value = BigInteger::new(33022);
    assert_eq!(value.to_byte_array(), [0xFE, 0x80, 0x00]);
    assert_eq!(value.to_byte_array_with(false, true).unwrap(), [0x00, 0x80, 0xFE]);
    assert_eq!(value.to_byte_array_with(true, false).unwrap(), [0xFE, 0x80]);
    assert_eq!(value.to_byte_array_with(true, true).unwrap(), [0x80, 0xFE]);
    assert_eq!(BigInteger::ZERO.to_byte_array(), [0]);
    assert_eq!(BigInteger::ZERO.get_byte_count(true).unwrap(), 1);
    assert_eq!(BigInteger::from_byte_array(&[]), 0);
    assert_eq!(kind_name(BigInteger::MINUS_ONE.to_byte_array_with(true, false)), "OverflowException");

    for value in boundary_values() {
        for (unsigned, big_endian) in [(false, false), (false, true), (true, false), (true, true)] {
            if unsigned && value.is_negative() {
                continue;
            }
            let bytes = value.to_byte_array_with(unsigned, big_endian).unwrap();
            assert_eq!(BigInteger::from_byte_array_with(&bytes, unsigned, big_endian), value);
            let mut buffer = [0xAA; 64];
            let written = value.try_write_bytes(&mut buffer, unsigned, big_endian).unwrap();
            assert_eq!(written, Some(bytes.len()));
            assert_eq!(buffer[..bytes.len()], bytes);
            assert_eq!(buffer[bytes.len()], 0xAA);
            let short = &mut buffer[..bytes.len() - 1];
            assert_eq!(value.try_write_bytes(short, unsigned, big_endian).unwrap(), None);
        }
    }
}

#[test]
fn text_with_a_culture() {
    let mut info = NumberFormatInfo::new();
    info.set_negative_sign("−");
    info.set_number_group_separator(".");
    info.set_number_decimal_separator(",").unwrap();
    let value = big("-12345678901234567890123");
    let text = value.to_string_format_provider("N1", Some(&info)).unwrap();
    assert_eq!(text, "−12.345.678.901.234.567.890.123,0");
    assert_eq!(BigInteger::parse_styles_provider(&text, NumberStyles::NUMBER, Some(&info)).unwrap(), value);
    let plain = value.to_string_format_provider("D", Some(&info)).unwrap();
    assert_eq!(plain, "−12345678901234567890123");
    assert_eq!(BigInteger::parse_provider(&plain, Some(&info)).unwrap(), value);
}

#[test]
fn parse_failures() {
    for text in ["", " ", "-", "+", "1-", "--1", "12a", "1 2", "0x10", "1.0", "1e3", "é", "1é"] {
        let error = BigInteger::parse(text).unwrap_err();
        assert!(error.is(&ExceptionKind::FormatException), "{text}");
        assert_eq!(error.message(), "The value could not be parsed.");
        assert_eq!(BigInteger::try_parse(text), None);
    }
    for text in ["", " ", "0x1", "G", "1 2", "-1", "é"] {
        assert_eq!(BigInteger::try_parse_styles(text, NumberStyles::HEX_NUMBER).unwrap(), None, "{text}");
    }
    assert_eq!(BigInteger::try_parse_styles("12", NumberStyles::BINARY_NUMBER).unwrap(), None);
    let invalid = NumberStyles::HEX_NUMBER | NumberStyles::ALLOW_THOUSANDS;
    assert_eq!(kind_name(BigInteger::try_parse_styles("1", invalid)), "ArgumentException");
    // A short text can't ask for gigabytes of zeros.
    for exponent in ["1000001", "700000000", "99999999999999999999"] {
        let text = format!("1e{exponent}");
        assert_eq!(kind_name(BigInteger::parse_styles(&text, NumberStyles::FLOAT)), "OverflowException");
    }
    let zeros = format!(" 12{}.0", "0".repeat(1_500));
    for text in ["1.2e1501", &zeros] {
        let value = BigInteger::parse_styles(text, NumberStyles::FLOAT).unwrap();
        assert_eq!(value, BigInteger::new(10).pow(1500).unwrap() * 12);
    }
    assert_eq!(BigInteger::parse_styles("0e99999999999", NumberStyles::FLOAT).unwrap(), 0);
}

#[test]
fn std_formatting() {
    let value = big("-123456789012345678901234567890");
    assert_eq!(format!("{value:>35}|{value:<35}|"), format!("{0:>35}|{0:<35}|", "-123456789012345678901234567890"));
    assert_eq!(format!("{:+}", value.abs()), "+123456789012345678901234567890");
    assert_eq!(format!("{value:035}"), "-0000123456789012345678901234567890");
    assert_eq!(format!("{:05} {:+} {:?}", BigInteger::new(-42), BigInteger::new(7), BigInteger::ZERO), "-0042 +7 0");
    assert_eq!(
        string_format!("{0:N0}|{0,40}", value).unwrap(),
        "-123,456,789,012,345,678,901,234,567,890|         -123456789012345678901234567890"
    );
}

/// Long operands through every layer, against identities that don't share
/// the code under test.
#[test]
fn thousands_of_digits() {
    let mut rng = Rng::new(7);
    for n in [33, 65, 300, 1100] {
        let a = BigInteger::from_limbs(false, rng.limbs(n));
        let b = BigInteger::from_limbs(true, rng.limbs(n / 2));
        assert_eq!((&a + &b) * (&a - &b), &a * &a - &b * &b);
        let (quotient, rest) = a.div_rem(&b).unwrap();
        assert_eq!(quotient * &b + rest, a);
        assert_eq!(big(&a.to_string()), a);
        assert_eq!(BigInteger::parse_styles(&b.to_string_format("X").unwrap(), NumberStyles::HEX_NUMBER).unwrap(), b);
        assert_eq!(
            BigInteger::parse_styles(&b.to_string_format("B").unwrap(), NumberStyles::BINARY_NUMBER).unwrap(),
            b
        );
    }
}

#[test]
fn decimals() -> Result<()> {
    use rustnet_system::{Decimal, decimal};
    assert_eq!(BigInteger::from(decimal!(-12.9)), -12);
    assert_eq!(BigInteger::from(Decimal::MAX_VALUE), BigInteger::parse("79228162514264337593543950335")?);
    assert_eq!(Decimal::try_from(BigInteger::from(Decimal::MIN_VALUE))?, Decimal::MIN_VALUE);
    for too_large in [BigInteger::from(Decimal::MAX_VALUE) + 1, -BigInteger::new(10).pow(60)?] {
        assert!(Decimal::try_from(too_large).unwrap_err().is(&ExceptionKind::OverflowException));
    }
    Ok(())
}
