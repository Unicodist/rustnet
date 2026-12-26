//! Cookie authentication, without a server.

use rustnet_aspnetcore_authentication::*;
use rustnet_aspnetcore_authentication_cookies::*;
use rustnet_aspnetcore_authorization::*;
use rustnet_aspnetcore_data_protection::*;
use rustnet_aspnetcore_http::*;
use rustnet_aspnetcore_routing::*;
use rustnet_extensions_dependency_injection::*;
use rustnet_extensions_logging_abstractions::NullLoggerFactory;
use rustnet_system::{DateTimeOffset, Guid, Result, TimeSpan};
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

const NAME: &str = ".AspNetCore.Cookies";
const HOUR: i64 = 3600;

/// Seconds since the test began.
#[derive(Clone, Default)]
struct Clock(Arc<AtomicI64>);

impl Clock {
    fn set(&self, seconds: i64) {
        self.0.store(seconds, Ordering::SeqCst);
    }

    fn now(&self) -> DateTimeOffset {
        DateTimeOffset::from_unix_time_seconds(1_800_000_000 + self.0.load(Ordering::SeqCst)).unwrap()
    }
}

struct App {
    app: HostingApplication,
    clock: Clock,
    _services: ServiceProvider,
}

fn user(name: &str) -> ClaimsPrincipal {
    // "Ada2" is another user who is called "Ada".
    let claims =
        [Claim::new(ClaimTypes::NAME, name.trim_end_matches('2')), Claim::new(ClaimTypes::NAME_IDENTIFIER, name)];
    ClaimsIdentity::new(claims, "Cookies").into()
}

fn start(configure: impl Fn(&mut CookieAuthenticationOptions) + Send + Sync + 'static) -> App {
    let mut collection = ServiceCollection::new();
    let clock = Clock::default();
    let time = clock.clone();
    collection.add_authentication().add_cookie_with(move |options| {
        let time = time.clone();
        options.set_time_provider(move || time.now());
        options.expire_time_span = TimeSpan::from_ticks(TimeSpan::TICKS_PER_HOUR);
        configure(options);
    });
    collection.add_authorization();
    collection.add_singleton_instance::<dyn IDataProtectionProvider>(Arc::new(
        EphemeralDataProtectionProvider::new().unwrap(),
    ));
    let services = collection.build_service_provider().unwrap();
    let source = Arc::new(EndpointDataSource::new());
    let routes = EndpointRoutes::new(source.clone());
    routes.map_get("/who", |user: ClaimsPrincipal| async move { user.name().unwrap_or("-").to_owned() });
    routes.map_get("/me", || "me").require_authorization();
    routes.map_get("/admin", || "admin").require_authorization_with(|policy| policy.require_role(["admin"]));
    routes.map_get("/json", || async { Results::json(1) }).require_authorization().disable_cookie_redirect();
    for path in ["/in/{name}", "/Account/Login"] {
        routes.map_get(path, |context: HttpContext| async move {
            let name = context.request().with_route_values(|values| values.get("name").map(str::to_owned));
            let query = context.request().query();
            let properties = AuthenticationProperties {
                is_persistent: query.get("remember").is_some(),
                allow_refresh: query.get("fixed").map(|_| false),
                redirect_uri: query.get("to").map(str::to_owned),
                ..Default::default()
            };
            let name = name.unwrap_or_else(|| "Ada".into());
            context.sign_in_async_with(None, user(&name), properties).await
        });
    }
    for path in ["/out", "/Account/Logout"] {
        routes.map_get(path, |context: HttpContext| async move { context.sign_out_async().await });
    }
    let builder = ApplicationBuilder::new();
    builder.set_property(source);
    builder.use_routing();
    builder.use_authentication();
    builder.use_authorization();
    builder.use_endpoints();
    let pipeline = builder.build(&services).unwrap();
    let scopes = services.get_required_service::<dyn IServiceScopeFactory>().unwrap();
    App { app: HostingApplication::new(pipeline, scopes, &NullLoggerFactory), clock, _services: services }
}

/// A browser: its cookies, and the last response.
#[derive(Default, Clone)]
struct Client {
    cookies: BTreeMap<String, String>,
    status: u16,
    headers: http::HeaderMap,
    body: String,
}

impl Client {
    fn header(&self, name: &str) -> &str {
        self.headers.get(name).map_or("", |value| value.to_str().unwrap())
    }

    fn set_cookies(&self) -> Vec<&str> {
        self.headers.get_all("set-cookie").iter().map(|line| line.to_str().unwrap()).collect()
    }
}

impl App {
    async fn get(&self, client: &mut Client, url: &str) -> u16 {
        self.get_with(client, url, &[]).await
    }

    async fn get_with(&self, client: &mut Client, url: &str, headers: &[(&str, &str)]) -> u16 {
        use http_body_util::BodyExt;
        let cookies: Vec<String> = client.cookies.iter().map(|(name, value)| format!("{name}={value}")).collect();
        let mut request = http::Request::builder().uri(url).header("Host", "example.com");
        if !cookies.is_empty() {
            request = request.header("Cookie", cookies.join("; "));
        }
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let request = request.body(RequestBody::empty()).unwrap();
        let response = self.app.process_request(request, Arc::default(), 1).await.unwrap();
        client.status = response.status().as_u16();
        client.headers = response.headers().clone();
        client.body = String::from_utf8(response.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();
        for line in client.set_cookies().into_iter().map(str::to_owned).collect::<Vec<_>>() {
            let (name, value) = line.split(';').next().unwrap().split_once('=').unwrap();
            if line.contains("expires=Thu, 01 Jan 1970") {
                client.cookies.remove(name);
            } else {
                client.cookies.insert(name.to_owned(), value.to_owned());
            }
        }
        client.status
    }

    async fn who(&self, client: &mut Client) -> String {
        assert_eq!(self.get(client, "/who").await, 200);
        client.body.clone()
    }

    async fn signed_in(&self) -> Client {
        let mut client = Client::default();
        assert_eq!(self.get(&mut client, "/in/Ada").await, 200);
        client
    }
}

#[tokio::test]
async fn signing_in_and_out() {
    let app = start(|_| {});
    let mut client = Client::default();
    assert_eq!(app.who(&mut client).await, "-");
    app.get(&mut client, "/in/Ada").await;
    let line = client.set_cookies()[0].to_owned();
    assert!(line.starts_with(".AspNetCore.Cookies=CfDJ8") && line.ends_with("; path=/; samesite=lax; httponly"));
    assert_eq!(client.header("cache-control"), "no-cache,no-store");
    assert_eq!(client.header("pragma"), "no-cache");
    assert_eq!(client.header("expires"), "Thu, 01 Jan 1970 00:00:00 GMT");
    assert_eq!(app.who(&mut client).await, "Ada");
    assert!(client.set_cookies().is_empty());
    assert_eq!(app.get(&mut client, "/me").await, 200);

    app.get(&mut client, "/out").await;
    let expected = [".AspNetCore.Cookies=; expires=Thu, 01 Jan 1970 00:00:00 GMT; path=/; samesite=lax; httponly"];
    assert_eq!(client.set_cookies(), expected);
    assert_eq!(app.who(&mut client).await, "-");
}

#[tokio::test]
async fn invalid_cookies_are_anonymous() {
    let app = start(|_| {});
    for value in ["", "nonsense", "chunks-2", "CfDJ8AAAA"] {
        let mut client = Client::default();
        client.cookies.insert(NAME.into(), value.into());
        assert_eq!(app.who(&mut client).await, "-");
        assert_eq!(app.get(&mut client, "/me").await, 302);
    }
}

#[tokio::test]
async fn persistent_cookies_say_when_they_expire() {
    let app = start(|_| {});
    let mut client = Client::default();
    app.get(&mut client, "/in/Ada?remember=1").await;
    assert!(client.set_cookies()[0].contains("; expires=Fri, 15 Jan 2027 09:00:00 GMT;"), "{:?}", client.set_cookies());
    // The renewed one as well.
    app.clock.set(HOUR * 3 / 4);
    assert_eq!(app.who(&mut client).await, "Ada");
    assert!(client.set_cookies()[0].contains("; expires=Fri, 15 Jan 2027 09:45:00 GMT;"), "{:?}", client.set_cookies());
}

#[tokio::test]
async fn sliding_expiration() {
    let app = start(|_| {});
    let mut client = app.signed_in().await;
    app.clock.set(HOUR / 2);
    app.who(&mut client).await;
    assert!(client.set_cookies().is_empty());
    app.clock.set(HOUR / 2 + 1);
    let mut old = client.clone();
    app.who(&mut client).await;
    assert_eq!(client.set_cookies().len(), 1);
    assert_eq!(client.header("cache-control"), "no-cache,no-store");
    app.clock.set(HOUR + 1);
    assert_eq!(app.who(&mut old).await, "-");
    assert_eq!(app.who(&mut client).await, "Ada");

    // Not if the sign-in or the options say so.
    let fixed = start(|options| options.sliding_expiration = false);
    for (app, url) in [(&app, "/in/Ada?fixed=1"), (&fixed, "/in/Ada")] {
        app.clock.set(0);
        let mut client = Client::default();
        app.get(&mut client, url).await;
        app.clock.set(HOUR - 1);
        assert_eq!(app.who(&mut client).await, "Ada");
        assert!(client.set_cookies().is_empty());
        app.clock.set(HOUR + 1);
        assert_eq!(app.who(&mut client).await, "-");
    }
}

#[tokio::test]
async fn signing_out_wins_over_renewal() {
    let app = start(|_| {});
    let mut client = app.signed_in().await;
    app.clock.set(HOUR - 1);
    app.get(&mut client, "/out").await;
    assert_eq!(client.set_cookies().len(), 1);
    assert!(client.cookies.is_empty());
    let mut client = app.signed_in().await;
    app.clock.set(HOUR * 2 - 2);
    app.get(&mut client, "/in/Bob").await;
    assert_eq!(client.set_cookies().len(), 1);
    assert_eq!(app.who(&mut client).await, "Bob");
}

#[tokio::test]
async fn challenges_and_forbids_redirect() {
    let app = start(|_| {});
    let mut client = Client::default();
    assert_eq!(app.get(&mut client, "/me?a=1&b=2").await, 302);
    assert_eq!(client.header("location"), "http://example.com/Account/Login?ReturnUrl=%2Fme%3Fa%3D1%26b%3D2");
    let mut client = app.signed_in().await;
    assert_eq!(app.get(&mut client, "/admin").await, 302);
    assert_eq!(client.header("location"), "http://example.com/Account/AccessDenied?ReturnUrl=%2Fadmin");

    // Scripts and APIs get the status.
    let script = [("X-Requested-With", "XMLHttpRequest")];
    assert_eq!(app.get_with(&mut client, "/admin", &script).await, 403);
    let mut client = Client::default();
    for (url, headers) in [("/me", &script[..]), ("/me?X-Requested-With=XMLHttpRequest", &[]), ("/json", &[])] {
        assert_eq!(app.get_with(&mut client, url, headers).await, 401, "{url}");
        assert!(client.header("location").starts_with("http://example.com/Account/Login?ReturnUrl=%2F"));
    }
}

#[tokio::test]
async fn return_urls() {
    let app = start(|_| {});
    let mut client = Client::default();
    assert_eq!(app.get(&mut client, "/Account/Login?ReturnUrl=%2Fme%3Fa%3D1").await, 302);
    assert_eq!(client.header("location"), "/me?a=1");
    for url in ["//evil.com", "/%5Cevil.com", "https://evil.com", "~/me", "me", ""] {
        assert_eq!(app.get(&mut client, &format!("/Account/Login?ReturnUrl={url}")).await, 200, "{url}");
        assert_eq!(client.header("location"), "");
    }
    // Only at the login path, but the application may say another.
    assert_eq!(app.get(&mut client, "/in/Ada?ReturnUrl=/me").await, 200);
    assert_eq!(app.get(&mut client, "/in/Ada?to=https://other.com/").await, 302);
    assert_eq!(client.header("location"), "https://other.com/");
    let script = [("X-Requested-With", "XMLHttpRequest")];
    assert_eq!(app.get_with(&mut client, "/account/login?ReturnUrl=/me", &script).await, 200);
    assert_eq!(client.header("location"), "/me");
    assert_eq!(app.get(&mut client, "/Account/Logout?ReturnUrl=/bye").await, 302);
    assert_eq!(client.header("location"), "/bye");
    assert!(client.cookies.is_empty());
}

#[tokio::test]
async fn validating_the_principal() {
    let app = start(|options| {
        options.events.on_validate_principal(|context| async move {
            match context.principal().unwrap().name() {
                Some("Mallory") => context.reject_principal(),
                Some("Ada") => {
                    context.replace_principal(user("Ada L."));
                    context.set_should_renew(true);
                }
                _ => {}
            }
            Ok(())
        });
    });
    let mut client = app.signed_in().await;
    assert_eq!(app.who(&mut client).await, "Ada L.");
    assert_eq!(client.set_cookies().len(), 1);
    assert_eq!(app.who(&mut client).await, "Ada L.");
    assert!(client.set_cookies().is_empty());

    app.get(&mut client, "/in/Mallory").await;
    // Also when their cookie is due for renewal.
    app.clock.set(HOUR - 1);
    assert_eq!(app.who(&mut client).await, "-");
    assert!(client.set_cookies().is_empty());
}

#[tokio::test]
async fn sign_in_and_out_events() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let events = log.clone();
    let app = start(move |options| {
        let events = events.clone();
        options.events.on_signing_in(|context| async move {
            context.set_principal(user(&format!("{}!", context.principal().name().unwrap())));
            let mut cookie = context.cookie_options();
            cookie.domain = Some("example.com".into());
            context.set_cookie_options(cookie);
            Ok(())
        });
        let own = events.clone();
        options.events.on_signed_in(move |context| {
            own.lock().unwrap().push(format!("in {}", context.principal().name().unwrap()));
            let mut properties = context.properties();
            properties.redirect_uri = Some("/welcome".into());
            context.set_properties(properties);
            async { Ok(()) }
        });
        options.events.on_signing_out(move |_| {
            events.lock().unwrap().push("out".to_owned());
            async { Ok(()) }
        });
        options.events.on_redirect_to_return_url(|context| async move {
            context.http_context().response().headers().set("X-Next", &context.redirect_uri())
        });
        options
            .events
            .on_redirect_to_login(|context| async move { context.http_context().response().set_status_code(418) });
        options.events.on_check_sliding_expiration(|context| async move {
            context.set_should_renew(context.elapsed_time() > context.remaining_time());
            Ok(())
        });
    });
    let mut client = app.signed_in().await;
    assert!(client.set_cookies()[0].contains("; domain=example.com; path=/;"));
    assert_eq!(client.header("x-next"), "/welcome");
    assert_eq!(app.who(&mut client).await, "Ada!");
    app.get(&mut client, "/out").await;
    assert_eq!(*log.lock().unwrap(), ["in Ada!", "out"]);
    assert_eq!(app.get(&mut Client::default(), "/me").await, 418);
}

#[tokio::test]
async fn long_cookies_are_split() {
    let app = start(|options| {
        options.cookie_manager =
            Some(Arc::new(ChunkingCookieManager { chunk_size: Some(200), throw_for_partial_cookies: false }));
    });
    let mut client = app.signed_in().await;
    assert!(client.set_cookies()[0].starts_with(".AspNetCore.Cookies=chunks-"));
    assert!(client.set_cookies().iter().all(|line| line.len() <= 200), "{:?}", client.set_cookies());
    let count = client.cookies.len();
    assert!(count > 3);
    assert_eq!(app.who(&mut client).await, "Ada");
    // The middle one is lost.
    let mut partial = client.clone();
    partial.cookies.remove(".AspNetCore.CookiesC2");
    assert_eq!(app.who(&mut partial).await, "-");
    app.get(&mut client, "/out").await;
    assert!(client.cookies.is_empty(), "{:?}", client.cookies);
}

/// A request of an application with these services.
struct Request {
    context: HttpContext,
    _services: ServiceProvider,
}

fn request(mut services: ServiceCollection) -> Request {
    let provider = EphemeralDataProtectionProvider::new().unwrap();
    services.add_singleton_instance::<dyn IDataProtectionProvider>(Arc::new(provider));
    let services = services.build_service_provider().unwrap();
    let scopes = services.get_required_service::<dyn IServiceScopeFactory>().unwrap();
    let request = http::Request::new(RequestBody::empty());
    Request { context: HttpContext::new(request, Arc::default(), 1, scopes), _services: services }
}

/// Runs `run` for a request with `cookies`. Returns the `Set-Cookie` headers.
fn with_cookies(cookies: &str, run: impl FnOnce(&HttpContext) -> Result<()>) -> Vec<String> {
    let request = request(ServiceCollection::new());
    let context = &request.context;
    context.request().headers().set("Cookie", cookies).unwrap();
    run(context).unwrap();
    context.response().headers().get_values("Set-Cookie")
}

#[test]
fn chunks() {
    let manager = ChunkingCookieManager { chunk_size: Some(30), throw_for_partial_cookies: true };
    let options = CookieOptions::default();
    // As ASP.NET Core's own tests.
    let alphabet = "abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ";
    let lines = with_cookies("", |context| manager.append_response_cookie(context, "K", alphabet, &options));
    assert_eq!(lines[0], "K=chunks-4; path=/");
    assert_eq!(lines[1], "KC1=abcdefghijklmnopq; path=/");
    assert_eq!(lines[4], format!("KC4={}; path=/", &alphabet[51..]));
    // Fewer than before.
    let old = "K=chunks-6; KC1=a; KC2=b; KC3=c; KC4=d; KC5=e; KC6=f";
    let lines = with_cookies(old, |context| manager.append_response_cookie(context, "K", alphabet, &options));
    let deleted: Vec<_> = lines.iter().filter(|line| line.contains("1970")).map(|line| &line[..3]).collect();
    assert_eq!(deleted, ["KC5", "KC6"]);
    let lines = with_cookies(old, |context| manager.append_response_cookie(context, "K", "short", &options));
    assert_eq!(lines.len(), 7);
    assert_eq!(lines[6], "K=short; path=/");
    let lines = with_cookies(old, |context| manager.delete_cookie(context, "K", &options));
    assert!(lines.len() == 7 && lines.iter().all(|line| line.contains("1970")));
    // Set and deleted by one response.
    let lines = with_cookies("", |context| {
        manager.append_response_cookie(context, "K", alphabet, &options)?;
        manager.delete_cookie(context, "K", &options)
    });
    assert!(lines.len() == 5 && lines.iter().all(|line| line.contains("1970")), "{lines:?}");

    with_cookies(old, |context| {
        assert_eq!(manager.get_request_cookie(context, "K")?.as_deref(), Some("abcdef"));
        assert_eq!(manager.get_request_cookie(context, "none")?, None);
        Ok(())
    });
    with_cookies("K=chunks-3; KC1=a", |context| {
        let error = manager.get_request_cookie(context, "K").unwrap_err();
        assert!(error.message().starts_with("The chunked cookie is incomplete. Only 1 of the expected 3 chunks"));
        assert_eq!(ChunkingCookieManager::default().get_request_cookie(context, "K")?.as_deref(), Some("chunks-3"));
        // No room for a value.
        let small = ChunkingCookieManager { chunk_size: Some(10), ..manager.clone() };
        assert!(small.append_response_cookie(context, "K", alphabet, &options).is_err());
        Ok(())
    });
    // Nobody can make the server count to a large number.
    with_cookies("K=chunks-18446744073709551615; J=chunks-+1", |context| {
        assert!(manager.get_request_cookie(context, "K").is_err());
        assert_eq!(manager.get_request_cookie(context, "J")?.as_deref(), Some("chunks-+1"));
        manager.delete_cookie(context, "K", &options)
    });
}

#[derive(Default)]
struct Store {
    tickets: Mutex<HashMap<String, AuthenticationTicket>>,
    renewed: AtomicUsize,
}

impl ITicketStore for Store {
    fn store_async<'a>(&'a self, _: &'a HttpContext, ticket: AuthenticationTicket) -> AuthenticationFuture<'a, String> {
        let key = Guid::new_guid().to_string();
        self.tickets.lock().unwrap().insert(key.clone(), ticket);
        Box::pin(async { Ok(key) })
    }

    fn renew_async<'a>(
        &'a self,
        _: &'a HttpContext,
        key: &'a str,
        ticket: AuthenticationTicket,
    ) -> AuthenticationFuture<'a, ()> {
        self.renewed.fetch_add(1, Ordering::SeqCst);
        // As a careless store does it.
        self.tickets.lock().unwrap().insert(key.to_owned(), ticket);
        Box::pin(async { Ok(()) })
    }

    fn retrieve_async<'a>(
        &'a self,
        _: &'a HttpContext,
        key: &'a str,
    ) -> AuthenticationFuture<'a, Option<AuthenticationTicket>> {
        let ticket = self.tickets.lock().unwrap().get(key).cloned();
        Box::pin(async { Ok(ticket) })
    }

    fn remove_async<'a>(&'a self, _: &'a HttpContext, key: &'a str) -> AuthenticationFuture<'a, ()> {
        self.tickets.lock().unwrap().remove(key);
        Box::pin(async { Ok(()) })
    }
}

impl Store {
    fn keys(&self) -> Vec<String> {
        self.tickets.lock().unwrap().keys().cloned().collect()
    }
}

#[tokio::test]
async fn session_store() {
    let store = Arc::new(Store::default());
    let sessions = store.clone();
    let app = start(move |options| options.session_store = Some(sessions.clone()));
    let mut client = app.signed_in().await;
    let first = store.keys();
    assert_eq!(first.len(), 1);
    assert_eq!(app.who(&mut client).await, "Ada");

    // The same user keeps the session; another one gets a new one.
    app.get(&mut client, "/in/Ada").await;
    assert_eq!(store.keys(), first);
    let mut planted = client.clone();
    app.get(&mut client, "/in/Ada2").await;
    assert_eq!(app.who(&mut planted).await, "-");
    assert!(store.keys().len() == 1 && store.keys() != first);
    let mut planted = client.clone();
    app.get(&mut client, "/in/Bob").await;
    assert_eq!(app.who(&mut client).await, "Bob");
    assert_eq!(app.who(&mut planted).await, "-");
    let second = store.keys();
    assert!(second.len() == 1 && second != first);

    // A renewal changes the ticket in the store.
    app.clock.set(HOUR - 1);
    app.who(&mut client).await;
    assert_eq!(client.set_cookies().len(), 1);
    assert_eq!((store.keys(), store.renewed.load(Ordering::SeqCst)), (second, 2));
    app.clock.set(HOUR * 2 - 2);
    assert_eq!(app.who(&mut client).await, "Bob");

    app.clock.set(HOUR * 4);
    assert_eq!(app.who(&mut client).await, "-");
    assert!(store.keys().is_empty());

    app.get(&mut client, "/in/Ada").await;
    app.get(&mut client, "/out").await;
    assert!(store.keys().is_empty() && client.cookies.is_empty());
}

#[tokio::test]
async fn a_scheme_with_its_own_cookie() {
    let mut services = ServiceCollection::new();
    services.add_authentication().add_cookie_scheme("My app", |options| {
        options.cookie.path = Some("/shop".into());
        options.cookie.max_age = Some(TimeSpan::from_ticks(TimeSpan::TICKS_PER_HOUR));
        options.cookie.secure_policy = CookieSecurePolicy::Always;
    });
    let request = request(services);
    let context = &request.context;
    context.sign_in_async(user("Ada")).await.unwrap();
    let line = context.response().headers().get("Set-Cookie").unwrap();
    assert!(line.starts_with(".AspNetCore.My%20app=CfDJ8"), "{line}");
    assert!(line.ends_with("; max-age=3600; path=/shop; secure; samesite=lax; httponly"), "{line}");
}

#[tokio::test]
async fn an_expiration_of_the_cookie_is_a_mistake() {
    let mut services = ServiceCollection::new();
    services
        .add_authentication()
        .add_cookie_with(|options| options.cookie.expiration = Some(TimeSpan::from_ticks(TimeSpan::TICKS_PER_HOUR)));
    let error = request(services).context.sign_in_async(user("Ada")).await.unwrap_err();
    assert!(error.message().contains("cookie.expiration is ignored, use expire_time_span instead."), "{error}");
}

#[tokio::test]
async fn the_cookie_belongs_to_the_base_path() {
    let mut services = ServiceCollection::new();
    services.add_authentication().add_cookie();
    let request = request(services);
    let context = &request.context;
    context.request().set_path_base("/a;b c");
    context.sign_in_async(user("Ada")).await.unwrap();
    let line = context.response().headers().get("Set-Cookie").unwrap();
    assert!(line.contains("; path=/a%3Bb%20c;"), "{line}");
}

#[tokio::test]
async fn a_rejected_user_can_be_signed_out() {
    let app = start(|options| {
        options.events.on_validate_principal(|context| async move {
            context.reject_principal();
            context.http_context().sign_out_async().await
        });
    });
    let mut client = app.signed_in().await;
    app.clock.set(HOUR - 1);
    assert_eq!(app.who(&mut client).await, "-");
    assert_eq!(client.set_cookies().len(), 1);
    assert!(client.cookies.is_empty());
}

#[tokio::test]
async fn a_renewal_does_not_undo_a_sign_out() {
    let store = Arc::new(Store::default());
    let sessions = store.clone();
    let app = start(move |options| {
        options.session_store = Some(sessions.clone());
        let sessions = sessions.clone();
        // While this request runs, another one signs the user out.
        options.events.on_validate_principal(move |_| {
            sessions.tickets.lock().unwrap().clear();
            async { Ok(()) }
        });
    });
    let mut client = app.signed_in().await;
    app.clock.set(HOUR - 1);
    assert_eq!(app.who(&mut client).await, "Ada");
    assert!(client.set_cookies().is_empty() && store.keys().is_empty());
}

#[tokio::test]
async fn sign_ins_that_never_expire_can_be_renewed() {
    let app = start(|options| {
        options.events.on_signing_in(|context| async move {
            let mut properties = context.properties();
            properties.expires_utc = Some(DateTimeOffset::MAX_VALUE);
            context.set_properties(properties);
            Ok(())
        });
        options.events.on_validate_principal(|context| async move {
            context.set_should_renew(true);
            Ok(())
        });
    });
    let mut client = app.signed_in().await;
    app.clock.set(HOUR);
    for _ in 0..2 {
        assert_eq!(app.who(&mut client).await, "Ada");
        assert_eq!(client.set_cookies().len(), 1);
    }
}
