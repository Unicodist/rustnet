//! Controllers, without a server. The expected answers are those of ASP.NET
//! Core 10, to which the same controller in C# was compared.

#![forbid(unsafe_code)]

use http_body_util::BodyExt;
use rustnet_aspnetcore_http::*;
use rustnet_aspnetcore_mvc::*;
use rustnet_aspnetcore_routing::*;
use rustnet_extensions_dependency_injection::*;
use rustnet_extensions_logging_abstractions::{Logger, NullLoggerFactory};
use rustnet_system::{Exception, Guid, Result};
use serde::{Deserialize, Serialize};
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
        use rustnet_aspnetcore_routing::EndpointRoutingApplicationBuilderExtensions;
        self.builder.use_routing().use_endpoints();
        let pipeline = self.builder.build(&services)?;
        let scopes = services.get_required_service::<dyn IServiceScopeFactory>()?;
        Ok(Running { app: HostingApplication::new(pipeline, scopes, &NullLoggerFactory), _services: services })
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

    /// Sends a request with a body. Without a content type, there is no
    /// `Content-Type` header.
    async fn send_body(&self, method: &str, uri: &str, content_type: &str, body: &'static str) -> String {
        let mut request = http::Request::builder().method(method).uri(uri);
        if !content_type.is_empty() {
            request = request.header("Content-Type", content_type);
        }
        let body = if body.is_empty() { RequestBody::empty() } else { body.into() };
        let (status, _, body) = self.send(request.body(body).unwrap()).await;
        format!("{status} {body}").trim_end().to_owned()
    }

    async fn post(&self, uri: &str, body: &'static str) -> String {
        self.send_body("POST", uri, "application/json", body).await
    }

    /// The errors in a `ValidationProblemDetails` response, or the whole of
    /// another response.
    async fn errors(&self, uri: &str) -> String {
        errors(&self.get(uri).await)
    }
}

fn errors(response: &str) -> String {
    let Some(json) = response.strip_prefix("400 ") else { return response.to_owned() };
    let problem: serde_json::Value = serde_json::from_str(json).unwrap();
    assert_eq!(problem["title"], "One or more validation errors occurred.");
    assert_eq!(problem["type"], "https://tools.ietf.org/html/rfc9110#section-15.5.1");
    assert!(problem["traceId"].is_string());
    problem["errors"].to_string()
}

#[derive(Serialize, Deserialize, Clone)]
struct Todo {
    id: u32,
    title: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum Sort {
    Newest,
    Price,
}

#[derive(Deserialize)]
struct Paging {
    page: Option<u32>,
    size: u32,
}

trait IStore: Send + Sync {
    fn name(&self) -> &'static str;
}

#[derive(Injectable)]
#[injectable(implements(dyn IStore))]
struct Store;

impl IStore for Store {
    fn name(&self) -> &'static str {
        "store"
    }
}

#[derive(Injectable)]
struct TodosController {
    store: Arc<dyn IStore>,
    _logger: Logger<TodosController>,
}

#[api_controller]
#[route("api/[controller]")]
#[tags("todo")]
impl TodosController {
    #[http_get]
    async fn all(&self, page: Option<u32>, q: Option<String>, sort: Option<Sort>) -> Vec<Todo> {
        let title = match sort {
            Some(Sort::Price) => "price",
            Some(Sort::Newest) => "newest",
            None => q.as_deref().unwrap_or("none"),
        };
        vec![Todo { id: page.unwrap_or(0), title: title.to_owned() }]
    }

    #[http_get("{id}", name = "GetTodo")]
    #[metadata(Marker("get"))]
    fn get(&self, id: u32) -> ActionResult<Todo> {
        match id {
            1 => Todo { id, title: self.title() }.into(),
            _ => Results::not_found().into(),
        }
    }

    // Not an action.
    fn title(&self) -> String {
        self.store.name().to_owned()
    }

    #[http_post]
    async fn create(&self, todo: Todo) -> HttpResult {
        Results::created(format!("/api/todos/{}", todo.id), todo)
    }

    #[http_put("{id}")]
    async fn replace(&self, id: u32, todo: Option<Todo>) -> Result<String> {
        Ok(format!("{id} {}", todo.map_or("nothing".to_owned(), |todo| todo.title)))
    }

    #[http_post("tags")]
    async fn list(&self, tags: Vec<String>) -> String {
        tags.join("|")
    }

    #[http_get("two/{a}")]
    fn two(&self, a: i32, b: i32, c: String, #[from_header(name = "X-Num")] n: Option<i32>) -> String {
        format!("{a} {b} {c} {n:?}")
    }

    #[http_get("paging")]
    fn paging(&self, #[from_query] paging: Paging) -> String {
        format!("{:?} {}", paging.page, paging.size)
    }

    #[http_get("query")]
    fn query(&self, #[from_query] tag: Vec<i32>, #[from_query(name = "x-y")] other: Option<String>) -> String {
        format!("{tag:?} {other:?}")
    }

    #[http_get("headers")]
    fn headers(&self, #[from_header] x_list: Vec<String>, #[from_header] x_one: String) -> String {
        format!("{} {x_one}", x_list.join("|"))
    }

    #[http_get("defaults")]
    fn defaults(&self, #[default_value(7)] page: u32, #[default_value("z".to_owned())] q: String) -> String {
        format!("{page} {q}")
    }

    #[http_get("services")]
    async fn services(
        &self,
        store: Arc<dyn IStore>,
        #[from_services] explicit: Arc<dyn IStore>,
        missing: Option<Arc<Todo>>,
        context: HttpContext,
        FromQuery(query): FromQuery<HashMap<String, String>>,
    ) -> std::result::Result<&'static str, Exception> {
        assert!(Arc::ptr_eq(&store, &explicit) && Arc::ptr_eq(&store, &self.store));
        assert!(missing.is_none() && query.is_empty());
        assert_eq!(context.request().path().value(), "/api/todos/services");
        tokio::task::yield_now().await;
        Ok(store.name())
    }
}

#[derive(Debug, PartialEq)]
struct Marker(&'static str);

fn todos() -> Running {
    let mut app = TestApp::new();
    app.services.add_scoped::<dyn IStore, Store>().add_logging_null().add_controllers();
    app.map_controller::<TodosController>();
    app.start().unwrap()
}

trait NullLogging {
    fn add_logging_null(&mut self) -> &mut Self;
}

impl NullLogging for ServiceCollection {
    fn add_logging_null(&mut self) -> &mut Self {
        use rustnet_extensions_logging_abstractions::ILoggerFactory;
        self.add_singleton_instance::<dyn ILoggerFactory>(Arc::new(NullLoggerFactory))
    }
}

#[tokio::test]
async fn parameters_come_from_where_their_type_and_name_say() {
    let app = todos();
    assert_eq!(app.get("/api/todos").await, r#"200 [{"id":0,"title":"none"}]"#);
    assert_eq!(app.get("/API/Todos?PAGE=3&q=hi").await, r#"200 [{"id":3,"title":"hi"}]"#);
    assert_eq!(app.get("/api/todos?page=&sort=PRICE").await, r#"200 [{"id":0,"title":"price"}]"#);
    assert_eq!(app.get("/api/todos?page=1&page=2").await, r#"200 [{"id":1,"title":"none"}]"#);
    assert_eq!(app.get("/api/todos/1").await, r#"200 {"id":1,"title":"store"}"#);
    assert_eq!(app.get("/api/todos/two/1?b=2&c=x").await, "200 1 2 x None");
    assert_eq!(app.get("/api/todos/paging?size=5").await, "200 None 5");
    assert_eq!(app.get("/api/todos/paging?size=5&page=").await, "200 None 5");
    assert_eq!(app.get("/api/todos/query").await, "200 [] None");
    assert_eq!(app.get("/api/todos/query?tag=1&tag=2&x-y=a&other=b").await, r#"200 [1, 2] Some("a")"#);
    assert_eq!(app.get("/api/todos/defaults").await, "200 7 z");
    assert_eq!(app.get("/api/todos/defaults?page=8&q=").await, "200 8 z");
    assert_eq!(app.get("/api/todos/services").await, "200 store");

    let request = http::Request::get("/api/todos/headers").header("X-List", "a, b").header("X-List", "c");
    let request = request.header("X-One", "d, e").body(RequestBody::empty()).unwrap();
    assert_eq!(app.send(request).await.2, "a|b|c d, e");
}

#[tokio::test]
async fn bodies() {
    let app = todos();
    assert_eq!(app.post("/api/todos", r#"{"id":4,"title":"t"}"#).await, r#"201 {"id":4,"title":"t"}"#);
    assert_eq!(app.post("/api/todos", "\u{feff}{\"id\":4,\"title\":\"t\"}").await, r#"201 {"id":4,"title":"t"}"#);
    assert_eq!(app.post("/api/todos/tags", r#"["a","b"]"#).await, "200 a|b");

    let malformed = errors(&app.post("/api/todos", r#"{"id":"x"}"#).await);
    assert!(malformed.contains(r#""$":["invalid type"#), "{malformed}");
    assert!(malformed.contains(r#""todo":["The todo field is required."]"#), "{malformed}");
    let missing = r#"{"":["A non-empty request body is required."],"todo":["The todo field is required."]}"#;
    assert_eq!(errors(&app.post("/api/todos", "null").await), missing);
    assert_eq!(errors(&app.post("/api/todos", "").await), missing);

    for (content_type, body) in [("text/plain", "{}"), ("", "{}"), ("", "")] {
        let answer = app.send_body("POST", "/api/todos", content_type, body).await;
        assert!(answer.starts_with("415 {") && answer.contains("Unsupported Media Type"), "{answer}");
    }

    // An optional one.
    for (content_type, body, answer) in [
        ("application/json", r#"{"id":4,"title":"t"}"#, "200 1 t"),
        ("application/json", "null", "200 1 nothing"),
        ("application/json", "", "200 1 nothing"),
        ("text/plain", "", "200 1 nothing"),
        ("", "", "200 1 nothing"),
    ] {
        assert_eq!(app.send_body("PUT", "/api/todos/1", content_type, body).await, answer);
    }
    assert!(app.send_body("PUT", "/api/todos/1", "text/plain", "{}").await.starts_with("415 "));
}

#[tokio::test]
async fn every_parameter_that_does_not_bind_is_listed() {
    let app = todos();
    assert_eq!(app.errors("/api/todos/abc").await, r#"{"id":["The value 'abc' is not valid."]}"#);
    assert_eq!(
        app.errors("/api/todos?page=x&sort=bad").await,
        r#"{"page":["The value 'x' is not valid."],"sort":["The value 'bad' is not valid."]}"#
    );
    assert_eq!(
        app.errors("/api/todos/two/x?b=&c=%20").await,
        r#"{"a":["The value 'x' is not valid."],"b":["The value '' is invalid."],"c":["The c field is required."]}"#
    );
    assert_eq!(app.errors("/api/todos/paging?page=1").await, r#"{"size":["The size field is required."]}"#);
    assert_eq!(app.errors("/api/todos/paging?size=x").await, r#"{"size":["The value 'x' is not valid."]}"#);
    assert_eq!(app.errors("/api/todos/query?tag=1&tag=z").await, r#"{"tag":["The value 'z' is not valid."]}"#);
    assert_eq!(app.errors("/api/todos/headers").await, r#"{"x_one":["The x_one field is required."]}"#);
}

#[derive(Injectable)]
struct ResultsController;

#[api_controller]
impl ResultsController {
    #[http_get("nothing")]
    fn nothing(&self) {}
    #[http_get("text")]
    fn text(&self) -> Option<&'static str> {
        Some("text")
    }
    #[http_get("none")]
    fn none(&self) -> Option<Todo> {
        None
    }
    #[http_get("none-text")]
    async fn none_text(&self) -> Result<Option<String>> {
        Ok(None)
    }
    #[http_get("none-action-result")]
    fn none_action_result(&self) -> ActionResult<Option<Todo>> {
        None.into()
    }
    #[http_get("number")]
    fn number(&self) -> Result<i32> {
        Ok(5)
    }
    #[http_get("opaque")]
    fn opaque(&self) -> impl IResult + use<> {
        Json([1])
    }
    #[http_get("fails")]
    async fn fails(&self) -> Result<Vec<Todo>> {
        Err(bad_http_request_exception("no", 418))
    }
    #[http_get("status/{code}")]
    fn status(&self, code: u16) -> Result<HttpResult> {
        Ok(Results::status_code(code))
    }
    #[http_get("with-body")]
    fn with_body(&self) -> HttpResult {
        Results::not_found_with("gone")
    }
    #[http_get("by-hand")]
    fn by_hand(&self, context: HttpContext) -> Result<()> {
        context.response().set_status_code(404)
    }
}

#[tokio::test]
async fn what_actions_return() {
    // Works without `add_controllers`.
    let app = TestApp::new();
    app.map_controller::<ResultsController>();
    let app = app.start().unwrap();
    for (uri, answer) in [
        ("/nothing", "200"),
        ("/text", "200 text"),
        ("/none", "204"),
        ("/none-text", "204"),
        ("/none-action-result", "204"),
        ("/number", "200 5"),
        ("/opaque", "200 [1]"),
        ("/fails", "418"),
        ("/status/204", "204"),
        ("/with-body", r#"404 "gone""#),
        ("/by-hand", "404"),
    ] {
        assert_eq!(app.get(uri).await, answer, "{uri}");
    }
    let answer = app.get("/status/409").await;
    assert!(answer.starts_with(r#"409 {"type":"https://tools.ietf.org/html/rfc9110#section-15.5.10","title":"Conflict","status":409,"traceId":""#), "{answer}");
}

#[derive(Injectable)]
struct RoutesController;

#[api_controller]
#[route("one/[controller]")]
#[route("two")]
impl RoutesController {
    #[http_get("[action]")]
    fn get_all_async(&self) -> &'static str {
        "action"
    }
    #[http_get("renamed/[action]")]
    #[action_name("Other")]
    fn renamed(&self) -> &'static str {
        "renamed"
    }
    #[http_get("a")]
    #[route("b")]
    #[http_post]
    fn mixed(&self) -> &'static str {
        "mixed"
    }
    #[http_put]
    #[http_patch]
    fn both(&self) -> &'static str {
        "both"
    }
    #[route("/any")]
    fn any(&self) -> &'static str {
        "any"
    }
    #[accept_verbs("GET", "PURGE", route = "~/verbs")]
    fn verbs(&self) -> &'static str {
        "verbs"
    }
    #[http_get("files/{*path}")]
    fn files(&self, path: String, #[from_route(name = "path")] again: String) -> String {
        format!("{path} {again}")
    }
    #[http_get("optional/{type?}")]
    fn optional(&self, r#type: Option<String>) -> String {
        format!("{:?}", r#type)
    }
}

#[tokio::test]
async fn routes() {
    let app = TestApp::new();
    app.map_group("/v1").map_controller::<RoutesController>();
    let app = app.start().unwrap();
    for (method, uri, answer) in [
        ("GET", "/v1/one/routes/getall", "200 action"),
        ("GET", "/v1/two/GetAll", "200 action"),
        ("GET", "/v1/two/renamed/other", "200 renamed"),
        ("GET", "/v1/two/a", "200 mixed"),
        ("POST", "/v1/two/a", "405"),
        ("POST", "/v1/two/b", "200 mixed"),
        ("GET", "/v1/two/b", "405"),
        ("PUT", "/v1/two", "200 both"),
        ("PATCH", "/v1/one/routes", "200 both"),
        ("DELETE", "/v1/any", "200 any"),
        ("PURGE", "/v1/verbs", "200 verbs"),
        ("GET", "/v1/two/files/a/b", "200 a/b a/b"),
        ("GET", "/v1/two/optional", "200 None"),
        ("GET", "/v1/two/optional/x", "200 Some(\"x\")"),
    ] {
        assert_eq!(app.send_body(method, uri, "", "").await, answer, "{method} {uri}");
    }
}

#[derive(Injectable)]
struct CrudController<T: Send + Sync + 'static> {
    items: Arc<Vec<T>>,
}

#[api_controller]
#[route("generic")]
impl<T: Serialize + serde::de::DeserializeOwned + Clone + Send + Sync + 'static> CrudController<T> {
    #[http_get("{index}")]
    async fn get(&self, index: usize) -> Option<T> {
        self.items.get(index).cloned()
    }
    #[http_post]
    async fn echo(&self, #[from_body] item: T) -> Json<T> {
        Json(item)
    }
}

#[tokio::test]
async fn generic_controllers() {
    let mut app = TestApp::new();
    app.services.add_singleton_instance(Arc::new(vec![Todo { id: 1, title: "a".into() }]));
    app.map_controller::<CrudController<Todo>>();
    let app = app.start().unwrap();
    assert_eq!(app.get("/generic/0").await, r#"200 {"id":1,"title":"a"}"#);
    assert_eq!(app.get("/generic/1").await, "204");
    assert_eq!(app.post("/generic", r#"{"id":2,"title":"b"}"#).await, r#"200 {"id":2,"title":"b"}"#);
}

mod found {
    use super::*;

    #[derive(Injectable)]
    pub struct FoundController;

    #[api_controller]
    impl FoundController {
        #[http_get("found/{id:guid}")]
        fn get(&self, id: Guid) -> Guid {
            id
        }
        #[cfg(any())]
        #[http_get("never")]
        fn never(&self) -> DoesNotExist {}
    }
}

#[tokio::test]
async fn map_controllers_finds_them_all() {
    let app = TestApp::new();
    app.map_controllers().with_tags(["all"]);
    let endpoints = app.routes.data_source().endpoints().unwrap();
    let names: Vec<_> = endpoints.iter().map(|endpoint| endpoint.display_name().to_owned()).collect();
    assert!(names.contains(&"controllers::found::FoundController::get".to_owned()), "{names:?}");
    assert!(names.contains(&"controllers::RoutesController::any".to_owned()));
    assert!(!names.iter().any(|name| name.contains("Crud") || name.contains("title")));

    let get = endpoints.iter().find(|endpoint| endpoint.display_name() == "controllers::TodosController::get").unwrap();
    let metadata = get.metadata();
    assert!(metadata.get_metadata::<DisableCookieRedirectMetadata>().is_some());
    let tags: Vec<_> = metadata.get_ordered_metadata::<TagsMetadata>().map(|tags| tags.0[0].as_str()).collect();
    assert_eq!(tags, ["all", "todo"]);
    assert_eq!(metadata.get_metadata::<Marker>(), Some(&Marker("get")));
    assert_eq!(metadata.get_metadata::<EndpointNameMetadata>().unwrap().0, "GetTodo");
    let action = metadata.get_metadata::<Arc<ActionDescriptor>>().unwrap();
    assert_eq!((action.controller_name, action.action_name, action.method_name), ("Todos", "Get", "get"));
    let sources = |name: &str| {
        let endpoint = endpoints.iter().find(|e| e.display_name().ends_with(name)).unwrap();
        let action = endpoint.metadata().get_metadata::<Arc<ActionDescriptor>>().unwrap();
        action.parameters.iter().map(|p| (p.name, p.binding_source, p.is_optional)).collect::<Vec<_>>()
    };
    assert_eq!(sources("::replace"), [("id", BindingSource::Path, false), ("todo", BindingSource::Body, true)]);
    assert_eq!(sources("::services")[1], ("explicit", BindingSource::Services, false));

    let app = app.start().unwrap();
    let id = "0f8fad5b-d9cb-469f-a165-70867728950e";
    assert_eq!(app.get(&format!("/found/{id}")).await, format!("200 \"{id}\""));
}

#[derive(Injectable)]
struct TwoBodiesController<const N: usize>;

#[api_controller]
impl<const N: usize> TwoBodiesController<N> {
    #[http_post("two")]
    fn two(&self, todo: Todo, tags: Vec<String>) -> usize {
        todo.title.len() + tags.len()
    }
}

#[test]
fn two_bodies_fail_when_the_application_starts() {
    let app = TestApp::new();
    app.map_controller::<TwoBodiesController<1>>();
    let error = app.start().err().unwrap().to_string();
    assert!(error.contains("more than one parameter") && error.contains("todo, tags"), "{error}");
}

#[tokio::test]
async fn api_behavior_options() {
    let mut app = TestApp::new();
    app.services.add_controllers().configure_api_behavior_options(|options| {
        options.suppress_map_client_errors = true;
        options.invalid_model_state_response_factory =
            Some(Arc::new(|_context, problem| Results::unprocessable_entity_with(problem.errors)));
    });
    app.map_controller::<ResultsController>();
    let app = app.start().unwrap();
    assert_eq!(app.get("/status/404").await, "404");
    assert_eq!(app.get("/status/x").await, r#"422 {"code":["The value 'x' is not valid."]}"#);
}

#[derive(Injectable)]
struct EdgesController;

#[derive(Deserialize, Serialize)]
#[serde(untagged)]
enum Either {
    Number(u32),
    Text(String),
}

struct Broken;

impl From<Broken> for Exception {
    fn from(_: Broken) -> Self {
        bad_http_request_exception("broken", 409)
    }
}

#[api_controller]
#[route("edges")]
impl EdgesController {
    #[http_get("foreign-error")]
    fn foreign_error(&self) -> std::result::Result<u32, Broken> {
        Err(Broken)
    }
    #[http_get("foreign-ok")]
    fn foreign_ok(&self) -> std::result::Result<HttpResult, Broken> {
        Ok(Results::no_content())
    }
    #[http_get("status-kept")]
    fn status_kept(&self, context: HttpContext) -> Result<u32> {
        context.response().set_status_code(202)?;
        Ok(1)
    }
    #[http_get("status-kept-null")]
    fn status_kept_null(&self, context: HttpContext) -> Result<Option<Todo>> {
        context.response().set_status_code(202)?;
        Ok(None)
    }
    #[http_get("problem")]
    fn problem(&self) -> ProblemDetails {
        ProblemDetails::new().with_status(409)
    }
    #[http_get("action-problem")]
    fn action_problem(&self) -> ActionResult<ProblemDetails> {
        self.problem().into()
    }
    #[http_get("validation-problem")]
    fn validation_problem(&self) -> ActionResult<HttpValidationProblemDetails> {
        HttpValidationProblemDetails::new([("a", ["b"])]).into()
    }
    #[http_get("default")]
    fn default(
        &self,
        #[from_query]
        #[default_value(Paging { page: None, size: 9 })]
        paging: Paging,
    ) -> u32 {
        paging.size
    }
    #[http_get("optional")]
    fn optional(&self, #[from_query] paging: Option<Paging>) -> String {
        format!("{:?}", paging.map(|paging| paging.size))
    }
    #[http_get("either/{id}")]
    fn either(&self, id: Either, #[from_query] other: Option<Either>) -> Json<(Either, Option<Either>)> {
        Json((id, other))
    }
    #[http_get("list")]
    fn list(&self, #[from_query] t: Option<Vec<String>>) -> String {
        format!("{t:?}")
    }
}

#[tokio::test]
async fn edges() {
    let app = TestApp::new();
    app.map_controller::<EdgesController>();
    let app = app.start().unwrap();
    for (uri, answer) in [
        ("foreign-error", "409"),
        ("foreign-ok", "204"),
        ("status-kept", "202 1"),
        ("status-kept-null", "202"),
        ("default", "200 9"),
        ("default?other=1", "200 9"),
        ("default?size=5&size=6", "200 5"),
        ("optional", "200 None"),
        ("optional?size=4", "200 Some(4)"),
        ("either/5", r#"200 ["5",null]"#),
        ("either/x?other=y", r#"200 ["x","y"]"#),
        ("list", "200 None"),
        ("list?t=", "200 None"),
        ("list?t=&t=x", r#"200 Some(["", "x"])"#),
    ] {
        assert_eq!(app.get(&format!("/edges/{uri}")).await, answer, "{uri}");
    }
    assert_eq!(app.errors("/edges/default?page=1").await, r#"{"size":["The size field is required."]}"#);
    assert_eq!(app.errors("/edges/optional?page=1").await, r#"{"size":["The size field is required."]}"#);
    for uri in ["problem", "action-problem"] {
        let request = http::Request::get(format!("/edges/{uri}")).body(RequestBody::empty()).unwrap();
        let (status, headers, _) = app.send(request).await;
        assert_eq!((status, headers["content-type"].to_str().unwrap()), (409, "application/problem+json"));
    }
    assert!(app.get("/edges/validation-problem").await.starts_with("400 "));
}

#[test]
fn a_controller_is_mapped_once_under_a_prefix() {
    let app = TestApp::new();
    app.map_controller::<EdgesController>();
    app.map_group("v2").map_controller::<EdgesController>();
    assert!(app.routes.data_source().endpoints().is_ok());
    app.map_controllers();
    let error = app.start().err().unwrap().to_string();
    assert!(error.contains("EdgesController' is mapped twice"), "{error}");
}

#[tokio::test]
async fn a_missing_service_is_the_applications_mistake() {
    let app = TestApp::new();
    app.map_controller::<TodosController>();
    assert_eq!(app.start().unwrap().get("/api/todos").await, "500");
}
