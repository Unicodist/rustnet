//! Policies, handlers and the middleware, without a server.

use http_body_util::BodyExt;
use rustnet_aspnetcore_authentication::*;
use rustnet_aspnetcore_authorization::*;
use rustnet_aspnetcore_http::*;
use rustnet_aspnetcore_routing::*;
use rustnet_extensions_dependency_injection::*;
use rustnet_extensions_logging_abstractions::NullLoggerFactory;
use rustnet_system::Result;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// The user is in the header named like the scheme: `name role role`.
#[derive(Injectable)]
struct HeaderHandler {}

impl AuthenticationHandler for HeaderHandler {
    type Options = ();

    async fn handle_authenticate_async(
        &self,
        context: &AuthenticationHandlerContext<()>,
    ) -> Result<AuthenticateResult> {
        let scheme = context.scheme().name();
        let Some(value) = context.http_context().request().headers().get(scheme) else {
            return Ok(AuthenticateResult::no_result());
        };
        Ok(AuthenticateResult::success(AuthenticationTicket::new(user(&value, scheme), scheme)))
    }

    async fn handle_challenge_async(
        &self,
        context: &AuthenticationHandlerContext<()>,
        _properties: &AuthenticationProperties,
    ) -> Result<()> {
        let response = context.http_context().response();
        response.set_status_code(401)?;
        response.headers().append("WWW-Authenticate", context.scheme().name())
    }
}

fn user(value: &str, authentication_type: &str) -> ClaimsPrincipal {
    let mut words = value.split(' ');
    let mut claims = vec![Claim::new(ClaimTypes::NAME, words.next().unwrap())];
    claims.extend(words.map(|role| Claim::new(ClaimTypes::ROLE, role)));
    ClaimsPrincipal::new(ClaimsIdentity::new(claims, authentication_type.to_owned()))
}

struct App {
    app: HostingApplication,
    _services: ServiceProvider,
}

type Services<'a> = &'a dyn Fn(&mut ServiceCollection);

fn try_start(services: Services, map: impl FnOnce(&EndpointRoutes), order: &[&str]) -> Result<App> {
    let mut collection = ServiceCollection::new();
    collection
        .add_authentication_with_scheme("A")
        .add_scheme::<HeaderHandler>("A", |_| {})
        .add_scheme::<HeaderHandler>("B", |_| {});
    services(&mut collection);
    let services = collection.build_service_provider()?;
    let source = Arc::new(EndpointDataSource::new());
    map(&EndpointRoutes::new(source.clone()));
    let builder = ApplicationBuilder::new();
    builder.set_property(source);
    for middleware in order {
        match *middleware {
            "routing" => drop(builder.use_routing()),
            "authentication" => drop(builder.use_authentication()),
            "authorization" => drop(builder.use_authorization()),
            _ => drop(builder.use_endpoints()),
        }
    }
    let pipeline = builder.build(&services)?;
    let scopes = services.get_required_service::<dyn IServiceScopeFactory>()?;
    Ok(App { app: HostingApplication::new(pipeline, scopes, &NullLoggerFactory), _services: services })
}

const ORDER: &[&str] = &["routing", "authentication", "authorization", "endpoints"];

fn start(services: Services, map: impl FnOnce(&EndpointRoutes)) -> App {
    try_start(services, map, ORDER).unwrap()
}

impl App {
    async fn send(&self, path: &str, headers: &[(&str, &str)]) -> (u16, String) {
        let mut request = http::Request::builder().uri(path);
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let request = request.body(RequestBody::empty()).unwrap();
        let response = self.app.process_request(request, Arc::default(), 1).await.unwrap();
        let (parts, body) = response.into_parts();
        let challenges: Vec<_> =
            parts.headers.get_all("www-authenticate").iter().map(|value| value.to_str().unwrap()).collect();
        let body = body.collect().await.unwrap().to_bytes();
        let text =
            if challenges.is_empty() { String::from_utf8_lossy(&body).into_owned() } else { challenges.join(",") };
        (parts.status.as_u16(), text)
    }

    async fn status(&self, path: &str, user: &str) -> u16 {
        let headers = [("A", user)];
        self.send(path, if user.is_empty() { &[] } else { &headers }).await.0
    }
}

fn plain(services: &mut ServiceCollection) {
    services.add_authorization();
}

#[tokio::test]
async fn endpoints_and_groups_require_what_they_say() {
    let services = |services: &mut ServiceCollection| {
        services.add_authorization_with(|options| {
            options.add_policy("Named", |policy| policy.require_role(["clerk", "boss"]));
        });
    };
    let app = start(&services, |app| {
        app.map_get("/open", || "open");
        app.map_get("/signed-in", || "in").require_authorization();
        app.map_get("/named", || "named").require_authorization_policy("nAMED");
        app.map_get("/roles", || "roles").require_authorization_data(AuthorizeAttribute::with_roles(" boss , clerk,"));
        app.map_get("/in-place", || "p").require_authorization_with(|policy| policy.require_user_name("Ada"));
        app.map_get("/missing", || "never").require_authorization_policy("Missing");
        app.map_get("/broken", || "never").require_authorization_with(|policy| policy);
        let role = || AuthorizationPolicyBuilder::new().require_role(["boss"]).build();
        app.map_get("/metadata", || "m").with_metadata(role().unwrap());
        app.map_get("/shared", || "m").with_metadata(Arc::new(role().unwrap()));
        app.map_get("/result", || "m").with_metadata(role());
        app.map_get("/commas", || "never").require_authorization_data(AuthorizeAttribute::with_roles(" , "));
        let group = app.map_group("/group");
        group.require_authorization_with(|policy| policy.require_role(["boss"]));
        group.map_get("/both", || "both").require_authorization_with(|policy| policy.require_role(["clerk"]));
        group.map_get("/free", || "free").allow_anonymous();
        let free = app.map_group("/free");
        free.allow_anonymous();
        free.map_get("/", || "free").require_authorization();
    });
    for (path, anonymous, nobody, clerk, both) in [
        ("/open", 200, 200, 200, 200),
        ("/signed-in", 401, 200, 200, 200),
        ("/named", 401, 403, 200, 200),
        ("/roles", 401, 403, 200, 200),
        ("/in-place", 401, 403, 403, 200),
        ("/missing", 500, 500, 500, 500),
        ("/broken", 500, 500, 500, 500),
        ("/metadata", 401, 403, 403, 200),
        ("/shared", 401, 403, 403, 200),
        ("/result", 401, 403, 403, 200),
        ("/commas", 500, 500, 500, 500),
        ("/group/both", 401, 403, 403, 200),
        ("/group/free", 200, 200, 200, 200),
        ("/free", 200, 200, 200, 200),
        ("/nothing", 404, 404, 404, 404),
    ] {
        // Twice: the policy is cached.
        for _ in 0..2 {
            let statuses = [
                app.status(path, "").await,
                app.status(path, "Bob").await,
                app.status(path, "Eve clerk").await,
                app.status(path, "Ada clerk boss").await,
            ];
            assert_eq!(statuses, [anonymous, nobody, clerk, both], "{path}");
        }
    }
}

#[tokio::test]
async fn endpoints_never_run_unchecked() {
    let map = |app: &EndpointRoutes| {
        app.map_get("/plain", || "never").require_authorization();
        app.map_get("/in-place", || "never").require_authorization_with(|policy| policy.require_role(["a"]));
        app.map_get("/broken", || "never").require_authorization_with(|policy| policy);
        let policy = AuthorizationPolicyBuilder::new().require_authenticated_user().build().unwrap();
        app.map_get("/metadata", || "never").with_metadata(policy.clone());
        app.map_get("/shared", || "never").with_metadata(Arc::new(policy));
        app.map_get("/open", || "open");
    };
    let none = |_: &mut ServiceCollection| {};
    // Without the middleware, or with it before routing.
    for (services, order) in [
        (&none as Services, &["routing", "authentication", "endpoints"][..]),
        (&plain, &["authentication", "authorization", "routing", "endpoints"]),
    ] {
        let app = try_start(services, map, order).unwrap();
        for path in ["/plain", "/in-place", "/broken", "/metadata", "/shared"] {
            assert_eq!(app.status(path, "Ada a").await, 500, "{path}");
        }
        assert_eq!(app.status("/open", "").await, 200);
    }
}

#[tokio::test]
async fn an_endpoint_chosen_after_the_check_does_not_run() {
    let mut collection = ServiceCollection::new();
    collection.add_authentication().add_scheme::<HeaderHandler>("A", |_| {});
    collection.add_authorization();
    let services = collection.build_service_provider().unwrap();
    let endpoint = |name: &str| {
        let mut metadata = EndpointMetadataCollection::default();
        metadata.add(AuthorizeAttribute::new());
        let run = RequestDelegate::new(|context| async move { context.response().write_async("ran").await });
        Arc::new(Endpoint::new(Some(run), metadata, name))
    };
    let (first, second) = (endpoint("first"), endpoint("second"));
    let builder = ApplicationBuilder::new();
    builder.set_property(Arc::new(EndpointDataSource::new()));
    builder.use_(move |context, next| {
        context.set_endpoint(Some(first.clone()));
        async move { next.invoke(context).await }
    });
    builder.use_authentication();
    builder.use_authorization();
    builder.use_(move |context, next| {
        if context.request().path() == "/switch" {
            context.set_endpoint(Some(second.clone()));
        }
        async move { next.invoke(context).await }
    });
    builder.use_endpoints();
    let pipeline = builder.build(&services).unwrap();
    let scopes = services.get_required_service::<dyn IServiceScopeFactory>().unwrap();
    let app = App { app: HostingApplication::new(pipeline, scopes, &NullLoggerFactory), _services: services };
    assert_eq!(app.status("/", "Ada").await, 200);
    assert_eq!(app.status("/switch", "Ada").await, 500);
}

#[tokio::test]
async fn schemes_of_a_policy_replace_the_user() {
    let app = start(&plain, |app| {
        let who = |user: ClaimsPrincipal| async move {
            user.identities().iter().filter_map(|identity| identity.name()).collect::<Vec<_>>().join("+")
        };
        app.map_get("/b", who).require_authorization_data(AuthorizeAttribute {
            authentication_schemes: Some("B".into()),
            ..AuthorizeAttribute::new()
        });
        app.map_get("/both", who).require_authorization_with(|policy| {
            policy.add_authentication_schemes(["A", "B"]).require_authenticated_user()
        });
        app.map_get("/role", who)
            .require_authorization_with(|policy| policy.add_authentication_schemes(["B"]).require_role(["x"]));
        app.map_get("/unknown", who)
            .require_authorization_with(|policy| policy.add_authentication_schemes(["C"]).require_role(["x"]));
    });
    let (a, b) = (("A", "Ada x"), ("B", "Bob"));
    // The default scheme's user doesn't count.
    assert_eq!(app.send("/b", &[a]).await, (401, "B".into()));
    assert_eq!(app.send("/b", &[a, b]).await, (200, "Bob".into()));
    assert_eq!(app.send("/both", &[a, b]).await, (200, "Bob+Ada".into()));
    assert_eq!(app.send("/both", &[a]).await, (200, "Ada".into()));
    assert_eq!(app.send("/both", &[]).await, (401, "A,B".into()));
    assert_eq!(app.send("/role", &[a, b]).await.0, 403);
    assert_eq!(app.send("/unknown", &[a]).await.0, 500);
}

#[tokio::test]
async fn the_fallback_policy_covers_everything_else() {
    let services = |services: &mut ServiceCollection| {
        services.add_authorization_with(|options| {
            options.set_fallback_policy(|policy| policy.require_authenticated_user());
            options.set_default_policy(|policy| policy.require_role(["boss"]));
        });
    };
    let app = start(&services, |app| {
        app.map_get("/silent", || "silent");
        app.map_get("/default", || "default").require_authorization();
        app.map_get("/free", || "free").allow_anonymous();
    });
    for (path, anonymous, known, boss) in [
        ("/silent", 401, 200, 200),
        ("/default", 401, 403, 200),
        ("/free", 200, 200, 200),
        // Doesn't tell strangers what exists.
        ("/nothing", 401, 404, 404),
    ] {
        let statuses = [app.status(path, "").await, app.status(path, "Bob").await, app.status(path, "Ada boss").await];
        assert_eq!(statuses, [anonymous, known, boss], "{path}");
    }
}

#[test]
fn mistakes_are_reported_at_the_start() {
    let error = try_start(&|_| {}, |_| {}, ORDER).err().unwrap();
    assert!(error.message().contains("services.add_authorization()"), "{error}");
    type Configure = fn(AuthorizationPolicyBuilder) -> AuthorizationPolicyBuilder;
    let mistakes: [(Configure, &str); 3] = [
        (|policy| policy, "At least one requirement must be specified"),
        (|policy| policy.require_role::<&str>([]), "At least one role must be specified"),
        (|policy| policy.require_claim_values::<&str>("c", []), "At least one value must be specified"),
    ];
    for (mistake, message) in mistakes {
        let add = move |services: &mut ServiceCollection| {
            services.add_authorization_with(move |options| {
                options.add_policy("P", mistake);
            });
        };
        let error = try_start(&add, |_| {}, ORDER).err().unwrap();
        assert!(error.message().contains(message), "{error}");
        let fallback = move |services: &mut ServiceCollection| {
            services.add_authorization_with(move |options| {
                options.set_fallback_policy(mistake);
            });
        };
        assert!(try_start(&fallback, |_| {}, ORDER).is_err());
    }
}

struct MinimumLength(usize);
impl IAuthorizationRequirement for MinimumLength {}

struct Document {
    author: &'static str,
}

/// Checks the user's name, or lets the author in.
#[derive(Injectable)]
#[injectable(implements(dyn IAuthorizationHandler))]
struct LengthHandler {}

impl AuthorizationHandler for LengthHandler {
    type Requirement = MinimumLength;

    async fn handle_requirement_async(
        &self,
        context: &AuthorizationHandlerContext,
        requirement: &MinimumLength,
    ) -> Result<()> {
        let name = context.user().name().unwrap_or_default();
        if name == "Mallory" {
            context.fail_with_reason("Mallory may nothing.");
        }
        if name.len() >= requirement.0 || context.resource::<Document>().is_some_and(|d| d.author == name) {
            context.succeed(requirement);
        }
        // Not the policy's: proves nothing.
        context.succeed(&MinimumLength(requirement.0));
        Ok(())
    }
}

#[tokio::test]
async fn handlers_and_resources() {
    let services = |services: &mut ServiceCollection| {
        services.add_scoped::<dyn IAuthorizationHandler, LengthHandler>();
        services.add_authorization_with(|options| {
            options.add_policy("Long", |policy| policy.add_requirement(MinimumLength(5)));
            // Each requirement counts on its own, even of one type.
            options
                .add_policy("Two", |policy| policy.add_requirement(MinimumLength(5)).add_requirement(MinimumLength(7)));
        });
    };
    let app = start(&services, |app| {
        app.map_get("/long", || "long").require_authorization_policy("Long");
        app.map_get("/two", || "two").require_authorization_policy("Two");
        app.map_get("/document", |user: ClaimsPrincipal, service: Arc<AuthorizationService>| async move {
            let result = service.authorize_resource_async(&user, Arc::new(Document { author: "Ada" }), "Long").await?;
            Result::Ok(match result.failure() {
                None => "yes".to_owned(),
                Some(failure) => failure.to_string(),
            })
        });
        app.map_get("/none", |user: ClaimsPrincipal, service: Arc<AuthorizationService>| async move {
            let result = service.authorize_requirements_async(&user, None, Vec::new()).await?;
            assert!(!result.succeeded());
            let error = service.authorize_async(&user, "Missing").await.unwrap_err();
            Result::Ok(error.message().to_owned())
        });
    });
    assert_eq!(app.status("/long", "Ada").await, 403);
    assert_eq!(app.status("/long", "Grace").await, 200);
    assert_eq!(app.status("/long", "Mallory").await, 403);
    assert_eq!(app.status("/two", "Grace").await, 403);
    assert_eq!(app.status("/two", "Katherine").await, 200);
    assert_eq!(app.send("/document", &[("A", "Ada")]).await.1, "yes");
    let refused = app.send("/document", &[("A", "Bob")]).await.1;
    assert!(
        refused.starts_with("These requirements were not met:\n") && refused.ends_with("MinimumLength"),
        "{refused}"
    );
    let failed = app.send("/document", &[("A", "Mallory")]).await.1;
    assert_eq!(failed, "Fail() was explicitly called. Mallory may nothing.");
    assert_eq!(app.send("/none", &[("A", "Ada")]).await.1, "No policy found: Missing.");
}

#[tokio::test]
async fn built_in_requirements() {
    let check = |configure: fn(AuthorizationPolicyBuilder) -> AuthorizationPolicyBuilder, user: ClaimsPrincipal| async move {
        let mut services = ServiceCollection::new();
        services.add_authorization();
        let services = services.build_service_provider().unwrap();
        let service = services.get_required_service::<AuthorizationService>().unwrap();
        let policy = configure(AuthorizationPolicyBuilder::new()).build().unwrap();
        service.authorize_policy_async(&user, None, &policy).await.unwrap().succeeded()
    };
    let ada = || user("Ada admin", "test");
    let anonymous = || ClaimsPrincipal::new(ClaimsIdentity::default());
    assert!(check(|p| p.require_authenticated_user(), ada()).await);
    assert!(!check(|p| p.require_authenticated_user(), anonymous()).await);
    assert!(check(|p| p.require_role(["x", "admin"]), ada()).await);
    assert!(!check(|p| p.require_role(["Admin"]), ada()).await);
    assert!(check(|p| p.require_claim(ClaimTypes::ROLE), ada()).await);
    assert!(!check(|p| p.require_claim("other"), ada()).await);
    assert!(check(|p| p.require_claim_values(ClaimTypes::ROLE, ["b", "admin"]), ada()).await);
    assert!(!check(|p| p.require_claim_values(ClaimTypes::ROLE, ["b"]), ada()).await);
    assert!(!check(|p| p.require_user_name("ada"), ada()).await);
    assert!(check(|p| p.require_assertion(|context| !context.user().is_authenticated()), anonymous()).await);
    assert!(!check(|p| p.require_assertion(|_| true).require_role(["x"]), ada()).await);
    // Nobody handles it.
    let operation = OperationAuthorizationRequirement { name: "Edit".into() };
    assert_eq!(operation.describe(), "OperationAuthorizationRequirement: Name = Edit");
    assert!(!check(|p| p.add_requirement(OperationAuthorizationRequirement { name: "Edit".into() }), ada()).await);
}

#[tokio::test]
async fn a_provider_of_policies() {
    /// `Role:x` requires the role x.
    #[derive(Default)]
    struct Roles(AtomicUsize);
    impl IAuthorizationPolicyProvider for Roles {
        fn get_policy_async<'a>(&'a self, name: &'a str) -> AuthorizationFuture<'a, Option<AuthorizationPolicy>> {
            self.0.fetch_add(1, Ordering::SeqCst);
            let policy =
                name.strip_prefix("Role:").map(|role| AuthorizationPolicyBuilder::new().require_role([role]).build());
            Box::pin(async move { policy.transpose() })
        }
        fn get_default_policy_async(&self) -> AuthorizationFuture<'_, AuthorizationPolicy> {
            Box::pin(async { AuthorizationPolicyBuilder::new().require_authenticated_user().build() })
        }
        fn get_fallback_policy_async(&self) -> AuthorizationFuture<'_, Option<AuthorizationPolicy>> {
            Box::pin(async { Ok(None) })
        }
    }
    let provider = Arc::new(Roles::default());
    let registered = provider.clone();
    let services = move |services: &mut ServiceCollection| {
        services.add_singleton_instance::<dyn IAuthorizationPolicyProvider>(registered.clone());
        services.add_authorization();
    };
    let app = start(&services, |app| {
        app.map_get("/x", || "x").require_authorization_policy("Role:x");
        app.map_get("/open", || "open");
    });
    assert_eq!(app.status("/x", "Ada x").await, 200);
    assert_eq!(app.status("/x", "Ada y").await, 403);
    assert_eq!(app.status("/open", "").await, 200);
    // Asked each time: its answers may change.
    assert_eq!(provider.0.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn handlers_can_stop_after_a_failure() {
    let runs = Arc::new(AtomicUsize::new(0));
    for (invoke_after, expected) in [(true, 1), (false, 0)] {
        runs.store(0, Ordering::SeqCst);
        let counter = runs.clone();
        let services = move |services: &mut ServiceCollection| {
            let counter = counter.clone();
            services.add_authorization_with(move |options| {
                let counter = counter.clone();
                options.invoke_handlers_after_failure = invoke_after;
                options.add_policy("P", move |policy| {
                    policy
                        .require_assertion(|context| {
                            context.fail();
                            true
                        })
                        .require_assertion(move |_| counter.fetch_add(1, Ordering::SeqCst) == 0)
                });
            });
        };
        let app = start(&services, |app| {
            app.map_get("/", || "never").require_authorization_policy("P");
        });
        assert_eq!(app.status("/", "Ada").await, 403);
        assert_eq!(runs.load(Ordering::SeqCst), expected);
    }
}
