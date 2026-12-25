//! Endpoint filters, without a server. The expected answers are those of
//! ASP.NET Core 10, to which the same endpoints in C# were compared.

use http_body_util::BodyExt;
use parking_lot::Mutex;
use rustnet_aspnetcore_http::*;
use rustnet_aspnetcore_routing::*;
use rustnet_extensions_dependency_injection::*;
use rustnet_extensions_logging_abstractions::NullLoggerFactory;
use rustnet_system::{Decimal, Exception, ExceptionKind, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use serde_json::value::RawValue;
use std::collections::HashMap;
use std::sync::Arc;

struct TestApp {
    builder: ApplicationBuilder,
    routes: EndpointRoutes,
    services: ServiceCollection,
}

impl TestApp {
    fn new() -> Self {
        let source = Arc::new(EndpointDataSource::new());
        let builder = ApplicationBuilder::new();
        builder.set_property(source.clone());
        Self { builder, routes: EndpointRoutes::new(source), services: ServiceCollection::new() }
    }

    fn start(self) -> Result<Running> {
        let services = self.services.build_service_provider()?;
        self.builder.use_routing().use_endpoints();
        let pipeline = self.builder.build(&services)?;
        let scopes = services.get_required_service::<dyn IServiceScopeFactory>()?;
        Ok(Running { app: HostingApplication::new(pipeline, scopes, &NullLoggerFactory), _services: services })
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
    _services: ServiceProvider,
}

impl Running {
    async fn send(&self, request: http::Request<RequestBody>) -> String {
        let response = self.app.process_request(request, Arc::default(), 1).await.unwrap();
        let (parts, body) = response.into_parts();
        let body = body.collect().await.unwrap().to_bytes();
        let content_type = parts.headers.get("content-type").map_or("-", |value| value.to_str().unwrap());
        let content_type = content_type.split(';').next().unwrap();
        format!("{} {content_type} {}", parts.status.as_u16(), String::from_utf8_lossy(&body)).trim_end().to_owned()
    }

    async fn get(&self, uri: &str) -> String {
        self.send(http::Request::get(uri).body(RequestBody::empty()).unwrap()).await
    }

    async fn post(&self, uri: &str, content_type: &str, body: &'static str) -> String {
        self.send(http::Request::post(uri).header("Content-Type", content_type).body(body.into()).unwrap()).await
    }
}

#[derive(Serialize, Deserialize)]
struct Todo {
    id: u32,
}

#[derive(Clone, Default)]
struct Trace(Arc<Mutex<Vec<String>>>);

impl Trace {
    fn add(&self, entry: String) {
        self.0.lock().push(entry);
    }

    fn take(&self) -> String {
        std::mem::take(&mut *self.0.lock()).join(" | ")
    }

    /// Adds a filter that says what it sees.
    fn on<B: IEndpointConventionBuilder>(&self, builder: &B, name: &'static str) {
        let trace = self.clone();
        builder.add_endpoint_filter(move |context, next| {
            let trace = trace.clone();
            async move {
                let http_context = context.http_context.clone();
                trace.add(format!("{name}> {}", context.arguments.count()));
                let result = next.invoke(context).await?;
                let value = result.value::<Value>()?.map_or("empty".to_owned(), |value| value.to_string());
                trace.add(format!("{name}< {value} {}", http_context.response().status_code()));
                Ok(result)
            }
        });
    }
}

#[tokio::test]
async fn groups_come_first_and_then_the_order_of_adding() {
    let app = TestApp::new();
    let trace = Trace::default();
    let outer = app.map_group("/m");
    let inner = outer.map_group("/n");
    let endpoint = inner.map_get("/str/{id}", |FromRoute(id): FromRoute<u32>| format!("hello {id}"));
    trace.on(&endpoint, "a");
    trace.on(&endpoint, "b");
    trace.on(&inner, "inner");
    trace.on(&outer, "outer");
    outer.map_get("/void", || {});
    outer.map_get("/json", async || Json(Todo { id: 1 }));
    outer.map_get("/plain", || "plain").add_endpoint_filter_factory(|factory, next| {
        assert!(factory.parameters.is_empty());
        next
    });
    app.map_get("/none", || "none");
    let app = app.start().unwrap();

    assert_eq!(app.get("/m/n/str/5").await, "200 text/plain hello 5");
    let hello = "\"hello 5\" 200";
    assert_eq!(
        trace.take(),
        format!("outer> 1 | inner> 1 | a> 1 | b> 1 | b< {hello} | a< {hello} | inner< {hello} | outer< {hello}")
    );
    assert_eq!(app.get("/m/void").await, "200 -");
    assert_eq!(trace.take(), "outer> 0 | outer< empty 200");
    assert_eq!(app.get("/m/json").await, r#"200 application/json {"id":1}"#);
    assert_eq!(trace.take(), r#"outer> 0 | outer< {"id":1} 200"#);
    assert_eq!(app.get("/none").await, "200 text/plain none");
    assert_eq!(trace.take(), "");
    // Parameters that don't bind keep the filters from running.
    assert_eq!(app.get("/m/n/str/x").await, "400 -");
    assert_eq!(trace.take(), "");
}

#[tokio::test]
async fn filters_answer_and_change() {
    let app = TestApp::new();
    app.map_get("/short", || -> &'static str { unreachable!() }).add_endpoint_filter(|_, _| async {
        tokio::task::yield_now().await;
        Ok(Results::text("short"))
    });
    app.map_get("/throw", || -> Result<String> { Err(Exception::new("boom")) }).add_endpoint_filter(
        |context, next| async move {
            match next.invoke(context).await {
                Err(error) => {
                    Ok(Results::problem_with(ProblemDetails::new().with_status(409).with_detail(&*error.message())))
                }
                result => result,
            }
        },
    );
    app.map_get("/set/{id}", |FromRoute(id): FromRoute<u32>| format!("v{id}")).add_endpoint_filter(
        |mut context, next| async move {
            context.get_argument_mut::<FromRoute<u32>>(0)?.0 = 99;
            next.invoke(context).await
        },
    );
    app.map_get("/status", || -> &'static str { unreachable!() }).add_endpoint_filter(|context, next| async move {
        context.http_context.response().set_status_code(404)?;
        next.invoke(context).await
    });
    app.map_get("/wrap", || Results::created("/x", ('b', Decimal::MAX_VALUE, u128::MAX))).add_endpoint_filter(
        |context, next| async move {
            let mut result = next.invoke(context).await?;
            let data: Option<Box<RawValue>> = result.value()?;
            result.set_value(HashMap::from([("data", data)]))?;
            Ok(result)
        },
    );
    app.map_post("/body", |FromBody(todo): FromBody<Todo>| Json(todo)).add_endpoint_filter(
        |context, next| async move {
            if context.arguments.of_type::<FromBody<Todo>>().any(|todo| todo.id == 0) {
                return Ok(Results::validation_problem([("id", ["No."])]));
            }
            next.invoke(context).await
        },
    );
    let delegate = RequestDelegate::new(|context| async move { context.response().write_async("rd").await });
    app.routes().add_delegate("/delegate", None, 0, Ok(delegate)).add_endpoint_filter(|context, next| async move {
        context.get_argument::<HttpContext>(0)?.response().headers().set("Content-Type", "text/x")?;
        next.invoke(context).await
    });
    let app = app.start().unwrap();

    assert_eq!(app.get("/short").await, "200 text/plain short");
    assert_eq!(
        app.get("/throw").await,
        r#"409 application/problem+json {"type":"https://tools.ietf.org/html/rfc9110#section-15.5.10","title":"Conflict","status":409,"detail":"boom"}"#
    );
    assert_eq!(app.get("/set/1").await, "200 text/plain v99");
    assert_eq!(app.get("/status").await, "404 -");
    assert_eq!(
        app.get("/wrap").await,
        format!(r#"201 application/json {{"data":["b",{},{}]}}"#, Decimal::MAX_VALUE, u128::MAX)
    );
    assert_eq!(app.get("/delegate").await, "200 text/x rd");
    assert_eq!(app.post("/body", "application/json", r#"{"id":1}"#).await, r#"200 application/json {"id":1}"#);
    assert!(app.post("/body", "application/json", r#"{"id":0}"#).await.starts_with("400 application/problem+json"));
    assert_eq!(app.post("/body", "application/json", "{bad").await, "400 -");
    assert_eq!(app.post("/body", "text/plain", "{}").await, "415 -");
}

#[tokio::test]
async fn the_page_for_an_error_runs_with_filters() {
    let app = TestApp::new();
    app.builder.use_(|context, next| async move {
        context.response().set_status_code(500)?;
        next.invoke(context).await
    });
    app.map_get("/error", || "sorry").add_endpoint_filter(|context, next| async move { next.invoke(context).await });
    assert_eq!(app.start().unwrap().get("/error").await, "500 text/plain sorry");
}

#[tokio::test]
async fn arguments_have_a_type() {
    let app = TestApp::new();
    let errors = Trace::default();
    let seen = errors.clone();
    app.map_get("/{id}", |_: FromRoute<u32>| {}).add_endpoint_filter(move |mut context, next| {
        let errors = seen.clone();
        async move {
            let wrong_type = context.get_argument::<u32>(0).unwrap_err();
            assert_eq!(*wrong_type.kind(), ExceptionKind::InvalidCastException);
            errors.add(wrong_type.message().to_string());
            let missing = context.get_argument_mut::<u32>(1).unwrap_err();
            assert_eq!(*missing.kind(), ExceptionKind::ArgumentOutOfRangeException);
            next.invoke(context).await
        }
    });
    assert_eq!(app.start().unwrap().get("/1").await, "200 -");
    let error = errors.take();
    assert!(error.contains("FromRoute<u32>`, not a `u32`"), "{error}");
}

trait IGreeting: Send + Sync {
    fn text(&self) -> String;
}

struct Greeting;

impl IGreeting for Greeting {
    fn text(&self) -> String {
        "injected".to_owned()
    }
}

#[derive(Injectable)]
struct GreetingFilter {
    greeting: Arc<dyn IGreeting>,
}

impl IEndpointFilter for GreetingFilter {
    async fn invoke_async(
        self: Arc<Self>,
        _: EndpointFilterInvocationContext,
        _: EndpointFilterDelegate,
    ) -> Result<HttpResult> {
        self.greeting.text().into_http_result()
    }
}

#[tokio::test]
async fn filters_get_services() {
    let mut app = TestApp::new();
    app.services.add_singleton_instance::<dyn IGreeting>(Arc::new(Greeting));
    app.map_get("/type", || "").add_endpoint_filter_type::<GreetingFilter>();
    app.map_get("/instance", || "").add_endpoint_filter_instance(GreetingFilter { greeting: Arc::new(Greeting) });
    app.map_get("/factory", |_: FromQuery<Todo>, _: HttpContext| "").add_endpoint_filter_factory(|factory, _| {
        let greeting = factory.application_services.get_required_service::<dyn IGreeting>().unwrap().text();
        let index = factory.parameters.iter().position(|parameter| parameter.is::<HttpContext>());
        assert_eq!((factory.parameters.len(), index), (2, Some(1)));
        EndpointFilterDelegate::new(move |_| std::future::ready(Ok(Results::text(greeting.clone()))))
    });
    let app = app.start().unwrap();
    for path in ["/type", "/instance", "/factory?id=1"] {
        assert_eq!(app.get(path).await, "200 text/plain injected", "{path}");
    }
}
