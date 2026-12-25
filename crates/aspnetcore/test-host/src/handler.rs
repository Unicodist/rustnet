//! `ClientHandler`

use crate::body::{RequestStream, ResponseStream};
use crate::server::Shared;
use http::header::{CONTENT_LENGTH, HOST, HeaderValue, TRANSFER_ENCODING};
use rustnet_aspnetcore_http::{ConnectionInfo, HttpContext, PathString, RequestBody};
use rustnet_net_http::{HttpFuture, HttpMessageHandler, HttpMethod, HttpRequestMessage, HttpResponseMessage};
use rustnet_system::{Exception, Result, Version};
use rustnet_threading::CancellationToken;
use rustnet_uri::Uri;
use std::fmt;
use std::sync::Arc;

type Configure = Arc<dyn Fn(&HttpContext) + Send + Sync>;

/// `ClientHandler`: an [`HttpMessageHandler`] that sends requests to a
/// [`TestServer`](crate::TestServer), for an `HttpClient` with handlers of
/// its own. From [`TestServer::create_handler`](crate::TestServer::create_handler).
///
/// Every request goes to the application, whatever the host in its URI.
#[derive(Clone)]
pub struct ClientHandler {
    shared: Arc<Shared>,
    path_base: PathString,
    configure: Option<Configure>,
}

impl ClientHandler {
    pub(crate) fn new(shared: Arc<Shared>, path_base: PathString, configure: Option<Configure>) -> Self {
        Self { shared, path_base, configure }
    }

    async fn send(&self, mut message: HttpRequestMessage) -> Result<HttpResponseMessage> {
        let running = self.shared.running()?;
        let uri = message.request_uri.clone().filter(Uri::is_absolute_uri).ok_or_else(|| {
            Exception::invalid_operation(
                "An invalid request URI was provided. The request URI must be an absolute URI.",
            )
        })?;
        let request = to_request(&mut message, &uri).await?;
        let context = running.create_context(request);
        set_scheme(&context, uri.scheme()?);
        mount(&context, &self.path_base);
        if let Some(configure) = &self.configure {
            configure(&context);
        }
        let response = running.send(context).await?;
        let mut response = to_message(response, &message);
        response.version = message.version;
        response.request_message = Some(message);
        Ok(response)
    }
}

impl HttpMessageHandler for ClientHandler {
    fn send_async(&self, request: HttpRequestMessage, cancellation_token: CancellationToken) -> HttpFuture<'_> {
        Box::pin(async move {
            cancellation_token.throw_if_cancellation_requested()?;
            tokio::select! {
                biased;
                response = self.send(request) => response,
                // Dropping `send` aborts the request.
                () = cancellation_token.when_canceled() => Err(Exception::task_canceled()),
            }
        })
    }
}

impl fmt::Debug for ClientHandler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ClientHandler").field("path_base", &self.path_base).finish_non_exhaustive()
    }
}

/// Makes the request look as if it arrived over `scheme`.
pub(crate) fn set_scheme(context: &HttpContext, scheme: &str) {
    context.request().set_scheme(scheme);
    if scheme == "https" {
        context.set_connection(ConnectionInfo { is_https: true, ..ConnectionInfo::clone(&context.connection()) });
    }
}

/// Moves the start of the path that the application is mounted at to
/// `PathBase`.
pub(crate) fn mount(context: &HttpContext, path_base: &PathString) {
    let request = context.request();
    if !path_base.has_value() {
        return;
    }
    if let Some(remaining) = request.path().starts_with_segments(path_base) {
        request.set_path_base(path_base.clone());
        request.set_path(remaining);
    }
}

/// The `Host` header of a request to `uri`.
pub(crate) fn host(uri: &Uri) -> Result<HeaderValue> {
    let host = if uri.host()?.starts_with('[') { uri.host()? } else { uri.idn_host()? };
    let host = if uri.is_default_port()? { host.to_owned() } else { format!("{host}:{}", uri.port()?) };
    HeaderValue::from_str(&host).map_err(|_| Exception::uri_format(format!("Invalid URI: '{uri}'.")))
}

/// The request as a server would read it from a connection.
async fn to_request(message: &mut HttpRequestMessage, uri: &Uri) -> Result<http::Request<RequestBody>> {
    let mut headers = message.to_header_map();
    let http1 = message.version.major() < 2;
    let chunked = message.headers.transfer_encoding_chunked() == Some(true);
    let body = match &mut message.content {
        None => RequestBody::empty(),
        Some(content) => {
            match content.try_compute_length().filter(|_| !chunked) {
                Some(length) => {
                    headers.insert(CONTENT_LENGTH, HeaderValue::from(length));
                }
                None => {
                    headers.remove(CONTENT_LENGTH);
                    if http1 {
                        headers.insert(TRANSFER_ENCODING, HeaderValue::from_static("chunked"));
                    }
                }
            }
            if content.try_compute_length() == Some(0) {
                RequestBody::empty()
            } else if content.is_buffered() {
                RequestBody::from(content.read_as_bytes_async().await?)
            } else {
                RequestBody::from_body(RequestStream(content.read_as_stream_async().await?))
            }
        }
    };
    if !headers.contains_key(HOST) {
        headers.insert(HOST, host(uri)?);
    }
    let target = http::Uri::try_from(uri.path_and_query()?)
        .map_err(|_| Exception::uri_format(format!("Invalid URI: '{uri}'.")))?;
    let mut request = http::Request::new(body);
    *request.method_mut() = message.method.as_http().clone();
    *request.uri_mut() = target;
    *request.version_mut() = to_http_version(message.version);
    *request.headers_mut() = headers;
    Ok(request)
}

fn to_http_version(version: Version) -> http::Version {
    match (version.major(), version.minor()) {
        (1, 0) => http::Version::HTTP_10,
        (2, _) => http::Version::HTTP_2,
        (3, _) => http::Version::HTTP_3,
        _ => http::Version::HTTP_11,
    }
}

fn to_message(response: http::Response<ResponseStream>, request: &HttpRequestMessage) -> HttpResponseMessage {
    let declares_length = response.headers().contains_key(CONTENT_LENGTH);
    let no_body = request.method == HttpMethod::HEAD || matches!(response.status().as_u16(), 204 | 304);
    let mut message = HttpResponseMessage::from_http(response);
    if no_body && !declares_length {
        message.content.headers.remove("Content-Length");
    }
    message
}
