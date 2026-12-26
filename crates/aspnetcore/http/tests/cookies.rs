//! Cookies on a context. The expected headers are those of ASP.NET Core 10.

use rustnet_aspnetcore_http::*;
use rustnet_extensions_dependency_injection::*;
use rustnet_system::{DateTimeOffset, ExceptionKind, Result, TimeSpan};
use std::sync::Arc;

fn context(cookies: &[&str]) -> HttpContext {
    let services = ServiceCollection::new().build_service_provider().unwrap();
    let mut request = http::Request::builder();
    for cookie in cookies {
        request = request.header("Cookie", *cookie);
    }
    let scopes = services.get_required_service::<dyn IServiceScopeFactory>().unwrap();
    HttpContext::new(request.body(RequestBody::empty()).unwrap(), Arc::default(), 1, scopes)
}

fn set(change: impl FnOnce(ResponseCookies) -> Result<()>) -> Vec<String> {
    let context = context(&[]);
    change(context.response().cookies()).unwrap();
    context.response().headers().get_values("Set-Cookie")
}

fn options(change: impl FnOnce(&mut CookieOptions)) -> CookieOptions {
    let mut options = CookieOptions::new();
    change(&mut options);
    options
}

fn everything() -> CookieOptions {
    CookieOptions {
        domain: Some("example.com".into()),
        path: Some("/x".into()),
        expires: Some(DateTimeOffset::parse("2030-01-02T03:04:05+02:00").unwrap()),
        max_age: Some(TimeSpan::from_seconds(90.7).unwrap()),
        secure: true,
        http_only: true,
        is_essential: true,
        same_site: SameSiteMode::Lax,
        extensions: vec!["Partitioned".into(), "x=y".into()],
    }
}

#[test]
fn the_request_has_cookies() {
    let context = context(&["a=1; b=x%20y", "c=3"]);
    let cookies = context.request().cookies();
    assert_eq!(cookies.iter().collect::<Vec<_>>(), [("a", "1"), ("b", "x y"), ("c", "3")]);
    assert_eq!(cookies.keys().collect::<Vec<_>>(), ["a", "b", "c"]);
    assert!(cookies.contains_key("B") && !cookies.contains_key("d"));
    assert_eq!(format!("{cookies:?}"), r#"{"a", "b", "c"}"#, "values are secret");
}

#[test]
fn append_writes_every_attribute() {
    assert_eq!(set(|c| c.append("a", "b")), ["a=b; path=/"]);
    assert_eq!(set(|c| c.append("a", "")), ["a=; path=/"]);
    assert_eq!(
        set(|c| c.append("a", "b c;é=\"%~!*'()-_.+/")),
        ["a=b%20c%3B%C3%A9%3D%22%25~%21%2A%27%28%29-_.%2B%2F; path=/"]
    );
    assert_eq!(
        set(|c| c.append_with("a", "b", &everything())),
        ["a=b; expires=Wed, 02 Jan 2030 01:04:05 GMT; max-age=90; domain=example.com; path=/x; secure; samesite=lax; \
          httponly; Partitioned; x=y"]
    );
    for (same_site, text) in [
        (SameSiteMode::None, "; samesite=none"),
        (SameSiteMode::Strict, "; samesite=strict"),
        (SameSiteMode::Unspecified, ""),
    ] {
        assert_eq!(
            set(|c| c.append_with("a", "b", &options(|o| o.same_site = same_site))),
            [format!("a=b; path=/{text}")]
        );
    }
    assert_eq!(set(|c| c.append_with("a", "b", &options(|o| o.path = None))), ["a=b"]);
    assert_eq!(
        set(|c| c.append_with("a", "b", &options(|o| o.max_age = Some(TimeSpan::from_seconds(-5.5).unwrap())))),
        ["a=b; max-age=-5; path=/"]
    );
    assert_eq!(set(|c| c.append("a", "1").and_then(|()| c.append("a", "2"))), ["a=1; path=/", "a=2; path=/"]);
}

#[test]
fn what_a_cookie_cannot_hold_is_refused() {
    let context = context(&[]);
    let cookies = context.response().cookies();
    for name in ["", "a b", "é", "a=b", "a;b", "a\r\n"] {
        assert_eq!(cookies.append(name, "x").unwrap_err().kind(), &ExceptionKind::ArgumentException, "{name:?}");
        assert!(cookies.delete(name).is_err());
    }
    for options in [
        options(|o| o.path = Some("/; domain=evil.com".into())),
        options(|o| o.domain = Some("a.com; path=/b".into())),
        options(|o| o.path = Some("/\r\nX: y".into())),
        options(|o| o.extensions = vec!["a\nb".into()]),
    ] {
        let error = cookies.append_with("a", "secret", &options).unwrap_err();
        assert_eq!(error.kind(), &ExceptionKind::ArgumentException);
        assert!(!error.message().contains("secret"), "{error}");
    }
    assert!(!context.response().headers().contains_key("Set-Cookie"));
}

#[test]
fn delete_expires_the_cookie_and_forgets_earlier_ones() {
    let gone = "a=; expires=Thu, 01 Jan 1970 00:00:00 GMT";
    assert_eq!(set(|c| c.delete("a")), [format!("{gone}; path=/")]);
    assert_eq!(
        set(|c| {
            for name in ["a", "ab", "A"] {
                c.append(name, "1")?;
            }
            c.delete("a")
        }),
        ["ab=1; path=/", &format!("{gone}; path=/")]
    );
    let place = |domain: Option<&str>, path: &str| CookieOptions {
        domain: domain.map(Into::into),
        path: Some(path.into()),
        ..Default::default()
    };
    let four = |c: &ResponseCookies| -> Result<()> {
        c.append("a", "1")?;
        c.append_with("a", "1", &place(None, "/x"))?;
        c.append_with("a", "1", &place(Some("example.com"), "/x"))?;
        c.append_with("a", "1", &place(Some("example.com"), "/"))
    };
    assert_eq!(
        set(|c| four(&c).and_then(|()| c.delete_with("a", &everything()))),
        [
            "a=1; path=/",
            "a=1; path=/x",
            "a=1; domain=example.com; path=/",
            &format!("{gone}; domain=example.com; path=/x; secure; samesite=lax; httponly; Partitioned; x=y")
        ]
    );
    assert_eq!(
        set(|c| four(&c).and_then(|()| c.delete_with("a", &place(None, "/x")))),
        ["a=1; path=/", "a=1; domain=example.com; path=/", &format!("{gone}; path=/x")]
    );
}

#[tokio::test]
async fn a_started_response_takes_no_cookies() {
    let context = context(&[]);
    context.response().start_async().await.unwrap();
    assert_eq!(
        context.response().cookies().append("a", "b").unwrap_err().kind(),
        &ExceptionKind::InvalidOperationException
    );
    assert!(context.response().cookies().delete("a").is_err());
}

#[test]
fn cookie_builder() {
    let context = context(&[]);
    let now = DateTimeOffset::parse("2030-01-02T03:04:05Z").unwrap();
    let defaults = CookieBuilder::new().build_from(&context, now).unwrap();
    assert_eq!(defaults, CookieOptions::default());
    let builder = CookieBuilder {
        name: Some("a".into()),
        path: Some("/x".into()),
        domain: Some("example.com".into()),
        http_only: true,
        same_site: SameSiteMode::Strict,
        secure_policy: CookieSecurePolicy::Always,
        expiration: Some(TimeSpan::from_days(1.0).unwrap()),
        max_age: Some(TimeSpan::from_seconds(5.0).unwrap()),
        is_essential: true,
        extensions: vec!["Partitioned".into()],
    };
    let options = builder.build_from(&context, now).unwrap();
    assert!(options.is_essential);
    let header = options.create_cookie_header("a", "x y;").unwrap();
    let expected = "a=x%20y%3B; expires=Thu, 03 Jan 2030 03:04:05 GMT; max-age=5; domain=example.com; path=/x; \
                    secure; samesite=strict; httponly; Partitioned";
    assert_eq!(header, expected);
}

#[test]
fn cookie_secure_policy() {
    let context = context(&[]);
    let secure = |policy| CookieBuilder { secure_policy: policy, ..Default::default() }.build(&context).unwrap().secure;
    assert!(!secure(CookieSecurePolicy::SameAsRequest) && secure(CookieSecurePolicy::Always));
    context.request().set_scheme("https");
    assert!(secure(CookieSecurePolicy::SameAsRequest) && !secure(CookieSecurePolicy::None));
}
