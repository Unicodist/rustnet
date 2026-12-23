//! `HttpMessageHandler`, `DelegatingHandler`, `HttpMessageInvoker` and the
//! handler pipeline.

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use rustnet_system::{Exception, Result};
use rustnet_threading::CancellationToken;

use crate::{HttpRequestMessage, HttpResponseMessage};

/// The future a handler returns: the response, or the exception that
/// stopped the request.
pub type HttpFuture<'a> = Pin<Box<dyn Future<Output = Result<HttpResponseMessage>> + Send + 'a>>;

/// `HttpMessageHandler`: anything that turns a request into a response.
///
/// [`SocketsHttpHandler`](crate::SocketsHttpHandler) sends requests over
/// the network; a test double can answer them in memory:
///
/// ```
/// use rustnet_net_http::{HttpClient, HttpFuture, HttpMessageHandler, HttpRequestMessage, HttpResponseMessage, StringContent};
/// use rustnet_threading::CancellationToken;
///
/// struct Canned;
///
/// impl HttpMessageHandler for Canned {
///     fn send_async(&self, request: HttpRequestMessage, _: CancellationToken) -> HttpFuture<'_> {
///         Box::pin(async move {
///             let mut response = HttpResponseMessage::new();
///             response.content = StringContent::new(format!("you asked for {}", request.request_uri.as_ref().unwrap())).into();
///             response.request_message = Some(request);
///             Ok(response)
///         })
///     }
/// }
///
/// # tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
/// let client = HttpClient::with_handler(Canned);
/// assert_eq!(client.get_string_async("http://test/a").await?, "you asked for http://test/a");
/// # Ok::<(), rustnet_system::Exception>(())
/// # }).unwrap();
/// ```
pub trait HttpMessageHandler: Send + Sync + 'static {
    /// `SendAsync(request, cancellationToken)`
    fn send_async(&self, request: HttpRequestMessage, cancellation_token: CancellationToken) -> HttpFuture<'_>;
}

impl<T: HttpMessageHandler + ?Sized> HttpMessageHandler for Arc<T> {
    fn send_async(&self, request: HttpRequestMessage, cancellation_token: CancellationToken) -> HttpFuture<'_> {
        (**self).send_async(request, cancellation_token)
    }
}

impl<T: HttpMessageHandler + ?Sized> HttpMessageHandler for Box<T> {
    fn send_async(&self, request: HttpRequestMessage, cancellation_token: CancellationToken) -> HttpFuture<'_> {
        (**self).send_async(request, cancellation_token)
    }
}

/// `DelegatingHandler`: a handler that wraps the next one in the pipeline,
/// to add headers, log, retry, or answer without calling it.
///
/// Where .NET's subclass calls `base.SendAsync`, an implementation calls
/// `inner_handler.send_async`.
///
/// ```
/// use rustnet_net_http::{DelegatingHandler, HttpFuture, HttpMessageHandler, HttpRequestMessage};
/// use rustnet_threading::CancellationToken;
///
/// struct ApiKey(String);
///
/// impl DelegatingHandler for ApiKey {
///     fn send_async<'a>(
///         &'a self,
///         mut request: HttpRequestMessage,
///         cancellation_token: CancellationToken,
///         inner_handler: &'a dyn HttpMessageHandler,
///     ) -> HttpFuture<'a> {
///         Box::pin(async move {
///             request.headers.add("X-Api-Key", &self.0)?;
///             inner_handler.send_async(request, cancellation_token).await
///         })
///     }
/// }
/// ```
pub trait DelegatingHandler: Send + Sync + 'static {
    /// `SendAsync(request, cancellationToken)`, with the next handler.
    fn send_async<'a>(
        &'a self,
        request: HttpRequestMessage,
        cancellation_token: CancellationToken,
        inner_handler: &'a dyn HttpMessageHandler,
    ) -> HttpFuture<'a>;
}

impl<T: DelegatingHandler + ?Sized> DelegatingHandler for Arc<T> {
    fn send_async<'a>(
        &'a self,
        request: HttpRequestMessage,
        cancellation_token: CancellationToken,
        inner_handler: &'a dyn HttpMessageHandler,
    ) -> HttpFuture<'a> {
        (**self).send_async(request, cancellation_token, inner_handler)
    }
}

/// A [`DelegatingHandler`] joined to the handler after it.
struct Chained {
    handler: Arc<dyn DelegatingHandler>,
    inner: Arc<dyn HttpMessageHandler>,
}

impl HttpMessageHandler for Chained {
    fn send_async(&self, request: HttpRequestMessage, cancellation_token: CancellationToken) -> HttpFuture<'_> {
        self.handler.send_async(request, cancellation_token, &*self.inner)
    }
}

/// `System.Net.Http.HttpClientFactory`: builds handler pipelines.
pub struct HttpClientFactory;

impl HttpClientFactory {
    /// `HttpClientFactory.CreatePipeline(innerHandler, handlers)`: chains
    /// `handlers` in front of `inner_handler`; the first handler runs first.
    pub fn create_pipeline(
        inner_handler: Arc<dyn HttpMessageHandler>,
        handlers: impl IntoIterator<Item = Arc<dyn DelegatingHandler>, IntoIter: DoubleEndedIterator>,
    ) -> Arc<dyn HttpMessageHandler> {
        handlers
            .into_iter()
            .rev()
            .fold(inner_handler, |inner, handler| Arc::new(Chained { handler, inner }) as Arc<dyn HttpMessageHandler>)
    }

    /// `HttpClientFactory.Create(handlers)`: an [`HttpClient`](crate::HttpClient)
    /// whose pipeline ends in a new [`SocketsHttpHandler`](crate::SocketsHttpHandler).
    pub fn create(
        handlers: impl IntoIterator<Item = Arc<dyn DelegatingHandler>, IntoIter: DoubleEndedIterator>,
    ) -> crate::HttpClient {
        crate::HttpClient::with_shared_handler(Self::create_pipeline(
            Arc::new(crate::SocketsHttpHandler::new()),
            handlers,
        ))
    }
}

/// `HttpMessageInvoker`: sends requests through a handler without
/// `HttpClient`'s base address, default headers and timeout.
#[derive(Clone)]
pub struct HttpMessageInvoker {
    handler: Arc<dyn HttpMessageHandler>,
}

impl HttpMessageInvoker {
    /// `new HttpMessageInvoker(handler)`
    pub fn new(handler: impl HttpMessageHandler) -> Self {
        HttpMessageInvoker { handler: Arc::new(handler) }
    }

    /// An invoker over a handler that is shared with others.
    pub fn with_shared_handler(handler: Arc<dyn HttpMessageHandler>) -> Self {
        HttpMessageInvoker { handler }
    }

    /// `SendAsync(request, cancellationToken)`. The request must have an
    /// absolute URI.
    pub async fn send_async(
        &self,
        request: HttpRequestMessage,
        cancellation_token: CancellationToken,
    ) -> Result<HttpResponseMessage> {
        if !request.request_uri.as_ref().is_some_and(|u| u.is_absolute_uri()) {
            return Err(Exception::invalid_operation(
                "An invalid request URI was provided. Either the request URI must be an absolute URI or BaseAddress must be set.",
            ));
        }
        self.handler.send_async(request, cancellation_token).await
    }
}

impl fmt::Debug for HttpMessageInvoker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpMessageInvoker").finish_non_exhaustive()
    }
}
