//! Composite formatting (`String.Format`): the macro, a pre-parsed
//! `CompositeFormat` and `StringBuilder.AppendFormat`, against Rust's
//! `format!` producing the same text as the floor.
//!
//! Run with `cargo bench -p rustnet --bench system_format`.

use criterion::{Criterion, criterion_group, criterion_main};
use rustnet::system::text::StringBuilder;
use rustnet::system::{CompositeFormat, FormatArg, IFormattable, append_format, string, string_format};
use std::hint::black_box;

fn format(c: &mut Criterion) {
    let mut g = c.benchmark_group("format");
    let (name, count, ratio) = ("widgets", 42, 0.875);

    g.bench_function("format! (Rust)", |b| {
        b.iter(|| format!("{} x{:>5} = {:.1}%", black_box(name), black_box(count), black_box(ratio) * 100.0))
    });
    g.bench_function("string_format! plain items", |b| {
        b.iter(|| string_format!("{0} x{1,5} = {2}", black_box(name), black_box(count), black_box(ratio)).unwrap())
    });
    g.bench_function("string_format! with N/P formats", |b| {
        b.iter(|| {
            string_format!("{0} x{1,5:N0} = {2:P1}", black_box(name), black_box(count), black_box(ratio)).unwrap()
        })
    });
    let cf = CompositeFormat::parse("{0} x{1,5:N0} = {2:P1}").unwrap();
    g.bench_function("CompositeFormat pre-parsed", |b| {
        b.iter(|| {
            let args = [
                FormatArg::display(black_box(&name)),
                FormatArg::formattable(black_box(&count)),
                FormatArg::formattable(black_box(&ratio)),
            ];
            string::format_composite(None, &cf, &args).unwrap()
        })
    });
    let mut sb = StringBuilder::new();
    g.bench_function("append_format! into reused StringBuilder", |b| {
        b.iter(|| {
            sb.clear();
            append_format!(sb, "{0} x{1,5:N0} = {2:P1}", black_box(name), black_box(count), black_box(ratio)).unwrap();
        })
    });
    // The per-item floor: formatting the two numbers alone.
    g.bench_function("IFormattable N0 + P1 only", |b| {
        b.iter(|| {
            let mut s = String::new();
            black_box(count).format_to(&mut s, "N0", None).unwrap();
            black_box(ratio).format_to(&mut s, "P1", None).unwrap();
            s
        })
    });
    g.finish();
}

criterion_group!(benches, format);
criterion_main!(benches);
