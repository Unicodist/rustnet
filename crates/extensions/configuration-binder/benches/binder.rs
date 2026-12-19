//! Cost of binding configuration to typed structs.
//!
//! Run with `cargo bench -p rustnet-extensions-configuration-binder`.

use criterion::{Criterion, criterion_group, criterion_main};
use rustnet_extensions_configuration::*;
use rustnet_extensions_configuration_binder::*;
use serde::{Deserialize, Serialize};
use std::hint::black_box;

#[derive(Default, Serialize, Deserialize)]
struct Endpoint {
    url: String,
    timeout_seconds: u32,
}

#[derive(Default, Serialize, Deserialize)]
struct AppOptions {
    name: String,
    port: u16,
    enabled: bool,
    ratio: f64,
    tags: Vec<String>,
    #[serde(default)]
    primary: Endpoint,
    #[serde(default)]
    replicas: Vec<Endpoint>,
}

fn bench(c: &mut Criterion) {
    let mut data = vec![
        ("App:Name".to_owned(), "shop".to_owned()),
        ("App:Port".to_owned(), "8080".to_owned()),
        ("App:Enabled".to_owned(), "true".to_owned()),
        ("App:Ratio".to_owned(), "0.75".to_owned()),
        ("App:Primary:Url".to_owned(), "https://primary".to_owned()),
        ("App:Primary:TimeoutSeconds".to_owned(), "30".to_owned()),
    ];
    for i in 0..10 {
        data.push((format!("App:Tags:{i}"), format!("tag{i}")));
        data.push((format!("App:Replicas:{i}:Url"), format!("https://replica{i}")));
        data.push((format!("App:Replicas:{i}:TimeoutSeconds"), "5".to_owned()));
    }
    let config = ConfigurationBuilder::new().add_in_memory_collection(data).build().unwrap();
    let section = config.get_section("App");
    assert_eq!(section.get_as::<AppOptions>().unwrap().unwrap().replicas.len(), 10);

    let mut g = c.benchmark_group("binder");
    g.bench_function("get_value::<u16> (scalar)", |b| {
        b.iter(|| black_box(&config).get_value::<u16>(black_box("App:Port")).unwrap())
    });
    g.bench_function("get_as::<Endpoint> (2 fields)", |b| {
        b.iter(|| black_box(&section).get_section("Primary").get_as::<Endpoint>().unwrap())
    });
    g.bench_function("get_as::<AppOptions> (36 keys, nested + lists)", |b| {
        b.iter(|| black_box(&section).get_as::<AppOptions>().unwrap())
    });
    g.bench_function("bind into existing AppOptions", |b| {
        b.iter(|| {
            let mut options = AppOptions::default();
            black_box(&section).bind(&mut options).unwrap();
            options
        })
    });
    g.finish();
}

criterion_group!(benches, bench);
criterion_main!(benches);
