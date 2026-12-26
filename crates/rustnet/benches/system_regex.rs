//! `System.Text.RegularExpressions`, with the `regex` crate as a reference.
//! That one never backtracks, so it has no backreferences or lookarounds.
//!
//! Run with `cargo bench -p rustnet --bench system_regex`.

use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use rustnet::system::text::regular_expressions::{Regex, RegexOptions};
use std::fmt::Write;
use std::hint::black_box;

const DATE: &str = r"(?<year>\d{4})-(?<month>\d\d)-(?<day>\d\d)";
const EMAIL: &str = r"^[\w.+-]+@[\w-]+\.[\w.-]+$";

/// A web server's log, about 100 KB.
fn log() -> String {
    let mut text = String::new();
    for n in 0..1000 {
        let level = ["info", "warn", "error", "debug"][n % 4];
        let day = n % 28 + 1;
        writeln!(text, "2025-03-{day:02} 10:15:{:02} {level}: GET /items/{n}?page=2 took {}ms", n % 60, n * 7 % 900)
            .unwrap();
    }
    text
}

fn single(c: &mut Criterion) {
    let mut g = c.benchmark_group("regex single");
    for (name, pattern, text) in [
        ("email", EMAIL, "ada.lovelace@example.com"),
        ("email, no match", EMAIL, "ada.lovelace.example.com"),
        ("date in text", DATE, "Released on 2025-11-11, a Tuesday"),
    ] {
        let ours = Regex::new(pattern).unwrap();
        let reference = regex::Regex::new(pattern).unwrap();
        g.bench_function(format!("is_match {name}"), |b| b.iter(|| ours.is_match(black_box(text)).unwrap()));
        g.bench_function(format!("regex crate {name}"), |b| b.iter(|| reference.is_match(black_box(text))));
    }
    let date = Regex::new(DATE).unwrap();
    let reference = regex::Regex::new(DATE).unwrap();
    let text = "Released on 2025-11-11, a Tuesday";
    g.bench_function("match_ + groups[name]", |b| {
        b.iter(|| date.match_(black_box(text)).unwrap().groups()["month"].value().len())
    });
    g.bench_function("regex crate captures[name]", |b| {
        b.iter(|| reference.captures(black_box(text)).unwrap()["month"].len())
    });
    g.bench_function("static is_match (cached)", |b| {
        b.iter(|| Regex::is_match_pattern(black_box(text), black_box(DATE)).unwrap())
    });
    g.bench_function("Regex::new", |b| b.iter(|| Regex::new(black_box(DATE)).unwrap()));
    g.bench_function("regex crate new", |b| b.iter(|| regex::Regex::new(black_box(DATE)).unwrap()));
    g.finish();
}

fn scan(c: &mut Criterion) {
    let text = log();
    let mut g = c.benchmark_group("regex scan");
    g.throughput(Throughput::Bytes(text.len() as u64));
    for (name, pattern, options) in [
        ("literal", "error", RegexOptions::NONE),
        ("literal, ignoring case", "(?i)error", RegexOptions::NONE),
        ("alternation", "error|warn|fatal", RegexOptions::NONE),
        ("words", r"\w+", RegexOptions::NONE),
        ("date groups", DATE, RegexOptions::NONE),
        ("lines", r"(?m)^(.*) error: (.*)$", RegexOptions::NONE),
        ("suffix", r"\d+ms", RegexOptions::NONE),
        ("no match", r"\w+@\w+", RegexOptions::NONE),
    ] {
        let ours = Regex::with_options(pattern, options).unwrap();
        let reference = regex::Regex::new(pattern).unwrap();
        assert_eq!(ours.count(&text).unwrap(), reference.find_iter(&text).count(), "{name}");
        g.bench_function(format!("count {name}"), |b| b.iter(|| ours.count(black_box(&text)).unwrap()));
        g.bench_function(format!("regex crate {name}"), |b| b.iter(|| reference.find_iter(black_box(&text)).count()));
    }
    let lookaround = Regex::new(r"(?<=GET )\S+(?=\?)").unwrap();
    g.bench_function("count lookaround", |b| b.iter(|| lookaround.count(black_box(&text)).unwrap()));
    let backwards = Regex::with_options(r"\d+ms", RegexOptions::RIGHT_TO_LEFT).unwrap();
    g.bench_function("count RightToLeft", |b| b.iter(|| backwards.count(black_box(&text)).unwrap()));

    let date = Regex::new(DATE).unwrap();
    let reference = regex::Regex::new(DATE).unwrap();
    g.bench_function("matches", |b| b.iter(|| date.matches(black_box(&text)).unwrap().count()));
    g.bench_function("replace", |b| b.iter(|| date.replace(black_box(&text), "$3/$2/$1").unwrap().len()));
    g.bench_function("regex crate replace_all", |b| {
        b.iter(|| reference.replace_all(black_box(&text), "$3/$2/$1").len())
    });
    let space = Regex::new(r"\s+").unwrap();
    g.bench_function("split", |b| b.iter(|| space.split(black_box(&text)).unwrap().len()));
    g.finish();
}

criterion_group!(benches, single, scan);
criterion_main!(benches);
