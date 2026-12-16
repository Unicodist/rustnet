//! Cost of reading options, compared with reading a plain `Arc<T>`.
//!
//! Run with `cargo bench -p rustnet-extensions-options`.

use criterion::{Criterion, criterion_group, criterion_main};
use rustnet_extensions_dependency_injection::*;
use rustnet_extensions_options::*;
use std::hint::black_box;
use std::sync::Arc;

#[derive(Default)]
struct Settings {
    port: u16,
}

fn bench(c: &mut Criterion) {
    let mut services = ServiceCollection::new();
    services.configure::<Settings>(|s| s.port = 8080).configure_named::<Settings>("admin", |s| s.port = 9090);
    let provider = services.build_service_provider().unwrap();
    let options = provider.get_required_service::<dyn IOptions<Settings>>().unwrap();
    let monitor = provider.get_required_service::<dyn IOptionsMonitor<Settings>>().unwrap();
    let plain = Arc::new(Settings { port: 8080 });
    options.value().unwrap();
    monitor.get("admin").unwrap();
    monitor.current_value().unwrap();

    let mut g = c.benchmark_group("options");
    g.bench_function("baseline: Arc<T>::clone", |b| b.iter(|| black_box(plain.clone()).port));
    g.bench_function("IOptions::value (cached)", |b| b.iter(|| black_box(&options).value().unwrap().port));
    g.bench_function("IOptionsMonitor::current_value (cached)", |b| {
        b.iter(|| black_box(&monitor).current_value().unwrap().port)
    });
    g.bench_function("IOptionsMonitor::get(name) (cached)", |b| {
        b.iter(|| black_box(&monitor).get(black_box("admin")).unwrap().port)
    });
    g.bench_function("IOptionsMonitor::get(\"\") (cached)", |b| {
        b.iter(|| black_box(&monitor).get(black_box("")).unwrap().port)
    });
    g.bench_function("IOptionsSnapshot per scope (create scope + value)", |b| {
        b.iter(|| {
            let scope = provider.create_scope();
            scope.get_required_service::<dyn IOptionsSnapshot<Settings>>().unwrap().value().unwrap().port
        })
    });
    g.bench_function("IOptionsFactory::create", |b| {
        let factory = provider.get_required_service::<dyn IOptionsFactory<Settings>>().unwrap();
        b.iter(|| black_box(&factory).create("").unwrap().port)
    });
    g.finish();
}

criterion_group!(benches, bench);
criterion_main!(benches);
