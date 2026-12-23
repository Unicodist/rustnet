//! End-to-end tests of `HttpClient` over `SocketsHttpHandler`, against
//! servers on 127.0.0.1.
//!
//! Every handler is built with `set_use_proxy(false)` (unless the test is
//! about proxies), so `HTTP_PROXY` in the environment doesn't reroute them.

use bytes::Bytes;
use http_body_util::{BodyExt, Full, StreamBody};
use hyper::body::{Frame, Incoming};
use hyper::service::service_fn;
use hyper::{Request, Response};
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto;
use rustnet_net_http::*;
use rustnet_system::{Exception, ExceptionKind, Version};
use rustnet_threading::CancellationTokenSource;
use rustnet_uri::Uri;
use std::convert::Infallible;
use std::io::Write as _;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

type Body = http_body_util::combinators::BoxBody<Bytes, Infallible>;

fn full(data: impl Into<Bytes>) -> Body {
    Full::new(data.into()).boxed()
}

/// The test server: routes on the path.
async fn route(req: Request<Incoming>) -> Result<Response<Body>, Infallible> {
    let path = req.uri().path().to_owned();
    let query = req.uri().query().unwrap_or("").to_owned();
    let param = |name: &str| {
        query.split('&').find_map(|p| p.strip_prefix(name).and_then(|v| v.strip_prefix('='))).map(str::to_owned)
    };
    let response = Response::builder();
    Ok(match path.as_str() {
        "/echo" | "/redirect-target" => {
            // "{method} {uri} {version}\n{name}: {value}\n...\n\n{body}"
            let mut text = format!("{} {} {:?}\n", req.method(), req.uri(), req.version());
            let mut names: Vec<_> = req.headers().keys().map(|k| k.as_str().to_owned()).collect();
            names.sort();
            names.dedup();
            for name in names {
                for value in req.headers().get_all(&name) {
                    text.push_str(&format!("{name}: {}\n", String::from_utf8_lossy(value.as_bytes())));
                }
            }
            text.push('\n');
            let body = req.into_body().collect().await.unwrap().to_bytes();
            text.push_str(std::str::from_utf8(&body).unwrap());
            response.header("X-Custom", "a").header("X-Custom", "b").body(full(text)).unwrap()
        }
        p if p.starts_with("/status/") => {
            let code: u16 = p["/status/".len()..].parse().unwrap();
            response.status(code).body(full(format!("status {code}"))).unwrap()
        }
        p if p.starts_with("/redirect/") => {
            let code: u16 = p["/redirect/".len()..].parse().unwrap();
            let to = param("to").unwrap_or_else(|| "/redirect-target".into());
            response.status(code).header("Location", to).body(full("")).unwrap()
        }
        "/loop" => response.status(302).header("Location", "/loop").body(full("")).unwrap(),
        "/gzip" => {
            let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
            encoder.write_all(b"hello gzip").unwrap();
            response
                .header("Content-Encoding", "gzip")
                .header("Content-Type", "text/plain")
                .body(full(encoder.finish().unwrap()))
                .unwrap()
        }
        "/deflate" => {
            let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
            encoder.write_all(b"hello deflate").unwrap();
            response.header("Content-Encoding", "deflate").body(full(encoder.finish().unwrap())).unwrap()
        }
        "/deflate-raw" => {
            let mut encoder = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
            encoder.write_all(b"hello raw deflate").unwrap();
            response.header("Content-Encoding", "deflate").body(full(encoder.finish().unwrap())).unwrap()
        }
        "/gzip-padded" => {
            let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
            encoder.write_all(b"padded").unwrap();
            let mut out = encoder.finish().unwrap();
            out.extend([0u8; 4]);
            response.header("Content-Encoding", "gzip").body(full(out)).unwrap()
        }
        "/gzip-empty" => response.status(204).header("Content-Encoding", "gzip").body(full("")).unwrap(),
        "/gzip-multi" => {
            let mut out = Vec::new();
            for part in [&b"first "[..], b"second"] {
                let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
                encoder.write_all(part).unwrap();
                out.extend(encoder.finish().unwrap());
            }
            response.header("Content-Encoding", "gzip").body(full(out)).unwrap()
        }
        "/bad-gzip" => response.header("Content-Encoding", "gzip").body(full("not gzip at all")).unwrap(),
        "/slow" => {
            tokio::time::sleep(Duration::from_secs(10)).await;
            response.body(full("late")).unwrap()
        }
        "/stream" => {
            // First chunk now, the rest after a pause: ResponseHeadersRead
            // must return before the pause ends.
            let (tx, rx) = tokio::sync::mpsc::channel::<Result<Frame<Bytes>, Infallible>>(2);
            tokio::spawn(async move {
                tx.send(Ok(Frame::data(Bytes::from_static(b"first,")))).await.ok();
                tokio::time::sleep(Duration::from_millis(300)).await;
                tx.send(Ok(Frame::data(Bytes::from_static(b"second")))).await.ok();
            });
            let stream = futures_stream(rx);
            response.body(StreamBody::new(stream).boxed()).unwrap()
        }
        "/big" => response.body(full(vec![b'x'; 10_000])).unwrap(),
        "/latin1-cookie" => response
            .header("Set-Cookie", hyper::header::HeaderValue::from_bytes(b"n=\xE9").unwrap())
            .header("Set-Cookie", hyper::header::HeaderValue::from_bytes("u=\u{e9}".as_bytes()).unwrap())
            .body(full(""))
            .unwrap(),
        "/set-cookies" => response
            .header("Set-Cookie", "id=42; Path=/; HttpOnly")
            .header("Set-Cookie", "bad=1; Domain=elsewhere.com")
            .header("Set-Cookie", "scoped=1; Path=/other")
            .header("Set-Cookie", "theme=dark; Expires=Sun, 09 Nov 2098 23:12:40 GMT; Path=/")
            .status(302)
            .header("Location", "/echo")
            .body(full(""))
            .unwrap(),
        "/reason" => {
            let mut res = response.status(418).body(full("")).unwrap();
            res.extensions_mut().insert(hyper::ext::ReasonPhrase::from_static(b"Short And Stout"));
            res
        }
        _ => response.status(404).body(full("not found")).unwrap(),
    })
}

fn futures_stream<T>(rx: tokio::sync::mpsc::Receiver<T>) -> impl futures_core::Stream<Item = T> + Send + Sync + 'static
where
    T: Send + 'static,
{
    struct S<T>(tokio::sync::mpsc::Receiver<T>);
    impl<T> futures_core::Stream for S<T> {
        type Item = T;
        fn poll_next(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Option<T>> {
            self.0.poll_recv(cx)
        }
    }
    S(rx)
}

/// Serves `route` (HTTP/1.1 and h2c prior knowledge) and counts accepted
/// connections.
async fn serve() -> (SocketAddr, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let connections = Arc::new(AtomicUsize::new(0));
    let count = connections.clone();
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else { return };
            count.fetch_add(1, Ordering::SeqCst);
            tokio::spawn(async move {
                auto::Builder::new(TokioExecutor::new())
                    .serve_connection(TokioIo::new(stream), service_fn(route))
                    .await
                    .ok();
            });
        }
    });
    (addr, connections)
}

fn handler() -> SocketsHttpHandler {
    let mut handler = SocketsHttpHandler::new();
    handler.set_use_proxy(false);
    handler
}

fn client() -> HttpClient {
    HttpClient::with_handler(handler())
}

fn url(addr: SocketAddr, path: &str) -> String {
    format!("http://{addr}{path}")
}

fn assert_kind(ex: &Exception, kind: ExceptionKind) {
    assert_eq!(ex.kind(), &kind, "{ex:?}");
}

#[tokio::test]
async fn get_string_and_headers() {
    let (addr, _) = serve().await;
    let client = client();
    let mut response = client.get_async(url(addr, "/echo?x=1")).await.unwrap();
    assert_eq!(response.status_code, HttpStatusCode::OK);
    assert_eq!(response.version, HttpVersion::VERSION11);
    assert_eq!(response.reason_phrase(), Some("OK"));
    assert_eq!(response.headers.get_values("X-Custom").unwrap(), ["a", "b"]);
    assert!(response.content.headers.content_length().is_some());
    let text = response.content.read_as_string_async().await.unwrap();
    assert!(text.starts_with("GET /echo?x=1 HTTP/1.1\n"), "{text}");
    assert!(text.contains(&format!("host: {addr}\n")), "{text}");
    // Default Accept-Encoding comes from automatic_decompression (none by default).
    assert!(!text.contains("accept-encoding"), "{text}");
}

#[tokio::test]
async fn post_sends_content_and_its_headers() {
    let (addr, _) = serve().await;
    let client = client();
    let content = StringContent::with_media_type(r#"{"a":1}"#, "application/json").unwrap();
    let text =
        client.post_async(url(addr, "/echo"), content).await.unwrap().content.read_as_string_async().await.unwrap();
    assert!(text.starts_with("POST /echo HTTP/1.1\n"), "{text}");
    assert!(text.contains("content-type: application/json; charset=utf-8\n"), "{text}");
    assert!(text.contains("content-length: 7\n"), "{text}");
    assert!(text.ends_with("\n\n{\"a\":1}"), "{text}");
}

#[tokio::test]
async fn post_without_content_sends_zero_length() {
    let (addr, _) = serve().await;
    let client = client();
    let request = HttpRequestMessage::with_uri(HttpMethod::POST, url(addr, "/echo")).unwrap();
    let text = client.send_async(request).await.unwrap().content.read_as_string_async().await.unwrap();
    assert!(text.contains("content-length: 0\n"), "{text}");
}

#[tokio::test]
async fn streamed_request_content_is_chunked() {
    let (addr, _) = serve().await;
    let client = client();
    let content = StreamContent::new(&b"streamed body"[..]);
    let text =
        client.put_async(url(addr, "/echo"), content).await.unwrap().content.read_as_string_async().await.unwrap();
    assert!(text.contains("transfer-encoding: chunked\n"), "{text}");
    assert!(text.ends_with("\n\nstreamed body"), "{text}");
}

#[tokio::test]
async fn base_address_and_default_headers() {
    let (addr, _) = serve().await;
    let mut client = client();
    client.set_base_address(Some(Uri::new(&url(addr, "/api/")).unwrap())).unwrap();
    client.default_request_headers().add("X-Default", "1").unwrap();
    client.default_request_headers().add("User-Agent", "rustnet-test/1.0").unwrap();
    // Relative URIs resolve against the base address; the request's own
    // headers win over the defaults.
    let mut request = HttpRequestMessage::with_uri(HttpMethod::GET, "../echo").unwrap();
    request.headers.add("User-Agent", "mine/2.0").unwrap();
    let text = client.send_async(request).await.unwrap().content.read_as_string_async().await.unwrap();
    assert!(text.starts_with("GET /echo HTTP/1.1\n"), "{text}");
    assert!(text.contains("x-default: 1\n"), "{text}");
    assert!(text.contains("user-agent: mine/2.0\n"), "{text}");
    assert!(!text.contains("rustnet-test"), "{text}");
}

#[tokio::test]
async fn relative_uri_without_base_address_fails() {
    let client = client();
    let ex = client.get_async("relative/path").await.unwrap_err();
    assert_kind(&ex, ExceptionKind::InvalidOperationException);
}

#[tokio::test]
async fn request_cannot_be_sent_twice() {
    let (addr, _) = serve().await;
    let client = client();
    let request = HttpRequestMessage::with_uri(HttpMethod::GET, url(addr, "/echo")).unwrap();
    let response = client.send_async(request).await.unwrap();
    let request = response.request_message.unwrap();
    let ex = client.send_async(request).await.unwrap_err();
    assert_kind(&ex, ExceptionKind::InvalidOperationException);
}

#[tokio::test]
async fn error_statuses() {
    let (addr, _) = serve().await;
    let client = client();
    let response = client.get_async(url(addr, "/status/404")).await.unwrap();
    assert_eq!(response.status_code, HttpStatusCode::NOT_FOUND);
    let ex = response.ensure_success_status_code().unwrap_err();
    assert_kind(&ex, ExceptionKind::HttpRequestException);
    assert_eq!(ex.status_code(), Some(HttpStatusCode::NOT_FOUND));

    let ex = client.get_string_async(url(addr, "/status/500")).await.unwrap_err();
    assert_kind(&ex, ExceptionKind::HttpRequestException);
    assert_eq!(ex.status_code(), Some(HttpStatusCode::INTERNAL_SERVER_ERROR));
    assert_eq!(ex.message(), "Response status code does not indicate success: 500 (Internal Server Error).");
}

#[tokio::test]
async fn custom_reason_phrase() {
    let (addr, _) = serve().await;
    let response = client().get_async(url(addr, "/reason")).await.unwrap();
    assert_eq!(response.status_code.value(), 418);
    assert_eq!(response.reason_phrase(), Some("Short And Stout"));
}

#[tokio::test]
async fn helpers_read_bodies() {
    let (addr, _) = serve().await;
    let client = client();
    assert_eq!(client.get_byte_array_async(url(addr, "/big")).await.unwrap().len(), 10_000);
    let mut stream = client.get_stream_async(url(addr, "/big")).await.unwrap();
    let mut read = Vec::new();
    stream.read_to_end(&mut read).await.unwrap();
    assert_eq!(read.len(), 10_000);
}

#[tokio::test]
async fn max_response_content_buffer_size() {
    let (addr, _) = serve().await;
    let mut client = client();
    client.set_max_response_content_buffer_size(100).unwrap();
    let ex = client.get_async(url(addr, "/big")).await.unwrap_err();
    assert_kind(&ex, ExceptionKind::HttpRequestException);
    // ResponseHeadersRead doesn't buffer, so the limit doesn't apply.
    let mut response =
        client.get_with_option_async(url(addr, "/big"), HttpCompletionOption::ResponseHeadersRead).await.unwrap();
    assert_eq!(response.content.read_as_byte_array_async().await.unwrap().len(), 10_000);
}

#[tokio::test]
async fn response_headers_read_streams() {
    let (addr, _) = serve().await;
    let client = client();
    let started = std::time::Instant::now();
    let mut response =
        client.get_with_option_async(url(addr, "/stream"), HttpCompletionOption::ResponseHeadersRead).await.unwrap();
    assert!(started.elapsed() < Duration::from_millis(250));
    assert!(!response.content.is_buffered());
    assert_eq!(response.content.read_as_string_async().await.unwrap(), "first,second");

    // A read canceled part way leaves the content consumed, never a
    // truncated body that looks complete.
    let mut response =
        client.get_with_option_async(url(addr, "/stream"), HttpCompletionOption::ResponseHeadersRead).await.unwrap();
    let cts = CancellationTokenSource::new();
    let token = cts.token();
    let cancel = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(100)).await;
        cts.cancel();
    });
    assert!(response.content.read_as_string_with_token_async(&token).await.is_err());
    cancel.await.unwrap();
    assert_kind(&response.content.read_as_string_async().await.unwrap_err(), ExceptionKind::InvalidOperationException);

    // ResponseContentRead waits for the whole body.
    let mut response = client.get_async(url(addr, "/stream")).await.unwrap();
    assert!(response.content.is_buffered());
    assert_eq!(response.content.read_as_string_async().await.unwrap(), "first,second");
}

// ------------------------------------------------------------- redirects

#[tokio::test]
async fn redirect_post_becomes_get() {
    let (addr, _) = serve().await;
    let client = client();
    for code in [301, 302, 303] {
        let response =
            client.post_async(url(addr, &format!("/redirect/{code}")), StringContent::new("body")).await.unwrap();
        let request = response.request_message.as_ref().unwrap();
        assert_eq!(request.method, HttpMethod::GET, "{code}");
        assert_eq!(request.request_uri.as_ref().unwrap().to_string(), url(addr, "/redirect-target"));
        assert!(request.content.is_none());
        let mut response = response;
        let text = response.content.read_as_string_async().await.unwrap();
        assert!(text.starts_with("GET /redirect-target"), "{code}: {text}");
        assert!(!text.contains("content-type"), "{code}: {text}");
    }
}

#[tokio::test]
async fn redirect_307_and_308_keep_method_and_body() {
    let (addr, _) = serve().await;
    let client = client();
    for code in [307, 308] {
        let mut response =
            client.post_async(url(addr, &format!("/redirect/{code}")), StringContent::new("body")).await.unwrap();
        let text = response.content.read_as_string_async().await.unwrap();
        assert!(text.starts_with("POST /redirect-target"), "{code}: {text}");
        assert!(text.ends_with("\n\nbody"), "{code}: {text}");
    }
}

#[tokio::test]
async fn redirect_307_with_streamed_content_is_returned() {
    let (addr, _) = serve().await;
    let client = client();
    let response = client.post_async(url(addr, "/redirect/307"), StreamContent::new(&b"once"[..])).await.unwrap();
    assert_eq!(response.status_code, HttpStatusCode::TEMPORARY_REDIRECT);
}

#[tokio::test]
async fn redirect_strips_authorization_and_follows_absolute_locations() {
    let (addr, _) = serve().await;
    let (other, _) = serve().await;
    let client = client();
    let target = url(other, "/echo");
    let mut request =
        HttpRequestMessage::with_uri(HttpMethod::GET, url(addr, &format!("/redirect/302?to={target}"))).unwrap();
    request.headers.add("Authorization", "Bearer secret").unwrap();
    request.headers.add("X-Kept", "yes").unwrap();
    let mut response = client.send_async(request).await.unwrap();
    let text = response.content.read_as_string_async().await.unwrap();
    assert!(text.contains(&format!("host: {other}\n")), "{text}");
    assert!(text.contains("x-kept: yes\n"), "{text}");
    assert!(!text.contains("authorization"), "{text}");
}

#[tokio::test]
async fn redirect_limits_and_switch() {
    let (addr, _) = serve().await;
    let mut h = handler();
    h.set_max_automatic_redirections(3).unwrap();
    let client = HttpClient::with_handler(h);
    // Too many redirections: the last 3xx is returned, like .NET.
    let response = client.get_async(url(addr, "/loop")).await.unwrap();
    assert_eq!(response.status_code, HttpStatusCode::FOUND);

    let mut h = handler();
    h.set_allow_auto_redirect(false);
    let response = HttpClient::with_handler(h).get_async(url(addr, "/redirect/301")).await.unwrap();
    assert_eq!(response.status_code, HttpStatusCode::MOVED_PERMANENTLY);
    assert_eq!(response.headers.location().unwrap().to_string(), "/redirect-target");

    let mut h = handler();
    assert_kind(&h.set_max_automatic_redirections(0).unwrap_err(), ExceptionKind::ArgumentOutOfRangeException);
}

// --------------------------------------------------------- decompression

#[tokio::test]
async fn automatic_decompression() {
    let (addr, _) = serve().await;
    let mut handler = handler();
    handler.set_automatic_decompression(DecompressionMethods::ALL);
    let client = HttpClient::with_handler(handler);

    let mut response = client.get_async(url(addr, "/gzip")).await.unwrap();
    assert!(response.content.headers.content_encoding().is_empty());
    assert_eq!(response.content.read_as_string_async().await.unwrap(), "hello gzip");
    assert_eq!(client.get_string_async(url(addr, "/deflate")).await.unwrap(), "hello deflate");

    let text = client.get_string_async(url(addr, "/echo")).await.unwrap();
    assert!(text.contains("accept-encoding: gzip, deflate, br\n"), "{text}");

    // Empty bodies (HEAD, 204) aren't run through the decoder.
    assert_eq!(client.get_string_async(url(addr, "/gzip-empty")).await.unwrap(), "");
    let head = HttpRequestMessage::with_uri(HttpMethod::HEAD, url(addr, "/gzip")).unwrap();
    let mut response = client.send_async(head).await.unwrap();
    assert_eq!(response.content.read_as_string_async().await.unwrap(), "");
    // Raw DEFLATE (no zlib header) is accepted, as in .NET.
    assert_eq!(client.get_string_async(url(addr, "/deflate-raw")).await.unwrap(), "hello raw deflate");
    // Bytes after the last gzip member that aren't another member are ignored.
    assert_eq!(client.get_string_async(url(addr, "/gzip-padded")).await.unwrap(), "padded");
    // Concatenated gzip members decode as one stream.
    assert_eq!(client.get_string_async(url(addr, "/gzip-multi")).await.unwrap(), "first second");

    let ex = client.get_string_async(url(addr, "/bad-gzip")).await.unwrap_err();
    assert_kind(&ex, ExceptionKind::HttpRequestException);
    assert_eq!(ex.message(), "Error while copying content to a stream.");
    assert_eq!(ex.http_request_error(), HttpRequestError::InvalidResponse);
    assert_kind(ex.inner_exception().unwrap(), ExceptionKind::HttpIOException);

    // Without decompression, the body is passed through.
    let mut response = HttpClient::with_handler(self::handler()).get_async(url(addr, "/gzip")).await.unwrap();
    assert_eq!(response.content.headers.get_values("Content-Encoding").unwrap(), ["gzip"]);
    assert_ne!(response.content.read_as_byte_array_async().await.unwrap(), b"hello gzip");
}

// ------------------------------------------------- timeout / cancellation

#[tokio::test]
async fn timeout_throws_task_canceled_with_timeout_inner() {
    let (addr, _) = serve().await;
    let mut client = client();
    client.set_timeout(Duration::from_millis(200)).unwrap();
    let ex = client.get_async(url(addr, "/slow")).await.unwrap_err();
    assert_kind(&ex, ExceptionKind::TaskCanceledException);
    assert_eq!(
        ex.message(),
        "The request was canceled due to the configured HttpClient.Timeout of 0.2 seconds elapsing."
    );
    assert_kind(ex.inner_exception().unwrap(), ExceptionKind::TimeoutException);
}

/// Answers after its token is canceled, recording that it was.
struct WaitsForCancel(Arc<std::sync::atomic::AtomicBool>);

impl HttpMessageHandler for WaitsForCancel {
    fn send_async(&self, _: HttpRequestMessage, token: rustnet_threading::CancellationToken) -> HttpFuture<'_> {
        let flag = self.0.clone();
        // Like a handler that hands the request to another task: dropping
        // this future doesn't stop that task, only the token does.
        tokio::spawn(async move {
            token.when_canceled().await;
            flag.store(true, Ordering::SeqCst);
        });
        Box::pin(std::future::pending())
    }
}

#[tokio::test]
async fn timeout_cancels_the_handler_token() {
    let canceled = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mut client = HttpClient::with_handler(WaitsForCancel(canceled.clone()));
    client.set_timeout(Duration::from_millis(50)).unwrap();
    let ex = client.get_async("http://localhost/").await.unwrap_err();
    assert_kind(&ex, ExceptionKind::TaskCanceledException);
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(canceled.load(Ordering::SeqCst));

    // Dropping the call cancels it too.
    let canceled = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let client = HttpClient::with_handler(WaitsForCancel(canceled.clone()));
    let _ = tokio::time::timeout(Duration::from_millis(50), client.get_async("http://localhost/")).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(canceled.load(Ordering::SeqCst));
}

#[tokio::test]
async fn cancellation_token_cancels() {
    let (addr, _) = serve().await;
    let client = client();
    let cts = CancellationTokenSource::new();
    let token = cts.token();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(100)).await;
        cts.cancel();
    });
    let ex = client.get_with_token_async(url(addr, "/slow"), &token).await.unwrap_err();
    assert_kind(&ex, ExceptionKind::TaskCanceledException);
    assert!(ex.inner_exception().is_none_or(|inner| inner.kind() != &ExceptionKind::TimeoutException));
}

#[tokio::test]
async fn cancel_pending_requests() {
    let (addr, _) = serve().await;
    let client = Arc::new(client());
    let pending = {
        let client = client.clone();
        tokio::spawn(async move { client.get_async(url(addr, "/slow")).await })
    };
    tokio::time::sleep(Duration::from_millis(100)).await;
    client.cancel_pending_requests();
    let ex = pending.await.unwrap().unwrap_err();
    assert_kind(&ex, ExceptionKind::TaskCanceledException);
    // Later requests aren't affected.
    assert_eq!(client.get_string_async(url(addr, "/status/200")).await.unwrap(), "status 200");
}

#[tokio::test]
async fn connection_refused() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);
    let ex = client().get_async(url(addr, "/")).await.unwrap_err();
    assert_kind(&ex, ExceptionKind::HttpRequestException);
    assert_eq!(ex.http_request_error(), HttpRequestError::ConnectionError);
    assert!(ex.message().contains(&addr.to_string()), "{}", ex.message());
}

#[tokio::test]
async fn name_resolution_error() {
    let ex = client().get_async("http://does-not-exist.invalid/").await.unwrap_err();
    assert_kind(&ex, ExceptionKind::HttpRequestException);
    assert_eq!(ex.http_request_error(), HttpRequestError::NameResolutionError);
}

// ---------------------------------------------------- pooling and HTTP/2

#[tokio::test]
async fn connections_are_reused() {
    let (addr, connections) = serve().await;
    let client = client();
    for _ in 0..5 {
        client.get_string_async(url(addr, "/echo")).await.unwrap();
    }
    assert_eq!(connections.load(Ordering::SeqCst), 1);

    let mut handler = handler();
    handler.set_pooled_connection_idle_timeout(Duration::ZERO).unwrap();
    let client = HttpClient::with_handler(handler);
    let (addr, connections) = serve().await;
    for _ in 0..3 {
        client.get_string_async(url(addr, "/echo")).await.unwrap();
    }
    assert_eq!(connections.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn max_connections_per_server() {
    let (addr, connections) = serve().await;
    let mut handler = handler();
    handler.set_max_connections_per_server(1).unwrap();
    let client = Arc::new(HttpClient::with_handler(handler));
    let tasks: Vec<_> = (0..4)
        .map(|_| {
            let client = client.clone();
            tokio::spawn(async move { client.get_string_async(url(addr, "/stream")).await.unwrap() })
        })
        .collect();
    for task in tasks {
        assert_eq!(task.await.unwrap(), "first,second");
    }
    assert_eq!(connections.load(Ordering::SeqCst), 1);
    assert_kind(&client_handler_zero_connections(), ExceptionKind::ArgumentOutOfRangeException);
}

fn client_handler_zero_connections() -> Exception {
    handler().set_max_connections_per_server(0).unwrap_err()
}

#[tokio::test]
async fn http2_prior_knowledge() {
    let (addr, _) = serve().await;
    let mut client = client();
    client.set_default_request_version(HttpVersion::VERSION20);
    client.set_default_version_policy(HttpVersionPolicy::RequestVersionExact);
    let mut response = client.get_async(url(addr, "/echo")).await.unwrap();
    assert_eq!(response.version, HttpVersion::VERSION20);
    let text = response.content.read_as_string_async().await.unwrap();
    assert!(text.starts_with("GET "), "{text}");
    assert!(text.contains("HTTP/2.0\n"), "{text}");

    // With the default RequestVersionOrLower, a cleartext HTTP/2.0 request
    // is sent as HTTP/1.1, as in .NET (h2c needs RequestVersionExact).
    let mut client = self::client();
    client.set_default_request_version(HttpVersion::VERSION20);
    let response = client.get_async(url(addr, "/echo")).await.unwrap();
    assert_eq!(response.version, HttpVersion::VERSION11);
}

#[tokio::test]
async fn http3_is_not_supported() {
    let (addr, _) = serve().await;
    let mut request = HttpRequestMessage::with_uri(HttpMethod::GET, url(addr, "/echo")).unwrap();
    request.version = HttpVersion::VERSION30;
    request.version_policy = HttpVersionPolicy::RequestVersionExact;
    let ex = client().send_async(request).await.unwrap_err();
    assert_kind(&ex, ExceptionKind::HttpRequestException);
}

// ---------------------------------------------------------- pipeline

struct Tag(&'static str, Arc<parking_lot::Mutex<Vec<&'static str>>>);

impl DelegatingHandler for Tag {
    fn send_async<'a>(
        &'a self,
        mut request: HttpRequestMessage,
        cancellation_token: rustnet_threading::CancellationToken,
        inner_handler: &'a dyn HttpMessageHandler,
    ) -> HttpFuture<'a> {
        Box::pin(async move {
            self.1.lock().push(self.0);
            request.headers.add("X-Tag", self.0)?;
            let mut response = inner_handler.send_async(request, cancellation_token).await?;
            response.headers.add("X-Seen-By", self.0)?;
            Ok(response)
        })
    }
}

#[tokio::test]
async fn delegating_handlers_run_in_order() {
    let (addr, _) = serve().await;
    let log = Arc::new(parking_lot::Mutex::new(Vec::new()));
    let pipeline = HttpClientFactory::create_pipeline(
        Arc::new(handler()),
        [Arc::new(Tag("outer", log.clone())) as Arc<dyn DelegatingHandler>, Arc::new(Tag("inner", log.clone()))],
    );
    let client = HttpClient::with_shared_handler(pipeline);
    let mut response = client.get_async(url(addr, "/echo")).await.unwrap();
    assert_eq!(*log.lock(), ["outer", "inner"]);
    assert_eq!(response.headers.get_values("X-Seen-By").unwrap(), ["inner", "outer"]);
    let text = response.content.read_as_string_async().await.unwrap();
    assert!(text.contains("x-tag: outer, inner\n") || text.contains("x-tag: outer\nx-tag: inner\n"), "{text}");
}

#[tokio::test]
async fn invoker_sends_without_client_defaults() {
    let (addr, _) = serve().await;
    let invoker = HttpMessageInvoker::new(handler());
    let request = HttpRequestMessage::with_uri(HttpMethod::GET, url(addr, "/echo")).unwrap();
    let mut response = invoker.send_async(request, rustnet_threading::CancellationToken::none()).await.unwrap();
    assert!(response.content.read_as_string_async().await.unwrap().starts_with("GET /echo"));
}

#[test]
fn works_without_a_tokio_runtime() {
    // The handler runs requests on the threading crate's pool when the
    // caller isn't inside a Tokio runtime.
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (addr, _) = runtime.block_on(serve());
    let client = client();
    let text = rustnet_threading::Task::run(async move { client.get_string_async(url(addr, "/echo")).await })
        .result()
        .unwrap();
    assert!(text.starts_with("GET /echo"), "{text}");
    drop(runtime);
}

// ------------------------------------------------------------ proxies

/// The test server stands in for a forward proxy: it echoes the
/// absolute-form request it is sent.
#[tokio::test]
async fn http_proxy_forwards_absolute_uris() {
    let (proxy_addr, _) = serve().await;
    let mut handler = SocketsHttpHandler::new();
    let mut proxy = WebProxy::new(Uri::new(&format!("http://{proxy_addr}")).unwrap());
    proxy.credentials = Some(NetworkCredential::new("user", "pass"));
    handler.set_proxy(Some(Arc::new(proxy)));
    let client = HttpClient::with_handler(handler);
    let text = client.get_string_async("http://origin.example/echo?q=1").await.unwrap();
    assert!(text.starts_with("GET http://origin.example/echo?q=1 HTTP/1.1\n"), "{text}");
    assert!(text.contains("host: origin.example\n"), "{text}");
    assert!(text.contains("proxy-authorization: Basic dXNlcjpwYXNz\n"), "{text}");
}

#[tokio::test]
async fn proxy_bypass_list() {
    let (addr, _) = serve().await;
    let mut handler = SocketsHttpHandler::new();
    let mut proxy = WebProxy::new(Uri::new("http://127.0.0.1:9").unwrap());
    proxy.bypass_list.push("127.0.0.1".into());
    handler.set_proxy(Some(Arc::new(proxy)));
    let text = HttpClient::with_handler(handler).get_string_async(url(addr, "/echo")).await.unwrap();
    assert!(text.starts_with("GET /echo "), "{text}");
}

fn self_signed() -> (rcgen::CertifiedKey, Arc<rustls::ServerConfig>) {
    let key = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    let der = rustls::pki_types::PrivatePkcs8KeyDer::from(key.key_pair.serialize_der());
    let mut config =
        rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![key.cert.der().clone()], der.into())
            .unwrap();
    config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    (key, Arc::new(config))
}

/// An HTTPS server with a self-signed certificate for "localhost".
async fn serve_tls() -> (SocketAddr, Vec<u8>) {
    let (key, config) = self_signed();
    let acceptor = tokio_rustls::TlsAcceptor::from(config);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else { return };
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                let Ok(tls) = acceptor.accept(stream).await else { return };
                auto::Builder::new(TokioExecutor::new())
                    .serve_connection(TokioIo::new(tls), service_fn(route))
                    .await
                    .ok();
            });
        }
    });
    (addr, key.cert.der().to_vec())
}

#[tokio::test]
async fn https_with_validation_callback() {
    let (addr, der) = serve_tls().await;
    let https = format!("https://localhost:{}/echo", addr.port());

    // Untrusted by default.
    let ex = client().get_async(https.as_str()).await.unwrap_err();
    assert_kind(&ex, ExceptionKind::HttpRequestException);
    assert_eq!(ex.http_request_error(), HttpRequestError::SecureConnectionError);
    assert_eq!(ex.message(), "The SSL connection could not be established, see inner exception.");

    // The callback sees the certificate and the errors, and can accept it.
    let seen = Arc::new(parking_lot::Mutex::new(None));
    let mut handler = handler();
    let record = seen.clone();
    handler.ssl_options().remote_certificate_validation_callback =
        Some(Arc::new(move |cert: &RemoteCertificate<'_>| {
            *record.lock() = Some((cert.host.to_owned(), cert.certificate.to_vec(), cert.ssl_policy_errors));
            true
        }));
    let client = HttpClient::with_handler(handler);
    let mut response = client.get_async(https.as_str()).await.unwrap();
    // An HTTP/1.1 request doesn't offer h2 in ALPN.
    assert_eq!(response.version, HttpVersion::VERSION11);
    assert!(response.content.read_as_string_async().await.unwrap().starts_with("GET /echo"));
    let (host, cert, errors) = seen.lock().clone().unwrap();
    assert_eq!(host, "localhost");
    assert_eq!(cert, der);
    assert_eq!(errors, SslPolicyErrors::REMOTE_CERTIFICATE_CHAIN_ERRORS);

    // Every problem is reported, so a callback that tolerates an untrusted
    // issuer can still refuse a certificate for another host.
    client.get_async(format!("https://127.0.0.1:{}/echo", addr.port())).await.unwrap();
    let (host, _, errors) = seen.lock().clone().unwrap();
    assert_eq!(host, "127.0.0.1");
    assert_eq!(
        errors,
        SslPolicyErrors::REMOTE_CERTIFICATE_CHAIN_ERRORS | SslPolicyErrors::REMOTE_CERTIFICATE_NAME_MISMATCH
    );

    // HTTP/2 over TLS via ALPN.
    let mut handler = HttpClientHandler::new();
    handler.set_use_proxy(false);
    handler.set_server_certificate_custom_validation_callback(Some(
        HttpClientHandler::dangerous_accept_any_server_certificate_validator(),
    ));
    let mut client = HttpClient::with_handler(handler.into_inner());
    client.set_default_request_version(HttpVersion::VERSION20);
    let response = client.get_async(https.as_str()).await.unwrap();
    assert_eq!(response.version, HttpVersion::VERSION20);

    // A callback that refuses fails the request.
    let ex = HttpClient::with_handler(handler_refusing()).get_async(https.as_str()).await.unwrap_err();
    assert_eq!(ex.http_request_error(), HttpRequestError::SecureConnectionError);
}

fn handler_refusing() -> SocketsHttpHandler {
    let mut handler = handler();
    handler.ssl_options().remote_certificate_validation_callback = Some(Arc::new(|_: &RemoteCertificate<'_>| false));
    handler
}

/// A CONNECT proxy that checks Proxy-Authorization and tunnels to `target`.
async fn serve_connect_proxy(target: SocketAddr) -> (SocketAddr, Arc<parking_lot::Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen = Arc::new(parking_lot::Mutex::new(Vec::new()));
    let log = seen.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut client, _)) = listener.accept().await else { return };
            let log = log.clone();
            tokio::spawn(async move {
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") {
                    if client.read(&mut byte).await.unwrap_or(0) == 0 {
                        return;
                    }
                    head.push(byte[0]);
                }
                let head = String::from_utf8(head).unwrap();
                log.lock().push(head.clone());
                if !head.to_ascii_lowercase().contains("proxy-authorization: basic dxnlcjpwyxnz") {
                    client
                        .write_all(b"HTTP/1.1 407 Proxy Authentication Required\r\nContent-Length: 0\r\n\r\n")
                        .await
                        .ok();
                    return;
                }
                let mut upstream = TcpStream::connect(target).await.unwrap();
                client.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n").await.unwrap();
                tokio::io::copy_bidirectional(&mut client, &mut upstream).await.ok();
            });
        }
    });
    (addr, seen)
}

#[tokio::test]
async fn https_through_connect_tunnel() {
    let (tls_addr, _) = serve_tls().await;
    let (proxy_addr, seen) = serve_connect_proxy(tls_addr).await;
    let https = format!("https://localhost:{}/echo", tls_addr.port());

    let mut h = handler();
    h.set_use_proxy(true);
    h.ssl_options().remote_certificate_validation_callback =
        Some(SslClientAuthenticationOptions::dangerous_accept_any_server_certificate_validator());
    let mut proxy = WebProxy::new(Uri::new(&format!("http://{proxy_addr}")).unwrap());
    proxy.credentials = Some(NetworkCredential::new("user", "pass"));
    h.set_proxy(Some(Arc::new(proxy)));
    let text = HttpClient::with_handler(h).get_string_async(https.as_str()).await.unwrap();
    assert!(text.starts_with("GET /echo HTTP/1.1\n"), "{text}");
    // The proxy only saw the CONNECT; the request itself was encrypted.
    let seen = seen.lock().clone();
    assert_eq!(seen.len(), 1);
    assert!(seen[0].starts_with(&format!("CONNECT localhost:{} HTTP/1.1\r\n", tls_addr.port())), "{}", seen[0]);

    // Wrong credentials: the tunnel fails with ProxyTunnelError.
    let mut h = handler();
    h.set_use_proxy(true);
    h.set_proxy(Some(Arc::new(WebProxy::new(Uri::new(&format!("http://{proxy_addr}")).unwrap()))));
    let ex = HttpClient::with_handler(h).get_async(https.as_str()).await.unwrap_err();
    assert_kind(&ex, ExceptionKind::HttpRequestException);
    assert_eq!(ex.http_request_error(), HttpRequestError::ProxyTunnelError);
}

// ------------------------------------------------------- misc behaviour

#[tokio::test]
async fn client_property_validation() {
    let mut client = client();
    assert_eq!(client.timeout(), rustnet_system::TimeSpan::from_seconds(100.0).unwrap());
    assert_kind(&client.set_timeout(Duration::ZERO).unwrap_err(), ExceptionKind::ArgumentOutOfRangeException);
    assert_kind(
        &client.set_base_address(Some(Uri::new("file:///x").unwrap())).unwrap_err(),
        ExceptionKind::ArgumentException,
    );
    client.set_timeout(rustnet_threading::Timeout::INFINITE_TIME_SPAN).unwrap();
    assert_eq!(client.timeout(), rustnet_threading::Timeout::INFINITE_TIME_SPAN);
    assert_kind(
        &client.set_max_response_content_buffer_size(0).unwrap_err(),
        ExceptionKind::ArgumentOutOfRangeException,
    );
}

#[tokio::test]
async fn default_version_is_http11() {
    let client = client();
    assert_eq!(client.default_request_version(), Version::from_major_minor(1, 1));
    assert_eq!(client.default_version_policy(), HttpVersionPolicy::RequestVersionOrLower);
}

#[test]
fn proxies_resolve_and_bypass() {
    let mut proxy = WebProxy::new(Uri::new("http://proxy.local:3128").unwrap());
    proxy.bypass_list.push("*.corp.example".into());
    proxy.bypass_proxy_on_local = true;
    assert!(proxy.is_bypassed(&Uri::new("https://git.corp.example/").unwrap()));
    assert!(proxy.is_bypassed(&Uri::new("http://intranet/").unwrap()));
    assert!(!proxy.is_bypassed(&Uri::new("https://example.com/").unwrap()));
    // IP addresses are local only if loopback.
    assert!(!proxy.is_bypassed(&Uri::new("http://[2001:db8::10]/").unwrap()));
    assert!(!proxy.is_bypassed(&Uri::new("http://10.0.0.1/").unwrap()));
    assert!(proxy.is_bypassed(&Uri::new("http://[::1]/").unwrap()));
    // Suffixes are compared by bytes, so non-ASCII hosts can't split a
    // character.
    proxy.bypass_list.push("[2001:db8::20]".into());
    proxy.bypass_list.push("[2001:db8::30]:8080".into());
    assert!(proxy.is_bypassed(&Uri::new("http://[2001:db8::20]/").unwrap()));
    assert!(proxy.is_bypassed(&Uri::new("http://[2001:db8::30]:8080/").unwrap()));
    assert!(!proxy.is_bypassed(&Uri::new("http://[2001:db8::30]:9090/").unwrap()));
    assert_eq!(WebProxy::with_host_port("::1", 3128).unwrap().address.unwrap().to_string(), "http://[::1]:3128/");
    proxy.bypass_list.push("*.xcher.de".into());
    assert!(!proxy.is_bypassed(&Uri::new("http://b\u{fc}cher.de/").unwrap()));
}

#[tokio::test]
async fn cookies_are_stored_and_sent_back() {
    let (addr, _) = serve().await;
    let handler = handler();
    let cookies = handler.cookie_container().clone();
    let client = HttpClient::with_handler(handler);
    // Set by the redirect itself, so its target already gets them.
    let text = client.get_string_async(url(addr, "/set-cookies")).await.unwrap();
    assert!(text.starts_with("GET /echo "), "{text}");
    assert!(text.contains("cookie: id=42; theme=dark\n"), "{text}");
    assert_eq!(cookies.count(), 3);
    let site = Uri::new(&url(addr, "/other")).unwrap();
    assert_eq!(cookies.get_cookie_header(&site).unwrap(), "scoped=1; id=42; theme=dark");

    // The request's own cookies come first, on one line.
    let mut request = HttpRequestMessage::with_uri(HttpMethod::GET, url(addr, "/echo")).unwrap();
    request.headers.add("Cookie", "mine=1").unwrap();
    let text = client.send_async(request).await.unwrap().content.read_as_string_async().await.unwrap();
    assert!(text.contains("cookie: mine=1; id=42; theme=dark\n"), "{text}");
}

#[tokio::test]
async fn cookie_containers_are_shared_or_off() {
    let (addr, _) = serve().await;
    let cookies = Arc::new(CookieContainer::new());
    cookies.add(Cookie::with_domain("preset", "1", "/", "127.0.0.1").unwrap()).unwrap();
    for _ in 0..2 {
        let mut handler = handler();
        handler.set_cookie_container(cookies.clone());
        let text = HttpClient::with_handler(handler).get_string_async(url(addr, "/echo")).await.unwrap();
        assert!(text.contains("cookie: preset=1\n"), "{text}");
    }

    let mut handler = handler();
    assert!(handler.use_cookies());
    handler.set_use_cookies(false);
    handler.set_cookie_container(cookies.clone());
    let client = HttpClient::with_handler(handler);
    let text = client.get_string_async(url(addr, "/set-cookies")).await.unwrap();
    assert!(!text.contains("cookie:"), "{text}");
    assert_eq!(cookies.count(), 1);
}

#[tokio::test]
async fn cookies_may_have_any_character() {
    let (addr, _) = serve().await;
    let client = client();
    client.get_async(url(addr, "/latin1-cookie")).await.unwrap();
    let mut request = HttpRequestMessage::with_uri(HttpMethod::GET, url(addr, "/echo")).unwrap();
    request.headers.add("Cookie", "mine=\u{fc}").unwrap();
    let text = client.send_async(request).await.unwrap().content.read_as_string_async().await.unwrap();
    assert!(text.contains("cookie: mine=\u{fc}; n=\u{e9}; u=\u{e9}\n"), "{text}");
}

#[tokio::test]
async fn own_cookies_stay_on_their_host() {
    let (addr, _) = serve().await;
    let client = client();
    for (to, kept) in [("/echo".to_owned(), true), (format!("http://localhost:{}/echo", addr.port()), false)] {
        let from = url(addr, &format!("/redirect/302?to={to}"));
        let mut request = HttpRequestMessage::with_uri(HttpMethod::GET, from).unwrap();
        request.headers.add("Cookie", "secret=1").unwrap();
        let text = client.send_async(request).await.unwrap().content.read_as_string_async().await.unwrap();
        assert!(text.starts_with("GET /echo "), "{text}");
        assert_eq!(text.contains("secret=1"), kept, "{text}");
    }
}
