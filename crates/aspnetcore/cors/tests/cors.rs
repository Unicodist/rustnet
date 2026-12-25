//! Policies and the middleware, without a server. What browsers get was
//! compared with ASP.NET Core 10.

use rustnet_aspnetcore_cors::*;
use rustnet_aspnetcore_http::*;
use rustnet_aspnetcore_mvc::*;
use rustnet_aspnetcore_routing::*;
use rustnet_extensions_dependency_injection::*;
use rustnet_extensions_logging_abstractions::NullLoggerFactory;
use rustnet_system::{Exception, ExceptionKind, Result, TimeSpan};
use std::sync::Arc;

const SHOP: &str = "https://shop.example.com";
const EVIL: &str = "https://evil.example";

struct App {
    app: HostingApplication,
    _services: ServiceProvider,
}

fn try_start(
    services: impl FnOnce(&mut ServiceCollection),
    configure: impl FnOnce(&ApplicationBuilder),
    map: impl FnOnce(&EndpointRoutes),
) -> Result<App> {
    let mut collection = ServiceCollection::new();
    services(&mut collection);
    let services = collection.build_service_provider()?;
    let source = Arc::new(EndpointDataSource::new());
    map(&EndpointRoutes::new(source.clone()));
    let builder = ApplicationBuilder::new();
    builder.set_property(source);
    builder.use_routing();
    configure(&builder);
    builder.use_endpoints();
    let pipeline = builder.build(&services)?;
    let scopes = services.get_required_service::<dyn IServiceScopeFactory>()?;
    Ok(App { app: HostingApplication::new(pipeline, scopes, &NullLoggerFactory), _services: services })
}

/// An application with a default policy for the shop, and others by name.
fn start(map: impl FnOnce(&EndpointRoutes)) -> App {
    try_start(
        add_policies,
        |app| {
            app.use_cors();
        },
        map,
    )
    .unwrap()
}

fn add_policies(services: &mut ServiceCollection) {
    services.add_cors_with(|options| {
        options.add_default_policy(|policy| {
            policy
                .with_origins([SHOP, "https://other.example.com"])
                .with_methods(["GET", "PUT"])
                .with_headers(["X-One", "Content-Type"])
                .with_exposed_headers(["X-Total", "X-Page"])
                .set_preflight_max_age(TimeSpan::from_minutes(10.0).unwrap())
        });
        options.add_policy("any", |policy| policy.allow_any_origin().allow_any_header().allow_any_method());
        options.add_policy("credentials", |policy| {
            policy.with_origins([SHOP]).allow_any_header().allow_any_method().allow_credentials()
        });
        options.add_policy("everyone", |policy| policy.set_is_origin_allowed(|_| true).allow_any_header());
    });
}

impl App {
    /// The status, and the response headers that matter here, sorted.
    async fn send(&self, method: &str, path: &str, headers: &[(&str, &str)]) -> (u16, String) {
        let mut request = http::Request::builder().method(method).uri(path);
        for (name, value) in headers {
            request = request.header(*name, http::HeaderValue::from_bytes(value.as_bytes()).unwrap());
        }
        let request = request.body(RequestBody::empty()).unwrap();
        let response = self.app.process_request(request, Arc::default(), 1).await.unwrap();
        let mut lines: Vec<String> = response
            .headers()
            .iter()
            .filter_map(|(name, value)| {
                let name = name.as_str();
                let short = name.strip_prefix("access-control-");
                (short.is_some() || name == "vary")
                    .then(|| format!("{}: {}", short.unwrap_or(name), value.to_str().unwrap()))
            })
            .collect();
        lines.sort();
        (response.status().as_u16(), lines.join("; "))
    }

    async fn get(&self, path: &str, origin: &str) -> (u16, String) {
        self.send("GET", path, &[("Origin", origin)]).await
    }

    async fn preflight(&self, path: &str, origin: &str, method: &str) -> (u16, String) {
        let headers = [
            ("Origin", origin),
            ("Access-Control-Request-Method", method),
            ("Access-Control-Request-Headers", "x-a, X-B,\"q,r\",,é"),
        ];
        self.send("OPTIONS", path, &headers).await
    }
}

fn ok(status: u16, headers: &str) -> (u16, String) {
    (status, headers.to_owned())
}

#[tokio::test]
async fn the_default_policy_applies_everywhere() {
    let app = start(|app| {
        app.map_get("/", || "ok");
    });
    let allowed = "allow-origin: https://shop.example.com; expose-headers: X-Total,X-Page; vary: Origin";
    let preflight = "allow-headers: X-One,Content-Type; allow-methods: GET,PUT; \
                     allow-origin: https://shop.example.com; max-age: 600; vary: Origin";
    assert_eq!(app.get("/", SHOP).await, ok(200, allowed));
    assert_eq!(app.get("/nowhere", SHOP).await, ok(404, allowed));
    assert_eq!(app.send("POST", "/", &[("Origin", SHOP)]).await, ok(405, allowed));
    assert_eq!(app.preflight("/", SHOP, "GET").await, ok(204, preflight));
    // Browsers compare the method with the list themselves.
    assert_eq!(app.preflight("/", SHOP, "DELETE").await, ok(204, preflight));
    assert_eq!(app.preflight("/nowhere", SHOP, "GET").await, ok(204, preflight));

    assert_eq!(app.get("/", EVIL).await, ok(200, "vary: Origin"));
    assert_eq!(app.preflight("/", EVIL, "GET").await, ok(204, "vary: Origin"));
    for origin in ["", "null", "https://SHOP.example.com", "é"] {
        assert_eq!(app.get("/", origin).await, ok(200, "vary: Origin"), "{origin}");
    }
    assert_eq!(app.send("GET", "/", &[("Origin", SHOP), ("Origin", EVIL)]).await, ok(200, "vary: Origin"));
}

#[tokio::test]
async fn other_requests_pass() {
    let app = start(|app| {
        app.map_get("/", || "ok");
        app.map_methods("/options", ["OPTIONS"], || "ok");
    });
    assert_eq!(app.send("GET", "/", &[]).await, ok(200, "vary: Origin"));
    assert_eq!(app.send("OPTIONS", "/", &[("Access-Control-Request-Method", "GET")]).await, ok(405, ""));
    // An OPTIONS request that is no preflight request.
    let (status, headers) = app.send("OPTIONS", "/options", &[("Origin", SHOP)]).await;
    assert!(status == 200 && headers.starts_with("allow-origin: https://shop.example.com; expose"), "{headers}");
}

#[tokio::test]
async fn endpoints_have_policies_of_their_own() {
    let app = start(|app| {
        app.map_get("/any", || "ok").require_cors_policy("any");
        app.map_delete("/credentials", || "ok").require_cors_policy("credentials");
        app.map_get("/everyone", || "ok").require_cors_policy("everyone");
        app.map_get("/place", || "ok").require_cors_with(|policy| policy.with_origins(["https://place.example"]));
        app.map_get("/default", || "ok").require_cors();
    });
    assert_eq!(app.get("/any", EVIL).await, ok(200, "allow-origin: *"));
    assert_eq!(
        app.preflight("/any", EVIL, "GET").await,
        ok(204, "allow-headers: x-a,X-B,\"q,r\"; allow-methods: GET; allow-origin: *")
    );
    assert_eq!(
        app.preflight("/credentials", SHOP, "DELETE").await,
        ok(
            204,
            "allow-credentials: true; allow-headers: x-a,X-B,\"q,r\"; allow-methods: DELETE; \
             allow-origin: https://shop.example.com; vary: Origin"
        )
    );
    assert_eq!(app.preflight("/credentials", EVIL, "DELETE").await, ok(204, "vary: Origin"));
    assert_eq!(app.get("/everyone", EVIL).await, ok(200, "allow-origin: https://evil.example; vary: Origin"));
    // Can't be sent back.
    assert_eq!(app.get("/everyone", "é").await, ok(200, "vary: Origin"));
    assert_eq!(app.preflight("/everyone", "é", "GET").await, ok(204, "vary: Origin"));
    assert_eq!(
        app.get("/place", "https://place.example").await,
        ok(200, "allow-origin: https://place.example; vary: Origin")
    );
    assert_eq!(app.get("/place", SHOP).await, ok(200, "vary: Origin"));
    assert!(app.get("/default", SHOP).await.1.contains("expose-headers"));
}

#[tokio::test]
async fn an_endpoint_overrides_its_group() {
    let app = start(|app| {
        let group = app.map_group("/g");
        group.require_cors_policy("any");
        group.map_get("/a", || "ok");
        group.map_get("/b", || "ok").require_cors_policy("credentials");
        group.map_get("/c", || "ok").with_metadata(DisableCorsAttribute);
        let closed = app.map_group("/closed");
        closed.with_metadata(DisableCorsAttribute);
        closed.map_get("/a", || "ok");
        closed.map_get("/b", || "ok").with_metadata(EnableCorsAttribute::with_policy("any"));
    });
    assert_eq!(app.get("/g/a", EVIL).await, ok(200, "allow-origin: *"));
    assert_eq!(app.get("/g/b", EVIL).await, ok(200, "vary: Origin"));
    assert_eq!(app.get("/g/c", SHOP).await, ok(200, ""));
    assert_eq!(app.preflight("/g/c", SHOP, "GET").await, ok(204, ""));
    assert_eq!(app.get("/closed/a", SHOP).await, ok(200, ""));
    assert_eq!(app.get("/closed/b", EVIL).await, ok(200, "allow-origin: *"));
}

#[tokio::test]
async fn preflight_requests_never_run_the_endpoint() {
    let map = |app: &EndpointRoutes| {
        let run = || -> Result<()> { panic!("the endpoint ran") };
        app.map_delete("/missing", run).require_cors_policy("missing");
        app.map_delete("/default", run).require_cors();
        app.map_delete("/off", run).with_metadata(DisableCorsAttribute);
    };
    // Without a default policy.
    let app = try_start(
        |services| {
            services.add_cors();
        },
        |app| {
            app.use_cors();
        },
        map,
    )
    .unwrap();
    for path in ["/missing", "/default", "/off"] {
        assert_eq!(app.preflight(path, SHOP, "DELETE").await, ok(204, ""), "{path}");
    }
    // Without the middleware, nothing with CORS metadata runs.
    let app = try_start(add_policies, |_| {}, map).unwrap();
    for path in ["/missing", "/default", "/off"] {
        assert_eq!(app.preflight(path, SHOP, "DELETE").await.0, 500, "{path}");
        assert_eq!(app.send("DELETE", path, &[]).await.0, 500, "{path}");
    }
}

#[tokio::test]
async fn use_cors_takes_a_policy() {
    let map = |app: &EndpointRoutes| {
        app.map_get("/", || "ok");
    };
    let app = try_start(
        add_policies,
        |app| {
            app.use_cors_policy("any");
        },
        map,
    )
    .unwrap();
    assert_eq!(app.get("/", EVIL).await, ok(200, "allow-origin: *"));
    let app = try_start(
        add_policies,
        |app| {
            app.use_cors_policy("Any");
        },
        map,
    )
    .unwrap();
    assert_eq!(app.get("/", EVIL).await, ok(200, ""));
    let in_place = |app: &ApplicationBuilder| {
        app.use_cors_with(|policy| policy.with_origins([EVIL]));
    };
    let app = try_start(
        |services| {
            services.add_cors();
        },
        in_place,
        map,
    )
    .unwrap();
    assert_eq!(app.get("/", EVIL).await, ok(200, "allow-origin: https://evil.example; vary: Origin"));
    assert_eq!(app.get("/", SHOP).await, ok(200, "vary: Origin"));
}

#[tokio::test]
async fn caches_know_what_depends_on_the_origin() {
    let app = start(|app| {
        app.map_get("/default", || "ok");
        app.map_post("/default", || "ok");
        app.map_get("/one", || "ok").require_cors_policy("credentials");
        app.map_get("/any", || "ok").require_cors_policy("any");
        app.map_get("/nobody", || "ok").require_cors_with(|policy| policy.allow_any_header());
        app.map_get("/missing", || "ok").require_cors_policy("missing");
        app.map_get("/off", || "ok").with_metadata(DisableCorsAttribute);
    });
    for path in ["/default", "/one"] {
        assert_eq!(app.send("GET", path, &[]).await, ok(200, "vary: Origin"), "{path}");
        assert_eq!(app.get(path, EVIL).await, ok(200, "vary: Origin"), "{path}");
    }
    for path in ["/any", "/nobody", "/missing", "/off"] {
        assert_eq!(app.send("GET", path, &[]).await, ok(200, ""), "{path}");
    }
    assert_eq!(app.send("POST", "/default", &[]).await, ok(200, ""));
}

#[tokio::test]
async fn headers_are_set_last() {
    let app = start(|app| {
        app.map_get("/own", |context: HttpContext| async move {
            context.response().headers().set("Access-Control-Allow-Origin", "own")?;
            context.response().headers().set("Vary", "Accept")?;
            context.response().write_async("ok").await
        });
        app.map_get("/clear", |context: HttpContext| async move { context.response().clear() });
    });
    let expected = "allow-origin: https://shop.example.com; expose-headers: X-Total,X-Page; vary: ";
    assert_eq!(app.get("/own", SHOP).await, ok(200, &format!("{expected}Accept; vary: Origin")));
    assert_eq!(app.get("/clear", SHOP).await, ok(200, &format!("{expected}Origin")));
}

#[tokio::test]
async fn mistakes_are_reported_at_the_start() {
    let error = |services: fn(&mut ServiceCollection), map: fn(&EndpointRoutes)| {
        try_start(
            services,
            |app| {
                app.use_cors();
            },
            map,
        )
        .err()
        .expect("an error")
        .to_string()
    };
    assert!(error(|_| {}, |_| {}).contains("services.add_cors()"));
    fn insecure(policy: CorsPolicyBuilder) -> CorsPolicyBuilder {
        policy.allow_any_origin().allow_credentials()
    }
    let message = "does not allow specifying a wildcard";
    assert!(
        error(
            |services| {
                services.add_cors_with(|o| {
                    o.add_policy("x", insecure);
                });
            },
            |_| {}
        )
        .contains(message)
    );
    assert!(
        error(add_policies, |app| {
            app.map_get("/", || "").require_cors_with(insecure);
        })
        .contains(message)
    );
    let in_place = try_start(
        add_policies,
        |app| {
            app.use_cors_with(insecure);
        },
        |_| {},
    );
    assert!(in_place.err().unwrap().to_string().contains(message));
}

/// Allows the origin in the query, and fails without one.
#[derive(Injectable)]
#[injectable(implements(dyn ICorsPolicyProvider))]
struct FromQueryProvider {}

impl ICorsPolicyProvider for FromQueryProvider {
    fn get_policy_async<'a>(&'a self, context: &'a HttpContext, name: Option<&'a str>) -> CorsPolicyFuture<'a> {
        Box::pin(async move {
            assert_eq!(name, Some("tenant"));
            let origin = context.request().query().get("origin").map(|origin| origin.to_string());
            let origin = origin.ok_or_else(|| Exception::invalid_operation("no origin"))?;
            CorsPolicyBuilder::new().with_origins([origin]).build().map(|policy| Some(Arc::new(policy)))
        })
    }
}

#[tokio::test]
async fn policies_can_come_from_a_scoped_provider() {
    let services = |services: &mut ServiceCollection| {
        services.add_scoped::<dyn ICorsPolicyProvider, FromQueryProvider>().add_cors();
    };
    let map = |app: &EndpointRoutes| {
        app.map_get("/", || "ok").require_cors_policy("tenant");
    };
    let app = try_start(
        services,
        |app| {
            app.use_cors();
        },
        map,
    )
    .unwrap();
    assert_eq!(
        app.get("/?origin=https://a.com", "https://a.com").await,
        ok(200, "allow-origin: https://a.com; vary: Origin")
    );
    assert_eq!(app.get("/?origin=https://a.com", "https://b.com").await, ok(200, "vary: Origin"));
    assert_eq!(app.get("/", "https://a.com").await.0, 500);
    // Only asked about requests with an origin.
    assert_eq!(app.send("GET", "/", &[]).await, ok(200, ""));
}

fn origins(origins: &[&str]) -> CorsPolicyBuilder {
    CorsPolicyBuilder::new().with_origins(origins)
}

#[test]
fn origins_are_normalized() {
    let policy = origins(&[
        "https://Shop.Example.com",
        "http://localhost:5173/",
        "https://bücher.example",
        "http://Bücher.example:8080/",
        "https://example.com/app/",
        "https://a.com:443/",
        "http://a.com:80",
        "https://a.com:80",
        "https://",
        "null",
        "*",
    ]);
    let expected = [
        "https://shop.example.com",
        "http://localhost:5173",
        "https://xn--bcher-kva.example",
        "http://xn--bcher-kva.example:8080",
        "https://example.com/app/",
        "https://a.com",
        "http://a.com",
        "https://a.com:80",
        "https://",
        "null",
        "*",
    ];
    let policy = policy.build().unwrap();
    assert_eq!(policy.origins(), expected);
    assert!(!policy.allow_any_origin() && !policy.is_origin_allowed("https://any.com"));
    assert!(origins(&["*"]).build().unwrap().allow_any_origin());
}

#[test]
fn wildcard_subdomains() {
    let list = ["https://*.example.com", "https://*.port.com:8443", "https://exact.org", "https://*.bücher.de"];
    // Before or after the origins.
    let before = CorsPolicyBuilder::new().set_is_origin_allowed_to_allow_wildcard_subdomains().with_origins(list);
    let after = origins(&list).set_is_origin_allowed_to_allow_wildcard_subdomains();
    for policy in [before.build().unwrap(), after.build().unwrap()] {
        for allowed in [
            "https://a.example.com",
            "https://a.b.example.com",
            "https://a.example.com:443",
            "https://a.port.com:8443",
            "https://exact.org",
            "https://www.xn--bcher-kva.de",
        ] {
            assert!(policy.is_origin_allowed(allowed), "{allowed}");
        }
        for refused in [
            "https://example.com",
            "http://a.example.com",
            "https://a.example.com:444",
            "https://evilexample.com",
            "https://a.example.com.evil.com",
            "https://a.example.com@evil.com",
            "https://evil.com#.example.com",
            "https://evil.com/.example.com",
            "https://evil.com\\.example.com",
            "https://a.port.com",
            "https://a.exact.org",
            "null",
            "",
        ] {
            assert!(!policy.is_origin_allowed(refused), "{refused}");
        }
        let copy = CorsPolicyBuilder::from_policy(&policy).with_origins(["https://*.new.com"]).build().unwrap();
        assert!(copy.is_origin_allowed("https://a.new.com") && copy.is_origin_allowed("https://a.example.com"));
    }
    // Only when asked for.
    assert!(!origins(&list).build().unwrap().is_origin_allowed("https://a.example.com"));
    let error = origins(&["https://*."]).set_is_origin_allowed_to_allow_wildcard_subdomains().build().unwrap_err();
    assert!(error.to_string().contains("'https://*.' is not a valid origin."), "{error}");
}

#[test]
fn builder() {
    let policy = CorsPolicyBuilder::new()
        .with_methods(["GET"])
        .allow_any_method()
        .with_headers(["X-A"])
        .with_headers(["X-B"])
        .allow_credentials()
        .build()
        .unwrap();
    assert!(policy.allow_any_method() && policy.supports_credentials() && !policy.allow_any_header());
    assert_eq!(policy.headers(), ["X-A", "X-B"]);
    assert!(!CorsPolicyBuilder::from_policy(&policy).disallow_credentials().build().unwrap().supports_credentials());

    let negative = CorsPolicyBuilder::new().set_preflight_max_age(TimeSpan::from_seconds(-1.0).unwrap()).build();
    assert!(negative.unwrap_err().is(&ExceptionKind::ArgumentOutOfRangeException));
    assert!(CorsPolicyBuilder::new().with_methods(["GET, PUT"]).build().is_err());
    assert!(CorsPolicyBuilder::new().with_headers(["X-A\r\nX-B: 1"]).build().is_err());
    assert!(CorsPolicyBuilder::new().with_exposed_headers([""]).build().is_err());
}

#[derive(Injectable)]
struct PricesController;

#[api_controller]
#[route("prices")]
#[enable_cors("any")]
impl PricesController {
    #[http_get]
    fn all(&self) -> &'static str {
        "all"
    }

    #[http_put]
    #[enable_cors(policy_name = "credentials")]
    fn change(&self) {}

    #[http_delete]
    #[disable_cors]
    fn clear(&self) {}

    #[http_get("default")]
    #[enable_cors]
    fn default(&self) {}
}

#[tokio::test]
async fn controllers() {
    let services = |services: &mut ServiceCollection| {
        add_policies(services);
        services.add_controllers();
    };
    let app = try_start(
        services,
        |app| {
            app.use_cors();
        },
        |app| {
            app.map_controllers();
        },
    )
    .unwrap();
    assert_eq!(app.get("/prices", EVIL).await, ok(200, "allow-origin: *"));
    let allowed = "allow-credentials: true; allow-origin: https://shop.example.com; vary: Origin";
    assert_eq!(app.send("PUT", "/prices", &[("Origin", SHOP)]).await, ok(200, allowed));
    assert_eq!(app.send("PUT", "/prices", &[("Origin", EVIL)]).await, ok(200, "vary: Origin"));
    // The action's attribute wins over the controller's.
    assert_eq!(app.send("DELETE", "/prices", &[("Origin", SHOP)]).await, ok(200, ""));
    assert_eq!(app.preflight("/prices", SHOP, "DELETE").await, ok(204, ""));
    let default = "allow-origin: https://shop.example.com; expose-headers: X-Total,X-Page; vary: Origin";
    assert_eq!(app.get("/prices/default", SHOP).await, ok(200, default));
}
