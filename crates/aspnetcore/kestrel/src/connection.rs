//! One connection: hyper's HTTP/1.1 or HTTP/2 state machine, with Kestrel's
//! timeouts.

use crate::options::KestrelServerLimits;
use crate::timeouts::{Timeouts, Waiting};
use bytes::{Buf, Bytes};
use h2::Reason;
use http::header::{COOKIE, HOST, HeaderMap, HeaderValue, SERVER};
use http::uri::{Scheme, Uri};
use http_body::{Body, Frame, SizeHint};
use hyper::body::Incoming;
use hyper::rt::{Executor, Read, ReadBufCursor, Write};
use hyper::server::conn::{http1, http2};
use hyper::service::Service;
use hyper_util::rt::{TokioIo, TokioTimer};
use rustnet_aspnetcore_http::{
    ConnectionInfo, HostingApplication, ProcessRequest, RequestBody, ResponseAborted, ResponseBody,
    bad_http_request_exception,
};
use rustnet_system::Exception;
use std::fmt;
use std::future::Future;
use std::io::{self, IoSlice};
use std::pin::{Pin, pin};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;
use tokio::time::{Instant, sleep_until};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

/// What the connections of a server share.
pub(crate) struct Shared {
    pub application: Arc<HostingApplication>,
    pub limits: KestrelServerLimits,
    pub add_server_header: bool,
    pub allow_alternate_schemes: bool,
    /// The listeners, connections and HTTP/2 requests.
    pub tasks: TaskTracker,
    /// Stop after the requests in progress.
    pub stopping: CancellationToken,
    /// Stop now.
    pub abort: CancellationToken,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Protocol {
    Http1,
    Http2,
}

/// A year. hyper adds its timeouts to the time without checking for overflow.
const FAR: Duration = Duration::from_secs(365 * 24 * 60 * 60);

/// Kestrel's `MaxResponseBufferSize`, per request.
const MAX_SEND_BUFFER: usize = 64 * 1024;

/// Kestrel's `MinResponseDataRate`: 240 bytes per second.
const MIN_RESPONSE_DATA_RATE: f64 = 240.0;

/// Serves `stream`, whose TLS handshake is over, until it closes.
pub(crate) async fn serve<S>(
    stream: S,
    timeouts: Arc<Timeouts>,
    protocol: Protocol,
    info: ConnectionInfo,
    shared: Arc<Shared>,
) where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    timeouts.idle();
    let limits = &shared.limits;
    let service = Requests {
        shared: shared.clone(),
        protocol,
        info: Arc::new(info),
        timeouts: timeouts.clone(),
        requests: AtomicU64::new(0),
    };
    let head_size = limits.max_request_headers_total_size.saturating_add(limits.max_request_line_size);
    match protocol {
        Protocol::Http1 => {
            let mut builder = http1::Builder::new();
            builder
                .max_headers(limits.max_request_header_count)
                .max_header_size(head_size)
                // The read buffer must hold the head; hyper wants at least 8 KiB.
                .max_buf_size(head_size.max(64 * 1024));
            let io = TimedIo { io: TokioIo::new(stream), timeouts: timeouts.clone() };
            let connection = pin!(builder.serve_connection(io, service));
            drive(connection, |connection| connection.graceful_shutdown(), &timeouts, &shared, protocol).await;
        }
        Protocol::Http2 => {
            let http2 = &limits.http2;
            let mut builder = http2::Builder::new(Tracked(shared.tasks.clone()));
            builder
                .timer(TokioTimer::new())
                .max_concurrent_streams(http2.max_streams_per_connection)
                .header_table_size(http2.header_table_size)
                .max_frame_size(http2.max_frame_size)
                .initial_connection_window_size(http2.initial_connection_window_size)
                .initial_stream_window_size(http2.initial_stream_window_size)
                .max_header_list_size(u32::try_from(head_size).unwrap_or(u32::MAX))
                .max_send_buf_size(MAX_SEND_BUFFER)
                .keep_alive_interval((http2.keep_alive_ping_delay < FAR).then_some(http2.keep_alive_ping_delay))
                .keep_alive_timeout(http2.keep_alive_ping_timeout.min(FAR));
            let connection = pin!(builder.serve_connection(TokioIo::new(stream), service));
            drive(connection, |connection| connection.graceful_shutdown(), &timeouts, &shared, protocol).await;
        }
    }
}

/// Runs `connection` until it ends, takes too long or the server stops.
async fn drive<C: Future>(
    mut connection: Pin<&mut C>,
    shut_down: impl Fn(Pin<&mut C>),
    timeouts: &Timeouts,
    shared: &Shared,
    protocol: Protocol,
) {
    let mut timer = pin!(sleep_until(timeouts.first_deadline()));
    let mut stopping = pin!(shared.stopping.cancelled());
    let mut abort = pin!(shared.abort.cancelled());
    let mut is_stopping = false;
    std::future::poll_fn(|cx| {
        if abort.as_mut().poll(cx).is_ready() {
            return Poll::Ready(());
        }
        let mut close = !is_stopping && stopping.as_mut().poll(cx).is_ready();
        loop {
            if close {
                is_stopping = true;
                shut_down(connection.as_mut());
                if protocol == Protocol::Http2 {
                    timeouts.closing();
                }
            }
            timeouts.register(cx);
            // An error means the client left or broke the protocol; hyper
            // has answered what can be answered.
            if connection.as_mut().poll(cx).is_ready() {
                return Poll::Ready(());
            }
            if timeouts.poll_expired(timer.as_mut(), cx).is_pending() {
                return Poll::Pending;
            }
            if protocol == Protocol::Http1 || is_stopping || !timeouts.is_idle() {
                return Poll::Ready(());
            }
            // Tell an idle HTTP/2 client before closing, so that it doesn't
            // send a request into a closing connection.
            close = true;
        }
    })
    .await;
}

/// Runs HTTP/2 requests as tasks that `stop_async` waits for.
#[derive(Clone)]
struct Tracked(TaskTracker);

impl<F> Executor<F> for Tracked
where
    F: Future<Output = ()> + Send + 'static,
{
    fn execute(&self, future: F) {
        self.0.spawn(future);
    }
}

/// The TCP connection, noting whether the client takes what is sent.
pub(crate) struct Socket {
    stream: TcpStream,
    timeouts: Arc<Timeouts>,
}

impl Socket {
    pub fn new(stream: TcpStream, timeouts: Arc<Timeouts>) -> Self {
        Self { stream, timeouts }
    }
}

/// What a write reports to [`Timeouts::wrote`].
fn taken(result: &Poll<io::Result<usize>>) -> Option<usize> {
    match result {
        Poll::Ready(result) => Some(*result.as_ref().unwrap_or(&0)),
        Poll::Pending => None,
    }
}

impl AsyncRead for Socket {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_read(cx, buf)
    }
}

impl AsyncWrite for Socket {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        let result = Pin::new(&mut self.stream).poll_write(cx, buf);
        self.timeouts.wrote(taken(&result));
        result
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }

    fn is_write_vectored(&self) -> bool {
        self.stream.is_write_vectored()
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        let result = Pin::new(&mut self.stream).poll_write_vectored(cx, bufs);
        self.timeouts.wrote(taken(&result));
        result
    }
}

/// An HTTP/1.1 connection, noting when a request begins to arrive and when
/// a response has left.
struct TimedIo<S> {
    io: TokioIo<S>,
    timeouts: Arc<Timeouts>,
}

impl<S: AsyncRead + Unpin> Read for TimedIo<S> {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: ReadBufCursor<'_>) -> Poll<io::Result<()>> {
        let result = Pin::new(&mut self.io).poll_read(cx, buf);
        if let Poll::Ready(Ok(())) = result {
            self.timeouts.received();
        }
        result
    }
}

impl<S: AsyncWrite + Unpin> Write for TimedIo<S> {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.io).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        // hyper flushes the connection once its own buffer is empty.
        let result = Pin::new(&mut self.io).poll_flush(cx);
        if result.is_ready() {
            self.timeouts.flushed();
        }
        result
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_shutdown(cx)
    }

    fn is_write_vectored(&self) -> bool {
        self.io.is_write_vectored()
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.io).poll_write_vectored(cx, bufs)
    }
}

/// Hands each request of a connection to the application.
struct Requests {
    shared: Arc<Shared>,
    protocol: Protocol,
    info: Arc<ConnectionInfo>,
    timeouts: Arc<Timeouts>,
    requests: AtomicU64,
}

impl Requests {
    /// Whether the request must be refused, and how.
    fn check(&self, request: &hyper::Request<Incoming>) -> Option<Refusal> {
        let headers = request.headers();
        let mut hosts = headers.get_all(HOST).iter();
        let (host, another) = (hosts.next(), hosts.next());
        // HTTP/1.1 requires exactly one Host. Proxies may read two apart.
        if (request.version() == http::Version::HTTP_11 && host.is_none()) || another.is_some() {
            return Some(Refusal::Status(http::StatusCode::BAD_REQUEST));
        }
        if self.protocol == Protocol::Http1 {
            return None;
        }
        // Requests whose client left keep running, and a client could reset
        // one after the other. Every request holds `info`.
        let limit = (self.shared.limits.http2.max_streams_per_connection as usize).saturating_mul(2);
        if Arc::strong_count(&self.info) > limit {
            return Some(Refusal::Reset(Reason::ENHANCE_YOUR_CALM));
        }
        if headers.len() > self.shared.limits.max_request_header_count {
            return Some(Refusal::Status(http::StatusCode::REQUEST_HEADER_FIELDS_TOO_LARGE));
        }
        if !self.shared.allow_alternate_schemes && request.uri().scheme().is_some_and(|scheme| *scheme != self.scheme())
        {
            return Some(Refusal::Reset(Reason::PROTOCOL_ERROR));
        }
        None
    }

    fn scheme(&self) -> Scheme {
        if self.info.is_https { Scheme::HTTPS } else { Scheme::HTTP }
    }
}

impl Service<hyper::Request<Incoming>> for Requests {
    type Response = hyper::Response<TimedBody>;
    type Error = RequestError;
    type Future = Respond;

    fn call(&self, request: hyper::Request<Incoming>) -> Respond {
        let number = self.requests.fetch_add(1, Ordering::Relaxed) + 1;
        let running = Running::new(self.timeouts.clone(), self.protocol);
        let add_server_header = self.shared.add_server_header;
        if let Some(refusal) = self.check(&request) {
            return Respond { process: Err(refusal), add_server_header, running: Some(running) };
        }
        let limit = self.shared.limits.max_request_body_size;
        let protocol = self.protocol;
        let mut request = request.map(|body| {
            if body.is_end_stream() {
                RequestBody::empty()
            } else {
                RequestBody::from_body(IncomingBody(body, protocol)).with_limit(limit)
            }
        });
        if protocol == Protocol::Http2 {
            join_cookies(request.headers_mut());
        }
        let scheme = self.scheme();
        if protocol == Protocol::Http1 && request.uri().scheme().is_some_and(|claimed| *claimed != scheme) {
            // The client wrote this. What counts is whether the connection
            // is encrypted.
            let mut target = std::mem::take(request.uri_mut()).into_parts();
            target.scheme = Some(scheme);
            // Only the scheme changed, so the parts still fit together.
            *request.uri_mut() = Uri::from_parts(target).unwrap_or_default();
        }
        let process = self.shared.application.process_request(request, self.info.clone(), number);
        Respond { process: Ok(process), add_server_header, running: Some(running) }
    }
}

/// HTTP/2 clients may send each cookie in a header of its own. Applications
/// expect one (RFC 9113, section 8.2.3).
fn join_cookies(headers: &mut HeaderMap) {
    if headers.get_all(COOKIE).iter().nth(1).is_none() {
        return;
    }
    let cookies: Vec<&[u8]> = headers.get_all(COOKIE).iter().map(HeaderValue::as_bytes).collect();
    // What valid values are joined with is valid too.
    if let Ok(joined) = HeaderValue::from_bytes(&cookies.join(&b"; "[..])) {
        headers.insert(COOKIE, joined);
    }
}

/// An answer that never reaches the application.
#[derive(Clone, Copy)]
enum Refusal {
    Status(http::StatusCode),
    /// `RST_STREAM`
    Reset(Reason),
}

/// Why a request gets no (complete) response. hyper closes an HTTP/1.1
/// connection for it, and resets an HTTP/2 stream with the reason it finds.
#[derive(Debug)]
pub(crate) enum RequestError {
    Aborted(ResponseAborted),
    Reset(h2::Error),
}

impl fmt::Display for RequestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Aborted(error) => error.fmt(f),
            Self::Reset(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for RequestError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Aborted(_) => None,
            Self::Reset(error) => Some(error),
        }
    }
}

struct Respond {
    process: Result<ProcessRequest, Refusal>,
    add_server_header: bool,
    running: Option<Running>,
}

impl Future for Respond {
    type Output = Result<hyper::Response<TimedBody>, RequestError>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let protocol = self.running.as_ref().map(|running| running.protocol);
        let response = match &mut self.process {
            Ok(process) => std::task::ready!(Pin::new(process).poll(cx)).map_err(RequestError::Aborted)?.map(Some),
            Err(Refusal::Status(status)) => {
                let mut response = hyper::Response::new(None);
                *response.status_mut() = *status;
                if protocol == Some(Protocol::Http1) {
                    response.headers_mut().insert(http::header::CONNECTION, HeaderValue::from_static("close"));
                }
                response
            }
            Err(Refusal::Reset(reason)) => return Poll::Ready(Err(RequestError::Reset((*reason).into()))),
        };
        let running = self.running.take();
        let mut response = response.map(|body| TimedBody { body, failure: None, running });
        if !response.body().is_end_stream() {
            if let Some(running) = response.body_mut().http2() {
                running.room = running.timeouts.waiting(running.due);
            }
        }
        if self.add_server_header {
            response.headers_mut().entry(SERVER).or_insert(HeaderValue::from_static("Kestrel"));
        }
        Poll::Ready(Ok(response))
    }
}

/// A request in progress, from its headers until hyper has taken the whole
/// response.
struct Running {
    timeouts: Arc<Timeouts>,
    protocol: Protocol,
    /// HTTP/2: the client must make room for more. hyper asks for data only
    /// when it has.
    room: Option<Waiting>,
    /// When a client at the lowest accepted speed has the data so far.
    due: Instant,
}

impl Running {
    fn new(timeouts: Arc<Timeouts>, protocol: Protocol) -> Self {
        timeouts.request_started();
        Self { timeouts, protocol, room: None, due: Instant::now() }
    }

    /// HTTP/2: `size` more bytes are for the client to take. The result
    /// lasts until it has.
    fn waiting(&mut self, size: usize) -> Option<Waiting> {
        self.due = self.due.max(Instant::now()) + Duration::from_secs_f64(size as f64 / MIN_RESPONSE_DATA_RATE);
        self.room = self.timeouts.waiting(self.due);
        self.timeouts.waiting(self.due)
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        match self.protocol {
            // The keep-alive timeout starts when the socket has the response
            // too, however long the client takes.
            Protocol::Http1 => self.timeouts.sending(),
            Protocol::Http2 => {
                self.room = None;
                self.timeouts.request_ended();
            }
        }
    }
}

pub(crate) struct TimedBody {
    body: Option<ResponseBody>,
    /// Why the response broke off, until what came before it is sent.
    failure: Option<ResponseAborted>,
    running: Option<Running>,
}

/// A part of a response. It lives until all of it is in the connection's
/// buffer, which over HTTP/2 the client can put off.
pub(crate) struct Part {
    data: Bytes,
    _waiting: Option<Waiting>,
}

impl Buf for Part {
    fn remaining(&self) -> usize {
        self.data.remaining()
    }

    fn chunk(&self) -> &[u8] {
        self.data.chunk()
    }

    fn advance(&mut self, count: usize) {
        self.data.advance(count);
    }

    fn copy_to_bytes(&mut self, size: usize) -> Bytes {
        self.data.copy_to_bytes(size)
    }
}

impl TimedBody {
    fn http2(&mut self) -> Option<&mut Running> {
        self.running.as_mut().filter(|running| running.protocol == Protocol::Http2)
    }
}

impl Body for TimedBody {
    type Data = Part;
    type Error = RequestError;

    fn poll_frame(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<Frame<Part>, RequestError>>> {
        if let Some(running) = self.http2() {
            running.room = None;
        }
        if let Some(failure) = self.failure.take() {
            return Poll::Ready(Some(Err(RequestError::Aborted(failure))));
        }
        let Some(body) = &mut self.body else { return Poll::Ready(None) };
        match std::task::ready!(Pin::new(body).poll_frame(cx)) {
            Some(Err(failure)) => {
                // An error makes hyper close the connection right away.
                // Pending lets it send what it has buffered first.
                self.failure = Some(failure);
                cx.waker().wake_by_ref();
                Poll::Pending
            }
            Some(Ok(frame)) => {
                let size = frame.data_ref().map_or(0, Bytes::len);
                let mut waiting = self.http2().and_then(|running| running.waiting(size));
                Poll::Ready(Some(Ok(frame.map_data(|data| Part { data, _waiting: waiting.take() }))))
            }
            None => Poll::Ready(None),
        }
    }

    fn is_end_stream(&self) -> bool {
        self.failure.is_none() && self.body.as_ref().is_none_or(Body::is_end_stream)
    }

    fn size_hint(&self) -> SizeHint {
        self.body.as_ref().map_or_else(|| SizeHint::with_exact(0), Body::size_hint)
    }
}

/// The request body as it arrives.
struct IncomingBody(Incoming, Protocol);

impl Body for IncomingBody {
    type Data = Bytes;
    type Error = Exception;

    fn poll_frame(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<Frame<Bytes>, Exception>>> {
        let protocol = self.1;
        Pin::new(&mut self.0).poll_frame(cx).map_err(|error| {
            let message = if protocol == Protocol::Http2 {
                "The client reset the request stream."
            } else if error.is_parse() || error.is_user() {
                "The request body is malformed."
            } else {
                "Unexpected end of request content."
            };
            bad_http_request_exception(message, 400).with_inner(Exception::io(error.to_string()))
        })
    }

    fn is_end_stream(&self) -> bool {
        self.0.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.0.size_hint()
    }
}
