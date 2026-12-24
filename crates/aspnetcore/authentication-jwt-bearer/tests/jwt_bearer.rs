//! JWT bearer authentication, without a server.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use http_body_util::BodyExt;
use rustnet_aspnetcore_authentication::*;
use rustnet_aspnetcore_authentication_jwt_bearer::*;
use rustnet_aspnetcore_authorization::*;
use rustnet_aspnetcore_http::*;
use rustnet_aspnetcore_routing::*;
use rustnet_extensions_configuration::*;
use rustnet_extensions_dependency_injection::*;
use rustnet_extensions_logging_abstractions::NullLoggerFactory;
use rustnet_system::{DateTime, Exception, Result, TimeSpan};
use std::sync::Arc;

const SECRET: &[u8] = b"a secret of at least thirty-two bytes";
const ISSUER: &str = "https://login.example.com";
const AUDIENCE: &str = "orders-api";

fn descriptor() -> SecurityTokenDescriptor {
    let claims = [Claim::new("sub", "42"), Claim::new("unique_name", "Ada"), Claim::new("role", "admin")];
    SecurityTokenDescriptor {
        issuer: Some(ISSUER.into()),
        audience: Some(AUDIENCE.into()),
        subject: Some(ClaimsIdentity::new(claims, "")),
        signing_credentials: Some(SigningCredentials::new(
            SymmetricSecurityKey::new(SECRET),
            SecurityAlgorithms::HMAC_SHA256,
        )),
        ..Default::default()
    }
}

fn token(change: impl FnOnce(&mut SecurityTokenDescriptor)) -> String {
    let mut descriptor = descriptor();
    change(&mut descriptor);
    JsonWebTokenHandler::new().create_token(&descriptor).unwrap()
}

fn valid(options: &mut JwtBearerOptions) {
    options.audience = Some(AUDIENCE.into());
    options.token_validation_parameters.valid_issuer = Some(ISSUER.into());
    options.token_validation_parameters.issuer_signing_key = Some(SymmetricSecurityKey::new(SECRET).into());
}

struct App {
    app: HostingApplication,
    _services: ServiceProvider,
}

fn start_with(services: impl FnOnce(&mut ServiceCollection)) -> App {
    let mut collection = ServiceCollection::new();
    services(&mut collection);
    collection.add_authorization();
    let services = collection.build_service_provider().unwrap();
    let source = Arc::new(EndpointDataSource::new());
    let routes = EndpointRoutes::new(source.clone());
    routes
        .map_get("/me", |user: ClaimsPrincipal, context: HttpContext| async move {
            let id = user.find_first_value(ClaimTypes::NAME_IDENTIFIER).map(str::to_owned);
            let token = context.get_token_async("access_token").await?.is_some();
            Result::Ok(format!("{} {} {token}", user.name().unwrap_or("-"), id.unwrap_or_default()))
        })
        .require_authorization();
    routes.map_get("/admin", || "admin").require_authorization_with(|policy| policy.require_role(["admin"]));
    routes.map_get("/boss", || "boss").require_authorization_with(|policy| policy.require_role(["boss"]));
    routes.map_get("/open", |user: ClaimsPrincipal| async move { user.is_authenticated().to_string() });
    let builder = ApplicationBuilder::new();
    builder.set_property(source);
    builder.use_routing();
    builder.use_authentication();
    builder.use_authorization();
    builder.use_endpoints();
    let pipeline = builder.build(&services).unwrap();
    let scopes = services.get_required_service::<dyn IServiceScopeFactory>().unwrap();
    App { app: HostingApplication::new(pipeline, scopes, &NullLoggerFactory), _services: services }
}

fn start(configure: impl Fn(&mut JwtBearerOptions) + Send + Sync + 'static) -> App {
    start_with(|services| {
        services.add_authentication().add_jwt_bearer_with(move |options| {
            valid(options);
            configure(options);
        });
    })
}

impl App {
    /// The status, and the `WWW-Authenticate` header or else the body.
    async fn get(&self, path: &str, authorization: Option<&str>) -> (u16, String) {
        let mut request = http::Request::builder().uri(path);
        if let Some(value) = authorization {
            request = request.header("Authorization", value.as_bytes());
        }
        let request = request.body(RequestBody::empty()).unwrap();
        let (parts, body) = self.app.process_request(request, Arc::default(), 1).await.unwrap().into_parts();
        let text = match parts.headers.get("www-authenticate") {
            Some(challenge) => challenge.to_str().unwrap().to_owned(),
            None => String::from_utf8(body.collect().await.unwrap().to_bytes().to_vec()).unwrap(),
        };
        (parts.status.as_u16(), text)
    }

    async fn with_token(&self, path: &str, token: &str) -> (u16, String) {
        self.get(path, Some(&format!("Bearer {token}"))).await
    }
}

#[tokio::test]
async fn a_valid_token_is_the_user() {
    let app = start(|_| {});
    let token = token(|_| {});
    assert_eq!(app.with_token("/me", &token).await, (200, "Ada 42 true".into()));
    assert_eq!(app.get("/me", Some(&format!("bEARER   {token} "))).await.0, 200);
    assert_eq!(app.with_token("/admin", &token).await.0, 200);
    assert_eq!(app.with_token("/boss", &token).await, (403, String::new()));
    let app = start(|options| {
        options.save_token = false;
        options.map_inbound_claims = false;
        options.token_validation_parameters.name_claim_type = "sub".into();
        options.token_validation_parameters.role_claim_type = "role".into();
    });
    assert_eq!(app.with_token("/me", &token).await, (200, "42  false".into()));
    assert_eq!(app.with_token("/admin", &token).await.0, 200);
}

#[tokio::test]
async fn requests_without_a_token_are_anonymous() {
    let app = start(|_| {});
    let token = token(|_| {});
    let others = [None, Some(""), Some("Bearer"), Some("Bearer "), Some("Basic QTpi"), Some(&*token), Some("Béarer x")];
    for authorization in others {
        assert_eq!(app.get("/me", authorization).await, (401, "Bearer".into()), "{authorization:?}");
        assert_eq!(app.get("/open", authorization).await, (200, "false".into()));
    }
}

#[tokio::test]
async fn refused_tokens_say_why() {
    let app = start(|_| {});
    let past = DateTime::utc_now() - TimeSpan::from_hms(2, 0, 0);
    let later = DateTime::utc_now() + TimeSpan::from_hms(1, 0, 0);
    let other_key = SigningCredentials::new(SymmetricSecurityKey::new([1; 32]), SecurityAlgorithms::HMAC_SHA256);
    let expired = token(|t| {
        t.not_before = Some(past);
        t.expires = Some(past + TimeSpan::from_hms(1, 0, 0));
    });
    let format = "MM/dd/yyyy HH:mm:ss";
    let expired_at = (past + TimeSpan::from_hms(1, 0, 0)).to_string_format(format).unwrap();
    let valid_from = later.to_string_format(format).unwrap();
    let cases = [
        (expired, format!("The token expired at '{expired_at}'")),
        (
            token(|t| {
                t.not_before = Some(later);
                t.expires = Some(later + TimeSpan::from_hms(1, 0, 0));
            }),
            format!("The token is not valid before '{valid_from}'"),
        ),
        (token(|t| t.audience = Some("a\"b\\c\r\né".into())), "The audience 'a'b'c???' is invalid".into()),
        (token(|t| t.audience = None), "The audience '(null)' is invalid".into()),
        (
            token(|t| t.issuer = Some("https://evil.example".into())),
            "The issuer 'https://evil.example' is invalid".into(),
        ),
        (token(|t| t.signing_credentials = Some(other_key.clone())), "The signature is invalid".into()),
        (
            token(|t| {
                let SigningCredentials { key, algorithm } = other_key.clone();
                t.signing_credentials = Some(SigningCredentials { key: key.with_key_id("k9"), algorithm });
            }),
            "The signature key was not found".into(),
        ),
    ];
    for (token, description) in cases {
        let expected = format!("Bearer error=\"invalid_token\", error_description=\"{description}\"");
        assert_eq!(app.with_token("/me", &token).await, (401, expected));
        assert_eq!(app.with_token("/open", &token).await, (200, "false".into()));
    }
    assert_eq!(app.with_token("/me", "nonsense").await, (401, "Bearer error=\"invalid_token\"".into()));
    // A long audience doesn't become a long header.
    let long = token(|t| t.audience = Some("x".repeat(5000)));
    assert!(app.with_token("/me", &long).await.1.len() < 600);

    let quiet = start(|options| {
        options.include_error_details = false;
        options.challenge = "Bearer realm=\"orders\"".into();
    });
    assert_eq!(quiet.with_token("/me", &long).await, (401, "Bearer realm=\"orders\"".into()));
    let realm = start(|options| options.challenge = "Bearer realm=\"orders\"".into());
    assert_eq!(realm.with_token("/me", "x").await.1, "Bearer realm=\"orders\", error=\"invalid_token\"");
}

#[tokio::test]
async fn nothing_is_accepted_without_a_key_an_issuer_and_an_audience() {
    let token = token(|_| {});
    let changes: [fn(&mut JwtBearerOptions); 3] = [
        |options| options.token_validation_parameters.issuer_signing_key = None,
        |options| options.token_validation_parameters.valid_issuer = None,
        |options| options.audience = None,
    ];
    for change in changes {
        assert_eq!(start(change).with_token("/me", &token).await.0, 401);
    }
    // The parameters win over `audience`.
    let app = start(|options| options.token_validation_parameters.valid_audience = Some("other".into()));
    assert_eq!(app.with_token("/me", &token).await.0, 401);
}

#[tokio::test]
async fn events_decide() {
    let app = start(|options| {
        options.events.on_message_received(|context| async move {
            assert_eq!(context.scheme_name(), "Bearer");
            match context.http_context().request().query().get("do") {
                Some("skip") => context.no_result(),
                Some("fail") => context.fail("no"),
                Some("error") => return Err(Exception::invalid_operation("broken")),
                Some("guest") => {
                    context.success(ClaimsPrincipal::new(ClaimsIdentity::new([], "Guest")));
                }
                Some(token) => context.set_token(token),
                None => {}
            }
            Ok(())
        });
        options.events.on_token_validated(|context| async move {
            assert_eq!(context.security_token().issuer(), Some(ISSUER));
            match context.http_context().request().headers().get("X-Do").as_deref() {
                Some("ban") => context.fail("banned"),
                Some("rename") => {
                    let claims = [Claim::new(ClaimTypes::NAME, "Eve")];
                    context.set_principal(ClaimsPrincipal::new(ClaimsIdentity::new(claims, "Changed")));
                }
                _ => {}
            }
            Ok(())
        });
    });
    let token = token(|_| {});
    assert_eq!(app.get(&format!("/me?do={token}"), None).await, (200, "Ada 42 true".into()));
    assert_eq!(app.with_token("/me?do=skip", &token).await, (401, "Bearer".into()));
    assert_eq!(app.with_token("/me?do=fail", &token).await, (401, "Bearer error=\"invalid_token\"".into()));
    assert_eq!(app.with_token("/me?do=error", &token).await.0, 500);
    assert_eq!(app.get("/me?do=guest", None).await, (200, "-  false".into()));

    let send = |what: &'static str| {
        let request = http::Request::builder().uri("/me").header("X-Do", what);
        let request = request.header("Authorization", format!("Bearer {token}")).body(RequestBody::empty()).unwrap();
        app.app.process_request(request, Arc::default(), 1)
    };
    assert_eq!(send("ban").await.unwrap().status(), 401);
    let body = send("rename").await.unwrap().into_body().collect().await.unwrap().to_bytes();
    assert_eq!(body, "Eve  true");
}

#[tokio::test]
async fn events_write_responses() {
    let app = start(|options| {
        options.events.on_authentication_failed(|context| async move {
            assert_eq!(context.exception().security_token_error(), Some(SecurityTokenError::Malformed));
            context.http_context().response().headers().set("X-Failed", "1")
        });
        options.events.on_challenge(|context| async move {
            if context.http_context().request().query().contains_key("mine") {
                context.handle_response();
                return context.http_context().response().set_status_code(418);
            }
            assert_eq!(context.error().is_some(), context.authenticate_failure().is_some());
            context.set_error(Some("mine".into()));
            context.set_error_description(None);
            context.set_error_uri(Some("https://example.com/help".into()));
            Ok(())
        });
        options
            .events
            .on_forbidden(|context| async move { context.http_context().response().write_async("no!").await });
    });
    let mine = "Bearer error=\"mine\", error_uri=\"https://example.com/help\"";
    assert_eq!(app.get("/me", None).await, (401, mine.into()));
    assert_eq!(app.with_token("/me", "x").await, (401, mine.into()));
    assert_eq!(app.get("/me?mine", None).await, (418, String::new()));
    assert_eq!(app.with_token("/boss", &token(|_| {})).await, (403, "no!".into()));
}

fn configured(settings: &[(&str, &str)], code: fn(&mut JwtBearerOptions)) -> (App, Arc<ConfigurationRoot>) {
    let settings: Vec<_> =
        settings.iter().map(|(key, value)| (format!("Authentication:Schemes:Bearer:{key}"), *value)).collect();
    let mut builder = ConfigurationBuilder::new();
    builder.add_in_memory_collection(settings);
    let configuration = builder.build().unwrap();
    let service = configuration.clone();
    let app = start_with(|services| {
        services.add_singleton_instance::<dyn IConfiguration>(service);
        services.add_authentication().add_jwt_bearer_with(code);
    });
    (app, configuration)
}

#[tokio::test]
async fn settings() {
    let key = STANDARD.encode(SECRET);
    let token = token(|_| {});
    let full = [
        ("ValidIssuer", ISSUER),
        ("ValidAudiences:0", "x"),
        ("ValidAudiences:1", AUDIENCE),
        ("SigningKeys:0:Id", "other"),
        ("SigningKeys:0:Issuer", ISSUER),
        ("SigningKeys:0:Value", &key),
    ];
    let status = |settings: &[(&str, &str)]| {
        let (app, _) = configured(settings, |_| {});
        let token = token.clone();
        async move { app.with_token("/me", &token).await.0 }
    };
    assert_eq!(status(&full).await, 200);
    // Anything left out refuses every token.
    assert_eq!(status(&[]).await, 401);
    assert_eq!(status(&full[1..]).await, 401);
    assert_eq!(status(&[&full[..1], &full[3..]].concat()).await, 401);
    assert_eq!(status(&full[..3]).await, 401);
    // Unless the checks are turned off.
    let off = [("ValidateIssuer", "False"), ("SigningKeys:0:Value", &*key), ("ValidAudience", AUDIENCE)];
    assert_eq!(status(&off).await, 200);
    // The issuer comes from code, or isn't checked.
    let (app, _) =
        configured(&full[1..], |options| options.token_validation_parameters.valid_issuer = Some(ISSUER.into()));
    assert_eq!(app.with_token("/me", &token).await.0, 200);
    assert_eq!(status(&[&full[1..], &[("ValidateIssuer", "false")]].concat()).await, 200);
    // The key of an issuer that isn't valid.
    assert_eq!(status(&[&full[..], &[("SigningKeys:0:Issuer", "other")]].concat()).await, 401);
    for (name, value) in
        [("SigningKeys:0:Value", "?"), ("ValidateIssuer", "maybe"), ("Authority", ISSUER), ("MetadataAddress", ISSUER)]
    {
        assert_eq!(status(&[&full[..], &[(name, value)]].concat()).await, 500, "{name}");
    }
    // Code wins.
    let (app, _) = configured(&full, |options| options.token_validation_parameters.valid_issuer = Some("other".into()));
    assert_eq!(app.with_token("/me", &token).await.0, 401);
}

#[tokio::test]
async fn an_issuer_cannot_sign_for_another() {
    let (own, partner) = (STANDARD.encode(SECRET), STANDARD.encode([1; 32]));
    let settings = [
        ("ValidIssuers:0", ISSUER),
        ("ValidIssuers:1", "partner"),
        ("ValidAudience", AUDIENCE),
        ("SigningKeys:0:Issuer", ISSUER),
        ("SigningKeys:0:Value", &*own),
        ("SigningKeys:1:Issuer", "partner"),
        ("SigningKeys:1:Value", &*partner),
    ];
    let (app, _) = configured(&settings, |_| {});
    let by_partner = |issuer: &str| {
        let key = SymmetricSecurityKey::new([1; 32]);
        token(|t| {
            t.issuer = Some(issuer.into());
            t.signing_credentials = Some(SigningCredentials::new(key, SecurityAlgorithms::HMAC_SHA256));
        })
    };
    assert_eq!(app.with_token("/me", &token(|_| {})).await.0, 200);
    assert_eq!(app.with_token("/me", &by_partner("partner")).await.0, 200);
    assert_eq!(app.with_token("/me", &by_partner(ISSUER)).await.0, 401);
}

#[tokio::test]
async fn events_cannot_wait_for_themselves() {
    let app = start(|options| {
        options.events.on_token_validated(|context| async move {
            context.http_context().get_token_async("access_token").await.map(drop)
        });
    });
    let token = token(|_| {});
    let response = tokio::time::timeout(std::time::Duration::from_secs(10), app.with_token("/me", &token));
    assert_eq!(response.await.expect("an answer").0, 500);
}

#[tokio::test]
async fn settings_reload() {
    let key = STANDARD.encode(SECRET);
    let settings = [("ValidIssuer", ISSUER), ("ValidAudience", AUDIENCE), ("SigningKeys:0:Value", &*key)];
    let (app, configuration) = configured(&settings, |_| {});
    let token = token(|_| {});
    assert_eq!(app.with_token("/me", &token).await.0, 200);
    configuration.set("Authentication:Schemes:Bearer:ValidIssuer", Some("other")).unwrap();
    configuration.reload().unwrap();
    assert_eq!(app.with_token("/me", &token).await.0, 401);
}

#[tokio::test]
async fn two_issuers() {
    let app = start_with(|services| {
        services.add_authentication_with_scheme("Bearer").add_jwt_bearer_with(valid).add_jwt_bearer_scheme(
            "Partner",
            |options| {
                valid(options);
                options.token_validation_parameters.valid_issuer = Some("partner".into());
            },
        );
        services.add_authorization_with(|options| {
            options.set_default_policy(|policy| {
                policy.add_authentication_schemes(["Bearer", "Partner"]).require_authenticated_user()
            });
        });
    });
    for issuer in [ISSUER, "partner"] {
        let token = token(|t| t.issuer = Some(issuer.into()));
        assert_eq!(app.with_token("/me", &token).await.0, 200, "{issuer}");
        // Policies without schemes know the default one only.
        assert_eq!(app.with_token("/admin", &token).await.0, if issuer == ISSUER { 200 } else { 401 });
    }
    assert_eq!(app.with_token("/me", &token(|t| t.issuer = Some("third".into()))).await.0, 401);
}
