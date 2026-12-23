use super::*;
use rustnet_system::ExceptionKind;

#[test]
fn add_validates_known_headers() {
    let mut h = HttpRequestHeaders::new();
    h.add("Accept", "text/html, application/json;q=0.9").unwrap();
    assert_eq!(h.get_values("accept").unwrap(), ["text/html", "application/json;q=0.9"]);
    assert!(h.add("Accept", "not a media type").unwrap_err().is(&ExceptionKind::FormatException));
    assert!(h.try_add_without_validation("Accept", "not a media type"));
    // Invalid values are kept but skipped by the typed view.
    assert_eq!(h.accept().count(), 2);
    assert!(h.add("Bad Name", "x").unwrap_err().is(&ExceptionKind::FormatException));
    assert!(h.add("X-Custom", "a\r\nb").is_err());
    assert!(!h.try_add_without_validation("X-Custom", "a\nb"));
}

#[test]
fn misused_headers_are_refused() {
    let mut req = HttpRequestHeaders::new();
    let err = req.add("Content-Type", "text/plain").unwrap_err();
    assert!(err.is(&ExceptionKind::InvalidOperationException));
    assert!(err.message().starts_with("Misused header name, 'Content-Type'"));
    assert!(!req.try_add_without_validation("Content-Length", "1"));
    // Response headers on a request are custom headers: allowed, not validated.
    req.add("ETag", "not-quoted").unwrap();
    let mut content = HttpContentHeaders::new();
    assert!(content.add("Accept", "*/*").is_err());
    content.add("X-Anything", "1").unwrap();
    content.add("Content-Type", "text/plain").unwrap();
    assert!(content.add("Content-Type", "text/html").is_err(), "single-valued header");
}

#[test]
fn typed_accessors_round_trip() {
    let mut h = HttpRequestHeaders::new();
    h.set_authorization(Some(AuthenticationHeaderValue::with_parameter("Basic", "dXNlcg==").unwrap()));
    assert_eq!(h.authorization().unwrap().parameter(), Some("dXNlcg=="));
    h.user_agent().add(ProductInfoHeaderValue::new("rustnet", Some("1.0")).unwrap());
    h.user_agent().add(ProductInfoHeaderValue::from_comment("(+https://example.com)").unwrap());
    assert_eq!(h.user_agent().count(), 2);
    assert!(h.to_string().contains("User-Agent: rustnet/1.0 (+https://example.com)\r\n"));
    h.set_connection_close(Some(true));
    assert_eq!(h.connection_close(), Some(true));
    h.connection().add("keep-alive").unwrap();
    h.set_connection_close(Some(false));
    assert_eq!(h.get_values("Connection").unwrap(), ["keep-alive"]);
    assert!(h.connection().add("bad value").is_err());
    h.set_host(Some("example.com:8080")).unwrap();
    h.set_host(Some("[::1]:80")).unwrap();
    assert!(h.set_host(Some("[::1]junk")).is_err());
    assert!(h.set_from(Some("a\u{1}@b")).is_err());
    h.add("User-Agent", "MyApp / 1.0").unwrap();
    assert!(h.set_host(Some("bad host/")).is_err());
    h.set_if_modified_since(Some(DateTimeOffset::from_unix_time_seconds(784111777).unwrap()));
    assert_eq!(h.get_values("If-Modified-Since").unwrap(), ["Sun, 06 Nov 1994 08:49:37 GMT"]);
    h.set_range(Some(RangeHeaderValue::with_range(Some(0), Some(99)).unwrap()));
    assert_eq!(h.range().unwrap().to_string(), "bytes=0-99");
    h.if_none_match().add(EntityTagHeaderValue::new("\"v1\"").unwrap());
    assert!(h.if_none_match().contains(&EntityTagHeaderValue::new("\"v1\"").unwrap()));
    assert!(h.if_none_match().remove(&EntityTagHeaderValue::new("\"v1\"").unwrap()));
    assert!(!h.contains("If-None-Match"));
}

#[test]
fn response_and_content_accessors() {
    let mut r = HttpResponseHeaders::new();
    r.add("WWW-Authenticate", r#"Basic realm="x", charset="UTF-8", Bearer"#).unwrap();
    let challenges = r.www_authenticate().to_vec();
    assert_eq!(challenges.len(), 2);
    assert_eq!(challenges[0].parameter(), Some(r#"realm="x", charset="UTF-8""#));
    r.add("Location", "/next").unwrap();
    assert!(!r.location().unwrap().is_absolute_uri());
    r.add("Retry-After", "30").unwrap();
    assert_eq!(r.retry_after().unwrap().delta(), Some(TimeSpan::from_hms(0, 0, 30)));
    r.add("Vary", "Accept, Accept-Encoding").unwrap();
    assert_eq!(r.vary().to_vec(), ["Accept", "Accept-Encoding"]);

    let mut c = HttpContentHeaders::new();
    c.set_content_length(Some(42)).unwrap();
    assert_eq!(c.content_length(), Some(42));
    assert!(c.set_content_length(Some(-1)).is_err());
    c.set_content_md5(Some(&[1, 2, 3]));
    assert_eq!(c.content_md5(), Some(vec![1, 2, 3]));
    c.content_encoding().add("gzip").unwrap();
    assert_eq!(c.get_values("Content-Encoding").unwrap(), ["gzip"]);
}

#[test]
fn enumeration_and_display() {
    let mut h = HttpRequestHeaders::new();
    h.add("x-one", "1").unwrap();
    h.add("Accept", "a/b").unwrap();
    h.add("x-one", "2").unwrap();
    let items: Vec<_> = h.iter().collect();
    assert_eq!(items, [("x-one", vec!["1".to_owned(), "2".to_owned()]), ("Accept", vec!["a/b".to_owned()])]);
    assert_eq!(h.to_string(), "x-one: 1, 2\r\nAccept: a/b\r\n");
    assert_eq!(h.len(), 2);
    assert!(h.remove("X-ONE"));
    assert!(!h.contains("x-one"));
    assert!(h.get_values("x-one").unwrap_err().is(&ExceptionKind::InvalidOperationException));
}

#[test]
fn non_utf8_values_decode_as_latin1() {
    let mut map = HeaderMap::new();
    map.insert("x-name", HeaderValue::from_bytes(&[b'a', 0xE9]).unwrap());
    let h = HttpResponseHeaders::from_map(map);
    assert_eq!(h.get_values("x-name").unwrap(), ["aé"]);
}

#[test]
fn cache_control_reads_every_line() {
    let mut h = HttpResponseHeaders::new();
    h.add("Cache-Control", "no-store").unwrap();
    h.add("Cache-Control", "max-age=60, private").unwrap();
    let cache = h.cache_control().unwrap();
    assert!(cache.no_store && cache.private);
    assert_eq!(cache.max_age, Some(TimeSpan::from_hms(0, 1, 0)));
    // A line that doesn't parse is skipped, not the whole header.
    assert!(h.try_add_without_validation("Cache-Control", "max-age=soon"));
    assert_eq!(h.cache_control().unwrap(), cache);
    h.set_cache_control(None);
    assert_eq!(h.cache_control(), None);
}
