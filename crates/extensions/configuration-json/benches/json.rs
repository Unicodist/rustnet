//! Cost of parsing and flattening a JSON configuration file.
//!
//! Run with `cargo bench -p rustnet-extensions-configuration-json`.

use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use rustnet_extensions_configuration_json::parse_json;
use std::fmt::Write;
use std::hint::black_box;

fn document(sections: usize) -> String {
    let mut s = String::from("{\n  // generated\n");
    for i in 0..sections {
        let _ = write!(
            s,
            r#"  "Section{i}": {{ "Name": "section {i}", "Enabled": true, "Ratio": 0.5, "Count": {i},
    "Endpoints": [ {{ "Url": "https://a{i}.example.com", "Timeout": 30 }}, {{ "Url": "https://b{i}.example.com", "Timeout": null }} ],
    "Tags": [ "x", "y", "z", ], "Nested": {{ "Deeper": {{ "Value": "\u00e9t\u00e9 \"quoted\"" }} }} }},
"#
        );
    }
    s.push_str("  \"Last\": 1\n}\n");
    s
}

fn bench(c: &mut Criterion) {
    let mut g = c.benchmark_group("json");
    for sections in [10usize, 200] {
        let doc = document(sections);
        assert!(parse_json(doc.as_bytes()).is_ok());
        g.throughput(Throughput::Bytes(doc.len() as u64));
        g.bench_function(format!("parse_json ({} KB, {sections} sections)", doc.len() / 1024), |b| {
            b.iter(|| parse_json(black_box(doc.as_bytes())).unwrap())
        });
    }
    g.finish();
}

criterion_group!(benches, bench);
criterion_main!(benches);
