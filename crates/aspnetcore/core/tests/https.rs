//! HTTPS, HTTP/2 and the `Kestrel` configuration section, over real sockets.

use bytes::Bytes;
use h2::Reason;
use rcgen::{CertificateParams, KeyPair};
use rustls::pki_types::{CertificateDer, ServerName};
use rustls::{ClientConfig, RootCertStore};
use rustnet_aspnetcore::*;
use rustnet_net_http::{
    HttpClient, HttpMethod, HttpRequestMessage, HttpVersion, HttpVersionPolicy, SocketsHttpHandler,
    SslClientAuthenticationOptions, StringContent,
};
use rustnet_system::{Exception, Result, Version};
use rustnet_x509_certificates::X509Certificate2;
use std::net::Ipv4Addr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::Notify;
use tokio::time::{Instant, sleep, timeout};
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;

const PATIENCE: Duration = Duration::from_secs(20);

struct Pem {
    certificate: String,
    key: String,
}

fn pem(host: &str) -> Pem {
    let key = KeyPair::generate().unwrap();
    let certificate = CertificateParams::new([host.to_owned()]).unwrap().self_signed(&key).unwrap();
    Pem { certificate: certificate.pem(), key: key.serialize_pem() }
}

fn certificate(host: &str) -> X509Certificate2 {
    let pem = pem(host);
    X509Certificate2::create_from_pem(&pem.certificate, &pem.key).unwrap()
}

fn builder() -> WebApplicationBuilder {
    let mut builder = WebApplication::create_builder();
    builder.logging().clear_providers();
    builder
}

/// An application with one HTTPS endpoint for `localhost`.
fn https_builder() -> WebApplicationBuilder {
    let mut builder = builder();
    let certificate = certificate("localhost");
    builder.web_host().configure_kestrel(move |options| {
        let certificate = certificate.clone();
        options.listen_with(Ipv4Addr::LOCALHOST, 0, |listen| {
            listen.use_https_with_certificate(certificate);
        });
    });
    builder
}

async fn start(app: &WebApplication) -> String {
    app.start_async().await.unwrap();
    app.urls().to_vec().remove(0)
}

fn client() -> HttpClient {
    let mut handler = SocketsHttpHandler::new();
    handler.set_use_proxy(false);
    handler.ssl_options().remote_certificate_validation_callback =
        Some(SslClientAuthenticationOptions::dangerous_accept_any_server_certificate_validator());
    HttpClient::with_handler(handler)
}

/// GETs `url` with exactly `version`.
async fn get(client: &HttpClient, url: &str, version: Version) -> Result<String> {
    let mut request = HttpRequestMessage::with_uri(HttpMethod::GET, url)?;
    request.version = version;
    request.version_policy = HttpVersionPolicy::RequestVersionExact;
    let mut response = client.send_async(request).await?;
    response.content.read_as_string_async().await
}

fn authority(url: &str) -> &str {
    url.split_once("://").unwrap().1
}

/// A TLS connection to `url` that asks for `host` and trusts nothing but
/// `trusted`.
async fn connect_tls(
    url: &str,
    host: &str,
    trusted: Option<&X509Certificate2>,
    alpn: &[&str],
    versions: &[&'static rustls::SupportedProtocolVersion],
) -> std::io::Result<TlsStream<TcpStream>> {
    let mut roots = RootCertStore::empty();
    if let Some(certificate) = trusted {
        roots.add(CertificateDer::from(certificate.raw_data().to_vec())).unwrap();
    }
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let mut config = ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(versions)
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    config.alpn_protocols = alpn.iter().map(|name| name.as_bytes().to_vec()).collect();
    let stream = TcpStream::connect(authority(url)).await?;
    let host = ServerName::try_from(host.to_owned()).unwrap();
    timeout(PATIENCE, TlsConnector::from(Arc::new(config)).connect(host, stream)).await.expect("a handshake")
}

/// An application that speaks HTTP/2 without TLS, which is easier to look
/// into.
fn h2c_builder(configure: impl Fn(&mut KestrelServerOptions) + Send + Sync + 'static) -> WebApplicationBuilder {
    let mut builder = builder();
    builder.web_host().configure_kestrel(move |options| {
        configure(options);
        options.listen_with(Ipv4Addr::LOCALHOST, 0, |listen| listen.protocols = HttpProtocols::HTTP2);
    });
    builder
}

struct Http2 {
    requests: h2::client::SendRequest<Bytes>,
    connection: tokio::task::JoinHandle<std::result::Result<(), h2::Error>>,
}

async fn connect_h2(url: &str, builder: &h2::client::Builder) -> Http2 {
    let stream = TcpStream::connect(authority(url)).await.unwrap();
    let (requests, connection) = builder.handshake(stream).await.unwrap();
    Http2 { requests: requests.ready().await.unwrap(), connection: tokio::spawn(connection) }
}

fn h2_request(uri: &str) -> http::Request<()> {
    http::Request::builder().uri(uri).body(()).unwrap()
}

async fn read_all(mut body: h2::RecvStream) -> std::result::Result<Vec<u8>, h2::Error> {
    let mut all = Vec::new();
    while let Some(chunk) = body.data().await {
        let chunk = chunk?;
        body.flow_control().release_capacity(chunk.len())?;
        all.extend_from_slice(&chunk);
    }
    Ok(all)
}

#[tokio::test]
async fn https_offers_both_versions() {
    let app = https_builder().build().unwrap();
    app.map_get("/", |context: HttpContext| async move {
        let request = context.request();
        format!("{} {} {} {}", request.protocol(), request.scheme(), request.is_https(), request.host())
    });
    let url = start(&app).await;
    assert!(url.starts_with("https://127.0.0.1:"), "{url}");
    let client = client();
    let host = authority(&url);
    let text = get(&client, &url, HttpVersion::VERSION20).await.unwrap();
    assert_eq!(text, format!("HTTP/2 https true {host}"));
    let text = get(&client, &url, HttpVersion::VERSION11).await.unwrap();
    assert_eq!(text, format!("HTTP/1.1 https true {host}"));
    timeout(PATIENCE, app.stop_async()).await.unwrap().unwrap();
}

#[tokio::test]
async fn clients_validate_the_certificate() {
    let certificate = certificate("localhost");
    let mut builder = builder();
    let served = certificate.clone();
    builder.web_host().configure_kestrel(move |options| {
        let served = served.clone();
        options.configure_https_defaults(move |https| https.server_certificate = Some(served.clone()));
        options.listen_with(Ipv4Addr::LOCALHOST, 0, |listen| {
            listen.use_https_with(|https| https.ssl_protocols = SslProtocols::TLS12);
        });
    });
    let app = builder.build().unwrap();
    let url = start(&app).await;
    let connect = |host, trusted, alpn, versions| connect_tls(&url, host, trusted, alpn, versions);
    let both: &[_] = &[&rustls::version::TLS12, &rustls::version::TLS13];
    let stream = connect("localhost", Some(&certificate), &["h2", "http/1.1"], both).await.unwrap();
    assert_eq!(stream.get_ref().1.alpn_protocol(), Some(&b"h2"[..]));
    assert_eq!(stream.get_ref().1.protocol_version(), Some(rustls::ProtocolVersion::TLSv1_2));
    // Without ALPN it is HTTP/1.1.
    let mut stream = connect("localhost", Some(&certificate), &[], both).await.unwrap();
    stream.write_all(b"GET / HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n").await.unwrap();
    let mut text = String::new();
    timeout(PATIENCE, stream.read_to_string(&mut text)).await.unwrap().unwrap();
    assert!(text.starts_with("HTTP/1.1 404"), "{text}");
    assert!(connect("localhost", None, &[], both).await.is_err(), "not trusted");
    assert!(connect("example.org", Some(&certificate), &[], both).await.is_err(), "another host");
    assert!(connect("localhost", Some(&certificate), &[], &both[1..]).await.is_err(), "TLS 1.3 is off");
    assert!(connect("localhost", Some(&certificate), &["spdy/1"], both).await.is_err(), "no common protocol");
}

#[tokio::test]
async fn large_bodies_and_many_requests_share_a_connection() {
    let app = https_builder().build().unwrap();
    app.map_post("/echo", |context: HttpContext| async move {
        let mut body = context.request().body();
        while let Some(chunk) = body.read_async().await? {
            context.response().write_bytes_async(chunk).await?;
        }
        Ok::<_, Exception>(())
    });
    let url = start(&app).await;
    let client = Arc::new(client());
    let sent: String = (0..400_000).map(|i| char::from(b'a' + (i % 23) as u8)).collect();
    let mut tasks = Vec::new();
    for i in 0..60 {
        let (client, url) = (client.clone(), format!("{url}/echo"));
        let sent = format!("{i}{sent}");
        tasks.push(tokio::spawn(async move {
            let mut request = HttpRequestMessage::with_uri(HttpMethod::POST, url).unwrap();
            request.version = HttpVersion::VERSION20;
            request.version_policy = HttpVersionPolicy::RequestVersionExact;
            request.content = Some(StringContent::new(sent.clone()).into());
            let mut response = client.send_async(request).await.unwrap();
            assert!(response.content.read_as_string_async().await.unwrap() == sent);
        }));
    }
    for task in tasks {
        timeout(PATIENCE, task).await.unwrap().unwrap();
    }
}

#[tokio::test]
async fn handshakes_time_out_and_plain_text_is_refused() {
    let mut builder = builder();
    let certificate = certificate("localhost");
    builder.web_host().configure_kestrel(move |options| {
        let certificate = certificate.clone();
        options.listen_with(Ipv4Addr::LOCALHOST, 0, |listen| {
            listen.use_https_with(|https| {
                https.server_certificate = Some(certificate);
                https.handshake_timeout = Duration::from_millis(300);
            });
        });
    });
    let app = builder.build().unwrap();
    let url = start(&app).await;
    let started = Instant::now();
    let mut silent = TcpStream::connect(authority(&url)).await.unwrap();
    let mut bytes = Vec::new();
    let _ = timeout(PATIENCE, silent.read_to_end(&mut bytes)).await.expect("the server closes");
    assert!(bytes.is_empty() && started.elapsed() >= Duration::from_millis(290));
    let mut plain = TcpStream::connect(authority(&url)).await.unwrap();
    plain.write_all(b"GET / HTTP/1.1\r\nHost: a\r\n\r\n").await.unwrap();
    let _ = timeout(PATIENCE, plain.read_to_end(&mut bytes)).await.expect("the server closes");
    assert!(!bytes.starts_with(b"HTTP"), "a TLS alert at most");
}

#[tokio::test]
async fn the_configuration_section() {
    let folder = tempfile::tempdir().unwrap();
    let write = |name: &str, text: &str| std::fs::write(folder.path().join(name), text).unwrap();
    let default = pem("localhost");
    write("default.pem", &format!("{}{}", default.certificate, default.key));
    let (www, wildcard) = (pem("www.example.org"), pem("*.example.org"));
    write("www.crt", &www.certificate);
    write("www.key", &www.key);
    write("wildcard.pem", &format!("{}{}", wildcard.key, wildcard.certificate));
    let mut builder = WebApplication::create_builder_with_options(WebApplicationOptions {
        content_root_path: Some(folder.path().to_owned()),
        ..Default::default()
    });
    builder.logging().clear_providers();
    builder.configuration.add_in_memory_collection([
        ("urls", "http://127.0.0.1:1"),
        ("Kestrel:Certificates:Default:Path", "default.pem"),
        ("Kestrel:EndpointDefaults:Protocols", "Http1"),
        ("Kestrel:Endpoints:A:Url", "http://127.0.0.1:0"),
        ("Kestrel:Endpoints:B:Url", "https://127.0.0.1:0"),
        ("Kestrel:Endpoints:C:Url", "https://127.0.0.1:0"),
        ("Kestrel:Endpoints:C:Protocols", "Http1AndHttp2"),
        ("Kestrel:Endpoints:C:SslProtocols:0", "Tls12"),
        ("Kestrel:Endpoints:C:Sni:www.example.org:Certificate:Path", "www.crt"),
        ("Kestrel:Endpoints:C:Sni:www.example.org:Certificate:KeyPath", "www.key"),
        ("Kestrel:Endpoints:C:Sni:www.example.org:SslProtocols:0", "Tls13"),
        ("Kestrel:Endpoints:C:Sni:*.example.org:Certificate:Path", "wildcard.pem"),
        ("Kestrel:Endpoints:C:Sni:*.example.org:Protocols", "Http1"),
        ("Kestrel:Endpoints:C:Sni:localhost:Protocols", "Http2"),
        ("Kestrel:Endpoints:D:Url", "https://127.0.0.1:0"),
        ("Kestrel:Endpoints:D:Protocols", "Http2"),
        ("Kestrel:Endpoints:D:Certificate:Path", "wildcard.pem"),
        ("Kestrel:Endpoints:D:Sni:old.example.org:Protocols", "Http1"),
        ("Kestrel:Endpoints:D:Sni:*:SslProtocols:0", "Tls13"),
    ]);
    builder.web_host().configure_kestrel(|options| {
        options.listen(Ipv4Addr::LOCALHOST, 0);
    });
    let app = builder.build().unwrap();
    app.map_get("/", |context: HttpContext| async move { context.request().protocol() });
    app.start_async().await.unwrap();
    let urls = app.urls().to_vec();
    let schemes: Vec<_> = urls.iter().map(|url| url.split_once("://").unwrap().0).collect();
    assert_eq!(schemes, ["http", "https", "https", "https", "http"]);
    let client = client();
    assert_eq!(get(&client, &urls[0], HttpVersion::VERSION11).await.unwrap(), "HTTP/1.1");
    assert_eq!(get(&client, &urls[1], HttpVersion::VERSION11).await.unwrap(), "HTTP/1.1");
    assert!(get(&client, &urls[1], HttpVersion::VERSION20).await.is_err(), "EndpointDefaults say Http1");

    let certificate = |pem: &Pem| X509Certificate2::create_from_pem(&pem.certificate, &pem.key).unwrap();
    let both: &[_] = &[&rustls::version::TLS12, &rustls::version::TLS13];
    for (host, pem, protocol, version) in [
        ("www.example.org", &www, "h2", rustls::ProtocolVersion::TLSv1_3),
        ("WWW.example.org", &www, "h2", rustls::ProtocolVersion::TLSv1_3),
        ("a.example.org", &wildcard, "http/1.1", rustls::ProtocolVersion::TLSv1_2),
        ("localhost", &default, "h2", rustls::ProtocolVersion::TLSv1_2),
    ] {
        let stream = connect_tls(&urls[2], host, Some(&certificate(pem)), &["h2", "http/1.1"], both).await.unwrap();
        let connection = stream.get_ref().1;
        assert_eq!(connection.alpn_protocol(), Some(protocol.as_bytes()), "{host}");
        assert_eq!(connection.protocol_version(), Some(version), "{host}");
    }
    assert!(connect_tls(&urls[2], "other.org", None, &[], both).await.is_err(), "no such host");
    // Without ALPN, the protocols of the host name count too.
    for (host, answers) in [("old.example.org", true), ("new.example.org", false)] {
        let mut stream = connect_tls(&urls[3], host, Some(&certificate(&wildcard)), &[], both).await.unwrap();
        stream.write_all(b"GET / HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n").await.unwrap();
        let mut text = Vec::new();
        let _ = timeout(PATIENCE, stream.read_to_end(&mut text)).await.expect("the server closes");
        assert_eq!(text.starts_with(b"HTTP/1.1 200"), answers, "{host}");
    }
}

#[tokio::test]
async fn wrong_configuration_fails_the_start() {
    for (settings, expected) in [
        (vec![("Endpoints:A:Protocols", "Http1")], "missing the required 'Url' parameter"),
        (vec![("Endpoints:A:Url", "http://127.0.0.1:0"), ("Endpoints:A:Protocols", "Http9")], "unknown value 'Http9'"),
        (vec![("Endpoints:A:Url", "http://127.0.0.1:0"), ("Endpoints:A:Protocols", "Http3")], "HTTP/3"),
        (vec![("Endpoints:A:Url", "http://127.0.0.1:0"), ("Endpoints:A:Protocols", "None")], "At least one"),
        (
            vec![("Endpoints:A:Url", "http://127.0.0.1:0"), ("Endpoints:A:Certificate:Path", "a.pfx")],
            "HTTPS-only configuration for Certificate",
        ),
        (
            vec![("Endpoints:A:Url", "https://127.0.0.1:0"), ("Endpoints:A:Certificate:Path", "missing.pfx")],
            "Failed to load the certificate",
        ),
        (vec![("Endpoints:A:Url", "https://127.0.0.1:0"), ("Endpoints:A:SslProtocols:0", "Tls11")], "Tls11"),
        (
            vec![
                ("Endpoints:A:Url", "https://127.0.0.1:0"),
                ("Endpoints:A:ClientCertificateMode", "RequireCertificate"),
            ],
            "client certificates are not supported",
        ),
        (
            vec![("Endpoints:A:Url", "https://127.0.0.1:0"), ("Endpoints:A:Certificate:Subject", "localhost")],
            "Certificate stores are not supported",
        ),
        (vec![("Endpoints:A:Url", "https://127.0.0.1:0"), ("Endpoints:A:Sni:*a.org:Protocols", "Http1")], "'*a.org'"),
        (vec![("Endpoints:A:Url", "https://127.0.0.1:0"), ("Endpoints:A:Sni:a:Protocols", "None")], "At least one"),
        (vec![("EndpointDefaults:Protocols", "x")], "unknown value 'x'"),
    ] {
        let mut builder = builder();
        let settings = settings.iter().map(|(key, value)| (format!("Kestrel:{key}"), *value));
        builder.configuration.add_in_memory_collection(settings);
        let error = builder.build().unwrap().start_async().await.unwrap_err();
        assert!(error.message().contains(expected), "{expected}: {error}");
    }
    let mut builder = builder();
    builder.web_host().configure_kestrel(|options| {
        options.limits.http2.max_frame_size = 1;
        options.listen(Ipv4Addr::LOCALHOST, 0);
    });
    let error = builder.build().unwrap().start_async().await.unwrap_err();
    assert!(error.message().contains("16384"), "{error}");
}

#[tokio::test]
async fn a_key_of_another_certificate_fails_the_start() {
    let mut builder = builder();
    builder.web_host().configure_kestrel(|options| {
        let mixed = X509Certificate2::create_from_pem(&pem("a").certificate, &pem("a").key).unwrap();
        options.listen_with(Ipv4Addr::LOCALHOST, 0, |listen| {
            listen.use_https_with_certificate(mixed);
        });
    });
    let error = builder.build().unwrap().start_async().await.unwrap_err();
    assert!(error.message().contains("does not belong"), "{error}");
}

#[tokio::test]
async fn a_selector_can_replace_the_certificate() {
    let certificates = Arc::new([certificate("localhost"), certificate("localhost")]);
    let handshakes = Arc::new(AtomicUsize::new(0));
    let mut builder = builder();
    let (chosen, count) = (certificates.clone(), handshakes.clone());
    builder.web_host().configure_kestrel(move |options| {
        let (chosen, count) = (chosen.clone(), count.clone());
        options.listen_with(Ipv4Addr::LOCALHOST, 0, |listen| {
            listen.use_https_with(|https| {
                https.server_certificate_selector = Some(Arc::new(move |host| {
                    host.filter(|host| *host == "localhost")?;
                    Some(chosen[count.fetch_add(1, Ordering::SeqCst) / 2].clone())
                }));
            });
        });
    });
    let app = builder.build().unwrap();
    let url = start(&app).await;
    let versions: &[_] = &[&rustls::version::TLS13];
    for i in [0, 0, 1, 1] {
        assert!(connect_tls(&url, "localhost", Some(&certificates[i]), &[], versions).await.is_ok());
    }
    assert!(connect_tls(&url, "other", Some(&certificates[0]), &[], versions).await.is_err());
}

#[tokio::test]
async fn http2_without_tls_needs_prior_knowledge() {
    let app = h2c_builder(|_| {}).build().unwrap();
    app.map_get("/", |context: HttpContext| async move {
        let request = context.request();
        format!("{} {}", request.protocol(), request.scheme())
    });
    let url = start(&app).await;
    let client = client();
    assert_eq!(get(&client, &url, HttpVersion::VERSION20).await.unwrap(), "HTTP/2 http");
    assert!(get(&client, &url, HttpVersion::VERSION11).await.is_err());
}

#[tokio::test]
async fn failures_reset_the_request_and_not_the_connection() {
    let app = h2c_builder(|_| {}).build().unwrap();
    app.map_get("/ok", || "ok");
    app.map_get("/early", || async { Err::<String, _>(Exception::invalid_operation("no")) });
    app.map_get("/late", |context: HttpContext| async move {
        context.response().write_async("partial").await?;
        context.response().flush_async().await?;
        Err::<(), _>(Exception::invalid_operation("no"))
    });
    let url = start(&app).await;
    let mut http2 = connect_h2(&url, &h2::client::Builder::new()).await;
    let mut send = |path: &str| http2.requests.send_request(h2_request(&format!("{url}{path}")), true).unwrap().0;
    let (early, late, ok) = (send("/early"), send("/late"), send("/ok"));
    assert_eq!(early.await.unwrap().status(), 500);
    let reason = match late.await {
        Ok(response) => read_all(response.into_body()).await.unwrap_err().reason(),
        Err(error) => error.reason(),
    };
    assert_eq!(reason, Some(Reason::INTERNAL_ERROR));
    let ok = ok.await.unwrap();
    assert_eq!(ok.headers()["server"], "Kestrel");
    assert_eq!(ok.headers()["content-length"], "2");
    assert_eq!(read_all(ok.into_body()).await.unwrap(), b"ok");
}

#[tokio::test]
async fn the_scheme_must_match_the_connection() {
    for allow in [false, true] {
        let app = h2c_builder(move |options| options.allow_alternate_schemes = allow).build().unwrap();
        app.map_get("/", |context: HttpContext| async move { context.request().scheme() });
        let url = start(&app).await;
        let mut http2 = connect_h2(&url, &h2::client::Builder::new()).await;
        let (response, _) = http2.requests.send_request(h2_request("https://a/"), true).unwrap();
        match response.await {
            Ok(response) if allow => assert_eq!(read_all(response.into_body()).await.unwrap(), b"https"),
            Err(error) if !allow => assert_eq!(error.reason(), Some(Reason::PROTOCOL_ERROR)),
            other => panic!("{other:?}"),
        }
    }
}

#[tokio::test]
async fn http2_header_limits() {
    let app = h2c_builder(|_| {}).build().unwrap();
    app.map_get("/", || "ok");
    let url = start(&app).await;
    let mut http2 = connect_h2(&url, &h2::client::Builder::new()).await;
    let mut request = h2_request(&url);
    for i in 0..101 {
        let name = http::HeaderName::try_from(format!("x{i}")).unwrap();
        request.headers_mut().insert(name, http::HeaderValue::from_static("1"));
    }
    let (many, _) = http2.requests.send_request(request, true).unwrap();
    assert_eq!(many.await.unwrap().status(), 431);
    let mut request = h2_request(&url);
    request.headers_mut().insert("x", http::HeaderValue::try_from("a".repeat(50 * 1024)).unwrap());
    let (long, _) = http2.requests.send_request(request, true).unwrap();
    assert!(long.await.map_or(true, |response| response.status() == 431));
}

#[tokio::test]
async fn cookies_arrive_in_one_header() {
    let app = h2c_builder(|_| {}).build().unwrap();
    app.map_get(
        "/",
        |context: HttpContext| async move { context.request().headers().get("Cookie").unwrap_or_default() },
    );
    let url = start(&app).await;
    let mut http2 = connect_h2(&url, &h2::client::Builder::new()).await;
    let mut request = h2_request(&url);
    for cookie in ["a=1", "session=x,y", "b=2; c=3"] {
        request.headers_mut().append("cookie", http::HeaderValue::from_static(cookie));
    }
    let (response, _) = http2.requests.send_request(request, true).unwrap();
    assert_eq!(read_all(response.await.unwrap().into_body()).await.unwrap(), b"a=1; session=x,y; b=2; c=3");
}

/// `Duration::MAX` turns a timeout off.
#[tokio::test]
async fn pings_without_a_time_limit() {
    let app = h2c_builder(|options| {
        options.limits.http2.keep_alive_ping_delay = Duration::from_secs(1);
        options.limits.http2.keep_alive_ping_timeout = Duration::MAX;
    })
    .build()
    .unwrap();
    app.map_get("/", || async {
        sleep(Duration::from_millis(1500)).await;
        "ok"
    });
    let url = start(&app).await;
    let mut http2 = connect_h2(&url, &h2::client::Builder::new()).await;
    let (response, _) = http2.requests.send_request(h2_request(&url), true).unwrap();
    assert_eq!(read_all(response.await.unwrap().into_body()).await.unwrap(), b"ok");
}

#[tokio::test]
async fn a_reset_cancels_request_aborted_and_too_many_are_refused() {
    let app = h2c_builder(|options| options.limits.http2.max_streams_per_connection = 5).build().unwrap();
    let (entered, aborted) = (Arc::new(Notify::new()), Arc::new(AtomicUsize::new(0)));
    let (enter, abort) = (entered.clone(), aborted.clone());
    let release = Arc::new(tokio::sync::Semaphore::new(0));
    let released = release.clone();
    app.run_terminal(move |context| {
        let (enter, abort, released) = (enter.clone(), abort.clone(), released.clone());
        async move {
            enter.notify_one();
            context.request_aborted().when_canceled().await;
            abort.fetch_add(1, Ordering::SeqCst);
            // Work that goes on although the client left.
            let _ = released.acquire().await;
            Ok(())
        }
    });
    let url = start(&app).await;
    let mut http2 = connect_h2(&url, &h2::client::Builder::new()).await;
    for _ in 0..10 {
        let (response, _) = http2.requests.send_request(h2_request(&url), true).unwrap();
        timeout(PATIENCE, async {
            tokio::select! {
                () = entered.notified() => {}
                refused = response => panic!("{refused:?}"),
            }
        })
        .await
        .unwrap();
        // Dropping the response reset the request.
        http2.requests = http2.requests.ready().await.unwrap();
    }
    timeout(PATIENCE, async {
        while aborted.load(Ordering::SeqCst) < 10 {
            sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    let (response, _) = http2.requests.send_request(h2_request(&url), true).unwrap();
    assert_eq!(response.await.unwrap_err().reason(), Some(Reason::ENHANCE_YOUR_CALM));
    release.add_permits(100);
    timeout(PATIENCE, app.stop_async()).await.unwrap().unwrap();
}

#[tokio::test]
async fn idle_http2_connections_are_closed() {
    let app = h2c_builder(|options| options.limits.keep_alive_timeout = Duration::from_millis(400)).build().unwrap();
    app.map_get("/slow", || async {
        sleep(Duration::from_millis(900)).await;
        "done"
    });
    let url = start(&app).await;
    let started = Instant::now();
    let mut http2 = connect_h2(&url, &h2::client::Builder::new()).await;
    let (response, _) = http2.requests.send_request(h2_request(&format!("{url}/slow")), true).unwrap();
    assert_eq!(read_all(response.await.unwrap().into_body()).await.unwrap(), b"done");
    // Told to go away, without an error.
    timeout(PATIENCE, http2.connection).await.unwrap().unwrap().unwrap();
    assert!(started.elapsed() >= Duration::from_millis(1290), "{:?}", started.elapsed());
}

#[tokio::test]
async fn a_client_that_takes_nothing_is_given_up_on() {
    let app = h2c_builder(|options| options.limits.keep_alive_timeout = Duration::from_millis(400)).build().unwrap();
    app.map_get("/", || "x".repeat(1_000_000));
    app.map_get("/parts", |context: HttpContext| async move {
        for _ in 0..2 {
            context.response().write_async("x".repeat(200)).await?;
            context.response().flush_async().await?;
        }
        Ok::<_, Exception>(())
    });
    app.map_get("/busy", || async {
        sleep(PATIENCE * 2).await;
        "done"
    });
    app.map_get("/one-part", || "x".repeat(200));
    app.map_get("/pauses", |context: HttpContext| async move {
        for _ in 0..3 {
            context.response().write_async("x".repeat(10)).await?;
            context.response().flush_async().await?;
            sleep(Duration::from_millis(900)).await;
        }
        Ok::<_, Exception>(())
    });
    app.map_get("/waits", |context: HttpContext| async move {
        context.response().write_async("a").await?;
        context.response().flush_async().await?;
        sleep(Duration::from_millis(1000)).await;
        context.response().write_async("b").await
    });
    let url = start(&app).await;
    // The application may take its time.
    let mut http2 = connect_h2(&url, &h2::client::Builder::new()).await;
    let (response, _) = http2.requests.send_request(h2_request(&format!("{url}/waits")), true).unwrap();
    assert_eq!(read_all(response.await.unwrap().into_body()).await.unwrap(), b"ab");
    // A client that keeps reading, slowly, is fine.
    let (response, _) = http2.requests.send_request(h2_request(&url), true).unwrap();
    let mut body = response.await.unwrap().into_body();
    let mut length = 0;
    while let Some(chunk) = body.data().await {
        let chunk = chunk.unwrap();
        length += chunk.len();
        body.flow_control().release_capacity(chunk.len()).unwrap();
        sleep(Duration::from_millis(15)).await;
    }
    assert_eq!(length, 1_000_000);
    // One that stops is not: it never gives the window back.
    let started = Instant::now();
    let mut http2 = connect_h2(&url, h2::client::Builder::new().initial_window_size(10)).await;
    let (response, _) = http2.requests.send_request(h2_request(&format!("{url}/parts")), true).unwrap();
    let body = response.await.unwrap().into_body();
    let _ = timeout(PATIENCE, http2.connection).await.unwrap();
    assert!(read_all(body).await.is_err(), "the response broke off");
    assert!(started.elapsed() >= Duration::from_millis(1200), "200 bytes have 0.8 seconds more");
    // Nor one that makes room for a single byte, while another request keeps
    // the connection busy.
    let mut http2 = connect_h2(&url, h2::client::Builder::new().initial_window_size(1)).await;
    let (_busy, _) = http2.requests.send_request(h2_request(&format!("{url}/busy")), true).unwrap();
    let (response, _) = http2.requests.send_request(h2_request(&format!("{url}/one-part")), true).unwrap();
    let body = response.await.unwrap().into_body();
    let _ = timeout(PATIENCE, http2.connection).await.expect("the server gives up");
    assert!(read_all(body).await.is_err(), "the response broke off");
    // Also when it stops after the connection's timer has run out.
    let mut http2 = connect_h2(&url, h2::client::Builder::new().initial_window_size(11)).await;
    let (response, _) = http2.requests.send_request(h2_request(&format!("{url}/pauses")), true).unwrap();
    let body = response.await.unwrap().into_body();
    let _ = timeout(PATIENCE, http2.connection).await.expect("the server gives up");
    assert!(read_all(body).await.is_err(), "the response broke off");
}

#[tokio::test]
async fn stopping_finishes_http2_requests() {
    let app = h2c_builder(|_| {}).build().unwrap();
    let entered = Arc::new(Notify::new());
    let enter = entered.clone();
    app.map_get("/", move || {
        let enter = enter.clone();
        async move {
            enter.notify_one();
            sleep(Duration::from_millis(300)).await;
            "finished"
        }
    });
    let url = start(&app).await;
    let mut idle = connect_h2(&url, &h2::client::Builder::new()).await;
    let mut busy = connect_h2(&url, &h2::client::Builder::new()).await;
    let (response, _) = busy.requests.send_request(h2_request(&url), true).unwrap();
    entered.notified().await;
    let stop = tokio::spawn(app.stop_async());
    assert_eq!(read_all(response.await.unwrap().into_body()).await.unwrap(), b"finished");
    timeout(PATIENCE, stop).await.unwrap().unwrap().unwrap();
    assert!(idle.requests.send_request(h2_request(&url), true).is_err());
}

/// A client that never answers doesn't hold up the server for long.
#[tokio::test]
async fn stopping_does_not_wait_for_silent_http2_clients() {
    let app = h2c_builder(|_| {}).build().unwrap();
    let url = start(&app).await;
    let mut silent = TcpStream::connect(authority(&url)).await.unwrap();
    silent.write_all(b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n\0\0\0\x04\0\0\0\0\0").await.unwrap();
    let mut settings = [0; 9];
    silent.read_exact(&mut settings).await.unwrap();
    let started = Instant::now();
    timeout(PATIENCE, app.stop_async()).await.unwrap().unwrap();
    assert!(started.elapsed() < Duration::from_secs(10), "{:?}", started.elapsed());
}
