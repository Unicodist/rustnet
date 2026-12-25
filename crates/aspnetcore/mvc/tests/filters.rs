//! Filters on controllers, without a server. `filters.expected.txt` is what
//! ASP.NET Core 10 does with the same filters and controller in C#, but for
//! `exrethrow`: there, a synchronous exception filter that throws hides its
//! exception from the next filter (`C.e`), and an asynchronous one doesn't.

#![forbid(unsafe_code)]

use http_body_util::BodyExt;
use parking_lot::Mutex;
use rustnet_aspnetcore_http::*;
use rustnet_aspnetcore_mvc::*;
use rustnet_aspnetcore_routing::*;
use rustnet_extensions_dependency_injection::*;
use rustnet_extensions_logging_abstractions::NullLoggerFactory;
use rustnet_system::{Exception, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

/// What happened, in order. The filters of one test all have the same.
#[derive(Clone, Default)]
struct Trace(Arc<Mutex<Vec<String>>>);

impl Trace {
    fn add(&self, entry: impl Into<String>) {
        self.0.lock().push(entry.into().trim_end().to_owned());
    }
}

/// Filters in attributes find the trace in the request's services.
fn trace(context: &HttpContext, entry: impl Into<String>) {
    context.request_services().get_required_service::<Trace>().unwrap().add(entry);
}

struct Running {
    app: HostingApplication,
    trace: Arc<Trace>,
    _services: ServiceProvider,
}

fn start(configure: impl FnOnce(&mut ServiceCollection), map: impl FnOnce(&EndpointRoutes)) -> Running {
    let trace = Arc::new(Trace::default());
    let mut services = ServiceCollection::new();
    services.add_singleton_instance(trace.clone());
    configure(&mut services);
    let services = services.build_service_provider().unwrap();
    let source = Arc::new(EndpointDataSource::new());
    let builder = ApplicationBuilder::new();
    builder.set_property(source.clone());
    builder.use_(|context, next| async move {
        if let Err(exception) = next.invoke_catching_panics(context.clone()).await {
            let message = exception.message();
            let message = if message.contains("cannot call the next filter") { "misuse" } else { &*message };
            trace_error(&context, message);
            context.response().set_status_code(500)?;
        }
        Ok(())
    });
    builder.use_routing().use_endpoints();
    map(&EndpointRoutes::new(source));
    let pipeline = builder.build(&services).unwrap();
    let scopes = services.get_required_service::<dyn IServiceScopeFactory>().unwrap();
    Running { app: HostingApplication::new(pipeline, scopes, &NullLoggerFactory), trace, _services: services }
}

fn trace_error(context: &HttpContext, message: &str) {
    trace(context, format!("THROWN {message}"));
}

impl Running {
    async fn send(&self, request: http::Request<RequestBody>) -> (String, http::HeaderMap) {
        self.trace.0.lock().clear();
        let response = self.app.process_request(request, Arc::default(), 1).await.unwrap();
        let (parts, body) = response.into_parts();
        let body = String::from_utf8(body.collect().await.unwrap().to_bytes().to_vec()).unwrap();
        (format!("{} {body}", parts.status.as_u16()).trim_end().to_owned(), parts.headers)
    }

    async fn get(&self, uri: &str) -> String {
        self.send(http::Request::get(uri).body(RequestBody::empty()).unwrap()).await.0
    }

    fn trace(&self) -> String {
        self.trace.0.lock().join(" | ")
    }
}

fn show(result: &HttpResult) -> String {
    let value = match result.value::<Value>().unwrap() {
        Some(Value::String(text)) => text,
        Some(value) if value["title"].is_string() => "problem".to_owned(),
        Some(value) => value.to_string(),
        None => String::new(),
    };
    match result.status_code() {
        Some(status_code) => format!("{status_code} {value}").trim_end().to_owned(),
        None if value.is_empty() => "empty".to_owned(),
        None => value,
    }
}

fn show_option(result: &Option<HttpResult>) -> String {
    result.as_ref().map_or_else(|| "null".to_owned(), show)
}

fn message(exception: &Option<Exception>) -> String {
    let Some(exception) = exception else { return String::new() };
    let message = exception.message();
    format!(" ex={}", if message.contains("cannot call the next filter") { "misuse" } else { &*message })
}

fn flag(value: bool, text: &'static str) -> &'static str {
    if value { text } else { "" }
}

struct Log(&'static str);

impl IActionFilter for Log {
    fn on_action_executing(&self, context: &mut ActionExecutingContext) -> Result<()> {
        let id = context.action_arguments.get::<i32>("id");
        let id = id.map_or_else(|_| String::new(), |id| format!("id={id}"));
        trace(&context.http_context, format!("{}.a> {id}", self.0));
        Ok(())
    }

    fn on_action_executed(&self, context: &mut ActionExecutedContext) -> Result<()> {
        trace(
            &context.http_context,
            format!(
                "{}.a< {}{}{}{}",
                self.0,
                show_option(&context.result),
                message(&context.exception),
                flag(context.exception_handled, " handled"),
                flag(context.canceled, " canceled")
            ),
        );
        Ok(())
    }
}

impl IResultFilter for Log {
    fn on_result_executing(&self, context: &mut ResultExecutingContext) -> Result<()> {
        trace(&context.http_context, format!("{}.r> {}", self.0, show(&context.result)));
        Ok(())
    }

    fn on_result_executed(&self, context: &mut ResultExecutedContext) -> Result<()> {
        trace(
            &context.http_context,
            format!(
                "{}.r<{}{}{}",
                self.0,
                message(&context.exception),
                flag(context.exception_handled, " handled"),
                flag(context.canceled, " canceled")
            ),
        );
        Ok(())
    }
}

impl IExceptionFilter for Log {
    fn on_exception(&self, context: &mut ExceptionContext) -> Result<()> {
        let exception = message(&Some(context.exception.clone()));
        let exception = exception.trim_start_matches(" ex=");
        trace(&context.http_context, format!("{}.e {exception} r={}", self.0, show_option(&context.result)));
        Ok(())
    }
}

struct Early;

impl IActionFilter for Early {
    fn on_action_executing(&self, context: &mut ActionExecutingContext) -> Result<()> {
        trace(&context.http_context, "early.a>");
        Ok(())
    }

    fn on_action_executed(&self, context: &mut ActionExecutedContext) -> Result<()> {
        let canceled = flag(context.canceled, " canceled");
        trace(&context.http_context, format!("early.a< {}{canceled}", show_option(&context.result)));
        Ok(())
    }
}

impl IResultFilter for Early {
    fn on_result_executing(&self, context: &mut ResultExecutingContext) -> Result<()> {
        trace(&context.http_context, format!("early.r> {}", show(&context.result)));
        Ok(())
    }

    fn on_result_executed(&self, context: &mut ResultExecutedContext) -> Result<()> {
        trace(&context.http_context, format!("early.r<{}", flag(context.canceled, " canceled")));
        Ok(())
    }
}

struct Mid;

impl IActionFilter for Mid {
    fn on_action_executing(&self, context: &mut ActionExecutingContext) -> Result<()> {
        trace(&context.http_context, "mid>");
        Ok(())
    }

    fn on_action_executed(&self, context: &mut ActionExecutedContext) -> Result<()> {
        trace(&context.http_context, "mid<");
        Ok(())
    }
}

/// An async action filter that does what its text says.
struct F(&'static str);

impl IAsyncActionFilter for F {
    async fn on_action_execution_async(
        &self,
        context: &mut ActionExecutingContext,
        next: ActionExecutionDelegate<'_>,
    ) -> Result<()> {
        let F(what) = self;
        let http_context = context.http_context.clone();
        trace(&http_context, format!("F{what}>"));
        tokio::task::yield_now().await;
        match *what {
            "short" => {
                context.result = Some(Results::conflict());
                return Ok(());
            }
            "none" => return Ok(()),
            "both" => context.result = Some(Results::conflict()),
            "throw" => return Err(Exception::new("f-executing")),
            "mutate" => *context.action_arguments.get_mut("id")? = 42,
            _ => {}
        }
        let executed = next.invoke(context).await?;
        trace(&http_context, format!("F{what}< {}{}", show_option(&executed.result), message(&executed.exception)));
        match *what {
            "throwafter" => return Err(Exception::new("f-executed")),
            "handle" => {
                executed.exception_handled = true;
                executed.result = Some("handled".into_http_result()?);
            }
            "handlenr" => executed.exception_handled = true,
            "wrap" => {
                let result = executed.result.as_mut().unwrap();
                let data: Option<Value> = result.value()?;
                result.set_value(serde_json::json!({ "data": data }))?;
            }
            _ => {}
        }
        Ok(())
    }
}

struct S;

impl IActionFilter for S {
    fn on_action_executing(&self, context: &mut ActionExecutingContext) -> Result<()> {
        trace(&context.http_context, "S>");
        context.result = Some(Results::bad_request());
        Ok(())
    }

    fn on_action_executed(&self, context: &mut ActionExecutedContext) -> Result<()> {
        trace(&context.http_context, "S<");
        Ok(())
    }
}

struct X(&'static str);

impl IAsyncExceptionFilter for X {
    async fn on_exception_async(&self, context: &mut ExceptionContext) -> Result<()> {
        let X(what) = self;
        tokio::task::yield_now().await;
        let line = format!("X{what} {} r={}", context.exception.message(), show_option(&context.result));
        trace(&context.http_context, line);
        match *what {
            "handled" => context.exception_handled = true,
            "result" => context.result = Some(Results::conflict()),
            "throw" => return Err(Exception::new("from-x")),
            _ => {}
        }
        Ok(())
    }
}

struct R(&'static str);

impl IAsyncResultFilter for R {
    async fn on_result_execution_async(
        &self,
        context: &mut ResultExecutingContext,
        next: ResultExecutionDelegate<'_>,
    ) -> Result<()> {
        let R(what) = self;
        let http_context = context.http_context.clone();
        trace(&http_context, format!("R{what}> {}", show(&context.result)));
        tokio::task::yield_now().await;
        match *what {
            "cancel" => {
                context.cancel = true;
                return http_context.response().set_status_code(418);
            }
            "nonext" => return Ok(()),
            "both" => context.cancel = true,
            "throw" => return Err(Exception::new("r-executing")),
            "swap" => context.result = "swapped".into_http_result()?,
            "swapnf" => context.result = Results::not_found(),
            _ => {}
        }
        let executed = next.invoke(context).await?;
        trace(&http_context, format!("R{what}<{}", message(&executed.exception)));
        if *what == "handle" {
            executed.exception_handled = true;
        }
        Ok(())
    }
}

struct AR;

impl IResultFilter for AR {
    fn on_result_executing(&self, context: &mut ResultExecutingContext) -> Result<()> {
        trace(&context.http_context, format!("AR> {}", show(&context.result)));
        Ok(())
    }

    fn on_result_executed(&self, context: &mut ResultExecutedContext) -> Result<()> {
        trace(&context.http_context, "AR<");
        Ok(())
    }
}

impl IAlwaysRunResultFilter for AR {}

#[derive(Serialize, Deserialize)]
struct Todo {
    id: i32,
}

struct BadResult;

impl IResult for BadResult {
    async fn execute_async(self, _: HttpContext) -> Result<()> {
        Err(Exception::new("bad-result"))
    }
}

fn boom() -> Result<String> {
    Err(Exception::new("boom"))
}

#[derive(Injectable)]
struct TestController {
    trace: Arc<Trace>,
}

#[api_controller]
#[route("t")]
#[filter(Log("C"))]
impl TestController {
    #[http_get("ok/{id}")]
    #[filter(Log("A"))]
    fn ok(&self, id: i32) -> Todo {
        self.trace.add(format!("ACT{id}"));
        Todo { id }
    }
    #[http_get("notfound")]
    fn not_found(&self) -> HttpResult {
        Results::not_found()
    }
    #[http_get("void")]
    fn void(&self) {}
    #[http_get("throw")]
    #[filter(Log("A"))]
    fn throw(&self) -> Result<String> {
        boom()
    }
    #[http_get("exhandled")]
    #[filter(Log("A"))]
    #[filter(X("handled"))]
    #[filter(AR)]
    fn exception_handled(&self) -> Result<String> {
        boom()
    }
    #[http_get("exresult")]
    #[filter(Log("A"))]
    #[filter(X("result"))]
    #[filter(AR)]
    async fn exception_result(&self) -> Result<String> {
        boom()
    }
    #[http_get("exrethrow")]
    #[filter(X("throw"))]
    fn exception_rethrow(&self) -> Result<String> {
        boom()
    }
    #[http_get("exnothrowhandled")]
    #[filter(X("handled"))]
    fn no_exception(&self) -> &'static str {
        "fine"
    }
    #[http_get("exorder")]
    #[filter(X("1"), order = 1)]
    #[filter(X("2"), order = 2)]
    #[filter(X("0"), order = -1)]
    fn exception_order(&self) -> Result<String> {
        boom()
    }
    #[http_get("short")]
    #[filter(S)]
    #[filter(Log("A"))]
    #[filter(AR)]
    fn short(&self) -> &'static str {
        "x"
    }
    #[http_get("shortasync")]
    #[filter(F("short"))]
    #[filter(Log("A"))]
    fn short_async(&self) -> &'static str {
        "x"
    }
    #[http_get("shortnone")]
    #[filter(F("none"))]
    fn short_none(&self) -> &'static str {
        "x"
    }
    #[http_get("asyncok")]
    #[filter(F(""))]
    fn async_ok(&self) -> &'static str {
        "x"
    }
    #[http_get("nextboth")]
    #[filter(F("both"))]
    fn next_both(&self) -> &'static str {
        "x"
    }
    #[http_get("throwexecuting")]
    #[filter(F("throw"))]
    fn throw_executing(&self) -> &'static str {
        "x"
    }
    #[http_get("throwexecuted")]
    #[filter(F("throwafter"))]
    fn throw_executed(&self) -> &'static str {
        "x"
    }
    #[http_get("actionhandled")]
    #[filter(F("handle"))]
    fn action_handled(&self) -> Result<String> {
        boom()
    }
    #[http_get("actionhandlednoresult")]
    #[filter(F("handlenr"))]
    fn action_handled_no_result(&self) -> Result<String> {
        boom()
    }
    #[http_get("cancel")]
    #[filter(R("cancel"))]
    fn cancel(&self) -> &'static str {
        "x"
    }
    #[http_get("canceltask")]
    #[filter(R("nonext"))]
    fn cancel_task(&self) -> &'static str {
        "x"
    }
    #[http_get("setboth")]
    #[filter(R("both"))]
    fn set_both(&self) -> &'static str {
        "x"
    }
    #[http_get("swapresult")]
    #[filter(R("swap"), order = 1)]
    #[filter(R("swapnf"), order = 2)]
    fn swap_result(&self) -> &'static str {
        "x"
    }
    #[http_get("resultthrow")]
    #[filter(X("handled"))]
    fn result_throw(&self) -> BadResult {
        BadResult
    }
    #[http_get("resultthrowhandled")]
    #[filter(R("handle"))]
    fn result_throw_handled(&self) -> BadResult {
        BadResult
    }
    #[http_get("throwresultexecuting")]
    #[filter(R("throw"))]
    fn throw_result_executing(&self) -> &'static str {
        "x"
    }
    #[http_get("always")]
    #[filter(AR)]
    fn always(&self) -> &'static str {
        "x"
    }
    #[http_get("ordered")]
    #[filter(F("2"), order = 2)]
    #[filter(F("1"), order = 1)]
    #[filter(F("0"), order = -1)]
    fn ordered(&self) -> &'static str {
        "x"
    }
    #[http_get("mutate/{id}")]
    #[filter(F("mutate"))]
    fn mutate(&self, id: i32) -> String {
        format!("id{id}")
    }
    #[http_get("wrap/{id}")]
    #[filter(F("wrap"))]
    fn wrap(&self, id: i32) -> Todo {
        Todo { id }
    }
    #[http_get("epf/{id}")]
    fn plain(&self, id: i32) -> Todo {
        Todo { id }
    }
    #[http_post("body")]
    fn body(&self, todo: Todo) -> Todo {
        todo
    }
}

#[tokio::test]
async fn filters_run_as_in_dotnet() {
    let app = start(
        |services| {
            services.add_controllers_with(|options| {
                options.filters.add(filter!(Log("G")));
                options.filters.add_with_order(filter!(Early), -5000).add_with_order(Mid, -2500);
            });
        },
        |app| {
            app.map_controller::<TestController>();
        },
    );
    let mut lines = include_str!("filters.expected.txt").lines();
    let mut count = 0;
    while let (Some(request), Some(trace)) = (lines.next(), lines.next()) {
        let (path, answer) = request.split_once(" => ").unwrap();
        let actual = match path.split_once(' ') {
            None => app.get(&format!("/t/{path}")).await,
            Some((path, content)) => {
                let (content_type, body) =
                    if content == "json" { ("application/json", "{bad") } else { ("text/plain", "{}") };
                let request = http::Request::post(format!("/t/{path}")).header("Content-Type", content_type);
                app.send(request.body(body.into()).unwrap()).await.0
            }
        };
        let actual = match actual.split_once(' ') {
            Some((status, body)) if body.starts_with(r#"{"type":"#) => format!("{status} problem"),
            _ => actual,
        };
        assert_eq!(app.trace().replace(" | ", "\n"), trace.replace(" | ", "\n"), "{path}");
        assert_eq!(actual, answer, "{path}");
        count += 1;
    }
    assert_eq!(count, 33);
}

/// Counts its own requests, and how many there are of it.
#[derive(Injectable)]
struct Counting {
    trace: Arc<Trace>,
    #[inject(default)]
    requests: AtomicU32,
}

impl IActionFilter for Counting {
    fn on_action_executing(&self, _: &mut ActionExecutingContext) -> Result<()> {
        self.trace.add(format!("counting {}", self.requests.fetch_add(1, Ordering::Relaxed) + 1));
        Ok(())
    }
}

#[derive(Default)]
struct Shared(AtomicU32);

impl IActionFilter for Shared {
    fn on_action_executing(&self, context: &mut ActionExecutingContext) -> Result<()> {
        trace(&context.http_context, format!("shared {}", self.0.fetch_add(1, Ordering::Relaxed) + 1));
        Ok(())
    }
}

/// Of a generic type, in an attribute.
struct Of<A, B>(std::marker::PhantomData<(A, B)>);

impl<A: Send + Sync + 'static, B: Send + Sync + 'static> Injectable for Of<A, B> {
    fn create(_: &dyn IServiceProvider) -> Result<Self> {
        Ok(Self(std::marker::PhantomData))
    }
}

impl<A: Send + Sync + 'static, B: Send + Sync + 'static> IActionFilter for Of<A, B> {}

#[derive(Injectable)]
struct LifetimesController;

#[api_controller]
#[route("lifetimes")]
#[filter(Shared::default())]
impl LifetimesController {
    #[http_get("type")]
    #[type_filter(Counting)]
    #[type_filter(Of<u8, u16>, order = 3)]
    fn type_(&self) {}
    #[http_get("service")]
    #[service_filter(Counting, order = -1)]
    fn service(&self) {}
    #[http_get("missing")]
    #[service_filter(Of<u8, u8>)]
    fn missing(&self) {}
    #[http_get("panics")]
    #[filter(X("handled"))]
    fn panics(&self) {
        panic!("oh")
    }
}

#[tokio::test]
async fn filters_live_as_long_as_their_attribute_says() {
    let app = start(
        |services| {
            services.add_singleton::<Counting, Counting>();
        },
        |app| {
            app.map_controller::<LifetimesController>();
        },
    );
    let mut traces = Vec::new();
    for path in ["type", "type", "service", "service"] {
        assert_eq!(app.get(&format!("/lifetimes/{path}")).await, "200");
        traces.push(app.trace());
    }
    assert_eq!(
        traces,
        ["shared 1 | counting 1", "shared 2 | counting 1", "counting 1 | shared 3", "counting 2 | shared 4"]
    );
    assert_eq!(app.get("/lifetimes/missing").await, "500");
    assert!(app.trace().starts_with("THROWN No service for type"), "{}", app.trace());
    assert_eq!(app.get("/lifetimes/panics").await, "200");
    assert_eq!(app.trace(), "shared 5 | Xhandled The request handler panicked: oh r=null");
}

#[derive(Injectable)]
struct ArgumentsController;

#[api_controller]
#[route("arguments")]
impl ArgumentsController {
    #[http_post("{id}")]
    fn post(&self, id: u32, #[from_query(name = "q")] search: Option<String>, todo: Todo, _: Arc<Trace>) -> String {
        format!("{id} {search:?} {}", todo.id)
    }
}

struct CheckArguments;

impl IAsyncActionFilter for CheckArguments {
    async fn on_action_execution_async(
        &self,
        context: &mut ActionExecutingContext,
        next: ActionExecutionDelegate<'_>,
    ) -> Result<()> {
        let arguments = &mut context.action_arguments;
        assert_eq!(arguments.count(), 4);
        assert_eq!(*arguments.get::<u32>("id")?, 7);
        assert_eq!(arguments.get::<Option<String>>("search")?.as_deref(), Some("milk"));
        assert_eq!(arguments.of_type::<Todo>().map(|todo| todo.id).collect::<Vec<_>>(), [3]);
        arguments.get_mut::<Todo>("todo")?.id = 4;
        assert!(arguments.contains_key("todo") && !arguments.contains_key("q"));
        let wrong_type = arguments.get::<String>("search").unwrap_err().message().to_string();
        assert!(wrong_type.contains("Option<") && wrong_type.contains("not a `alloc::string::String`"), "{wrong_type}");
        let missing = arguments.get::<u32>("ID").unwrap_err().message().to_string();
        assert!(missing.contains("ArgumentsController::post' has no parameter 'ID'"), "{missing}");
        let _ = next.invoke(context).await?;
        assert!(!context.action_arguments.contains_key("id"));
        assert!(context.action_arguments.get::<u32>("id").unwrap_err().message().contains("or the action has it"));
        Ok(())
    }
}

#[tokio::test]
async fn filters_see_and_change_arguments() {
    let app = start(
        |services| {
            services.add_controllers_with(|options| {
                options.filters.add(CheckArguments);
            });
        },
        |app| {
            app.map_controller::<ArgumentsController>();
        },
    );
    let request = http::Request::post("/arguments/7?q=milk").header("Content-Type", "application/json");
    let (answer, _) = app.send(request.body(r#"{"id":3}"#.into()).unwrap()).await;
    assert_eq!((answer.as_str(), app.trace().as_str()), (r#"200 7 Some("milk") 4"#, ""));
}

#[tokio::test]
async fn endpoint_filters_run_inside_action_filters() {
    let app = start(
        |services| {
            services.add_controllers_with(|options| {
                options.filters.add(filter!(Log("G")));
            });
        },
        |app| {
            app.map_controller::<TestController>().add_endpoint_filter(|context, next| async move {
                let http_context = context.http_context.clone();
                trace(&http_context, format!("e> {}", context.arguments.count()));
                match http_context.request().path().value() {
                    "/t/void" => return Ok(Results::ok(5)),
                    "/t/ordered" => http_context.response().set_status_code(404)?,
                    _ => {}
                }
                let result = next.invoke(context).await?;
                trace(&http_context, format!("e< {}", show(&result)));
                Ok(result)
            });
        },
    );
    assert_eq!(app.get("/t/epf/3").await, r#"200 {"id":3}"#);
    let inside = r#"G.a> id=3 | C.a> id=3 | e> 1 | e< {"id":3} | C.a< {"id":3} | G.a< {"id":3} | "#;
    assert!(app.trace().starts_with(inside), "{}", app.trace());
    assert_eq!(app.get("/t/void").await, "200 5");
    assert!(app.trace().starts_with("G.a> | C.a> | e> 0 | C.a< 200 5 | "), "{}", app.trace());
    assert_eq!(app.get("/t/ordered").await, "404 x");
    // Not for parameters that don't bind.
    assert!(app.get("/t/epf/x").await.starts_with("400 "));
    assert!(app.trace().starts_with("G.r> 400 problem | "), "{}", app.trace());
}

#[tokio::test]
async fn endpoint_filters_do_not_need_others() {
    let app = start(
        |_| {},
        |app| {
            let group = app.map_group("/api");
            group.map_controller::<ArgumentsController>();
            group.add_endpoint_filter(|mut context, next| async move {
                *context.get_argument_mut::<u32>(0)? += 1;
                next.invoke(context).await
            });
        },
    );
    let request = http::Request::post("/api/arguments/7").header("Content-Type", "application/json");
    assert_eq!(app.send(request.body(r#"{"id":3}"#.into()).unwrap()).await.0, "200 8 None 3");
    assert!(app.get("/api/arguments/7").await.starts_with("405"));
}

/// Answers after a while, whatever the action does.
struct Timeout;

impl IAsyncActionFilter for Timeout {
    async fn on_action_execution_async(
        &self,
        context: &mut ActionExecutingContext,
        next: ActionExecutionDelegate<'_>,
    ) -> Result<()> {
        if tokio::time::timeout(Duration::from_millis(10), next.invoke(context)).await.is_err() {
            context.result = Some(Results::status_code(504));
        }
        Ok(())
    }
}

impl IAsyncResultFilter for Timeout {
    async fn on_result_execution_async(
        &self,
        context: &mut ResultExecutingContext,
        next: ResultExecutionDelegate<'_>,
    ) -> Result<()> {
        let _ = tokio::time::timeout(Duration::from_millis(10), next.invoke(context)).await;
        Ok(())
    }
}

/// Takes long after the action, and after the result.
struct Slow;

impl IAsyncActionFilter for Slow {
    async fn on_action_execution_async(
        &self,
        context: &mut ActionExecutingContext,
        next: ActionExecutionDelegate<'_>,
    ) -> Result<()> {
        next.invoke(context).await?;
        std::future::pending().await
    }
}

impl IAsyncResultFilter for Slow {
    async fn on_result_execution_async(
        &self,
        context: &mut ResultExecutingContext,
        next: ResultExecutionDelegate<'_>,
    ) -> Result<()> {
        next.invoke(context).await?;
        std::future::pending().await
    }
}

#[tokio::test]
async fn a_filter_may_stop_waiting() {
    let app = start(
        |services| {
            services.add_controllers_with(|options| {
                options.filters.add(filter!(Log("G"))).add(filter!(Timeout)).add(filter!(Slow));
            });
        },
        |app| {
            app.map_controller::<TestController>();
        },
    );
    // Not what the action returned, which the inner filter hadn't finished with.
    assert!(app.get("/t/epf/1").await.starts_with("504 {"));
    assert!(app.trace().contains("G.a< 504 canceled"), "{}", app.trace());
    assert!(app.trace().ends_with("G.r< canceled"), "{}", app.trace());
}
