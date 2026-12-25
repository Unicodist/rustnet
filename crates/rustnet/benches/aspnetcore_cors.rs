//! What CORS adds to a request, over loopback on one keep-alive connection:
//! `cargo bench -p rustnet --features aspnetcore --bench aspnetcore_cors`.

use criterion::{Criterion, criterion_group, criterion_main};
use rustnet::prelude::*;
use std::net::{Ipv4Addr, SocketAddr};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::runtime::Runtime;

async fn start(cors: bool) -> (WebApplication, SocketAddr) {
    let mut builder = WebApplication::create_builder();
    builder.logging().clear_providers();
    builder.web_host().configure_kestrel(|options| {
        options.listen(Ipv4Addr::LOCALHOST, 0);
    });
    builder.services.add_cors_with(|options| {
        options.add_default_policy(|policy| {
            policy
                .with_origins(["https://shop.example.com", "https://example.com"])
                .allow_any_header()
                .allow_any_method()
        });
    });
    let app = builder.build().unwrap();
    if cors {
        app.use_cors();
    }
    app.map_get("/", || "Hello, World!");
    app.start_async().await.unwrap();
    let address = app.urls().to_vec()[0].strip_prefix("http://").unwrap().parse().unwrap();
    (app, address)
}

fn requests(c: &mut Criterion) {
    const ORIGIN: &str = "Origin: https://shop.example.com\r\n";
    const PREFLIGHT: &str = "Origin: https://shop.example.com\r\nAccess-Control-Request-Method: PUT\r\n\
                             Access-Control-Request-Headers: content-type,x-request-id\r\n";
    let runtime = Runtime::new().unwrap();
    let (_plain, plain) = runtime.block_on(start(false));
    let (_cors, cors) = runtime.block_on(start(true));
    let mut group = c.benchmark_group("web/cors");
    for (name, address, method, headers, status) in [
        ("without", plain, "GET", ORIGIN, "200"),
        ("same_origin", cors, "GET", "", "200"),
        ("other_origin", cors, "GET", ORIGIN, "200"),
        ("preflight", cors, "OPTIONS", PREFLIGHT, "204"),
    ] {
        let request = format!("{method} / HTTP/1.1\r\nHost: localhost\r\n{headers}\r\n");
        let start = format!("HTTP/1.1 {status}");
        let mut stream = runtime.block_on(TcpStream::connect(address)).unwrap();
        stream.set_nodelay(true).unwrap();
        let mut buffer = vec![0; 4096];
        group.bench_function(name, |b| {
            b.iter(|| {
                runtime.block_on(async {
                    stream.write_all(request.as_bytes()).await.unwrap();
                    let mut size = 0;
                    // The end of the body, or of a response without one.
                    let ends: &[&[u8]] = if status == "204" { &[b"\r\n\r\n"] } else { &[b"World!", b"0\r\n\r\n"] };
                    while !ends.iter().any(|end| buffer[..size].ends_with(end)) {
                        size += stream.read(&mut buffer[size..]).await.unwrap();
                    }
                    assert!(buffer.starts_with(start.as_bytes()));
                });
            });
        });
    }
    group.finish();
}

criterion_group!(benches, requests);
criterion_main!(benches);
