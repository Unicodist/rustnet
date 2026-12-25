//! `TestServer`

use crate::body::{Part, ResponseStream, server_stopped};
use crate::handler::{host, set_scheme};
use crate::{ClientHandler, RequestBuilder};
use bytes::Bytes;
use http_body::Body;
use http_body_util::BodyExt;
use parking_lot::Mutex;
use rustnet_aspnetcore_http::{
    ConnectionInfo, HostingApplication, HttpContext, HttpTask, IServer, PathString, ProcessRequest, RequestBody,
    ResponseBody,
};
use rustnet_net_http::{HttpClient, HttpContent, HttpContentStream};
use rustnet_system::{Exception, Result, TimeSpan};
use rustnet_threading::CancellationToken;
use rustnet_uri::{Uri, UriComponents, UriFormat};
use std::collections::VecDeque;
use std::fmt;
use std::future::poll_fn;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::Poll;
use tokio::runtime::Handle;
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken as AbortToken;
use tokio_util::task::TaskTracker;

/// How much of a body to keep for a client that isn't reading it.
const MAX_READY: usize = 64 * 1024;

/// `TestServerOptions`: settings for
/// [`use_test_server_with`](crate::WebHostBuilderExtensions::use_test_server_with).
#[derive(Debug, Clone)]
pub struct TestServerOptions {
    /// `BaseAddress`: what relative URIs are relative to
    /// (`http://localhost/`). With `https`, requests look as if they arrived
    /// over HTTPS. The application is mounted at the path.
    pub base_address: Uri,
}

impl Default for TestServerOptions {
    fn default() -> Self {
        Self { base_address: Uri::new("http://localhost/").expect("a valid URI") }
    }
}

/// `TestServer`: an [`IServer`] that opens no port. Clients made by
/// [`create_client`](Self::create_client) call the application directly.
///
/// Put an application on it with
/// [`use_test_server`](crate::WebHostBuilderExtensions::use_test_server) and
/// get it with
/// [`get_test_server`](crate::HostBuilderTestServerExtensions::get_test_server).
pub struct TestServer {
    base_address: Uri,
    shared: Arc<Shared>,
}

enum State {
    NotStarted,
    Running(Arc<Running>),
    Stopped,
}

/// What the server shares with its handlers.
pub(crate) struct Shared(Mutex<State>);

impl Shared {
    pub fn running(&self) -> Result<Arc<Running>> {
        match &*self.0.lock() {
            State::Running(running) => Ok(running.clone()),
            State::NotStarted => Err(Exception::invalid_operation(
                "The server has not been started or no web application was configured.",
            )),
            State::Stopped => Err(Exception::object_disposed("TestServer")),
        }
    }

    fn stop(&self) -> Option<Arc<Running>> {
        match std::mem::replace(&mut *self.0.lock(), State::Stopped) {
            State::Running(running) => Some(running),
            _ => None,
        }
    }
}

impl TestServer {
    /// `new TestServer()`: to pass to `builder.web_host().use_server(...)`;
    /// [`use_test_server`](crate::WebHostBuilderExtensions::use_test_server)
    /// is simpler.
    pub fn new() -> Self {
        Self::with_options(TestServerOptions::default())
    }

    /// `new TestServer(options)`
    pub fn with_options(options: TestServerOptions) -> Self {
        Self { base_address: options.base_address, shared: Arc::new(Shared(Mutex::new(State::NotStarted))) }
    }

    /// `BaseAddress`: see [`TestServerOptions::base_address`].
    pub fn base_address(&self) -> &Uri {
        &self.base_address
    }

    /// `CreateClient()`: a client whose requests go to the application. Its
    /// timeout is 200 seconds, as in .NET.
    pub fn create_client(&self) -> HttpClient {
        let mut client = HttpClient::with_handler(self.create_handler());
        // Fails only for an address that is not HTTP; then requests need
        // absolute URIs.
        let _ = client.set_base_address(Some(self.base_address.clone()));
        client.set_timeout(TimeSpan::from_hms(0, 0, 200)).expect("a valid timeout");
        client
    }

    /// `CreateHandler()`: what sends the requests of
    /// [`create_client`](Self::create_client), to build a client around.
    pub fn create_handler(&self) -> ClientHandler {
        ClientHandler::new(self.shared.clone(), self.path_base(), None)
    }

    /// `CreateHandler(additionalContextConfiguration)`: `configure` can
    /// change each request's context before the application gets it: the
    /// user, the client's address, or anything else a client can't send.
    ///
    /// ```no_run
    /// # use rustnet_aspnetcore::*;
    /// # use rustnet_aspnetcore_test_host::*;
    /// # use rustnet_net_http::HttpClient;
    /// # fn demo(server: &TestServer) -> rustnet_system::Result<()> {
    /// let handler = server.create_handler_with(|context| {
    ///     let remote_endpoint = Some(([203, 0, 113, 7], 50000).into());
    ///     context.set_connection(ConnectionInfo { remote_endpoint, ..Default::default() });
    /// });
    /// let mut client = HttpClient::with_handler(handler);
    /// client.set_base_address(Some(server.base_address().clone()))?;
    /// # Ok(()) }
    /// ```
    pub fn create_handler_with(&self, configure: impl Fn(&HttpContext) + Send + Sync + 'static) -> ClientHandler {
        ClientHandler::new(self.shared.clone(), self.path_base(), Some(Arc::new(configure)))
    }

    /// `CreateRequest(path)`: starts building a request.
    pub fn create_request(&self, path: &str) -> RequestBuilder<'_> {
        RequestBuilder::new(self, path)
    }

    /// `SendAsync(configureContext)`: runs the application for a context
    /// that `configure_context` sets up, without `HttpClient`. It starts as
    /// `GET /` at the base address. Returns the context once the response
    /// has started, and the response's body.
    ///
    /// ```no_run
    /// # use rustnet_aspnetcore_test_host::TestServer;
    /// # async fn demo(server: &TestServer) -> rustnet_system::Result<()> {
    /// let (context, mut body) = server.send_async(|context| context.request().set_path("/health")).await?;
    /// assert_eq!(context.response().status_code(), 200);
    /// assert_eq!(body.read_to_end_async().await?, b"Healthy");
    /// # Ok(()) }
    /// ```
    pub async fn send_async(
        &self,
        configure_context: impl FnOnce(&HttpContext),
    ) -> Result<(HttpContext, HttpContentStream)> {
        self.send_with_token_async(configure_context, &CancellationToken::none()).await
    }

    /// `SendAsync(configureContext, cancellationToken)`: canceling the token
    /// aborts the request, until the response has started.
    pub async fn send_with_token_async(
        &self,
        configure_context: impl FnOnce(&HttpContext),
        cancellation_token: &CancellationToken,
    ) -> Result<(HttpContext, HttpContentStream)> {
        cancellation_token.throw_if_cancellation_requested()?;
        let running = self.shared.running()?;
        let mut request = http::Request::new(RequestBody::empty());
        request.headers_mut().insert(http::header::HOST, host(&self.base_address)?);
        let context = running.create_context(request);
        set_scheme(&context, self.base_address.scheme()?);
        context.request().set_path_base(self.path_base());
        configure_context(&context);
        let response = tokio::select! {
            biased;
            response = running.send(context.clone()) => response?,
            () = cancellation_token.when_canceled() => return Err(Exception::task_canceled()),
        };
        let body = HttpContent::from_body(response.into_body()).read_as_stream_async().await?;
        Ok((context, body))
    }

    /// The path of the base address, decoded and without a slash at its end.
    fn path_base(&self) -> PathString {
        let path = self.base_address.get_components(UriComponents::PATH, UriFormat::Unescaped).unwrap_or_default();
        PathString::from(path.trim_end_matches('/'))
    }
}

impl Default for TestServer {
    fn default() -> Self {
        Self::new()
    }
}

impl IServer for TestServer {
    fn start_async(
        self: Arc<Self>,
        application: Arc<HostingApplication>,
        _urls: Vec<String>,
        cancellation_token: CancellationToken,
    ) -> HttpTask {
        Box::pin(async move {
            cancellation_token.throw_if_cancellation_requested()?;
            let mut state = self.shared.0.lock();
            if matches!(*state, State::Running(_)) {
                return Err(Exception::invalid_operation("Server has already started."));
            }
            *state = State::Running(Arc::new(Running {
                application,
                runtime: Handle::current(),
                tasks: TaskTracker::new(),
                abort: AbortToken::new(),
                connection: Arc::new(ConnectionInfo { id: "TestServer".into(), ..Default::default() }),
                requests: AtomicU64::new(0),
            }));
            Ok(())
        })
    }

    fn stop_async(self: Arc<Self>, cancellation_token: CancellationToken) -> HttpTask {
        let running = self.shared.stop();
        Box::pin(async move {
            let Some(running) = running else { return Ok(()) };
            running.tasks.close();
            let drained = async {
                running.tasks.wait().await;
                running.application.wait_for_detached_requests().await;
            };
            tokio::select! {
                () = drained => {}
                () = cancellation_token.when_canceled() => {
                    running.abort.cancel();
                    running.tasks.wait().await;
                }
            }
            Ok(())
        })
    }

    /// None: the server has no address to listen on.
    fn addresses(&self) -> Vec<String> {
        Vec::new()
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        // Clients may live on, but they must not keep the application alive.
        if let Some(running) = self.shared.stop() {
            running.abort.cancel();
        }
    }
}

impl fmt::Debug for TestServer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TestServer").field("base_address", &self.base_address.to_string()).finish_non_exhaustive()
    }
}

/// A started server.
pub(crate) struct Running {
    application: Arc<HostingApplication>,
    /// The application's runtime. Requests run there rather than on the
    /// client's, which may be gone before the sockets and tasks that a
    /// request leaves in the application's services.
    runtime: Handle,
    tasks: TaskTracker,
    abort: AbortToken,
    connection: Arc<ConnectionInfo>,
    requests: AtomicU64,
}

type Start = Result<http::Response<ResponseStream>>;

impl Running {
    pub fn create_context(&self, request: http::Request<RequestBody>) -> HttpContext {
        let number = self.requests.fetch_add(1, Ordering::Relaxed) + 1;
        self.application.create_context(request, self.connection.clone(), number)
    }

    /// Runs the application for `context`. Dropping the future, or then the
    /// response's body, aborts the request.
    pub async fn send(&self, context: HttpContext) -> Start {
        let (start, started) = oneshot::channel();
        let request = self.application.process_context(context.clone());
        self.tasks.spawn_on(serve(request, context, start, self.abort.clone()), &self.runtime);
        started.await.unwrap_or_else(|_| Err(server_stopped()))
    }
}

/// Runs the application for one request and passes on the response. When
/// this returns early, dropping the request tells the application that the
/// client has gone.
async fn serve(request: ProcessRequest, context: HttpContext, mut start: oneshot::Sender<Start>, abort: AbortToken) {
    let response = tokio::select! {
        biased;
        response = request => response,
        () = start.closed() => return,
        () = abort.cancelled() => return,
    };
    let failure = || context.take_unhandled_exception().unwrap_or_else(server_stopped);
    let Ok(response) = response else {
        let _ = start.send(Err(failure()));
        return;
    };
    let (parts, mut body) = response.into_parts();

    // Most responses are complete by now and need no channel.
    let mut ready = VecDeque::new();
    let end = collect_ready(&mut body, &mut ready).await;
    let (parts_sender, rest) = match end {
        Some(Ok(())) => (None, None),
        _ => {
            let (sender, receiver) = mpsc::channel::<Part>(1);
            (Some(sender), Some(receiver))
        }
    };
    if start.send(Ok(http::Response::from_parts(parts, ResponseStream { ready, rest }))).is_err() {
        return;
    }
    let Some(sender) = parts_sender else { return };
    // The application runs only while its body is polled, so it must not have
    // to wait for the client to read each piece.
    let (mut queue, mut size) = (VecDeque::new(), 0);
    let mut ended = end.is_some();
    if ended {
        queue.push_back(Err(body_failure(failure())));
    }
    while !(ended && queue.is_empty()) {
        tokio::select! {
            biased;
            permit = sender.reserve(), if !queue.is_empty() => {
                let Ok(permit) = permit else { return };
                let part: Part = queue.pop_front().expect("it is not empty");
                if let Ok(Some(data)) = &part {
                    size -= data.len();
                }
                permit.send(part);
            }
            frame = body.frame(), if !ended && size < MAX_READY => {
                let part = match frame {
                    Some(Ok(frame)) => match frame.into_data() {
                        Ok(data) => {
                            size += data.len();
                            Ok(Some(data))
                        }
                        Err(_) => continue, // trailers
                    },
                    Some(Err(_)) => Err(body_failure(failure())),
                    None => Ok(None),
                };
                ended = !matches!(part, Ok(Some(_)));
                queue.push_back(part);
            }
            () = sender.closed() => return,
            () = abort.cancelled() => return,
        }
    }
}

/// Moves what the body has to `ready`, without waiting. Returns how the body
/// ended, if it did.
async fn collect_ready(body: &mut ResponseBody, ready: &mut VecDeque<Bytes>) -> Option<std::result::Result<(), ()>> {
    let mut size = 0;
    poll_fn(|cx| {
        while size < MAX_READY {
            match Pin::new(&mut *body).poll_frame(cx) {
                Poll::Pending => return Poll::Ready(None),
                Poll::Ready(None) => return Poll::Ready(Some(Ok(()))),
                Poll::Ready(Some(Err(_))) => return Poll::Ready(Some(Err(()))),
                Poll::Ready(Some(Ok(frame))) => {
                    if let Ok(data) = frame.into_data() {
                        size += data.len();
                        ready.push_back(data);
                    }
                }
            }
        }
        Poll::Ready(None)
    })
    .await
}

/// What reading a body fails with after the application failed:
/// `new IOException("", exception)`, with a message.
fn body_failure(exception: Exception) -> Exception {
    Exception::io("The application failed after the response had started.").with_inner(exception)
}
