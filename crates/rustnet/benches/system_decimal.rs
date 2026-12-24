//! Compares `Decimal` with the rust_decimal crate, on amounts of money and on
//! numbers that need all 96 bits.
//!
//! Run with `cargo bench -p rustnet --bench system_decimal`.

use criterion::{Criterion, criterion_group, criterion_main};
use rust_decimal::Decimal as RustDecimal;
use rustnet::system::Decimal;
use std::hint::black_box;

const MONEY: [(&str, &str); 4] = [("19.99", "3"), ("1234.50", "0.21"), ("-0.05", "100.00"), ("99999.95", "12.345")];
const WIDE: [(&str, &str); 4] = [
    ("7922816251426433759354395033.5", "1.0000000000000000000000000001"),
    ("3.1415926535897932384626433833", "-2.7182818284590452353602874714"),
    ("12345678901234567890.123456789", "0.98765432109876543210"),
    ("-1844674407370955161.6", "1844674407.3709551617"),
];

macro_rules! compare {
    ($c:ident, $name:literal, $input:expr, |$a:ident, $b:ident| $body:expr) => {
        let mut g = $c.benchmark_group($name);
        let ours = $input.map(|(a, b)| (a.parse::<Decimal>().unwrap(), b.parse::<Decimal>().unwrap()));
        let theirs = $input.map(|(a, b)| (a.parse::<RustDecimal>().unwrap(), b.parse::<RustDecimal>().unwrap()));
        g.bench_function("rustnet", |bencher| {
            bencher.iter(|| {
                for ($a, $b) in black_box(&ours) {
                    black_box($body);
                }
            })
        });
        g.bench_function("rust_decimal", |bencher| {
            bencher.iter(|| {
                for ($a, $b) in black_box(&theirs) {
                    black_box($body);
                }
            })
        });
        g.finish();
    };
}

fn arithmetic(c: &mut Criterion) {
    compare!(c, "decimal_add/money", MONEY, |a, b| a + b);
    compare!(c, "decimal_add/wide", WIDE, |a, b| a + b);
    compare!(c, "decimal_mul/money", MONEY, |a, b| a * b);
    compare!(c, "decimal_mul/wide", WIDE, |a, b| a * b);
    compare!(c, "decimal_div/money", MONEY, |a, b| a / b);
    compare!(c, "decimal_div/wide", WIDE, |a, b| a / b);
    compare!(c, "decimal_rem/money", MONEY, |a, b| a % b);
    compare!(c, "decimal_cmp/money", MONEY, |a, b| a < b);
}

fn text(c: &mut Criterion) {
    compare!(c, "decimal_to_string/money", MONEY, |a, _b| a.to_string());
    compare!(c, "decimal_to_string/wide", WIDE, |a, _b| a.to_string());

    let mut g = c.benchmark_group("decimal_parse/money");
    g.bench_function("rustnet", |b| b.iter(|| black_box(MONEY).map(|(a, _)| a.parse::<Decimal>().unwrap())));
    g.bench_function("rust_decimal", |b| b.iter(|| black_box(MONEY).map(|(a, _)| a.parse::<RustDecimal>().unwrap())));
}

criterion_group!(benches, arithmetic, text);
criterion_main!(benches);
