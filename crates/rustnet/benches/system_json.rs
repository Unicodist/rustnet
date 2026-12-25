//! The value types in JSON, next to a `String` with the same text and an
//! `f64`: what serde_json itself costs. Then `JsonSerializer` next to
//! serde_json, with a list of orders, and the same as tokens and as a
//! `JsonDocument`.
//!
//! Run with `cargo bench -p rustnet --bench system_json`.

use criterion::{Criterion, criterion_group, criterion_main};
use rustnet::system::collections::generic::List;
use rustnet::system::text::json::{
    JsonDocument, JsonElement, JsonSerializer, JsonSerializerOptions, JsonTokenType, Utf8JsonReader, Utf8JsonWriter,
};
use rustnet::system::{DateOnly, DateTime, DateTimeOffset, Decimal, Guid, TimeSpan};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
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

#[derive(Serialize, Deserialize)]
struct Order {
    id: u64,
    customer_name: String,
    street_address: String,
    unit_count: i32,
    unit_price: f64,
    is_paid: bool,
    note: Option<String>,
    tags: Vec<String>,
}

fn orders() -> List<Order> {
    (0..100)
        .map(|i| Order {
            id: 1_000_000 + i,
            customer_name: format!("Customer number {i}"),
            street_address: "12 Long Street, Apartment 4, Kathmandu".to_owned(),
            unit_count: i as i32 * 3,
            unit_price: 12.99 + i as f64,
            is_paid: i % 2 == 0,
            note: (i % 5 == 0).then(|| "Ring the bell\nand wait".to_owned()),
            tags: vec!["new".to_owned(), "fragile".to_owned()],
        })
        .collect()
}

fn serializer(c: &mut Criterion) {
    let orders = orders();
    let (default, web) = (JsonSerializerOptions::default(), JsonSerializerOptions::web());
    let mut g = c.benchmark_group("json_serializer");
    g.bench_function("write/serde_json_baseline", |b| b.iter(|| serde_json::to_string(black_box(&orders)).unwrap()));
    let json = serde_json::to_string(&orders).unwrap();
    g.bench_function("read/serde_json_baseline", |b| {
        b.iter(|| serde_json::from_str::<List<Order>>(black_box(&json)).unwrap())
    });
    for (name, options) in [("default", default), ("web", web)] {
        g.bench_function(format!("write/{name}"), |b| {
            b.iter(|| JsonSerializer::serialize_with_options(black_box(&orders), &options).unwrap())
        });
        let json = JsonSerializer::serialize_with_options(&orders, &options).unwrap();
        g.bench_function(format!("read/{name}"), |b| {
            b.iter(|| JsonSerializer::deserialize_with_options::<List<Order>>(black_box(&json), &options).unwrap())
        });
    }
}

/// The same orders without a type: token by token, and as a document. The
/// baseline is `serde_json::Value`.
fn tokens(c: &mut Criterion) {
    let json = JsonSerializer::serialize(&orders()).unwrap();
    let mut g = c.benchmark_group("json_tokens");
    g.bench_function("read/utf8_json_reader", |b| {
        b.iter(|| {
            let mut reader = Utf8JsonReader::new(black_box(&json));
            let mut count = 0;
            while reader.read().unwrap() {
                count += usize::from(reader.token_type() == JsonTokenType::String);
            }
            count
        })
    });
    g.bench_function("parse/serde_json_baseline", |b| {
        b.iter(|| serde_json::from_str::<serde_json::Value>(black_box(&json)).unwrap())
    });
    g.bench_function("parse/json_document", |b| b.iter(|| JsonDocument::parse(black_box(&*json)).unwrap()));
    let document = JsonDocument::parse(&*json).unwrap();
    let sum = |orders: &JsonElement| {
        let prices = orders.enumerate_array().unwrap().map(|order| order.get_property("unit_price"));
        prices.map(|price| price.unwrap().get_double().unwrap()).sum::<f64>()
    };
    g.bench_function("get/json_document", |b| b.iter(|| sum(black_box(&document.root_element()))));
    let value: serde_json::Value = serde_json::from_str(&json).unwrap();
    g.bench_function("write/serde_json_baseline", |b| b.iter(|| serde_json::to_vec(black_box(&value)).unwrap()));
    let mut buffer = Vec::with_capacity(json.len() * 2);
    g.bench_function("write/json_document", |b| {
        b.iter(|| {
            buffer.clear();
            let mut writer = Utf8JsonWriter::new(&mut buffer);
            black_box(&document).write_to(&mut writer).unwrap();
            writer.flush().unwrap();
        })
    });
}

criterion_group!(benches, values, serializer, tokens);
criterion_main!(benches);
