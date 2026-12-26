//! The cookie policy middleware, without a server.

use rustnet_aspnetcore_cookie_policy::*;
use rustnet_aspnetcore_http::*;
use rustnet_extensions_dependency_injection::*;
use rustnet_extensions_logging_abstractions::NullLoggerFactory;
use rustnet_system::Result;
use std::sync::Arc;

/// The `Set-Cookie` headers of a response to a request with `cookie`.
async fn send<F, Fut>(configure: impl FnOnce(&ApplicationBuilder), cookie: &str, run: F) -> Vec<String>
where
    F: Fn(HttpContext) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<()>> + Send + 'static,
{
    let services = ServiceCollection::new().build_service_provider().unwrap();
    let builder = ApplicationBuilder::new();
    configure(&builder);
    builder.run_terminal(run);
    let pipeline = builder.build(&services).unwrap();
    let scopes = services.get_required_service::<dyn IServiceScopeFactory>().unwrap();
    let app = HostingApplication::new(pipeline, scopes, &NullLoggerFactory);
    let request = http::Request::builder().uri("/").header("Cookie", cookie).body(RequestBody::empty()).unwrap();
    let response = app.process_request(request, Arc::default(), 1).await.unwrap();
    assert_eq!(response.status(), 200);
    response.headers().get_all("set-cookie").iter().map(|line| line.to_str().unwrap().to_owned()).collect()
}

fn options(change: impl FnOnce(&mut CookiePolicyOptions)) -> CookiePolicyOptions {
    let mut options = CookiePolicyOptions::default();
    change(&mut options);
    options
}

async fn set_two(context: HttpContext) -> Result<()> {
    let cookies = context.response().cookies();
    cookies.append("plain", "1")?;
    let own = CookieOptions { is_essential: true, same_site: SameSiteMode::Strict, ..Default::default() };
    cookies.append_with("own", "2", &own)
}

#[tokio::test]
async fn cookies_get_the_attributes_they_lack() {
    let unchanged = send(|app| _ = app.use_cookie_policy(), "", set_two).await;
    assert_eq!(unchanged, ["plain=1; path=/", "own=2; path=/; samesite=strict"]);
    let policy = CookiePolicyOptions {
        secure: CookieSecurePolicy::Always,
        http_only: HttpOnlyPolicy::Always,
        minimum_same_site_policy: SameSiteMode::Lax,
        ..Default::default()
    };
    let changed = send(|app| _ = app.use_cookie_policy_with(policy), "", set_two).await;
    let expected =
        ["plain=1; path=/; secure; samesite=lax; httponly", "own=2; path=/; secure; samesite=strict; httponly"];
    assert_eq!(changed, expected);
    // The request came over HTTP.
    let policy = options(|options| options.secure = CookieSecurePolicy::SameAsRequest);
    assert_eq!(send(|app| _ = app.use_cookie_policy_with(policy), "", set_two).await, unchanged);
}

#[tokio::test]
async fn only_essential_cookies_before_consent() {
    let policy = || options(|options| _ = options.check_consent_needed(|_| true));
    let add = |app: &ApplicationBuilder| _ = app.use_cookie_policy_with(policy());
    assert_eq!(send(add, "", set_two).await, ["own=2; path=/; samesite=strict"]);
    assert_eq!(send(add, ".AspNet.Consent=no", set_two).await.len(), 1);
    assert_eq!(send(add, ".AspNet.Consent=yes", set_two).await.len(), 2);
}

#[tokio::test]
async fn consent_is_granted_and_withdrawn() {
    let policy = || options(|options| _ = options.check_consent_needed(|_| true));
    let add = |app: &ApplicationBuilder| _ = app.use_cookie_policy_with(policy());
    let cookies = send(add, "", |context| async move {
        let consent = context.tracking_consent().unwrap();
        assert!(consent.is_consent_needed() && !consent.has_consent() && !consent.can_track());
        let text = consent.create_consent_cookie()?;
        assert!(text.starts_with(".AspNet.Consent=yes; expires="), "{text}");
        assert!(!consent.has_consent());
        consent.grant_consent()?;
        consent.grant_consent()?;
        assert!(consent.can_track());
        context.response().cookies().append("after", "1")
    })
    .await;
    assert_eq!(cookies.len(), 2, "{cookies:?}");
    assert!(cookies[0].starts_with(".AspNet.Consent=yes; expires=") && cookies[0].ends_with("GMT; path=/"));
    assert_eq!(cookies[1], "after=1; path=/");

    let cookies = send(add, ".AspNet.Consent=yes", |context| async move {
        let consent = context.tracking_consent().unwrap();
        consent.withdraw_consent()?;
        assert!(!consent.has_consent());
        context.response().cookies().append("after", "1")
    })
    .await;
    assert_eq!(cookies, [".AspNet.Consent=; expires=Thu, 01 Jan 1970 00:00:00 GMT; path=/"]);
}

#[tokio::test]
async fn callbacks_change_and_suppress_cookies() {
    let policy = options(|options| {
        options.on_append_cookie(|cookie| {
            assert!(!cookie.is_consent_needed() && !cookie.has_consent() && cookie.issue_cookie);
            assert_eq!(cookie.context().request().path().value(), "/");
            cookie.issue_cookie = *cookie.cookie_name != "own";
            cookie.cookie_name.push_str("-x");
            *cookie.cookie_value = "new".into();
            cookie.cookie_options.http_only = true;
        });
        options.on_delete_cookie(|cookie| cookie.issue_cookie = *cookie.cookie_name == "a");
    });
    let cookies = send(
        |app| _ = app.use_cookie_policy_with(policy),
        "",
        |context| async move {
            set_two(context.clone()).await?;
            context.response().cookies().delete("a")?;
            context.response().cookies().delete("b")
        },
    )
    .await;
    assert_eq!(cookies, ["plain-x=new; path=/; httponly", "a=; expires=Thu, 01 Jan 1970 00:00:00 GMT; path=/"]);
}

#[tokio::test]
async fn two_policies_both_apply() {
    let configure = |app: &ApplicationBuilder| {
        app.use_cookie_policy_with(options(|options| options.http_only = HttpOnlyPolicy::Always));
        app.use_cookie_policy_with(options(|options| options.secure = CookieSecurePolicy::Always));
    };
    let cookies = send(configure, "", |context| async move { context.response().cookies().append("a", "1") }).await;
    assert_eq!(cookies, ["a=1; path=/; secure; httponly"]);
}

#[tokio::test]
async fn without_the_middleware() {
    let run = |context: HttpContext| async move {
        assert!(context.tracking_consent().is_none());
        Ok(())
    };
    assert!(send(|_| {}, "", run).await.is_empty());
}

#[test]
fn the_options_come_from_the_services() {
    let mut services = ServiceCollection::new();
    services.add_cookie_policy(|options| options.consent_cookie_value = String::new());
    let services = services.build_service_provider().unwrap();
    let builder = ApplicationBuilder::new();
    builder.use_cookie_policy();
    let error = builder.build(&services).unwrap_err();
    assert!(error.message().contains("consent_cookie_value must not be empty"), "{error}");
}
