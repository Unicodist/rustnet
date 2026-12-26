//! Endpoints through the whole pipeline, without a server.

use http_body_util::BodyExt;
use rustnet_aspnetcore_http::*;
use rustnet_aspnetcore_routing::*;
use rustnet_extensions_dependency_injection::*;
use rustnet_extensions_logging_abstractions::NullLoggerFactory;
use rustnet_extensions_options::OptionsServiceCollectionExtensions;
use rustnet_system::{DateOnly, Decimal, Exception, ExceptionKind, Guid, Result};
use rustnet_threading::CancellationToken;
use serde::{Deserialize, Serialize};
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
    async fn send(&self, request: http::Request<RequestBody>) -> (u16, http::HeaderMap, String) {
        let response = self.app.process_request(request, Arc::default(), 1).await.unwrap();
        let (parts, body) = response.into_parts();
        let body = body.collect().await.unwrap().to_bytes();
        (parts.status.as_u16(), parts.headers, String::from_utf8(body.to_vec()).unwrap())
    }

    /// `"{status} {body}"`
    async fn get(&self, uri: &str) -> String {
        let (status, _, body) = self.send(http::Request::get(uri).body(RequestBody::empty()).unwrap()).await;
        format!("{status} {body}").trim_end().to_owned()
    }

    async fn post(&self, uri: &str, content_type: &str, body: &'static str) -> String {
        let request = http::Request::post(uri).header("Content-Type", content_type).body(body.into()).unwrap();
        let (status, _, body) = self.send(request).await;
        format!("{status} {body}").trim_end().to_owned()
    }
}

#[derive(Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
struct Todo {
    id: u32,
    is_done: bool,
}

struct Store(&'static str);

async fn named(FromRoute(id): FromRoute<u32>, store: Arc<Store>) -> HttpResult {
    Results::ok(Todo { id, is_done: store.0 == "main" })
}

#[tokio::test]
async fn every_kind_of_handler() {
    let mut app = TestApp::new();
    app.services.add_singleton_instance(Arc::new(Store("main")));
    app.map_get("/text", || "Hello World!");
    app.map_get("/string", || async { String::from("async") });
    app.map_get("/unit", || async {});
    app.map_get("/json", || Json(vec![1, 2]));
    app.map_get("/context", |context: HttpContext| async move { context.response().write_async("direct").await });
    app.map_get("/named/{id}", named);
    app.map_get("/fails", || -> Result<&'static str> { Err(Exception::invalid_operation("no")) });
    app.map_get("/panics", || async {
        if true {
            panic!("boom")
        }
    });
    app.map_get("/both", |response: HttpResponse, token: CancellationToken| async move {
        response.set_status_code(StatusCodes::STATUS_418_IM_A_TEAPOT)?;
        Ok::<_, Exception>(format!("{}", token.is_cancellation_requested()))
    });
    let app = app.start().unwrap();
    assert_eq!(app.get("/text").await, "200 Hello World!");
    assert_eq!(app.get("/string").await, "200 async");
    assert_eq!(app.get("/unit").await, "200");
    assert_eq!(app.get("/json").await, "200 [1,2]");
    assert_eq!(app.get("/context").await, "200 direct");
    assert_eq!(app.get("/named/7").await, r#"200 {"id":7,"isDone":true}"#);
    assert_eq!(app.get("/named/x").await, "400");
    assert_eq!(app.get("/fails").await, "500");
    assert_eq!(app.get("/panics").await, "500");
    assert_eq!(app.get("/both").await, "418 false");
    assert_eq!(app.get("/nope").await, "404");
    let (status, headers, _) = app.send(http::Request::put("/text").body(RequestBody::empty()).unwrap()).await;
    assert_eq!((status, headers["allow"].to_str().unwrap()), (405, "GET"));
}

/// `Guid`, dates and `Decimal` in the route, the request and the response.
#[tokio::test]
async fn system_types() {
    #[derive(Serialize, Deserialize)]
    struct Payment {
        due: DateOnly,
        amount: Decimal,
    }
    let app = TestApp::new();
    app.map_post("/orders/{id:guid}", |FromRoute(id): FromRoute<Guid>, FromBody(payment): FromBody<Payment>| {
        Json((id, payment.due, payment.amount * 2))
    });
    let app = app.start().unwrap();
    let uri = "/orders/0f8fad5b-d9cb-469f-a165-70867728950e";
    let json = "application/json";
    assert_eq!(
        app.post(uri, json, r#"{"due":"2026-12-24","amount":19.90}"#).await,
        r#"200 ["0f8fad5b-d9cb-469f-a165-70867728950e","2026-12-24",39.80]"#
    );
    assert_eq!(app.post(uri, json, r#"{"due":"12/24/2026","amount":19.90}"#).await, "400");
}

#[tokio::test]
async fn parameters_bind_from_each_source() {
    #[derive(Deserialize)]
    struct Paging {
        page: Option<i32>,
        size: i32,
    }
    #[derive(Deserialize)]
    struct Headers {
        x_tenant: String,
    }
    let app = TestApp::new();
    app.map_get("/r/{a}/{b?}", |FromRoute(a): FromRoute<String>, FromRoute(b): FromRoute<Option<i32>>| {
        format!("{a} {b:?}")
    });
    app.map_get("/q", |query: FromQuery<Paging>| format!("{:?} {}", query.page, query.size));
    app.map_get("/h", |FromHeader(h): FromHeader<Headers>| h.x_tenant);
    app.map_post("/b", |FromBody(todo): FromBody<Todo>| format!("{todo:?}"));
    app.map_post("/o", |todo: Option<FromBody<Todo>>| format!("{}", todo.is_some()));
    app.map_post("/raw", |body: RequestBody| async move {
        Ok::<_, Exception>(body.read_to_end_async().await?.len().to_string())
    });
    app.map_get("/s", |missing: Option<Arc<Store>>| format!("{}", missing.is_none()));
    app.map_get("/missing", |_store: Arc<Store>| "unreachable");
    let app = app.start().unwrap();
    assert_eq!(app.get("/r/x%20y/5").await, "200 x y Some(5)");
    assert_eq!(app.get("/r/x").await, "200 x None");
    assert_eq!(app.get("/r/x/y").await, "400");
    assert_eq!(app.get("/q?size=3&PAGE=2").await, "200 Some(2) 3");
    assert_eq!(app.get("/q").await, "400");
    assert_eq!(app.get("/h").await, "400");
    let request = http::Request::get("/h").header("X-Tenant", "acme").body(RequestBody::empty()).unwrap();
    assert_eq!(app.send(request).await.2, "acme");
    let json = "application/json; charset=utf-8";
    assert_eq!(app.post("/b", json, r#"{"id":1,"isDone":true}"#).await, "200 Todo { id: 1, is_done: true }");
    assert_eq!(app.post("/b", json, r#"{"id":1"#).await, "400");
    assert_eq!(app.post("/b", json, "").await, "400");
    assert_eq!(app.post("/b", "text/plain", "{}").await, "415");
    assert_eq!(app.post("/o", json, "").await, "200 false");
    assert_eq!(app.post("/raw", "x/y", "12345").await, "200 5");
    assert_eq!(app.get("/s").await, "200 true");
    assert_eq!(app.get("/missing").await, "500");
}

#[tokio::test]
async fn groups_methods_fallbacks_and_metadata() {
    let app = TestApp::new();
    app.use_(|context, next| async move {
        next.invoke(context.clone()).await?;
        if let Some(name) =
            context.get_endpoint().and_then(|e| e.metadata().get_metadata::<EndpointNameMetadata>().cloned())
        {
            context.items().set("name", name.0);
        }
        Ok(())
    });
    let api = app.map_group("/api/{tenant}");
    api.with_tags(["api"]);
    let todos = api.map_group("todos");
    todos.map_get("/", |context: HttpContext, FromRoute(tenant): FromRoute<String>| {
        let endpoint = context.get_endpoint().unwrap();
        let tags = endpoint.metadata().get_metadata::<TagsMetadata>().unwrap();
        format!("{tenant} {:?} {}", tags.0, endpoint.display_name())
    });
    todos.map_delete("/{id}", |FromRoute((tenant, id)): FromRoute<(String, u8)>| format!("{tenant} {id}"));
    app.map_fallback(|| "fallback");
    let app = app.start().unwrap();
    assert_eq!(app.get("/api/acme/todos").await, r#"200 acme ["api"] HTTP: GET /api/{tenant}/todos"#);
    let request = |method: &str, uri: &str| http::Request::builder().method(method).uri(uri).body(RequestBody::empty());
    assert_eq!(app.send(request("DELETE", "/api/acme/todos/9").unwrap()).await.2, "acme 9");
    // The fallback accepts any method, so there is no 405 here, as in .NET.
    assert_eq!(app.send(request("POST", "/api/acme/todos").unwrap()).await.2, "fallback");
    assert_eq!(app.get("/x/y").await, "200 fallback");
    assert_eq!(app.get("/x/app.js").await, "404");
}

#[tokio::test]
async fn mistakes_fail_the_start() {
    let error = |configure: fn(&TestApp)| {
        let app = TestApp::new();
        configure(&app);
        app.start().err().expect("the application should not start")
    };
    assert!(error(|app| drop(app.map_get("/{a", || ""))).message().contains("incomplete parameter"));
    let unknown = error(|app| drop(app.map_get("/{a:even}", || "")));
    assert!(unknown.inner_exception().unwrap().message().contains("'even'"));
    let twice = error(|app| drop(app.map_post("/", |_a: FromBody<u8>, _b: RequestBody| "")));
    assert!(twice.is(&ExceptionKind::InvalidOperationException), "{twice}");
}

#[tokio::test]
async fn custom_constraints_come_from_the_options() {
    let mut app = TestApp::new();
    app.services.configure::<RouteOptions>(|options| {
        options.add_constraint("even", |value: &str| value.parse::<i32>().is_ok_and(|n| n % 2 == 0));
    });
    app.map_get("/{n:even}", || "even");
    app.map_get("/{n}", || "other");
    let app = app.start().unwrap();
    assert_eq!(app.get("/4").await, "200 even");
    assert_eq!(app.get("/5").await, "200 other");
}

/// Whether an endpoint asks cookie authentication for a status in place of a
/// redirect.
fn is_cookie_redirect_disabled(map: impl FnOnce(&EndpointRoutes) -> RouteHandlerBuilder) -> bool {
    let source = Arc::new(EndpointDataSource::new());
    map(&EndpointRoutes::new(source.clone()));
    let endpoints = source.endpoints().unwrap();
    let metadata = endpoints[0].metadata();
    metadata.get_metadata::<DisableCookieRedirectMetadata>().is_some()
        && metadata.get_metadata::<AllowCookieRedirectAttribute>().is_none()
}

#[test]
fn json_endpoints_disable_cookie_redirects() {
    use is_cookie_redirect_disabled as disabled;
    assert!(disabled(|routes| routes.map_get("/", || async { Json(1) })));
    assert!(disabled(|routes| routes.map_get("/", || async { Result::Ok(Json(1)) })));
    assert!(disabled(|routes| routes.map_post("/", |FromBody(_): FromBody<u32>| async { "" })));
    assert!(disabled(|routes| routes.map_post("/", |_: Option<FromBody<u32>>| async { "" })));
    assert!(!disabled(|routes| routes.map_get("/", || "text")));
    assert!(!disabled(|routes| routes.map_get("/", || async { Results::ok(1) })));
    assert!(disabled(|routes| routes.map_get("/", || "text").disable_cookie_redirect().clone()));
    assert!(!disabled(|routes| routes.map_get("/", || async { Json(1) }).allow_cookie_redirect().clone()));
}
