//! Expected values are what .NET 11's `System.Uri` returns for the same
//! input.

use std::collections::hash_map::DefaultHasher;

use super::*;

fn u(s: &str) -> Uri {
    Uri::new(s).unwrap_or_else(|e| panic!("{s}: {}", e.message()))
}

fn hash_of(uri: &Uri) -> u64 {
    let mut h = DefaultHasher::new();
    uri.hash(&mut h);
    h.finish()
}

fn err(r: Result<Uri>) -> (String, String) {
    let e = r.expect_err("expected an error");
    (e.kind().name().to_owned(), e.message())
}

#[test]
fn http_components() {
    let x = u("HTTP://User@Example.COM:80/a/./b/../c?q=1#top");
    assert_eq!(x.absolute_uri().unwrap(), "http://User@example.com/a/c?q=1#top");
    assert_eq!(x.to_string(), "http://User@example.com/a/c?q=1#top");
    assert_eq!(x.original_string(), "HTTP://User@Example.COM:80/a/./b/../c?q=1#top");
    assert_eq!(x.scheme().unwrap(), "http");
    assert_eq!(x.host().unwrap(), "example.com");
    assert_eq!(x.host_name_type().unwrap(), UriHostNameType::Dns);
    assert_eq!(x.port().unwrap(), 80);
    assert!(x.is_default_port().unwrap());
    assert_eq!(x.absolute_path().unwrap(), "/a/c");
    assert_eq!(x.path_and_query().unwrap(), "/a/c?q=1");
    assert_eq!(x.query().unwrap(), "?q=1");
    assert_eq!(x.fragment().unwrap(), "#top");
    assert_eq!(x.user_info().unwrap(), "User");
    assert_eq!(x.authority().unwrap(), "example.com");
    assert_eq!(x.segments().unwrap(), ["/", "a/", "c"]);
    assert!(!x.is_loopback().unwrap());
    assert!(!x.is_file().unwrap());
    assert!(!x.is_unc().unwrap());
    assert!(x.is_well_formed_original_string());
}

#[test]
fn non_default_port_and_components() {
    let x = u("http://u:p@h:81/p/a?q#f");
    assert_eq!(x.port().unwrap(), 81);
    assert!(!x.is_default_port().unwrap());
    assert_eq!(x.authority().unwrap(), "h:81");
    let c = |parts| x.get_components(parts, UriFormat::UriEscaped).unwrap();
    assert_eq!(c(UriComponents::SCHEME), "http");
    assert_eq!(c(UriComponents::SCHEME_AND_SERVER), "http://h:81");
    assert_eq!(c(UriComponents::HOST_AND_PORT), "h:81");
    assert_eq!(c(UriComponents::STRONG_AUTHORITY), "u:p@h:81");
    assert_eq!(c(UriComponents::PATH), "p/a");
    assert_eq!(c(UriComponents::PATH | UriComponents::KEEP_DELIMITER), "/p/a");
    assert_eq!(c(UriComponents::QUERY), "q");
    assert_eq!(c(UriComponents::STRONG_PORT), "81");
    assert_eq!(c(UriComponents::HTTP_REQUEST_URL), "http://h:81/p/a?q");
    assert_eq!(c(UriComponents::SERIALIZATION_INFO_STRING), "http://u:p@h:81/p/a?q#f");
    assert_eq!(u("http://h/").get_components(UriComponents::STRONG_PORT, UriFormat::UriEscaped).unwrap(), "80");
    assert_eq!(u("http://h/").get_components(UriComponents::PORT, UriFormat::UriEscaped).unwrap(), "");
    assert_eq!(x.get_left_part(UriPartial::Scheme).unwrap(), "http://");
    assert_eq!(x.get_left_part(UriPartial::Authority).unwrap(), "http://u:p@h:81");
    assert_eq!(x.get_left_part(UriPartial::Path).unwrap(), "http://u:p@h:81/p/a");
    assert_eq!(x.get_left_part(UriPartial::Query).unwrap(), "http://u:p@h:81/p/a?q");
    assert_eq!(u("mailto:a@b.c").get_left_part(UriPartial::Authority).unwrap(), "");
}

#[test]
fn get_components_errors() {
    let x = u("http://h/");
    let e = x
        .get_components(UriComponents::SERIALIZATION_INFO_STRING | UriComponents::HOST, UriFormat::UriEscaped)
        .unwrap_err();
    assert!(e.is(&rustnet_system::ExceptionKind::ArgumentOutOfRangeException));
    let r = Uri::with_kind("a/b", UriKind::Relative).unwrap();
    assert_eq!(r.get_components(UriComponents::SERIALIZATION_INFO_STRING, UriFormat::UriEscaped).unwrap(), "a/b");
    let e = r.get_components(UriComponents::PATH, UriFormat::UriEscaped).unwrap_err();
    assert!(e.is(&rustnet_system::ExceptionKind::InvalidOperationException));
    assert_eq!(e.message(), "This operation is not supported for a relative URI.");
}

#[test]
fn escaping_and_iri() {
    // An escaped unreserved character switches on IRI unescaping.
    let x = u("http://h/%41%2F%20x y");
    assert_eq!(x.absolute_uri().unwrap(), "http://h/A%2F%20x%20y");
    assert_eq!(x.to_string(), "http://h/A%2F x y");
    assert_eq!(x.local_path().unwrap(), "/A/ x y");
    assert!(!x.is_well_formed_original_string());

    let x = u("http://h/?a=%26&b=%");
    assert_eq!(x.absolute_uri().unwrap(), "http://h/?a=%26&b=%25");
    assert_eq!(x.query().unwrap(), "?a=%26&b=%25");

    let x = u("http://bücher.example/ü?ä#ö");
    assert_eq!(x.absolute_uri().unwrap(), "http://bücher.example/%C3%BC?%C3%A4#%C3%B6");
    assert_eq!(x.to_string(), "http://bücher.example/ü?ä#ö");
    assert_eq!(x.host().unwrap(), "bücher.example");
    assert_eq!(x.idn_host().unwrap(), "xn--bcher-kva.example");
    assert_eq!(x.dns_safe_host().unwrap(), "bücher.example");
    assert_eq!(x.local_path().unwrap(), "/ü");
    assert_eq!(x.segments().unwrap(), ["/", "%C3%BC"]);

    // IDNA maps U+FF0F to '/': never handed out as part of a host.
    let x = u("http://ab\u{FF0F}c.com/");
    let normalized = x.get_components(UriComponents::NORMALIZED_HOST, UriFormat::UriEscaped).unwrap();
    assert!(!normalized.contains('/'), "{normalized}");
    let e = x.idn_host().unwrap_err();
    assert_eq!(e.kind().name(), "UriFormatException");
    // ... nor are '%' (U+FF05) or a space (U+3000).
    for s in ["http://ab\u{FF05}41c.com/", "http://a\u{3000}b.com/"] {
        if let Some(x) = Uri::try_create(s, UriKind::Absolute) {
            assert!(x.idn_host().is_err(), "{s}");
            let n = x.get_components(UriComponents::NORMALIZED_HOST, UriFormat::UriEscaped).unwrap();
            assert!(!n.contains(['%', ' ']), "{s}: {n}");
        }
    }
    assert_eq!(e.message(), "An invalid Unicode character by IDN standards was specified in the host.");

    let x = u("http://xn--bcher-kva.example/");
    assert_eq!(x.host().unwrap(), "xn--bcher-kva.example");
    assert_eq!(x.idn_host().unwrap(), "xn--bcher-kva.example");

    assert_eq!(u("HTTP://h/A\\B").absolute_uri().unwrap(), "http://h/A/B");
    assert_eq!(u("http://h/a%2e%2E/b").absolute_uri().unwrap(), "http://h/a../b");
    assert_eq!(u("http://h/a/%2e%2e/b").absolute_uri().unwrap(), "http://h/b");
}

#[test]
fn ip_hosts() {
    let x = u("http://[::1]:8080/");
    assert_eq!(x.host().unwrap(), "[::1]");
    assert_eq!(x.host_name_type().unwrap(), UriHostNameType::IPv6);
    assert_eq!(x.idn_host().unwrap(), "::1");
    assert_eq!(x.dns_safe_host().unwrap(), "::1");
    assert_eq!(x.authority().unwrap(), "[::1]:8080");
    assert!(x.is_loopback().unwrap());

    let x = u("http://[fe80::1%25eth0]/");
    assert_eq!(x.absolute_uri().unwrap(), "http://[fe80::1]/");
    assert_eq!(x.dns_safe_host().unwrap(), "fe80::1%25eth0");
    assert_eq!(
        x.get_components(UriComponents::SERIALIZATION_INFO_STRING, UriFormat::UriEscaped).unwrap(),
        "http://[fe80::1%25eth0]/"
    );

    assert_eq!(u("http://[0:0:0:0:0:0:0:1]/").host().unwrap(), "[::1]");
    assert_eq!(u("http://[2001:DB8:0:0:8:800:200C:417A]/").host().unwrap(), "[2001:db8::8:800:200c:417a]");

    for s in ["http://127.1/", "http://0x7f.1/", "http://0177.0.0.1/", "http://2130706433/"] {
        let x = u(s);
        assert_eq!(x.host().unwrap(), "127.0.0.1", "{s}");
        assert_eq!(x.host_name_type().unwrap(), UriHostNameType::IPv4);
        assert!(x.is_loopback().unwrap());
    }
    assert!(u("http://localhost").is_loopback().unwrap());
    assert_eq!(u("http://LoopBack/").host().unwrap(), "localhost");
}

#[test]
fn file_paths() {
    let x = u("C:\\dir\\..\\file.txt");
    assert_eq!(x.absolute_uri().unwrap(), "file:///C:/file.txt");
    assert_eq!(x.absolute_path().unwrap(), "C:/file.txt");
    assert_eq!(x.local_path().unwrap(), "C:\\file.txt");
    assert_eq!(x.segments().unwrap(), ["/", "C:/", "file.txt"]);
    assert!(x.is_file().unwrap());
    assert!(x.is_loopback().unwrap());
    assert_eq!(x.host_name_type().unwrap(), UriHostNameType::Basic);
    assert!(!x.is_well_formed_original_string());

    let x = u("\\\\server\\share\\a b\\c");
    assert_eq!(x.absolute_uri().unwrap(), "file://server/share/a%20b/c");
    assert_eq!(x.to_string(), "file://server/share/a b/c");
    assert_eq!(x.local_path().unwrap(), "\\\\server\\share\\a b\\c");
    assert!(x.is_unc().unwrap());
    assert_eq!(x.host().unwrap(), "server");

    let x = u("file:///C:/x/y");
    assert_eq!(x.local_path().unwrap(), "C:\\x\\y");
    assert!(x.is_well_formed_original_string());
}

#[cfg(not(windows))]
#[test]
fn unix_paths() {
    // Relative unless an absolute URI is asked for.
    let r = Uri::with_kind("/home/user/x", UriKind::RelativeOrAbsolute).unwrap();
    assert!(!r.is_absolute_uri());
    let x = u("/home/u/x y");
    assert_eq!(x.absolute_uri().unwrap(), "file:///home/u/x%20y");
    assert_eq!(x.local_path().unwrap(), "/home/u/x y");
    assert!(x.is_file().unwrap());
    assert_eq!(u("file:///home/u/f").local_path().unwrap(), "/home/u/f");
}

#[test]
fn other_schemes() {
    let x = u("mailto:John@Example.com");
    assert_eq!(x.absolute_uri().unwrap(), "mailto:John@example.com");
    assert_eq!(x.user_info().unwrap(), "John");
    assert_eq!(x.host().unwrap(), "example.com");
    assert_eq!(x.port().unwrap(), 25);
    assert_eq!(x.absolute_path().unwrap(), "");

    let x = u("urn:isbn:123");
    assert_eq!(x.absolute_uri().unwrap(), "urn:isbn:123");
    assert_eq!(x.host().unwrap(), "");
    assert_eq!(x.port().unwrap(), -1);
    assert_eq!(x.absolute_path().unwrap(), "isbn:123");
    assert_eq!(x.host_name_type().unwrap(), UriHostNameType::Unknown);

    assert_eq!(u("news:comp.lang").absolute_path().unwrap(), "comp.lang");
    assert_eq!(u("net.tcp://h/x").port().unwrap(), 808);
    assert_eq!(u("ftp://u:p@h/x;type=a").absolute_path().unwrap(), "/x;type=a");
    assert_eq!(u("https://h").absolute_uri().unwrap(), "https://h/");
    assert_eq!(u("wss://h:443/").port().unwrap(), 443);
    assert_eq!(u("ws://h:443/").absolute_uri().unwrap(), "ws://h:443/");
}

#[test]
fn errors() {
    let fmt = "UriFormatException";
    assert_eq!(err(Uri::new("")), (fmt.into(), "Invalid URI: The URI is empty.".into()));
    assert_eq!(err(Uri::new("http://")), (fmt.into(), "Invalid URI: The hostname could not be parsed.".into()));
    assert_eq!(
        err(Uri::new("rel/x")),
        (fmt.into(), "Invalid URI: The format of the URI could not be determined.".into())
    );
    assert_eq!(err(Uri::new("http://host:99999/")), (fmt.into(), "Invalid URI: Invalid port specified.".into()));
    assert_eq!(
        err(Uri::with_kind("http://h/", UriKind::Relative)),
        (
            fmt.into(),
            "A relative URI cannot be created because the 'uriString' parameter represents an absolute URI.".into()
        )
    );
    assert_eq!(
        err(Uri::with_kind("g:h", UriKind::RelativeOrAbsolute)),
        (fmt.into(), "Invalid URI: A Dos path must be rooted, for example, 'c:\\\\'.".into())
    );
    assert!(Uri::try_create("http://", UriKind::Absolute).is_none());
    assert!(Uri::try_create("x", UriKind::Relative).is_some());

    let r = Uri::with_kind("docs/readme.md", UriKind::RelativeOrAbsolute).unwrap();
    assert!(!r.is_absolute_uri());
    assert_eq!(r.to_string(), "docs/readme.md");
    let e = r.host().unwrap_err();
    assert_eq!(e.kind().name(), "InvalidOperationException");
    assert!(r.absolute_uri().is_err() && r.port().is_err() && r.scheme().is_err());
    // http:(relative) is a valid relative reference.
    assert!(!Uri::with_kind("http:/h", UriKind::RelativeOrAbsolute).unwrap().is_absolute_uri());
}

#[test]
fn resolution_rfc3986_examples() {
    let base = u("http://a/b/c/d;p?q");
    let cases = [
        ("g", "http://a/b/c/g"),
        ("./g", "http://a/b/c/g"),
        ("g/", "http://a/b/c/g/"),
        ("/g", "http://a/g"),
        ("//g", "http://g/"),
        ("?y", "http://a/b/c/d;p?y"),
        ("g?y", "http://a/b/c/g?y"),
        ("#s", "http://a/b/c/d;p?q#s"),
        ("g#s", "http://a/b/c/g#s"),
        ("g?y#s", "http://a/b/c/g?y#s"),
        (";x", "http://a/b/c/;x"),
        ("g;x?y#s", "http://a/b/c/g;x?y#s"),
        ("", "http://a/b/c/d;p?q"),
        (".", "http://a/b/c/"),
        ("..", "http://a/b/"),
        ("../g", "http://a/b/g"),
        ("../..", "http://a/"),
        ("../../g", "http://a/g"),
        ("../../../g", "http://a/g"),
        ("/./g", "http://a/g"),
        ("/../g", "http://a/g"),
        ("g.", "http://a/b/c/g."),
        ("..g", "http://a/b/c/..g"),
        ("./g/.", "http://a/b/c/g/"),
        ("g/../h", "http://a/b/c/h"),
        ("g;x=1/../y", "http://a/b/c/y"),
        ("g?y/../x", "http://a/b/c/g?y/../x"),
        ("g#s/../x", "http://a/b/c/g#s/../x"),
        // .NET drops a repeated scheme (pre-RFC behaviour).
        ("http:g", "http://a/b/c/g"),
        ("\\x", "http://a/x"),
        ("  g  ", "http://a/b/c/g"),
        ("https://o/p", "https://o/p"),
        ("C:\\x", "file:///C:/x"),
    ];
    for (rel, expected) in cases {
        let r = Uri::with_base(&base, rel).unwrap();
        assert_eq!(r.absolute_uri().unwrap(), expected, "{rel:?}");
        assert_eq!(Uri::try_create_with_base(&base, rel).unwrap().absolute_uri().unwrap(), expected);
        let parsed = Uri::with_kind(rel, UriKind::RelativeOrAbsolute).unwrap();
        assert_eq!(Uri::with_base_uri(&base, &parsed).unwrap().absolute_uri().unwrap(), expected);
    }
    assert!(Uri::try_create_with_base(&base, "g:h").is_none());
    let relative_base = Uri::with_kind("a/b", UriKind::Relative).unwrap();
    let e = Uri::with_base(&relative_base, "c").unwrap_err();
    assert_eq!(e.kind().name(), "ArgumentOutOfRangeException");
    assert!(Uri::try_create_with_base_uri(&relative_base, &relative_base).is_none());
}

#[test]
fn resolution_file_and_ipv6() {
    let base = u("C:\\dir\\sub\\file.txt");
    for (rel, expected) in [
        ("x.txt", "file:///C:/dir/sub/x.txt"),
        ("..\\y.txt", "file:///C:/dir/y.txt"),
        ("\\root.txt", "file:///C:/root.txt"),
        ("D:\\z", "file:///D:/z"),
        ("\\\\srv\\s\\f", "file://srv/s/f"),
    ] {
        assert_eq!(Uri::with_base(&base, rel).unwrap().absolute_uri().unwrap(), expected, "{rel:?}");
    }
    let base = u("file://srv/share/dir/f");
    assert_eq!(Uri::with_base(&base, "/root").unwrap().absolute_uri().unwrap(), "file://srv/share/root");
    assert_eq!(Uri::with_base(&base, "x").unwrap().absolute_uri().unwrap(), "file://srv/share/dir/x");
    let base = u("http://[::1]:81/a/b");
    assert_eq!(Uri::with_base(&base, "c").unwrap().absolute_uri().unwrap(), "http://[::1]:81/a/c");
    assert_eq!(Uri::with_base(&base, "/d").unwrap().absolute_uri().unwrap(), "http://[::1]:81/d");
}

#[test]
fn make_relative_and_is_base_of() {
    let a = u("http://h/a/b/c.html");
    let rel = |t: &str| a.make_relative_uri(&u(t)).unwrap().to_string();
    assert_eq!(rel("http://h/a/b/d.html"), "d.html");
    assert_eq!(rel("http://h/a/x/y?q#f"), "../x/y?q#f");
    assert_eq!(rel("http://h/a/b/"), "./");
    assert_eq!(rel("http://h/a/b/c.html"), "");
    assert_eq!(rel("http://h/a/b/c:d"), "./c:d");
    assert_eq!(rel("http://o/x"), "http://o/x");
    assert!(!a.make_relative_uri(&u("http://h/a/b/d.html")).unwrap().is_absolute_uri());
    let relative = Uri::with_kind("x", UriKind::Relative).unwrap();
    assert!(a.make_relative_uri(&relative).is_err());

    let base_of = |b: &str, t: &str| u(b).is_base_of(&u(t));
    assert!(base_of("http://h/a/b/", "http://h/a/b/c"));
    assert!(base_of("http://h/a/b", "http://h/a/bc"));
    assert!(base_of("http://h/a/b", "http://h/a/x"));
    assert!(!base_of("http://h/a/", "http://h/a"));
    assert!(base_of("file:///C:/Dir/", "file:///c:/dir/x"));
    assert!(!base_of("http://h/A/", "http://h/a/x"));
    assert!(base_of("http://h/a/?q", "http://h/a/b"));
    assert!(!base_of("http://h/a/", "https://h/a/b"));
    assert!(u("http://h/a/").is_base_of(&Uri::with_kind("b/c", UriKind::Relative).unwrap()));
    assert!(!relative.is_base_of(&a));
}

#[test]
fn equality_and_hash() {
    let pairs = [
        ("http://h/a#x", "HTTP://H:80/a#y"),
        ("http://h/%41", "http://h/A"),
        ("file:///C:/A", "file:///c:/a"),
        ("http://u@h/", "http://v@h/"),
    ];
    for (a, b) in pairs {
        let (a, b) = (u(a), u(b));
        assert_eq!(a, b);
        assert_eq!(b, a);
        assert_eq!(hash_of(&a), hash_of(&b));
    }
    assert_ne!(u("http://h/a"), u("http://h/A"));
    assert_ne!(u("http://h/a"), u("http://h:81/a"));
    assert_ne!(u("mailto:a@h"), u("mailto:b@h"));
    let r1 = Uri::with_kind("a/b", UriKind::Relative).unwrap();
    let r2 = Uri::with_kind("a/b", UriKind::Relative).unwrap();
    assert_eq!(r1, r2);
    assert_eq!(hash_of(&r1), hash_of(&r2));
    assert_ne!(r1, u("http://h/a/b"));
    assert!(u("http://h/a") == "HTTP://h/a#f");
    assert!(r1 == "a/b");
    let disabled = Uri::with_options(
        "http://h/a",
        &UriCreationOptions { dangerous_disable_path_and_query_canonicalization: true },
    )
    .unwrap();
    assert_ne!(disabled, u("http://h/a"));
}

#[test]
fn compare() {
    let (a, b) = (u("http://h/a"), u("http://h/B"));
    let c = |x, y, ic| Uri::compare(x, y, UriComponents::ABSOLUTE_URI, UriFormat::UriEscaped, ic);
    assert_eq!(c(Some(&a), Some(&b), false), Ordering::Greater);
    assert_eq!(c(Some(&a), Some(&b), true), Ordering::Less);
    assert_eq!(c(None, Some(&a), false), Ordering::Less);
    assert_eq!(c(None, None, false), Ordering::Equal);
    let r = Uri::with_kind("z", UriKind::Relative).unwrap();
    assert_eq!(c(Some(&r), Some(&a), false), Ordering::Less);
    assert_eq!(c(Some(&a), Some(&r), false), Ordering::Greater);
}

#[test]
fn well_formed() {
    assert!(!Uri::is_well_formed_uri_string("http://h/a b", UriKind::Absolute));
    assert!(Uri::is_well_formed_uri_string("http://h/a%20b", UriKind::Absolute));
    assert!(!Uri::is_well_formed_uri_string("a:b/c", UriKind::Relative));
    assert!(!Uri::is_well_formed_uri_string("a/b c", UriKind::Relative));
    assert!(Uri::is_well_formed_uri_string("a/b%20c", UriKind::Relative));
    assert!(!Uri::is_well_formed_uri_string("http://h/a\\b", UriKind::Absolute));
    assert!(!Uri::is_well_formed_uri_string("http:/h", UriKind::Absolute));
}

#[test]
fn static_helpers() {
    assert_eq!(Uri::escape_data_string("a b/c?d=é&~_-."), "a%20b%2Fc%3Fd%3D%C3%A9%26~_-.");
    assert_eq!(Uri::unescape_data_string("a%20b%2Fc%C3%A9%ZZ%"), "a b/cé%ZZ%");
    assert_eq!(Uri::unescape_data_string("plain"), "plain");
    for (h, t) in [
        ("example.com", UriHostNameType::Dns),
        ("127.0.0.1", UriHostNameType::IPv4),
        ("1.2.3", UriHostNameType::IPv4),
        ("[::1]", UriHostNameType::IPv6),
        ("::1", UriHostNameType::IPv6),
        ("fe80::1%eth0", UriHostNameType::IPv6),
        ("bücher.de", UriHostNameType::Dns),
        ("a b", UriHostNameType::Unknown),
        ("", UriHostNameType::Unknown),
    ] {
        assert_eq!(Uri::check_host_name(h), t, "{h:?}");
    }
    assert!(Uri::check_scheme_name("a+b-c.d1"));
    assert!(!Uri::check_scheme_name("1a"));
    assert!(!Uri::check_scheme_name(""));
    assert!(!Uri::check_scheme_name("a_b"));
    assert_eq!(Uri::hex_escape(' ').unwrap(), "%20");
    assert_eq!(Uri::hex_escape('ÿ').unwrap(), "%FF");
    assert_eq!(Uri::hex_escape('Ā').unwrap_err().kind().name(), "ArgumentOutOfRangeException");
    let mut i = 0;
    assert_eq!(Uri::hex_unescape("%41b", &mut i).unwrap(), 'A');
    assert_eq!(i, 3);
    assert_eq!(Uri::hex_unescape("%41b", &mut i).unwrap(), 'b');
    assert_eq!(i, 4);
    assert!(Uri::hex_unescape("%41b", &mut i).is_err());
    let mut i = 0;
    assert_eq!(Uri::hex_unescape("%zz", &mut i).unwrap(), '%');
    assert_eq!(i, 1);
    assert!(Uri::is_hex_encoding("x%2f", 1));
    assert!(!Uri::is_hex_encoding("x%2", 1));
    assert!(Uri::is_hex_digit('f') && !Uri::is_hex_digit('g'));
    assert_eq!(Uri::from_hex('B').unwrap(), 11);
    assert_eq!(Uri::from_hex('x').unwrap_err().kind().name(), "ArgumentException");
}

#[test]
fn creation_options() {
    let opts = UriCreationOptions { dangerous_disable_path_and_query_canonicalization: true };
    let x = Uri::with_options("http://h/a/../%41?%42", &opts).unwrap();
    assert_eq!(x.absolute_uri().unwrap(), "http://h/a/../%41?%42");
    let e = x.get_components(UriComponents::PATH, UriFormat::UriEscaped).unwrap_err();
    assert_eq!(e.kind().name(), "InvalidOperationException");
    assert_eq!(x.get_components(UriComponents::HOST, UriFormat::UriEscaped).unwrap(), "h");
    assert!(Uri::try_create_with_options("x", &opts).is_none());
}

#[test]
fn traits() {
    let x: Uri = "http://h/a b".parse().unwrap();
    assert_eq!(format!("{x}"), "http://h/a b");
    assert_eq!(format!("{x:?}"), "Uri(\"http://h/a b\")");
    assert_eq!(x.to_string_format("G").unwrap(), "http://h/a b");
    assert!(Uri::try_from("nope").is_err());
    assert_eq!(Uri::try_from(String::from("http://h")).unwrap().absolute_uri().unwrap(), "http://h/");
    let y = x.clone();
    assert_eq!(x, y);
    assert_eq!(format!("{:?}", UriComponents::PATH | UriComponents::QUERY), "UriComponents(Path | Query)");
    assert_eq!(UriComponents::ABSOLUTE_URI & !UriComponents::FRAGMENT, UriComponents::from_bits(0x3F));
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Uri>();
    assert_send_sync::<UriBuilder>();
}

#[test]
fn builder() {
    let b = UriBuilder::new();
    assert_eq!(b.to_string().unwrap(), "http://localhost/");

    let mut b = UriBuilder::with_scheme_host_port_path_extra("HTTPS", "::1", 8443, "a\\b c", "?x=1#y").unwrap();
    assert_eq!(b.scheme(), "https");
    assert_eq!(b.host(), "[::1]");
    assert_eq!(b.path(), "a/b%20c");
    assert_eq!(b.to_string().unwrap(), "https://[::1]:8443/a/b%20c?x=1#y");
    let uri = b.uri().unwrap();
    assert_eq!(uri.to_string(), "https://[::1]:8443/a/b c?x=1#y");
    // The fields now hold the URI's canonical parts.
    assert_eq!(b.path(), "/a/b%20c");

    let mut b = UriBuilder::with_uri_string("example.com/x").unwrap();
    assert_eq!(b.port(), 80);
    b.set_user_name("a@b");
    b.set_password("p/w");
    assert_eq!(b.to_string().unwrap(), "http://a%40b:p%2Fw@example.com:80/x");

    let mut b = UriBuilder::new();
    b.set_scheme("mailto").unwrap();
    b.set_user_name("me");
    b.set_host("ex.com").unwrap();
    assert_eq!(b.to_string().unwrap(), "mailto:me@ex.com/");

    let mut b = UriBuilder::new();
    b.set_scheme("urn").unwrap();
    b.set_host("").unwrap();
    b.set_path("isbn:1");
    assert_eq!(b.to_string().unwrap(), "urn:isbn:1");

    let mut b = UriBuilder::new();
    b.set_scheme("https://").unwrap();
    assert_eq!(b.scheme(), "https");
    assert_eq!(b.set_scheme("1x").unwrap_err().kind().name(), "ArgumentException");
    assert_eq!(b.set_host("a/b").unwrap_err().kind().name(), "ArgumentException");
    assert_eq!(b.set_host("[::1/]").unwrap_err().kind().name(), "ArgumentException");
    assert_eq!(b.set_port(-2).unwrap_err().kind().name(), "ArgumentOutOfRangeException");
    assert_eq!(b.set_port(65536).unwrap_err().kind().name(), "ArgumentOutOfRangeException");
    b.set_query("a=1");
    b.set_fragment("f");
    assert_eq!((b.query(), b.fragment()), ("?a=1", "#f"));
    b.set_password("pw");
    assert_eq!(b.to_string().unwrap_err().kind().name(), "UriFormatException");
    assert!(b.uri().is_err());

    assert!(UriBuilder::with_scheme_host_port_path_extra("http", "h", 1, "/", "x").is_err());
    let b = UriBuilder::with_scheme_host_port_path_extra("http", "h", -1, "/", "?").unwrap();
    assert_eq!(b.query(), "");
    let relative = Uri::with_kind("x", UriKind::Relative).unwrap();
    assert!(UriBuilder::with_uri(&relative).is_err());
    assert_eq!(
        UriBuilder::with_scheme_host("http", "h").unwrap(),
        UriBuilder::with_uri_string("HTTP://H:80/").unwrap()
    );
}
