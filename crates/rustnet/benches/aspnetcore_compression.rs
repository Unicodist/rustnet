//! What response compression costs: a request through the pipeline, without
//! a connection: `cargo bench -p rustnet --features
//! aspnetcore-response-compression --bench aspnetcore_compression`.

use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use http_body_util::BodyExt;
use rustnet::microsoft::asp_net_core::builder::ApplicationBuilder;
use rustnet::microsoft::asp_net_core::hosting::HostingApplication;
use rustnet::microsoft::asp_net_core::http::RequestBody;
use rustnet::microsoft::extensions::logging::abstractions::NullLoggerFactory;
use rustnet::prelude::*;
use std::sync::Arc;
use tokio::runtime::Runtime;

/// A JSON array of `length` bytes or a bit more.
fn items(length: usize) -> String {
    let mut json = String::from("[");
    for id in 0u32.. {
        let price = id.wrapping_mul(2_654_435_761) >> 20;
        json +=
            &format!("{{\"id\":{id},\"title\":\"Item number {price}\",\"price\":{price},\"done\":{}}}", id % 3 == 0);
        if json.len() >= length {
            break;
        }
        json.push(',');
    }
    json + "]"
}

fn application(services: &ServiceProvider, body: &str, compress: bool) -> HostingApplication {
    let builder = ApplicationBuilder::new();
    if compress {
        builder.use_response_compression();
    }
    let body = bytes::Bytes::from(body.to_owned());
    builder.run_terminal(move |context| {
        let body = body.clone();
        async move {
            context.response().set_content_type("application/json")?;
            context.response().write_bytes_async(body).await
        }
    });
    let scopes = services.get_required_service::<dyn IServiceScopeFactory>().unwrap();
    HostingApplication::new(builder.build(services).unwrap(), scopes, &NullLoggerFactory)
}

fn compression(c: &mut Criterion) {
    let runtime = Runtime::new().unwrap();
    let mut services = ServiceCollection::new();
    services.add_response_compression();
    let services = services.build_service_provider().unwrap();
    for length in [1_000, 16_000, 250_000] {
        let body = items(length);
        let mut group = c.benchmark_group(format!("compression/{length}"));
        group.throughput(Throughput::Bytes(body.len() as u64));
        for (name, compress, accept) in [
            ("no_middleware", false, "gzip"),
            ("not_accepted", true, "identity"),
            ("gzip", true, "gzip"),
            ("br", true, "br"),
            ("zstd", true, "zstd"),
        ] {
            let app = application(&services, &body, compress);
            let send = async || {
                let request = hyper::Request::get("/").header("Accept-Encoding", accept).body(RequestBody::empty());
                let response = app.process_request(request.unwrap(), Arc::default(), 1).await.unwrap();
                response.into_body().collect().await.unwrap().to_bytes().len()
            };
            println!("{name}: {} bytes", runtime.block_on(send()));
            group.bench_function(name, |b| b.iter(|| runtime.block_on(send())));
        }
        group.finish();
    }
}

criterion_group!(benches, compression);
criterion_main!(benches);
