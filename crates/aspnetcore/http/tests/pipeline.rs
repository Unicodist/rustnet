//! Middleware, responses and their streaming, without a server.

use bytes::Bytes;
use http_body::Body;
use http_body_util::BodyExt;
use rustnet_aspnetcore_http::*;
use rustnet_extensions_dependency_injection::*;
use rustnet_extensions_logging_abstractions::NullLoggerFactory;
use rustnet_system::{Exception, ExceptionKind, Result};
use std::future::poll_fn;
use std::pin::Pin;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::oneshot;

struct Running {
    app: HostingApplication,
    _services: ServiceProvider,
}

fn start_with(services: ServiceCollection, configure: impl FnOnce(&ApplicationBuilder)) -> Running {
    let services = services.build_service_provider().unwrap();
    let builder = ApplicationBuilder::new();
    configure(&builder);
    let pipeline = builder.build(&services).unwrap();
    let scopes = services.get_required_service::<dyn IServiceScopeFactory>().unwrap();
    Running { app: HostingApplication::new(pipeline, scopes, &NullLoggerFactory), _services: services }
}

fn start(configure: impl FnOnce(&ApplicationBuilder)) -> Running {
    start_with(ServiceCollection::new(), configure)
}

impl Running {
    fn process(&self, method: &str, uri: &str) -> ProcessRequest {
        let request = http::Request::builder().method(method).uri(uri).body(RequestBody::empty()).unwrap();
        self.app.process_request(request, Arc::default(), 1)
    }

    async fn send(&self, method: &str, uri: &str) -> (http::response::Parts, String) {
        let (parts, body) = self.process(method, uri).await.unwrap().into_parts();
        (parts, String::from_utf8(body.collect().await.unwrap().to_bytes().to_vec()).unwrap())
    }

    async fn get(&self, uri: &str) -> String {
        let (parts, body) = self.send("GET", uri).await;
        format!("{} {body}", parts.status.as_u16()).trim_end().to_owned()
    }
}

#[tokio::test]
async fn middleware_runs_in_order_and_can_stop() {
    let app = start(|app| {
        for name in ["a", "b"] {
            app.use_(move |context, next| async move {
                context.response().headers().append("X-Order", name)?;
                if context.request().path() == "/stop" {
                    return context.response().write_async("stopped").await;
                }
                next.invoke(context).await
            });
        }
        app.run_terminal(|context| async move { context.response().write_async("end").await });
    });
    let (parts, body) = app.send("GET", "/").await;
    let order: Vec<_> = parts.headers.get_all("x-order").iter().map(|v| v.to_str().unwrap()).collect();
    assert_eq!((order, body.as_str()), (vec!["a", "b"], "end"));
    let (parts, body) = app.send("GET", "/stop").await;
    assert_eq!((parts.headers.get_all("x-order").iter().count(), body.as_str()), (1, "stopped"));
}

#[tokio::test]
async fn branches_move_the_path() {
    let app = start(|app| {
        app.use_path_base("/base");
        app.map_branch("/Admin", |admin| {
            admin.run_terminal(|context| async move {
                let request = context.request();
                context.response().write_async(format!("{}|{}", request.path_base(), request.path())).await
            });
        });
        app.use_when(
            |context| context.request().query().contains_key("mark"),
            |branch| {
                branch.use_(|context, next| async move {
                    context.items().set("mark", 1u8);
                    next.invoke(context).await
                });
            },
        );
        app.map_when(
            |context| context.request().path() == "/when",
            |branch| {
                branch.run_terminal(|context| async move { context.response().write_async("when").await });
            },
        );
        app.run_terminal(|context| async move {
            let marked = context.items().get::<u8>("mark").is_some();
            context.response().write_async(format!("{} {marked}", context.request().path())).await
        });
    });
    assert_eq!(app.get("/base/admin/users").await, "200 /base/admin|/users");
    assert_eq!(app.get("/ADMIN").await, "200 /ADMIN|");
    assert_eq!(app.get("/administrator").await, "200 /administrator false");
    assert_eq!(app.get("/x?mark").await, "200 /x true");
    assert_eq!(app.get("/when").await, "200 when");
    assert_eq!(start(|_| {}).get("/").await, "404");
}

#[derive(Default)]
struct Counter(AtomicU32);

#[derive(Injectable)]
struct Injected {
    singleton: Arc<Counter>,
}

impl IMiddleware for Injected {
    async fn invoke_async(self: Arc<Self>, context: HttpContext, _next: RequestDelegate) -> Result<()> {
        let n = self.singleton.0.fetch_add(1, Ordering::Relaxed);
        let scoped = context.request_services().get_required_service::<Scoped>()?;
        let same = Arc::ptr_eq(&scoped, &context.request_services().get_required_service::<Scoped>()?);
        context.response().write_async(format!("{n} {same}")).await
    }
}

#[derive(Injectable)]
struct Scoped;

#[tokio::test]
async fn middleware_classes_are_injected() {
    let services = || {
        let mut services = ServiceCollection::new();
        services
            .add_singleton_instance(Arc::new(Counter::default()))
            .add_scoped::<Scoped, Scoped>()
            .add_scoped::<Injected, Injected>();
        services
    };
    let app = start_with(services(), |app| {
        app.use_middleware::<Injected>();
    });
    assert_eq!((app.get("/").await, app.get("/").await), ("200 0 true".into(), "200 1 true".into()));
    let app = start_with(services(), |app| {
        app.use_middleware_from_services::<Injected>();
    });
    assert_eq!((app.get("/").await, app.get("/").await), ("200 0 true".into(), "200 1 true".into()));
}

#[tokio::test]
async fn a_started_response_is_fixed() {
    let app = start(|app| {
        app.run_terminal(|context| async move {
            let response = context.response();
            response.on_starting({
                let context = context.clone();
                move || async move { context.response().headers().set("X-Late", "1") }
            })?;
            response.set_status_code(201)?;
            response.write_async("a").await?;
            assert!(response.has_started());
            let error = response.set_status_code(500).unwrap_err();
            assert!(error.is(&ExceptionKind::InvalidOperationException));
            assert!(response.headers().set("X", "1").is_err());
            assert!(response.on_starting(|| async { Ok(()) }).is_err());
            assert!(response.clear().is_err());
            response.write_async("b").await
        });
    });
    let (parts, body) = app.send("GET", "/").await;
    assert_eq!((parts.status.as_u16(), parts.headers["x-late"].to_str().unwrap(), body.as_str()), (201, "1", "ab"));
}

#[tokio::test]
async fn header_injection_is_refused() {
    let app = start(|app| {
        app.run_terminal(|context| async move {
            assert!(context.response().headers().set("X", "a\r\nSet-Cookie: b").is_err());
            assert!(context.response().headers().set("X\n", "a").is_err());
            assert!(context.response().redirect("/\r\nX: 1").is_err());
            Results::redirect("/caf\u{e9}?a=1").execute_async(context).await
        });
    });
    let (parts, _) = app.send("GET", "/").await;
    assert_eq!((parts.status.as_u16(), parts.headers["location"].to_str().unwrap()), (302, "/caf%C3%A9?a=1"));
}

#[tokio::test]
async fn chunks_arrive_while_the_handler_runs() {
    let (go, wait) = oneshot::channel::<()>();
    let wait = Arc::new(Mutex::new(Some(wait)));
    let app = start(move |app| {
        app.run_terminal(move |context| {
            let wait = wait.lock().unwrap().take();
            async move {
                context.response().write_async("first").await?;
                wait.unwrap().await.unwrap();
                context.response().write_async("second").await
            }
        });
    });
    let mut body = app.process("GET", "/").await.unwrap().into_body();
    let frame = body.frame().await.unwrap().unwrap();
    assert_eq!(frame.into_data().unwrap(), "first");
    assert!(!body.is_end_stream());
    go.send(()).unwrap();
    assert_eq!(body.collect().await.unwrap().to_bytes(), "second");
}

#[tokio::test]
async fn another_task_can_write_the_response() {
    let app = start(|app| {
        app.run_terminal(|context| async move {
            let writer = context.clone();
            tokio::spawn(async move {
                for _ in 0..100 {
                    writer.response().write_bytes_async(vec![b'x'; 10_000]).await.unwrap();
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap();
            Ok(())
        });
    });
    let (_, body) = app.send("GET", "/").await;
    assert_eq!(body.len(), 1_000_000);
}

#[tokio::test]
async fn a_slow_reader_holds_the_writer() {
    let written = Arc::new(AtomicU32::new(0));
    let count = written.clone();
    let app = start(move |app| {
        app.run_terminal(move |context| {
            let count = count.clone();
            async move {
                for _ in 0..64 {
                    context.response().write_bytes_async(vec![0; 16 * 1024]).await?;
                    count.fetch_add(1, Ordering::Relaxed);
                }
                Ok(())
            }
        });
    });
    let response = app.process("GET", "/").await.unwrap();
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert!(written.load(Ordering::Relaxed) < 5);
    assert_eq!(response.into_body().collect().await.unwrap().to_bytes().len(), 1024 * 1024);
}

#[tokio::test]
async fn a_lost_client_cancels_the_token_but_not_the_handler() {
    let (done, finished) = oneshot::channel::<bool>();
    let done = Arc::new(Mutex::new(Some(done)));
    let app = start(move |app| {
        app.run_terminal(move |context| {
            let done = done.lock().unwrap().take();
            async move {
                context.request_aborted().when_canceled().await;
                // Writing to nobody succeeds, and never blocks.
                let wrote = context.response().write_bytes_async(vec![0; 1 << 20]).await.is_ok();
                done.unwrap().send(wrote).unwrap();
                Ok(())
            }
        });
    });
    let mut request = app.process("GET", "/");
    poll_fn(|cx| {
        assert!(Pin::new(&mut request).poll(cx).is_pending());
        std::task::Poll::Ready(())
    })
    .await;
    drop(request);
    assert!(finished.await.unwrap());
    app.app.wait_for_detached_requests().await;
}

#[tokio::test]
async fn failures() {
    let app = start(|app| {
        app.run_terminal(|context| async move {
            match &*context.request().path() {
                "/panic" => panic!("boom"),
                "/bad" => return Err(bad_http_request_exception("no", 413)),
                "/length" => {
                    context.response().set_content_length(Some(1))?;
                    return context.response().write_async("ab").await;
                }
                "/204" => {
                    context.response().set_status_code(204)?;
                    return context.response().write_async("x").await;
                }
                "/late" => context.response().write_async("partial").await?,
                _ => context.response().headers().set("X-Gone", "1")?,
            }
            Err(Exception::new("oops"))
        });
    });
    assert_eq!(app.get("/panic").await, "500");
    assert_eq!(app.get("/bad").await, "413");
    assert_eq!(app.get("/%00").await, "400");
    let (parts, _) = app.send("GET", "/x").await;
    assert_eq!((parts.status.as_u16(), parts.headers.contains_key("x-gone")), (500, false));
    for broken in ["/late", "/length", "/204"] {
        assert!(app.process("GET", broken).await.is_err(), "{broken}");
    }
}

#[tokio::test]
async fn head_responses_have_a_length_but_no_body() {
    let app = start(|app| {
        app.run_terminal(|context| async move {
            context.response().write_async("12345").await?;
            tokio::task::yield_now().await;
            context.response().write_async("678").await
        });
    });
    let (parts, body) = app.send("HEAD", "/").await;
    assert_eq!((parts.headers["content-length"].to_str().unwrap(), body.as_str()), ("8", ""));
}

#[tokio::test]
async fn completed_callbacks_run_after_the_response() {
    let (done, finished) = oneshot::channel::<()>();
    let done = Arc::new(Mutex::new(Some(done)));
    let app = start(move |app| {
        app.run_terminal(move |context| {
            let done = done.clone();
            async move {
                context.response().on_completed(move || async move {
                    done.lock().unwrap().take().unwrap().send(()).unwrap();
                    Ok(())
                });
                Ok(())
            }
        });
    });
    assert_eq!(app.get("/").await, "200");
    finished.await.unwrap();
}

#[tokio::test]
async fn results_write_their_response() {
    async fn run(result: HttpResult) -> (u16, Option<String>, String) {
        let result = Arc::new(Mutex::new(Some(result)));
        let app = start(move |app| {
            app.run_terminal(move |context| {
                let result = result.lock().unwrap().take().unwrap();
                result.execute_async(context)
            });
        });
        let (parts, body) = app.send("GET", "/").await;
        let content_type = parts.headers.get("content-type").map(|v| v.to_str().unwrap().to_owned());
        (parts.status.as_u16(), content_type, body)
    }
    let json = Some("application/json; charset=utf-8".to_owned());
    assert_eq!(run(Results::ok(vec![1])).await, (200, json.clone(), "[1]".into()));
    assert_eq!(run(Results::ok(())).await, (200, None, "".into()));
    assert_eq!(run(Results::json(None::<u8>)).await, (200, json.clone(), "null".into()));
    assert_eq!(run(Results::not_found()).await, (404, None, "".into()));
    assert_eq!(run(Results::bad_request_with("x")).await, (400, json.clone(), "\"x\"".into()));
    assert_eq!(run(Results::created("/a", 1)).await, (201, json, "1".into()));
    assert_eq!(run(Results::no_content()).await, (204, None, "".into()));
    let text = Some("text/plain; charset=utf-8".to_owned());
    assert_eq!(run(Results::text("t")).await, (200, text, "t".into()));
    assert_eq!(run(Results::content("<p>", "text/html")).await.1.unwrap(), "text/html; charset=utf-8");
    struct Two(u8);
    impl futures_core::Stream for Two {
        type Item = Result<Bytes>;
        fn poll_next(
            mut self: Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Option<Result<Bytes>>> {
            self.0 += 1;
            std::task::Poll::Ready((self.0 <= 2).then(|| Ok(Bytes::from(vec![b'0' + self.0]))))
        }
    }
    assert_eq!(run(Results::stream(Two(0), "a/b")).await, (200, Some("a/b".into()), "12".into()));
}

/// Counts its drops, to show that a request's services are released.
struct Released(Arc<AtomicU32>);

impl Drop for Released {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

#[tokio::test]
async fn a_failed_request_releases_its_context() {
    let released = Arc::new(AtomicU32::new(0));
    let flag = released.clone();
    let app = start(move |app| {
        app.run_terminal(move |context| {
            let flag = flag.clone();
            async move {
                context.items().set("resource", Released(flag));
                let response = context.response();
                context.response().on_starting(move || async move { response.headers().set("X-A", "1") })?;
                Err(Exception::invalid_operation("no"))
            }
        });
    });
    assert_eq!(app.get("/").await, "500");
    assert_eq!(released.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn panics_in_callbacks_are_contained() {
    let completed = Arc::new(AtomicU32::new(0));
    let count = completed.clone();
    let app = start(move |app| {
        app.run_terminal(move |context| {
            let count = count.clone();
            async move {
                let response = context.response();
                if context.request().path() == "/starting" {
                    return response.on_starting(|| async { panic!("starting") });
                }
                response.on_completed(move || async move {
                    count.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                });
                // Runs first.
                response.on_completed(|| async { panic!("completed") });
                Ok(())
            }
        });
    });
    assert_eq!(app.get("/starting").await, "500");
    assert_eq!(app.get("/completed").await, "200");
    app.app.wait_for_detached_requests().await;
    assert_eq!(completed.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn content_length_must_be_met_and_json_can_be_appended_to() {
    let app = start(|app| {
        app.run_terminal(|context| async move {
            let response = context.response();
            if context.request().path() == "/lines" {
                for i in 0..2 {
                    response.write_as_json_async(&i).await?;
                    response.write_async("\n").await?;
                }
                return Ok(());
            }
            if context.request().path() == "/fixed" {
                let response = response.clone();
                context.response().on_starting(move || async move { response.set_content_length(None) })?;
            }
            if context.request().path() == "/broken" {
                let response = response.clone();
                return context.response().on_starting(move || async move { response.set_content_length(Some(5)) });
            }
            if context.request().path() == "/text" {
                response.write_async("a").await?;
                return Results::text("b").execute_async(context.clone()).await;
            }
            response.set_content_length(Some(5))
        });
    });
    assert_eq!(app.get("/fixed").await, "200");
    assert_eq!(app.get("/broken").await, "500");
    assert_eq!(app.get("/text").await, "200 ab");
    assert_eq!(app.get("/lines").await, "200 0\n1");
    assert_eq!(app.get("/short").await, "500");
    let (parts, _) = app.send("HEAD", "/short").await;
    assert_eq!((parts.status.as_u16(), parts.headers["content-length"].to_str().unwrap()), (200, "5"));
}

#[tokio::test]
async fn writes_after_the_response_do_not_wait() {
    let (sender, receiver) = oneshot::channel();
    let sender = Arc::new(Mutex::new(Some(sender)));
    let app = start(move |app| {
        app.run_terminal(move |context| {
            let sender = sender.lock().unwrap().take().unwrap();
            async move {
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                    for _ in 0..3 {
                        context.response().write_bytes_async(vec![0; 100_000]).await?;
                    }
                    let _ = sender.send(());
                    Ok::<_, Exception>(())
                });
                Ok(())
            }
        });
    });
    assert_eq!(app.get("/").await, "200");
    tokio::time::timeout(Duration::from_secs(5), receiver).await.unwrap().unwrap();
}

/// Holds everything back until it is flushed, in upper case and brackets.
#[derive(Default)]
struct Shout(Vec<u8>);

impl ResponseBodyFilter for Shout {
    fn write(&mut self, data: &[u8], _output: &mut bytes::BytesMut) -> Result<()> {
        assert!(data.len() <= 64 * 1024);
        self.0.extend(data.to_ascii_uppercase());
        Ok(())
    }
    fn flush(&mut self, output: &mut bytes::BytesMut) -> Result<()> {
        output.extend_from_slice(b"[");
        output.extend_from_slice(&std::mem::take(&mut self.0));
        output.extend_from_slice(b"]");
        Ok(())
    }
    fn finish(&mut self, output: &mut bytes::BytesMut) -> Result<()> {
        self.flush(output)?;
        output.extend_from_slice(b"!");
        Ok(())
    }
}

fn shout(app: &ApplicationBuilder) {
    app.use_(|context, next| async move {
        let response = context.response();
        response.on_starting(move || async move { context.response().set_body_filter(Shout::default()) })?;
        next.invoke(response.http_context().clone()).await
    });
}

#[tokio::test]
async fn a_filter_rewrites_the_body() {
    let app = start(|app| {
        shout(app);
        app.run_terminal(|context| async move {
            let response = context.response();
            match &*context.request().path() {
                "/length" => response.set_content_length(Some(2))?,
                "/short" => response.set_content_length(Some(9))?,
                "/long" => response.set_content_length(Some(1))?,
                "/none" => return Ok(()),
                "/fail" => return Err(Exception::new("fails")),
                _ => {}
            }
            response.write_async("a").await?;
            response.write_async("b").await
        });
    });
    for path in ["/", "/length"] {
        let (parts, body) = app.send("GET", path).await;
        assert_eq!((parts.status.as_u16(), &*body), (200, "[AB]!"), "{path}");
        assert!(!parts.headers.contains_key("content-length"));
        // Its length isn't known, as the body is not produced.
        let (parts, body) = app.send("HEAD", path).await;
        assert_eq!((parts.status.as_u16(), &*body), (200, ""));
        assert!(!parts.headers.contains_key("content-length"));
    }
    assert_eq!(app.get("/none").await, "200 []!");
    assert_eq!(app.get("/fail").await, "500");
    // The declared length is that of what the application writes.
    for path in ["/short", "/long"] {
        assert!(app.process("GET", path).await.is_err(), "{path}");
    }
}

#[tokio::test]
async fn a_filter_is_flushed_when_the_pipeline_waits() {
    let (sender, receiver) = oneshot::channel::<()>();
    let receiver = Mutex::new(Some(receiver));
    let app = start(|app| {
        shout(app);
        app.run_terminal(move |context| {
            let receiver = receiver.lock().unwrap().take().unwrap();
            async move {
                let response = context.response();
                response.write_async("a").await?;
                response.write_async("b").await?;
                receiver.await.unwrap();
                response.write_async("c").await?;
                response.flush_async().await?;
                response.flush_async().await?;
                response.write_async("d").await
            }
        });
    });
    let mut body = app.process("GET", "/").await.unwrap().into_body();
    let mut chunk = async || body.frame().await.map(|frame| frame.unwrap().into_data().unwrap());
    assert_eq!(chunk().await.unwrap(), "[AB]");
    sender.send(()).unwrap();
    let mut rest = Vec::new();
    while let Some(data) = chunk().await {
        rest.extend(data);
    }
    assert_eq!(rest, b"[C][D]!");
}

#[tokio::test]
async fn a_filter_is_gone_after_an_error() {
    let app = start(|app| {
        app.use_(|context, next| async move {
            let result = next.invoke(context.clone()).await;
            assert!(result.is_err());
            context.response().clear()?;
            context.response().write_async("sorry").await
        });
        // Runs after the filter has been set.
        app.use_(|context, next| async move {
            context.response().on_starting(|| async { Err(Exception::new("no")) })?;
            next.invoke(context).await
        });
        shout(app);
        app.run_terminal(|context| async move { context.response().write_async("a").await });
    });
    assert_eq!(app.get("/").await, "200 sorry");
}

#[tokio::test]
async fn a_large_write_goes_through_a_filter_in_pieces() {
    let app = start(|app| {
        shout(app);
        app.run_terminal(|context| async move { context.response().write_async("a".repeat(1_000_000)).await });
    });
    let (_, body) = app.send("GET", "/").await;
    assert_eq!(body.matches('A').count(), 1_000_000);
    assert!(body.ends_with("]!"));
}

#[tokio::test]
async fn large_writes_through_a_filter_do_not_mix() {
    let app = start(|app| {
        shout(app);
        app.run_terminal(|context| async move {
            let response = context.response();
            if context.request().path() == "/paused" {
                // Written once polled, whatever happens to the future.
                let mut large = Box::pin(response.write_async("a".repeat(300_000)));
                tokio::select! {
                    biased;
                    _ = &mut large => unreachable!(),
                    _ = std::future::ready(()) => {}
                }
                response.write_async("b").await?;
                drop(large);
                drop(response.write_async("never polled"));
                let mut last = Box::pin(response.write_async("c".repeat(300_000)));
                assert!(is_pending(&mut last).await);
                return Ok(());
            }
            let write = |text: &str| response.write_async(text.repeat(300_000));
            let (a, b, c) = tokio::join!(write("a"), write("b"), response.write_async("c"));
            a.and(b).and(c)
        });
    });
    for (path, expected) in
        [("/", [("A", 300_000), ("B", 300_000), ("C", 1)]), ("/paused", [("A", 300_000), ("B", 1), ("C", 300_000)])]
    {
        let (_, body) = app.send("GET", path).await;
        let letters: String = body.chars().filter(char::is_ascii_alphabetic).collect();
        assert!(letters == expected.map(|(letter, count)| letter.repeat(count)).concat(), "{path}");
    }
}

/// Polls `future` once; whether it is still pending.
async fn is_pending<F: Future + Unpin>(future: &mut F) -> bool {
    std::future::poll_fn(|cx| std::task::Poll::Ready(Pin::new(&mut *future).poll(cx).is_pending())).await
}

/// Fails, or panics, when flushed or finished.
struct Broken {
    on_flush: bool,
    panics: bool,
}

impl Broken {
    fn fail(&self) -> Result<()> {
        assert!(!self.panics, "broken");
        Err(Exception::new("broken"))
    }
}

impl ResponseBodyFilter for Broken {
    fn write(&mut self, data: &[u8], output: &mut bytes::BytesMut) -> Result<()> {
        output.extend_from_slice(data);
        Ok(())
    }
    fn flush(&mut self, _output: &mut bytes::BytesMut) -> Result<()> {
        if self.on_flush { self.fail() } else { Ok(()) }
    }
    fn finish(&mut self, _output: &mut bytes::BytesMut) -> Result<()> {
        self.fail()
    }
}

#[tokio::test]
async fn a_filter_that_fails_breaks_the_response_off() {
    for (path, on_flush, panics) in
        [("/", false, false), ("/", false, true), ("/wait", true, false), ("/wait", true, true), ("/late", true, true)]
    {
        let (sender, ended) = oneshot::channel();
        let sender = Arc::new(Mutex::new(Some(sender)));
        let app = start(|app| {
            app.run_terminal(move |context| {
                let sender = sender.clone();
                async move {
                    let response = context.response();
                    response.set_body_filter(Broken { on_flush, panics })?;
                    response.on_completed(move || async move {
                        sender.lock().unwrap().take().unwrap().send(()).unwrap();
                        Ok(())
                    });
                    if context.request().path() == "/late" {
                        // Enough to be sent without a flush.
                        response.write_async("a".repeat(2000)).await?;
                        tokio::task::yield_now().await;
                    }
                    response.write_async("a").await?;
                    if context.request().path() != "/" {
                        // The rest of the pipeline still runs.
                        context.request_aborted().when_canceled().await;
                    }
                    Ok(())
                }
            });
        });
        let request = http::Request::builder().uri(path).body(RequestBody::empty()).unwrap();
        let context = app.app.create_context(request, Arc::default(), 1);
        match app.app.process_context(context.clone()).await {
            Ok(response) => assert!(response.into_body().collect().await.is_err(), "{path}"),
            Err(_) => assert_ne!(path, "/late"),
        }
        let exception = context.take_unhandled_exception().expect(path);
        assert!(exception.message().contains("broken"), "{path}: {exception}");
        ended.await.unwrap();
    }
}

#[tokio::test]
async fn a_failed_filter_cannot_be_ignored() {
    struct Full;
    impl ResponseBodyFilter for Full {
        fn write(&mut self, _data: &[u8], _output: &mut bytes::BytesMut) -> Result<()> {
            Err(Exception::new("full"))
        }
        fn flush(&mut self, _output: &mut bytes::BytesMut) -> Result<()> {
            Ok(())
        }
        fn finish(&mut self, _output: &mut bytes::BytesMut) -> Result<()> {
            Ok(())
        }
    }
    let app = start(|app| {
        app.run_terminal(|context| async move {
            let response = context.response();
            response.set_body_filter(Full)?;
            assert!(response.write_async("a").await.is_err());
            response.write_async("b").await
        });
    });
    assert!(app.process("GET", "/").await.is_err());
}

#[tokio::test]
async fn process_context_leaves_exceptions_to_the_server() {
    let app = start(|app| {
        app.run_terminal(|context| async move {
            assert_eq!(context.connection().id, "changed");
            if context.request().path() == "/late" {
                context.response().write_async("partial").await?;
                context.response().flush_async().await?;
            }
            Err(Exception::invalid_operation("Boom."))
        });
    });
    let context = |path: &str| {
        let request = http::Request::builder().uri(path).body(RequestBody::empty()).unwrap();
        let context = app.app.create_context(request, Arc::default(), 1);
        context.set_connection(ConnectionInfo { id: "changed".into(), ..Default::default() });
        context
    };

    let early = context("/");
    assert!(app.app.process_context(early.clone()).await.is_err());
    assert_eq!(early.take_unhandled_exception().unwrap().message(), "Boom.");
    assert!(early.take_unhandled_exception().is_none());

    let late = context("/late");
    let mut body = app.app.process_context(late.clone()).await.unwrap().into_body();
    assert_eq!(body.frame().await.unwrap().unwrap().into_data().unwrap(), "partial");
    assert!(body.frame().await.unwrap().is_err());
    assert_eq!(late.take_unhandled_exception().unwrap().message(), "Boom.");
}

#[test]
fn local_urls() {
    for url in ["/", "/a", "/a?b=//c", "/a//b", "~/", "~/a"] {
        assert!(Results::is_local_url(url), "{url}");
    }
    let foreign = ["", "a", "//", "//a", "/\\a", "~", "~//a", "~/\\a", "http://a", "\\a", "/\n/a", "/a\u{7f}", "~/\ta"];
    for url in foreign {
        assert!(!Results::is_local_url(url), "{url:?}");
    }
}

#[tokio::test]
async fn local_redirects() {
    let app = start(|app| {
        app.map_branch("/base", |app| {
            app.run_terminal(|context| async move {
                let url = context.request().query().get("to").unwrap_or_default().to_owned();
                Results::local_redirect_with(url, false, true).execute_async(context).await
            });
        });
    });
    let location = async |to: &str| {
        let (parts, _) = app.send("GET", &format!("/base?to={to}")).await;
        (parts.status.as_u16(), parts.headers.get("location").map(|url| url.to_str().unwrap().to_owned()))
    };
    assert_eq!(location("/a?b=1").await, (307, Some("/a?b=1".into())));
    assert_eq!(location("~/a").await, (307, Some("/base/a".into())));
    assert_eq!(location("//evil.com").await, (500, None));
    assert_eq!(location("https://evil.com").await, (500, None));
}
