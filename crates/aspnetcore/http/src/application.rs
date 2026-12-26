//! `HostingApplication`: runs the pipeline for each request.

use crate::context::ResponseState;
use crate::headers::content_length;
use crate::{
    BadHttpRequestExceptionExt, ConnectionInfo, HttpContext, HttpTask, RequestBody, RequestDelegate, StatusCodes,
};
use bytes::Bytes;
use http::header::{CONNECTION, CONTENT_LENGTH, HeaderValue};
use http_body::{Body, Frame, SizeHint};
use rustnet_extensions_dependency_injection_abstractions::IServiceScopeFactory;
use rustnet_extensions_logging_abstractions::{
    ILogger, ILoggerFactory, LogLevel, LogState, LogValue, LoggerScopeFutureExt, log_debug, log_error, log_information,
};
use rustnet_system::{Exception, ExceptionKind, Result};
use std::any::Any;
use std::fmt;
use std::future::Future;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Instant;
use tokio_util::task::TaskTracker;

/// `HostingApplication` (`IHttpApplication<TContext>`): an application's
/// pipeline as a server sees it. [`process_request`](Self::process_request)
/// turns an `http` request into a response.
///
/// The future it returns, and then the response body, run the pipeline
/// themselves: nothing is spawned for a request. If the server drops either
/// before the pipeline has finished (the client disconnected),
/// `RequestAborted` is canceled and the pipeline moves to a task of its own
/// to run to its end, as in .NET.
pub struct HostingApplication {
    pipeline: RequestDelegate,
    scope_factory: Arc<dyn IServiceScopeFactory>,
    diagnostics: Arc<dyn ILogger>,
    server: Arc<dyn ILogger>,
    tracker: TaskTracker,
}

impl HostingApplication {
    /// The application for `pipeline`, which logs through `loggers`.
    pub fn new(
        pipeline: RequestDelegate,
        scope_factory: Arc<dyn IServiceScopeFactory>,
        loggers: &dyn ILoggerFactory,
    ) -> Self {
        Self {
            pipeline,
            scope_factory,
            diagnostics: loggers.create_logger("Microsoft.AspNetCore.Hosting.Diagnostics"),
            server: loggers.create_logger("Microsoft.AspNetCore.Server.Kestrel"),
            tracker: TaskTracker::new(),
        }
    }

    /// Waits until every pipeline that outlived its connection has ended.
    pub async fn wait_for_detached_requests(&self) {
        self.tracker.close();
        self.tracker.wait().await;
    }

    /// Runs the pipeline for one request. The response is ready when the
    /// pipeline ends, or when it waits for something after starting the
    /// response. Fails when the response broke off, in which case the
    /// server must close the connection without completing it.
    pub fn process_request(
        &self,
        request: http::Request<RequestBody>,
        connection: Arc<ConnectionInfo>,
        request_number: u64,
    ) -> ProcessRequest {
        if request.uri().path().contains("%00") {
            return ProcessRequest(None); // Kestrel: "The request target contains a null character"
        }
        self.execute(self.create_context(request, connection, request_number), false)
    }

    /// `CreateContext(contextFeatures)`: the context of a request, for a
    /// server that changes it before [`process_context`](Self::process_context).
    pub fn create_context(
        &self,
        request: http::Request<RequestBody>,
        connection: Arc<ConnectionInfo>,
        request_number: u64,
    ) -> HttpContext {
        HttpContext::new(request, connection, request_number, self.scope_factory.clone())
    }

    /// `ProcessRequestAsync(context)`: like
    /// [`process_request`](Self::process_request), except that an exception
    /// the application doesn't handle is the server's: it is not logged and
    /// there is no 500 response for it. The request fails with
    /// [`ResponseAborted`] and
    /// [`HttpContext::take_unhandled_exception`] returns the exception. If
    /// part of the body had been written, that is how the body ends instead.
    pub fn process_context(&self, context: HttpContext) -> ProcessRequest {
        self.execute(context, true)
    }

    fn execute(&self, context: HttpContext, rethrow: bool) -> ProcessRequest {
        // The method may have changed since the context was created.
        let head = context.lock_request().method == http::Method::HEAD;
        context.lock_response().discard = head;
        let run = Run {
            context: context.clone(),
            diagnostics: self.diagnostics.clone(),
            server: self.server.clone(),
            rethrow,
        };
        let task = self.pipeline.clone();
        let pipeline: Pin<Box<dyn Future<Output = ()> + Send>> = if self.diagnostics.is_enabled(LogLevel::Critical) {
            let scope = Arc::new(RequestScope {
                connection_id: context.connection().id.clone(),
                request_id: context.trace_identifier(),
                request_path: context.request().path().to_uri_component(),
            });
            Box::pin(run.run(task).with_logger_scope(self.diagnostics.clone(), scope))
        } else {
            Box::pin(run.run(task))
        };
        ProcessRequest(Some(Execution {
            pipeline,
            context,
            head,
            server: self.server.clone(),
            rethrow,
            tracker: self.tracker.clone(),
        }))
    }
}

impl fmt::Debug for HostingApplication {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("HostingApplication")
    }
}

/// `HostingLogScope`: names the request in every log entry it causes.
struct RequestScope {
    connection_id: String,
    request_id: String,
    request_path: String,
}

impl fmt::Display for RequestScope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ConnectionId:{} RequestId:{} RequestPath:{}", self.connection_id, self.request_id, self.request_path)
    }
}

impl LogState for RequestScope {
    fn property_count(&self) -> usize {
        3
    }

    fn property(&self, index: usize) -> Option<(&str, LogValue<'_>)> {
        Some(match index {
            0 => ("ConnectionId", LogValue::Str(&self.connection_id)),
            1 => ("RequestId", LogValue::Str(&self.request_id)),
            2 => ("RequestPath", LogValue::Str(&self.request_path)),
            _ => return None,
        })
    }
}

struct Run {
    context: HttpContext,
    diagnostics: Arc<dyn ILogger>,
    server: Arc<dyn ILogger>,
    /// Leave exceptions to the server.
    rethrow: bool,
}

impl Run {
    async fn run(self, pipeline: RequestDelegate) {
        let started = self.diagnostics.is_enabled(LogLevel::Information).then(|| {
            log_information!(
                self.diagnostics,
                event_id = 1,
                "Request starting {RequestLine} - {ContentType} {ContentLength}",
                self.request_line(),
                self.context.request().content_type().unwrap_or_else(|| "-".into()),
                length_text(self.context.request().content_length())
            );
            Instant::now()
        });

        let task = CatchUnwind::new(pipeline, self.context.clone());
        let mut result = task.await;
        let response = self.context.response();
        if result.is_ok() && !response.has_started() {
            // Runs the OnStarting callbacks of a response nobody wrote to.
            let response = response.clone();
            let start: HttpTask = Box::pin(async move { response.start_empty().await });
            result = CatchUnwind(Ok(start), self.context.clone()).await;
        }
        if result.is_ok() {
            // A large write that nobody waited for.
            result = response.filter_written().await;
        }
        if result.is_ok() {
            let mut response = self.context.lock_response();
            result = response.check_length().and_then(|()| response.finish_filter());
        }
        if let Err(exception) = result {
            end_with(&self.context, &*self.server, self.rethrow, exception);
        }

        if let Some(started) = started {
            log_information!(
                self.diagnostics,
                event_id = 2,
                "Request finished {RequestLine} - {StatusCode} {ContentLength} {ContentType} {ElapsedMilliseconds}ms",
                self.request_line(),
                response.status_code(),
                length_text(response.content_length()),
                response.content_type().unwrap_or_else(|| "-".into()),
                format!("{:.4}", started.elapsed().as_secs_f64() * 1000.0)
            );
        }
    }

    fn request_line(&self) -> String {
        let request = self.context.request();
        format!(
            "{} {} {}://{}{}{}{}",
            request.protocol(),
            request.method(),
            request.scheme(),
            request.host(),
            request.path_base().to_uri_component(),
            request.path().to_uri_component(),
            request.query_string()
        )
    }
}

/// Ends the response with `exception`, which nobody caught. With `rethrow`
/// it is left to the server.
fn end_with(context: &HttpContext, server: &dyn ILogger, rethrow: bool, exception: Exception) {
    if rethrow {
        fail(context, exception);
    } else {
        handle(context, server, &exception);
    }
}

/// Ends the response with `exception`, for the server to report.
fn fail(context: &HttpContext, exception: Exception) {
    let mut response = context.lock_response();
    // Dropped after the lock is released, as in `handle`.
    let _callbacks = response.take_on_starting();
    let mut response = response;
    response.exception = Some(exception);
    response.failed = true;
    response.started = true;
}

/// What Kestrel does with an exception nobody caught: a 500 response
/// (or a bad request's own status), or a broken connection if part of a
/// response has been sent.
fn handle(context: &HttpContext, server: &dyn ILogger, exception: &Exception) {
    let bad_request = exception.bad_request_status_code();
    let client_left = context.is_aborted()
        && (exception.is(&ExceptionKind::OperationCanceledException) || exception.is(&ExceptionKind::IOException));
    if bad_request.is_some() || client_left {
        log_debug!(
            server,
            exception = exception,
            event_id = 17,
            "Connection id \"{ConnectionId}\" bad request data: \"{message}\"",
            context.connection().id.as_str(),
            exception.message()
        );
    } else {
        log_error!(
            server,
            exception = exception,
            event_id = 13,
            "Connection id \"{ConnectionId}\", Request id \"{TraceIdentifier}\": An unhandled exception was thrown by the application.",
            context.connection().id.as_str(),
            context.trace_identifier()
        );
    }
    let mut response = context.lock_response();
    // They won't run, and usually hold the context that holds them.
    // Dropped after the lock is released, as they are the user's.
    let _callbacks = response.take_on_starting();
    let mut response = response;
    if response.started {
        response.failed = true;
    } else {
        response.reset(bad_request.unwrap_or(StatusCodes::STATUS_500_INTERNAL_SERVER_ERROR));
        response.started = true;
        if bad_request.is_some() {
            // What is left of the request can't be trusted.
            response.headers.insert(CONNECTION, HeaderValue::from_static("close"));
        }
    }
}

fn length_text(length: Option<u64>) -> String {
    length.map_or_else(|| "-".into(), |length| length.to_string())
}

/// Runs the pipeline, turning a panic into an exception.
pub(crate) struct CatchUnwind(std::result::Result<HttpTask, Option<RequestDelegate>>, HttpContext);

impl CatchUnwind {
    pub fn new(pipeline: RequestDelegate, context: HttpContext) -> Self {
        Self(Err(Some(pipeline)), context)
    }
}

impl Future for CatchUnwind {
    type Output = Result<()>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<()>> {
        let this = self.get_mut();
        // After a panic this is ready and never polled again, so whatever
        // the panic left inconsistent is only dropped.
        catch_unwind(AssertUnwindSafe(|| {
            if let Err(pipeline) = &mut this.0 {
                let pipeline = pipeline.take().expect("polled after a panic");
                this.0 = Ok(pipeline.invoke(this.1.clone()));
            }
            match &mut this.0 {
                Ok(task) => task.as_mut().poll(cx),
                Err(_) => Poll::Pending,
            }
        }))
        .unwrap_or_else(|payload| Poll::Ready(Err(panic_exception(&*payload))))
    }
}

/// Runs `future`, turning a panic into an exception.
#[doc(hidden)]
pub async fn catch_panics<T>(mut future: Pin<Box<dyn Future<Output = Result<T>> + Send + '_>>) -> Result<T> {
    // Ready after a panic, so what the panic interrupted is only dropped.
    std::future::poll_fn(|cx| {
        catch_unwind(AssertUnwindSafe(|| future.as_mut().poll(cx)))
            .unwrap_or_else(|payload| Poll::Ready(Err(panic_exception(&*payload))))
    })
    .await
}

pub(crate) fn panic_exception(payload: &(dyn Any + Send)) -> Exception {
    let message = payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("Box<dyn Any>");
    Exception::new(format!("The request handler panicked: {message}"))
}

/// A pipeline in progress.
struct Execution {
    pipeline: Pin<Box<dyn Future<Output = ()> + Send>>,
    context: HttpContext,
    head: bool,
    server: Arc<dyn ILogger>,
    rethrow: bool,
    tracker: TaskTracker,
}

impl Execution {
    /// Runs the `OnCompleted` callbacks on their own task.
    fn completed(self) {
        let callbacks = self.context.lock_response().take_on_completed();
        if callbacks.is_empty() || tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        let (context, logger) = (self.context, self.server);
        self.tracker.spawn(async move {
            for callback in callbacks.into_iter().rev() {
                let task: HttpTask = Box::pin(async move { callback().await });
                if let Err(exception) = CatchUnwind(Ok(task), context.clone()).await {
                    log_error!(
                        logger,
                        exception = &exception,
                        event_id = 13,
                        "Connection id \"{ConnectionId}\", Request id \"{TraceIdentifier}\": An unhandled exception was thrown by the application.",
                        context.connection().id.as_str(),
                        context.trace_identifier()
                    );
                }
            }
        });
    }

    /// The response can't go on because of `exception`, but the pipeline
    /// does.
    fn abort(self, exception: Exception) {
        end_with(&self.context, &*self.server, self.rethrow, exception);
        self.detach();
    }

    /// The server stopped polling: finish the pipeline on its own task.
    fn detach(mut self) {
        let sent = {
            let mut response = self.context.lock_response();
            // A server needn't poll a body past its declared length.
            let sent = response.started
                && response.buffered() == 0
                && content_length(&response.headers) == Some(response.written);
            if sent {
                response.discard_buffer();
            }
            sent
        };
        if !sent {
            self.context.mark_aborted();
        }
        if tokio::runtime::Handle::try_current().is_ok() {
            self.tracker.clone().spawn(async move {
                self.pipeline.as_mut().await;
                self.completed();
            });
        }
    }
}

/// The error of a response that broke off after it started. Its connection
/// must be closed, so the client can tell the response is incomplete.
#[derive(Debug, Clone, Copy)]
pub struct ResponseAborted;

impl fmt::Display for ResponseAborted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the application failed after the response had started")
    }
}

impl std::error::Error for ResponseAborted {}

/// The future of [`HostingApplication::process_request`].
pub struct ProcessRequest(Option<Execution>);

impl Future for ProcessRequest {
    type Output = std::result::Result<http::Response<ResponseBody>, ResponseAborted>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let Some(execution) = &mut self.0 else {
            let mut response = http::Response::new(ResponseBody { context: None, execution: None, exact: true });
            *response.status_mut() = http::StatusCode::BAD_REQUEST;
            return Poll::Ready(Ok(response));
        };
        let finished = execution.pipeline.as_mut().poll(cx).is_ready();
        let context = execution.context.clone();
        let head = execution.head;
        let mut state = context.lock_response();
        if !finished && (!state.started || head) {
            // A HEAD response waits for the end, to know its length.
            state.server = Some(cx.waker().clone());
            return Poll::Pending;
        }
        let flushed = if finished { Ok(()) } else { state.flush_small() };
        if let Err(exception) = flushed {
            drop(state);
            if let Some(execution) = self.0.take() {
                execution.abort(exception);
            }
            return Poll::Ready(Err(ResponseAborted));
        }
        if finished && state.failed && (state.exception.is_none() || state.written == 0 || head) {
            state.discard_buffer();
            drop(state);
            if let Some(execution) = self.0.take() {
                execution.completed();
            }
            return Poll::Ready(Err(ResponseAborted));
        }
        let mut response = http::Response::new(());
        *response.status_mut() = status(&state);
        // Copied, not taken: `Response.Headers` stays readable.
        *response.headers_mut() = state.headers.clone();
        let declared = state.headers.contains_key(CONTENT_LENGTH);
        if head && !declared && !state.filtered && state.allows_body() && state.written > 0 {
            response.headers_mut().insert(CONTENT_LENGTH, HeaderValue::from(state.written));
        }
        drop(state);
        let execution = self.0.take();
        let execution = if finished {
            if let Some(execution) = execution {
                execution.completed();
            }
            None
        } else {
            execution
        };
        let body = ResponseBody { context: Some(context), execution, exact: !declared };
        Poll::Ready(Ok(response.map(|()| body)))
    }
}

fn status(state: &ResponseState) -> http::StatusCode {
    http::StatusCode::from_u16(state.status_code).unwrap_or(http::StatusCode::INTERNAL_SERVER_ERROR)
}

impl Drop for ProcessRequest {
    fn drop(&mut self) {
        if let Some(execution) = self.0.take() {
            execution.detach();
        }
    }
}

/// The body of a response, for the server to send. Polling it runs the rest
/// of the pipeline.
pub struct ResponseBody {
    context: Option<HttpContext>,
    execution: Option<Execution>,
    /// The length is known once the pipeline ends; not reported when the
    /// application declared one, which may be wrong.
    exact: bool,
}

impl Body for ResponseBody {
    type Data = Bytes;
    type Error = ResponseAborted;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<std::result::Result<Frame<Bytes>, ResponseAborted>>> {
        let this = self.get_mut();
        let Some(context) = &this.context else { return Poll::Ready(None) };
        loop {
            {
                let mut state = context.lock_response();
                if let Some(chunk) = state.take_chunk() {
                    return Poll::Ready(Some(Ok(Frame::data(chunk))));
                }
                if this.execution.is_none() {
                    return Poll::Ready(if std::mem::take(&mut state.failed) {
                        Some(Err(ResponseAborted))
                    } else {
                        None
                    });
                }
            }
            let Some(execution) = &mut this.execution else { continue };
            if execution.pipeline.as_mut().poll(cx).is_ready() {
                if let Some(execution) = this.execution.take() {
                    execution.completed();
                }
                continue;
            }
            let mut state = context.lock_response();
            if let Err(exception) = state.flush_small() {
                drop(state);
                if let Some(execution) = this.execution.take() {
                    execution.abort(exception);
                }
                continue;
            }
            if state.buffered() == 0 {
                if state.is_filtering() {
                    cx.waker().wake_by_ref();
                }
                state.server = Some(cx.waker().clone());
                return Poll::Pending;
            }
        }
    }

    fn is_end_stream(&self) -> bool {
        self.execution.is_none()
            && self.context.as_ref().is_none_or(|context| {
                let state = context.lock_response();
                state.buffered() == 0 && !state.failed
            })
    }

    fn size_hint(&self) -> SizeHint {
        match &self.context {
            Some(context) if self.exact && self.execution.is_none() => {
                let state = context.lock_response();
                if state.failed { SizeHint::default() } else { SizeHint::with_exact(state.buffered() as u64) }
            }
            None => SizeHint::with_exact(0),
            _ => SizeHint::default(),
        }
    }
}

impl Drop for ResponseBody {
    fn drop(&mut self) {
        if let Some(execution) = self.execution.take() {
            execution.detach();
        } else if let Some(context) = &self.context {
            // Don't hold up a task that still writes.
            context.lock_response().discard_buffer();
        }
    }
}

impl fmt::Debug for ResponseBody {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResponseBody").field("running", &self.execution.is_some()).finish()
    }
}
