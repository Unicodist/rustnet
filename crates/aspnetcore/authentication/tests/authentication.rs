//! Schemes, their defaults and the middleware, without a server.

use rustnet_aspnetcore_authentication::*;
use rustnet_aspnetcore_http::*;
use rustnet_extensions_dependency_injection::*;
use rustnet_extensions_logging_abstractions::NullLoggerFactory;
use rustnet_system::{Exception, Result};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Default)]
struct HeaderOptions {
    header: String,
    calls: Arc<AtomicUsize>,
}

/// The user is whoever the header says.
#[derive(Injectable)]
struct HeaderHandler {}

impl AuthenticationHandler for HeaderHandler {
    type Options = HeaderOptions;

    async fn handle_authenticate_async(
        &self,
        context: &AuthenticationHandlerContext<HeaderOptions>,
    ) -> Result<AuthenticateResult> {
        context.options().calls.fetch_add(1, Ordering::SeqCst);
        let scheme = context.scheme().name();
        Ok(match context.http_context().request().headers().get(&context.options().header).as_deref() {
            None => AuthenticateResult::no_result(),
            Some("bad") => AuthenticateResult::fail_with_message("bad user"),
            Some("broken") => return Err(Exception::invalid_operation("broken")),
            Some(name) => {
                let identity = ClaimsIdentity::new([Claim::new(ClaimTypes::NAME, name)], scheme.to_owned());
                let mut properties = AuthenticationProperties::new();
                properties.store_tokens([("access_token", format!("{name}-token"))]);
                let principal = ClaimsPrincipal::new(identity);
                AuthenticateResult::success(AuthenticationTicket::with_properties(principal, properties, scheme))
            }
        })
    }

    async fn handle_challenge_async(
        &self,
        context: &AuthenticationHandlerContext<HeaderOptions>,
        _properties: &AuthenticationProperties,
    ) -> Result<()> {
        let failure = context.authenticate_result().and_then(|result| result.failure()).map(|e| e.message().to_owned());
        let response = context.http_context().response();
        response.set_status_code(401)?;
        let value = format!("{} {}", context.scheme().name(), failure.unwrap_or_default());
        response.headers().append("WWW-Authenticate", value.trim())
    }
}

struct App {
    app: HostingApplication,
    _services: ServiceProvider,
}

fn try_start(
    services: impl FnOnce(&mut ServiceCollection),
    configure: impl FnOnce(&ApplicationBuilder),
) -> Result<App> {
    let mut collection = ServiceCollection::new();
    services(&mut collection);
    let services = collection.build_service_provider()?;
    let builder = ApplicationBuilder::new();
    configure(&builder);
    let pipeline = builder.build(&services)?;
    let scopes = services.get_required_service::<dyn IServiceScopeFactory>()?;
    Ok(App { app: HostingApplication::new(pipeline, scopes, &NullLoggerFactory), _services: services })
}

/// Runs `run` after the authentication middleware.
fn start<F, Fut>(services: impl FnOnce(&mut ServiceCollection), run: F) -> App
where
    F: Fn(HttpContext) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<()>> + Send + 'static,
{
    try_start(services, |app| {
        app.use_authentication();
        app.run_terminal(run);
    })
    .unwrap()
}

impl App {
    async fn send(&self, headers: &[(&str, &str)]) -> http::Response<ResponseBody> {
        let mut request = http::Request::builder().uri("/");
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        self.app.process_request(request.body(RequestBody::empty()).unwrap(), Arc::default(), 1).await.unwrap()
    }

    /// The `X-Result` header.
    async fn result(&self, headers: &[(&str, &str)]) -> String {
        let response = self.send(headers).await;
        assert_eq!(response.status(), 200);
        response.headers()["x-result"].to_str().unwrap().to_owned()
    }

    async fn status(&self, headers: &[(&str, &str)]) -> u16 {
        self.send(headers).await.status().as_u16()
    }
}

fn header(name: &str) -> impl Fn(&mut HeaderOptions) + Send + Sync + 'static {
    let name = name.to_owned();
    move |options| options.header = name.clone()
}

async fn write_user(context: HttpContext) -> Result<()> {
    let user = context.user();
    let text = format!("{}|{}", user.name().unwrap_or("nobody"), user.is_authenticated());
    context.response().headers().set("X-Result", &text)
}

#[tokio::test]
async fn the_only_scheme_authenticates_every_request() {
    let app = start(
        |services| {
            services.add_authentication().add_scheme::<HeaderHandler>("A", header("X-A"));
        },
        write_user,
    );
    assert_eq!(app.result(&[("X-A", "Ada")]).await, "Ada|true");
    // No credentials and bad ones: the request goes on, anonymously.
    assert_eq!(app.result(&[]).await, "nobody|false");
    assert_eq!(app.result(&[("X-A", "bad")]).await, "nobody|false");
    assert_eq!(app.status(&[("X-A", "broken")]).await, 500);
}

#[tokio::test]
async fn several_schemes_need_a_default() {
    let two = |services: &mut ServiceCollection| {
        services
            .add_authentication()
            .add_scheme::<HeaderHandler>("A", header("X-A"))
            .add_scheme::<HeaderHandler>("B", header("X-B"));
    };
    let both = [("X-A", "Ada"), ("X-B", "Bob")];
    let app = start(two, write_user);
    assert_eq!(app.result(&both).await, "nobody|false");
    let app = start(
        |services| {
            services.add_authentication_with_scheme("B");
            two(services);
        },
        write_user,
    );
    assert_eq!(app.result(&both).await, "Bob|true");
    // Without a default, a challenge has nowhere to go.
    let app = start(two, |context| async move { context.challenge_async().await });
    assert_eq!(app.status(&both).await, 500);
}

#[tokio::test]
async fn schemes_by_name_authenticate_once_per_request() {
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = calls.clone();
    let app = start(
        move |services| {
            services
                .add_authentication_with_scheme("A")
                .add_scheme::<HeaderHandler>("A", header("X-A"))
                .add_scheme::<HeaderHandler>("B", move |options| {
                    options.header = "X-B".into();
                    options.calls = counter.clone();
                });
        },
        |context| async move {
            let first = context.authenticate_async_with_scheme("B").await?;
            let again = context.authenticate_async_with_scheme("B").await?;
            assert_eq!(first.principal().unwrap().name(), again.principal().unwrap().name());
            assert_eq!(first.ticket().unwrap().authentication_scheme(), "B");
            // The default scheme's token; the user is still the default's.
            let token = context.get_token_async("access_token").await?;
            assert_eq!(context.get_token_async("other").await?, None);
            let missing = context.authenticate_async_with_scheme("C").await.unwrap_err();
            assert!(missing.message().contains("'C'. The registered schemes are: A, B."), "{missing}");
            let user = context.user();
            context.response().headers().set("X-Result", &format!("{} {}", user.name().unwrap(), token.unwrap()))
        },
    );
    assert_eq!(app.result(&[("X-A", "Ada"), ("X-B", "Bob")]).await, "Ada Ada-token");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    // Another request authenticates again.
    app.result(&[("X-A", "Eve"), ("X-B", "Bob")]).await;
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn challenge_and_forbid() {
    let services = |services: &mut ServiceCollection| {
        services
            .add_authentication_with(|options| {
                options.default_scheme = Some("A".into());
                options.default_challenge_scheme = Some("B".into());
            })
            .add_scheme::<HeaderHandler>("A", header("X-A"))
            .add_scheme::<HeaderHandler>("B", header("X-B"));
    };
    let app = start(services, |context| async move { Results::challenge().execute_async(context).await });
    let response = app.send(&[("X-B", "bad")]).await;
    assert_eq!(
        (response.status().as_u16(), &response.headers()["www-authenticate"]),
        (401, &"B bad user".parse().unwrap())
    );

    let app = start(services, |context| async move {
        Results::challenge_with(AuthenticationProperties::new(), ["A", "B"]).execute_async(context).await
    });
    let response = app.send(&[]).await;
    let all: Vec<_> = response.headers().get_all("www-authenticate").iter().collect();
    assert_eq!(all, ["A", "B"]);

    let app = start(services, |context| async move { Results::forbid().execute_async(context).await });
    assert_eq!(app.status(&[]).await, 403);
}

#[tokio::test]
async fn claims_transformation_runs_once() {
    #[derive(Injectable)]
    #[injectable(implements(dyn IClaimsTransformation))]
    struct AddRole {}
    impl IClaimsTransformation for AddRole {
        fn transform_async(&self, mut principal: ClaimsPrincipal) -> AuthenticationFuture<'_, ClaimsPrincipal> {
            principal.add_identity(ClaimsIdentity::new([Claim::new(ClaimTypes::ROLE, "admin")], "Roles"));
            Box::pin(async move { Ok(principal) })
        }
    }
    let app = start(
        |services| {
            services.add_scoped::<dyn IClaimsTransformation, AddRole>();
            services.add_authentication().add_scheme::<HeaderHandler>("A", header("X-A"));
        },
        |context| async move {
            let result = context.authenticate_async().await?;
            let roles = result.principal().unwrap().find_all(ClaimTypes::ROLE).count();
            let text = format!("{} {roles}", context.user().is_in_role("admin"));
            context.response().headers().set("X-Result", &text)
        },
    );
    assert_eq!(app.result(&[("X-A", "Ada")]).await, "true 1");
}

#[test]
fn mistakes_are_reported_at_the_start() {
    let use_it = |app: &ApplicationBuilder| {
        app.use_authentication();
    };
    let error = try_start(|_| {}, use_it).err().unwrap();
    assert!(error.message().contains("services.add_authentication()"), "{error}");
    let twice = |services: &mut ServiceCollection| {
        services
            .add_authentication()
            .add_scheme::<HeaderHandler>("A", header("X-A"))
            .add_scheme::<HeaderHandler>("A", header("X-B"));
    };
    assert_eq!(try_start(twice, use_it).err().unwrap().message(), "Scheme already exists: A");
}
