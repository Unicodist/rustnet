use super::*;
use crate::globalization::{NumberFormatInfo, NumberStyles};
use crate::{Convert, IConvertible, IFormattable, INumberBase, IParsable, Math, decimal};
use std::collections::HashSet;

fn text(result: Result<Decimal>) -> String {
    match result {
        Ok(value) => value.to_string(),
        Err(e) if e.is(&ExceptionKind::OverflowException) => "overflow".to_owned(),
        Err(e) => panic!("{e}"),
    }
}

/// The sign, digits and scale, which `==` doesn't tell apart.
fn raw(value: Decimal) -> (bool, String) {
    (value.is_negative(), value.abs().to_string())
}

/// The scale and rounding of every operator, on operands of all sizes.
#[test]
fn matches_dotnet() {
    let mut checked = 0;
    for line in include_str!("dotnet.txt").lines().filter(|line| !line.starts_with('#')) {
        let [a, op, b, _, expected] = line.split(' ').collect::<Vec<_>>()[..] else { panic!("{line}") };
        let (x, y) = (Decimal::parse(a).unwrap(), Decimal::parse(b).unwrap());
        assert_eq!((x.to_string(), y.to_string()), (a.to_owned(), b.to_owned()));
        let result = match op {
            "+" => x.add(y),
            "-" => x.subtract(y),
            "*" => x.multiply(y),
            "/" => x.divide(y),
            "%" => x.remainder(y),
            "r" => x.round_digits(u32::try_from(y).unwrap()),
            _ => Decimal::try_from(f64::from(x)),
        };
        assert_eq!(text(result), expected, "{line}");
        checked += 1;
    }
    assert!(checked > 500);
}

#[test]
fn layout() {
    assert_eq!(size_of::<Decimal>(), 16);
    assert_eq!(decimal!(-1.50).get_bits(), [150, 0, 0, 0x8002_0000u32 as i32]);
    assert_eq!(Decimal::MAX_VALUE.get_bits(), [-1, -1, -1, 0]);
    for value in [decimal!(-1.50), Decimal::MIN_VALUE, decimal!(0.0000000000000000000000000001)] {
        assert_eq!(raw(Decimal::from_bits(value.get_bits()).unwrap()), raw(value));
        assert_eq!(raw(Decimal::from_le_bytes(value.to_le_bytes()).unwrap()), raw(value));
    }
    assert_eq!(Decimal::from_parts(1, 2, 3, true, 4).unwrap().to_string(), "-5534023222971858.9441");
    let e = Decimal::from_parts(1, 0, 0, false, 29).unwrap_err();
    assert!(e.is(&ExceptionKind::ArgumentOutOfRangeException));
    for flags in [1, 29 << 16, 0x0100_0000] {
        assert!(Decimal::from_bits([0, 0, 0, flags]).unwrap_err().is(&ExceptionKind::ArgumentException));
    }
}

#[test]
fn literals() {
    const PRICE: Decimal = decimal!(19.99);
    assert_eq!(PRICE.to_string(), "19.99");
    assert_eq!(decimal!(-0.50).to_string(), "-0.50");
    assert_eq!(decimal!(1_000).to_string(), "1000");
    assert_eq!(decimal!(100e-2).to_string(), "1.00");
    assert_eq!(decimal!(1.2345e2).to_string(), "123.45");
    assert_eq!(decimal!(79228162514264337593543950335), Decimal::MAX_VALUE);
    // What fits is what parsing keeps, too.
    for s in [
        "0",
        "0.00",
        "5",
        "00012.3400",
        "3.14159265358979323846264338327950288",
        "0.00000000000000000000000000005",
        "0.00000000000000000000000000015",
        "0.000000000000000000000000000050001",
        "7922816251426433759354395033.55",
        "7922816251426433759354395033.45",
        "79228162514264337593543950335.4999",
        "5e-29",
        "6e-29",
        "6e-30",
        "123456e-30",
        "1.5e+3",
        "792281625142643375935439503.35e2",
        "1e28",
        "0e5",
        "12e-99",
    ] {
        for s in [s.to_owned(), format!("-{s}")] {
            let parsed = Decimal::parse_styles(&s, NumberStyles::FLOAT).unwrap();
            assert_eq!(raw(Decimal::__from_literal(&s)), raw(parsed), "{s}");
        }
    }
    for s in [
        "",
        "-",
        ".",
        "1x",
        "0x10",
        "1.2.3",
        "79228162514264337593543950336",
        "79228162514264337593543950335.5",
        "1e29",
    ] {
        assert!(std::panic::catch_unwind(|| Decimal::__from_literal(s)).is_err(), "{s}");
    }
}

#[test]
fn operators_mix_with_integers() {
    let mut value = decimal!(1.5) + 1;
    value += 2u8;
    value -= &decimal!(0.5);
    value *= 3i64;
    value /= 4usize;
    assert_eq!(value, 3);
    assert_eq!(10 - decimal!(0.5) * 2, decimal!(9));
    assert_eq!(7u64 % &decimal!(4), 3);
    #[allow(clippy::op_ref)]
    let doubled = &value + &value;
    assert_eq!(doubled, 6);
    assert_eq!(-value, -3);
    assert!(value > 2 && value < 4u32);
    assert_eq!(Decimal::from(i64::MIN).to_string(), "-9223372036854775808");
    assert_eq!(Decimal::from(u64::MAX).to_string(), "18446744073709551615");
    let prices = [decimal!(1.10), decimal!(2.20)];
    assert_eq!(prices.iter().sum::<Decimal>().to_string(), "3.30");
    assert_eq!(prices.into_iter().product::<Decimal>().to_string(), "2.4200");
}

#[test]
fn failures() {
    let one = Decimal::ONE;
    assert!(Decimal::MAX_VALUE.add(one).unwrap_err().is(&ExceptionKind::OverflowException));
    assert!(Decimal::MIN_VALUE.subtract(one).unwrap_err().is(&ExceptionKind::OverflowException));
    assert_eq!(
        Decimal::MAX_VALUE.multiply(one + one).unwrap_err().message(),
        "Value was either too large or too small for a Decimal."
    );
    assert!(Decimal::MAX_VALUE.divide(decimal!(0.1)).unwrap_err().is(&ExceptionKind::OverflowException));
    assert!(one.divide(decimal!(0.00)).unwrap_err().is(&ExceptionKind::DivideByZeroException));
    assert!(one.remainder(Decimal::ZERO).unwrap_err().is(&ExceptionKind::DivideByZeroException));
    for operation in [
        || Decimal::MAX_VALUE + 1,
        || Decimal::MIN_VALUE - 1,
        || Decimal::MAX_VALUE * 2,
        || Decimal::MAX_VALUE / decimal!(0.5),
        || Decimal::ONE / 0,
        || Decimal::ONE % 0,
    ] {
        assert!(std::panic::catch_unwind(operation).is_err());
    }
}

/// .NET 10 throws `OverflowException` for these, from a guard in its 128-bit
/// division; the results are well within range.
#[test]
fn remainder_where_dotnet_overflows() {
    let four = decimal!(4.0000000000000000000000000000);
    assert_eq!(decimal!(2305843009213693950) % four, 2);
    assert_eq!(decimal!(79228162514264337593543950325) % decimal!(0.050000000000000000000000000), 0);
}

#[test]
fn signs_of_zero() {
    let minus_zero = -Decimal::ZERO;
    assert!(minus_zero.is_negative());
    assert_eq!(minus_zero, Decimal::ZERO);
    assert_eq!(minus_zero.sign(), 0);
    assert_eq!((minus_zero.to_string(), format!("{minus_zero:+}")), ("0".into(), "+0".into()));
    for format in ["", "G", "G5", "F2", "N1", "0.0", "E1"] {
        assert!(!(-decimal!(0.00)).to_string_format(format).unwrap().contains("-0"), "{format}");
    }
    // The sign and scale .NET gives to zeros.
    let (one, one_0) = (decimal!(1), decimal!(1.0));
    assert_eq!(raw(one - one_0), (false, "0.0".into()));
    assert_eq!(raw(one_0 - one), (true, "0.0".into()));
    assert_eq!(raw(minus_zero + decimal!(0.00)), (false, "0.00".into()));
    assert_eq!(raw(decimal!(-2) * decimal!(0.00)), (true, "0.00".into()));
    assert_eq!(raw(decimal!(-4294967296) * decimal!(0.00)), (false, "0".into()));
    assert_eq!(raw(decimal!(-0.4).round()), (true, "0".into()));
}

#[test]
fn equality_and_hashing_ignore_the_scale() {
    let values = [decimal!(1.5), decimal!(1.50), decimal!(1.5000000000000000000000000000)];
    assert_eq!(values.iter().collect::<HashSet<_>>().len(), 1);
    assert_eq!([Decimal::ZERO, -decimal!(0.000)].iter().collect::<HashSet<_>>().len(), 1);
    let mut sorted =
        [decimal!(2), decimal!(-3.5), decimal!(1.99), Decimal::MIN_VALUE, decimal!(0.0), Decimal::MAX_VALUE];
    sorted.sort();
    assert_eq!(sorted.map(|x| x.sign()), [-1, -1, 0, 1, 1, 1]);
    assert_eq!(decimal!(-2).compare_to(decimal!(-2.1)), 1);
    assert!(Decimal::MAX_VALUE > decimal!(0.0000000000000000000000000001));
}

#[test]
fn rounding() {
    use MidpointRounding::*;
    let expected = [
        (ToEven, "2.4", "-2.4"),
        (AwayFromZero, "2.5", "-2.5"),
        (ToZero, "2.4", "-2.4"),
        (ToNegativeInfinity, "2.4", "-2.5"),
        (ToPositiveInfinity, "2.5", "-2.4"),
    ];
    for (mode, positive, negative) in expected {
        assert_eq!(Math::round_digits_mode(decimal!(2.45), 1, mode).to_string(), positive);
        assert_eq!(Math::round_digits_mode(decimal!(-2.45), 1, mode).to_string(), negative);
    }
    assert_eq!(Math::round_digits(decimal!(1.5), 3).to_string(), "1.5");
    assert_eq!(Math::round_digits(decimal!(1.5), 29), decimal!(1.5));
    assert!(decimal!(1.5).round_digits(29).unwrap_err().is(&ExceptionKind::ArgumentOutOfRangeException));
    assert_eq!(Math::round(decimal!(2.5)), 2);
    assert_eq!(Math::floor(decimal!(-2.1)), -3);
    assert_eq!(Math::ceiling(decimal!(-2.9)), -2);
    assert_eq!(Math::truncate(decimal!(-2.9)), -2);
    // More than 19 digits go at once, and those below a tie count.
    assert_eq!(decimal!(0.5000000000000000000000000001).round(), 1);
    assert_eq!(decimal!(0.5000000000000000000000000000).round(), 0);
}

#[test]
fn math_and_predicates() {
    assert_eq!(Math::abs(decimal!(-1.5)), decimal!(1.5));
    assert_eq!(Math::sign(decimal!(-1.5)), -1);
    assert_eq!(Math::max(decimal!(1.0), decimal!(1.00)).to_string(), "1.0");
    assert_eq!(Math::min(decimal!(1.0), decimal!(1.00)).to_string(), "1.00");
    assert_eq!(Math::clamp(decimal!(5), decimal!(1), decimal!(5.00)).unwrap().to_string(), "5");
    let e = decimal!(1).clamp(decimal!(3.0), decimal!(2)).unwrap_err();
    assert_eq!(e.message(), "'3.0' cannot be greater than 2.");
    assert_eq!(decimal!(-2).max_magnitude(decimal!(1)), -2);
    assert_eq!(decimal!(-2).min_magnitude(decimal!(2)), -2);
    assert_eq!(decimal!(2).copy_sign(decimal!(-1)), -2);
    assert!(decimal!(2.00).is_even_integer() && decimal!(3.0).is_odd_integer() && !decimal!(3.5).is_integer());
    assert!(decimal!(1.5).is_canonical() && !decimal!(1.50).is_canonical());
    assert_eq!(decimal!(1.50).scale(), 2);
    assert_eq!(Decimal::to_oa_currency(decimal!(1.23455)).unwrap(), 12346);
    assert_eq!(Decimal::from_oa_currency(12300).to_string(), "1.23");
}

#[test]
fn conversions() {
    // Casts truncate, `Convert` rounds half to even.
    assert_eq!(i32::try_from(decimal!(-2.9)).unwrap(), -2);
    assert_eq!(Decimal::to_int32(decimal!(3.5)).unwrap(), 3);
    assert_eq!(Convert::to_int32(decimal!(3.5)).unwrap(), 4);
    assert_eq!(Convert::to_int32(decimal!(2.5)).unwrap(), 2);
    assert_eq!(u8::try_from(decimal!(-0.9)).unwrap(), 0);
    assert_eq!(u8::try_from(decimal!(256)).unwrap_err().message(), OVERFLOW_BYTE);
    assert_eq!(i128::from(Decimal::MIN_VALUE), -79_228_162_514_264_337_593_543_950_335);
    assert_eq!(Decimal::try_from(i128::from(Decimal::MIN_VALUE)).unwrap(), Decimal::MIN_VALUE);
    assert!(Decimal::try_from(1u128 << 96).is_err());

    assert_eq!(Decimal::try_from(0.1f64).unwrap().to_string(), "0.1");
    assert_eq!(Decimal::try_from(1.0f64 / 3.0).unwrap().to_string(), "0.333333333333333");
    assert_eq!(Decimal::try_from(1.0f32 / 3.0).unwrap().to_string(), "0.3333333");
    assert_eq!(Decimal::try_from(-1e28f64).unwrap().to_string(), "-10000000000000000000000000000");
    assert_eq!(Decimal::try_from(1e-29f64).unwrap(), 0);
    for value in [f64::NAN, f64::INFINITY, 1e29, -1e300] {
        assert!(Decimal::try_from(value).unwrap_err().is(&ExceptionKind::OverflowException));
    }
    assert_eq!(f64::from(decimal!(-19.99)), -19.99);
    assert_eq!(f32::from(decimal!(19.99)), 19.99);

    assert_eq!(Convert::to_decimal(" 1,234.50 ").unwrap().to_string(), "1234.50");
    assert_eq!(Convert::to_decimal(true).unwrap(), 1);
    assert_eq!(Convert::to_decimal(2.5f64).unwrap(), decimal!(2.5));
    assert_eq!(Convert::to_decimal('1').unwrap_err().message(), "Invalid cast from 'Char' to 'Decimal'.");
    assert!(Convert::to_boolean(decimal!(0.1)).unwrap() && !Convert::to_boolean(decimal!(0.0)).unwrap());
    assert_eq!(decimal!(1).get_type_code(), crate::TypeCode::Decimal);
}

const OVERFLOW_BYTE: &str = "Value was either too large or too small for an unsigned byte.";

#[test]
fn formatting() {
    let value = decimal!(-1234567.8950);
    for (format, expected) in [
        ("", "-1234567.8950"),
        ("G", "-1234567.8950"),
        ("G29", "-1234567.895"),
        ("G3", "-1.23E+06"),
        ("C", "(¤1,234,567.90)"),
        ("N2", "-1,234,567.90"),
        ("F1", "-1234567.9"),
        ("E2", "-1.23E+006"),
        ("P0", "-123,456,790 %"),
        ("0.00;[0.00]", "[1234567.90]"),
        ("#,##0,K", "-1,235K"),
    ] {
        assert_eq!(value.to_string_format(format).unwrap(), expected, "{format}");
    }
    for format in ["D", "X", "B", "Q2"] {
        assert!(value.to_string_format(format).unwrap_err().is(&ExceptionKind::FormatException));
    }
    assert_eq!(decimal!(0.0000000000000000000000000010).to_string(), "0.0000000000000000000000000010");
    let mut info = NumberFormatInfo::new();
    info.set_number_decimal_separator(",").unwrap().set_negative_sign("~");
    assert_eq!(value.to_string_format_provider("", Some(&info)).unwrap(), "~1234567,8950");
}

#[test]
fn display_honours_width_and_precision() {
    let value = decimal!(-2.345);
    assert_eq!(format!("{value:?} {value:.2} {value:.0} {value:.5}"), "-2.345 -2.35 -2 -2.34500");
    assert_eq!(format!("[{value:>9}] [{value:<9}] [{value:09.1}]"), "[   -2.345] [-2.345   ] [-000002.3]");
    assert_eq!(format!("{:+} {:.2} {:.1}", decimal!(7), decimal!(7), decimal!(-0.01)), "+7 7.00 0.0");
}

#[test]
fn parsing() {
    let parse = |s| Decimal::parse(s).map(raw);
    assert_eq!(parse("1.50").unwrap(), (false, "1.50".into()));
    assert_eq!(parse(" -1,234.5 ").unwrap(), (true, "1234.5".into()));
    assert_eq!(parse("5-").unwrap(), (true, "5".into()));
    assert_eq!(parse("-0.00").unwrap(), (true, "0.00".into()));
    assert_eq!(parse(".5").unwrap(), (false, "0.5".into()));
    assert_eq!(parse("5.").unwrap(), (false, "5".into()));
    assert_eq!("2.5".parse::<Decimal>().unwrap(), decimal!(2.5));
    for s in ["", " ", ".", "-", "1e3", "(1)", "1.2.3", "0x1", "¤1"] {
        assert!(Decimal::parse(s).unwrap_err().is(&ExceptionKind::FormatException), "{s:?}");
        assert!(Decimal::try_parse(s).is_none());
    }
    assert_eq!(
        Decimal::parse("79228162514264337593543950336").unwrap_err().message(),
        "Value was either too large or too small for a Decimal."
    );
    assert_eq!(Decimal::parse_styles("(¤1.5e3)", NumberStyles::ANY).unwrap(), -1500);
    for styles in [NumberStyles::HEX_NUMBER, NumberStyles::BINARY_NUMBER, NumberStyles::HEX_FLOAT] {
        assert!(Decimal::try_parse_styles("1", styles).unwrap_err().is(&ExceptionKind::ArgumentException));
    }
}
