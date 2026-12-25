//! `TestServer` and its clients. What they do was compared with ASP.NET
//! Core 10.

use bytes::Bytes;
use rustnet_aspnetcore::*;
use rustnet_aspnetcore_test_host::*;
use rustnet_net_http::{
    HttpClient, HttpCompletionOption, HttpContent, HttpMethod, HttpRequestMessage, StreamContent, StringContent,
};
use rustnet_system::{Exception, ExceptionKind, Result, Version};
use rustnet_threading::CancellationTokenSource;
use rustnet_uri::Uri;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;
use tokio::sync::Notify;
use tokio::time::timeout;

fn build(options: TestServerOptions) -> WebApplication {
    let mut builder = WebApplication::create_builder();
    builder.logging().clear_providers();
    builder.web_host().use_test_server_with(options);
    builder.build().unwrap()
}

fn app() -> WebApplication {
    build(TestServerOptions::default())
}

/// Starts `app` and returns a client for it.
async fn start(app: &WebApplication) -> HttpClient {
    app.start_async().await.unwrap();
    app.get_test_client().unwrap()
}

/// An application that answers with what it sees of the request.
fn echo(options: TestServerOptions) -> WebApplication {
    let app = build(options);
    app.run_terminal(|context| async move {
        let request = context.request();
        assert_eq!(context.connection().is_https, request.is_https());
        let mut lines = vec![
            format!("{} {} {}", request.method(), request.scheme(), request.protocol()),
            format!("base={} path={} query={}", request.path_base(), request.path(), request.query_string()),
        ];
        let mut headers = request.headers().to_vec();
        headers.sort();
        lines.extend(headers.iter().map(|(name, value)| format!("{name}: {value}")));
        lines.push(request.read_body_as_string_async().await?);
        context.response().write_async(lines.join("\n")).await
    });
    app
}

/// Fails the test rather than hang.
async fn soon<T>(future: impl Future<Output = T>) -> T {
    timeout(Duration::from_secs(20), future).await.expect("it takes too long")
}

#[tokio::test]
async fn opens_no_port_and_ignores_urls() {
    let app = app();
    app.urls().add("http://127.0.0.1:1");
    app.map_get("/", || "Hello World!");
    let client = start(&app).await;
    assert_eq!(client.get_string_async("/").await.unwrap(), "Hello World!");
    assert!(app.services().get_required_service::<dyn IServer>().unwrap().addresses().is_empty());
    assert_eq!(client.base_address().unwrap().to_string(), "http://localhost/");
    assert_eq!(client.timeout().total_seconds(), 200.0);
    app.stop_async().await.unwrap();
}

#[tokio::test]
async fn adds_no_headers_of_a_server() {
    let app = app();
    app.map_get("/", || "text");
    let client = start(&app).await;
    let response = client.get_async("/").await.unwrap();
    assert_eq!(response.version, Version::new(1, 1).unwrap());
    assert_eq!(response.reason_phrase(), Some("OK"));
    assert_eq!(response.headers.to_string(), "");
    assert_eq!(response.request_message.unwrap().request_uri.unwrap().to_string(), "http://localhost/");
}

#[tokio::test]
async fn needs_a_running_application() {
    let app = app();
    app.map_get("/", || "ok");
    let server = app.get_test_server().unwrap();
    let client = server.create_client();
    let error = client.get_async("/").await.unwrap_err();
    assert_eq!(error.kind(), &ExceptionKind::InvalidOperationException);
    assert_eq!(error.message(), "The server has not been started or no web application was configured.");
    assert!(server.send_async(|_| {}).await.is_err());

    app.start_async().await.unwrap();
    assert_eq!(client.get_string_async("/").await.unwrap(), "ok");

    app.stop_async().await.unwrap();
    let error = client.get_async("/").await.unwrap_err();
    assert_eq!(error.kind(), &ExceptionKind::ObjectDisposedException);
}

#[tokio::test]
async fn get_test_server_needs_use_test_server() {
    let app = WebApplication::create().unwrap();
    assert_eq!(app.get_test_server().unwrap_err().kind(), &ExceptionKind::InvalidOperationException);
}

#[tokio::test]
async fn exceptions_come_out_of_the_client() {
    let app = app();
    app.map_get("/throws", || async { Err::<(), _>(Exception::invalid_operation("Boom.")) });
    app.map_get("/panics", || async {
        if true {
            panic!("Bang.");
        }
    });
    app.map_get("/other", |context: HttpContext| async move {
        context.response().set_status_code(202)?;
        context.response().start_async().await?;
        Err::<(), _>(Exception::argument("id", "Started."))
    });
    let client = start(&app).await;
    let error = client.get_async("/throws").await.unwrap_err();
    assert_eq!((error.kind(), error.message()), (&ExceptionKind::InvalidOperationException, "Boom.".into()));
    assert!(client.get_async("/panics").await.unwrap_err().message().contains("Bang."));
    // Nothing of the body had been written yet.
    let error = client.get_async("/other").await.unwrap_err();
    assert!(error.is(&ExceptionKind::ArgumentException), "{error:?}");
    // The server is still fine.
    assert!(client.get_async("/throws").await.is_err());
}

#[tokio::test]
async fn an_exception_after_part_of_the_body_ends_the_body() {
    let app = app();
    app.run_terminal(|context| async move {
        context.response().write_async("partial").await?;
        context.response().flush_async().await?;
        if context.request().path().value() == "/late" {
            tokio::task::yield_now().await;
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        Err(Exception::invalid_operation("Late."))
    });
    let client = start(&app).await;
    for path in ["/", "/late"] {
        let mut response = client.get_with_option_async(path, HttpCompletionOption::ResponseHeadersRead).await.unwrap();
        assert_eq!(response.status_code.value(), 200);
        let mut stream = response.content.read_as_stream_async().await.unwrap();
        assert_eq!(stream.next_chunk().await.unwrap().unwrap(), "partial");
        let error = stream.next_chunk().await.unwrap_err();
        assert_eq!(error.get_base_exception().message(), "Late.", "{error:?}");

        let error = client.get_async(path).await.unwrap_err();
        assert!(error.is(&ExceptionKind::HttpRequestException), "{error:?}");
        assert_eq!(error.message(), "Error while copying content to a stream.");
        assert!(error.inner_exception().unwrap().is(&ExceptionKind::IOException));
        assert_eq!(error.get_base_exception().kind(), &ExceptionKind::InvalidOperationException);
    }
}

#[tokio::test]
async fn a_body_shorter_than_its_content_length_fails() {
    let app = app();
    app.run_terminal(|context| async move {
        context.response().set_content_length(Some(10))?;
        context.response().write_async("short").await
    });
    let client = start(&app).await;
    assert!(client.get_async("/").await.is_err());
}

#[tokio::test]
async fn the_application_sees_the_request_as_from_a_connection() {
    let app = echo(TestServerOptions::default());
    let client = start(&app).await;
    let text = client.get_string_async("/a%20b/%C3%A9?q=1%202&r").await.unwrap();
    assert_eq!(text, "GET http HTTP/1.1\nbase= path=/a b/é query=?q=1%202&r\nhost: localhost\n");

    // Any host will do.
    let text = client.get_string_async("https://shop.example:8443/x").await.unwrap();
    assert_eq!(text, "GET https HTTP/1.1\nbase= path=/x query=\nhost: shop.example:8443\n");
    let text = client.get_string_async("https://[::1]:443/").await.unwrap();
    assert!(text.contains("\nhost: [::1]\n"), "{text}");

    let mut request = HttpRequestMessage::with_uri(HttpMethod::GET, "/").unwrap();
    request.headers.set_host(Some("other")).unwrap();
    request.version = Version::new(2, 0).unwrap();
    let mut response = client.send_async(request).await.unwrap();
    assert_eq!(response.version, Version::new(2, 0).unwrap());
    let text = response.content.read_as_string_async().await.unwrap();
    assert_eq!(text, "GET http HTTP/2\nbase= path=/ query=\nhost: other\n");
}

#[tokio::test]
async fn request_bodies_have_the_headers_a_client_would_send() {
    let app = echo(TestServerOptions::default());
    let client = start(&app).await;
    let read = |request: HttpRequestMessage| async {
        let mut response = client.send_async(request).await.unwrap();
        response.content.read_as_string_async().await.unwrap()
    };
    let post = |content: Option<HttpContent>| {
        let mut request = HttpRequestMessage::with_uri(HttpMethod::POST, "/").unwrap();
        request.content = content;
        request
    };

    let text = read(post(Some(StringContent::new("abc").into()))).await;
    assert!(
        text.ends_with("content-length: 3\ncontent-type: text/plain; charset=utf-8\nhost: localhost\nabc"),
        "{text}"
    );
    assert!(read(post(None)).await.ends_with("query=\nhost: localhost\n"));

    let stream = StreamContent::new(std::io::Cursor::new(b"streamed".to_vec()));
    let text = read(post(Some(stream.into()))).await;
    assert!(text.ends_with("query=\nhost: localhost\ntransfer-encoding: chunked\nstreamed"), "{text}");

    let mut request = post(Some(StringContent::new("abc").into()));
    request.headers.set_transfer_encoding_chunked(Some(true));
    let text = read(request).await;
    assert!(text.contains("transfer-encoding: chunked") && !text.contains("content-length"), "{text}");
    assert!(text.ends_with("abc"));
}

#[tokio::test]
async fn responses_without_a_body() {
    let app = app();
    app.map_get("/none", Results::no_content);
    app.map_methods("/head", ["HEAD"], |context: HttpContext| async move {
        context.response().set_content_length(Some(5))?;
        context.response().write_async("12345").await
    });
    let client = start(&app).await;
    let mut response = client.get_async("/none").await.unwrap();
    assert_eq!(response.status_code.value(), 204);
    assert_eq!(response.content.read_as_string_async().await.unwrap(), "");

    let request = HttpRequestMessage::with_uri(HttpMethod::HEAD, "/head").unwrap();
    let mut response = client.send_async(request).await.unwrap();
    assert_eq!(response.content.headers.content_length(), Some(5));
    assert_eq!(response.content.read_as_string_async().await.unwrap(), "");
}

#[tokio::test]
async fn bodies_stream_both_ways() {
    let app = app();
    app.run_terminal(|context| async move {
        let mut body = context.request().body();
        while let Some(chunk) = body.read_async().await? {
            context.response().write_bytes_async(chunk.to_ascii_uppercase()).await?;
            context.response().flush_async().await?;
        }
        Ok(())
    });
    let client = start(&app).await;
    let (sender, mut receiver) = tokio::sync::mpsc::channel::<Bytes>(1);
    let stream = futures_core_stream(move |cx| receiver.poll_recv(cx).map(|chunk| chunk.map(Ok)));
    let send = async {
        sender.send("one".into()).await.unwrap();
        let mut request = HttpRequestMessage::with_uri(HttpMethod::POST, "/").unwrap();
        request.content = Some(StreamContent::from_stream(stream).into());
        let mut response =
            client.send_with_option_async(request, HttpCompletionOption::ResponseHeadersRead).await.unwrap();
        let mut body = response.content.read_as_stream_async().await.unwrap();
        assert_eq!(body.next_chunk().await.unwrap().unwrap(), "ONE");
        // The response arrives while the request is still being sent.
        sender.send("two".into()).await.unwrap();
        assert_eq!(body.next_chunk().await.unwrap().unwrap(), "TWO");
        drop(sender);
        assert_eq!(body.next_chunk().await.unwrap(), None);
    };
    soon(send).await;
}

/// `futures::stream::poll_fn`
fn futures_core_stream<F>(poll: F) -> impl futures_core::Stream<Item = Result<Bytes>> + Send + 'static
where
    F: FnMut(&mut std::task::Context<'_>) -> std::task::Poll<Option<Result<Bytes>>> + Send + Unpin + 'static,
{
    struct PollFn<F>(F);
    impl<F> futures_core::Stream for PollFn<F>
    where
        F: FnMut(&mut std::task::Context<'_>) -> std::task::Poll<Option<Result<Bytes>>> + Unpin,
    {
        type Item = Result<Bytes>;
        fn poll_next(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Option<Self::Item>> {
            (self.0)(cx)
        }
    }
    PollFn(poll)
}

#[tokio::test]
async fn a_large_body_arrives_whole() {
    let app = app();
    app.run_terminal(|context| async move {
        for number in 0..64_u8 {
            context.response().write_bytes_async(vec![number; 16 * 1024]).await?;
        }
        Ok(())
    });
    let client = start(&app).await;
    let bytes = soon(client.get_byte_array_async("/")).await.unwrap();
    assert_eq!(bytes.len(), 64 * 16 * 1024);
    assert!(bytes.iter().enumerate().all(|(index, byte)| usize::from(*byte) == index / (16 * 1024)));
}

#[tokio::test]
async fn a_client_that_leaves_aborts_the_request() {
    let app = app();
    let (arrived, aborted) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    let seen = (arrived.clone(), aborted.clone());
    app.run_terminal(move |context| {
        let (arrived, aborted) = seen.clone();
        async move {
            let token = context.request_aborted();
            if context.request().path().value() == "/stream" {
                context.response().write_async("start").await?;
                context.response().flush_async().await?;
            }
            arrived.notify_one();
            token.when_canceled().await;
            aborted.notify_one();
            Ok(())
        }
    });
    let client = start(&app).await;

    // Canceled while waiting for the response.
    let source = CancellationTokenSource::new();
    let token = source.token();
    let (result, ()) = tokio::join!(client.get_with_token_async("/", &token), async {
        arrived.notified().await;
        source.cancel();
    });
    assert!(result.unwrap_err().is(&ExceptionKind::OperationCanceledException));
    soon(aborted.notified()).await;

    // The future is dropped.
    tokio::select! {
        _ = client.get_async("/") => unreachable!(),
        () = arrived.notified() => {}
    }
    soon(aborted.notified()).await;

    // The response is dropped before its body has ended.
    let response = client.get_with_option_async("/stream", HttpCompletionOption::ResponseHeadersRead).await.unwrap();
    arrived.notified().await;
    drop(response);
    soon(aborted.notified()).await;
}

#[tokio::test(start_paused = true)]
async fn timeouts_pass_at_once_under_a_paused_clock() {
    let app = app();
    app.map_get("/", || async {
        tokio::time::sleep(Duration::from_secs(100)).await;
        "slept"
    });
    app.map_get("/forever", || async {
        tokio::time::sleep(Duration::from_secs(1000)).await;
    });
    let client = start(&app).await;
    assert_eq!(client.get_string_async("/").await.unwrap(), "slept");
    let error = client.get_async("/forever").await.unwrap_err();
    assert!(error.is(&ExceptionKind::TaskCanceledException), "{error:?}");
}

#[tokio::test]
async fn stopping_waits_for_requests() {
    let app = app();
    let (arrived, finish) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    let signals = (arrived.clone(), finish.clone());
    app.run_terminal(move |context| {
        let (arrived, finish) = signals.clone();
        async move {
            arrived.notify_one();
            finish.notified().await;
            context.response().write_async("finished").await
        }
    });
    let client = start(&app).await;
    let request = async {
        let text = client.get_string_async("/").await;
        assert_eq!(text.unwrap(), "finished");
    };
    let stop = async {
        arrived.notified().await;
        let stopped = AtomicBool::new(false);
        tokio::join!(
            async {
                app.stop_async().await.unwrap();
                stopped.store(true, Ordering::SeqCst);
            },
            async {
                tokio::time::sleep(Duration::from_millis(50)).await;
                assert!(!stopped.load(Ordering::SeqCst));
                finish.notify_one();
            }
        );
    };
    soon(async { tokio::join!(request, stop) }).await;
}

#[tokio::test]
async fn the_base_address_mounts_the_application() {
    let app = echo(TestServerOptions { base_address: Uri::new("https://example.com/my%20app/").unwrap() });
    let client = start(&app).await;
    let text = client.get_string_async("orders?x").await.unwrap();
    assert_eq!(text, "GET https HTTP/1.1\nbase=/my app path=/orders query=?x\nhost: example.com\n");
    // Not below it.
    let text = client.get_string_async("/elsewhere").await.unwrap();
    assert!(text.contains("base= path=/elsewhere"), "{text}");

    let server = app.get_test_server().unwrap();
    assert_eq!(server.base_address().to_string(), "https://example.com/my app/");
    let (context, mut body) = server.send_async(|_| {}).await.unwrap();
    assert_eq!(context.request().path_base().value(), "/my app");
    let text = String::from_utf8(body.read_to_end_async().await.unwrap()).unwrap();
    assert!(text.starts_with("GET https HTTP/1.1\nbase=/my app path=/ query=\nhost: example.com"), "{text}");
}

#[tokio::test]
async fn handlers_can_change_the_context() {
    let app = app();
    app.run_terminal(|context| async move {
        let address = context.connection().remote_endpoint.map(|endpoint| endpoint.to_string());
        let name = context.user().name().map(str::to_owned);
        context.response().write_async(format!("{address:?} {name:?}")).await
    });
    let plain = start(&app).await;
    assert_eq!(plain.get_string_async("/").await.unwrap(), "None None");

    let handler = app.get_test_server().unwrap().create_handler_with(|context| {
        let remote_endpoint = Some(([203, 0, 113, 7], 5000).into());
        context.set_connection(ConnectionInfo { remote_endpoint, ..Default::default() });
        context.set_user(ClaimsPrincipal::from(ClaimsIdentity::new([Claim::new(ClaimTypes::NAME, "Ada")], "test")));
    });
    let client = HttpClient::with_handler(handler);
    let text = client.get_string_async("http://localhost/").await.unwrap();
    assert_eq!(text, "Some(\"203.0.113.7:5000\") Some(\"Ada\")");
}

#[tokio::test]
async fn send_async_runs_a_context() {
    let app = app();
    app.map_post("/orders", |context: HttpContext| async move {
        let body = context.request().read_body_as_string_async().await?;
        context.response().set_status_code(201)?;
        context.items().set("order", body.clone());
        context.response().write_async(format!("created {body}")).await
    });
    app.map_get("/fails", || async { Err::<(), _>(Exception::invalid_operation("Boom.")) });
    app.map_get("/waits", std::future::pending::<()>);
    app.start_async().await.unwrap();
    let server = app.get_test_server().unwrap();
    let (context, mut body) = server
        .send_async(|context| {
            context.request().set_method(HttpMethod::POST.as_http().clone());
            context.request().set_path("/orders");
            context.request().set_body("7");
        })
        .await
        .unwrap();
    assert_eq!(context.response().status_code(), 201);
    assert_eq!(*context.items().get::<String>("order").unwrap(), "7");
    assert_eq!(body.read_to_end_async().await.unwrap(), b"created 7");

    let error = server.send_async(|context| context.request().set_path("/fails")).await.unwrap_err();
    assert_eq!(error.message(), "Boom.");

    let source = CancellationTokenSource::new();
    let token = source.token();
    let waiting = server.send_with_token_async(|context| context.request().set_path("/waits"), &token);
    let (result, ()) = tokio::join!(waiting, async { source.cancel() });
    assert!(result.unwrap_err().is(&ExceptionKind::OperationCanceledException));
}

#[tokio::test]
async fn request_builder() {
    let app = echo(TestServerOptions::default());
    app.start_async().await.unwrap();
    let server = app.get_test_server().unwrap();
    let read = |mut response: rustnet_net_http::HttpResponseMessage| async move {
        response.content.read_as_string_async().await.unwrap()
    };
    let text = read(server.create_request("/x?y=1").add_header("X-Key", "k").get_async().await.unwrap()).await;
    assert_eq!(text, "GET http HTTP/1.1\nbase= path=/x query=?y=1\nhost: localhost\nx-key: k\n");
    let request = server.create_request("/").and(|request| request.content = Some(StringContent::new("hi").into()));
    let text = read(request.post_async().await.unwrap()).await;
    assert!(text.starts_with("POST ") && text.ends_with("\nhi"), "{text}");
    // A header of the content makes one.
    let request = server.create_request("/").add_header("Content-Type", "application/json");
    let text = read(request.send_async("DELETE").await.unwrap()).await;
    assert!(
        text.starts_with("DELETE ") && text.contains("content-length: 0\ncontent-type: application/json"),
        "{text}"
    );
    assert!(server.create_request("/").send_async("no method").await.is_err());
    for (name, value) in [("X Key", "secret"), ("X-Key", "two\nlines"), ("Content-Type", "a\r\nb")] {
        let error = server.create_request("/").add_header(name, value).get_async().await.unwrap_err();
        assert!(error.is(&ExceptionKind::ArgumentException), "{error:?}");
    }
    assert!(server.create_request("http://").get_async().await.is_err());
}

#[tokio::test]
async fn middleware_that_handles_errors_still_does() {
    let app = app();
    app.use_exception_handler_with_path("/error");
    app.map_get("/error", || "handled");
    app.map_get("/", || async { Err::<(), _>(Exception::invalid_operation("Boom.")) });
    let client = start(&app).await;
    let mut response = client.get_async("/").await.unwrap();
    assert_eq!(response.status_code.value(), 500);
    assert_eq!(response.content.read_as_string_async().await.unwrap(), "handled");
}

#[tokio::test]
async fn sends_many_requests_at_once() {
    let app = app();
    let count = Arc::new(AtomicUsize::new(0));
    let requests = count.clone();
    app.map_get("/{id}", move |FromRoute(id): FromRoute<u32>| {
        requests.fetch_add(1, Ordering::SeqCst);
        async move {
            tokio::task::yield_now().await;
            id.to_string()
        }
    });
    let client = Arc::new(start(&app).await);
    let tasks: Vec<_> = (0..200)
        .map(|id| {
            let client = client.clone();
            tokio::spawn(async move { (id, client.get_string_async(format!("/{id}")).await.unwrap()) })
        })
        .collect();
    for task in tasks {
        let (id, text) = task.await.unwrap();
        assert_eq!(text, id.to_string());
    }
    assert_eq!(count.load(Ordering::SeqCst), 200);
}

/// Counts its instances.
struct Counted(Arc<AtomicUsize>);

impl Drop for Counted {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

#[tokio::test]
async fn an_application_is_released_whether_or_not_it_was_stopped() {
    for stop in [true, false] {
        let alive = Arc::new(AtomicUsize::new(0));
        let instances = alive.clone();
        let mut builder = WebApplication::create_builder();
        builder.logging().clear_providers();
        builder.web_host().use_test_server();
        builder.services.add_singleton_factory::<Counted, _>(move |_| {
            instances.fetch_add(1, Ordering::SeqCst);
            Ok(Arc::new(Counted(instances.clone())))
        });
        let app = builder.build().unwrap();
        app.map_get("/", |counted: Arc<Counted>| async move { counted.0.load(Ordering::SeqCst).to_string() });
        let client = start(&app).await;
        assert_eq!(client.get_string_async("/").await.unwrap(), "1");
        assert_eq!(alive.load(Ordering::SeqCst), 1);
        if stop {
            app.stop_async().await.unwrap();
        }
        drop(app);
        soon(async {
            while alive.load(Ordering::SeqCst) != 0 {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await;
        // The client is still there, but has nothing to call.
        assert!(client.get_async("/").await.unwrap_err().is(&ExceptionKind::ObjectDisposedException));
    }
}

#[test]
fn a_client_may_be_on_another_runtime() -> Result<()> {
    let runtime = || tokio::runtime::Runtime::new();
    let (first, second) = (runtime()?, runtime()?);
    let app = app();
    app.map_get("/", || async {
        tokio::time::sleep(Duration::from_millis(5)).await;
        "ok"
    });
    let client = first.block_on(start(&app));
    assert_eq!(second.block_on(client.get_string_async("/"))?, "ok");
    drop(second);
    assert_eq!(runtime()?.block_on(client.get_string_async("/"))?, "ok");
    first.block_on(app.stop_async())
}

#[tokio::test]
async fn an_application_goes_on_while_the_client_does_not_read() {
    let app = app();
    let written = Arc::new(AtomicUsize::new(0));
    let count = written.clone();
    app.run_terminal(move |context| {
        let count = count.clone();
        async move {
            for _ in 0..10 {
                context.response().write_async("x").await?;
                context.response().flush_async().await?;
                tokio::time::sleep(Duration::from_millis(1)).await;
                count.fetch_add(1, Ordering::SeqCst);
            }
            Ok(())
        }
    });
    let client = start(&app).await;
    let mut response = client.get_with_option_async("/", HttpCompletionOption::ResponseHeadersRead).await.unwrap();
    soon(async {
        while written.load(Ordering::SeqCst) < 10 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await;
    assert_eq!(response.content.read_as_string_async().await.unwrap(), "xxxxxxxxxx");
}

#[tokio::test]
async fn an_unread_body_does_not_fill_the_memory() {
    let app = app();
    let written = Arc::new(AtomicUsize::new(0));
    let count = written.clone();
    app.run_terminal(move |context| {
        let count = count.clone();
        async move {
            for _ in 0..200 {
                context.response().write_bytes_async(vec![0; 8 * 1024]).await?;
                count.fetch_add(1, Ordering::SeqCst);
            }
            Ok(())
        }
    });
    let client = start(&app).await;
    let mut response = client.get_with_option_async("/", HttpCompletionOption::ResponseHeadersRead).await.unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(written.load(Ordering::SeqCst) < 60);
    assert_eq!(soon(response.content.read_as_byte_array_async()).await.unwrap().len(), 200 * 8 * 1024);
}

#[tokio::test]
async fn a_context_can_become_a_head_request_and_back() {
    let app = app();
    app.run_terminal(|context| async move {
        for _ in 0..4 {
            context.response().write_bytes_async(vec![b'x'; 100_000]).await?;
        }
        Ok(())
    });
    app.start_async().await.unwrap();
    let server = app.get_test_server().unwrap();
    let head = server.send_async(|context| context.request().set_method(HttpMethod::HEAD.as_http().clone()));
    let (context, mut body) = soon(head).await.unwrap();
    assert_eq!(context.response().status_code(), 200);
    assert_eq!(body.read_to_end_async().await.unwrap(), b"");

    let handler = server.create_handler_with(|context| context.request().set_method(HttpMethod::GET.as_http().clone()));
    let request = HttpRequestMessage::with_uri(HttpMethod::HEAD, "http://localhost/").unwrap();
    assert!(soon(HttpClient::with_handler(handler).send_async(request)).await.is_ok());
}

#[tokio::test]
async fn empty_content_is_no_body() {
    let app = app();
    app.run_terminal(|context| async move {
        let request = context.request();
        let text = format!("{} {:?}", request.body().can_have_body(), request.content_length());
        context.response().write_async(text).await
    });
    let client = start(&app).await;
    for (content, expected) in [("", "false Some(0)"), ("x", "true Some(1)")] {
        let mut response = client.post_async("/", StringContent::new(content)).await.unwrap();
        assert_eq!(response.content.read_as_string_async().await.unwrap(), expected);
    }
}
