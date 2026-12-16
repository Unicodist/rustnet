use super::*;
use crate::globalization::{NumberFormatInfo, NumberStyles};

fn f<T: IFormattable>(v: T, fmt: &str) -> String {
    v.to_string_format(fmt).unwrap_or_else(|e| panic!("{fmt}: {e}"))
}

#[test]
fn integer_standard_formats() {
    assert_eq!(f(123456789, "N"), "123,456,789.00");
    assert_eq!(f(-1234, "N0"), "-1,234");
    assert_eq!(f(1234, "C"), "\u{a4}1,234.00");
    assert_eq!(f(-1234, "C"), "(\u{a4}1,234.00)");
    assert_eq!(f(1234, "D8"), "00001234");
    assert_eq!(f(-1234, "d8"), "-00001234");
    assert_eq!(f(255, "x"), "ff");
    assert_eq!(f(-1, "X"), "FFFFFFFF");
    assert_eq!(f(-1i8, "X"), "FF");
    assert_eq!(f(-1i64, "X"), "FFFFFFFFFFFFFFFF");
    assert_eq!(f(5u8, "B8"), "00000101");
    assert_eq!(f(12345, "E2"), "1.23E+004");
    assert_eq!(f(12345, "e"), "1.234500e+004");
    assert_eq!(f(12345, "G2"), "1.2E+04");
    assert_eq!(f(0, "P"), "0.00 %");
    assert_eq!(f(1, "P0"), "100 %");
    assert_eq!(f(-1, "P1"), "-100.0 %");
    assert_eq!(f(1000, "R"), "1000");
    assert_eq!(f(1000, "G"), "1000");
    assert_eq!(f(1000, ""), "1000");
    assert_eq!(f(i128::MIN, ""), "-170141183460469231731687303715884105728");
    assert_eq!(f(u128::MAX, "N0"), "340,282,366,920,938,463,463,374,607,431,768,211,455");
    assert_eq!(f(i64::MIN, "D"), "-9223372036854775808");
    assert_eq!(f(15, "F3"), "15.000");
    assert_eq!(f(12345, "E0"), "1E+004");
    assert_eq!(f(15, "G1"), "2E+01");
}

#[test]
fn integer_custom_formats() {
    assert_eq!(f(1234567, "#,##0"), "1,234,567");
    assert_eq!(f(1234567, "#,##0,,"), "1");
    assert_eq!(f(1234567, "0.###E+0"), "1.235E+6");
    assert_eq!(f(0, "#"), "");
    assert_eq!(f(0, "0"), "0");
    assert_eq!(f(-5, "#;minus #"), "minus 5");
    assert_eq!(f(0, "pos;neg;zero"), "zero");
    assert_eq!(f(123, "00000"), "00123");
    assert_eq!(f(15, "'#'0"), "#15");
    assert_eq!(f(1234, "0,0"), "1,234");
    assert_eq!(f(-42, "000;(000)"), "(042)");
    assert_eq!(f(-42, "000"), "-042");
    assert_eq!(f(5, "\\#0 \u{2603}"), "#5 \u{2603}");
    assert_eq!(f(3, "0%"), "300%");
    assert_eq!(f(3, "0\u{2030}"), "3000\u{2030}");
    assert_eq!(f(12, "Hello"), "Hello");
}

#[test]
fn float_standard_formats() {
    assert_eq!(f(1234.5678, ""), "1234.5678");
    assert_eq!(f(0.1 + 0.2, ""), "0.30000000000000004");
    assert_eq!(f(1e-5, ""), "1E-05");
    assert_eq!(f(0.0001, ""), "0.0001");
    assert_eq!(f(1e16, ""), "10000000000000000");
    assert_eq!(f(1e17, ""), "1E+17");
    assert_eq!(f(f64::MAX, "R"), "1.7976931348623157E+308");
    assert_eq!(f(f64::MIN_POSITIVE / 4.0, "R"), "5.562684646268003E-309");
    assert_eq!(f(-0.0, ""), "-0");
    assert_eq!(f(-0.0, "F2"), "-0.00");
    assert_eq!(f(f64::NAN, "Q"), "NaN");
    assert_eq!(f(f64::INFINITY, ""), "Infinity");
    assert_eq!(f(f64::NEG_INFINITY, ""), "-Infinity");
    assert_eq!(f(123.456, "E"), "1.234560E+002");
    assert_eq!(f(1.5, "P"), "150.00 %");
    assert_eq!(f(1234.5, "C"), "\u{a4}1,234.50");
    assert_eq!(f(-1234.5, "C"), "(\u{a4}1,234.50)");
    assert_eq!(f(1234.5678, "N2"), "1,234.57");
    // Standard formats round the exact binary value with ties to even.
    assert_eq!(f(0.125, "F2"), "0.12");
    assert_eq!(f(2.5, "F0"), "2");
    assert_eq!(f(3.5, "F0"), "4");
    assert_eq!(f(0.1, "F20"), "0.10000000000000000555");
    assert_eq!(f(1.0 / 3.0, ""), "0.3333333333333333");
    assert_eq!(f(1.0 / 3.0, "G5"), "0.33333");
    assert_eq!(f(123456.0, "G3"), "1.23E+05");
    assert_eq!(f(-0.0004, "F3"), "-0.000");
    assert_eq!(f(5e-324, "E3"), "4.941E-324");
    assert_eq!(f(1.0, "F1100").len(), 1102);
    // The exact expansion of the smallest subnormal ends at the 1074th decimal.
    let tiny = f(5e-324, "F1080");
    assert!(tiny.ends_with("5000000") && tiny[2..].find(|c| c != '0') == Some(323), "{tiny}");
    assert_eq!(f64::parse(&tiny).unwrap(), 5e-324);
}

#[test]
fn single_formats() {
    assert_eq!(f(0.1f32, ""), "0.1");
    assert_eq!(f(16_777_216f32, ""), "16777216");
    assert_eq!(f(1e10f32, ""), "1E+10");
    assert_eq!(f(f32::MAX, "R"), "3.4028235E+38");
    assert_eq!(f(1.1f32, "0.000000000"), "1.100000000");
}

#[test]
fn float_custom_formats() {
    assert_eq!(f(1234.5678, "#,##0.00"), "1,234.57");
    assert_eq!(f(1.5, "0.###"), "1.5");
    assert_eq!(f(0.1234, "00.00%"), "12.34%");
    assert_eq!(f(1_234_567.0, "#,#"), "1,234,567");
    assert_eq!(f(12345.678, "0.00E+00"), "1.23E+04");
    assert_eq!(f(0.000123, "0.0e0"), "1.2e-4");
    assert_eq!(f(0.4, "#"), "");
    assert_eq!(f(0.5, "#"), "1");
    // Custom formats round 15 significant digits half away from zero.
    assert_eq!(f(0.125, "0.00"), "0.13");
    assert_eq!(f(-0.4, "0"), "-0");
    assert_eq!(f(-0.001, "+0.00;-0.00"), "+0.00");
    assert_eq!(f(-1.5, "0.0;(0.0);zero"), "(1.5)");
    assert_eq!(f(0.0, "0.0;(0.0);zero"), "zero");
}

#[test]
fn hex_floats() {
    assert_eq!(f(3.0, "X"), "0X1.8P+1");
    assert_eq!(f(3.0, "x"), "0x1.8p+1");
    assert_eq!(f(1.0, "X"), "0X1P+0");
    assert_eq!(f(0.0, "X"), "0X0P+0");
    assert_eq!(f(-0.0, "X2"), "-0X0.00P+0");
    assert_eq!(f(0.1, "X"), "0X1.999999999999AP-4");
    assert_eq!(f(0.1, "X3"), "0X1.99AP-4");
    assert_eq!(f(1.5, "X0"), "0X2P+0");
    assert_eq!(f(5e-324, "X"), "0X1P-1074");
    assert_eq!(f(1.0f32, "X4"), "0X1.0000P+0");
    for v in [0.1, 3.0, -2.75e-300, 5e-324, f64::MAX] {
        let s = f(v, "X");
        assert_eq!(f64::parse_styles(&s, NumberStyles::HEX_FLOAT).unwrap(), v, "{s}");
    }
}

#[test]
fn bad_formats() {
    for fmt in ["Q", "K2", "X1000000000"] {
        assert_eq!(1.5.to_string_format(fmt).unwrap_err().kind(), &crate::ExceptionKind::FormatException, "{fmt}");
    }
    assert!(5.to_string_format("Z").is_err());
    assert!(5.to_string_format("D1000000000").is_err());
}

#[test]
fn custom_number_format_info() {
    let mut nfi = NumberFormatInfo::new();
    nfi.set_number_decimal_separator(",").unwrap();
    nfi.set_number_group_separator("\u{a0}");
    nfi.set_number_group_sizes(&[3, 2]).unwrap();
    nfi.set_negative_sign("\u{2212}");
    nfi.set_currency_symbol("\u{20ac}");
    nfi.set_currency_positive_pattern(3).unwrap();
    nfi.set_currency_negative_pattern(8).unwrap();
    assert_eq!(12345678.9.to_string_format_provider("N1", Some(&nfi)).unwrap(), "1\u{a0}23\u{a0}45\u{a0}678,9");
    assert_eq!((-5).to_string_format_provider("C0", Some(&nfi)).unwrap(), "\u{2212}5 \u{20ac}");
    assert_eq!(5.to_string_format_provider("C0", Some(&nfi)).unwrap(), "5 \u{20ac}");
    // Parsing accepts a typed space for a no-break space, and a hyphen for U+2212.
    assert_eq!(f64::parse_styles_provider("-1 234,5", NumberStyles::NUMBER, Some(&nfi)).unwrap(), -1234.5);
    assert_eq!(i32::parse_provider("\u{2212}7", Some(&nfi)).unwrap(), -7);
}

#[test]
fn integer_parsing() {
    assert_eq!(i32::parse(" 42 ").unwrap(), 42);
    assert_eq!(i32::parse("+42").unwrap(), 42);
    assert_eq!(i32::parse("-2147483648").unwrap(), i32::MIN);
    assert_eq!(i32::parse("0000000000000000000042").unwrap(), 42);
    let e = i32::parse("2147483648").unwrap_err();
    assert_eq!(e.kind(), &crate::ExceptionKind::OverflowException);
    assert_eq!(e.message(), "Value was either too large or too small for an Int32.");
    assert_eq!(i32::parse("").unwrap_err().message(), "The input string '' was not in a correct format.");
    assert!(i32::parse("1 2").is_err());
    assert!(i32::parse("- 1").is_err());
    assert_eq!(i32::parse("12\0\0").unwrap(), 12);
    assert_eq!(i32::parse_styles("1,000", NumberStyles::ALLOW_THOUSANDS).unwrap(), 1000);
    assert_eq!(i32::parse_styles("1e3", NumberStyles::ALLOW_EXPONENT).unwrap(), 1000);
    assert_eq!(i32::parse_styles("1.0", NumberStyles::NUMBER).unwrap(), 1);
    assert_eq!(
        i32::parse_styles("1.5", NumberStyles::NUMBER).unwrap_err().kind(),
        &crate::ExceptionKind::OverflowException
    );
    assert_eq!(i32::parse_styles("5-", NumberStyles::NUMBER).unwrap(), -5);
    assert_eq!(i32::parse_styles("(5)", NumberStyles::ALLOW_PARENTHESES).unwrap(), -5);
    assert!(i32::parse_styles("$12", NumberStyles::CURRENCY).is_err());
    assert_eq!(i32::parse_styles("\u{a4}12", NumberStyles::CURRENCY).unwrap(), 12);
    assert_eq!(u32::parse("-0").unwrap(), 0);
    assert_eq!(u8::parse("-1").unwrap_err().message(), "Value was either too large or too small for an unsigned byte.");
    assert_eq!(i32::parse_styles("FFFFFFFF", NumberStyles::HEX_NUMBER).unwrap(), -1);
    assert_eq!(u64::parse_styles(" 00ffFF ", NumberStyles::HEX_NUMBER).unwrap(), 0xFFFF);
    assert!(
        i32::parse_styles("1FFFFFFFF", NumberStyles::HEX_NUMBER)
            .unwrap_err()
            .is(&crate::ExceptionKind::OverflowException)
    );
    assert!(
        i32::parse_styles("0x10", NumberStyles::HEX_NUMBER).unwrap_err().is(&crate::ExceptionKind::FormatException)
    );
    assert_eq!(i32::parse_styles("101", NumberStyles::BINARY_NUMBER).unwrap(), 5);
    assert_eq!(i8::parse_styles("10000000", NumberStyles::BINARY_NUMBER).unwrap(), -128);
    assert!(
        i32::parse_styles("1", NumberStyles::HEX_NUMBER | NumberStyles::ALLOW_LEADING_SIGN)
            .unwrap_err()
            .is(&crate::ExceptionKind::ArgumentException)
    );
    assert_eq!(i128::parse("-170141183460469231731687303715884105728").unwrap(), i128::MIN);
    assert!(u128::parse("340282366920938463463374607431768211456").is_err());
    assert_eq!(u128::parse("340282366920938463463374607431768211455").unwrap(), u128::MAX);
    assert_eq!(i32::try_parse("x"), None);
    assert_eq!(i32::try_parse_styles("7", NumberStyles::INTEGER).unwrap(), Some(7));
    assert!(i32::try_parse_styles("7", NumberStyles::from_bits(0x8000)).is_err());
    // Format errors win over overflow.
    assert!(
        i32::parse("99999999999999999999999999999999999999999999x")
            .unwrap_err()
            .is(&crate::ExceptionKind::FormatException)
    );
}

#[test]
fn integer_round_trip_every_format() {
    for v in [0i64, 1, -1, 7, 42, -999, 1_000_000, i64::MAX, i64::MIN, 123_456_789_012] {
        for fmt in ["", "G", "D", "N0", "R"] {
            let s = f(v, fmt);
            assert_eq!(i64::parse_styles(&s, NumberStyles::NUMBER).unwrap(), v, "{fmt}: {s}");
        }
        let hex = f(v, "X");
        assert_eq!(i64::parse_styles(&hex, NumberStyles::HEX_NUMBER).unwrap(), v);
        let bin = f(v, "B");
        assert_eq!(i64::parse_styles(&bin, NumberStyles::BINARY_NUMBER).unwrap(), v);
    }
}

#[test]
fn float_parsing() {
    assert_eq!(f64::parse("1.5").unwrap(), 1.5);
    assert_eq!(f64::parse("1e400").unwrap(), f64::INFINITY);
    assert_eq!(f64::parse("-1e400").unwrap(), f64::NEG_INFINITY);
    assert_eq!(f64::parse("1e-400").unwrap(), 0.0);
    assert_eq!(f64::parse("Infinity").unwrap(), f64::INFINITY);
    assert_eq!(f64::parse(" -infinity ").unwrap(), f64::NEG_INFINITY);
    assert_eq!(f64::parse("+Infinity").unwrap(), f64::INFINITY);
    assert!(f64::parse("nan").unwrap().is_nan());
    assert!(f64::parse("-NaN").unwrap().is_nan());
    assert_eq!(f64::parse("1,000.5").unwrap(), 1000.5);
    assert_eq!(f64::parse(".5").unwrap(), 0.5);
    assert_eq!(f64::parse("5.").unwrap(), 5.0);
    assert!(f64::parse("-0").unwrap().is_sign_negative());
    assert!(f64::parse("1 2").is_err());
    assert!(f64::parse("Infinityx").is_err());
    assert!(f64::parse("e5").is_err());
    assert_eq!(f64::parse("1e").unwrap_err().message(), "The input string '1e' was not in a correct format.");
    assert_eq!(f64::parse("0.1").unwrap(), 0.1);
    assert_eq!(f64::parse("2.2250738585072011e-308").unwrap(), 2.225_073_858_507_201e-308);
    assert_eq!(f32::parse("3.4028235E+38").unwrap(), f32::MAX);
    assert_eq!(f32::parse("1e39").unwrap(), f32::INFINITY);
    let long = format!("0.{}1", "0".repeat(1000));
    assert_eq!(f64::parse(&long).unwrap(), 1e-1001_f64.max(0.0));
    assert_eq!(f64::parse_styles("0x1p-1074", NumberStyles::HEX_FLOAT).unwrap(), 5e-324);
    assert_eq!(f64::parse_styles("0x1.fffffffffffffp1023", NumberStyles::HEX_FLOAT).unwrap(), f64::MAX);
    assert_eq!(f64::parse_styles("0x1p1024", NumberStyles::HEX_FLOAT).unwrap(), f64::INFINITY);
    assert_eq!(f64::parse_styles("-0x.8p0", NumberStyles::HEX_FLOAT).unwrap(), -0.5);
    assert!(f64::parse_styles("0x1", NumberStyles::HEX_FLOAT).is_err());
    assert!(
        f64::parse_styles("1", NumberStyles::BINARY_NUMBER).unwrap_err().is(&crate::ExceptionKind::ArgumentException)
    );
    assert!(f64::parse_styles("1", NumberStyles::HEX_NUMBER).unwrap_err().is(&crate::ExceptionKind::ArgumentException));
}

/// A tiny deterministic generator for property tests.
fn xorshift(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state
}

#[test]
fn float_round_trip_and_digits_match_std() {
    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    for _ in 0..20_000 {
        let v = f64::from_bits(xorshift(&mut state));
        if !v.is_finite() {
            continue;
        }
        let r = f(v, "R");
        assert_eq!(f64::parse(&r).unwrap().to_bits(), v.to_bits(), "{r}");
        // E16 digits are the correctly rounded 17 significant digits.
        let e = f(v, "E16");
        let std = format!("{:.16e}", v.abs());
        assert_eq!(&e[usize::from(v.is_sign_negative())..][..18], &std[..18], "{v:e}");
        let s = v as f32;
        if s.is_finite() {
            assert_eq!(f32::parse(&f(s, "R")).unwrap().to_bits(), s.to_bits());
        }
    }
}

/// The std fast path must give exactly the answer of the full .NET port.
#[test]
fn std_fast_path_matches_full_parser() {
    const ALPHABET: &[u8] = b"0123456789+-.eE 0,x";
    let styles_list = [
        NumberStyles::INTEGER,
        NumberStyles::NONE,
        NumberStyles::NUMBER,
        NumberStyles::FLOAT,
        NumberStyles::FLOAT | NumberStyles::ALLOW_THOUSANDS,
        NumberStyles::ALLOW_EXPONENT,
        NumberStyles::ALLOW_DECIMAL_POINT,
        NumberStyles::ANY,
    ];
    let mut custom = NumberFormatInfo::new();
    custom.set_number_decimal_separator(",").unwrap();
    custom.set_number_group_separator(".");
    custom.set_negative_sign("\u{2212}");
    let infos = [NumberFormatInfo::invariant_info(), &custom];
    let mut state = 0x1234_5678_9ABC_DEF1u64;
    let mut text = String::new();
    for _ in 0..40_000 {
        text.clear();
        let len = (xorshift(&mut state) % 8) as usize;
        for _ in 0..len {
            text.push(ALPHABET[(xorshift(&mut state) % ALPHABET.len() as u64) as usize] as char);
        }
        for styles in styles_list {
            for info in infos {
                let full = parsing::try_parse_float_full::<f64>(&text, styles, info).map(f64::to_bits);
                let fast = parsing::try_parse_float::<f64>(&text, styles, info).map(f64::to_bits);
                assert_eq!(fast, full, "f64 {text:?} {styles}");
                let full = parsing::try_parse_integer(&text, styles, info, <i32 as IntegerParse>::INFO)
                    .ok()
                    .map(<i32 as IntegerParse>::from_parsed);
                let fast = parse_integer::<i32>(&text, styles, info).ok();
                assert_eq!(fast, full, "i32 {text:?} {styles}");
                let full = parsing::try_parse_integer(&text, styles, info, <u8 as IntegerParse>::INFO)
                    .ok()
                    .map(<u8 as IntegerParse>::from_parsed);
                let fast = parse_integer::<u8>(&text, styles, info).ok();
                assert_eq!(fast, full, "u8 {text:?} {styles}");
            }
        }
    }
}

#[test]
fn integer_extremes_format() {
    assert_eq!(f(u128::MAX, ""), "340282366920938463463374607431768211455");
    assert_eq!(f(i128::MIN, "D"), "-170141183460469231731687303715884105728");
    assert_eq!(f(10_000_000_000_000_000_000u128, "N0"), "10,000,000,000,000,000,000");
    assert_eq!(f(u64::MAX as u128 + 1, ""), "18446744073709551616");
    assert_eq!(f(0u128, "D3"), "000");
    assert_eq!(f(100_000_000_000_000_000_000_000_000u128, "R"), "100000000000000000000000000");
}
