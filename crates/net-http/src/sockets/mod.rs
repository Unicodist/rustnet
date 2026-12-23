//! `SocketsHttpHandler`: the handler that talks to servers, built on hyper.

mod connector;
mod decompress;
mod ssl;

use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt;
use std::pin::Pin;
use std::sync::{Arc, OnceLock};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use bytes::Bytes;
use http::header::{self, HeaderMap, HeaderName, HeaderValue};
use http_body::{Body, Frame, SizeHint};
use http_body_util::BodyExt;
use hyper::body::Incoming;
use hyper_util::client::legacy::Client;
use hyper_util::rt::{TokioExecutor, TokioTimer};
use parking_lot::{Mutex, RwLock};
use rustnet_system::{Exception, Result, TimeSpan, Version};
use rustnet_threading::{CancellationToken, Task, Timeout};
use rustnet_uri::{Uri, UriHostNameType};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use connector::Connector;
pub use decompress::DecompressionMethods;
pub use ssl::{
    RemoteCertificate, RemoteCertificateValidationCallback, SslClientAuthenticationOptions, SslPolicyErrors,
};

use crate::CookieContainer;
use crate::content::{BoxBody, HttpContent, RequestBody, wrap_stream_copy};
use crate::error::{HttpRequestError, http_io_exception, http_request_exception};
use crate::handler::{HttpFuture, HttpMessageHandler};
use crate::headers::{HttpContentHeaders, HttpResponseHeaders, decode, is_content_header, lookup_known};
use crate::proxy::{self, IWebProxy, ProxyRoute};
use crate::util::{cancellable, split_zone};
use crate::{HttpMethod, HttpRequestMessage, HttpResponseMessage, HttpStatusCode, HttpVersion, HttpVersionPolicy};

type HyperClient = Client<Connector, RequestBody>;

/// The most headers a response may have. .NET only limits their size; hyper
/// needs a number, and sets aside room for that many for each response.
const MAX_RESPONSE_HEADERS: usize = 1024;

/// The most pools a handler keeps besides the direct ones.
const MAX_ROUTED_POOLS: usize = 256;

#[derive(Clone)]
struct Settings {
    allow_auto_redirect: bool,
    max_automatic_redirections: u32,
    automatic_decompression: DecompressionMethods,
    connect_timeout: Option<Duration>,
    pooled_connection_idle_timeout: Option<Duration>,
    pooled_connection_lifetime: Option<Duration>,
    max_connections_per_server: usize,
    max_response_headers_length: usize,
    use_proxy: bool,
    proxy: Option<Arc<dyn IWebProxy>>,
    use_cookies: bool,
    cookie_container: Arc<CookieContainer>,
    ssl_options: SslClientAuthenticationOptions,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            allow_auto_redirect: true,
            max_automatic_redirections: 50,
            automatic_decompression: DecompressionMethods::NONE,
            connect_timeout: None,
            pooled_connection_idle_timeout: Some(Duration::from_secs(60)),
            pooled_connection_lifetime: None,
            max_connections_per_server: usize::MAX,
            max_response_headers_length: 64,
            use_proxy: true,
            proxy: None,
            use_cookies: true,
            cookie_container: Arc::default(),
            ssl_options: SslClientAuthenticationOptions::default(),
        }
    }
}

/// `SocketsHttpHandler`: sends requests over HTTP/1.1 and HTTP/2 (with TLS
/// from rustls and the operating system's trusted roots), with connection
/// pooling, redirects, decompression and proxies, like .NET's.
///
/// Settings can only be changed before the handler is shared (they take
/// `&mut self`); the first request starts the connection pool.
///
/// ```
/// use rustnet_net_http::{DecompressionMethods, HttpClient, SocketsHttpHandler};
/// use std::time::Duration;
///
/// let mut handler = SocketsHttpHandler::new();
/// handler.set_pooled_connection_lifetime(Duration::from_secs(120))?;
/// handler.set_automatic_decompression(DecompressionMethods::ALL);
/// handler.set_max_connections_per_server(16)?;
/// let client = HttpClient::with_handler(handler);
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
pub struct SocketsHttpHandler {
    settings: Settings,
    state: OnceLock<Arc<State>>,
}

fn to_duration(value: TimeSpan, name: &str, allow_zero: bool) -> Result<Option<Duration>> {
    if value == Timeout::INFINITE_TIME_SPAN {
        return Ok(None);
    }
    if value < TimeSpan::ZERO || (!allow_zero && value == TimeSpan::ZERO) {
        return Err(Exception::argument_out_of_range(
            name,
            format!(
                "The value must be greater than {}zero, or Timeout.InfiniteTimeSpan.",
                if allow_zero { "or equal to " } else { "" }
            ),
        ));
    }
    Ok(Some(Duration::try_from(value)?))
}

fn from_duration(value: Option<Duration>) -> TimeSpan {
    value.map_or(Timeout::INFINITE_TIME_SPAN, TimeSpan::from)
}

impl SocketsHttpHandler {
    /// `new SocketsHttpHandler()`
    pub fn new() -> Self {
        SocketsHttpHandler { settings: Settings::default(), state: OnceLock::new() }
    }

    /// `AllowAutoRedirect` (default `true`)
    pub fn allow_auto_redirect(&self) -> bool {
        self.settings.allow_auto_redirect
    }

    /// `AllowAutoRedirect = value`
    pub fn set_allow_auto_redirect(&mut self, value: bool) {
        self.settings.allow_auto_redirect = value;
    }

    /// `MaxAutomaticRedirections` (default 50)
    pub fn max_automatic_redirections(&self) -> u32 {
        self.settings.max_automatic_redirections
    }

    /// `MaxAutomaticRedirections = value`. Fails with
    /// `ArgumentOutOfRangeException` for 0.
    pub fn set_max_automatic_redirections(&mut self, value: u32) -> Result<()> {
        if value == 0 {
            return Err(Exception::argument_out_of_range("value", "The specified value must be greater than 0."));
        }
        self.settings.max_automatic_redirections = value;
        Ok(())
    }

    /// `AutomaticDecompression` (default none)
    pub fn automatic_decompression(&self) -> DecompressionMethods {
        self.settings.automatic_decompression
    }

    /// `AutomaticDecompression = value`: sends `Accept-Encoding` and decodes
    /// matching responses (removing `Content-Encoding` and `Content-Length`).
    pub fn set_automatic_decompression(&mut self, value: DecompressionMethods) {
        self.settings.automatic_decompression = value;
    }

    /// `ConnectTimeout` (default infinite): covers DNS, TCP, the proxy
    /// tunnel and the TLS handshake.
    pub fn connect_timeout(&self) -> TimeSpan {
        from_duration(self.settings.connect_timeout)
    }

    /// `ConnectTimeout = value`: positive, or `Timeout.InfiniteTimeSpan`.
    pub fn set_connect_timeout(&mut self, value: impl Into<TimeSpan>) -> Result<()> {
        self.settings.connect_timeout = to_duration(value.into(), "value", false)?;
        Ok(())
    }

    /// `PooledConnectionIdleTimeout` (default 1 minute)
    pub fn pooled_connection_idle_timeout(&self) -> TimeSpan {
        from_duration(self.settings.pooled_connection_idle_timeout)
    }

    /// `PooledConnectionIdleTimeout = value`: zero turns pooling off.
    pub fn set_pooled_connection_idle_timeout(&mut self, value: impl Into<TimeSpan>) -> Result<()> {
        self.settings.pooled_connection_idle_timeout = to_duration(value.into(), "value", true)?;
        Ok(())
    }

    /// `PooledConnectionLifetime` (default infinite)
    pub fn pooled_connection_lifetime(&self) -> TimeSpan {
        from_duration(self.settings.pooled_connection_lifetime)
    }

    /// `PooledConnectionLifetime = value`: connections older than this are
    /// not reused, so DNS changes are picked up (the usual fix for a
    /// long-lived `HttpClient`).
    pub fn set_pooled_connection_lifetime(&mut self, value: impl Into<TimeSpan>) -> Result<()> {
        self.settings.pooled_connection_lifetime = to_duration(value.into(), "value", true)?;
        Ok(())
    }

    /// `MaxConnectionsPerServer` (default unlimited)
    pub fn max_connections_per_server(&self) -> usize {
        self.settings.max_connections_per_server
    }

    /// `MaxConnectionsPerServer = value`: requests beyond it wait for a
    /// response (its body included) to finish. Fails with
    /// `ArgumentOutOfRangeException` for 0.
    pub fn set_max_connections_per_server(&mut self, value: usize) -> Result<()> {
        if value == 0 {
            return Err(Exception::argument_out_of_range("value", "The specified value must be greater than 0."));
        }
        self.settings.max_connections_per_server = value;
        Ok(())
    }

    /// `MaxResponseHeadersLength`, in kilobytes (default 64). A response
    /// may also have at most 1024 headers, whatever their size.
    pub fn max_response_headers_length(&self) -> usize {
        self.settings.max_response_headers_length
    }

    /// `MaxResponseHeadersLength = value`. Fails with
    /// `ArgumentOutOfRangeException` for 0.
    pub fn set_max_response_headers_length(&mut self, value: usize) -> Result<()> {
        if value == 0 {
            return Err(Exception::argument_out_of_range("value", "The specified value must be greater than 0."));
        }
        self.settings.max_response_headers_length = value;
        Ok(())
    }

    /// `UseProxy` (default `true`)
    pub fn use_proxy(&self) -> bool {
        self.settings.use_proxy
    }

    /// `UseProxy = value`
    pub fn set_use_proxy(&mut self, value: bool) {
        self.settings.use_proxy = value;
    }

    /// `Proxy`: `None` uses [`HttpClient::default_proxy`](crate::HttpClient::default_proxy)
    /// (the `HTTP_PROXY`/`HTTPS_PROXY`/`NO_PROXY` environment variables).
    pub fn proxy(&self) -> Option<&Arc<dyn IWebProxy>> {
        self.settings.proxy.as_ref()
    }

    /// `Proxy = value`
    pub fn set_proxy(&mut self, proxy: Option<Arc<dyn IWebProxy>>) {
        self.settings.proxy = proxy;
    }

    /// `UseCookies` (default `true`)
    pub fn use_cookies(&self) -> bool {
        self.settings.use_cookies
    }

    /// `UseCookies = value`: whether to store the cookies of responses in
    /// [`cookie_container`](Self::cookie_container) and send them back.
    /// When off, `Cookie` and `Set-Cookie` are ordinary headers.
    pub fn set_use_cookies(&mut self, value: bool) {
        self.settings.use_cookies = value;
    }

    /// `CookieContainer`: this handler's own unless one was set.
    pub fn cookie_container(&self) -> &Arc<CookieContainer> {
        &self.settings.cookie_container
    }

    /// `CookieContainer = value`: takes an `Arc` to share the container with
    /// other handlers, or to read it while requests run.
    pub fn set_cookie_container(&mut self, value: impl Into<Arc<CookieContainer>>) {
        self.settings.cookie_container = value.into();
    }

    /// `SslOptions`
    pub fn ssl_options(&mut self) -> &mut SslClientAuthenticationOptions {
        &mut self.settings.ssl_options
    }

    fn state(&self) -> Arc<State> {
        self.state.get_or_init(|| Arc::new(State::new(self.settings.clone()))).clone()
    }
}

impl Default for SocketsHttpHandler {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for SocketsHttpHandler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = &self.settings;
        f.debug_struct("SocketsHttpHandler")
            .field("allow_auto_redirect", &s.allow_auto_redirect)
            .field("max_automatic_redirections", &s.max_automatic_redirections)
            .field("automatic_decompression", &s.automatic_decompression)
            .field("connect_timeout", &s.connect_timeout)
            .field("pooled_connection_idle_timeout", &s.pooled_connection_idle_timeout)
            .field("pooled_connection_lifetime", &s.pooled_connection_lifetime)
            .field("max_connections_per_server", &s.max_connections_per_server)
            .field("use_proxy", &s.use_proxy)
            .field("use_cookies", &s.use_cookies)
            .field("ssl_options", &s.ssl_options)
            .finish()
    }
}

impl HttpMessageHandler for SocketsHttpHandler {
    fn send_async(&self, request: HttpRequestMessage, cancellation_token: CancellationToken) -> HttpFuture<'_> {
        let state = self.state();
        let work = async move { cancellable(state.send(request), &cancellation_token).await };
        if tokio::runtime::Handle::try_current().is_ok() {
            Box::pin(work)
        } else {
            // hyper spawns connection tasks on Tokio, so outside a runtime the
            // request runs on rustnet's thread pool.
            Box::pin(Task::run(work))
        }
    }
}

/// Which pool (ALPN offer and protocol) a request uses.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Protocol {
    /// HTTP/1.x only.
    Http1,
    /// HTTP/2 if the server agrees over TLS, else HTTP/1.1.
    Negotiated,
    /// HTTP/2 only (prior knowledge over plain TCP).
    Http2,
}

/// How the connections of a pool reach their servers, when not simply by
/// connecting to the URI's host. hyper pools by scheme and authority only, so
/// each route needs a pool of its own: a request (and the proxy credentials
/// on it) must never use a connection that was opened another way.
#[derive(Clone, PartialEq, Eq, Hash)]
struct Route {
    protocol: Protocol,
    proxy: Option<Arc<ProxyRoute>>,
    zone: Option<Arc<str>>,
}

/// The pools that aren't direct, with when each was last used. A proxy may
/// come with new credentials for every request, so pools are dropped once
/// unused for as long as connections are kept idle, and the least recently
/// used one when there are too many. Requests under way on a dropped pool
/// finish on the connections they hold.
#[derive(Default)]
struct Routed(HashMap<Route, (HyperClient, Instant)>);

impl Routed {
    fn get_or_insert_with(
        &mut self,
        route: Route,
        now: Instant,
        idle_timeout: Option<Duration>,
        build: impl FnOnce(&Route) -> HyperClient,
    ) -> HyperClient {
        if let Some((client, last_used)) = self.0.get_mut(&route) {
            *last_used = now;
            return client.clone();
        }
        if let Some(idle) = idle_timeout {
            self.0.retain(|_, (_, last_used)| now - *last_used < idle);
        }
        if self.0.len() >= MAX_ROUTED_POOLS {
            let oldest = self.0.iter().min_by_key(|(_, (_, last_used))| *last_used).map(|(route, _)| route.clone());
            if let Some(oldest) = oldest {
                self.0.remove(&oldest);
            }
        }
        let client = build(&route);
        self.0.insert(route, (client.clone(), now));
        client
    }
}

struct Generation {
    created: Instant,
    http1: OnceLock<HyperClient>,
    negotiated: OnceLock<HyperClient>,
    http2: OnceLock<HyperClient>,
    routed: Mutex<Routed>,
}

impl Generation {
    fn new() -> Self {
        Generation {
            created: Instant::now(),
            http1: OnceLock::new(),
            negotiated: OnceLock::new(),
            http2: OnceLock::new(),
            routed: Mutex::default(),
        }
    }
}

struct State {
    settings: Settings,
    proxy: Option<Arc<dyn IWebProxy>>,
    generation: RwLock<Arc<Generation>>,
    limits: Mutex<HashMap<String, Arc<Semaphore>>>,
}

impl State {
    fn new(settings: Settings) -> Self {
        let proxy =
            if settings.use_proxy { Some(settings.proxy.clone().unwrap_or_else(proxy::default_proxy)) } else { None };
        State {
            settings,
            proxy,
            generation: RwLock::new(Arc::new(Generation::new())),
            limits: Mutex::new(HashMap::new()),
        }
    }

    fn client(&self, route: Route) -> HyperClient {
        let mut generation = self.generation.read().clone();
        if let Some(lifetime) = self.settings.pooled_connection_lifetime {
            if generation.created.elapsed() >= lifetime {
                // Start a new pool; requests on the old one finish on their
                // connections, which close once the old pool is dropped.
                let mut current = self.generation.write();
                if current.created.elapsed() >= lifetime {
                    *current = Arc::new(Generation::new());
                }
                generation = current.clone();
            }
        }
        if route.proxy.is_some() || route.zone.is_some() {
            let idle = self.settings.pooled_connection_idle_timeout;
            return generation
                .routed
                .lock()
                .get_or_insert_with(route, Instant::now(), idle, |route| self.build_client(route));
        }
        let cell = match route.protocol {
            Protocol::Http1 => &generation.http1,
            Protocol::Negotiated => &generation.negotiated,
            Protocol::Http2 => &generation.http2,
        };
        cell.get_or_init(|| self.build_client(&route)).clone()
    }

    fn build_client(&self, route: &Route) -> HyperClient {
        let protocol = route.protocol;
        let alpn: &[&[u8]] = match protocol {
            Protocol::Http1 => &[b"http/1.1"],
            Protocol::Negotiated => &[b"h2", b"http/1.1"],
            Protocol::Http2 => &[b"h2"],
        };
        let s = &self.settings;
        let connector =
            Connector::new(alpn, &s.ssl_options, route.proxy.clone(), route.zone.clone(), s.connect_timeout);
        let mut builder = Client::builder(TokioExecutor::new());
        builder.pool_timer(TokioTimer::new()).timer(TokioTimer::new());
        match s.pooled_connection_idle_timeout {
            Some(Duration::ZERO) => {
                builder.pool_max_idle_per_host(0);
            }
            idle => {
                builder.pool_idle_timeout(idle);
            }
        }
        builder.http1_max_buf_size(self.max_header_bytes().max(8192));
        builder.http1_max_headers(MAX_RESPONSE_HEADERS);
        builder.http2_max_header_list_size(u32::try_from(self.max_header_bytes()).unwrap_or(u32::MAX));
        builder.http2_adaptive_window(true);
        if protocol == Protocol::Http2 {
            builder.http2_only(true);
        }
        builder.build(connector)
    }

    fn max_header_bytes(&self) -> usize {
        self.settings.max_response_headers_length.saturating_mul(1024)
    }

    async fn acquire(&self, authority: &str) -> Option<Arc<OwnedSemaphorePermit>> {
        if self.settings.max_connections_per_server == usize::MAX {
            return None;
        }
        let semaphore = self
            .limits
            .lock()
            .entry(authority.to_owned())
            .or_insert_with(|| {
                Arc::new(Semaphore::new(self.settings.max_connections_per_server.min(Semaphore::MAX_PERMITS)))
            })
            .clone();
        semaphore.acquire_owned().await.ok().map(Arc::new)
    }

    async fn send(self: Arc<Self>, mut request: HttpRequestMessage) -> Result<HttpResponseMessage> {
        let mut redirects = 0u32;
        loop {
            let mut response = self.send_once(&mut request).await?;
            if !self.settings.allow_auto_redirect {
                response.request_message = Some(request);
                return Ok(response);
            }
            let Some(next) = redirect_target(&request, &response) else {
                response.request_message = Some(request);
                return Ok(response);
            };
            redirects += 1;
            if redirects > self.settings.max_automatic_redirections {
                response.request_message = Some(request);
                return Ok(response);
            }
            let status = response.status_code.value();
            let to_get = (matches!(status, 300..=302) && request.method == HttpMethod::POST)
                || (status == 303 && request.method != HttpMethod::HEAD);
            if to_get {
                request.method = HttpMethod::GET;
                request.content = None;
                request.headers.remove("Transfer-Encoding");
            } else if request.content.as_ref().is_some_and(|c| !c.is_buffered()) {
                // A streamed body can't be sent again.
                response.request_message = Some(request);
                return Ok(response);
            }
            // Nor are cookies set on the request itself, except to the same
            // site; the container's are chosen anew for each URI. (.NET only
            // removes Authorization.)
            if !request.request_uri.as_ref().is_some_and(|from| keeps_cookies(from, &next)) {
                request.headers.remove("Cookie");
            }
            request.request_uri = Some(next);
            // Credentials are never forwarded to the redirect target.
            request.headers.set_authorization(None);
            drop(response);
        }
    }

    async fn send_once(&self, request: &mut HttpRequestMessage) -> Result<HttpResponseMessage> {
        let uri = request.request_uri.clone().filter(Uri::is_absolute_uri).ok_or_else(|| {
            Exception::invalid_operation(
                "An invalid request URI was provided. The request URI must be an absolute URI.",
            )
        })?;
        let scheme = uri.scheme()?.to_ascii_lowercase();
        if scheme != "http" && scheme != "https" {
            return Err(Exception::not_supported(format!("The '{scheme}' scheme is not supported.")));
        }
        let https = scheme == "https";
        let (protocol, version) = select_protocol(request.version, request.version_policy, https)?;
        let host = match uri.host_name_type()? {
            UriHostNameType::IPv6 => uri.host()?.to_owned(),
            _ => uri.idn_host()?.to_owned(),
        };
        // An IPv6 zone only means something on this machine: it is used to
        // connect, but not sent.
        let zone = match host.starts_with('[') {
            true => split_zone(uri.idn_host()?).1.map(Arc::from),
            false => None,
        };
        let port = uri.port()?;
        let mut authority = String::with_capacity(host.len() + 6);
        authority.push_str(&host);
        authority.push(':');
        push_decimal(&mut authority, port.unsigned_abs());
        // The request target leaves a default port out, as .NET does.
        let target_authority = if uri.is_default_port()? { host.as_str() } else { authority.as_str() };
        let path_and_query = uri.path_and_query()?;
        let mut target = String::with_capacity(scheme.len() + 3 + target_authority.len() + path_and_query.len());
        target.push_str(&scheme);
        target.push_str("://");
        target.push_str(target_authority);
        target.push_str(path_and_query);
        let target =
            http::Uri::try_from(target).map_err(|_| Exception::uri_format(format!("Invalid URI: '{uri}'.")))?;

        let mut headers = HeaderMap::with_capacity(request.headers.len() + 4);
        coalesce_into(&mut headers, request.headers.as_header_map());
        let payload = request.content.as_mut().map(HttpContent::take_payload);
        if let Some(content) = &request.content {
            coalesce_into(&mut headers, content.headers.as_header_map());
            if let Some(length) = content.try_compute_length() {
                headers.insert(header::CONTENT_LENGTH, HeaderValue::from(length));
            }
        } else if matches!(request.method.method(), "POST" | "PUT" | "PATCH") {
            headers.insert(header::CONTENT_LENGTH, HeaderValue::from_static("0"));
        }
        headers.remove(header::TRANSFER_ENCODING);
        if let Some(accept) = self.settings.automatic_decompression.accept_encoding() {
            headers.entry(header::ACCEPT_ENCODING).or_insert(HeaderValue::from_static(accept));
        }
        // The proxy is chosen here, once: the same answer decides where the
        // credentials go and which connections the request may use.
        let mut proxy = match &self.proxy {
            Some(p) => proxy::route(&**p, &uri)?,
            None => None,
        };
        if !https {
            // A forwarding proxy is sent the credentials with each request;
            // for a tunnel they belong to the connection.
            if let Some(auth) = proxy.as_mut().and_then(|p| p.authorization.take()) {
                headers.entry(header::PROXY_AUTHORIZATION).or_insert(auth);
            }
        }
        let limit_key = match &zone {
            Some(zone) => Cow::Owned(format!("{authority}%{zone}")),
            None => Cow::Borrowed(authority.as_str()),
        };
        let route = Route { protocol, zone: zone.filter(|_| proxy.is_none()), proxy: proxy.map(Arc::new) };

        let cookies = self.settings.use_cookies.then_some(&*self.settings.cookie_container);
        if let Some(cookies) = cookies {
            add_cookies(&mut headers, cookies, &uri)?;
        }

        let mut builder =
            http::Request::builder().method(request.method.as_http().clone()).uri(target).version(version);
        *builder.headers_mut().expect("valid request parts") = headers;
        let mut body = RequestBody::from_payload(payload)?;
        let body_failure = body.failure();
        let permit = self.acquire(&limit_key).await;
        body.hold(permit.clone());
        let hyper_request = builder.body(body).map_err(|e| Exception::argument("request", e.to_string()))?;

        let client = self.client(route);
        let response = client.request(hyper_request).await.map_err(|e| {
            // A body that couldn't be read is the reason, whatever it broke.
            match body_failure.as_ref().and_then(|f| f.get()) {
                Some(failure) => wrap_stream_copy(failure.clone()),
                None => map_send_error(&e, &authority, self.max_header_bytes()),
            }
        })?;
        self.check_header_size(response.headers())?;
        if let Some(cookies) = cookies {
            for value in response.headers().get_all(header::SET_COOKIE) {
                // An invalid cookie is ignored, as browsers and .NET do.
                let _ = cookies.set_received_cookie(&uri, &decode(value));
            }
        }
        // A response without a body is done with its connection already.
        let status = response.status().as_u16();
        let no_body =
            request.method == HttpMethod::HEAD || matches!(status, 204 | 304) || response.body().is_end_stream();
        Ok(self.convert(response, permit.filter(|_| !no_body)))
    }

    /// hyper looks at the limit between reads only, so a head can arrive
    /// whole although it is larger.
    fn check_header_size(&self, headers: &HeaderMap) -> Result<()> {
        let max = self.max_header_bytes();
        // "name: value\r\n"
        let size: usize = headers.iter().map(|(name, value)| name.as_str().len() + value.len() + 4).sum();
        if size <= max {
            return Ok(());
        }
        Err(http_request_exception(
            HttpRequestError::ConfigurationLimitExceeded,
            format!("The HTTP response headers length exceeded the set limit of {max} bytes."),
            None,
            None,
        ))
    }

    fn convert(
        &self,
        response: http::Response<Incoming>,
        permit: Option<Arc<OwnedSemaphorePermit>>,
    ) -> HttpResponseMessage {
        let (parts, body) = response.into_parts();
        let mut message = HttpResponseMessage::with_status(HttpStatusCode::from(parts.status));
        message.version = match parts.version {
            http::Version::HTTP_09 => Version::from_major_minor(0, 9),
            http::Version::HTTP_10 => HttpVersion::VERSION10,
            http::Version::HTTP_2 => HttpVersion::VERSION20,
            http::Version::HTTP_3 => HttpVersion::VERSION30,
            _ => HttpVersion::VERSION11,
        };
        if let Some(reason) = parts.extensions.get::<hyper::ext::ReasonPhrase>() {
            message.set_reason_phrase(Some(String::from_utf8_lossy(reason.as_bytes()).into_owned()));
        }
        let mut response_headers = HeaderMap::with_capacity(parts.headers.len());
        let mut content_headers = HeaderMap::new();
        let mut current: Option<HeaderName> = None;
        for (name, value) in parts.headers {
            if let Some(name) = name {
                current = Some(name);
            }
            let name = current.clone().expect("the first entry has a name");
            if is_content_header(name.as_str()) {
                content_headers.append(name, value);
            } else {
                response_headers.append(name, value);
            }
        }
        let mut body: BoxBody = ResponseBody { inner: body, _permit: permit }.boxed_unsync();
        let decoder = content_headers
            .get_all(header::CONTENT_ENCODING)
            .iter()
            .next_back()
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.rsplit(',').next())
            .and_then(|last| self.settings.automatic_decompression.decoder_for(last.trim()));
        if let Some(method) = decoder {
            body = decompress::decode(body, method);
            remove_last_encoding(&mut content_headers);
            content_headers.remove(header::CONTENT_LENGTH);
        }
        message.headers = HttpResponseHeaders::from_map(response_headers);
        message.content = HttpContent::streaming(body, HttpContentHeaders::from_map(content_headers));
        message
    }
}

/// Adds the container's cookies for `uri` after those the request set itself.
fn add_cookies(headers: &mut HeaderMap, cookies: &CookieContainer, uri: &Uri) -> Result<()> {
    let ours = cookies.get_cookie_header(uri)?;
    if ours.is_empty() {
        return Ok(());
    }
    // As bytes: a value may be UTF-8, or whatever the request put there.
    let value = match headers.get(header::COOKIE).filter(|own| !own.is_empty()) {
        Some(own) => Bytes::from([own.as_bytes(), b"; ", ours.as_bytes()].concat()),
        None => Bytes::from(ours),
    };
    // The container only takes cookies that fit in a header.
    if let Ok(value) = HeaderValue::from_maybe_shared(value) {
        headers.insert(header::COOKIE, value);
    }
    Ok(())
}

/// Removes the last coding of `Content-Encoding` (the one decoded).
fn remove_last_encoding(headers: &mut HeaderMap) {
    let values: Vec<String> =
        headers.get_all(header::CONTENT_ENCODING).iter().filter_map(|v| v.to_str().ok().map(str::to_owned)).collect();
    let mut codings: Vec<&str> =
        values.iter().flat_map(|v| v.split(',')).map(str::trim).filter(|c| !c.is_empty()).collect();
    codings.pop();
    headers.remove(header::CONTENT_ENCODING);
    if !codings.is_empty() {
        if let Ok(v) = HeaderValue::from_str(&codings.join(", ")) {
            headers.insert(header::CONTENT_ENCODING, v);
        }
    }
}

/// Copies headers, joining repeated ones into a single line with the
/// separator .NET uses (`, `, or ` ` for `User-Agent`, `; ` for `Cookie`).
fn coalesce_into(out: &mut HeaderMap, from: &HeaderMap) {
    for name in from.keys() {
        let mut values = from.get_all(name).iter();
        let first = values.next().expect("keys have values");
        match values.next() {
            None => {
                out.insert(name.clone(), first.clone());
            }
            Some(second) => {
                let sep = lookup_known(name.as_str()).map_or(", ", |k| k.separator).as_bytes();
                let mut joined = Vec::with_capacity(first.len() + second.len() + 8);
                joined.extend_from_slice(first.as_bytes());
                for v in std::iter::once(second).chain(values) {
                    joined.extend_from_slice(sep);
                    joined.extend_from_slice(v.as_bytes());
                }
                if let Ok(v) = HeaderValue::from_bytes(&joined) {
                    out.insert(name.clone(), v);
                }
            }
        }
    }
}

fn select_protocol(version: Version, policy: HttpVersionPolicy, https: bool) -> Result<(Protocol, http::Version)> {
    use HttpVersionPolicy::*;
    let unsupported = || {
        http_request_exception(
            HttpRequestError::VersionNegotiationError,
            format!(
                "Requesting HTTP version {version} with version policy {policy:?} while unable to establish HTTP/{version} connection."
            ),
            None,
            None,
        )
    };
    let (major, minor) = (version.major(), version.minor());
    Ok(match (major, minor, policy) {
        (3.., _, RequestVersionExact) => return Err(unsupported()),
        (3.., _, RequestVersionOrHigher) => return Err(unsupported()),
        (2.., _, RequestVersionExact | RequestVersionOrHigher) => (Protocol::Http2, http::Version::HTTP_2),
        (2.., _, RequestVersionOrLower) if https => (Protocol::Negotiated, http::Version::HTTP_11),
        (2.., _, RequestVersionOrLower) => (Protocol::Http1, http::Version::HTTP_11),
        (1, 1.., RequestVersionOrHigher) if https => (Protocol::Negotiated, http::Version::HTTP_11),
        (1, 1.., _) => (Protocol::Http1, http::Version::HTTP_11),
        (1, 0, _) => (Protocol::Http1, http::Version::HTTP_10),
        _ => return Err(unsupported()),
    })
}

/// Whether a redirect stays on the same origin, or only moves from HTTP to
/// HTTPS on the default ports.
fn keeps_cookies(from: &Uri, to: &Uri) -> bool {
    let same = || -> Result<bool> {
        let same_host = from.idn_host()?.eq_ignore_ascii_case(to.idn_host()?);
        let same_origin = from.port()? == to.port()? && from.scheme()? == to.scheme()?;
        let upgrade =
            from.scheme()? == "http" && to.scheme()? == "https" && from.is_default_port()? && to.is_default_port()?;
        Ok(same_host && (same_origin || upgrade))
    };
    same().unwrap_or(false)
}

/// The URI to follow for a redirect response, if it should be followed
/// (the rules of .NET's `RedirectHandler`).
fn redirect_target(request: &HttpRequestMessage, response: &HttpResponseMessage) -> Option<Uri> {
    if !matches!(response.status_code.value(), 300 | 301 | 302 | 303 | 307 | 308) {
        return None;
    }
    let location = response.headers.location()?;
    let current = request.request_uri.as_ref()?;
    let mut next = if location.is_absolute_uri() { location } else { Uri::with_base_uri(current, &location).ok()? };
    let scheme = next.scheme().ok()?.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return None;
    }
    // Never downgrade from HTTPS to HTTP.
    if scheme == "http" && current.scheme().ok()?.eq_ignore_ascii_case("https") {
        return None;
    }
    // A redirect without a fragment keeps the original one (RFC 9110 10.2.2).
    if next.fragment().ok()?.is_empty() {
        let fragment = current.fragment().ok()?;
        if !fragment.is_empty() {
            next = Uri::new(&format!("{next}{fragment}")).ok()?;
        }
    }
    Some(next)
}

fn push_decimal(out: &mut String, n: impl Into<u64>) {
    let n = n.into();
    if n >= 10 {
        push_decimal(out, n / 10);
    }
    out.push(char::from(b'0' + (n % 10) as u8));
}

fn map_send_error(error: &hyper_util::client::legacy::Error, authority: &str, max_header_bytes: usize) -> Exception {
    let mut source: Option<&(dyn std::error::Error + 'static)> = Some(error);
    while let Some(e) = source {
        if let Some(ex) = e.downcast_ref::<Exception>() {
            return ex.clone();
        }
        if let Some(h) = e.downcast_ref::<hyper::Error>() {
            return map_hyper_error(h, max_header_bytes);
        }
        source = e.source();
    }
    let text = error.to_string();
    if error.is_connect() {
        return http_request_exception(
            HttpRequestError::ConnectionError,
            format!("{text} ({authority})"),
            Some(Exception::io(text.clone())),
            None,
        );
    }
    let kind =
        if text.contains("version") { HttpRequestError::VersionNegotiationError } else { HttpRequestError::Unknown };
    http_request_exception(kind, "An error occurred while sending the request.", Some(Exception::io(text)), None)
}

/// Whether the connection closed before a message was complete.
fn ended_early(e: &hyper::Error) -> bool {
    e.is_incomplete_message()
        || std::error::Error::source(e)
            .and_then(|s| s.downcast_ref::<std::io::Error>())
            .is_some_and(|io| io.kind() == std::io::ErrorKind::UnexpectedEof)
}

fn map_hyper_error(e: &hyper::Error, max_header_bytes: usize) -> Exception {
    let inner = Exception::io(e.to_string());
    // `is_parse_too_large` needs hyper's `server` feature.
    if e.is_parse() && e.to_string().contains("too large") {
        return http_request_exception(
            HttpRequestError::ConfigurationLimitExceeded,
            format!(
                "The HTTP response headers exceeded the limit of {max_header_bytes} bytes or {MAX_RESPONSE_HEADERS} headers."
            ),
            Some(inner),
            None,
        );
    }
    if ended_early(e) {
        return http_request_exception(
            HttpRequestError::ResponseEnded,
            "An error occurred while sending the request.",
            Some(http_io_exception(HttpRequestError::ResponseEnded, "The response ended prematurely.", Some(inner))),
            None,
        );
    }
    let kind = if e.is_parse() || e.is_parse_status() {
        HttpRequestError::InvalidResponse
    } else if e.is_closed() || e.is_canceled() {
        HttpRequestError::ConnectionError
    } else {
        HttpRequestError::HttpProtocolError
    };
    http_request_exception(kind, "An error occurred while sending the request.", Some(inner), None)
}

/// A response body that holds its connection-limit permit until it ends.
struct ResponseBody {
    inner: Incoming,
    _permit: Option<Arc<OwnedSemaphorePermit>>,
}

impl Body for ResponseBody {
    type Data = Bytes;
    type Error = Exception;

    fn poll_frame(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<Frame<Bytes>>>> {
        let this = self.get_mut();
        match Pin::new(&mut this.inner).poll_frame(cx) {
            Poll::Ready(Some(Err(e))) => {
                let kind =
                    if ended_early(&e) { HttpRequestError::ResponseEnded } else { HttpRequestError::HttpProtocolError };
                let message = if kind == HttpRequestError::ResponseEnded {
                    "The response ended prematurely.".to_owned()
                } else {
                    e.to_string()
                };
                Poll::Ready(Some(Err(http_io_exception(kind, message, Some(Exception::io(e.to_string()))))))
            }
            Poll::Ready(None) => {
                this._permit = None;
                Poll::Ready(None)
            }
            Poll::Ready(Some(Ok(frame))) => Poll::Ready(Some(Ok(frame))),
            Poll::Pending => Poll::Pending,
        }
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn route(password: &str) -> Route {
        let authorization = Some(HeaderValue::from_str(password).unwrap());
        let proxy = ProxyRoute { host: "proxy".into(), port: 80, authorization };
        Route { protocol: Protocol::Http1, proxy: Some(Arc::new(proxy)), zone: None }
    }

    #[test]
    fn unused_pools_are_dropped() {
        let state = State::new(Settings { use_proxy: false, ..Settings::default() });
        let mut routed = Routed::default();
        let start = Instant::now();
        let idle = Some(Duration::from_secs(60));
        let mut built = 0;
        let mut get = |routed: &mut Routed, password: &str, seconds, idle| {
            routed.get_or_insert_with(route(password), start + Duration::from_secs(seconds), idle, |r| {
                built += 1;
                state.build_client(r)
            });
        };
        // Equal routes share a pool; other credentials get their own.
        get(&mut routed, "a", 0, idle);
        get(&mut routed, "a", 1, idle);
        get(&mut routed, "b", 2, idle);
        assert_eq!(routed.0.len(), 2);
        get(&mut routed, "b", 100, idle);
        get(&mut routed, "c", 101, idle);
        assert!(!routed.0.contains_key(&route("a")));
        assert_eq!(routed.0.len(), 2);
        // Connections that never go idle keep their pools.
        get(&mut routed, "d", 1000, None);
        assert_eq!(routed.0.len(), 3);
        // But never too many of them: the least recently used one goes.
        get(&mut routed, "b", 1001, None);
        for i in 0..MAX_ROUTED_POOLS - 2 {
            get(&mut routed, &i.to_string(), 1002, None);
        }
        assert_eq!(routed.0.len(), MAX_ROUTED_POOLS);
        assert!(!routed.0.contains_key(&route("c")));
        assert!(routed.0.contains_key(&route("b")));
        assert_eq!(built, 4 + MAX_ROUTED_POOLS - 2);
    }
}
