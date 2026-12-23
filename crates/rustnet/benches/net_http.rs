//! Compares `HttpClient` over `SocketsHttpHandler` with a bare hyper
//! client, against a local HTTP/1.1 server, to measure what the .NET-style
//! layer (messages, typed headers, pipeline, timeout) costs per request.
//!
//! Run with `cargo bench -p rustnet --features http-json --bench net_http`.

use bytes::Bytes;
use criterion::{Criterion, criterion_group, criterion_main};
use http_body_util::{BodyExt, Empty, Full};
use hyper::service::service_fn;
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::{TokioExecutor, TokioIo};
use rustnet::system::net::http::json::HttpClientJsonExtensions;
use rustnet::system::net::http::{HttpClient, HttpMethod, HttpRequestMessage, SocketsHttpHandler, StringContent};
use std::convert::Infallible;
use std::net::SocketAddr;

use rustnet::system::Uri;
use rustnet::system::net::CookieContainer;

fn serve(runtime: &tokio::runtime::Runtime) -> SocketAddr {
    runtime.block_on(async {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else { return };
                stream.set_nodelay(true).ok();
                tokio::spawn(async move {
                    let service = service_fn(|req: hyper::Request<hyper::body::Incoming>| async move {
                        let body = req.into_body().collect().await.unwrap().to_bytes();
                        let reply = if body.is_empty() { Bytes::from_static(b"{\"hello\":\"world\"}") } else { body };
                        Ok::<_, Infallible>(
                            hyper::Response::builder()
                                .header("Content-Type", "application/json")
                                .header("Cache-Control", "no-cache")
                                .body(Full::new(reply))
                                .unwrap(),
                        )
                    });
                    hyper::server::conn::http1::Builder::new()
                        .serve_connection(TokioIo::new(stream), service)
                        .await
                        .ok();
                });
            }
        });
        addr
    })
}

fn round_trip(c: &mut Criterion) {
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    let addr = serve(&runtime);
    let url = format!("http://{addr}/api/items?id=42");

    let mut handler = SocketsHttpHandler::new();
    handler.set_use_proxy(false);
    let client = HttpClient::with_handler(handler);
    let mut connector = HttpConnector::new();
    connector.set_nodelay(true);
    let hyper_client: Client<_, Empty<Bytes>> = Client::builder(TokioExecutor::new()).build(connector);
    let hyper_post: Client<_, Full<Bytes>> = Client::builder(TokioExecutor::new()).build(HttpConnector::new());

    let mut g = c.benchmark_group("http_get");
    g.bench_function("rustnet::HttpClient::get_string_async", |b| {
        b.to_async(&runtime).iter(|| async { client.get_string_async(url.as_str()).await.unwrap() })
    });
    g.bench_function("hyper_util::Client::get", |b| {
        b.to_async(&runtime).iter(|| async {
            let response = hyper_client.get(url.parse().unwrap()).await.unwrap();
            let bytes = response.into_body().collect().await.unwrap().to_bytes();
            String::from_utf8(bytes.to_vec()).unwrap()
        })
    });
    g.bench_function("rustnet::HttpClient::get_from_json_async", |b| {
        b.to_async(&runtime).iter(|| async {
            client.get_from_json_async::<std::collections::HashMap<String, String>>(url.as_str()).await.unwrap()
        })
    });
    g.finish();

    let mut g = c.benchmark_group("http_post_json");
    g.bench_function("rustnet::HttpClient::send_async", |b| {
        b.to_async(&runtime).iter(|| async {
            let mut request = HttpRequestMessage::with_uri(HttpMethod::POST, url.as_str()).unwrap();
            request.headers.add("Accept", "application/json").unwrap();
            request.content =
                Some(StringContent::with_media_type(r#"{"name":"Ada"}"#, "application/json").unwrap().into());
            let mut response = client.send_async(request).await.unwrap();
            response.ensure_success_status_code().unwrap();
            response.content.read_as_string_async().await.unwrap()
        })
    });
    g.bench_function("hyper_util::Client::request", |b| {
        b.to_async(&runtime).iter(|| async {
            let request = hyper::Request::post(url.as_str())
                .header("Accept", "application/json")
                .header("Content-Type", "application/json; charset=utf-8")
                .body(Full::new(Bytes::from_static(br#"{"name":"Ada"}"#)))
                .unwrap();
            let response = hyper_post.request(request).await.unwrap();
            assert!(response.status().is_success());
            let bytes = response.into_body().collect().await.unwrap().to_bytes();
            String::from_utf8(bytes.to_vec()).unwrap()
        })
    });
    g.finish();
}

/// What cookies add to each request: matching them against its URI.
fn cookies(c: &mut Criterion) {
    let container = CookieContainer::new();
    for host in 0..15 {
        let site = Uri::new(&format!("https://www.site{host}.example.com/shop/")).unwrap();
        for cookie in 0..20 {
            let path = if cookie % 2 == 0 { "/" } else { "/admin" };
            container.set_cookies(&site, &format!("cookie{cookie}=0123456789abcdef; Path={path}; Secure")).unwrap();
        }
    }
    let site = Uri::new("https://www.site7.example.com/shop/cart").unwrap();
    let other = Uri::new("https://api.example.org/").unwrap();
    let mut g = c.benchmark_group("cookies");
    g.bench_function("get_cookie_header/10 of 300", |b| b.iter(|| container.get_cookie_header(&site).unwrap()));
    g.bench_function("get_cookie_header/no match", |b| b.iter(|| container.get_cookie_header(&other).unwrap()));
    g.bench_function("set_cookies", |b| {
        b.iter(|| container.set_cookies(&site, "cookie2=abc; Path=/; Secure; HttpOnly; SameSite=Lax").unwrap())
    });
    g.finish();
}

criterion_group!(benches, round_trip, cookies);
criterion_main!(benches);
