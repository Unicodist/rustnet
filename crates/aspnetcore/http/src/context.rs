//! `HttpContext`, `HttpRequest`, `HttpResponse` and `ConnectionInfo`.

use crate::application::panic_exception;
use crate::headers::content_length;
use crate::values::{self, ValueSource};
use crate::{
    Endpoint, HeaderDictionary, HostString, PathString, QueryCollection, QueryString, RequestBody,
    RequestCookieCollection, ResponseBodyFilter, ResponseCookies, RouteValueDictionary, StatusCodes,
};
use bytes::{Bytes, BytesMut};
use http::header::{CONTENT_TYPE, HOST, HeaderMap, HeaderValue, LOCATION};
use parking_lot::{Mutex, MutexGuard};
use rustnet_extensions_dependency_injection_abstractions::{
    IServiceProvider, IServiceScope, IServiceScopeFactory, ServiceIdentifier, ServiceInstance,
};
use rustnet_security_claims::{ClaimsIdentity, ClaimsPrincipal};
use rustnet_system::{Exception, Result};
use rustnet_threading::{CancellationToken, CancellationTokenSource};
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::any::{Any, TypeId};
use std::borrow::Cow;
use std::collections::VecDeque;
use std::fmt;
use std::future::{Future, poll_fn};
use std::net::SocketAddr;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::task::{Poll, Waker};

/// Writes wait once this much response data is waiting to be sent
/// (Kestrel's `MaxResponseBufferSize`).
const MAX_BUFFERED: usize = 64 * 1024;

/// How much a [`ResponseBodyFilter`] works on before other requests get a
/// turn.
const FILTER_PIECE: usize = 64 * 1024;

/// Less than this (about a packet) isn't sent alone if a filter holds more.
const WORTH_SENDING: usize = 1024;

/// `HttpContext`: everything about one request. As in .NET it is a
/// reference: clones share the same request, so middleware can keep one
/// while the rest of the pipeline runs.
///
/// ```
/// use rustnet_aspnetcore_http::{HttpContext, RequestDelegate};
///
/// // app.Use(async (context, next) => { ... })
/// async fn stamp(context: HttpContext, next: RequestDelegate) -> rustnet_system::Result<()> {
///     context.response().headers().set("X-Trace", &context.trace_identifier())?;
///     next.invoke(context).await
/// }
/// ```
#[derive(Clone)]
pub struct HttpContext {
    inner: Arc<Inner>,
}

struct Inner {
    request: Mutex<RequestState>,
    response: Mutex<ResponseState>,
    /// `Items` and `Features`.
    entries: Mutex<Vec<(EntryKey, Arc<dyn Any + Send + Sync>)>>,
    connection: Mutex<Arc<ConnectionInfo>>,
    request_number: u64,
    services: ServiceScopes,
    /// Which of `services` is in use, and how many there are after the first.
    current_scope: AtomicUsize,
    extra_scopes: AtomicUsize,
    scope_factory: Arc<dyn IServiceScopeFactory>,
    aborted: AtomicBool,
    aborted_source: OnceLock<CancellationTokenSource>,
}

#[derive(PartialEq)]
enum EntryKey {
    Item(Cow<'static, str>),
    Feature(TypeId),
}

pub(crate) struct RequestState {
    pub method: http::Method,
    pub scheme: Cow<'static, str>,
    pub path_base: PathString,
    pub path: PathString,
    pub query: String,
    pub protocol: http::Version,
    pub headers: HeaderMap,
    pub body: RequestBody,
    pub route_values: RouteValueDictionary,
    pub endpoint: Option<Arc<Endpoint>>,
    /// Overrides the server's limit, which the body carries.
    pub max_body_size: Option<Option<u64>>,
}

type StartingCallback = Box<dyn FnOnce() -> Pin<Box<dyn Future<Output = Result<()>> + Send>> + Send>;

pub(crate) struct ResponseState {
    pub status_code: u16,
    pub headers: HeaderMap,
    pub started: bool,
    /// The response failed after it started, so it must not look complete.
    pub failed: bool,
    /// Why, when the server wants to know instead of having it logged.
    pub exception: Option<Exception>,
    /// Nobody will read the body: a `HEAD` request or a lost connection.
    pub discard: bool,
    /// Total body bytes written, and the `Content-Length` they must match.
    pub written: u64,
    declared_length: Option<u64>,
    /// Rewrites what is written, until the body is complete.
    filter: Option<Box<dyn ResponseBodyFilter>>,
    /// The filter has had data since it was last flushed.
    unflushed: bool,
    /// Written, but not filtered yet: the rest of large writes and what was
    /// written after them. And its size.
    unfiltered: VecDeque<Bytes>,
    unfiltered_size: u64,
    /// There is or was a filter, so what is sent isn't what is written.
    pub filtered: bool,
    /// The response is starting because the pipeline ended without a write.
    starting_empty: bool,
    /// Written but not sent yet. The first write is kept as is, so a
    /// response written in one go is never copied.
    first: Bytes,
    rest: BytesMut,
    on_starting: Vec<StartingCallback>,
    on_completed: Vec<StartingCallback>,
    /// Writers waiting for room, and the server waiting for data.
    writers: Vec<Waker>,
    pub server: Option<Waker>,
}

impl ResponseState {
    pub fn throw_if_started(&self, message: &str) -> Result<()> {
        if self.started { Err(Exception::invalid_operation(message)) } else { Ok(()) }
    }

    pub fn buffered(&self) -> usize {
        self.first.len() + self.rest.len()
    }

    /// Adds data to what will be sent. If there is a filter, only a piece of
    /// it may be done; [`filter_next`](Self::filter_next) does the others.
    fn write(&mut self, data: Bytes) -> Result<()> {
        self.written += data.len() as u64;
        if self.discard {
            return Ok(());
        }
        if self.filter.is_some() {
            if data.len() <= FILTER_PIECE && self.unfiltered.is_empty() {
                return self.filter_piece(&data);
            }
            self.unfiltered_size += data.len() as u64;
            self.unfiltered.push_back(data);
            return self.filter_next();
        }
        if self.buffered() == 0 {
            self.first = data;
        } else {
            self.rest.extend_from_slice(&data);
        }
        Ok(())
    }

    /// Runs the filter, if there is one. It isn't used again after it fails,
    /// and the response can't look complete then, even if the application
    /// ignores the exception.
    fn run_filter(&mut self, run: impl FnOnce(&mut dyn ResponseBodyFilter, &mut BytesMut) -> Result<()>) -> Result<()> {
        let Some(mut filter) = self.filter.take() else { return Ok(()) };
        let rest = &mut self.rest;
        // The server calls this too, outside of what catches the pipeline's
        // panics.
        let result = catch_unwind(AssertUnwindSafe(|| {
            run(&mut *filter, rest)?;
            Ok(filter)
        }));
        match result.unwrap_or_else(|payload| Err(panic_exception(&*payload))) {
            Ok(filter) => {
                self.filter = Some(filter);
                Ok(())
            }
            Err(exception) => {
                self.failed = true;
                self.stop_writing();
                Err(exception)
            }
        }
    }

    fn filter_piece(&mut self, data: &[u8]) -> Result<()> {
        self.unflushed = true;
        self.run_filter(|filter, output| filter.write(data, output))
    }

    /// Filters a piece of what still has to be.
    fn filter_next(&mut self) -> Result<()> {
        let Some(data) = self.unfiltered.front_mut() else { return Ok(()) };
        let piece = data.split_to(data.len().min(FILTER_PIECE));
        if data.is_empty() {
            self.unfiltered.pop_front();
        }
        self.unfiltered_size -= piece.len() as u64;
        self.filter_piece(&piece)
    }

    /// Whether some of what was written has yet to be filtered.
    pub fn is_filtering(&self) -> bool {
        !self.unfiltered.is_empty()
    }

    /// Gets everything out of the filter that was written to it.
    fn flush_filter(&mut self) -> Result<()> {
        if std::mem::take(&mut self.unflushed) {
            self.run_filter(|filter, output| filter.flush(output))
        } else {
            Ok(())
        }
    }

    /// The pipeline waits: what it has written must not. If there is enough
    /// to send anyway, the filter can keep the rest, as flushing costs some
    /// of the compression.
    pub fn flush_small(&mut self) -> Result<()> {
        // The writer may wait for something else first, so don't rely on it.
        if self.buffered() < WORTH_SENDING {
            self.filter_next()?;
        }
        if self.buffered() < WORTH_SENDING && !self.is_filtering() { self.flush_filter() } else { Ok(()) }
    }

    /// The body is complete.
    pub fn finish_filter(&mut self) -> Result<()> {
        if self.filter.is_none() {
            return Ok(());
        }
        self.run_filter(|filter, output| filter.finish(output))?;
        // A task that still writes would add to a body that has ended.
        self.stop_writing();
        Ok(())
    }

    /// Ignores what is written from now on.
    fn stop_writing(&mut self) {
        self.discard = true;
        self.filter = None;
        self.unfiltered.clear();
        self.unfiltered_size = 0;
    }

    /// The next buffered data to send, if any. Wakes waiting writers.
    pub fn take_chunk(&mut self) -> Option<Bytes> {
        let chunk = if self.first.is_empty() { self.rest.split().freeze() } else { std::mem::take(&mut self.first) };
        self.wake_writers();
        (!chunk.is_empty()).then_some(chunk)
    }

    pub fn discard_buffer(&mut self) {
        self.stop_writing();
        self.first = Bytes::new();
        self.rest = BytesMut::new();
        self.wake_writers();
    }

    fn wake_writers(&mut self) {
        for waker in self.writers.drain(..) {
            waker.wake();
        }
    }

    pub fn take_on_completed(&mut self) -> Vec<StartingCallback> {
        std::mem::take(&mut self.on_completed)
    }

    pub fn take_on_starting(&mut self) -> Vec<StartingCallback> {
        std::mem::take(&mut self.on_starting)
    }

    /// `VerifyResponseContentLength`: fails if the finished response is
    /// shorter than its `Content-Length`.
    pub fn check_length(&self) -> Result<()> {
        if self.discard || !self.allows_body() {
            return Ok(());
        }
        let length = if self.started || self.filtered { self.declared_length } else { content_length(&self.headers) };
        match length.filter(|length| self.written < *length) {
            Some(length) => Err(Exception::invalid_operation(format!(
                "Response Content-Length mismatch: too few bytes written ({} of {length}).",
                self.written
            ))),
            None => Ok(()),
        }
    }

    /// Whether the status code allows a body.
    pub fn allows_body(&self) -> bool {
        !matches!(self.status_code, 100..=199 | 204 | 205 | 304)
    }

    /// Goes back to an empty response with `status_code`.
    pub fn reset(&mut self, status_code: u16) {
        self.status_code = status_code;
        self.headers.clear();
        self.filter = None;
        self.filtered = false;
        self.declared_length = None;
    }
}

/// The request's service scopes: a list that only grows, because
/// `request_services` lends them out for as long as the request.
#[derive(Default)]
struct ServiceScopes {
    services: OnceLock<RequestServices>,
    next: OnceLock<Box<ServiceScopes>>,
}

/// Puts the request's previous services back when dropped. From
/// [`HttpContext::use_new_request_services`].
pub struct RequestServicesScope {
    context: HttpContext,
    previous: usize,
}

impl Drop for RequestServicesScope {
    fn drop(&mut self) {
        self.context.inner.current_scope.store(self.previous, Ordering::SeqCst);
    }
}

impl fmt::Debug for RequestServicesScope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RequestServicesScope")
    }
}

/// `context.RequestServices`: a scope opened when first used.
enum RequestServices {
    Scope(Box<dyn IServiceScope>),
    /// The scope could not be created; each use reports why.
    Failed(Exception),
}

impl IServiceProvider for RequestServices {
    fn resolve(&self, id: &ServiceIdentifier) -> Result<Option<Cow<'_, ServiceInstance>>> {
        match self {
            Self::Scope(scope) => scope.service_provider().resolve(id),
            Self::Failed(error) => Err(error.clone()),
        }
    }

    fn resolve_all(&self, id: &ServiceIdentifier) -> Result<Vec<ServiceInstance>> {
        match self {
            Self::Scope(scope) => scope.service_provider().resolve_all(id),
            Self::Failed(error) => Err(error.clone()),
        }
    }

    fn is_service(&self, id: &ServiceIdentifier) -> bool {
        match self {
            Self::Scope(scope) => scope.service_provider().is_service(id),
            Self::Failed(_) => false,
        }
    }
}

/// `ConnectionInfo`: the connection a request arrived on.
#[derive(Debug, Clone, Default)]
pub struct ConnectionInfo {
    /// `Id`: unique in this process.
    pub id: String,
    /// `RemoteIpAddress` and `RemotePort`
    pub remote_endpoint: Option<SocketAddr>,
    /// `LocalIpAddress` and `LocalPort`
    pub local_endpoint: Option<SocketAddr>,
    /// Whether the connection uses TLS. Requests that don't name a scheme
    /// then have the scheme `https`.
    pub is_https: bool,
}

impl HttpContext {
    /// A context for `request`: `new DefaultHttpContext()`. Servers call
    /// this through [`HostingApplication`](crate::HostingApplication); tests
    /// can use it to run middleware directly.
    pub fn new(
        request: http::Request<RequestBody>,
        connection: Arc<ConnectionInfo>,
        request_number: u64,
        scope_factory: Arc<dyn IServiceScopeFactory>,
    ) -> Self {
        let (mut parts, body) = request.into_parts();
        // HTTP/2 and absolute targets carry the host in the URI.
        if let Some(authority) = parts.uri.authority() {
            let host = authority.as_str().rsplit('@').next().unwrap_or_default();
            if let Ok(value) = HeaderValue::from_str(host) {
                parts.headers.insert(HOST, value);
            }
        }
        let path = crate::path::decode_path(parts.uri.path()).unwrap_or_default();
        let scheme = match parts.uri.scheme_str() {
            None if connection.is_https => Cow::Borrowed("https"),
            None | Some("http") => Cow::Borrowed("http"),
            Some("https") => Cow::Borrowed("https"),
            Some(other) => Cow::Owned(other.to_owned()),
        };
        let discard = parts.method == http::Method::HEAD;
        Self {
            inner: Arc::new(Inner {
                request: Mutex::new(RequestState {
                    method: parts.method,
                    scheme,
                    path_base: PathString::default(),
                    path,
                    query: parts.uri.query().unwrap_or_default().to_owned(),
                    protocol: parts.version,
                    headers: parts.headers,
                    body,
                    route_values: RouteValueDictionary::new(),
                    endpoint: None,
                    max_body_size: None,
                }),
                response: Mutex::new(ResponseState {
                    status_code: StatusCodes::STATUS_200_OK,
                    headers: HeaderMap::new(),
                    started: false,
                    failed: false,
                    exception: None,
                    discard,
                    written: 0,
                    declared_length: None,
                    filter: None,
                    unflushed: false,
                    unfiltered: VecDeque::new(),
                    unfiltered_size: 0,
                    filtered: false,
                    starting_empty: false,
                    first: Bytes::new(),
                    rest: BytesMut::new(),
                    on_starting: Vec::new(),
                    on_completed: Vec::new(),
                    writers: Vec::new(),
                    server: None,
                }),
                entries: Mutex::new(Vec::new()),
                connection: Mutex::new(connection),
                request_number,
                services: ServiceScopes::default(),
                current_scope: AtomicUsize::new(0),
                extra_scopes: AtomicUsize::new(0),
                scope_factory,
                aborted: AtomicBool::new(false),
                aborted_source: OnceLock::new(),
            }),
        }
    }

    pub(crate) fn lock_request(&self) -> MutexGuard<'_, RequestState> {
        self.inner.request.lock()
    }

    pub(crate) fn lock_response(&self) -> MutexGuard<'_, ResponseState> {
        self.inner.response.lock()
    }

    /// `Request`
    pub fn request(&self) -> HttpRequest {
        HttpRequest { context: self.clone() }
    }

    /// `Response`
    pub fn response(&self) -> HttpResponse {
        HttpResponse { context: self.clone() }
    }

    /// `Connection`: a snapshot. Use [`set_connection`](Self::set_connection)
    /// to change it.
    pub fn connection(&self) -> Arc<ConnectionInfo> {
        self.inner.connection.lock().clone()
    }

    /// `Connection.RemoteIpAddress = address` and so on, for tests and for
    /// middleware that knows the client's address better than the server.
    pub fn set_connection(&self, connection: ConnectionInfo) {
        *self.inner.connection.lock() = Arc::new(connection);
    }

    /// `TraceIdentifier`: identifies the request in logs, as
    /// `{connection id}:{request number}`.
    pub fn trace_identifier(&self) -> String {
        format!("{}:{:08X}", self.inner.connection.lock().id, self.inner.request_number)
    }

    /// `RequestServices`: the request's own service scope, created on first
    /// use. Scoped services resolved here live until the request ends.
    pub fn request_services(&self) -> &dyn IServiceProvider {
        let mut scopes = &self.inner.services;
        for _ in 0..self.inner.current_scope.load(Ordering::SeqCst) {
            scopes = scopes.next.get_or_init(Box::default);
        }
        scopes.services.get_or_init(|| match self.inner.scope_factory.create_scope() {
            Ok(scope) => RequestServices::Scope(scope),
            Err(error) => RequestServices::Failed(error),
        })
    }

    /// `RequestServices = scopeFactory.CreateAsyncScope().ServiceProvider`:
    /// gives the request a new service scope until the returned guard is
    /// dropped, so that an error handler doesn't share the scoped services
    /// of the code that failed. Both scopes live until the request ends.
    #[must_use = "the previous services return when this is dropped"]
    pub fn use_new_request_services(&self) -> RequestServicesScope {
        let new = self.inner.extra_scopes.fetch_add(1, Ordering::SeqCst) + 1;
        let previous = self.inner.current_scope.swap(new, Ordering::SeqCst);
        RequestServicesScope { context: self.clone(), previous }
    }

    /// `RequestAborted`: canceled when the client disconnects before the
    /// response is complete. The pipeline keeps running, so pass this to
    /// work that isn't worth finishing.
    pub fn request_aborted(&self) -> CancellationToken {
        let source = self.inner.aborted_source.get_or_init(CancellationTokenSource::new);
        // Checked after publishing the source: see `mark_aborted`.
        if self.is_aborted() {
            source.cancel();
        }
        source.token()
    }

    /// The exception that ended a request started with
    /// [`HostingApplication::process_context`](crate::HostingApplication::process_context),
    /// once.
    pub fn take_unhandled_exception(&self) -> Option<Exception> {
        self.lock_response().exception.take()
    }

    pub(crate) fn is_aborted(&self) -> bool {
        self.inner.aborted.load(Ordering::SeqCst)
    }

    /// The client is gone: cancels `RequestAborted` and drops output.
    pub(crate) fn mark_aborted(&self) {
        self.inner.aborted.store(true, Ordering::SeqCst);
        self.lock_response().discard_buffer();
        if let Some(source) = self.inner.aborted_source.get() {
            source.cancel();
        }
    }

    /// `GetEndpoint()`: the endpoint routing selected, if any.
    pub fn get_endpoint(&self) -> Option<Arc<Endpoint>> {
        self.lock_request().endpoint.clone()
    }

    /// `SetEndpoint(endpoint)`
    pub fn set_endpoint(&self, endpoint: Option<Arc<Endpoint>>) {
        self.lock_request().endpoint = endpoint;
    }

    /// `User`: who sent the request, as authentication found out. An
    /// anonymous user until then. A copy: use [`set_user`](Self::set_user)
    /// to change it.
    pub fn user(&self) -> ClaimsPrincipal {
        match self.features().get::<ClaimsPrincipal>() {
            Some(user) => ClaimsPrincipal::clone(&user),
            None => ClaimsPrincipal::new(ClaimsIdentity::default()),
        }
    }

    /// `User = user`
    pub fn set_user(&self, user: ClaimsPrincipal) {
        self.features().set(user);
    }

    /// `Items`: data shared within the request, by name.
    pub fn items(&self) -> ItemsDictionary<'_> {
        ItemsDictionary { context: self }
    }

    /// `Features`: data shared within the request, by type.
    pub fn features(&self) -> FeatureCollection<'_> {
        FeatureCollection { context: self }
    }

    fn entry<T: Send + Sync + 'static>(&self, key: &EntryKey) -> Option<Arc<T>> {
        let entry = self.inner.entries.lock().iter().find(|(k, _)| k == key).map(|(_, value)| value.clone());
        entry?.downcast().ok()
    }

    fn set_entry(&self, key: EntryKey, value: Option<Arc<dyn Any + Send + Sync>>) {
        let mut entries = self.inner.entries.lock();
        let index = entries.iter().position(|(k, _)| *k == key);
        let old = match (index, value) {
            (Some(i), Some(value)) => Some(std::mem::replace(&mut entries[i].1, value)),
            (Some(i), None) => Some(entries.swap_remove(i).1),
            (None, Some(value)) => {
                entries.push((key, value));
                None
            }
            (None, None) => None,
        };
        drop(entries);
        drop(old); // its destructor may use the context
    }
}

impl fmt::Debug for HttpContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpContext").field("request", &self.request()).field("response", &self.response()).finish()
    }
}

/// `HttpContext.Items`, keyed by name.
pub struct ItemsDictionary<'a> {
    context: &'a HttpContext,
}

impl ItemsDictionary<'_> {
    /// `(T)items[key]`, or `None` when absent or of another type.
    pub fn get<T: Send + Sync + 'static>(&self, key: impl Into<Cow<'static, str>>) -> Option<Arc<T>> {
        self.context.entry(&EntryKey::Item(key.into()))
    }

    /// `items[key] = value`
    pub fn set<T: Send + Sync + 'static>(&self, key: impl Into<Cow<'static, str>>, value: T) {
        self.context.set_entry(EntryKey::Item(key.into()), Some(Arc::new(value)));
    }

    /// `Remove(key)`
    pub fn remove(&self, key: impl Into<Cow<'static, str>>) {
        self.context.set_entry(EntryKey::Item(key.into()), None);
    }
}

/// `IFeatureCollection`, keyed by type.
pub struct FeatureCollection<'a> {
    context: &'a HttpContext,
}

impl FeatureCollection<'_> {
    /// `Get<T>()`
    pub fn get<T: Send + Sync + 'static>(&self) -> Option<Arc<T>> {
        self.context.entry(&EntryKey::Feature(TypeId::of::<T>()))
    }

    /// `Set<T>(feature)`
    pub fn set<T: Send + Sync + 'static>(&self, feature: T) {
        self.context.set_entry(EntryKey::Feature(TypeId::of::<T>()), Some(Arc::new(feature)));
    }

    /// `Set<T>(null)`
    pub fn remove<T: Send + Sync + 'static>(&self) {
        self.context.set_entry(EntryKey::Feature(TypeId::of::<T>()), None);
    }
}

/// `HttpRequest`: the incoming half of an [`HttpContext`].
#[derive(Clone)]
pub struct HttpRequest {
    context: HttpContext,
}

impl HttpRequest {
    /// `HttpContext`
    pub fn http_context(&self) -> &HttpContext {
        &self.context
    }

    /// `Method`
    pub fn method(&self) -> http::Method {
        self.context.lock_request().method.clone()
    }

    /// `Method = method`
    pub fn set_method(&self, method: http::Method) {
        self.context.lock_request().method = method;
    }

    /// `Scheme`: `http` or `https`.
    pub fn scheme(&self) -> String {
        self.context.lock_request().scheme.clone().into_owned()
    }

    /// `Scheme = scheme`
    pub fn set_scheme(&self, scheme: impl Into<String>) {
        self.context.lock_request().scheme = Cow::Owned(scheme.into());
    }

    /// `IsHttps`
    pub fn is_https(&self) -> bool {
        self.context.lock_request().scheme.eq_ignore_ascii_case("https")
    }

    /// `Host`: the `Host` header.
    pub fn host(&self) -> HostString {
        HostString::new(self.headers().get(HOST.as_str()).unwrap_or_default())
    }

    /// `PathBase`: the part of the path the application is mounted at.
    pub fn path_base(&self) -> PathString {
        self.context.lock_request().path_base.clone()
    }

    /// `PathBase = path`
    pub fn set_path_base(&self, path: impl Into<PathString>) {
        self.context.lock_request().path_base = path.into();
    }

    /// `Path`: the rest of the path, percent-decoded.
    pub fn path(&self) -> PathString {
        self.context.lock_request().path.clone()
    }

    /// `Path = path`
    pub fn set_path(&self, path: impl Into<PathString>) {
        self.context.lock_request().path = path.into();
    }

    /// `QueryString`: as sent.
    pub fn query_string(&self) -> QueryString {
        QueryString::new(&self.context.lock_request().query)
    }

    /// `QueryString = query`
    pub fn set_query_string(&self, query: &QueryString) {
        self.context.lock_request().query = query.value().trim_start_matches('?').to_owned();
    }

    /// `Query`: the parsed query string.
    pub fn query(&self) -> QueryCollection {
        QueryCollection::parse(&self.context.lock_request().query)
    }

    /// `Protocol`: such as `HTTP/1.1`.
    pub fn protocol(&self) -> &'static str {
        match self.context.lock_request().protocol {
            http::Version::HTTP_09 => "HTTP/0.9",
            http::Version::HTTP_10 => "HTTP/1.0",
            http::Version::HTTP_2 => "HTTP/2",
            http::Version::HTTP_3 => "HTTP/3",
            _ => "HTTP/1.1",
        }
    }

    /// `Headers`
    pub fn headers(&self) -> HeaderDictionary {
        HeaderDictionary { context: self.context.clone(), response: false }
    }

    /// `Cookies`: the parsed `Cookie` headers.
    pub fn cookies(&self) -> RequestCookieCollection {
        self.headers().with_map(RequestCookieCollection::from_headers)
    }

    /// `ContentType`
    pub fn content_type(&self) -> Option<String> {
        self.headers().get(CONTENT_TYPE.as_str())
    }

    /// `ContentLength`
    pub fn content_length(&self) -> Option<u64> {
        self.headers().content_length()
    }

    /// `HasJsonContentType()`: `application/json` or a type ending in `+json`.
    pub fn has_json_content_type(&self) -> bool {
        self.headers().with_map(|map| {
            map.get(CONTENT_TYPE).and_then(|value| value.to_str().ok()).is_some_and(crate::json::is_json_content_type)
        })
    }

    /// `RouteValues`: a copy of the values routing took from the path.
    pub fn route_values(&self) -> RouteValueDictionary {
        self.context.lock_request().route_values.clone()
    }

    /// `RouteValues[key]`
    pub fn route_value(&self, key: &str) -> Option<String> {
        self.context.lock_request().route_values.get(key).map(str::to_owned)
    }

    /// `RouteValues = values`
    pub fn set_route_values(&self, values: RouteValueDictionary) {
        self.context.lock_request().route_values = values;
    }

    /// Reads the route values in place. Don't use the context inside
    /// `read`: it is locked.
    #[doc(hidden)]
    pub fn with_route_values<R>(&self, read: impl FnOnce(&RouteValueDictionary) -> R) -> R {
        read(&self.context.lock_request().route_values)
    }

    /// Binds the headers to a struct whose field `user_agent` is the
    /// `User-Agent` header.
    pub fn bind_headers<T: DeserializeOwned>(&self) -> Result<T> {
        let headers = self.headers().to_vec();
        values::from_pairs(ValueSource::Header, headers.iter().map(|(n, v)| (n.as_str(), v.as_str())).collect())
    }

    /// `Body`: takes the body. It can be read once; afterwards the
    /// request's body is empty.
    pub fn body(&self) -> RequestBody {
        let mut request = self.context.lock_request();
        let limit = request.max_body_size;
        let body = std::mem::take(&mut request.body);
        match limit {
            Some(limit) => body.with_limit(limit),
            None => body,
        }
    }

    /// `Body = body`, for middleware that decodes or buffers it.
    pub fn set_body(&self, body: impl Into<RequestBody>) {
        self.context.lock_request().body = body.into();
    }

    /// `IHttpMaxRequestBodySizeFeature.MaxRequestBodySize = size`: reading
    /// more fails with a 413 `BadHttpRequestException`. `None` is no limit.
    /// Applies to a body taken afterwards.
    pub fn set_max_request_body_size(&self, size: Option<u64>) {
        self.context.lock_request().max_body_size = Some(size);
    }

    /// Reads the whole body.
    pub async fn read_body_async(&self) -> Result<Bytes> {
        self.body().read_to_end_async().await
    }

    /// Reads the whole body as UTF-8, replacing invalid sequences as
    /// `StreamReader` does.
    pub async fn read_body_as_string_async(&self) -> Result<String> {
        let body = self.read_body_async().await?;
        Ok(String::from_utf8(body.into()).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned()))
    }

    /// `ReadFromJsonAsync<T>()`: fails with `InvalidOperationException` when
    /// the content type isn't JSON and with `JsonException` when the body
    /// isn't a valid `T`.
    pub async fn read_from_json_async<T: DeserializeOwned>(&self) -> Result<T> {
        if !self.has_json_content_type() {
            return Err(Exception::invalid_operation(format!(
                "Unable to read the request as JSON because the request content type '{}' is not a known JSON content type.",
                self.content_type().unwrap_or_default()
            )));
        }
        crate::json::deserialize(&self.read_body_async().await?)
    }
}

impl fmt::Debug for HttpRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let request = self.context.lock_request();
        write!(f, "{} {}{}", request.method, request.path_base, request.path)
    }
}

/// `HttpResponse`: the outgoing half of an [`HttpContext`].
///
/// The response *starts* with the first body write, or with
/// [`start_async`](Self::start_async), or when the pipeline ends. From then
/// on its status code and headers can't change.
#[derive(Clone)]
pub struct HttpResponse {
    context: HttpContext,
}

impl HttpResponse {
    /// `HttpContext`
    pub fn http_context(&self) -> &HttpContext {
        &self.context
    }

    /// `StatusCode`
    pub fn status_code(&self) -> u16 {
        self.context.lock_response().status_code
    }

    /// `StatusCode = code`. Fails with `InvalidOperationException` once the
    /// response has started, and `ArgumentOutOfRangeException` outside
    /// 100–999.
    pub fn set_status_code(&self, status_code: u16) -> Result<()> {
        if !(100..=999).contains(&status_code) {
            return Err(Exception::argument_out_of_range("statusCode", "A status code has three digits."));
        }
        let mut response = self.context.lock_response();
        response.throw_if_started("StatusCode cannot be set because the response has already started.")?;
        response.status_code = status_code;
        Ok(())
    }

    /// `Headers`
    pub fn headers(&self) -> HeaderDictionary {
        HeaderDictionary { context: self.context.clone(), response: true }
    }

    /// `Cookies`: sets and deletes cookies in the client.
    pub fn cookies(&self) -> ResponseCookies {
        ResponseCookies { context: self.context.clone() }
    }

    /// `ContentType`
    pub fn content_type(&self) -> Option<String> {
        self.headers().get(CONTENT_TYPE.as_str())
    }

    /// `ContentType = value`
    pub fn set_content_type(&self, content_type: &str) -> Result<()> {
        self.headers().set(CONTENT_TYPE.as_str(), content_type)
    }

    /// `ContentLength`
    pub fn content_length(&self) -> Option<u64> {
        self.headers().content_length()
    }

    /// `ContentLength = value`. Writing more than this fails, and writing
    /// less closes the connection.
    pub fn set_content_length(&self, length: Option<u64>) -> Result<()> {
        let mut response = self.context.lock_response();
        response.throw_if_started("Headers are read-only, response has already started.")?;
        match length {
            Some(length) => response.headers.insert(http::header::CONTENT_LENGTH, HeaderValue::from(length)),
            None => response.headers.remove(http::header::CONTENT_LENGTH),
        };
        Ok(())
    }

    /// `HasStarted`
    pub fn has_started(&self) -> bool {
        self.context.lock_response().started
    }

    /// `Clear()`: back to an empty 200 response. Fails once the response
    /// has started.
    pub fn clear(&self) -> Result<()> {
        let mut response = self.context.lock_response();
        response.throw_if_started("The response cannot be cleared, it has already started sending.")?;
        response.reset(StatusCodes::STATUS_200_OK);
        Ok(())
    }

    /// `Redirect(location)`: a 302 response.
    pub fn redirect(&self, location: &str) -> Result<()> {
        self.redirect_with(location, false, false)
    }

    /// `Redirect(location, permanent, preserveMethod)`: 301, 302, 307 or 308.
    pub fn redirect_with(&self, location: &str, permanent: bool, preserve_method: bool) -> Result<()> {
        self.headers().set(LOCATION.as_str(), location)?;
        self.set_status_code(match (preserve_method, permanent) {
            (false, false) => StatusCodes::STATUS_302_FOUND,
            (false, true) => StatusCodes::STATUS_301_MOVED_PERMANENTLY,
            (true, false) => StatusCodes::STATUS_307_TEMPORARY_REDIRECT,
            (true, true) => StatusCodes::STATUS_308_PERMANENT_REDIRECT,
        })
    }

    /// `OnStarting(callback)`: runs `callback` just before the headers are
    /// sent, the last chance to change them. Later registrations run first.
    pub fn on_starting<F, Fut>(&self, callback: F) -> Result<()>
    where
        F: FnOnce() -> Fut + Send + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        let mut response = self.context.lock_response();
        response.throw_if_started("OnStarting cannot be set because the response has already started.")?;
        response.on_starting.push(Box::new(move || Box::pin(callback())));
        Ok(())
    }

    /// `OnCompleted(callback)`: runs `callback` once the pipeline has
    /// finished with the response. Later registrations run first; failures
    /// are logged.
    pub fn on_completed<F, Fut>(&self, callback: F)
    where
        F: FnOnce() -> Fut + Send + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        self.context.lock_response().on_completed.push(Box::new(move || Box::pin(callback())));
    }

    /// `StartAsync()`: runs the `OnStarting` callbacks and fixes the status
    /// code and headers. Does nothing if the response has started.
    pub async fn start_async(&self) -> Result<()> {
        self.start(false).await
    }

    /// Starts a response that will have no body. Fails before it starts,
    /// while an error can still be sent, if it declares a length.
    pub(crate) async fn start_empty(&self) -> Result<()> {
        self.start(true).await
    }

    /// For an `OnStarting` callback: whether the pipeline has ended without
    /// writing a body.
    #[doc(hidden)]
    pub fn is_starting_empty(&self) -> bool {
        self.context.lock_response().starting_empty
    }

    /// Rewrites the body from here on: what the application writes goes to
    /// `filter`, and what that makes of it to the client. For middleware
    /// that compresses responses, for example; call it in an
    /// [`on_starting`](Self::on_starting) callback, when the headers are
    /// known.
    ///
    /// `Content-Length` is removed, since the length changes, but the
    /// application must still write as much as it declared. Fails with
    /// `InvalidOperationException` once the response has started, or if it
    /// has a filter.
    pub fn set_body_filter(&self, filter: impl ResponseBodyFilter + 'static) -> Result<()> {
        let mut response = self.context.lock_response();
        response.throw_if_started("The response body cannot be replaced, the response has already started.")?;
        if response.filtered {
            return Err(Exception::invalid_operation("The response body already has a filter."));
        }
        response.declared_length = content_length(&response.headers);
        response.headers.remove(http::header::CONTENT_LENGTH);
        response.filtered = true;
        if !response.discard {
            response.filter = Some(Box::new(filter));
        }
        Ok(())
    }

    async fn start(&self, empty: bool) -> Result<()> {
        loop {
            // The callbacks may register more, and must run unlocked.
            let callback = {
                let mut response = self.context.lock_response();
                if response.started {
                    return Ok(());
                }
                response.starting_empty = empty;
                match response.on_starting.pop() {
                    Some(callback) => callback,
                    None => {
                        if empty {
                            response.check_length()?;
                        }
                        response.started = true;
                        if !response.filtered {
                            response.declared_length = content_length(&response.headers);
                        }
                        return Ok(());
                    }
                }
            };
            callback().await?;
        }
    }

    /// `FlushAsync()`: starts the response and sends what has been written.
    /// Writes are sent as soon as the pipeline waits for something, so this
    /// is only needed to send the headers before there is a body, or to send
    /// what was written before long work that never waits.
    pub async fn flush_async(&self) -> Result<()> {
        self.start_async().await?;
        self.filter_written().await?;
        {
            let mut response = self.context.lock_response();
            response.flush_filter()?;
            if let Some(server) = response.server.take() {
                server.wake();
            }
        }
        // The pipeline and the server take turns: this is the server's.
        let mut yielded = false;
        std::future::poll_fn(|cx| {
            if std::mem::replace(&mut yielded, true) {
                return Poll::Ready(());
            }
            cx.waker().wake_by_ref();
            Poll::Pending
        })
        .await;
        Ok(())
    }

    /// `WriteAsync(text)`: writes UTF-8 text to the body, starting the
    /// response. Completes at once while less than 64 KiB is waiting to be
    /// sent. Writes after the client disconnects do nothing.
    pub async fn write_async(&self, text: impl Into<String>) -> Result<()> {
        self.write_bytes_async(text.into()).await
    }

    /// `Body.WriteAsync(buffer)`: like [`write_async`](Self::write_async),
    /// for bytes.
    pub async fn write_bytes_async(&self, data: impl Into<Bytes>) -> Result<()> {
        let data = data.into();
        self.start_async().await?;
        if data.is_empty() {
            return Ok(());
        }
        {
            let mut response = self.context.lock_response();
            if !response.allows_body() {
                return Err(Exception::invalid_operation(format!(
                    "Writing to the response body is invalid for responses with status code {}.",
                    response.status_code
                )));
            }
            let written = response.written + data.len() as u64;
            if let Some(length) = response.declared_length.filter(|length| written > *length) {
                return Err(Exception::invalid_operation(format!(
                    "Response Content-Length mismatch: too many bytes written ({written} of {length})."
                )));
            }
            response.write(data)?;
            // Set only while the server waits, so for a write from another task.
            if let Some(server) = response.server.take() {
                server.wake();
            }
            if !response.is_filtering() && response.buffered() < MAX_BUFFERED {
                return Ok(());
            }
        }
        self.wait_for_room().await;
        self.filter_written().await
    }

    /// Waits until the filter, if any, has had what was written so far. Lets
    /// other requests have a turn after each piece.
    pub(crate) async fn filter_written(&self) -> Result<()> {
        let end = {
            let response = self.context.lock_response();
            if !response.is_filtering() {
                return Ok(());
            }
            response.written
        };
        loop {
            tokio::task::yield_now().await;
            {
                let mut response = self.context.lock_response();
                // Others that write or the server may have done it.
                if response.written - response.unfiltered_size < end {
                    response.filter_next()?;
                    if let Some(server) = response.server.take() {
                        server.wake();
                    }
                }
                if response.written - response.unfiltered_size >= end && response.buffered() < MAX_BUFFERED {
                    return Ok(());
                }
            }
            self.wait_for_room().await;
        }
    }

    /// Waits until less than [`MAX_BUFFERED`] is waiting to be sent.
    async fn wait_for_room(&self) {
        poll_fn(|cx| {
            let mut response = self.context.lock_response();
            if response.discard || response.buffered() < MAX_BUFFERED {
                return Poll::Ready(());
            }
            if !response.writers.iter().any(|waker| waker.will_wake(cx.waker())) {
                response.writers.push(cx.waker().clone());
            }
            Poll::Pending
        })
        .await;
    }

    /// `WriteAsJsonAsync(value)`: writes `value` as the JSON body, with
    /// `Content-Type: application/json; charset=utf-8` unless one is set.
    pub async fn write_as_json_async<T: Serialize + ?Sized>(&self, value: &T) -> Result<()> {
        let json = crate::json::serialize(value);
        let json = json?;
        self.write_content(crate::json::CONTENT_TYPE, json, false).await
    }

    /// Writes a body, setting its content type unless `replace` is false
    /// and one is set. More can be written after it, so its length is not
    /// declared; the server adds it if the response ends without waiting.
    pub(crate) async fn write_content(&self, content_type: &str, body: Bytes, replace: bool) -> Result<()> {
        if !self.has_started() && (replace || self.content_type().is_none()) {
            self.set_content_type(content_type)?;
        }
        self.write_bytes_async(body).await
    }
}

impl fmt::Debug for HttpResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let response = self.context.lock_response();
        write!(f, "{}{}", response.status_code, if response.started { " (started)" } else { "" })
    }
}
