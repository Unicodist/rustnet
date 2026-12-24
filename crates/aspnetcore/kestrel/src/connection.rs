//! One connection: hyper's HTTP/1.1 state machine, with Kestrel's timeouts.

use crate::options::KestrelServerLimits;
use bytes::Bytes;
use http::header::{HOST, HeaderValue, SERVER};
use http::uri::{Scheme, Uri};
use http_body::{Body, Frame, SizeHint};
use hyper::body::Incoming;
use hyper::rt::{Read, ReadBufCursor, Write};
use hyper::server::conn::http1;
use hyper::service::Service;
use hyper_util::rt::TokioIo;
use parking_lot::Mutex;
use rustnet_aspnetcore_http::{
    ConnectionInfo, HostingApplication, ProcessRequest, RequestBody, ResponseAborted, ResponseBody,
    bad_http_request_exception,
};
use rustnet_system::Exception;
use std::future::Future;
use std::io::{self, IoSlice};
use std::pin::{Pin, pin};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::net::TcpStream;
use tokio::time::{Instant, Sleep, sleep_until};
use tokio_util::sync::CancellationToken;

/// What the connections of a server share.
pub(crate) struct Shared {
    pub application: Arc<HostingApplication>,
    pub limits: KestrelServerLimits,
    pub add_server_header: bool,
    /// Stop after the request in progress.
    pub stopping: CancellationToken,
    /// Stop now.
    pub abort: CancellationToken,
}

/// What a connection is waiting for, and until when.
#[derive(Clone, Copy)]
enum Phase {
    /// For a request to begin.
    Idle(Option<Instant>),
    /// For the rest of a request's headers.
    Headers(Option<Instant>),
    /// For the application, which has no time limit.
    Busy,
    /// For the client to take the end of a response. Limited by
    /// [`State::stalled`].
    Sending,
}

struct State {
    phase: Phase,
    /// When a client that takes nothing of the response is given up on.
    /// Set while a write waits.
    stalled: Option<Instant>,
}

struct Timeouts {
    state: Mutex<State>,
    keep_alive: Duration,
    headers: Duration,
}

impl Timeouts {
    fn idle(&self) {
        self.state.lock().phase = Phase::Idle(Instant::now().checked_add(self.keep_alive));
    }

    /// Everything written has been handed to the socket.
    fn flushed(&self) {
        if matches!(self.state.lock().phase, Phase::Sending) {
            self.idle();
        }
    }

    fn received(&self) {
        let mut state = self.state.lock();
        if matches!(state.phase, Phase::Idle(_)) {
            state.phase = Phase::Headers(Instant::now().checked_add(self.headers));
        }
    }

    fn busy(&self) {
        self.state.lock().phase = Phase::Busy;
    }

    fn sending(&self) {
        self.state.lock().phase = Phase::Sending;
    }

    fn deadline(&self) -> Option<Instant> {
        let state = self.state.lock();
        let phase = match state.phase {
            Phase::Idle(deadline) | Phase::Headers(deadline) => deadline,
            Phase::Busy | Phase::Sending => None,
        };
        phase.into_iter().chain(state.stalled).min()
    }

    /// The socket took some of the response, or has no room for it.
    fn wrote(&self, progress: bool) {
        let mut state = self.state.lock();
        if progress {
            state.stalled = None;
        } else if state.stalled.is_none() {
            state.stalled = Instant::now().checked_add(self.keep_alive);
        }
    }
}

/// Serves `stream` until it closes.
pub(crate) async fn serve(stream: TcpStream, info: ConnectionInfo, shared: Arc<Shared>) {
    let limits = &shared.limits;
    let timeouts = Arc::new(Timeouts {
        state: Mutex::new(State { phase: Phase::Busy, stalled: None }),
        keep_alive: limits.keep_alive_timeout,
        headers: limits.request_headers_timeout,
    });
    timeouts.idle();
    let head_size = limits.max_request_headers_total_size.saturating_add(limits.max_request_line_size);
    let mut builder = http1::Builder::new();
    builder
        .max_headers(limits.max_request_header_count)
        .max_header_size(head_size)
        // The read buffer must hold the head; hyper wants at least 8 KiB.
        .max_buf_size(head_size.max(64 * 1024));
    let io = TimedIo { io: TokioIo::new(stream), timeouts: timeouts.clone() };
    let service = Requests {
        shared: shared.clone(),
        info: Arc::new(info),
        timeouts: timeouts.clone(),
        requests: AtomicU64::new(0),
    };
    let mut connection = pin!(builder.serve_connection(io, service));
    let mut timer = pin!(sleep_until(timeouts.deadline().unwrap_or_else(Instant::now)));
    let mut stopping = pin!(shared.stopping.cancelled());
    let mut abort = pin!(shared.abort.cancelled());
    let mut is_stopping = false;
    std::future::poll_fn(|cx| {
        if abort.as_mut().poll(cx).is_ready() {
            return Poll::Ready(());
        }
        if !is_stopping && stopping.as_mut().poll(cx).is_ready() {
            is_stopping = true;
            connection.as_mut().graceful_shutdown();
        }
        // An error means the client left or broke the protocol; hyper has
        // answered what can be answered.
        if connection.as_mut().poll(cx).is_ready() {
            return Poll::Ready(());
        }
        poll_deadline(&timeouts, timer.as_mut(), cx)
    })
    .await;
}

/// Ready once the current phase has lasted too long. The timer moves only
/// when it would fire late, so a busy connection seldom touches it.
fn poll_deadline(timeouts: &Timeouts, mut timer: Pin<&mut Sleep>, cx: &mut Context<'_>) -> Poll<()> {
    let Some(deadline) = timeouts.deadline() else { return Poll::Pending };
    if deadline < timer.deadline() {
        timer.as_mut().reset(deadline);
    }
    while timer.as_mut().poll(cx).is_ready() {
        if timer.deadline() >= deadline {
            return Poll::Ready(());
        }
        timer.as_mut().reset(deadline);
    }
    Poll::Pending
}

/// The socket, noting when a request begins to arrive.
struct TimedIo {
    io: TokioIo<TcpStream>,
    timeouts: Arc<Timeouts>,
}

impl Read for TimedIo {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: ReadBufCursor<'_>) -> Poll<io::Result<()>> {
        let result = Pin::new(&mut self.io).poll_read(cx, buf);
        if let Poll::Ready(Ok(())) = result {
            self.timeouts.received();
        }
        result
    }
}

impl Write for TimedIo {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        let result = Pin::new(&mut self.io).poll_write(cx, buf);
        self.timeouts.wrote(result.is_ready());
        result
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        // hyper flushes the socket once its own buffer is empty.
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
        let result = Pin::new(&mut self.io).poll_write_vectored(cx, bufs);
        self.timeouts.wrote(result.is_ready());
        result
    }
}

/// Hands each request of a connection to the application.
struct Requests {
    shared: Arc<Shared>,
    info: Arc<ConnectionInfo>,
    timeouts: Arc<Timeouts>,
    requests: AtomicU64,
}

impl Service<hyper::Request<Incoming>> for Requests {
    type Response = hyper::Response<TimedBody>;
    type Error = ResponseAborted;
    type Future = Respond;

    fn call(&self, request: hyper::Request<Incoming>) -> Respond {
        self.timeouts.busy();
        let sending = SendingOnDrop(self.timeouts.clone());
        let add_server_header = self.shared.add_server_header;
        // HTTP/1.1 requires exactly one Host. Proxies may read two apart.
        let mut hosts = request.headers().get_all(HOST).iter();
        let (host, another) = (hosts.next(), hosts.next());
        let bad_host = (request.version() == http::Version::HTTP_11 && host.is_none()) || another.is_some();
        if bad_host {
            return Respond { process: None, add_server_header, sending: Some(sending) };
        }
        let limit = self.shared.limits.max_request_body_size;
        let mut request = request.map(|body| {
            if body.is_end_stream() {
                RequestBody::empty()
            } else {
                RequestBody::from_body(IncomingBody(body)).with_limit(limit)
            }
        });
        if request.uri().scheme().is_some_and(|scheme| *scheme != Scheme::HTTP) {
            // The client wrote this. What counts is that the connection is
            // not encrypted.
            let mut target = std::mem::take(request.uri_mut()).into_parts();
            target.scheme = Some(Scheme::HTTP);
            // Only the scheme changed, so the parts still fit together.
            *request.uri_mut() = Uri::from_parts(target).unwrap_or_default();
        }
        let number = self.requests.fetch_add(1, Ordering::Relaxed) + 1;
        let process = self.shared.application.process_request(request, self.info.clone(), number);
        Respond { process: Some(process), add_server_header, sending: Some(sending) }
    }
}

struct Respond {
    /// `None` answers 400.
    process: Option<ProcessRequest>,
    add_server_header: bool,
    sending: Option<SendingOnDrop>,
}

impl Future for Respond {
    type Output = Result<hyper::Response<TimedBody>, ResponseAborted>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let response = match &mut self.process {
            Some(process) => std::task::ready!(Pin::new(process).poll(cx))?.map(Some),
            None => {
                let mut response = hyper::Response::new(None);
                *response.status_mut() = http::StatusCode::BAD_REQUEST;
                response.headers_mut().insert(http::header::CONNECTION, HeaderValue::from_static("close"));
                response
            }
        };
        let sending = self.sending.take();
        let mut response = response.map(|body| TimedBody { body, failure: None, _sending: sending });
        if self.add_server_header {
            response.headers_mut().entry(SERVER).or_insert(HeaderValue::from_static("Kestrel"));
        }
        Poll::Ready(Ok(response))
    }
}

/// Notes when hyper has taken the whole response. The keep-alive timeout
/// starts when the socket has it too, however long the client takes.
struct SendingOnDrop(Arc<Timeouts>);

impl Drop for SendingOnDrop {
    fn drop(&mut self) {
        self.0.sending();
    }
}

struct TimedBody {
    body: Option<ResponseBody>,
    /// Why the response broke off, until what came before it is sent.
    failure: Option<ResponseAborted>,
    _sending: Option<SendingOnDrop>,
}

impl Body for TimedBody {
    type Data = Bytes;
    type Error = ResponseAborted;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, ResponseAborted>>> {
        if let Some(failure) = self.failure.take() {
            return Poll::Ready(Some(Err(failure)));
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
            frame => Poll::Ready(frame),
        }
    }

    fn is_end_stream(&self) -> bool {
        self.body.as_ref().is_none_or(Body::is_end_stream)
    }

    fn size_hint(&self) -> SizeHint {
        self.body.as_ref().map_or_else(|| SizeHint::with_exact(0), Body::size_hint)
    }
}

/// The request body as it arrives.
struct IncomingBody(Incoming);

impl Body for IncomingBody {
    type Data = Bytes;
    type Error = Exception;

    fn poll_frame(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<Frame<Bytes>, Exception>>> {
        Pin::new(&mut self.0).poll_frame(cx).map_err(|error| {
            let message = if error.is_parse() || error.is_user() {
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
