//! What a client from the factory costs: creating it, and sending through
//! the logging handlers when nothing listens.
//!
//! Run with `cargo bench -p rustnet-extensions-http`.

use criterion::{Criterion, criterion_group, criterion_main};
use rustnet_extensions_dependency_injection::*;
use rustnet_extensions_http::*;
use rustnet_net_http::*;
use rustnet_threading::CancellationToken;
use std::hint::black_box;

/// Answers at once, so only the pipeline is measured.
struct Empty;

impl HttpMessageHandler for Empty {
    fn send_async(&self, _: HttpRequestMessage, _: CancellationToken) -> HttpFuture<'_> {
        Box::pin(async { Ok(HttpResponseMessage::new()) })
    }
}

fn factory(c: &mut Criterion) {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let mut services = ServiceCollection::new();
    services.configure_http_client_defaults(|http| http.configure_primary_http_message_handler_factory(|_| Ok(Empty)));
    services.add_http_client_named_with("api", |client| client.default_request_headers().add("X-Api-Key", "secret"));
    services.add_http_client_named("quiet").remove_all_loggers();
    let provider = services.build_service_provider().unwrap();
    let factory = provider.get_required_service::<dyn IHttpClientFactory>().unwrap();
    let _runtime = runtime.enter();

    let mut group = c.benchmark_group("http_client_factory");
    group.bench_function("create_client", |b| b.iter(|| factory.create_client(black_box("quiet")).unwrap()));
    group.bench_function("create_client with a configured header", |b| {
        b.iter(|| factory.create_client(black_box("api")).unwrap())
    });
    for (label, name) in [("send with default logging, no providers", "default"), ("send without logging", "quiet")] {
        let client = factory.create_client(name).unwrap();
        group.bench_function(label, |b| {
            b.to_async(&runtime).iter(|| async { client.get_async("http://localhost/items?id=42").await.unwrap() })
        });
    }
    group.finish();
}

criterion_group!(benches, factory);
criterion_main!(benches);
