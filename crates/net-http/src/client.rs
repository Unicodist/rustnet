//! `HttpClient`.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use parking_lot::Mutex;
use rustnet_system::{Exception, ExceptionKind, Result, TimeSpan, Version};
use rustnet_threading::{CancellationToken, CancellationTokenSource, Task, Timeout};
use rustnet_uri::Uri;

use crate::content::{HttpContent, HttpContentStream};
use crate::error::{HttpRequestError, http_request_exception};
use crate::headers::HttpRequestHeaders;
use crate::util::without_user_info;
use crate::{
    HttpCompletionOption, HttpMessageHandler, HttpMethod, HttpRequestMessage, HttpResponseMessage, HttpVersion,
    HttpVersionPolicy, IntoRequestUri, SocketsHttpHandler,
};

const DEFAULT_TIMEOUT: TimeSpan = TimeSpan::from_hms(0, 0, 100);
/// `int.MaxValue`, .NET's default `MaxResponseContentBufferSize`.
const DEFAULT_MAX_BUFFER: usize = i32::MAX as usize;

/// `HttpClient`: sends HTTP requests and reads responses, through a
/// [`HttpMessageHandler`] pipeline that ends in a
/// [`SocketsHttpHandler`] by default.
///
/// Configure it (base address, default headers, timeout) through `&mut`,
/// then share it: like .NET's, one client is meant to be reused for many
/// requests, from many tasks at once (wrap it in an `Arc`). Its connection
/// pool lives in the handler.
///
/// ```no_run
/// use rustnet_net_http::{HttpClient, StringContent};
/// use rustnet_system::TimeSpan;
///
/// # async fn demo() -> rustnet_system::Result<()> {
/// let mut client = HttpClient::new();
/// client.set_base_address(Some("https://api.example.com/v1/".parse()?));
/// client.set_timeout(TimeSpan::from_hms(0, 0, 30))?;
/// client.default_request_headers().add("X-Api-Key", "secret")?;
///
/// let user = client.get_string_async("users/42").await?;
/// let response = client.post_async("users", StringContent::with_media_type(r#"{"name":"Ada"}"#, "application/json")?).await?;
/// response.ensure_success_status_code()?;
/// # Ok(()) }
/// ```
pub struct HttpClient {
    handler: Arc<dyn HttpMessageHandler>,
    base_address: Option<Uri>,
    timeout: Option<Duration>,
    timeout_span: TimeSpan,
    default_request_headers: HttpRequestHeaders,
    default_request_version: Version,
    default_version_policy: HttpVersionPolicy,
    max_response_content_buffer_size: usize,
    pending: Mutex<CancellationTokenSource>,
}

impl HttpClient {
    /// `new HttpClient()`: over a new [`SocketsHttpHandler`].
    pub fn new() -> Self {
        Self::with_handler(SocketsHttpHandler::new())
    }

    /// `new HttpClient(handler)`
    pub fn with_handler(handler: impl HttpMessageHandler) -> Self {
        Self::with_shared_handler(Arc::new(handler))
    }

    /// `new HttpClient(handler, disposeHandler: false)`: a client over a
    /// handler (and its connection pool) shared with other clients.
    pub fn with_shared_handler(handler: Arc<dyn HttpMessageHandler>) -> Self {
        HttpClient {
            handler,
            base_address: None,
            timeout: Some(Duration::from_secs(100)),
            timeout_span: DEFAULT_TIMEOUT,
            default_request_headers: HttpRequestHeaders::new(),
            default_request_version: HttpVersion::VERSION11,
            default_version_policy: HttpVersionPolicy::RequestVersionOrLower,
            max_response_content_buffer_size: DEFAULT_MAX_BUFFER,
            pending: Mutex::new(CancellationTokenSource::new()),
        }
    }

    /// `HttpClient.DefaultProxy`: the proxy handlers use when none is set;
    /// initially from the `HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY` and
    /// `NO_PROXY` environment variables.
    pub fn default_proxy() -> Arc<dyn crate::IWebProxy> {
        crate::proxy::default_proxy()
    }

    /// `HttpClient.DefaultProxy = value`: used by handlers created afterwards.
    pub fn set_default_proxy(proxy: Arc<dyn crate::IWebProxy>) {
        crate::proxy::set_default_proxy(proxy);
    }

    /// The handler requests are sent through.
    pub fn handler(&self) -> &Arc<dyn HttpMessageHandler> {
        &self.handler
    }

    /// `BaseAddress`
    pub fn base_address(&self) -> Option<&Uri> {
        self.base_address.as_ref()
    }

    /// `BaseAddress = value`. Relative request URIs are resolved against it
    /// (end it with `/` so `"users"` means `{base}/users`). Fails with
    /// `ArgumentException` for a relative or non-HTTP URI.
    pub fn set_base_address(&mut self, base_address: Option<Uri>) -> Result<()> {
        if let Some(uri) = &base_address {
            if !uri.is_absolute_uri() {
                return Err(Exception::argument("value", "The base address must be an absolute URI."));
            }
            if !matches!(uri.scheme()?.to_ascii_lowercase().as_str(), "http" | "https") {
                return Err(Exception::argument("value", "Only 'http' and 'https' schemes are allowed."));
            }
        }
        self.base_address = base_address;
        Ok(())
    }

    /// `Timeout`: 100 seconds by default.
    pub fn timeout(&self) -> TimeSpan {
        self.timeout_span
    }

    /// `Timeout = value`: a positive span, or
    /// [`Timeout::INFINITE_TIME_SPAN`]. Fails with
    /// `ArgumentOutOfRangeException` otherwise.
    pub fn set_timeout(&mut self, timeout: impl Into<TimeSpan>) -> Result<()> {
        let span = timeout.into();
        if span == Timeout::INFINITE_TIME_SPAN {
            self.timeout = None;
        } else if span <= TimeSpan::ZERO || span.ticks() > i64::from(i32::MAX) * TimeSpan::TICKS_PER_MILLISECOND {
            return Err(Exception::argument_out_of_range(
                "value",
                format!(
                    "The value must be greater than 0 and less than or equal to {}. (Parameter 'value')\nActual value was {span}.",
                    i32::MAX
                ),
            ));
        } else {
            self.timeout = Some(Duration::try_from(span)?);
        }
        self.timeout_span = span;
        Ok(())
    }

    /// `DefaultRequestHeaders`: added to every request that doesn't set
    /// them itself.
    pub fn default_request_headers(&mut self) -> &mut HttpRequestHeaders {
        &mut self.default_request_headers
    }

    /// `DefaultRequestVersion` (1.1): the version of requests the helper
    /// methods (`get_async`, ...) build.
    pub fn default_request_version(&self) -> Version {
        self.default_request_version
    }

    /// `DefaultRequestVersion = value`
    pub fn set_default_request_version(&mut self, version: Version) {
        self.default_request_version = version;
    }

    /// `DefaultVersionPolicy`
    pub fn default_version_policy(&self) -> HttpVersionPolicy {
        self.default_version_policy
    }

    /// `DefaultVersionPolicy = value`
    pub fn set_default_version_policy(&mut self, policy: HttpVersionPolicy) {
        self.default_version_policy = policy;
    }

    /// `MaxResponseContentBufferSize`: the largest body read into memory
    /// (`int.MaxValue` by default).
    pub fn max_response_content_buffer_size(&self) -> usize {
        self.max_response_content_buffer_size
    }

    /// `MaxResponseContentBufferSize = value`. Fails with
    /// `ArgumentOutOfRangeException` for 0 or more than `int.MaxValue`.
    pub fn set_max_response_content_buffer_size(&mut self, size: usize) -> Result<()> {
        if size == 0 || size > DEFAULT_MAX_BUFFER {
            return Err(Exception::argument_out_of_range(
                "value",
                "Buffering more than 2147483647 bytes is not supported.",
            ));
        }
        self.max_response_content_buffer_size = size;
        Ok(())
    }

    /// `CancelPendingRequests()`: cancels every request in flight.
    pub fn cancel_pending_requests(&self) {
        let old = std::mem::take(&mut *self.pending.lock());
        old.cancel();
    }

    fn create_request(&self, method: HttpMethod, uri: impl IntoRequestUri) -> Result<HttpRequestMessage> {
        let mut request = HttpRequestMessage::with_uri(method, uri)?;
        request.version = self.default_request_version;
        request.version_policy = self.default_version_policy;
        Ok(request)
    }

    // ---------------------------------------------------------------- send

    /// `SendAsync(request)`
    pub async fn send_async(&self, request: HttpRequestMessage) -> Result<HttpResponseMessage> {
        self.send_with_option_and_token_async(
            request,
            HttpCompletionOption::ResponseContentRead,
            &CancellationToken::none(),
        )
        .await
    }

    /// `SendAsync(request, completionOption)`
    pub async fn send_with_option_async(
        &self,
        request: HttpRequestMessage,
        completion_option: HttpCompletionOption,
    ) -> Result<HttpResponseMessage> {
        self.send_with_option_and_token_async(request, completion_option, &CancellationToken::none()).await
    }

    /// `SendAsync(request, cancellationToken)`
    pub async fn send_with_token_async(
        &self,
        request: HttpRequestMessage,
        cancellation_token: &CancellationToken,
    ) -> Result<HttpResponseMessage> {
        self.send_with_option_and_token_async(request, HttpCompletionOption::ResponseContentRead, cancellation_token)
            .await
    }

    /// `SendAsync(request, completionOption, cancellationToken)`: the
    /// method every other one ends in.
    ///
    /// Fails with `TaskCanceledException` if `cancellation_token` is canceled
    /// or [`timeout`](Self::timeout) elapses (then with an inner
    /// `TimeoutException`), with `HttpRequestException` if the request
    /// couldn't be sent, and with `InvalidOperationException` if the
    /// request was sent before or has no usable URI.
    pub async fn send_with_option_and_token_async(
        &self,
        mut request: HttpRequestMessage,
        completion_option: HttpCompletionOption,
        cancellation_token: &CancellationToken,
    ) -> Result<HttpResponseMessage> {
        self.prepare(&mut request)?;
        let pending = self.pending.lock().token();
        let linked = CancellationTokenSource::create_linked_token_source([cancellation_token, &pending]);
        let token = linked.token();
        // A HEAD response has no body to buffer, but its Content-Length (the
        // size a GET would have) could fail the size check.
        let buffer =
            completion_option == HttpCompletionOption::ResponseContentRead && request.method != HttpMethod::HEAD;
        let max = self.max_response_content_buffer_size;
        let work = async {
            let mut response = self.handler.send_async(request, token.clone()).await?;
            if buffer {
                response.content.load_into_buffer_with_max_async(max).await?;
            }
            Ok(response)
        };
        let canceled = async {
            token.when_canceled().await;
        };
        let timeout = self.timeout;
        let timed_out = async move {
            match timeout {
                Some(t) => {
                    let _ = Task::delay(t).await;
                }
                None => std::future::pending::<()>().await,
            }
        };
        // Until the handler answers, a timeout, a cancellation or this future
        // being dropped cancels the token the handler got, as in .NET, so
        // work it started elsewhere (a Task::run, a spawned retry) stops too.
        let mut guard = CancelOnDrop(Some(&linked));
        let result = match race3(work, canceled, timed_out).await {
            Race::Work(Ok(response)) => {
                guard.0 = None;
                return Ok(response);
            }
            Race::Work(Err(e)) => Err(map_error(e)),
            Race::Canceled => Err(Exception::task_canceled()),
            Race::TimedOut => Err(self.timeout_exception()),
        };
        drop(guard);
        result
    }

    fn timeout_exception(&self) -> Exception {
        let seconds = self.timeout_span.total_seconds();
        Exception::of_kind(
            ExceptionKind::TaskCanceledException,
            format!("The request was canceled due to the configured HttpClient.Timeout of {seconds} seconds elapsing."),
        )
        .with_inner(Exception::of_kind(ExceptionKind::TimeoutException, "A task was canceled."))
    }

    fn prepare(&self, request: &mut HttpRequestMessage) -> Result<()> {
        if !request.mark_as_sent() {
            return Err(Exception::invalid_operation(
                "The request message was already sent. Cannot send the same request message multiple times.",
            ));
        }
        let uri = match (request.request_uri.take(), &self.base_address) {
            (None, Some(base)) => Some(base.clone()),
            (Some(uri), _) if uri.is_absolute_uri() => Some(uri),
            (Some(uri), Some(base)) => Some(Uri::with_base_uri(base, &uri)?),
            (_, None) => None,
        };
        let Some(uri) = uri.filter(Uri::is_absolute_uri) else {
            return Err(Exception::invalid_operation(
                "An invalid request URI was provided. Either the request URI must be an absolute URI or BaseAddress must be set.",
            ));
        };
        request.request_uri = Some(uri);
        if !self.default_request_headers.is_empty() {
            request.headers.add_missing_from(&self.default_request_headers);
        }
        Ok(())
    }

    // --------------------------------------------------------------- verbs

    /// `GetAsync(requestUri)`
    pub async fn get_async(&self, request_uri: impl IntoRequestUri) -> Result<HttpResponseMessage> {
        self.send_async(self.create_request(HttpMethod::GET, request_uri)?).await
    }

    /// `GetAsync(requestUri, completionOption)`
    pub async fn get_with_option_async(
        &self,
        request_uri: impl IntoRequestUri,
        completion_option: HttpCompletionOption,
    ) -> Result<HttpResponseMessage> {
        self.send_with_option_async(self.create_request(HttpMethod::GET, request_uri)?, completion_option).await
    }

    /// `GetAsync(requestUri, cancellationToken)`
    pub async fn get_with_token_async(
        &self,
        request_uri: impl IntoRequestUri,
        cancellation_token: &CancellationToken,
    ) -> Result<HttpResponseMessage> {
        self.send_with_token_async(self.create_request(HttpMethod::GET, request_uri)?, cancellation_token).await
    }

    /// `GetAsync(requestUri, completionOption, cancellationToken)`
    pub async fn get_with_option_and_token_async(
        &self,
        request_uri: impl IntoRequestUri,
        completion_option: HttpCompletionOption,
        cancellation_token: &CancellationToken,
    ) -> Result<HttpResponseMessage> {
        self.send_with_option_and_token_async(
            self.create_request(HttpMethod::GET, request_uri)?,
            completion_option,
            cancellation_token,
        )
        .await
    }

    /// `PostAsync(requestUri, content)`
    pub async fn post_async(
        &self,
        request_uri: impl IntoRequestUri,
        content: impl Into<HttpContent>,
    ) -> Result<HttpResponseMessage> {
        self.post_with_token_async(request_uri, content, &CancellationToken::none()).await
    }

    /// `PostAsync(requestUri, content, cancellationToken)`
    pub async fn post_with_token_async(
        &self,
        request_uri: impl IntoRequestUri,
        content: impl Into<HttpContent>,
        cancellation_token: &CancellationToken,
    ) -> Result<HttpResponseMessage> {
        self.send_content(HttpMethod::POST, request_uri, Some(content.into()), cancellation_token).await
    }

    /// `PutAsync(requestUri, content)`
    pub async fn put_async(
        &self,
        request_uri: impl IntoRequestUri,
        content: impl Into<HttpContent>,
    ) -> Result<HttpResponseMessage> {
        self.put_with_token_async(request_uri, content, &CancellationToken::none()).await
    }

    /// `PutAsync(requestUri, content, cancellationToken)`
    pub async fn put_with_token_async(
        &self,
        request_uri: impl IntoRequestUri,
        content: impl Into<HttpContent>,
        cancellation_token: &CancellationToken,
    ) -> Result<HttpResponseMessage> {
        self.send_content(HttpMethod::PUT, request_uri, Some(content.into()), cancellation_token).await
    }

    /// `PatchAsync(requestUri, content)`
    pub async fn patch_async(
        &self,
        request_uri: impl IntoRequestUri,
        content: impl Into<HttpContent>,
    ) -> Result<HttpResponseMessage> {
        self.patch_with_token_async(request_uri, content, &CancellationToken::none()).await
    }

    /// `PatchAsync(requestUri, content, cancellationToken)`
    pub async fn patch_with_token_async(
        &self,
        request_uri: impl IntoRequestUri,
        content: impl Into<HttpContent>,
        cancellation_token: &CancellationToken,
    ) -> Result<HttpResponseMessage> {
        self.send_content(HttpMethod::PATCH, request_uri, Some(content.into()), cancellation_token).await
    }

    /// `DeleteAsync(requestUri)`
    pub async fn delete_async(&self, request_uri: impl IntoRequestUri) -> Result<HttpResponseMessage> {
        self.delete_with_token_async(request_uri, &CancellationToken::none()).await
    }

    /// `DeleteAsync(requestUri, cancellationToken)`
    pub async fn delete_with_token_async(
        &self,
        request_uri: impl IntoRequestUri,
        cancellation_token: &CancellationToken,
    ) -> Result<HttpResponseMessage> {
        self.send_content(HttpMethod::DELETE, request_uri, None, cancellation_token).await
    }

    async fn send_content(
        &self,
        method: HttpMethod,
        request_uri: impl IntoRequestUri,
        content: Option<HttpContent>,
        cancellation_token: &CancellationToken,
    ) -> Result<HttpResponseMessage> {
        let mut request = self.create_request(method, request_uri)?;
        request.content = content;
        self.send_with_token_async(request, cancellation_token).await
    }

    /// `GetStringAsync(requestUri)`: fails with `HttpRequestException`
    /// (with the status code) unless the response is 2xx.
    pub async fn get_string_async(&self, request_uri: impl IntoRequestUri) -> Result<String> {
        self.get_string_with_token_async(request_uri, &CancellationToken::none()).await
    }

    /// `GetStringAsync(requestUri, cancellationToken)`
    pub async fn get_string_with_token_async(
        &self,
        request_uri: impl IntoRequestUri,
        cancellation_token: &CancellationToken,
    ) -> Result<String> {
        let mut response = self.get_success(request_uri, cancellation_token).await?;
        response.content.read_as_string_async().await
    }

    /// `GetByteArrayAsync(requestUri)`
    pub async fn get_byte_array_async(&self, request_uri: impl IntoRequestUri) -> Result<Vec<u8>> {
        self.get_byte_array_with_token_async(request_uri, &CancellationToken::none()).await
    }

    /// `GetByteArrayAsync(requestUri, cancellationToken)`
    pub async fn get_byte_array_with_token_async(
        &self,
        request_uri: impl IntoRequestUri,
        cancellation_token: &CancellationToken,
    ) -> Result<Vec<u8>> {
        let mut response = self.get_success(request_uri, cancellation_token).await?;
        Ok(Vec::from(response.content.read_as_bytes_async().await?))
    }

    /// `GetStreamAsync(requestUri)`: the body as a stream, returned once the
    /// headers have arrived.
    pub async fn get_stream_async(&self, request_uri: impl IntoRequestUri) -> Result<HttpContentStream> {
        self.get_stream_with_token_async(request_uri, &CancellationToken::none()).await
    }

    /// `GetStreamAsync(requestUri, cancellationToken)`
    pub async fn get_stream_with_token_async(
        &self,
        request_uri: impl IntoRequestUri,
        cancellation_token: &CancellationToken,
    ) -> Result<HttpContentStream> {
        let request = self.create_request(HttpMethod::GET, request_uri)?;
        let mut response = self
            .send_with_option_and_token_async(request, HttpCompletionOption::ResponseHeadersRead, cancellation_token)
            .await?;
        ensure_success(&response)?;
        response.content.read_as_stream_async().await
    }

    async fn get_success(
        &self,
        request_uri: impl IntoRequestUri,
        cancellation_token: &CancellationToken,
    ) -> Result<HttpResponseMessage> {
        let request = self.create_request(HttpMethod::GET, request_uri)?;
        let response = self.send_with_token_async(request, cancellation_token).await?;
        ensure_success(&response)?;
        Ok(response)
    }
}

/// Cancels the handler's token when dropped while armed.
struct CancelOnDrop<'a>(Option<&'a CancellationTokenSource>);

impl Drop for CancelOnDrop<'_> {
    fn drop(&mut self) {
        if let Some(source) = self.0 {
            source.cancel();
        }
    }
}

/// Handlers report cancellation as `OperationCanceledException`; .NET
/// surfaces `TaskCanceledException` from `HttpClient`.
fn map_error(e: Exception) -> Exception {
    if e.kind() == &ExceptionKind::OperationCanceledException {
        return Exception::task_canceled().with_inner(e);
    }
    e
}

/// `EnsureSuccessStatusCode` with the shorter message the `Get*Async`
/// helpers use.
fn ensure_success(response: &HttpResponseMessage) -> Result<()> {
    if response.is_success_status_code() {
        return Ok(());
    }
    let code = response.status_code;
    let message = match response.reason_phrase() {
        Some(phrase) => format!("Response status code does not indicate success: {} ({phrase}).", code.value()),
        None => format!("Response status code does not indicate success: {}.", code.value()),
    };
    Err(http_request_exception(HttpRequestError::Unknown, message, None, Some(code)))
}

impl Default for HttpClient {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for HttpClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpClient")
            .field("base_address", &self.base_address.as_ref().map(without_user_info))
            .field("timeout", &self.timeout_span)
            // Only the names: API keys go in headers of any name.
            .field("default_request_headers", &self.default_request_headers.names().collect::<Vec<_>>())
            .field("default_request_version", &self.default_request_version)
            .field("default_version_policy", &self.default_version_policy)
            .field("max_response_content_buffer_size", &self.max_response_content_buffer_size)
            .finish()
    }
}

enum Race<T> {
    Work(T),
    Canceled,
    TimedOut,
}

/// Polls `work` first, then the cancellation and timeout futures.
async fn race3<T>(
    work: impl std::future::Future<Output = T>,
    canceled: impl std::future::Future<Output = ()>,
    timed_out: impl std::future::Future<Output = ()>,
) -> Race<T> {
    use std::pin::pin;
    use std::task::Poll;
    let mut work = pin!(work);
    let mut canceled = pin!(canceled);
    let mut timed_out = pin!(timed_out);
    std::future::poll_fn(|cx| {
        if let Poll::Ready(v) = work.as_mut().poll(cx) {
            return Poll::Ready(Race::Work(v));
        }
        if canceled.as_mut().poll(cx).is_ready() {
            return Poll::Ready(Race::Canceled);
        }
        if timed_out.as_mut().poll(cx).is_ready() {
            return Poll::Ready(Race::TimedOut);
        }
        Poll::Pending
    })
    .await
}
