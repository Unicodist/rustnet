//! Answers the requests of pages: the application's files, and calls to
//! Rust. Nothing listens on the network; the web view hands the requests over
//! inside the process.

use crate::content::{IContentProvider, content_path, content_type};
use crate::ipc::{IpcHandlers, IpcInvokeEvent, error_body, is_cancellation};
use crate::{BrowserWindow, DesktopOptions};
use http::header::{self, HeaderName, HeaderValue};
use http::{Method, Request, Response, StatusCode};
use rustnet_extensions_hosting::logging::{log_debug, log_error, log_warning};
use rustnet_extensions_hosting::{ILogger, IServiceScopeFactory};
use rustnet_system::Exception;
use std::borrow::Cow;
use std::sync::Arc;

pub(crate) const SCHEME: &str = "app";

/// The origin of the application's pages. WebView2 has no schemes of its own
/// that work everywhere, so there it is a host name, which is not looked up.
pub(crate) const ORIGIN: &str = if cfg!(windows) { "https://app.localhost" } else { "app://localhost" };

const INVOKE_PATH: &str = "/_rustnet/invoke";
const KEY_HEADER: &str = "x-rustnet-key";
const CHANNEL_HEADER: &str = "x-rustnet-channel";

pub(crate) type WebResponse = Response<Cow<'static, [u8]>>;

/// Whether `url` is in `origin`. The URL must come from the web view, which
/// writes them in one way only.
pub(crate) fn is_in_origin(url: &str, origin: &str) -> bool {
    url.strip_prefix(origin).is_some_and(|rest| rest.is_empty() || rest.starts_with(['/', '?', '#']))
}

/// The script that gives the application's pages `window.rustnet`.
pub(crate) fn bridge_script(key: &str) -> String {
    include_str!("bridge.js").replace("__ORIGIN__", ORIGIN).replace("__KEY__", key)
}

pub(crate) struct Protocol {
    pub content: Arc<dyn IContentProvider>,
    pub handlers: Arc<IpcHandlers>,
    pub scopes: Arc<dyn IServiceScopeFactory>,
    pub logger: Arc<dyn ILogger>,
    policy: Option<HeaderValue>,
}

impl Protocol {
    pub fn new(
        options: &DesktopOptions,
        content: Arc<dyn IContentProvider>,
        handlers: Arc<IpcHandlers>,
        scopes: Arc<dyn IServiceScopeFactory>,
        logger: Arc<dyn ILogger>,
    ) -> Self {
        // `DesktopOptions::validate` has checked that it is a header value.
        let policy = options.content_security_policy.as_deref().and_then(|policy| HeaderValue::from_str(policy).ok());
        Self { content, handlers, scopes, logger, policy }
    }

    pub async fn respond(&self, window: BrowserWindow, request: Request<Vec<u8>>) -> WebResponse {
        if request.uri().host() != Some("localhost") {
            return empty(StatusCode::NOT_FOUND);
        }
        if request.uri().path() == INVOKE_PATH {
            return self.invoke(window, request).await;
        }
        if request.method() != Method::GET && request.method() != Method::HEAD {
            return empty(StatusCode::METHOD_NOT_ALLOWED);
        }
        self.file(request.uri().path()).await
    }

    async fn file(&self, url_path: &str) -> WebResponse {
        let Some(path) = content_path(url_path) else {
            log_warning!(self.logger, event_id = 1, "The page asked for '{Path}', which is not a valid path", url_path);
            return empty(StatusCode::NOT_FOUND);
        };
        match self.content.get_content(&path).await {
            Ok(Some(bytes)) => {
                let mut response = with_type(StatusCode::OK, HeaderValue::from_static(content_type(&path)), bytes);
                if let Some(policy) = &self.policy {
                    response.headers_mut().insert(header::CONTENT_SECURITY_POLICY, policy.clone());
                }
                response
            }
            Ok(None) => {
                log_warning!(self.logger, event_id = 2, "The application has no file '{Path}'", &path);
                empty(StatusCode::NOT_FOUND)
            }
            Err(exception) => {
                log_error!(self.logger, exception = &exception, event_id = 3, "Could not read '{Path}'", &path);
                empty(StatusCode::INTERNAL_SERVER_ERROR)
            }
        }
    }

    async fn invoke(&self, window: BrowserWindow, request: Request<Vec<u8>>) -> WebResponse {
        if request.method() != Method::POST {
            return empty(StatusCode::METHOD_NOT_ALLOWED);
        }
        // Only the bridge has the key, and it only runs in the application's
        // own pages. Frames and other sites don't get this far.
        let header = |name: &str| request.headers().get(name).map(HeaderValue::as_bytes);
        if header(KEY_HEADER) != Some(window.key().as_bytes()) {
            log_warning!(
                self.logger,
                event_id = 4,
                "Refused a call that didn't come from one of the application's pages"
            );
            return empty(StatusCode::FORBIDDEN);
        }
        let channel = percent_encoding::percent_decode(header(CHANNEL_HEADER).unwrap_or_default());
        let channel = channel.decode_utf8_lossy().into_owned();
        let Some(registration) = self.handlers.get(&channel) else {
            log_warning!(self.logger, event_id = 5, "The page called '{Channel}', which has no handler", &channel);
            let message = format!("The channel '{channel}' has no handler.");
            return failure(StatusCode::NOT_FOUND, &Exception::invalid_operation(message));
        };
        let event = IpcInvokeEvent::new(window, self.scopes.clone());
        match (registration.handler)(event, request.into_body()).await {
            Ok(body) if registration.binary => {
                with_type(StatusCode::OK, HeaderValue::from_static("application/octet-stream"), Cow::Owned(body))
            }
            Ok(body) => with_type(StatusCode::OK, HeaderValue::from_static("application/json"), Cow::Owned(body)),
            Err(exception) => {
                if is_cancellation(&exception) {
                    log_debug!(self.logger, event_id = 6, "The call to '{Channel}' was canceled", &channel);
                } else {
                    log_error!(
                        self.logger,
                        exception = &exception,
                        event_id = 7,
                        "The call to '{Channel}' failed",
                        &channel
                    );
                }
                failure(StatusCode::INTERNAL_SERVER_ERROR, &exception)
            }
        }
    }
}

pub(crate) fn failure(status: StatusCode, exception: &Exception) -> WebResponse {
    with_type(status, HeaderValue::from_static("application/json"), Cow::Owned(error_body(exception)))
}

fn empty(status: StatusCode) -> WebResponse {
    with_type(status, HeaderValue::from_static("text/plain; charset=utf-8"), Cow::Borrowed(b""))
}

fn with_type(status: StatusCode, content_type: HeaderValue, body: Cow<'static, [u8]>) -> WebResponse {
    let mut response = Response::new(body);
    *response.status_mut() = status;
    let headers: [(HeaderName, HeaderValue); 3] = [
        (header::CONTENT_TYPE, content_type),
        (header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff")),
        (header::CACHE_CONTROL, HeaderValue::from_static("no-cache")),
    ];
    response.headers_mut().extend(headers);
    response
}
