//! Health check endpoints and middleware, without a server.

use http_body_util::BodyExt;
use rustnet_aspnetcore_health_checks::*;
use rustnet_aspnetcore_http::*;
use rustnet_aspnetcore_routing::*;
use rustnet_extensions_dependency_injection::*;
use rustnet_extensions_logging_abstractions::NullLoggerFactory;
use rustnet_system::Exception;
use std::sync::Arc;

async fn get(
    path: &str,
    add_services: impl FnOnce(&mut ServiceCollection),
    configure: impl FnOnce(&ApplicationBuilder, &EndpointRoutes),
) -> (http::response::Parts, String) {
    let mut services = ServiceCollection::new();
    add_services(&mut services);
    let services = services.build_service_provider().unwrap();
    let source = Arc::new(EndpointDataSource::new());
    let app = ApplicationBuilder::new();
    app.set_property(source.clone());
    app.use_routing();
    configure(&app, &EndpointRoutes::new(source));
    app.use_endpoints();
    let scopes = services.get_required_service::<dyn IServiceScopeFactory>().unwrap();
    let app = HostingApplication::new(app.build(&services).unwrap(), scopes, &NullLoggerFactory);
    let request = http::Request::get(path).body(RequestBody::empty()).unwrap();
    let (parts, body) = app.process_request(request, Arc::default(), 1).await.unwrap().into_parts();
    (parts, String::from_utf8(body.collect().await.unwrap().to_bytes().to_vec()).unwrap())
}

fn checks(services: &mut ServiceCollection) {
    services
        .add_health_checks()
        .add(HealthCheckRegistration::with_function("up", HealthCheckResult::degraded).with_tags(["ready"]))
        .add_async_check("down", |_| async { Err(Exception::io("gone")) });
}

#[tokio::test]
async fn endpoints_answer_with_the_status() {
    let configure = |_: &ApplicationBuilder, routes: &EndpointRoutes| {
        routes.map_health_checks("/all");
        let ready = HealthCheckOptions::default().with_predicate(|check| check.has_tag("ready"));
        routes.map_health_checks_with("/ready", ready);
        let live = HealthCheckOptions { allow_caching_responses: true, ..Default::default() };
        routes.map_health_checks_with("/live", live.with_predicate(|_| false));
        let json = HealthCheckOptions {
            result_status_codes: ResultStatusCodes { unhealthy: 500, ..Default::default() },
            ..Default::default()
        };
        let json = json.with_response_writer(|context, report| async move {
            context.response().write_as_json_async(&report).await
        });
        routes.map_health_checks_with("/json", json);
    };
    let (parts, body) = get("/all", checks, configure).await;
    assert_eq!((parts.status.as_u16(), body.as_str()), (503, "Unhealthy"));
    assert_eq!(parts.headers["content-type"], "text/plain");
    assert_eq!(parts.headers["cache-control"], "no-store, no-cache");
    assert_eq!(parts.headers["pragma"], "no-cache");
    assert_eq!(parts.headers["expires"], "Thu, 01 Jan 1970 00:00:00 GMT");
    let (parts, body) = get("/ready", checks, configure).await;
    assert_eq!((parts.status.as_u16(), body.as_str()), (200, "Degraded"));
    let (parts, body) = get("/live", checks, configure).await;
    assert_eq!((parts.status.as_u16(), body.as_str()), (200, "Healthy"));
    assert!(!parts.headers.contains_key("cache-control"));
    let (parts, body) = get("/json", checks, configure).await;
    let json: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!((parts.status.as_u16(), &json["entries"]["down"]["description"]), (500, &"gone".into()));
}

#[tokio::test]
async fn middleware_answers_one_path() {
    for (path, status) in [("/health", 503), ("/HEALTH/", 503), ("/health/x", 404), ("/healthy", 404), ("/", 404)] {
        let configure = |app: &ApplicationBuilder, _: &EndpointRoutes| {
            app.use_health_checks("/health");
        };
        assert_eq!(get(path, checks, configure).await.0.status.as_u16(), status, "{path}");
    }
}

#[tokio::test]
async fn the_services_are_required() {
    let configure = |_: &ApplicationBuilder, routes: &EndpointRoutes| {
        routes.map_health_checks("/all");
    };
    assert_eq!(get("/all", |_| {}, configure).await.0.status.as_u16(), 500);
}
