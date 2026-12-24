//! The value types in JSON, next to a `String` with the same text and an
//! `f64`: what serde_json itself costs.
//!
//! Run with `cargo bench -p rustnet --bench system_json`.

use criterion::{Criterion, criterion_group, criterion_main};
use rustnet::system::{DateOnly, DateTime, DateTimeOffset, Decimal, Guid, TimeSpan};
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::hint::black_box;

fn value<T: Serialize + DeserializeOwned>(c: &mut Criterion, name: &str, json: &str) {
    let value: T = serde_json::from_str(json).unwrap();
    let mut buffer = Vec::with_capacity(64);
    let mut g = c.benchmark_group("system_json");
    g.bench_function(format!("write/{name}"), |b| {
        b.iter(|| {
            buffer.clear();
            serde_json::to_writer(&mut buffer, black_box(&value)).unwrap();
            black_box(buffer.len())
        })
    });
    g.bench_function(format!("read/{name}"), |b| b.iter(|| serde_json::from_str::<T>(black_box(json)).unwrap()));
}

fn values(c: &mut Criterion) {
    value::<String>(c, "string_baseline", r#""2026-12-24T10:32:09.042+05:45""#);
    value::<DateTimeOffset>(c, "date_time_offset", r#""2026-12-24T10:32:09.042+05:45""#);
    value::<DateTime>(c, "date_time", r#""2026-12-24T10:32:09.042Z""#);
    value::<DateOnly>(c, "date_only", r#""2026-12-24""#);
    value::<TimeSpan>(c, "time_span", r#""1.02:03:04.5000000""#);
    value::<Guid>(c, "guid", r#""0f8fad5b-d9cb-469f-a165-70867728950e""#);
    value::<f64>(c, "f64_baseline", "1234.56");
    value::<Decimal>(c, "decimal", "1234.56");
}

criterion_group!(benches, values);
criterion_main!(benches);
