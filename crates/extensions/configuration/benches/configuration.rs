//! Cost of reading configuration: key lookups across layered providers,
//! sections, children enumeration and reload.
//!
//! Run with `cargo bench -p rustnet-extensions-configuration`.

use criterion::{Criterion, criterion_group, criterion_main};
use rustnet_extensions_configuration::*;
use std::collections::HashMap;
use std::hint::black_box;

fn layer(n: usize, tag: &str) -> Vec<(String, String)> {
    (0..n).map(|i| (format!("Section{}:Group{}:Key{i}", i % 10, i % 7), format!("{tag}{i}"))).collect()
}

fn bench(c: &mut Criterion) {
    // Three providers of 500 keys each, like appsettings.json +
    // appsettings.{env}.json + environment variables.
    let config = ConfigurationBuilder::new()
        .add_in_memory_collection(layer(500, "a"))
        .add_in_memory_collection(layer(500, "b"))
        .add_in_memory_collection(layer(500, "c"))
        .build()
        .unwrap();
    let plain: HashMap<String, String> = layer(500, "c").into_iter().collect();
    let section = config.get_section("Section3");
    let key = "Section3:Group3:Key493";
    assert!(config.get(key).is_some());

    let mut g = c.benchmark_group("configuration");
    g.bench_function("baseline: HashMap<String,String>::get + clone", |b| {
        b.iter(|| black_box(&plain).get(black_box(key)).cloned())
    });
    g.bench_function("root.get (3 providers, hit in last)", |b| b.iter(|| black_box(&config).get(black_box(key))));
    g.bench_function("root.get (miss)", |b| b.iter(|| black_box(&config).get(black_box("Section3:Nope:Key1"))));
    g.bench_function("root.get (mixed case)", |b| {
        b.iter(|| black_box(&config).get(black_box("SECTION3:group3:KEY493")))
    });
    g.bench_function("get_section(..).value()", |b| {
        b.iter(|| black_box(&config).get_section(black_box("Section3:Group3:Key493")).value())
    });
    g.bench_function("section.get (relative key)", |b| b.iter(|| black_box(&section).get(black_box("Group3:Key493"))));
    g.bench_function("section.get_children (7 groups)", |b| b.iter(|| black_box(&section).get_children().len()));
    g.bench_function("root.get_children (10 sections)", |b| b.iter(|| black_box(&config).get_children().len()));
    g.bench_function("reload (3 x 500 keys)", |b| b.iter(|| black_box(&config).reload().unwrap()));
    g.finish();
}

criterion_group!(benches, bench);
criterion_main!(benches);
