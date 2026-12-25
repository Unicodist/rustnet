//! `WebApplication` against a hand-written hyper server, over loopback on
//! one keep-alive connection, with HTTP/1.1 and HTTP/2: `cargo bench -p rustnet --features aspnetcore
//! --bench aspnetcore`.

use bytes::Bytes;
use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo};
use rustnet::microsoft::asp_net_core::mvc::filters::{IActionFilter, IResultFilter};
use rustnet::microsoft::asp_net_core::server::HttpProtocols;
use rustnet::prelude::*;
use serde::{Deserialize, Serialize};
use std::convert::Infallible;
use std::net::{Ipv4Addr, SocketAddr};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::runtime::Runtime;

#[derive(Serialize, Deserialize)]
struct Message {
    id: u32,
    message: String,
}

#[derive(Injectable)]
struct ItemsController;

#[api_controller]
#[route("[controller]")]
impl ItemsController {
    #[http_get("{id}")]
    fn get(&self, id: u32) -> Message {
        Message { id, message: "hello".into() }
    }
    #[http_post]
    async fn echo(&self, message: Message) -> Message {
        message
    }
}

#[derive(Injectable)]
struct FilteredController;

struct Nothing;

impl IActionFilter for Nothing {}
impl IResultFilter for Nothing {}

/// `ItemsController` with filters.
#[api_controller]
#[route("items")]
#[filter(Nothing)]
impl FilteredController {
    #[http_get("{id}")]
    fn get(&self, id: u32) -> Message {
        Message { id, message: "hello".into() }
    }
    #[http_post]
    async fn echo(&self, message: Message) -> Message {
        message
    }
}

const GET: &str = "GET /plaintext HTTP/1.1\r\nHost: localhost\r\nAccept: */*\r\nUser-Agent: bench\r\n\r\n";
/// 4 KiB, served from the web root (the other server has it in memory).
const FILE: &str = "GET /file.txt HTTP/1.1\r\nHost: localhost\r\nAccept: */*\r\nUser-Agent: bench\r\n\r\n";
const JSON: &str = "GET /items/42?verbose=true HTTP/1.1\r\nHost: localhost\r\nAccept: */*\r\nUser-Agent: bench\r\n\r\n";
const POST: &str = "POST /items HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\n\
                    Content-Length: 27\r\n\r\n{\"id\":42,\"message\":\"hello\"}";

async fn hyper_handler(request: hyper::Request<Incoming>) -> Result<hyper::Response<Full<Bytes>>, Infallible> {
    let json = |message: &Message| {
        hyper::Response::builder()
            .header("content-type", "application/json; charset=utf-8")
            .body(Full::from(serde_json_bytes(message)))
            .unwrap()
    };
    let path = request.uri().path();
    Ok(if path == "/plaintext" {
        hyper::Response::builder()
            .header("content-type", "text/plain; charset=utf-8")
            .body(Full::from("Hello, World!"))
            .unwrap()
    } else if path == "/file.txt" {
        hyper::Response::builder().header("content-type", "text/plain").body(Full::from(file())).unwrap()
    } else if let Some(id) = path.strip_prefix("/items/") {
        json(&Message { id: id.parse().unwrap(), message: "hello".into() })
    } else {
        let body = request.into_body().collect().await.unwrap().to_bytes();
        json(&serde_json::from_slice(&body).unwrap())
    })
}

fn file() -> Vec<u8> {
    vec![b'x'; 4096]
}

fn serde_json_bytes(message: &Message) -> Bytes {
    serde_json::to_vec(message).unwrap().into()
}

async fn start_hyper(protocols: HttpProtocols) -> SocketAddr {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            stream.set_nodelay(true).unwrap();
            let stream = TokioIo::new(stream);
            if protocols == HttpProtocols::HTTP2 {
                let builder = hyper::server::conn::http2::Builder::new(TokioExecutor::new());
                tokio::spawn(builder.serve_connection(stream, service_fn(hyper_handler)));
            } else {
                let builder = hyper::server::conn::http1::Builder::new();
                tokio::spawn(builder.serve_connection(stream, service_fn(hyper_handler)));
            }
        }
    });
    address
}

#[derive(Clone, Copy)]
enum Api {
    Minimal,
    MinimalFiltered,
    Controllers,
    ControllersFiltered,
}

async fn start_rustnet(protocols: HttpProtocols, api: Api) -> (WebApplication, SocketAddr) {
    let web_root = std::env::temp_dir().join(format!("rustnet-bench-{}", std::process::id()));
    std::fs::create_dir_all(&web_root).unwrap();
    std::fs::write(web_root.join("file.txt"), file()).unwrap();
    let mut builder = WebApplication::create_builder();
    builder.web_host().use_web_root(web_root.to_str().unwrap());
    builder.logging().clear_providers();
    builder.web_host().configure_kestrel(move |options| {
        options.listen_with(Ipv4Addr::LOCALHOST, 0, move |listen| listen.protocols = protocols);
    });
    let app = builder.build().unwrap();
    app.use_static_files();
    app.map_get("/plaintext", || "Hello, World!");
    match api {
        Api::Controllers => {
            app.map_controller::<ItemsController>();
        }
        Api::ControllersFiltered => {
            app.map_controller::<FilteredController>();
        }
        Api::Minimal | Api::MinimalFiltered => {
            let app = app.map_group("");
            if matches!(api, Api::MinimalFiltered) {
                app.add_endpoint_filter(|context, next| async move { next.invoke(context).await });
            }
            app.map_get("/items/{id}", |FromRoute(id): FromRoute<u32>| Json(Message { id, message: "hello".into() }));
            app.map_post("/items", async |FromBody(message): FromBody<Message>| Json(message));
        }
    }
    app.start_async().await.unwrap();
    let address = app.urls().to_vec()[0].strip_prefix("http://").unwrap().parse().unwrap();
    (app, address)
}

/// Sends `requests` at once and reads as much as fills `responses`.
async fn exchange(stream: &mut TcpStream, requests: &[u8], responses: &mut [u8]) {
    stream.write_all(requests).await.unwrap();
    stream.read_exact(responses).await.unwrap();
}

/// How long the response to `request` is.
async fn response_size(address: SocketAddr, request: &str) -> usize {
    let mut stream = TcpStream::connect(address).await.unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut buffer = vec![0; 64 * 1024];
    let size = stream.read(&mut buffer).await.unwrap();
    assert!(buffer.starts_with(b"HTTP/1.1 200"), "{}", String::from_utf8_lossy(&buffer[..size]));
    size
}

fn servers(c: &mut Criterion) {
    let runtime = Runtime::new().unwrap();
    let hyper = runtime.block_on(start_hyper(HttpProtocols::HTTP1));
    let (_app, rustnet) = runtime.block_on(start_rustnet(HttpProtocols::HTTP1, Api::Minimal));
    let (_filtered_app, filtered) = runtime.block_on(start_rustnet(HttpProtocols::HTTP1, Api::MinimalFiltered));
    let (_controllers_app, controllers) = runtime.block_on(start_rustnet(HttpProtocols::HTTP1, Api::Controllers));
    let (_filtered_controllers_app, filtered_controllers) =
        runtime.block_on(start_rustnet(HttpProtocols::HTTP1, Api::ControllersFiltered));
    for (name, request) in [("plaintext", GET), ("route_and_json", JSON), ("post_json", POST), ("static_file", FILE)] {
        for pipelined in [1, 16] {
            let mut group = c.benchmark_group(format!("web/{name}/{pipelined}"));
            group.throughput(Throughput::Elements(pipelined as u64));
            for (server, address) in [
                ("hyper", hyper),
                ("rustnet", rustnet),
                ("controllers", controllers),
                ("rustnet_filter", filtered),
                ("controllers_filter", filtered_controllers),
            ] {
                let size = runtime.block_on(response_size(address, request));
                let requests = request.repeat(pipelined);
                let mut responses = vec![0; size * pipelined];
                let mut stream = runtime.block_on(TcpStream::connect(address)).unwrap();
                stream.set_nodelay(true).unwrap();
                group.bench_function(server, |b| {
                    b.iter(|| runtime.block_on(exchange(&mut stream, requests.as_bytes(), &mut responses)));
                });
            }
            group.finish();
        }
    }
}

/// `streams` requests at a time on one HTTP/2 connection.
fn http2(c: &mut Criterion) {
    let runtime = Runtime::new().unwrap();
    let hyper = runtime.block_on(start_hyper(HttpProtocols::HTTP2));
    let (_app, rustnet) = runtime.block_on(start_rustnet(HttpProtocols::HTTP2, Api::Minimal));
    for streams in [1, 16] {
        let mut group = c.benchmark_group(format!("web/http2_plaintext/{streams}"));
        group.throughput(Throughput::Elements(streams));
        for (server, address) in [("hyper", hyper), ("rustnet", rustnet)] {
            let sender = runtime.block_on(async {
                let stream = TcpStream::connect(address).await.unwrap();
                stream.set_nodelay(true).unwrap();
                let builder = hyper::client::conn::http2::Builder::new(TokioExecutor::new());
                let (sender, connection) = builder.handshake::<_, Full<Bytes>>(TokioIo::new(stream)).await.unwrap();
                tokio::spawn(connection);
                sender
            });
            let uri = format!("http://{address}/plaintext");
            let get = async || {
                let request = hyper::Request::get(&uri).body(Full::default()).unwrap();
                let response = sender.clone().send_request(request).await.unwrap();
                assert_eq!(response.into_body().collect().await.unwrap().to_bytes(), "Hello, World!");
            };
            group.bench_function(server, |b| {
                b.iter(|| runtime.block_on(futures_util::future::join_all((0..streams).map(|_| get()))));
            });
        }
        group.finish();
    }
}

criterion_group!(benches, servers, http2);
criterion_main!(benches);
