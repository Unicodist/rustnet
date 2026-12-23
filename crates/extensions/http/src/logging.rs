//! Request logging: the two default handlers, `IHttpClientLogger` and
//! header redaction.

use std::any::Any;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Instant;

use rustnet_extensions_dependency_injection_abstractions::{Injectable, ServiceProviderExt};
use rustnet_extensions_logging::{
    EventId, ILogger, ILoggerFactory, LogLevel, LogState, LogValue, ORIGINAL_FORMAT, ScopeState, log_information,
};
use rustnet_extensions_options::IOptionsMonitor;
use rustnet_net_http::headers::HttpHeaders;
use rustnet_net_http::{DelegatingHandler, HttpFuture, HttpMessageHandler, HttpRequestMessage, HttpResponseMessage};
use rustnet_system::{Environment, Exception, Result, TimeSpan};
use rustnet_threading::CancellationToken;
use rustnet_uri::Uri;

use crate::{
    HttpClientFactoryOptions, HttpMessageHandlerBuilder, IHttpMessageHandlerBuilderFilter, ShouldRedactHeaderValue,
};

/// What [`IHttpClientLogger::log_request_start`] hands to the call that ends
/// the request.
pub type HttpClientLoggerContext = Option<Box<dyn Any + Send>>;

/// `IHttpClientLogger`: logs the requests of a client in your own way. Add
/// it with [`HttpClientBuilder::add_logger`](crate::HttpClientBuilder::add_logger).
///
/// Each request gets one `log_request_start`, and then either a
/// `log_request_stop` or a `log_request_failed`. A request that times out or
/// is canceled counts as failed, with a `TaskCanceledException`.
///
/// ```
/// use rustnet_extensions_dependency_injection::*;
/// use rustnet_extensions_http::*;
/// use rustnet_net_http::{HttpRequestMessage, HttpResponseMessage};
/// use rustnet_system::{Exception, TimeSpan};
///
/// #[derive(Injectable)]
/// struct ConsoleRequestLogger;
///
/// impl IHttpClientLogger for ConsoleRequestLogger {
///     fn log_request_start(&self, request: &HttpRequestMessage) -> HttpClientLoggerContext {
///         Some(Box::new(request.method.to_string()))
///     }
///
///     fn log_request_stop(&self, context: HttpClientLoggerContext, response: &HttpResponseMessage, elapsed: TimeSpan) {
///         let method = context.and_then(|c| c.downcast::<String>().ok());
///         println!("{method:?}: {} in {elapsed}", response.status_code.value());
///     }
///
///     fn log_request_failed(&self, _: HttpClientLoggerContext, exception: &Exception, elapsed: TimeSpan) {
///         println!("{exception} after {elapsed}");
///     }
/// }
///
/// let mut services = ServiceCollection::new();
/// services.add_singleton::<ConsoleRequestLogger, ConsoleRequestLogger>();
/// services.add_http_client_named("api").remove_all_loggers().add_logger::<ConsoleRequestLogger>();
/// ```
pub trait IHttpClientLogger: Send + Sync + 'static {
    /// `LogRequestStart(request)`. Put what the other methods need to know
    /// about the request in the returned context.
    fn log_request_start(&self, request: &HttpRequestMessage) -> HttpClientLoggerContext;

    /// `LogRequestStop(context, request, response, elapsed)`: the headers of
    /// the response have arrived. The request is in
    /// [`response.request_message`](HttpResponseMessage::request_message).
    fn log_request_stop(&self, context: HttpClientLoggerContext, response: &HttpResponseMessage, elapsed: TimeSpan);

    /// `LogRequestFailed(context, request, response, exception, elapsed)`
    fn log_request_failed(&self, context: HttpClientLoggerContext, exception: &Exception, elapsed: TimeSpan);
}

/// `HttpClientLoggerHandler`: calls a logger around the rest of the pipeline.
pub(crate) struct LoggerHandler<L>(pub(crate) L);

impl<L: IHttpClientLogger> DelegatingHandler for LoggerHandler<L> {
    fn send_async<'a>(
        &'a self,
        request: HttpRequestMessage,
        cancellation_token: CancellationToken,
        inner_handler: &'a dyn HttpMessageHandler,
    ) -> HttpFuture<'a> {
        Box::pin(async move {
            let logger = &self.0;
            let context = logger.log_request_start(&request);
            let pending = Pending { logger, context, started: Instant::now(), done: false };
            let result = inner_handler.send_async(request, cancellation_token).await;
            pending.finish(&result);
            result
        })
    }
}

impl<L: IHttpClientLogger + ?Sized> IHttpClientLogger for Arc<L> {
    fn log_request_start(&self, request: &HttpRequestMessage) -> HttpClientLoggerContext {
        (**self).log_request_start(request)
    }
    fn log_request_stop(&self, context: HttpClientLoggerContext, response: &HttpResponseMessage, elapsed: TimeSpan) {
        (**self).log_request_stop(context, response, elapsed)
    }
    fn log_request_failed(&self, context: HttpClientLoggerContext, exception: &Exception, elapsed: TimeSpan) {
        (**self).log_request_failed(context, exception, elapsed)
    }
}

/// A request that has started. `HttpClient` drops the pipeline's future on a
/// timeout or cancellation, which the handlers then see as this being
/// dropped.
struct Pending<'a, L: IHttpClientLogger> {
    logger: &'a L,
    context: HttpClientLoggerContext,
    started: Instant,
    done: bool,
}

impl<L: IHttpClientLogger> Pending<'_, L> {
    fn finish(mut self, result: &Result<HttpResponseMessage>) {
        self.done = true;
        let elapsed = TimeSpan::from(self.started.elapsed());
        match result {
            Ok(response) => self.logger.log_request_stop(self.context.take(), response, elapsed),
            Err(exception) => self.logger.log_request_failed(self.context.take(), exception, elapsed),
        }
    }
}

impl<L: IHttpClientLogger> Drop for Pending<'_, L> {
    fn drop(&mut self) {
        if !self.done && !std::thread::panicking() {
            let elapsed = TimeSpan::from(self.started.elapsed());
            self.logger.log_request_failed(self.context.take(), &Exception::task_canceled(), elapsed);
        }
    }
}

/// `LoggingHttpMessageHandlerBuilderFilter`: puts the default logging
/// handlers around, and at the end of, every pipeline.
pub(crate) struct LoggingFilter {
    options: Arc<dyn IOptionsMonitor<HttpClientFactoryOptions>>,
}

impl Injectable for LoggingFilter {
    fn create(services: &dyn rustnet_extensions_dependency_injection_abstractions::IServiceProvider) -> Result<Self> {
        Ok(LoggingFilter { options: services.get_required_service()? })
    }
}

rustnet_extensions_dependency_injection_abstractions::implements!(LoggingFilter: dyn IHttpMessageHandlerBuilderFilter);

impl IHttpMessageHandlerBuilderFilter for LoggingFilter {
    fn configure(
        &self,
        builder: &mut HttpMessageHandlerBuilder<'_>,
        next: &dyn Fn(&mut HttpMessageHandlerBuilder<'_>) -> Result<()>,
    ) -> Result<()> {
        // The others first, so that these two enclose what they add.
        next(builder)?;
        let options = self.options.get(builder.name())?;
        if options.suppress_default_logging {
            return Ok(());
        }
        let name = if builder.name().is_empty() { "Default" } else { builder.name() };
        let loggers = builder.services().get_required_service::<dyn ILoggerFactory>()?;
        let handler = |category: &str, events: &'static Events| DefaultLogger {
            logger: loggers.create_logger(&format!("System.Net.Http.HttpClient.{name}.{category}")),
            should_redact_header_value: options.should_redact_header_value.clone(),
            events,
        };
        let outer = LoggingScopeHandler(LoggerHandler(handler("LogicalHandler", &PIPELINE_EVENTS)));
        builder.additional_handlers.insert(0, Arc::new(outer));
        builder.additional_handlers.push(Arc::new(LoggerHandler(handler("ClientHandler", &REQUEST_EVENTS))));
        Ok(())
    }
}

/// The event ids of one of the two default handlers.
struct Events {
    /// Whether these are the events of the whole pipeline.
    pipeline: bool,
    start: EventId,
    end: EventId,
    request_header: EventId,
    response_header: EventId,
    failed: EventId,
}

static PIPELINE_EVENTS: Events = Events {
    pipeline: true,
    start: EventId::new(100, "RequestPipelineStart"),
    end: EventId::new(101, "RequestPipelineEnd"),
    request_header: EventId::new(102, "RequestPipelineRequestHeader"),
    response_header: EventId::new(103, "RequestPipelineResponseHeader"),
    failed: EventId::new(104, "RequestPipelineFailed"),
};

static REQUEST_EVENTS: Events = Events {
    pipeline: false,
    start: EventId::new(100, "RequestStart"),
    end: EventId::new(101, "RequestEnd"),
    request_header: EventId::new(102, "RequestHeader"),
    response_header: EventId::new(103, "ResponseHeader"),
    failed: EventId::new(104, "RequestFailed"),
};

/// What `LoggingHttpMessageHandler` and `LoggingScopeHttpMessageHandler`
/// write.
struct DefaultLogger {
    logger: Arc<dyn ILogger>,
    should_redact_header_value: ShouldRedactHeaderValue,
    events: &'static Events,
}

impl DefaultLogger {
    fn log_headers(&self, event: EventId, title: &str, headers: &HttpHeaders, content: Option<&HttpHeaders>) {
        let state = HeadersLogValue::new(title, [Some(headers), content], &*self.should_redact_header_value);
        self.logger.log(LogLevel::Trace, event, &state, None);
    }
}

impl IHttpClientLogger for DefaultLogger {
    fn log_request_start(&self, request: &HttpRequestMessage) -> HttpClientLoggerContext {
        if self.logger.is_enabled(LogLevel::Information) {
            let (method, uri) = (&request.method, redacted_uri(request.request_uri.as_ref()));
            let event = self.events.start;
            if self.events.pipeline {
                log_information!(
                    self.logger,
                    event_id = event,
                    "Start processing HTTP request {HttpMethod} {Uri}",
                    method,
                    uri
                );
            } else {
                log_information!(self.logger, event_id = event, "Sending HTTP request {HttpMethod} {Uri}", method, uri);
            }
        }
        if self.logger.is_enabled(LogLevel::Trace) {
            let content = request.content.as_ref().map(|content| &*content.headers);
            self.log_headers(self.events.request_header, "Request", &request.headers, content);
        }
        None
    }

    fn log_request_stop(&self, _: HttpClientLoggerContext, response: &HttpResponseMessage, elapsed: TimeSpan) {
        let (elapsed, status) = (elapsed.total_milliseconds(), response.status_code.value());
        let event = self.events.end;
        if self.events.pipeline {
            log_information!(
                self.logger,
                event_id = event,
                "End processing HTTP request after {ElapsedMilliseconds}ms - {StatusCode}",
                elapsed,
                status
            );
        } else {
            log_information!(
                self.logger,
                event_id = event,
                "Received HTTP response headers after {ElapsedMilliseconds}ms - {StatusCode}",
                elapsed,
                status
            );
        }
        if self.logger.is_enabled(LogLevel::Trace) {
            let content = Some(&*response.content.headers);
            self.log_headers(self.events.response_header, "Response", &response.headers, content);
        }
    }

    fn log_request_failed(&self, _: HttpClientLoggerContext, exception: &Exception, elapsed: TimeSpan) {
        log_information!(
            self.logger,
            event_id = self.events.failed,
            exception = exception,
            "HTTP request failed after {ElapsedMilliseconds}ms",
            elapsed.total_milliseconds()
        );
    }
}

/// `LoggingScopeHttpMessageHandler`: logs the whole pipeline, inside a scope
/// that tells which request everything logged meanwhile belongs to.
struct LoggingScopeHandler(LoggerHandler<DefaultLogger>);

impl DelegatingHandler for LoggingScopeHandler {
    fn send_async<'a>(
        &'a self,
        request: HttpRequestMessage,
        cancellation_token: CancellationToken,
        inner_handler: &'a dyn HttpMessageHandler,
    ) -> HttpFuture<'a> {
        let logger = &*self.0.0.logger;
        let method = request.method.to_string();
        let uri = redacted_uri(request.request_uri.as_ref());
        let state = Arc::new(rustnet_extensions_logging::OwnedFormattedLogValues::parse(
            "HTTP {HttpMethod} {Uri}",
            &[LogValue::Str(&method), uri.as_deref().map_or(LogValue::Null, LogValue::Str)],
        ));
        let future = self.0.send_async(request, cancellation_token, inner_handler);
        Box::pin(InScope { logger, state, future: Some(future) })
    }
}

/// Polls a request, and drops it if it is canceled, inside a logger scope.
struct InScope<'a> {
    logger: &'a dyn ILogger,
    state: ScopeState,
    future: Option<HttpFuture<'a>>,
}

impl Future for InScope<'_> {
    type Output = Result<HttpResponseMessage>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = &mut *self;
        let _scope = this.logger.begin_scope(this.state.clone());
        let future = this.future.as_mut().expect("polled after completion");
        let output = std::task::ready!(future.as_mut().poll(cx));
        this.future = None;
        Poll::Ready(output)
    }
}

impl Drop for InScope<'_> {
    fn drop(&mut self) {
        if let Some(future) = self.future.take() {
            let _scope = self.logger.begin_scope(self.state.clone());
            drop(future);
        }
    }
}

/// `UriRedactionHelper.GetRedactedUriString`: the URI without user info and
/// fragment, and with `*` for its query, which may hold secrets. A relative
/// URI, which is not taken apart, is `*` as a whole.
fn redacted_uri(uri: Option<&Uri>) -> Option<String> {
    let uri = uri?;
    if is_uri_redaction_disabled() {
        return Some(uri.to_string());
    }
    if !uri.is_absolute_uri() {
        return Some("*".to_owned());
    }
    let parts = || -> Result<String> {
        let path_and_query = uri.path_and_query()?;
        let (path, redacted) = match path_and_query.split_once('?') {
            Some((path, query)) if !query.is_empty() => (path, "?*"),
            _ => (path_and_query, ""),
        };
        let (scheme, host) = (uri.scheme()?, uri.host()?);
        Ok(if uri.is_default_port()? {
            format!("{scheme}://{host}{path}{redacted}")
        } else {
            format!("{scheme}://{host}:{}{path}{redacted}", uri.port()?)
        })
    };
    parts().ok()
}

/// `DOTNET_SYSTEM_NET_HTTP_DISABLEURIREDACTION`: `1` or `true` logs URIs whole.
fn is_uri_redaction_disabled() -> bool {
    static DISABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *DISABLED.get_or_init(|| {
        Environment::get_environment_variable("DOTNET_SYSTEM_NET_HTTP_DISABLEURIREDACTION")
            .is_some_and(|value| value == "1" || value.eq_ignore_ascii_case("true"))
    })
}

/// `HttpHeadersLogValue`: one property per header.
struct HeadersLogValue {
    headers: Vec<(String, String)>,
    text: String,
}

impl HeadersLogValue {
    fn new(
        title: &str,
        headers: [Option<&HttpHeaders>; 2],
        should_redact: &(dyn Fn(&str) -> bool + Send + Sync),
    ) -> Self {
        let headers: Vec<(String, String)> = headers
            .into_iter()
            .flatten()
            .flat_map(HttpHeaders::iter)
            .map(|(name, values)| {
                let value = if should_redact(name) { "*".to_owned() } else { values.join(", ") };
                (name.to_owned(), value)
            })
            .collect();
        let mut text = format!("{title} Headers:\n");
        for (name, value) in &headers {
            text.push_str(&format!("{name}: {value}\n"));
        }
        HeadersLogValue { headers, text }
    }
}

impl fmt::Display for HeadersLogValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

impl LogState for HeadersLogValue {
    fn property_count(&self) -> usize {
        self.headers.len() + 1
    }

    fn property(&self, index: usize) -> Option<(&str, LogValue<'_>)> {
        match self.headers.get(index) {
            Some((name, value)) => Some((name, LogValue::Str(value))),
            None => (index == self.headers.len()).then_some((ORIGINAL_FORMAT, LogValue::Str(&self.text))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uris_are_logged_without_secrets() {
        let redact = |uri: &str| redacted_uri(Some(&Uri::new(uri).unwrap())).unwrap();
        assert_eq!(redact("https://example.com/a/b"), "https://example.com/a/b");
        assert_eq!(redact("https://example.com/a?token=x#frag"), "https://example.com/a?*");
        assert_eq!(redact("http://user:pw@example.com:8080/a?b"), "http://example.com:8080/a?*");
        assert_eq!(redact("http://[::1]:81/?q=1"), "http://[::1]:81/?*");
        assert_eq!(redact("https://example.com/#frag"), "https://example.com/");
        let relative = Uri::with_kind("users?token=x", rustnet_uri::UriKind::Relative).unwrap();
        assert_eq!(redacted_uri(Some(&relative)).unwrap(), "*");
        assert_eq!(redacted_uri(None), None);
    }
}
