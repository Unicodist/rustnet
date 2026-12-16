//! Compares rustnet's .NET number formatting, parsing and `Math` with the
//! closest std equivalent. `format_to` appends into a reused buffer, so the
//! rustnet and std columns measure the same work.
//!
//! Run with `cargo bench -p rustnet --bench system_numbers`.

use criterion::{Criterion, criterion_group, criterion_main};
use rustnet::prelude::*;
use rustnet::system::globalization::NumberStyles;
use std::fmt::Write;
use std::hint::black_box;

const INTS: [i64; 8] = [0, 7, -42, 1_234, -98_765, 4_294_967_296, i64::MIN, i64::MAX];
const FLOATS: [f64; 8] = [0.0, 1.5, -3.25, 0.1, 1234.5678, 6.02214076e23, -1.0e-300, std::f64::consts::PI];

fn format_int(c: &mut Criterion) {
    let mut g = c.benchmark_group("format_int");
    let mut buf = String::with_capacity(64);
    g.bench_function("rustnet D", |b| {
        b.iter(|| {
            for v in INTS {
                buf.clear();
                black_box(v).format_to(&mut buf, "", None).unwrap();
                black_box(&buf);
            }
        })
    });
    g.bench_function("std Display", |b| {
        b.iter(|| {
            for v in INTS {
                buf.clear();
                write!(buf, "{}", black_box(v)).unwrap();
                black_box(&buf);
            }
        })
    });
    g.bench_function("rustnet X8", |b| {
        b.iter(|| {
            for v in INTS {
                buf.clear();
                black_box(v).format_to(&mut buf, "X8", None).unwrap();
                black_box(&buf);
            }
        })
    });
    g.bench_function("std {:08X}", |b| {
        b.iter(|| {
            for v in INTS {
                buf.clear();
                write!(buf, "{:08X}", black_box(v)).unwrap();
                black_box(&buf);
            }
        })
    });
    g.bench_function("rustnet N0", |b| {
        b.iter(|| {
            for v in INTS {
                buf.clear();
                black_box(v).format_to(&mut buf, "N0", None).unwrap();
                black_box(&buf);
            }
        })
    });
    g.finish();
}

fn format_float(c: &mut Criterion) {
    let mut g = c.benchmark_group("format_float");
    let mut buf = String::with_capacity(64);
    g.bench_function("rustnet R (shortest)", |b| {
        b.iter(|| {
            for v in FLOATS {
                buf.clear();
                black_box(v).format_to(&mut buf, "R", None).unwrap();
                black_box(&buf);
            }
        })
    });
    g.bench_function("std Display (shortest)", |b| {
        b.iter(|| {
            for v in FLOATS {
                buf.clear();
                write!(buf, "{}", black_box(v)).unwrap();
                black_box(&buf);
            }
        })
    });
    g.bench_function("rustnet F2", |b| {
        b.iter(|| {
            for v in FLOATS {
                buf.clear();
                black_box(v).format_to(&mut buf, "F2", None).unwrap();
                black_box(&buf);
            }
        })
    });
    g.bench_function("std {:.2}", |b| {
        b.iter(|| {
            for v in FLOATS {
                buf.clear();
                write!(buf, "{:.2}", black_box(v)).unwrap();
                black_box(&buf);
            }
        })
    });
    g.bench_function("rustnet E6", |b| {
        b.iter(|| {
            for v in FLOATS {
                buf.clear();
                black_box(v).format_to(&mut buf, "E6", None).unwrap();
                black_box(&buf);
            }
        })
    });
    g.bench_function("std {:.6e}", |b| {
        b.iter(|| {
            for v in FLOATS {
                buf.clear();
                write!(buf, "{:.6e}", black_box(v)).unwrap();
                black_box(&buf);
            }
        })
    });
    g.bench_function("rustnet custom #,##0.00", |b| {
        b.iter(|| {
            for v in FLOATS {
                buf.clear();
                black_box(v).format_to(&mut buf, "#,##0.00", None).unwrap();
                black_box(&buf);
            }
        })
    });
    g.finish();
}

fn parse(c: &mut Criterion) {
    let ints: Vec<String> = INTS.iter().map(|v| v.to_string()).collect();
    let floats: Vec<String> = FLOATS.iter().map(|v| format!("{v:e}")).collect();
    let mut g = c.benchmark_group("parse");
    g.bench_function("rustnet i64::parse", |b| {
        b.iter(|| {
            for s in &ints {
                black_box(<i64 as IParsable>::parse(black_box(s)).unwrap());
            }
        })
    });
    g.bench_function("std str::parse::<i64>", |b| {
        b.iter(|| {
            for s in &ints {
                black_box(black_box(s).parse::<i64>().unwrap());
            }
        })
    });
    g.bench_function("rustnet i64 NumberStyles::ANY", |b| {
        b.iter(|| {
            for s in &ints {
                black_box(i64::parse_styles(black_box(s), NumberStyles::ANY).unwrap());
            }
        })
    });
    g.bench_function("rustnet f64::parse", |b| {
        b.iter(|| {
            for s in &floats {
                black_box(<f64 as IParsable>::parse(black_box(s)).unwrap());
            }
        })
    });
    g.bench_function("std str::parse::<f64>", |b| {
        b.iter(|| {
            for s in &floats {
                black_box(black_box(s).parse::<f64>().unwrap());
            }
        })
    });
    g.finish();
}

fn math_round(c: &mut Criterion) {
    let mut g = c.benchmark_group("math_round_digits");
    g.bench_function("rustnet Math::round_digits(x, 2)", |b| {
        b.iter(|| {
            for v in FLOATS {
                black_box(Math::round_digits(black_box(v), 2));
            }
        })
    });
    g.bench_function("naive (x * 100).round_ties_even() / 100", |b| {
        b.iter(|| {
            for v in FLOATS {
                black_box((black_box(v) * 100.0).round_ties_even() / 100.0);
            }
        })
    });
    g.finish();
}

criterion_group!(benches, format_int, format_float, parse, math_round);
criterion_main!(benches);
