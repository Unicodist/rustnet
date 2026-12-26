//! Where `WebApplication` puts authentication and authorization, over real
//! sockets with JWT bearer tokens.

use rustnet_aspnetcore::*;
use rustnet_aspnetcore_authentication_jwt_bearer::*;
use rustnet_extensions_dependency_injection::Injectable;
use rustnet_net_http::{HttpClient, HttpMethod, HttpRequestMessage, SocketsHttpHandler};
use rustnet_system::Result;
use std::net::Ipv4Addr;

const SECRET: &[u8] = b"a secret of at least thirty-two bytes";

fn builder() -> WebApplicationBuilder {
    let mut builder = WebApplication::create_builder();
    builder.logging().clear_providers();
    builder.web_host().configure_kestrel(|options| {
        options.listen(Ipv4Addr::LOCALHOST, 0);
    });
    builder.authentication().add_jwt_bearer_with(|options| {
        options.audience = Some("api".into());
        options.token_validation_parameters.valid_issuer = Some("tests".into());
        options.token_validation_parameters.issuer_signing_key = Some(SymmetricSecurityKey::new(SECRET).into());
    });
    builder.services.add_authorization();
    builder
}

fn token(role: &str) -> String {
    let descriptor = SecurityTokenDescriptor {
        issuer: Some("tests".into()),
        audience: Some("api".into()),
        subject: Some(ClaimsIdentity::new([Claim::new("unique_name", "Ada"), Claim::new("role", role)], "")),
        signing_credentials: Some(SigningCredentials::new(
            SymmetricSecurityKey::new(SECRET),
            SecurityAlgorithms::HMAC_SHA256,
        )),
        ..Default::default()
    };
    JsonWebTokenHandler::new().create_token(&descriptor).unwrap()
}

async fn status(app: &WebApplication, path: &str, token: Option<&str>) -> u16 {
    let headers = token.map(|token| ("Authorization", format!("Bearer {token}")));
    send(app, HttpMethod::GET, path, headers).await.0
}

/// The status, and the origin that may read the response.
async fn send(
    app: &WebApplication,
    method: HttpMethod,
    path: &str,
    headers: impl IntoIterator<Item = (&str, String)>,
) -> (u16, Option<String>) {
    let mut handler = SocketsHttpHandler::new();
    handler.set_use_proxy(false);
    let client = HttpClient::with_handler(handler);
    let mut request = HttpRequestMessage::with_uri(method, format!("{}{path}", app.urls().to_vec()[0])).unwrap();
    for (name, value) in headers {
        request.headers.add(name, &value).unwrap();
    }
    let response = client.send_async(request).await.unwrap();
    let origin = response.headers.try_get_values("Access-Control-Allow-Origin").map(|values| values.join(","));
    (response.status_code.value(), origin)
}

fn map(app: &WebApplication) {
    app.map_get("/open", || "open");
    app.map_get("/me", |user: ClaimsPrincipal| async move { user.name().unwrap_or("-").to_owned() })
        .require_authorization();
    app.map_get("/admin", || "admin").require_authorization_with(|policy| policy.require_role(["admin"]));
}

async fn check(app: &WebApplication) {
    app.start_async().await.unwrap();
    let (user, admin) = (token("user"), token("admin"));
    for (path, statuses) in [("/open", [200, 200, 200]), ("/me", [401, 200, 200]), ("/admin", [401, 403, 200])] {
        assert_eq!(status(app, path, None).await, statuses[0], "{path}");
        assert_eq!(status(app, path, Some(&user)).await, statuses[1], "{path}");
        assert_eq!(status(app, path, Some(&admin)).await, statuses[2], "{path}");
        assert_eq!(status(app, path, Some("x.y.z")).await, statuses[0], "{path}");
    }
    app.stop_async().await.unwrap();
}

#[tokio::test]
async fn is_added_by_itself() {
    let app = builder().build().unwrap();
    // The application's middleware already knows the user.
    app.use_(|context, next| async move {
        let known = context.request().headers().contains_key("Authorization");
        assert!(known || !context.user().is_authenticated());
        next.invoke(context).await
    });
    map(&app);
    check(&app).await;
}

#[tokio::test]
async fn can_be_placed_by_the_application() {
    let steps: [fn(&WebApplication); 4] = [
        |app| {
            app.use_authentication().use_authorization();
        },
        |app| {
            app.use_authentication();
        },
        |app| {
            app.use_authorization();
        },
        |app| {
            app.use_routing().use_authentication().use_authorization();
        },
    ];
    for step in steps {
        let app = builder().build().unwrap();
        step(&app);
        map(&app);
        check(&app).await;
    }
}

#[tokio::test]
async fn protects_applications_without_endpoints() {
    let mut builder = builder();
    builder.services.add_authorization_with(|options| {
        options.set_fallback_policy(|policy| policy.require_authenticated_user());
    });
    let app = builder.build().unwrap();
    app.run_terminal(|context| async move { context.response().write_async("private").await });
    app.start_async().await.unwrap();
    assert_eq!(status(&app, "/", None).await, 401);
    assert_eq!(status(&app, "/", Some(&token("user"))).await, 200);
    app.stop_async().await.unwrap();
}

#[tokio::test]
async fn a_forgotten_service_does_not_open_endpoints() -> Result<()> {
    let mut builder = WebApplication::create_builder();
    builder.logging().clear_providers();
    builder.web_host().configure_kestrel(|options| {
        options.listen(Ipv4Addr::LOCALHOST, 0);
    });
    let app = builder.build()?;
    map(&app);
    app.start_async().await?;
    assert_eq!(status(&app, "/open", None).await, 200);
    assert_eq!(status(&app, "/me", None).await, 500);
    assert_eq!(status(&app, "/admin", Some(&token("admin"))).await, 500);
    app.stop_async().await
}

#[tokio::test]
async fn cors_goes_before_authorization() {
    let origin = ("Origin", "https://shop.example.com".to_owned());
    let preflight = [origin.clone(), ("Access-Control-Request-Method", "GET".to_owned())];
    for placed in [true, false] {
        let mut builder = builder();
        builder.services.add_cors_with(|options| {
            options.add_default_policy(|policy| policy.with_origins(["https://shop.example.com"]));
        });
        let app = builder.build().unwrap();
        app.use_cors();
        if placed {
            app.use_authentication().use_authorization();
        }
        app.map_get("/me", || "me").require_cors().require_authorization();
        app.start_async().await.unwrap();
        let allowed = placed.then(|| origin.1.clone());
        let status = if placed { 204 } else { 401 };
        assert_eq!(send(&app, HttpMethod::OPTIONS, "/me", preflight.clone()).await, (status, allowed.clone()));
        // So that a script can tell that the user must sign in.
        assert_eq!(send(&app, HttpMethod::GET, "/me", [origin.clone()]).await, (401, allowed));
        let token = ("Authorization", format!("Bearer {}", token("user")));
        let signed_in = send(&app, HttpMethod::GET, "/me", [origin.clone(), token]).await;
        assert_eq!(signed_in, (200, Some(origin.1.clone())));
        app.stop_async().await.unwrap();
    }
}

#[derive(Injectable)]
struct SecretController;

#[api_controller]
#[route("[controller]")]
#[authorize]
impl SecretController {
    #[http_get]
    fn me(&self, user: ClaimsPrincipal) -> String {
        user.name().unwrap_or("-").to_owned()
    }

    #[http_get("admin")]
    #[authorize(roles = "admin")]
    fn admin(&self) -> &'static str {
        "admin"
    }

    #[http_get("policy")]
    #[authorize("Admins", authentication_schemes = "Bearer")]
    fn policy(&self) -> &'static str {
        "policy"
    }

    #[http_get("open")]
    #[allow_anonymous]
    fn open(&self) -> &'static str {
        "open"
    }
}

#[tokio::test]
async fn controllers() {
    let mut builder = builder();
    builder.services.add_controllers();
    builder.services.add_authorization_with(|options| {
        options.add_policy("Admins", |policy| policy.require_role(["admin"]));
    });
    let app = builder.build().unwrap();
    app.map_controllers();
    app.start_async().await.unwrap();
    let (user, admin) = (token("user"), token("admin"));
    for (path, statuses) in [
        ("/secret/open", [200, 200, 200]),
        ("/secret", [401, 200, 200]),
        ("/secret/admin", [401, 403, 200]),
        ("/secret/policy", [401, 403, 200]),
    ] {
        assert_eq!(status(&app, path, None).await, statuses[0], "{path}");
        assert_eq!(status(&app, path, Some(&user)).await, statuses[1], "{path}");
        assert_eq!(status(&app, path, Some(&admin)).await, statuses[2], "{path}");
    }
    app.stop_async().await.unwrap();
}

/// A request with these headers: the status, the `Location` and the cookies
/// as `name=value`.
async fn browse(app: &WebApplication, path: &str, headers: &[(&str, &str)]) -> (u16, String, Vec<String>) {
    let mut handler = SocketsHttpHandler::new();
    handler.set_use_proxy(false);
    handler.set_use_cookies(false);
    handler.set_allow_auto_redirect(false);
    let client = HttpClient::with_handler(handler);
    let mut request =
        HttpRequestMessage::with_uri(HttpMethod::GET, format!("{}{path}", app.urls().to_vec()[0])).unwrap();
    for (name, value) in headers {
        request.headers.add(name, value).unwrap();
    }
    let response = client.send_async(request).await.unwrap();
    let values = |name: &str| response.headers.try_get_values(name).unwrap_or_default();
    let cookies = values("Set-Cookie").iter().map(|line| line.split(';').next().unwrap().to_owned()).collect();
    (response.status_code.value(), values("Location").join(","), cookies)
}

#[tokio::test]
async fn cookies_for_browsers_and_tokens_for_programs() {
    let mut builder = builder();
    builder.services.add_singleton_instance::<dyn IDataProtectionProvider>(std::sync::Arc::new(
        EphemeralDataProtectionProvider::new().unwrap(),
    ));
    builder.authentication().add_cookie_with(|options| options.login_path = "/login".into()).add_policy_scheme(
        "CookieOrToken",
        |options| {
            options.set_forward_default_selector(|context| {
                let token = context.request().headers().contains_key("Authorization");
                Some(if token { "Bearer" } else { "Cookies" }.to_owned())
            });
        },
    );
    builder.services.configure::<AuthenticationOptions>(|options| {
        options.default_scheme = Some("CookieOrToken".into());
    });
    builder.services.add_cookie_policy(|options| {
        options.check_consent_needed(|_| true);
    });
    let app = builder.build().unwrap();
    app.use_cookie_policy();
    map(&app);
    app.map_get("/login", |context: HttpContext| async move {
        // Not essential, unlike the cookie of the sign-in.
        context.response().cookies().append("theme", "dark")?;
        let claims = [Claim::new(ClaimTypes::NAME, "Ada"), Claim::new(ClaimTypes::ROLE, "admin")];
        context.sign_in_async(ClaimsIdentity::new(claims, "Password")).await
    });
    app.map_branch("/shop", |shop| {
        shop.run_terminal(|context| async move { context.challenge_async().await });
    });
    app.start_async().await.unwrap();

    let (status, location, _) = browse(&app, "/admin", &[]).await;
    assert_eq!((status, location.ends_with("/login?ReturnUrl=%2Fadmin")), (302, true), "{location}");
    // The path before the branch.
    let (_, location, _) = browse(&app, "/shop/cart", &[]).await;
    assert!(location.ends_with("/login?ReturnUrl=%2Fshop%2Fcart"), "{location}");
    let (status, location, cookies) = browse(&app, "/login?ReturnUrl=/admin", &[]).await;
    assert_eq!((status, location.as_str(), cookies.len()), (302, "/admin", 1));
    assert_eq!(browse(&app, "/admin", &[("Cookie", &cookies[0])]).await.0, 200);

    let bearer = |role: &str| format!("Bearer {}", token(role));
    assert_eq!(browse(&app, "/admin", &[("Authorization", &bearer("admin"))]).await.0, 200);
    assert_eq!(browse(&app, "/admin", &[("Authorization", &bearer("user"))]).await.0, 403);
    assert_eq!(browse(&app, "/admin", &[("Authorization", "Bearer x")]).await.0, 401);
    app.stop_async().await.unwrap();
}
