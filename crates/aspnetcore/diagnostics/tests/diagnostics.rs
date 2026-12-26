//! Error handling through the whole pipeline, without a server. The
//! expected responses were recorded from ASP.NET Core 10.

use http_body_util::BodyExt;
use rustnet_aspnetcore_diagnostics::*;
use rustnet_aspnetcore_http::*;
use rustnet_aspnetcore_routing::*;
use rustnet_extensions_dependency_injection::*;
use rustnet_extensions_logging_abstractions::*;
use rustnet_extensions_options::OptionsServiceCollectionExtensions;
use rustnet_system::{Exception, ExceptionKind, Result};
use rustnet_threading::CancellationToken;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

/// Records `category[event id]` of the middleware's log entries.
#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<String>>>);

struct CategoryLogger(String, Log);

impl ILogger for CategoryLogger {
    fn log(&self, _: LogLevel, event_id: EventId, _: &dyn LogState, _: Option<&Exception>) {
        let category = self.0.rsplit('.').next().unwrap_or_default();
        self.1.0.lock().unwrap().push(format!("{category}[{}]", event_id.id()));
    }

    fn begin_scope(&self, _: Arc<dyn LogState + Send + Sync>) -> LoggerScope {
        LoggerScope::none()
    }

    fn is_enabled(&self, _: LogLevel) -> bool {
        self.0.contains("Diagnostics") && !self.0.contains("Hosting")
    }
}

impl ILoggerFactory for Log {
    fn create_logger(&self, category: &str) -> Arc<dyn ILogger> {
        Arc::new(CategoryLogger(category.to_owned(), self.clone()))
    }

    fn add_provider(&self, _: Arc<dyn ILoggerProvider>) {}
}

struct TestApp {
    builder: ApplicationBuilder,
    routes: EndpointRoutes,
    services: ServiceCollection,
    log: Log,
}

impl TestApp {
    fn new() -> Self {
        let source = Arc::new(EndpointDataSource::new());
        let builder = ApplicationBuilder::new();
        builder.set_property(source.clone());
        let log = Log::default();
        let mut services = ServiceCollection::new();
        services.add_singleton_instance::<dyn ILoggerFactory>(Arc::new(log.clone()));
        let app = Self { builder, routes: EndpointRoutes::new(source), services, log };
        app.map_get("/throw", || Err::<String, _>(Exception::invalid_operation("boom <b>")));
        app.map_get("/timeout", || Err::<String, _>(Exception::timeout()));
        app.map_get("/teapot", || Err::<String, _>(bad_http_request_exception("short", 418)));
        app.map_get("/panic", || -> String { panic!("oh no") });
        app.map_get("/orders/{id}", |FromRoute(id): FromRoute<u32>| format!("order {id}"));
        app.map_get("/status/{code}", |FromRoute(code): FromRoute<u16>| Results::status_code(code));
        app.map_get("/late", |context: HttpContext| async move {
            context.response().write_async("partial").await?;
            Err::<(), _>(Exception::invalid_operation("late"))
        });
        app
    }

    fn with_problem_details() -> Self {
        let mut app = Self::new();
        app.services.add_problem_details();
        app
    }

    /// Like `WebApplication`: routing first, endpoints last.
    fn try_start(self) -> Result<Running> {
        let services = self.services.build_service_provider()?;
        let outer = self.builder.branch();
        outer.use_routing();
        let end = ApplicationBuilder::new();
        end.use_endpoints();
        let inner = self.builder.build_with(&services, end.build(&services)?)?;
        let pipeline = outer.build_with(&services, inner)?;
        let scopes = services.get_required_service::<dyn IServiceScopeFactory>()?;
        let app = HostingApplication::new(pipeline, scopes, &NullLoggerFactory);
        Ok(Running { app, log: self.log, _services: services })
    }

    fn start(self) -> Running {
        self.try_start().unwrap()
    }
}

impl IApplicationBuilder for TestApp {
    fn application_builder(&self) -> &ApplicationBuilder {
        &self.builder
    }
}

impl IEndpointRouteBuilder for TestApp {
    fn routes(&self) -> &EndpointRoutes {
        &self.routes
    }
}

struct Running {
    app: HostingApplication,
    log: Log,
    _services: ServiceProvider,
}

struct Response {
    status: u16,
    headers: http::HeaderMap,
    body: String,
}

impl Response {
    fn header(&self, name: &str) -> &str {
        self.headers.get(name).map_or("", |value| value.to_str().unwrap())
    }
}

impl Running {
    async fn send(&self, method: &str, uri: &str, headers: &[(&str, &str)]) -> Response {
        let mut request = http::Request::builder().method(method).uri(uri);
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let request = request.body(RequestBody::empty()).unwrap();
        let (parts, body) = self.app.process_request(request, Arc::default(), 1).await.unwrap().into_parts();
        let body = String::from_utf8(body.collect().await.unwrap().to_bytes().to_vec()).unwrap();
        Response { status: parts.status.as_u16(), headers: parts.headers, body }
    }

    async fn get(&self, uri: &str) -> Response {
        self.send("GET", uri, &[]).await
    }

    async fn accept(&self, uri: &str, accept: &str) -> Response {
        self.send("GET", uri, &[("Accept", accept)]).await
    }

    fn take_log(&self) -> Vec<String> {
        std::mem::take(&mut self.log.0.lock().unwrap())
    }
}

const SERVER_ERROR: &str = r#"{"type":"https://tools.ietf.org/html/rfc9110#section-15.6.1","title":"An error occurred while processing your request.","status":500,"traceId":":00000001"}"#;
const NOT_FOUND: &str = r#"{"type":"https://tools.ietf.org/html/rfc9110#section-15.5.5","title":"Not Found","status":404,"traceId":":00000001"}"#;

#[tokio::test]
async fn exceptions_become_problem_details() {
    let app = TestApp::with_problem_details();
    app.use_exception_handler();
    app.map_get("/headers", |context: HttpContext| async move {
        context.response().headers().set("X-Partial", "1")?;
        context.response().headers().set("ETag", "\"1\"")?;
        context.response().set_status_code(201)?;
        Err::<(), _>(Exception::invalid_operation("no"))
    });
    let app = app.start();
    for path in ["/throw", "/teapot", "/timeout", "/panic", "/headers"] {
        let response = app.get(path).await;
        assert_eq!((response.status, response.body.as_str()), (500, SERVER_ERROR), "{path}");
        assert_eq!(response.header("content-type"), "application/problem+json");
        assert_eq!(response.header("cache-control"), "no-cache,no-store");
        assert_eq!((response.header("pragma"), response.header("expires")), ("no-cache", "-1"));
        assert!(!response.headers.contains_key("etag") && !response.headers.contains_key("x-partial"));
        assert_eq!(app.take_log(), ["ExceptionHandlerMiddleware[1]"]);
    }
    let ok = app.get("/orders/1").await;
    assert_eq!((ok.status, ok.body.as_str(), ok.header("cache-control")), (200, "order 1", ""));
    // The client wants something else.
    let html = app.accept("/throw", "text/html").await;
    assert_eq!((html.status, html.body.as_str()), (500, ""));
}

#[tokio::test]
async fn exception_handler_needs_to_know_what_to_do() {
    let mut app = TestApp::new();
    app.services.add_exception_handler::<Answer>();
    app.use_exception_handler();
    let error = app.try_start().err().unwrap();
    assert!(error.message().contains("use_exception_handler()"), "{error}");

    let mut app = TestApp::new();
    app.services.add_exception_handler_options(|options| options.exception_handling_path = Some("/timeout".into()));
    app.use_exception_handler();
    assert_eq!(app.start().get("/orders/1").await.status, 200);
}

#[tokio::test]
async fn exception_handling_path_runs_its_endpoint() {
    let app = TestApp::new();
    app.use_exception_handler_with_path("/error");
    app.use_(|context, next| async move {
        let before = context.request().path();
        let result = next.invoke(context.clone()).await;
        assert_eq!(context.request().path(), before);
        result
    });
    app.map("/error", |context: HttpContext| {
        let feature = context.features().get::<ExceptionHandlerFeature>().unwrap();
        let endpoint = feature.endpoint.as_ref().map(|endpoint| endpoint.display_name().to_owned());
        let id = feature.route_values.get("id").unwrap_or("-").to_owned();
        format!("{} {} {endpoint:?} {id}", feature.error.message(), feature.path)
    });
    app.map_get("/items/{id}", || Err::<String, _>(Exception::invalid_operation("no item")));
    let app = app.start();
    let response = app.get("/items/7").await;
    assert_eq!(response.status, 500);
    assert_eq!(response.body, "no item /items/7 Some(\"HTTP: GET /items/{id}\") 7");
}

#[tokio::test]
async fn a_missing_error_page_is_reported() {
    let app = TestApp::with_problem_details();
    let seen = Arc::new(Mutex::new(None));
    let caught = seen.clone();
    app.use_(move |context, next| {
        let caught = caught.clone();
        async move {
            let result = next.invoke(context).await;
            *caught.lock().unwrap() = result.clone().err();
            result
        }
    });
    app.use_exception_handler_with_path("/missing");
    let app = app.start();
    assert_eq!(app.get("/throw").await.status, 500);
    let error = seen.lock().unwrap().take().unwrap();
    assert!(error.message().contains("produced a 404 status response"), "{error}");
    assert_eq!(error.inner_exception().unwrap().message(), "boom <b>");

    for (allow, selector) in [(true, false), (false, true)] {
        let app = TestApp::new();
        let mut options = ExceptionHandlerOptions {
            exception_handling_path: Some("/missing".into()),
            allow_status_code_404_response: allow,
            ..Default::default()
        };
        if selector {
            options.select_status_code(|_| 503);
        }
        app.use_exception_handler_with_options(options);
        assert_eq!(app.start().get("/throw").await.status, 404);
    }
}

#[derive(Injectable)]
struct Answer;

impl IExceptionHandler for Answer {
    async fn try_handle_async(
        &self,
        context: HttpContext,
        exception: &Exception,
        _: CancellationToken,
    ) -> Result<bool> {
        if exception.is(&ExceptionKind::TimeoutException) {
            return Ok(false);
        }
        context.response().write_async(format!("handled {}", exception.message())).await?;
        Ok(true)
    }
}

#[derive(Injectable)]
struct Broken;

impl IExceptionHandler for Broken {
    async fn try_handle_async(&self, _: HttpContext, exception: &Exception, _: CancellationToken) -> Result<bool> {
        if exception.is(&ExceptionKind::TimeoutException) {
            panic!("second");
        }
        Ok(false)
    }
}

#[tokio::test]
async fn exception_handlers_run_in_order() {
    let mut app = TestApp::with_problem_details();
    app.services.add_exception_handler::<Broken>().add_exception_handler::<Answer>();
    app.use_exception_handler();
    let app = app.start();
    let response = app.get("/throw").await;
    assert_eq!((response.status, response.body.as_str()), (500, "handled boom <b>"));
    assert_eq!(app.take_log(), Vec::<String>::new(), "a handled exception is not logged");
    // The handler fails: both exceptions are logged and the first is thrown.
    let response = app.get("/timeout").await;
    assert_eq!((response.status, response.body.as_str()), (500, ""));
    assert_eq!(app.take_log(), ["ExceptionHandlerMiddleware[3]", "ExceptionHandlerMiddleware[1]"]);
}

#[tokio::test]
async fn status_code_selector_and_diagnostics() {
    let handled_by = Arc::new(Mutex::new(Vec::new()));
    let seen = handled_by.clone();
    let mut options = ExceptionHandlerOptions::default();
    options
        .select_status_code(|exception| {
            let timeout = exception.is(&ExceptionKind::TimeoutException);
            exception.bad_request_status_code().unwrap_or(if timeout { 503 } else { 500 })
        })
        .suppress_diagnostics(move |context| {
            seen.lock().unwrap().push(context.exception_handled_by);
            context.exception.is(&ExceptionKind::TimeoutException)
        });
    let app = TestApp::with_problem_details();
    app.use_exception_handler_with_options(options);
    let app = app.start();
    let response = app.get("/timeout").await;
    assert_eq!(response.status, 503);
    assert!(response.body.contains(r#""title":"Service Unavailable","status":503"#), "{}", response.body);
    assert!(app.take_log().is_empty());
    assert_eq!(app.get("/teapot").await.status, 418);
    assert_eq!(app.take_log(), ["ExceptionHandlerMiddleware[1]"]);
    assert_eq!(*handled_by.lock().unwrap(), [ExceptionHandledType::ProblemDetailsService; 2]);
}

#[tokio::test]
async fn failures_after_the_start_are_passed_on() {
    let app = TestApp::with_problem_details();
    app.use_developer_exception_page();
    app.use_exception_handler();
    let app = app.start();
    let request = http::Request::builder().uri("/late").body(RequestBody::empty()).unwrap();
    assert!(app.app.process_request(request, Arc::default(), 1).await.is_err());
    assert_eq!(
        app.take_log(),
        [
            "ExceptionHandlerMiddleware[2]",
            "ExceptionHandlerMiddleware[1]",
            "DeveloperExceptionPageMiddleware[1]",
            "DeveloperExceptionPageMiddleware[2]"
        ]
    );
}

#[tokio::test]
async fn a_client_that_left_is_not_an_error() {
    // What reading fails with: a canceled token, a socket, or a body that
    // ended early.
    let errors: [fn() -> Exception; 3] = [
        Exception::operation_canceled,
        || Exception::of_kind(ExceptionKind::IOException, "reset"),
        || bad_http_request_exception("Unexpected end of request content.", 400),
    ];
    for error in errors {
        for developer in [false, true] {
            let app = TestApp::with_problem_details();
            let status = Arc::new(AtomicU32::new(0));
            let seen = status.clone();
            app.use_(move |context, next| {
                let seen = seen.clone();
                async move {
                    let result = next.invoke(context.clone()).await;
                    seen.store(context.response().status_code().into(), Ordering::SeqCst);
                    result
                }
            });
            if developer {
                app.use_developer_exception_page();
            } else {
                app.use_exception_handler();
            }
            app.map_get("/wait", move |token: CancellationToken| async move {
                while !token.is_cancellation_requested() {
                    tokio::time::sleep(std::time::Duration::from_millis(1)).await;
                }
                Err::<(), _>(error())
            });
            let app = app.start();
            let request = http::Request::builder().uri("/wait").body(RequestBody::empty()).unwrap();
            let mut running = Box::pin(app.app.process_request(request, Arc::default(), 1));
            assert!(tokio::time::timeout(std::time::Duration::from_millis(20), &mut running).await.is_err());
            drop(running);
            app.app.wait_for_detached_requests().await;
            assert_eq!(status.load(Ordering::SeqCst), 499);
            let name = if developer { "DeveloperExceptionPageMiddleware" } else { "ExceptionHandlerMiddleware" };
            assert_eq!(app.take_log(), [format!("{name}[4]")]);
        }
    }
}

#[derive(Injectable)]
struct Counter {
    #[inject(default)]
    value: AtomicU32,
}

#[tokio::test]
async fn error_handlers_can_have_their_own_scope() {
    for (create_scope, expected) in [(false, "5"), (true, "0")] {
        let mut app = TestApp::new();
        app.services.add_scoped::<Counter, Counter>();
        app.use_(|context, next| async move {
            let counter = context.request_services().get_required_service::<Counter>()?;
            counter.value.store(5, Ordering::SeqCst);
            let result = next.invoke(context.clone()).await;
            let after = context.request_services().get_required_service::<Counter>()?;
            assert!(Arc::ptr_eq(&counter, &after), "the scope is restored");
            result
        });
        app.use_exception_handler_with_options(ExceptionHandlerOptions {
            create_scope_for_errors: create_scope,
            exception_handler: Some(RequestDelegate::new(|context: HttpContext| async move {
                let counter = context.request_services().get_required_service::<Counter>()?;
                context.response().write_async(counter.value.load(Ordering::SeqCst).to_string()).await
            })),
            ..Default::default()
        });
        assert_eq!(app.start().get("/throw").await.body, expected);
    }
}

#[tokio::test]
async fn exception_handler_branch_after_a_mapped_branch_failed() {
    let app = TestApp::new();
    app.use_exception_handler_with_branch(|errors| {
        errors.run_terminal(|context| async move {
            let request = context.request();
            context.response().write_async(format!("{}|{}", request.path_base().value(), request.path().value())).await
        });
    });
    app.map_branch("/admin", |admin| {
        admin.run_terminal(|_| async { panic!("in a branch") });
    });
    assert_eq!(app.start().get("/admin/users").await.body, "|/admin/users", "the path is restored after a panic");
}

#[tokio::test]
async fn status_code_pages_fill_empty_error_responses() {
    let app = TestApp::new();
    app.use_status_code_pages();
    app.map_get("/own", || Results::not_found_with("mine"));
    app.map_get("/skipped", Results::not_found).with_metadata(SkipStatusCodePages);
    app.map_get("/disabled", |context: HttpContext| {
        context.features().get::<StatusCodePagesFeature>().unwrap().set_enabled(false);
        Results::not_found()
    });
    let app = app.start();
    let response = app.get("/nowhere").await;
    assert_eq!((response.status, response.header("content-type")), (404, "text/plain"));
    assert_eq!(response.body, format!("Status Code: 404; Not Found{}", " ".repeat(500)));
    assert_eq!(app.get("/status/599").await.body.trim_end(), "Status Code: 599");
    assert_eq!(app.get("/orders/x").await.body.trim_end(), "Status Code: 400; Bad Request");
    let method = app.send("POST", "/throw", &[]).await;
    assert_eq!((method.status, method.header("allow")), (405, "GET"));
    assert!(method.body.starts_with("Status Code: 405"));
    for (path, body) in [
        ("/own", "\"mine\""),
        ("/skipped", ""),
        ("/disabled", ""),
        ("/status/302", ""),
        ("/status/600", ""),
        ("/orders/1", "order 1"),
    ] {
        assert_eq!(app.get(path).await.body, body, "{path}");
    }
}

#[tokio::test]
async fn status_code_pages_prefer_problem_details() {
    let app = TestApp::with_problem_details();
    app.use_status_code_pages();
    let app = app.start();
    for accept in ["*/*", "application/json", "text/html, application/*;q=0.1", "application/vnd.api+json", "nonsense"]
    {
        let response = app.accept("/nowhere", accept).await;
        assert_eq!((response.status, response.body.as_str()), (404, NOT_FOUND), "{accept}");
    }
    for accept in ["text/html", "text/*", "text/json", "application/problem+xml"] {
        assert!(app.accept("/nowhere", accept).await.body.starts_with("Status Code: 404"), "{accept}");
    }
}

#[tokio::test]
async fn status_code_page_variants() {
    let app = TestApp::new();
    app.use_status_code_pages_with_format("text/html", "<b>{0}</b>");
    let response = app.start().get("/nowhere").await;
    assert_eq!((response.header("content-type"), response.body.as_str()), ("text/html", "<b>404</b>"));

    let app = TestApp::new();
    app.use_status_code_pages_with_branch(|pages| {
        pages.run_terminal(|context| async move {
            let status_code = context.response().status_code();
            context.response().write_async(format!("branch {status_code}")).await
        });
    });
    assert_eq!(app.start().get("/nowhere").await.body, "branch 404");

    let app = TestApp::new();
    app.use_path_base("/b").use_status_code_pages_with_redirects("~/errors/{0}");
    let app = app.start();
    let response = app.get("/b/nowhere").await;
    assert_eq!((response.status, response.header("location")), (302, "/b/errors/404"));
    assert_eq!(app.get("/nowhere").await.header("location"), "/errors/404");

    let mut app = TestApp::new();
    app.services.configure::<StatusCodePagesOptions>(|options| {
        *options = StatusCodePagesOptions::new(|context| async move {
            context.http_context.response().write_async("configured").await
        });
    });
    app.use_status_code_pages();
    assert_eq!(app.start().get("/nowhere").await.body, "configured");
}

#[tokio::test]
async fn status_code_pages_re_execute() {
    let app = TestApp::new();
    app.use_(|context, next| async move {
        let request = context.request();
        let before = (request.path(), request.query_string().to_string());
        let result = next.invoke(context.clone()).await;
        assert_eq!((request.path(), request.query_string().to_string()), before);
        assert!(context.features().get::<StatusCodeReExecuteFeature>().is_none());
        result
    });
    app.use_status_code_pages_with_re_execute("/errors/{0}", Some("?code={0}"));
    app.map_get("/errors/{code}", |context: HttpContext, FromRoute(code): FromRoute<u16>| {
        let original = context.features().get::<StatusCodeReExecuteFeature>().unwrap();
        format!(
            "{code} {} {:?} {} {} {:?}",
            original.original_path,
            original.original_query_string,
            original.original_status_code,
            context.request().query_string(),
            original.route_values.get("id")
        )
    });
    let app = app.start();
    let response = app.get("/nowhere?a=b").await;
    assert_eq!((response.status, response.body.as_str()), (404, "404 /nowhere Some(\"?a=b\") 404 ?code=404 None"));
    assert_eq!(app.get("/orders/x").await.body, "400 /orders/x None 400 ?code=400 Some(\"x\")");

    let app = TestApp::new();
    app.use_status_code_pages_with_re_execute("/missing", None);
    let response = app.start().get("/nowhere").await;
    assert_eq!((response.status, response.body.as_str()), (404, ""));
}

#[tokio::test]
async fn developer_exception_page_formats() {
    let app = TestApp::new();
    app.use_developer_exception_page();
    let app = app.start();
    let text = app.accept("/throw", "application/json").await;
    assert_eq!((text.status, text.header("content-type")), (500, "text/plain; charset=utf-8"));
    assert_eq!(text.body, "System.InvalidOperationException: boom <b>\n\nHEADERS\n=======\naccept: application/json\n");
    assert_eq!(app.get("/teapot").await.status, 418);
    assert!(app.get("/panic").await.body.contains("The request handler panicked: oh no"));

    let headers = [("Accept", "text/html"), ("Cookie", "a=<i>; b=2"), ("X-Evil", "\"><script>alert(1)</script>")];
    let page = app.send("GET", "/throw?q=%3Cscript%3E", &headers).await;
    assert_eq!((page.status, page.header("content-type")), (500, "text/html; charset=utf-8"));
    for part in ["<title>Internal Server Error</title>", "boom &lt;b&gt;", "&lt;i&gt;", "HTTP: GET /throw"] {
        assert!(page.body.contains(part), "{part}: {}", page.body);
    }
    assert!(!page.body.contains("<script"), "{}", page.body);

    let app = TestApp::with_problem_details();
    app.use_developer_exception_page();
    app.map_get("/items/{id}", || {
        Err::<String, _>(Exception::invalid_operation("outer").with_inner(Exception::timeout()))
    });
    let problem = app.start().accept("/items/7", "application/json").await;
    let problem: ProblemDetails = serde_json::from_str(&problem.body).unwrap();
    assert_eq!(problem.title.as_deref(), Some("System.InvalidOperationException"));
    assert_eq!((problem.status, problem.detail.as_deref()), (Some(500), Some("outer")));
    let exception = problem.extensions.get("exception").unwrap();
    assert!(exception["details"].as_str().unwrap().contains("System.TimeoutException"));
    assert_eq!((&exception["path"], &exception["endpoint"]), (&"/items/7".into(), &"HTTP: GET /items/{id}".into()));
    assert_eq!(exception["routeValues"]["id"], "7");
    assert_eq!(exception["headers"]["accept"][0], "application/json");
}

#[tokio::test]
async fn throw_on_bad_request() {
    let mut app = TestApp::new();
    app.services.configure::<RouteHandlerOptions>(|options| options.throw_on_bad_request = true);
    app.use_developer_exception_page();
    app.map_post("/orders", |FromBody(order): FromBody<u32>| format!("order {order}"));
    let app = app.start();
    let response = app.get("/orders/x").await;
    assert_eq!(response.status, 400);
    assert!(response.body.contains("Failed to bind parameter"), "{}", response.body);
    // .NET finds an unsupported content type while routing, and never throws.
    let response = app.send("POST", "/orders", &[("Content-Type", "text/plain")]).await;
    assert_eq!((response.status, response.body.as_str()), (415, ""));
    assert_eq!(app.send("POST", "/orders", &[("Content-Type", "application/json")]).await.status, 400);
}

#[derive(Injectable)]
#[injectable(implements(dyn IProblemDetailsWriter))]
struct TextWriter;

impl IProblemDetailsWriter for TextWriter {
    fn can_write(&self, context: &ProblemDetailsContext) -> bool {
        context.http_context.request().headers().get("Accept").as_deref() == Some("text/plain")
    }

    fn write_async<'a>(&'a self, context: &'a mut ProblemDetailsContext) -> ProblemDetailsTask<'a, ()> {
        let text = format!("{:?} {:?}", context.problem_details.status, context.exception.is_some());
        Box::pin(async move { context.http_context.response().write_async(text).await })
    }
}

#[tokio::test]
async fn problem_results_and_customization() {
    let mut app = TestApp::new();
    app.services.add_singleton::<dyn IProblemDetailsWriter, TextWriter>();
    app.services.add_problem_details_with(|context| context.problem_details.extensions.set("node", "n1"));
    app.services.add_problem_details(); // only once
    app.use_exception_handler();
    app.map_get("/sold-out", || {
        Results::problem_with(ProblemDetails::new().with_status(409).with_detail("Sold out.").with_extension("left", 0))
    });
    app.map_get("/invalid", || Results::validation_problem([("name", ["required"])]));
    let app = app.start();
    assert_eq!(app.accept("/throw", "text/plain").await.body, "Some(500) true");
    let response = app.get("/sold-out").await;
    assert_eq!(response.status, 409);
    assert_eq!(
        response.body,
        r#"{"type":"https://tools.ietf.org/html/rfc9110#section-15.5.10","title":"Conflict","status":409,"detail":"Sold out.","left":0,"traceId":":00000001","node":"n1"}"#
    );
    // No writer fits, but the endpoint asked for a problem: it is sent as is.
    let response = app.accept("/invalid", "text/html").await;
    assert_eq!((response.status, response.header("content-type")), (400, "application/problem+json"));
    assert_eq!(
        response.body,
        r#"{"type":"https://tools.ietf.org/html/rfc9110#section-15.5.1","title":"One or more validation errors occurred.","status":400,"errors":{"name":["required"]}}"#
    );
    let problem: HttpValidationProblemDetails = serde_json::from_str(&response.body).unwrap();
    assert_eq!(problem.errors["name"], ["required"]);
    assert_eq!((problem.status, problem.extensions.count()), (Some(400), 0));
    assert_eq!(serde_json::to_string(&problem).unwrap(), response.body);
}

/// A page about an error may repeat what the request sent, so permission to
/// compress what failed isn't permission to compress that.
#[tokio::test]
async fn https_compression_is_decided_again_for_an_error_page() {
    type Configure = fn(&TestApp);
    let page = |context: HttpContext| async move {
        let mode = context.features().get::<HttpsCompressionMode>();
        context.response().write_async(format!("{mode:?}")).await
    };
    let cases: [(&str, Configure); 4] = [
        ("/fail", |app| _ = app.use_exception_handler_with_path("/page")),
        ("/missing", |app| _ = app.use_status_code_pages_with_re_execute("/page", None)),
        ("/missing", |app| {
            app.use_status_code_pages_with_handler(|context| async move {
                let context = context.http_context;
                let mode = context.features().get::<HttpsCompressionMode>();
                context.response().write_async(format!("{mode:?}")).await
            });
        }),
        ("/fail", |app| _ = app.use_developer_exception_page()),
    ];
    for (mode, expected) in
        [(HttpsCompressionMode::Compress, "None"), (HttpsCompressionMode::DoNotCompress, "Some(DoNotCompress)")]
    {
        for (index, (path, configure)) in cases.iter().enumerate() {
            let app = TestApp::new();
            app.map_get("/page", page);
            let after = Arc::new(Mutex::new(String::new()));
            let seen = after.clone();
            app.use_(move |context, next| {
                let seen = seen.clone();
                async move {
                    next.invoke(context.clone()).await?;
                    *seen.lock().unwrap() = format!("{:?}", context.features().get::<HttpsCompressionMode>());
                    Ok(())
                }
            });
            configure(&app);
            app.map_get("/fail", move |context: HttpContext| async move {
                context.features().set(mode);
                Err::<(), _>(Exception::new("fails"))
            });
            app.map_get("/missing", move |context: HttpContext| async move {
                context.features().set(mode);
                context.response().set_status_code(404)
            });
            let response = app.start().get(path).await;
            assert_eq!(*after.lock().unwrap(), expected, "{index}");
            if index < 3 {
                assert_eq!(response.body, expected, "{index}");
            }
        }
    }
}
