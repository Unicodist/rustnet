use rustnet_system::{DateTime, ExceptionKind};
use rustnet_uri::Uri;

use super::*;

fn uri(s: &str) -> Uri {
    Uri::new(s).unwrap()
}

/// The `Cookie` header for `to` after `from` set `header`.
fn exchange(from: &str, header: &str, to: &str) -> String {
    let container = CookieContainer::new();
    container.set_cookies(&uri(from), header).unwrap();
    container.get_cookie_header(&uri(to)).unwrap()
}

fn rejected(from: &str, header: &str) {
    let container = CookieContainer::new();
    let ex = container.set_cookies(&uri(from), header).unwrap_err();
    assert_eq!(ex.kind(), &ExceptionKind::CookieException, "{header}");
    assert!(ex.is(&ExceptionKind::FormatException));
    assert!(ex.inner_exception().is_some(), "{header}");
    assert_eq!(container.count(), 0, "{header}");
}

#[test]
fn names_are_checked() {
    for name in ["", "$a", " a", "a ", "a=b", "a;b", "a,b", "a\tb", "a\r\nb", "a\0"] {
        assert_eq!(Cookie::new(name, "v").unwrap_err().kind(), &ExceptionKind::CookieException, "{name:?}");
    }
    assert_eq!(Cookie::new("a b", "").unwrap().to_string(), "a b=");
    assert_eq!(Cookie::new("$a", "").unwrap_err().message(), "The 'Name'='$a' part of the cookie is invalid.");
}

#[test]
fn values_are_checked_when_added() {
    let site = uri("http://example.com/");
    let container = CookieContainer::new();
    for value in ["a;b", "\"a\"; b=\"c\"", "\"a;b\\\"", "a\r\nSet-Cookie: x=y", "\0", "\u{1}", "a\u{7f}"] {
        let ex = container.add_with_uri(&site, Cookie::new("n", value).unwrap()).unwrap_err();
        assert!(!ex.message().contains(value), "{ex:?}");
        assert_eq!(ex.kind(), &ExceptionKind::CookieException);
    }
    container.add_with_uri(&site, Cookie::new("n", "\"a;b,c\"").unwrap()).unwrap();
    assert_eq!(container.get_cookie_header(&site).unwrap(), "n=\"a;b,c\"");
}

#[test]
fn default_path_is_the_directory_of_the_request() {
    let from = "http://example.com/a/b/page";
    assert_eq!(exchange(from, "x=1", "http://example.com/a/b/other"), "x=1");
    assert_eq!(exchange(from, "x=1", "http://example.com/a/b"), "x=1");
    assert_eq!(exchange(from, "x=1", "http://example.com/a/bc"), "");
    assert_eq!(exchange(from, "x=1", "http://example.com/a/"), "");
    assert_eq!(exchange("http://example.com/page", "x=1", "http://example.com/any"), "x=1");
}

#[test]
fn explicit_path() {
    let from = "http://example.com/a/b";
    assert_eq!(exchange(from, "x=1; Path=/", "http://example.com/z"), "x=1");
    assert_eq!(exchange(from, "x=1; Path=/foo", "http://example.com/foo/bar"), "x=1");
    assert_eq!(exchange(from, "x=1; Path=/foo/", "http://example.com/foo/bar"), "x=1");
    assert_eq!(exchange(from, "x=1; Path=/foo", "http://example.com/foobar"), "");
    assert_eq!(exchange(from, "x=1; Path=\"/foo\"", "http://example.com/foo"), "x=1");
    // An empty Path matches everything.
    assert_eq!(exchange(from, "x=1; Path=", "http://example.com/z"), "x=1");
}

#[test]
fn longer_paths_come_first() {
    let site = uri("http://example.com/a/b/c");
    let container = CookieContainer::new();
    for header in ["r=1; Path=/", "ab=1; Path=/a/b", "a=1; Path=/a", "a=2; Path=/a/b/c", "z=9; Path=/z"] {
        container.set_cookies(&site, header).unwrap();
    }
    assert_eq!(container.get_cookie_header(&site).unwrap(), "a=2; ab=1; a=1; r=1");
    assert_eq!(container.get_cookies(&site).unwrap().count(), 4);
    assert_eq!(container.get_all_cookies().count(), 5);
}

#[test]
fn domains() {
    let from = "http://www.example.com/";
    // Without Domain only the same host gets it.
    assert_eq!(exchange(from, "x=1", "http://www.example.com/"), "x=1");
    assert_eq!(exchange(from, "x=1", "http://WWW.Example.COM/"), "x=1");
    assert_eq!(exchange(from, "x=1", "http://a.www.example.com/"), "");
    assert_eq!(exchange(from, "x=1", "http://example.com/"), "");
    for header in ["x=1; Domain=example.com", "x=1; Domain=.Example.com", "x=1; Domain=\"example.com\""] {
        assert_eq!(exchange(from, header, "http://example.com/"), "x=1");
        assert_eq!(exchange(from, header, "http://a.b.example.com/"), "x=1");
        assert_eq!(exchange(from, header, "http://badexample.com/"), "");
    }
    for domain in ["other.com", "ample.com", "com", ".com", "a.www.example.com", "", "ex ample.com"] {
        rejected(from, &format!("x=1; Domain={domain}"));
    }
}

#[test]
fn single_label_hosts_and_addresses_match_exactly() {
    assert_eq!(exchange("http://localhost:5000/", "x=1; Domain=localhost", "http://localhost/"), "x=1");
    assert_eq!(exchange("http://127.0.0.1/", "x=1", "http://127.0.0.1:81/"), "x=1");
    assert_eq!(exchange("http://127.0.0.1/", "x=1; Domain=127.0.0.1", "http://127.0.0.1/"), "x=1");
    assert_eq!(exchange("http://[::1]/", "x=1", "http://[::1]/"), "x=1");
    rejected("http://127.0.0.1/", "x=1; Domain=0.0.1");
    rejected("http://a.localhost/", "x=1; Domain=localhost");
}

#[test]
fn secure_cookies_need_https() {
    let header = "x=1; Secure; HttpOnly";
    assert_eq!(exchange("https://example.com/", header, "https://example.com/"), "x=1");
    assert_eq!(exchange("HTTPS://example.com/", header, "HTTPS://EXAMPLE.com/"), "x=1");
    assert_eq!(exchange("https://example.com/", header, "http://example.com/"), "");
    let container = CookieContainer::new();
    container.set_cookies(&uri("https://example.com/"), header).unwrap();
    let cookies = container.get_cookies(&uri("https://example.com/")).unwrap();
    assert!(cookies[0].secure() && cookies[0].http_only());
}

#[test]
fn several_cookies_in_one_header() {
    let site = "http://example.com/";
    let header = "a=1; Expires=Sun, 09 Nov 2098 23:12:40 GMT; Path=/, b=2; Max-Age=60,, c=k=v&x";
    assert_eq!(exchange(site, header, site), "a=1; b=2; c=k=v&x");
    // The last of two wins; names ignore case.
    assert_eq!(exchange(site, "a=1, A=2", site), "A=2");
    assert_eq!(exchange(site, "flag", site), "flag=");
    assert_eq!(exchange(site, " a = 1 ;", site), "a=1");
    assert_eq!(exchange(site, "a=\"1; 2, \\\"3\\\"\" junk; Path=/", site), "a=\"1; 2, \\\"3\\\"\"");
}

#[test]
fn bad_headers_are_rejected_whole() {
    let site = "http://example.com/";
    for header in [
        "=1",
        "; a=1",
        "a=1, $b=2",
        "a=1; Expires=never",
        "a=1; Max-Age=soon",
        "a=1; Port=80",
        "a=1; Port=\"81\"",
        "a=1; Version=x",
        "a=1; Version=-1",
    ] {
        rejected(site, header);
    }
    // Attributes that are unknown, or flags given a value, are ignored.
    assert_eq!(exchange(site, "a=1; SameSite=Lax; Priority; Secure=yes", site), "a=1");
}

#[test]
fn odd_text_does_not_panic() {
    let site = uri("http://example.com/");
    let pieces = ["\"", "\\", "é", ",", ";", "=", " ", "a", "Expires", "\u{a0}", "$", "Path"];
    let container = CookieContainer::new();
    for i in 0..pieces.len().pow(4) {
        let mut n = i;
        let mut text = String::new();
        for _ in 0..4 {
            text.push_str(pieces[n % pieces.len()]);
            n /= pieces.len();
        }
        let _ = container.set_cookies(&site, &text);
    }
    assert!(container.count() <= container.per_domain_capacity());
}

#[test]
fn expiry() {
    let site = uri("http://example.com/");
    let container = CookieContainer::new();
    container.set_cookies(&site, "a=1; Max-Age=3600, b=2").unwrap();
    let a = container.get_cookies(&site).unwrap()[0].clone();
    let left = (a.expires().unwrap() - DateTime::utc_now()).total_seconds();
    assert!((3500.0..=3600.0).contains(&left), "{left}");
    // Of Expires and Max-Age the first counts, as in .NET.
    container.set_cookies(&site, "c=3; Max-Age=60; Expires=Thu, 01 Jan 1970 00:00:00 GMT").unwrap();
    assert_eq!(container.count(), 3);
    // An expired cookie deletes the stored one.
    container.set_cookies(&site, "a=; Expires=Thu, 01 Jan 1970 00:00:00 GMT").unwrap();
    container.set_cookies(&site, "b=; Max-Age=0").unwrap();
    assert_eq!(container.get_cookie_header(&site).unwrap(), "c=3");
    // One that expires while stored is dropped when a request meets it.
    let mut soon = Cookie::new("d", "4").unwrap();
    soon.set_expires(DateTime::utc_now().add_milliseconds(30.0).unwrap());
    assert!(!soon.expired());
    container.add_with_uri(&site, soon).unwrap();
    assert_eq!(container.count(), 2);
    std::thread::sleep(std::time::Duration::from_millis(60));
    assert_eq!(container.get_cookie_header(&site).unwrap(), "c=3");
    assert_eq!(container.count(), 1);
}

#[test]
fn version_1_cookies_send_their_attributes() {
    let site = "http://www.example.com:8080/a/b";
    assert_eq!(
        exchange(site, "x=1; Version=1; Path=/a; Domain=.example.com", site),
        "$Version=1; x=1; $Path=/a; $Domain=.example.com"
    );
    assert_eq!(exchange(site, "x=1; Version=\"1\"", site), "$Version=\"1\"; x=1");
    assert_eq!(exchange(site, "x=1; Port=\"80,8080\"", site), "$Version=1; x=1; $Port=\"80,8080\"");
    assert_eq!(exchange(site, "x=1; Port=\"80,8080\"", "http://www.example.com:81/a/b"), "");
}

#[test]
fn add_needs_a_domain() {
    let container = CookieContainer::new();
    let ex = container.add(Cookie::new("a", "1").unwrap()).unwrap_err();
    assert_eq!(ex.kind(), &ExceptionKind::ArgumentException);
    container.add(Cookie::with_domain("a", "1", "/x", ".example.com").unwrap()).unwrap();
    assert_eq!(container.get_cookie_header(&uri("http://sub.example.com/x/y")).unwrap(), "a=1");
    assert_eq!(container.get_cookie_header(&uri("http://example.com/x")).unwrap(), "a=1");
    let ex = container.add(Cookie::with_domain("a", "1", "/", "exa mple.com").unwrap()).unwrap_err();
    assert_eq!(ex.kind(), &ExceptionKind::CookieException);
}

#[test]
fn cookies_go_from_one_container_to_another() {
    let site = uri("http://example.com:8080/a/b/c");
    let first = CookieContainer::new();
    first.set_cookies(&site, "host=1, domain=2; Domain=example.com; Path=/, port=3; Port=\"8080\"").unwrap();
    let second = CookieContainer::new();
    second.add_collection(first.get_all_cookies()).unwrap();
    assert_eq!(second.get_cookie_header(&site).unwrap(), first.get_cookie_header(&site).unwrap());
    assert_eq!(second.get_cookie_header(&uri("http://sub.example.com/a/b/c")).unwrap(), "domain=2");
    for cookie in first.get_all_cookies() {
        assert!(first.remove(&cookie));
        assert!(!first.remove(&cookie));
    }
    assert_eq!(first.count(), 0);
    // .NET's way: expire a copy and add it.
    for mut cookie in second.get_all_cookies() {
        cookie.set_expired(true);
        second.add(cookie).unwrap();
    }
    assert_eq!(second.count(), 0);
}

#[test]
fn relative_uris_fail() {
    let container = CookieContainer::new();
    let relative = Uri::with_kind("a/b", rustnet_uri::UriKind::Relative).unwrap();
    assert_eq!(container.get_cookies(&relative).unwrap_err().kind(), &ExceptionKind::InvalidOperationException);
    assert!(container.set_cookies(&relative, "a=1").is_err());
}

#[test]
fn limits() {
    assert!(CookieContainer::with_capacity(0).is_err());
    assert!(CookieContainer::with_limits(10, 11, 1).is_err());
    assert!(CookieContainer::with_limits(10, 0, 1).is_err());
    assert!(CookieContainer::with_limits(10, 10, 0).is_err());
    let container = CookieContainer::with_limits(10, usize::MAX, 5).unwrap();
    let site = uri("http://example.com/");
    let ex = container.set_cookies(&site, "a=123456").unwrap_err();
    assert!(ex.message().contains("'6'") && !ex.message().contains("123456"), "{ex:?}");
    container.set_cookies(&site, "a=12345").unwrap();

    let container = CookieContainer::new();
    assert_eq!((container.capacity(), container.per_domain_capacity(), container.max_cookie_size()), (300, 20, 4096));
    assert!(container.set_capacity(19).is_err());
    assert!(container.set_per_domain_capacity(301).is_err());
    assert!(container.set_per_domain_capacity(0).is_err());
    assert!(container.set_max_cookie_size(0).is_err());
}

#[test]
fn a_full_domain_drops_its_least_recently_used() {
    let container = CookieContainer::with_limits(100, 3, 100).unwrap();
    let site = uri("http://example.com/");
    container.set_cookies(&uri("http://other.com/"), "keep=1").unwrap();
    for i in 0..3 {
        container.set_cookies(&site, &format!("c{i}={i}; Path=/p{i}")).unwrap();
    }
    // Refreshing a cookie at the limit costs no other one.
    container.set_cookies(&site, "c1=x; Path=/p1").unwrap();
    assert_eq!(container.count(), 4);
    container.get_cookies(&uri("http://example.com/p0")).unwrap();
    container.set_cookies(&site, "c3=3; Path=/p3").unwrap();
    let left: Vec<_> = container.get_all_cookies().iter().map(ToString::to_string).collect();
    assert_eq!(left, ["c0=0", "c2=2", "c3=3", "keep=1"]);
}

#[test]
fn a_full_container_makes_room() {
    let container = CookieContainer::with_limits(5, 5, 100).unwrap();
    for i in 0..20 {
        container.set_cookies(&uri(&format!("http://h{i}.com/")), &format!("c={i}")).unwrap();
        assert!(container.count() <= 5);
    }
    let left: Vec<_> = container.get_all_cookies().iter().map(|c| c.value().to_owned()).collect();
    assert_eq!(left, ["15", "16", "17", "18", "19"]);
    assert!(container.set_capacity(4).is_err());
    container.set_per_domain_capacity(1).unwrap();
    assert_eq!(container.count(), 5);
    container.set_capacity(4).unwrap();
    assert_eq!(container.count(), 4);
    // Full in both ways: only one cookie makes room.
    container.set_cookies(&uri("http://new.com/"), "c=new").unwrap();
    let left: Vec<_> = container.get_all_cookies().iter().map(|c| c.value().to_owned()).collect();
    assert_eq!(left, ["17", "18", "19", "new"]);
}

#[test]
fn collection_behaves_like_a_list() {
    let mut cookies: CookieCollection =
        [Cookie::new("a", "1").unwrap(), Cookie::new("b", "2").unwrap()].into_iter().collect();
    cookies.add(Cookie::new("A", "3").unwrap());
    assert_eq!(cookies.iter().map(ToString::to_string).collect::<Vec<_>>(), ["A=3", "b=2"]);
    assert_eq!(cookies.get_by_name("B").unwrap().value(), "2");
    assert!(cookies.contains(&Cookie::new("a", "other").unwrap()));
    assert!(cookies.remove(&Cookie::new("a", "").unwrap()));
    assert!(!cookies.remove(&Cookie::new("a", "").unwrap()));
    assert!(cookies.get(1).is_none());
    cookies.clear();
    assert!(cookies.is_empty());
}

#[test]
fn equality_and_debug() {
    let a = Cookie::with_domain("n", "secret", "/", ".Example.com").unwrap();
    assert_eq!(a, Cookie::with_domain("N", "secret", "/", "example.com").unwrap());
    assert_ne!(a, Cookie::with_domain("n", "Secret", "/", "example.com").unwrap());
    let hash = |c: &Cookie| {
        std::hash::BuildHasher::hash_one(&std::hash::BuildHasherDefault::<std::hash::DefaultHasher>::default(), c)
    };
    assert_eq!(hash(&a), hash(&Cookie::with_domain("N", "secret", "/", "example.com").unwrap()));
    assert!(!format!("{a:?}").contains("secret"));
}

#[test]
fn lowering_the_domain_capacity_trims_each_domain() {
    let container = CookieContainer::new();
    for host in ["a.com", "b.com"] {
        for i in 0..5 {
            container.set_cookies(&uri(&format!("http://{host}/")), &format!("c{i}={i}")).unwrap();
        }
    }
    container.set_per_domain_capacity(3).unwrap();
    let left: Vec<_> = container.get_all_cookies().iter().map(|c| c.value().to_owned()).collect();
    assert_eq!(left, ["2", "3", "4", "2", "3", "4"]);
}

#[test]
fn a_received_line_is_one_cookie() {
    let container = CookieContainer::new();
    let site = uri("https://example.com/");
    container
        .set_received_cookie(&site, "prefs=a,b; Path=/; Expires=Sun, 09 Nov 2098 23:12:40 GMT; Secure; HttpOnly")
        .unwrap();
    assert_eq!(container.get_cookie_header(&site).unwrap(), "prefs=a,b");
    assert_eq!(container.get_cookie_header(&uri("http://example.com/")).unwrap(), "");
    let cookie = container.get_all_cookies()[0].clone();
    assert_eq!(cookie.expires().unwrap().year(), 2098);
    assert!(cookie.http_only());
    // It can go to another container too.
    let other = CookieContainer::new();
    other.add(cookie).unwrap();
    assert_eq!(other.get_cookie_header(&site).unwrap(), "prefs=a,b");
}

#[test]
fn fully_qualified_hosts_are_not_wider() {
    rejected("http://evil.com./", "a=1; Domain=com.");
    let site = "http://www.example.com./";
    assert_eq!(exchange(site, "a=1; Domain=example.com.", "http://example.com./"), "a=1");
    assert_eq!(exchange(site, "a=1", site), "a=1");
    let container = CookieContainer::new();
    container.set_cookies(&uri("http://com./"), "a=1; Domain=com.").unwrap();
    assert_eq!(container.get_cookie_header(&uri("http://bank.com./")).unwrap(), "");
}

#[test]
fn international_hosts() {
    for domain in ["xn--bcher-kva.de", "bücher.de", ".BÜCHER.de"] {
        let header = format!("a=1; Domain={domain}");
        assert_eq!(exchange("http://www.bücher.de/", &header, "http://bücher.de/"), "a=1", "{domain}");
        assert_eq!(exchange("http://www.bücher.de/", &header, "http://xn--bcher-kva.de/"), "a=1", "{domain}");
    }
    assert_eq!(exchange("http://bücher.de/", "a=1", "http://xn--bcher-kva.de/"), "a=1");
    assert_eq!(exchange("http://bücher.de/", "a=1", "http://www.bücher.de/"), "");
    let container = CookieContainer::new();
    for domain in ["bücher.de", "xn--bcher-kva.de"] {
        container.add(Cookie::with_domain("a", "1", "/", "bücher.de").unwrap()).unwrap();
        assert_eq!(container.get_cookie_header(&uri("http://bücher.de/")).unwrap(), "a=1");
        assert!(container.remove(&Cookie::with_domain("a", "", "/", domain).unwrap()));
        assert_eq!(container.count(), 0);
    }
}

#[test]
fn long_max_ages_are_capped() {
    let site = "http://example.com/";
    for seconds in ["9999999999", "31536000000", "99999999999999999999999999"] {
        assert_eq!(exchange(site, &format!("a=1; Max-Age={seconds}"), site), "a=1", "{seconds}");
    }
    assert_eq!(exchange(site, "a=1; Max-Age=-99999999999999999999", site), "");
}

#[test]
fn a_cookie_over_the_size_limit_adds_nothing() {
    let container = CookieContainer::with_limits(10, 5, 5).unwrap();
    assert!(container.set_cookies(&uri("http://example.com/"), "a=1, b=1234567").is_err());
    assert_eq!(container.count(), 0);
}

#[test]
fn quoted_paths_can_be_copied() {
    let site = uri("http://example.com/foo/bar");
    let first = CookieContainer::new();
    first.set_cookies(&site, "a=1; Path=\"/foo\"").unwrap();
    let second = CookieContainer::new();
    second.add_collection(first.get_all_cookies()).unwrap();
    assert_eq!(second.get_cookie_header(&site).unwrap(), "a=1");
}
