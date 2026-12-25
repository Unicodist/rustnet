//! `WebApplication` over real sockets.

use rustnet_aspnetcore::*;
use rustnet_net_http::{HttpClient, SocketsHttpHandler};
use rustnet_net_http_json::HttpClientJsonExtensions;
use rustnet_system::{Exception, Result};
use rustnet_threading::{CancellationToken, CancellationTokenSource};
use serde::{Deserialize, Serialize};
use std::net::Ipv4Addr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::Notify;
use tokio::time::{Instant, sleep, timeout};

#[derive(Serialize, Deserialize, Debug, PartialEq)]
struct Todo {
    id: u32,
    title: String,
}

fn builder() -> WebApplicationBuilder {
    let mut builder = WebApplication::create_builder();
    builder.logging().clear_providers();
    builder.web_host().configure_kestrel(|options| {
        options.listen(Ipv4Addr::LOCALHOST, 0);
    });
    builder
}

fn app() -> WebApplication {
    builder().build().unwrap()
}

/// Starts `app` and returns its URL.
async fn start(app: &WebApplication) -> String {
    app.start_async().await.unwrap();
    app.urls().to_vec().remove(0)
}

fn client() -> HttpClient {
    let mut handler = SocketsHttpHandler::new();
    handler.set_use_proxy(false);
    HttpClient::with_handler(handler)
}

async fn connect(url: &str) -> TcpStream {
    TcpStream::connect(url.strip_prefix("http://").unwrap()).await.unwrap()
}

/// Sends `request` and returns everything until the server closes.
async fn raw(url: &str, request: &str) -> String {
    let mut stream = connect(url).await;
    stream.write_all(request.as_bytes()).await.unwrap();
    read_to_close(&mut stream).await
}

async fn read_to_close(stream: &mut TcpStream) -> String {
    let mut bytes = Vec::new();
    // A reset after the response is also a close.
    let _ = timeout(Duration::from_secs(10), stream.read_to_end(&mut bytes)).await.expect("the server closes");
    String::from_utf8(bytes).unwrap()
}

/// Reads until `end` arrives.
async fn read_until(stream: &mut TcpStream, end: &str) -> String {
    let mut text = Vec::new();
    while !text.ends_with(end.as_bytes()) {
        let byte = timeout(Duration::from_secs(10), stream.read_u8()).await.expect("a response").unwrap();
        text.push(byte);
    }
    String::from_utf8(text).unwrap()
}

#[tokio::test]
async fn json_api_with_the_http_client() {
    let app = app();
    app.map_get("/todos/{id}", |FromRoute(id): FromRoute<u32>| async move {
        Results::ok(Todo { id, title: "Write".into() })
    });
    app.map_post("/todos", |FromBody(todo): FromBody<Todo>| async move {
        Results::created(format!("/todos/{}", todo.id), todo)
    });
    let url = start(&app).await;
    let client = client();
    let todo: Option<Todo> = client.get_from_json_async(format!("{url}/todos/7")).await.unwrap();
    assert_eq!(todo, Some(Todo { id: 7, title: "Write".into() }));
    let sent = Todo { id: 8, title: "é".into() };
    let response = client.post_as_json_async(format!("{url}/todos"), &sent).await.unwrap();
    assert_eq!(response.status_code, 201.into());
    assert_eq!(client.get_async(format!("{url}/todos/x")).await.unwrap().status_code, 400.into());
    app.stop_async().await.unwrap();
    assert!(client.get_async(format!("{url}/todos/7")).await.is_err(), "nothing listens any more");
}

#[tokio::test]
async fn keep_alive_pipelining_head_and_server_header() {
    let app = app();
    app.map_get("/hi", || "hello");
    app.map_methods("/both", ["GET", "HEAD"], || "hello");
    let url = start(&app).await;
    let text = raw(
        &url,
        "GET /hi HTTP/1.1\r\nHost: a\r\n\r\nHEAD /both HTTP/1.1\r\nHost: a\r\n\r\nGET /no HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n",
    )
    .await
    .to_lowercase();
    let responses: Vec<&str> = text.split("http/1.1 ").skip(1).collect();
    assert_eq!(responses.len(), 3, "{text}");
    assert!(responses[0].starts_with("200") && responses[0].ends_with("\r\n\r\nhello"), "{text}");
    assert!(responses[0].contains("server: kestrel") && responses[0].contains("content-length: 5"), "{text}");
    assert!(responses[1].contains("content-length: 5") && responses[1].ends_with("\r\n\r\n"), "{text}");
    assert!(responses[2].starts_with("404") && responses[2].contains("content-length: 0"), "{text}");
}

#[tokio::test]
async fn bad_requests_are_refused() {
    let app = app();
    app.map_get("/", || "ok");
    let url = start(&app).await;
    for (request, status) in [
        ("GET / HTTP/1.1\r\n\r\n", "400"),
        ("GET / HTTP/1.1\r\nHost: a\r\nHost: b\r\n\r\n", "400"),
        ("nonsense\r\n\r\n", "400"),
        ("GET / HTTP/1.0\r\n\r\n", "200"),
        ("GET / HTTP/1.0\r\nHost: a\r\n\r\n", "200"),
        ("GET / HTTP/1.0\r\nHost: a\r\nHost: b\r\n\r\n", "400"),
    ] {
        let text = raw(&url, request).await;
        let (version, rest) = text.split_once(' ').unwrap_or_default();
        assert!(version.starts_with("HTTP/1.") && rest.starts_with(status), "{request:?}: {text}");
    }
    let many: String = (0..101).map(|i| format!("x{i}: 1\r\n")).collect();
    assert!(raw(&url, &format!("GET / HTTP/1.1\r\nHost: a\r\n{many}\r\n")).await.starts_with("HTTP/1.1 431"));
    let long = "a".repeat(50 * 1024);
    assert!(raw(&url, &format!("GET / HTTP/1.1\r\nHost: a\r\nx: {long}\r\n\r\n")).await.starts_with("HTTP/1.1 431"));
}

#[tokio::test]
async fn body_size_limit() {
    let mut builder = builder();
    builder.web_host().configure_kestrel(|options| options.limits.max_request_body_size = Some(10));
    let app = builder.build().unwrap();
    app.map_post("/", |context: HttpContext| async move {
        let body = context.request().body().read_to_end_async().await?;
        Ok::<_, Exception>(body.len().to_string())
    });
    let url = start(&app).await;
    let send = |body: &str| format!("POST / HTTP/1.1\r\nHost: a\r\nConnection: close\r\n{body}");
    assert!(raw(&url, &send("Content-Length: 10\r\n\r\n0123456789")).await.ends_with("\r\n\r\n10"));
    assert!(raw(&url, &send("Content-Length: 11\r\n\r\n01234567890")).await.starts_with("HTTP/1.1 413"));
    let chunked = send("Transfer-Encoding: chunked\r\n\r\n6\r\n012345\r\n6\r\n012345\r\n0\r\n\r\n");
    assert!(raw(&url, &chunked).await.starts_with("HTTP/1.1 413"));
    assert!(raw(&url, &send("Transfer-Encoding: chunked\r\n\r\nxyz\r\n")).await.starts_with("HTTP/1.1 400"));
}

#[tokio::test]
async fn streams_as_it_is_written() {
    let app = app();
    let more = Arc::new(Notify::new());
    let wait = more.clone();
    app.run_terminal(move |context| {
        let wait = wait.clone();
        async move {
            let response = context.response();
            response.write_async("first").await?;
            response.flush_async().await?;
            wait.notified().await;
            response.write_async("second").await
        }
    });
    let url = start(&app).await;
    let mut stream = connect(&url).await;
    stream.write_all(b"GET / HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n").await.unwrap();
    let start = read_until(&mut stream, "5\r\nfirst\r\n").await;
    assert!(start.to_lowercase().contains("transfer-encoding: chunked"), "{start}");
    more.notify_one();
    assert_eq!(read_to_close(&mut stream).await, "6\r\nsecond\r\n0\r\n\r\n");
}

#[tokio::test]
async fn failures_after_the_response_started_cut_the_connection() {
    let app = app();
    app.map_get("/early", || async { Err::<String, _>(Exception::invalid_operation("no")) });
    app.map_get("/late", |context: HttpContext| async move {
        context.response().write_async("partial").await?;
        context.response().flush_async().await?;
        Err::<(), _>(Exception::invalid_operation("no"))
    });
    let url = start(&app).await;
    let early = raw(&url, "GET /early HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n").await;
    assert!(early.starts_with("HTTP/1.1 500"), "{early}");
    let late = raw(&url, "GET /late HTTP/1.1\r\nHost: a\r\n\r\n").await;
    assert!(late.contains("partial") && !late.ends_with("0\r\n\r\n"), "{late}");
}

#[tokio::test]
async fn a_client_that_leaves_cancels_request_aborted() {
    let app = app();
    let (entered, aborted) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    let (enter, abort) = (entered.clone(), aborted.clone());
    app.run_terminal(move |context| {
        let (enter, abort) = (enter.clone(), abort.clone());
        async move {
            enter.notify_one();
            context.request_aborted().when_canceled().await;
            abort.notify_one();
            Ok(())
        }
    });
    let url = start(&app).await;
    let mut stream = connect(&url).await;
    stream.write_all(b"GET / HTTP/1.1\r\nHost: a\r\n\r\n").await.unwrap();
    entered.notified().await;
    drop(stream);
    timeout(Duration::from_secs(10), aborted.notified()).await.unwrap();
    timeout(Duration::from_secs(10), app.stop_async()).await.unwrap().unwrap();
}

#[tokio::test]
async fn idle_and_slow_connections_time_out() {
    let mut builder = builder();
    builder.web_host().configure_kestrel(|options| {
        options.limits.keep_alive_timeout = Duration::from_millis(300);
        options.limits.request_headers_timeout = Duration::from_millis(900);
    });
    let app = builder.build().unwrap();
    app.map_get("/slow", || async {
        sleep(Duration::from_millis(1500)).await;
        "done"
    });
    let url = start(&app).await;

    // Never sends anything.
    let started = Instant::now();
    assert_eq!(read_to_close(&mut connect(&url).await).await, "");
    assert!(started.elapsed() >= Duration::from_millis(290));

    // Trickles its headers: the keep-alive timeout no longer applies.
    let started = Instant::now();
    let mut stream = connect(&url).await;
    stream.write_all(b"GET / HT").await.unwrap();
    read_to_close(&mut stream).await;
    assert!(started.elapsed() >= Duration::from_millis(890), "{:?}", started.elapsed());

    // Neither applies while the application works; then it is idle again.
    let started = Instant::now();
    let text = raw(&url, "GET /slow HTTP/1.1\r\nHost: a\r\n\r\n").await;
    assert!(text.ends_with("done"), "{text}");
    assert!(started.elapsed() >= Duration::from_millis(1790), "{:?}", started.elapsed());
}

#[tokio::test]
async fn stopping_waits_for_requests_and_closes_idle_connections() {
    let app = app();
    let entered = Arc::new(Notify::new());
    let enter = entered.clone();
    app.map_get("/", move || {
        let enter = enter.clone();
        async move {
            enter.notify_one();
            sleep(Duration::from_millis(300)).await;
            "finished"
        }
    });
    let url = start(&app).await;
    let mut idle = connect(&url).await;
    let mut busy = connect(&url).await;
    busy.write_all(b"GET / HTTP/1.1\r\nHost: a\r\n\r\n").await.unwrap();
    entered.notified().await;
    app.stop_async().await.unwrap();
    let text = read_to_close(&mut busy).await;
    assert!(text.ends_with("finished"), "{text}");
    assert_eq!(read_to_close(&mut idle).await, "");
}

#[tokio::test]
async fn stopping_gives_up_when_canceled() {
    let app = app();
    let entered = Arc::new(Notify::new());
    let enter = entered.clone();
    app.map_get("/", move || {
        let enter = enter.clone();
        async move {
            enter.notify_one();
            std::future::pending::<()>().await;
        }
    });
    let url = start(&app).await;
    let mut busy = connect(&url).await;
    busy.write_all(b"GET / HTTP/1.1\r\nHost: a\r\n\r\n").await.unwrap();
    entered.notified().await;
    let source = CancellationTokenSource::with_delay(Duration::from_millis(100)).unwrap();
    timeout(Duration::from_secs(10), app.stop_async_with_token(source.token())).await.unwrap().unwrap();
    assert_eq!(read_to_close(&mut busy).await, "");
}

#[tokio::test]
async fn max_concurrent_connections() {
    let mut builder = builder();
    builder.web_host().configure_kestrel(|options| options.limits.max_concurrent_connections = Some(1));
    let app = builder.build().unwrap();
    app.map_get("/", || "ok");
    let url = start(&app).await;
    let mut first = connect(&url).await;
    first.write_all(b"GET / HTTP/1.1\r\nHost: a\r\n\r\n").await.unwrap();
    read_until(&mut first, "ok").await;
    assert_eq!(read_to_close(&mut connect(&url).await).await, "");
    drop(first);
    sleep(Duration::from_millis(100)).await;
    assert!(raw(&url, "GET / HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n").await.ends_with("ok"));
}

#[derive(Default)]
struct Order(parking_lot::Mutex<Vec<&'static str>>);

#[tokio::test]
async fn middleware_runs_between_routing_and_endpoints() {
    let app = app();
    let order = Arc::new(Order::default());
    let seen = order.clone();
    app.use_(move |context, next| {
        let seen = seen.clone();
        async move {
            seen.0.lock().push(if context.get_endpoint().is_some() { "routed" } else { "unrouted" });
            next.invoke(context).await?;
            seen.0.lock().push("after");
            Ok(())
        }
    });
    app.map_get("/a", || "a");
    app.map_branch("/branch", |branch| {
        // Only routes this branch.
        branch.use_routing().use_endpoints();
    });
    let url = start(&app).await;
    let client = client();
    assert_eq!(client.get_string_async(format!("{url}/a")).await.unwrap(), "a");
    assert_eq!(client.get_async(format!("{url}/b")).await.unwrap().status_code, 404.into());
    assert_eq!(*order.0.lock(), ["routed", "after", "unrouted", "after"]);
}

#[tokio::test]
async fn use_routing_moves_routing() {
    let app = app();
    app.use_(|context, next| async move {
        if context.request().path().value() == "/old" {
            context.request().set_path(PathString::new("/new"));
        }
        next.invoke(context).await
    });
    app.use_routing();
    app.map_get("/new", || "new");
    let url = start(&app).await;
    assert_eq!(client().get_string_async(format!("{url}/old")).await.unwrap(), "new");
}

#[tokio::test]
async fn mapping_mistakes_fail_the_start() {
    let app = app();
    app.map_get("/{a", || "a");
    assert!(app.start_async().await.is_err());
    assert!(app.run_async().await.is_err());
}

#[tokio::test]
async fn an_address_in_use_fails_the_start() {
    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = taken.local_addr().unwrap();
    let mut builder = WebApplication::create_builder();
    builder.logging().clear_providers();
    let app = builder.build().unwrap();
    let error = app.run_async_with_url(format!("http://{address}")).await.unwrap_err();
    assert_eq!(error.message(), format!("Failed to bind to address http://{address}: address already in use."));
}

#[tokio::test]
async fn urls_come_from_configuration() {
    let mut builder = WebApplication::create_builder_with_args(["--urls", "http://127.0.0.1:0; http://127.0.0.1:0"]);
    builder.logging().clear_providers();
    let app = builder.build().unwrap();
    app.start_async().await.unwrap();
    let urls = app.urls().to_vec();
    assert_eq!(urls.len(), 2);
    assert!(urls[0].starts_with("http://127.0.0.1:") && urls[1].starts_with("http://127.0.0.1:"), "{urls:?}");
    app.stop_async().await.unwrap();

    let mut builder = WebApplication::create_builder_with_args(["--http_ports", "0"]);
    builder.logging().clear_providers();
    let app = builder.build().unwrap();
    app.map_get("/", || "ok");
    app.start_async().await.unwrap();
    let port = app.urls().to_vec()[0].rsplit(':').next().unwrap().to_owned();
    assert_eq!(client().get_string_async(format!("http://127.0.0.1:{port}")).await.unwrap(), "ok");
}

#[tokio::test]
async fn run_async_ends_with_the_lifetime_and_releases_services() {
    struct Resource(Arc<AtomicBool>);
    impl Drop for Resource {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }
    let released = Arc::new(AtomicBool::new(false));
    let mut builder = builder();
    let flag = released.clone();
    builder.services.add_singleton_factory::<Resource, _>(move |_| Ok(Arc::new(Resource(flag.clone()))));
    let app = builder.build().unwrap();
    let resource = app.services().get_required_service::<Resource>().unwrap();
    app.use_(move |context, next| {
        let _resource = resource.clone();
        async move { next.invoke(context).await }
    });
    let lifetime = app.lifetime().clone();
    let _registration = lifetime.application_started().register(move || lifetime.stop_application());
    timeout(Duration::from_secs(10), app.run_async()).await.unwrap().unwrap();
    assert!(released.load(Ordering::SeqCst));
}

#[tokio::test]
async fn scoped_services_live_for_the_request() {
    #[derive(Injectable)]
    struct Counter {
        #[inject(default)]
        count: AtomicUsize,
    }
    let mut builder = builder();
    builder.services.add_scoped::<Counter, Counter>();
    let app = builder.build().unwrap();
    app.use_(|context, next| async move {
        context.request_services().get_required_service::<Counter>()?.count.fetch_add(1, Ordering::Relaxed);
        next.invoke(context).await
    });
    app.map_get("/", |counter: Arc<Counter>| async move { counter.count.fetch_add(1, Ordering::Relaxed).to_string() });
    let url = start(&app).await;
    let client = client();
    for _ in 0..2 {
        assert_eq!(client.get_string_async(url.clone()).await.unwrap(), "1");
    }
}

#[tokio::test]
async fn another_server_can_replace_kestrel() {
    #[derive(Default)]
    struct FakeServer(AtomicBool);
    impl IServer for FakeServer {
        fn start_async(
            self: Arc<Self>,
            _: Arc<HostingApplication>,
            urls: Vec<String>,
            _: CancellationToken,
        ) -> HttpTask {
            assert_eq!(urls, ["http://a", "http://b"]);
            self.0.store(true, Ordering::SeqCst);
            Box::pin(async { Ok(()) })
        }
        fn stop_async(self: Arc<Self>, _: CancellationToken) -> HttpTask {
            Box::pin(async { Ok(()) })
        }
        fn addresses(&self) -> Vec<String> {
            vec!["http://fake".into()]
        }
    }
    let server = Arc::new(FakeServer::default());
    let mut builder = builder();
    builder.web_host().use_server(server.clone()).use_urls(["http://a", "http://b"]);
    let app = builder.build().unwrap();
    app.start_async().await.unwrap();
    assert!(server.0.load(Ordering::SeqCst));
    assert_eq!(app.urls().to_vec(), ["http://fake"]);
}

#[test]
fn run_works_without_a_runtime() -> Result<()> {
    let app = app();
    let lifetime = app.lifetime().clone();
    let _registration = lifetime.application_started().register(move || lifetime.stop_application());
    app.run()
}

#[tokio::test]
async fn the_connection_decides_the_scheme() {
    let app = app();
    app.map_get("/x", |context: HttpContext| {
        let request = context.request();
        format!("{} {} {}{}", request.scheme(), request.host(), request.path(), request.query_string())
    });
    app.map_get("~/root", || "root");
    let url = start(&app).await;
    let text = raw(&url, "GET https://evil:1/x?a=b HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n").await;
    assert!(text.ends_with("http evil:1 /x?a=b"), "{text}");
    assert_eq!(client().get_string_async(format!("{url}/root")).await.unwrap(), "root");
}

#[tokio::test]
async fn slow_clients_get_the_whole_response_and_stuck_ones_are_dropped() {
    const SIZE: usize = 48 * 1024 * 1024;
    let mut builder = builder();
    builder.web_host().configure_kestrel(|options| {
        options.limits.keep_alive_timeout = Duration::from_millis(600);
        options.limits.request_headers_timeout = Duration::from_millis(600);
    });
    let app = builder.build().unwrap();
    app.map_get("/", || Results::bytes(vec![b'x'; SIZE], "text/plain"));
    let url = start(&app).await;

    let started = Instant::now();
    let mut slow = connect(&url).await;
    slow.write_all(b"GET / HTTP/1.1\r\nHost: a\r\n\r\n").await.unwrap();
    read_until(&mut slow, "\r\n\r\n").await;
    let mut part = vec![0; SIZE / 16];
    for _ in 0..16 {
        sleep(Duration::from_millis(75)).await;
        slow.read_exact(&mut part).await.unwrap();
    }
    assert!(started.elapsed() > Duration::from_millis(1100), "longer than the timeout");

    let mut stuck = connect(&url).await;
    stuck.write_all(b"GET / HTTP/1.1\r\nHost: a\r\n\r\n").await.unwrap();
    sleep(Duration::from_millis(1500)).await;
    let mut rest = Vec::new();
    let _ = timeout(Duration::from_secs(10), stuck.read_to_end(&mut rest)).await.expect("closed");
    // Windows takes a single write of any size, so all of it was sent there.
    assert!(rest.len() < SIZE || cfg!(windows), "{}", rest.len());
}

#[tokio::test]
async fn a_client_that_stops_reading_a_stream_is_dropped() {
    let mut builder = builder();
    builder.web_host().configure_kestrel(|options| {
        options.limits.keep_alive_timeout = Duration::from_millis(300);
    });
    let app = builder.build().unwrap();
    let ended = Arc::new(Notify::new());
    let end = ended.clone();
    app.map_get("/", move |context: HttpContext| {
        let end = end.clone();
        async move {
            let aborted = context.request_aborted();
            while !aborted.is_cancellation_requested() {
                context.response().write_bytes_async(vec![b'x'; 1024 * 1024]).await?;
            }
            end.notify_one();
            Ok::<_, Exception>(())
        }
    });
    let url = start(&app).await;
    let mut stuck = connect(&url).await;
    stuck.write_all(b"GET / HTTP/1.1\r\nHost: a\r\n\r\n").await.unwrap();
    timeout(Duration::from_secs(10), ended.notified()).await.expect("the client is given up on");
}

#[tokio::test]
async fn timeouts_can_be_turned_off() {
    let mut builder = builder();
    builder.web_host().configure_kestrel(|options| {
        options.limits.keep_alive_timeout = Duration::MAX;
        options.limits.request_headers_timeout = Duration::MAX;
    });
    let app = builder.build().unwrap();
    app.map_get("/", || "ok");
    let url = start(&app).await;
    assert_eq!(client().get_string_async(url).await.unwrap(), "ok");
}

#[tokio::test]
async fn a_failed_start_cannot_be_retried_without_its_middleware() {
    struct Missing;
    #[derive(Injectable)]
    struct Check {
        _missing: Arc<Missing>,
    }
    impl IMiddleware for Check {
        async fn invoke_async(self: Arc<Self>, context: HttpContext, next: RequestDelegate) -> Result<()> {
            next.invoke(context).await
        }
    }
    let app = app();
    app.use_middleware::<Check>();
    app.map_get("/", || "unchecked");
    let first = app.start_async().await.unwrap_err();
    let second = app.start_async().await.unwrap_err();
    assert_eq!(first.message(), second.message());
}

#[tokio::test]
async fn web_root_and_health_checks() {
    let content_root = tempfile::tempdir().unwrap();
    std::fs::create_dir(content_root.path().join("wwwroot")).unwrap();
    // More than the socket buffers hold, so sending has to wait.
    let video: Vec<u8> = (0..5_000_000u32).map(|i| (i % 249) as u8).collect();
    std::fs::write(content_root.path().join("wwwroot/index.html"), "<p>home").unwrap();
    std::fs::write(content_root.path().join("wwwroot/video.mp4"), &video).unwrap();
    std::fs::write(content_root.path().join("secret.txt"), "secret").unwrap();
    let build = |options: WebApplicationOptions, web_root: Option<&str>| {
        let mut builder = WebApplication::create_builder_with_options(WebApplicationOptions {
            content_root_path: Some(content_root.path().into()),
            ..options
        });
        builder.logging().clear_providers();
        let web_host = builder.web_host().configure_kestrel(|options| {
            options.listen(Ipv4Addr::LOCALHOST, 0);
        });
        if let Some(path) = web_root {
            web_host.use_web_root(path);
        }
        builder.services.add_health_checks().add_check("self", HealthCheckResult::healthy);
        builder.build().unwrap()
    };
    let app = build(WebApplicationOptions::default(), None);
    assert_eq!(app.environment().web_root_path(), Some(&*content_root.path().join("wwwroot")));
    assert_eq!(app.environment().content_root_path(), content_root.path());
    app.use_file_server();
    app.map_health_checks("/healthz");
    let url = start(&app).await;
    let client = client();
    assert_eq!(client.get_string_async(format!("{url}/")).await.unwrap(), "<p>home");
    assert_eq!(client.get_string_async(format!("{url}/healthz")).await.unwrap(), "Healthy");
    assert!(client.get_byte_array_async(format!("{url}/video.mp4")).await.unwrap() == video);
    for path in ["/../secret.txt", "/%2e%2e/secret.txt", "/..%2fsecret.txt", "/..\\secret.txt", "//secret.txt"] {
        let text = raw(&url, &format!("GET {path} HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n")).await;
        assert!(text.starts_with("HTTP/1.1 40") && !text.contains("secret"), "{path}: {text}");
    }
    app.stop_async().await.unwrap();

    // A web root that is asked for is created.
    let args = vec!["--webroot".to_owned(), "public".to_owned()];
    let app = build(WebApplicationOptions { args, ..Default::default() }, None);
    assert_eq!(app.environment().web_root_path(), Some(&*content_root.path().join("public")));
    assert!(content_root.path().join("public").is_dir());
    let app = build(WebApplicationOptions { web_root_path: Some("a/b".into()), ..Default::default() }, None);
    assert_eq!(app.environment().web_root_path(), Some(&*content_root.path().join("a/b")));
    let app = build(WebApplicationOptions::default(), Some("c"));
    assert_eq!(app.environment().web_root_path(), Some(&*content_root.path().join("c")));
    // Without one, static files serve nothing.
    let empty = tempfile::tempdir().unwrap();
    let mut builder = WebApplication::create_builder_with_options(WebApplicationOptions {
        content_root_path: Some(empty.path().into()),
        ..Default::default()
    });
    builder.logging().clear_providers();
    let app = builder.build().unwrap();
    assert_eq!(app.environment().web_root_path(), None);
}

#[tokio::test]
async fn development_explains_errors() {
    for (environment, detailed) in [("Development", true), ("Production", false)] {
        let mut builder = WebApplication::create_builder_with_options(WebApplicationOptions {
            environment_name: Some(environment.into()),
            ..Default::default()
        });
        builder.logging().clear_providers();
        builder.web_host().configure_kestrel(|options| {
            options.listen(Ipv4Addr::LOCALHOST, 0);
        });
        let app = builder.build().unwrap();
        app.map_get("/todos/{id}", |FromRoute(id): FromRoute<u32>| async move {
            Err::<String, _>(Exception::invalid_operation(format!("no todo {id}")))
        });
        let url = start(&app).await;
        for (path, status, reason) in [("/todos/7", "500", "no todo 7"), ("/todos/x", "400", "Failed to bind")] {
            let request = format!("GET {path} HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n");
            let text = raw(&url, &request).await;
            assert!(text.starts_with(&format!("HTTP/1.1 {status}")), "{text}");
            assert_eq!(text.contains(reason), detailed, "{text}");
        }
        app.stop_async().await.unwrap();
    }
}
