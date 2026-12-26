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

/// Says what it is asked to do in the `X-Result` header.
#[derive(Injectable)]
struct NamedHandler {}

impl NamedHandler {
    fn say(context: &AuthenticationHandlerContext<PolicySchemeOptions>, what: &str) -> Result<()> {
        let response = context.http_context().response();
        response.headers().append("X-Result", &format!("{} {what}", context.scheme().name()))
    }
}

impl AuthenticationHandler for NamedHandler {
    type Options = PolicySchemeOptions;

    fn scheme_options(options: &PolicySchemeOptions) -> Option<&AuthenticationSchemeOptions> {
        Some(options)
    }

    async fn handle_authenticate_async(
        &self,
        context: &AuthenticationHandlerContext<PolicySchemeOptions>,
    ) -> Result<AuthenticateResult> {
        let scheme = context.scheme().name();
        let user = ClaimsIdentity::new([Claim::new(ClaimTypes::NAME, scheme)], "Test");
        Ok(AuthenticateResult::success(AuthenticationTicket::new(user.into(), scheme)))
    }

    async fn handle_challenge_async(
        &self,
        context: &AuthenticationHandlerContext<PolicySchemeOptions>,
        _: &AuthenticationProperties,
    ) -> Result<()> {
        Self::say(context, "challenge")
    }

    async fn handle_forbidden_async(
        &self,
        context: &AuthenticationHandlerContext<PolicySchemeOptions>,
        _: &AuthenticationProperties,
    ) -> Result<()> {
        Self::say(context, "forbid")
    }

    async fn handle_sign_in_async(
        &self,
        context: &AuthenticationHandlerContext<PolicySchemeOptions>,
        user: ClaimsPrincipal,
        properties: AuthenticationProperties,
    ) -> Result<()> {
        Self::say(context, &format!("in {} {}", user.name().unwrap_or("-"), properties.is_persistent))
    }

    async fn handle_sign_out_async(
        &self,
        context: &AuthenticationHandlerContext<PolicySchemeOptions>,
        _: &AuthenticationProperties,
    ) -> Result<()> {
        Self::say(context, "out")
    }
}

fn ada() -> ClaimsIdentity {
    ClaimsIdentity::new([Claim::new(ClaimTypes::NAME, "Ada")], "Password")
}

/// What each operation of the default scheme came to.
async fn operations(services: impl FnOnce(&mut ServiceCollection)) -> Vec<String> {
    let app = start(services, |context| async move {
        let user = context.user().name().unwrap_or("-").to_owned();
        context.response().headers().append("X-Result", &user)?;
        context.challenge_async().await?;
        context.forbid_async().await?;
        context.sign_in_async(ada()).await?;
        context.sign_out_async().await
    });
    let response = app.send(&[]).await;
    assert_eq!(response.status(), 200);
    response.headers().get_all("x-result").iter().map(|value| value.to_str().unwrap().to_owned()).collect()
}

#[tokio::test]
async fn schemes_forward_to_others() {
    let expected = |schemes: [&str; 5]| {
        let [user, challenge, forbid, sign_in, sign_out] = schemes;
        let of = |scheme: &str, what: &str| format!("{scheme} {what}");
        vec![
            user.to_owned(),
            of(challenge, "challenge"),
            of(forbid, "forbid"),
            of(sign_in, "in Ada false"),
            of(sign_out, "out"),
        ]
    };
    let with = |configure: fn(&mut PolicySchemeOptions)| {
        move |services: &mut ServiceCollection| {
            services
                .add_authentication_with_scheme("A")
                .add_scheme::<NamedHandler>("A", configure)
                .add_scheme::<NamedHandler>("B", |_| {})
                .add_scheme::<NamedHandler>("C", |_| {});
        }
    };
    assert_eq!(operations(with(|_| {})).await, expected(["A"; 5]));
    assert_eq!(operations(with(|options| options.forward_default = Some("B".into()))).await, expected(["B"; 5]));
    // The option of the operation, the selector, the default, itself.
    let mixed = operations(with(|options| {
        options.forward_authenticate = Some("A".into());
        options.forward_challenge = Some("C".into());
        options.forward_default = Some("B".into());
        options.set_forward_default_selector(|context| {
            assert_eq!(context.request().path().value(), "/");
            None
        });
    }));
    assert_eq!(mixed.await, expected(["A", "C", "B", "B", "B"]));
    let selected = operations(with(|options| {
        options.forward_forbid = Some("A".into());
        options.forward_default = Some("B".into());
        options.set_forward_default_selector(|_| Some("C".into()));
    }));
    assert_eq!(selected.await, expected(["C", "C", "A", "C", "C"]));

    let policy = operations(|services| {
        services
            .add_authentication_with_scheme("P")
            .add_policy_scheme("P", |options| {
                options.forward_default = Some("A".into());
                options.forward_sign_in = Some("B".into());
            })
            .add_scheme::<NamedHandler>("A", |_| {})
            .add_scheme::<NamedHandler>("B", |_| {});
    });
    assert_eq!(policy.await, expected(["A", "A", "A", "B", "A"]));
}

#[tokio::test]
async fn a_challenge_reports_the_schemes_own_failure() {
    #[derive(Default)]
    struct Options {
        base: AuthenticationSchemeOptions,
    }

    #[derive(Injectable)]
    struct FailingHandler {}

    impl AuthenticationHandler for FailingHandler {
        type Options = Options;

        fn scheme_options(options: &Options) -> Option<&AuthenticationSchemeOptions> {
            Some(&options.base)
        }

        async fn handle_authenticate_async(
            &self,
            context: &AuthenticationHandlerContext<Options>,
        ) -> Result<AuthenticateResult> {
            Ok(AuthenticateResult::fail_with_message(context.scheme().name()))
        }

        async fn handle_challenge_async(
            &self,
            context: &AuthenticationHandlerContext<Options>,
            _: &AuthenticationProperties,
        ) -> Result<()> {
            let failure = context.authenticate_result().unwrap().failure().unwrap().message();
            context.http_context().response().headers().set("X-Result", &failure)
        }
    }

    let app = start(
        |services| {
            services
                .add_authentication_with_scheme("A")
                .add_scheme::<FailingHandler>("A", |options| options.base.forward_authenticate = Some("B".into()))
                .add_scheme::<FailingHandler>("B", |_| {});
        },
        |context| async move { context.challenge_async().await },
    );
    assert_eq!(app.result(&[]).await, "A");
}

/// The error of `run`, for schemes that `services` adds.
async fn error_of<F, Fut>(services: impl FnOnce(&mut ServiceCollection), run: F) -> String
where
    F: Fn(HttpContext) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<()>> + Send + 'static,
{
    let run = Arc::new(run);
    let app = try_start(services, |app| {
        app.run_terminal(move |context: HttpContext| {
            let run = run.clone();
            async move {
                let error = run(context.clone()).await.unwrap_err();
                context.response().headers().set("X-Result", &error.message())
            }
        });
    });
    app.unwrap().result(&[]).await
}

#[tokio::test]
async fn forwarding_in_circles_fails() {
    let circle = |services: &mut ServiceCollection| {
        services
            .add_authentication()
            .add_scheme::<NamedHandler>("A", |options| options.forward_default = Some("B".into()))
            .add_scheme::<NamedHandler>("B", |options| options.forward_default = Some("A".into()));
    };
    let none = AuthenticationProperties::new;
    let expected = "The scheme 'A' forwards to 'B', which forwards back to it.";
    let run = |context: HttpContext| async move { context.authenticate_async_with_scheme("A").await.map(drop) };
    assert_eq!(error_of(circle, run).await, expected);
    let run = move |context: HttpContext| async move { context.challenge_async_with(Some("A"), &none()).await };
    assert_eq!(error_of(circle, run).await, expected);
    let run = move |context: HttpContext| async move { context.sign_in_async_with(Some("A"), ada(), none()).await };
    assert_eq!(error_of(circle, run).await, expected);
}

#[tokio::test]
async fn mistakes_in_signing_in() {
    let header = |services: &mut ServiceCollection| {
        services.add_authentication().add_scheme::<HeaderHandler>("A", header("X-A"));
    };
    let error = error_of(header, |context| async move { context.sign_in_async(ada()).await }).await;
    assert!(error.contains("'A' is") && error.contains("HeaderHandler' which cannot be used for sign_in_async"));
    let error = error_of(header, |context| async move { context.sign_out_async().await }).await;
    assert!(error.contains("cannot be used for sign_out_async"), "{error}");

    let anonymous = |context: HttpContext| async move { context.sign_in_async(ClaimsIdentity::default()).await };
    let error = error_of(header, anonymous).await;
    assert!(error.contains("Signing in needs an authenticated identity"), "{error}");
    let allowed = |services: &mut ServiceCollection| {
        services
            .add_authentication_with(|options| options.require_authenticated_sign_in = false)
            .add_policy_scheme("P", |_| {});
    };
    let error = error_of(allowed, anonymous).await;
    assert!(error.contains("The policy scheme 'P' doesn't say which scheme to forward this to"), "{error}");
}

#[tokio::test]
async fn sign_in_and_out_results_and_defaults() {
    let app = start(
        |services| {
            services
                .add_authentication_with(|options| {
                    options.default_scheme = Some("A".into());
                    options.default_sign_in_scheme = Some("B".into());
                })
                .add_scheme::<NamedHandler>("A", |_| {})
                .add_scheme::<NamedHandler>("B", |_| {});
        },
        |context| async move {
            let properties = AuthenticationProperties { is_persistent: true, ..Default::default() };
            Results::sign_in(ada()).execute_async(context.clone()).await?;
            // Signing out uses the scheme for signing in.
            Results::sign_out().execute_async(context.clone()).await?;
            Results::sign_in_with(ada(), properties.clone(), Some("A")).execute_async(context.clone()).await?;
            Results::sign_out_with(properties, ["A", "B"]).execute_async(context).await
        },
    );
    let response = app.send(&[]).await;
    let results: Vec<_> = response.headers().get_all("x-result").iter().collect();
    assert_eq!(results, ["B in Ada false", "B out", "A in Ada true", "A out", "B out"]);
}

#[tokio::test]
async fn the_original_path() {
    #[derive(Injectable)]
    struct PathHandler {}

    impl AuthenticationHandler for PathHandler {
        type Options = ();

        async fn handle_authenticate_async(&self, _: &AuthenticationHandlerContext<()>) -> Result<AuthenticateResult> {
            Ok(AuthenticateResult::no_result())
        }

        async fn handle_challenge_async(
            &self,
            context: &AuthenticationHandlerContext<()>,
            _: &AuthenticationProperties,
        ) -> Result<()> {
            let (base, path) = (context.original_path_base(), context.original_path());
            let url = context.build_redirect_uri("/login?a=1");
            context.http_context().response().headers().set("X-Result", &format!("{base}|{path}|{url}"))
        }
    }

    let app = start(
        |services| {
            services.add_authentication().add_scheme::<PathHandler>("A", |_| {});
        },
        |context| async move {
            context.request().set_path_base("/app");
            context.request().set_path("/changed");
            context.challenge_async().await
        },
    );
    assert_eq!(app.result(&[("Host", "example.com")]).await, "|/|http://example.com/login?a=1");
}
