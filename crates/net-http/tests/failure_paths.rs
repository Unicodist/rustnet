//! Failure paths of `HttpClient` against raw servers on 127.0.0.1: what
//! goes to a proxy and what to the origin, broken and oversized responses,
//! and what `Debug` output shows.

use bytes::Bytes;
use rustnet_net_http::*;
use rustnet_system::{Exception, ExceptionKind, Result};
use rustnet_uri::Uri;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

type Log = Arc<parking_lot::Mutex<Vec<String>>>;

/// Answers every request on every connection with `response`, logging the
/// request heads. Closes after each response unless `keep_alive`.
async fn serve_raw(response: impl Into<Vec<u8>>, keep_alive: bool) -> (SocketAddr, Log) {
    serve_raw_on(TcpListener::bind("127.0.0.1:0").await.unwrap(), response.into(), keep_alive)
}

fn serve_raw_on(listener: TcpListener, response: Vec<u8>, keep_alive: bool) -> (SocketAddr, Log) {
    let addr = listener.local_addr().unwrap();
    let log = Log::default();
    let seen = log.clone();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let (seen, response) = (seen.clone(), response.clone());
            tokio::spawn(async move {
                loop {
                    let mut head = Vec::new();
                    while !head.ends_with(b"\r\n\r\n") {
                        match stream.read_u8().await {
                            Ok(b) => head.push(b),
                            Err(_) => return,
                        }
                    }
                    seen.lock().push(String::from_utf8(head).unwrap());
                    stream.write_all(&response).await.ok();
                    if !keep_alive {
                        stream.shutdown().await.ok();
                        return;
                    }
                }
            });
        }
    });
    (addr, log)
}

const OK: &str = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok";

fn direct() -> SocketsHttpHandler {
    let mut handler = SocketsHttpHandler::new();
    handler.set_use_proxy(false);
    handler
}

fn client() -> HttpClient {
    HttpClient::with_handler(direct())
}

fn url(addr: SocketAddr) -> String {
    format!("http://{addr}/")
}

// ------------------------------------------------------------ proxies

/// Answers each `get_proxy` call with the next of `answers` (then the last).
struct Changing {
    proxy: Uri,
    answers: Vec<bool>,
    calls: AtomicUsize,
}

impl IWebProxy for Changing {
    fn get_proxy(&self, _: &Uri) -> Option<Uri> {
        let call = self.calls.fetch_add(1, Ordering::SeqCst);
        self.answers[call.min(self.answers.len() - 1)].then(|| self.proxy.clone())
    }

    fn credentials(&self) -> Option<NetworkCredential> {
        Some(NetworkCredential::new("user", "pass"))
    }
}

fn through(proxy: SocketAddr, answers: &[bool]) -> HttpClient {
    let mut handler = SocketsHttpHandler::new();
    handler.set_proxy(Some(Arc::new(Changing {
        proxy: Uri::new(&url(proxy)).unwrap(),
        answers: answers.to_vec(),
        calls: AtomicUsize::new(0),
    })));
    HttpClient::with_handler(handler)
}

fn has_credentials(head: &str) -> bool {
    head.to_ascii_lowercase().contains("proxy-authorization")
}

#[tokio::test]
async fn proxy_credentials_only_go_where_the_proxy_decision_sent_them() {
    let (proxy, at_proxy) = serve_raw(OK, true).await;
    let (origin, at_origin) = serve_raw(OK, true).await;

    // The proxy is asked once per request: one that changes its mind while a
    // request is sent can't separate the credentials from the connection.
    through(proxy, &[true, false]).get_async(url(origin)).await.unwrap();
    assert_eq!(at_origin.lock().len(), 0, "{at_origin:?}");
    assert_eq!(at_proxy.lock().len(), 1);
    assert!(has_credentials(&at_proxy.lock()[0]));
    assert!(at_proxy.lock()[0].starts_with(&format!("GET http://{origin}/ HTTP/1.1\r\n")), "{at_proxy:?}");
    at_proxy.lock().clear();

    // Nor is a pooled direct connection used for a proxied request, or the
    // other way round.
    let client = through(proxy, &[false, true, false, true]);
    for _ in 0..4 {
        client.get_async(url(origin)).await.unwrap();
    }
    assert_eq!(at_origin.lock().len(), 2);
    assert!(!at_origin.lock().iter().any(|h| has_credentials(h)), "{at_origin:?}");
    assert_eq!(at_proxy.lock().len(), 2);
    assert!(at_proxy.lock().iter().all(|h| has_credentials(h)));
}

// ------------------------------------------------------ response limits

#[tokio::test]
async fn head_is_not_limited_by_the_buffer_size() {
    let (addr, _) = serve_raw("HTTP/1.1 200 OK\r\nContent-Length: 5000\r\n\r\n", true).await;
    let mut handler = direct();
    handler.set_max_connections_per_server(1).unwrap();
    let mut client = HttpClient::with_handler(handler);
    client.set_max_response_content_buffer_size(100).unwrap();
    client.set_timeout(Duration::from_secs(10)).unwrap();
    let head = || HttpRequestMessage::with_uri(HttpMethod::HEAD, url(addr)).unwrap();
    let mut first = client.send_async(head()).await.unwrap();
    assert_eq!(first.content.headers.content_length(), Some(5000));
    // The response without a body doesn't hold on to its connection.
    client.send_async(head()).await.unwrap();
    assert_eq!(first.content.read_as_string_async().await.unwrap(), "");
    // Other methods are still limited.
    let ex = client.get_async(url(addr)).await.unwrap_err();
    assert_eq!(ex.http_request_error(), HttpRequestError::ConfigurationLimitExceeded);
}

#[tokio::test]
async fn many_response_headers() {
    let many = |count: usize| {
        let mut response = String::from("HTTP/1.1 200 OK\r\nContent-Length: 2\r\n");
        for i in 0..count {
            response.push_str(&format!("X-{i}: {i}\r\n"));
        }
        response + "\r\nok"
    };
    let (addr, _) = serve_raw(many(900), true).await;
    let response = client().get_async(url(addr)).await.unwrap();
    assert_eq!(response.headers.get_values("X-899").unwrap(), ["899"]);

    let (addr, _) = serve_raw(many(5000), true).await;
    let ex = client().get_async(url(addr)).await.unwrap_err();
    assert_eq!(ex.http_request_error(), HttpRequestError::ConfigurationLimitExceeded, "{ex:?}");
}

#[tokio::test]
async fn oversized_response_headers() {
    // Just over the limit, far over it, and over a small one.
    for (size, limit) in [(65, 64), (500, 64), (2, 1)] {
        let big = format!("HTTP/1.1 200 OK\r\nX-Big: {}\r\nContent-Length: 0\r\n\r\n", "x".repeat(size * 1024));
        let (addr, _) = serve_raw(big, true).await;
        let mut handler = direct();
        handler.set_max_response_headers_length(limit).unwrap();
        let ex = HttpClient::with_handler(handler).get_async(url(addr)).await.unwrap_err();
        assert_eq!(ex.kind(), &ExceptionKind::HttpRequestException);
        assert_eq!(ex.http_request_error(), HttpRequestError::ConfigurationLimitExceeded, "{ex:?}");
        // Raising the limit lets it through.
        let mut handler = direct();
        handler.set_max_response_headers_length(size + 1).unwrap();
        HttpClient::with_handler(handler).get_async(url(addr)).await.unwrap();
    }
    // Malformed ones are still InvalidResponse.
    let (addr, _) = serve_raw("HTTP/1.1 200 OK\r\nbad header\r\n\r\n", true).await;
    let ex = client().get_async(url(addr)).await.unwrap_err();
    assert_eq!(ex.http_request_error(), HttpRequestError::InvalidResponse, "{ex:?}");
}

#[tokio::test]
async fn truncated_bodies_are_response_ended() {
    // A gzip header, then nothing.
    let gzip = [
        &b"HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nContent-Length: 50\r\n\r\n"[..],
        &[0x1F, 0x8B, 8, 0, 0, 0, 0, 0, 0, 3],
    ]
    .concat();
    for response in [
        b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nshort".to_vec(),
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nshort\r\n".to_vec(),
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n9\r\nshort".to_vec(),
        gzip,
    ] {
        let (addr, _) = serve_raw(response.clone(), false).await;
        let mut handler = direct();
        handler.set_automatic_decompression(DecompressionMethods::ALL);
        let ex = HttpClient::with_handler(handler).get_async(url(addr)).await.unwrap_err();
        let case = String::from_utf8_lossy(&response).into_owned();
        assert_eq!(ex.kind(), &ExceptionKind::HttpRequestException, "{case}: {ex:?}");
        assert_eq!(ex.http_request_error(), HttpRequestError::ResponseEnded, "{case}: {ex:?}");
        assert_eq!(ex.inner_exception().unwrap().kind(), &ExceptionKind::HttpIOException, "{case}: {ex:?}");
    }
}

#[tokio::test]
async fn a_huge_content_length_is_not_allocated() {
    let (addr, _) = serve_raw(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\nab", i64::MAX), false).await;
    let mut response =
        client().get_with_option_async(url(addr), HttpCompletionOption::ResponseHeadersRead).await.unwrap();
    let ex = response.content.read_as_string_async().await.unwrap_err();
    assert_eq!(ex.http_request_error(), HttpRequestError::ResponseEnded, "{ex:?}");
    // The failed read used the content up: no truncated body on a retry.
    let ex = response.content.read_as_string_async().await.unwrap_err();
    assert_eq!(ex.kind(), &ExceptionKind::InvalidOperationException);
}

#[tokio::test]
async fn connection_limits_cover_uploads_but_not_empty_responses() {
    // The server answers at once, while the request body is still coming.
    let (addr, log) = serve_raw("HTTP/1.1 204 No Content\r\n\r\n", true).await;
    let mut handler = direct();
    handler.set_max_connections_per_server(1).unwrap();
    let mut client = HttpClient::with_handler(handler);
    client.set_timeout(Duration::from_secs(20)).unwrap();
    let (tx, rx) = tokio::sync::mpsc::channel(1);
    let _response = client.post_async(url(addr), StreamContent::from_stream(Receiver(rx))).await.unwrap();
    let second = client.get_async(url(addr));
    tokio::pin!(second);
    assert!(tokio::time::timeout(Duration::from_millis(200), &mut second).await.is_err(), "over the limit");
    assert_eq!(log.lock().len(), 1);
    // The upload ends: the next request may go, although the first response
    // is still held.
    drop(tx);
    second.await.unwrap();
}

struct Receiver(tokio::sync::mpsc::Receiver<Result<Bytes>>);

impl futures_core::Stream for Receiver {
    type Item = Result<Bytes>;
    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<Bytes>>> {
        self.0.poll_recv(cx)
    }
}

// ------------------------------------------------------- request bodies

/// One chunk, then `error`.
struct Failing(Option<Bytes>, Option<Exception>);

impl futures_core::Stream for Failing {
    type Item = Result<Bytes>;
    fn poll_next(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Option<Result<Bytes>>> {
        Poll::Ready(self.0.take().map(Ok).or_else(|| self.1.take().map(Err)))
    }
}

#[tokio::test]
async fn a_failing_request_body_reports_its_own_exception() {
    let h2 = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let h2_addr = h2.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((stream, _)) = h2.accept().await {
            let service = hyper::service::service_fn(|req: hyper::Request<hyper::body::Incoming>| async move {
                http_body_util::BodyExt::collect(req.into_body()).await?;
                Ok::<_, hyper::Error>(hyper::Response::new(http_body_util::Empty::<Bytes>::new()))
            });
            tokio::spawn(
                hyper::server::conn::http2::Builder::new(hyper_util::rt::TokioExecutor::new())
                    .serve_connection(hyper_util::rt::TokioIo::new(stream), service),
            );
        }
    });
    let h1_addr = {
        // Reads forever, never answers.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                tokio::spawn(async move { tokio::io::copy(&mut stream, &mut tokio::io::sink()).await });
            }
        });
        addr
    };
    for (addr, version) in [(h1_addr, HttpVersion::VERSION11), (h2_addr, HttpVersion::VERSION20)] {
        let send = |error: Exception| async move {
            let mut request = HttpRequestMessage::with_uri(HttpMethod::POST, url(addr)).unwrap();
            request.version = version;
            request.version_policy = HttpVersionPolicy::RequestVersionExact;
            request.content =
                Some(StreamContent::from_stream(Failing(Some(Bytes::from_static(b"part")), Some(error))).into());
            client().send_async(request).await.unwrap_err()
        };
        // Exceptions pass through as they are, except that I/O ones are
        // wrapped, as in .NET.
        let error = Exception::invalid_operation("no more rows");
        assert_eq!(send(error.clone()).await, error, "HTTP/{version}");
        let error = Exception::io("disk failure");
        let ex = send(error.clone()).await;
        assert_eq!(ex.kind(), &ExceptionKind::HttpRequestException, "HTTP/{version}: {ex:?}");
        assert_eq!(ex.message(), "Error while copying content to a stream.");
        assert_eq!(ex.inner_exception(), Some(&error));
    }
}

// --------------------------------------------------------------- hosts

#[tokio::test]
async fn ipv6_zone_ids_are_used_to_connect() {
    // The zone reaches the resolver, which doesn't know this one.
    for uri in ["http://[fe80::1%nosuchzone]:8080/", "http://[fe80::1%25nosuchzone]:8080/"] {
        let ex = client().get_async(uri).await.unwrap_err();
        assert!(ex.message().contains("fe80::1%nosuchzone"), "{ex:?}");
    }
}

/// Skipped without IPv6.
#[tokio::test]
async fn ipv6_zone_ids_are_not_sent() {
    let Ok(listener) = TcpListener::bind("[::1]:0").await else { return };
    let (addr, log) = serve_raw_on(listener, OK.into(), true);
    client().get_async(format!("http://[::1%lo]:{}/", addr.port())).await.unwrap();
    let head = log.lock()[0].to_ascii_lowercase();
    assert!(head.contains(&format!("host: [::1]:{}\r\n", addr.port())), "{head}");
}

// ------------------------------------------------------------- headers

#[tokio::test]
async fn repeated_values_are_joined_into_one_line() {
    let (addr, log) = serve_raw(OK, true).await;
    let mut request = HttpRequestMessage::with_uri(HttpMethod::GET, url(addr)).unwrap();
    request.headers.add("User-Agent", "app/1.0").unwrap();
    request.headers.add("User-Agent", "(test)").unwrap();
    request.headers.add("Cookie", "a=1").unwrap();
    request.headers.add("Cookie", "b=2").unwrap();
    client().send_async(request).await.unwrap();
    let head = log.lock()[0].to_ascii_lowercase();
    assert!(head.contains("user-agent: app/1.0 (test)\r\n"), "{head}");
    assert!(head.contains("cookie: a=1; b=2\r\n"), "{head}");
}

#[test]
fn debug_output_has_no_secrets() {
    let proxy = WebProxy::new(Uri::new("http://puser:s3cret@proxy.local:3128").unwrap());
    let text = format!("{proxy:?}");
    assert!(!text.contains("s3cret"), "{text}");
    assert!(text.contains("proxy.local:3128"), "{text}");

    let mut client = client();
    client.set_base_address(Some(Uri::new("https://buser:s3cret@api.example/v1/").unwrap())).unwrap();
    client.default_request_headers().add("Authorization", "Bearer s3cret").unwrap();
    client.default_request_headers().add("X-Api-Key", "s3cret").unwrap();
    let text = format!("{client:?}");
    assert!(!text.contains("s3cret"), "{text}");
    assert!(text.contains("api.example/v1/") && text.contains("x-api-key"), "{text}");

    let mut request = HttpRequestMessage::with_uri(HttpMethod::GET, "https://buser:s3cret@api.example/").unwrap();
    request.headers.add("Authorization", "Bearer s3cret").unwrap();
    request.headers.add("Proxy-Authorization", "Basic s3cret").unwrap();
    request.headers.add("Cookie", "id=s3cret").unwrap();
    request.headers.add("Accept", "text/plain").unwrap();
    request.headers.add("X-Api-Key", "s3cret").unwrap();
    let text = format!("{request:?} {:?}", request.headers.authorization());
    assert!(!text.contains("s3cret"), "{text}");
    assert!(text.contains("Authorization") && text.contains("text/plain"), "{text}");

    let mut response = HttpResponseMessage::new();
    response.headers.add("Set-Cookie", "id=s3cret").unwrap();
    let text = format!("{response:?}");
    assert!(!text.contains("s3cret"), "{text}");
}
