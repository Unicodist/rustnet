//! `HttpRequestException`, `HttpIOException` and `HttpRequestError`.

use std::fmt;

use rustnet_system::{Exception, ExceptionKind};

use crate::HttpStatusCode;

/// `HttpRequestError`: why a request failed, carried by
/// `HttpRequestException` and `HttpIOException`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum HttpRequestError {
    /// `Unknown`
    #[default]
    Unknown,
    /// `NameResolutionError`: the host name could not be resolved.
    NameResolutionError,
    /// `ConnectionError`: the connection could not be made or was lost.
    ConnectionError,
    /// `SecureConnectionError`: the TLS handshake failed.
    SecureConnectionError,
    /// `HttpProtocolError`: the server broke the HTTP protocol.
    HttpProtocolError,
    /// `ExtendedConnectNotSupported`
    ExtendedConnectNotSupported,
    /// `VersionNegotiationError`: the requested HTTP version could not be used.
    VersionNegotiationError,
    /// `UserAuthenticationError`
    UserAuthenticationError,
    /// `ProxyTunnelError`: the proxy refused to open a tunnel.
    ProxyTunnelError,
    /// `InvalidResponse`: the response could not be parsed.
    InvalidResponse,
    /// `ResponseEnded`: the response ended before it was complete.
    ResponseEnded,
    /// `ConfigurationLimitExceeded`: a limit such as
    /// `MaxResponseHeadersLength` or `MaxResponseContentBufferSize` was hit.
    ConfigurationLimitExceeded,
}

impl HttpRequestError {
    fn name(self) -> &'static str {
        match self {
            Self::Unknown => "Unknown",
            Self::NameResolutionError => "NameResolutionError",
            Self::ConnectionError => "ConnectionError",
            Self::SecureConnectionError => "SecureConnectionError",
            Self::HttpProtocolError => "HttpProtocolError",
            Self::ExtendedConnectNotSupported => "ExtendedConnectNotSupported",
            Self::VersionNegotiationError => "VersionNegotiationError",
            Self::UserAuthenticationError => "UserAuthenticationError",
            Self::ProxyTunnelError => "ProxyTunnelError",
            Self::InvalidResponse => "InvalidResponse",
            Self::ResponseEnded => "ResponseEnded",
            Self::ConfigurationLimitExceeded => "ConfigurationLimitExceeded",
        }
    }

    fn from_name(name: &str) -> Self {
        [
            Self::NameResolutionError,
            Self::ConnectionError,
            Self::SecureConnectionError,
            Self::HttpProtocolError,
            Self::ExtendedConnectNotSupported,
            Self::VersionNegotiationError,
            Self::UserAuthenticationError,
            Self::ProxyTunnelError,
            Self::InvalidResponse,
            Self::ResponseEnded,
            Self::ConfigurationLimitExceeded,
        ]
        .into_iter()
        .find(|e| e.name() == name)
        .unwrap_or(Self::Unknown)
    }
}

impl fmt::Display for HttpRequestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

const STATUS_CODE_KEY: &str = "StatusCode";
const ERROR_KEY: &str = "HttpRequestError";

/// Builds an `HttpRequestException`: `new HttpRequestException(httpRequestError, message, inner, statusCode)`.
/// The error and status code are kept in [`Exception::data`] and read back
/// through [`HttpRequestExceptionExt`].
pub fn http_request_exception(
    error: HttpRequestError,
    message: impl Into<String>,
    inner: Option<Exception>,
    status_code: Option<HttpStatusCode>,
) -> Exception {
    with_details(Exception::of_kind(ExceptionKind::HttpRequestException, message), error, inner, status_code)
}

/// Builds an `HttpIOException` (`new HttpIOException(httpRequestError, message, inner)`).
pub fn http_io_exception(error: HttpRequestError, message: impl Into<String>, inner: Option<Exception>) -> Exception {
    with_details(Exception::of_kind(ExceptionKind::HttpIOException, message), error, inner, None)
}

fn with_details(
    mut ex: Exception,
    error: HttpRequestError,
    inner: Option<Exception>,
    status_code: Option<HttpStatusCode>,
) -> Exception {
    if error != HttpRequestError::Unknown {
        ex = ex.with_data(ERROR_KEY, error.name());
    }
    if let Some(code) = status_code {
        ex = ex.with_data(STATUS_CODE_KEY, code.value().to_string());
    }
    if let Some(inner) = inner {
        ex = ex.with_inner(inner);
    }
    ex
}

/// The `HttpRequestException.StatusCode` and `HttpRequestError`
/// properties, on any [`Exception`].
///
/// ```
/// use rustnet_net_http::{HttpRequestError, HttpRequestExceptionExt, HttpResponseMessage, HttpStatusCode};
///
/// let response = HttpResponseMessage::with_status(HttpStatusCode::NOT_FOUND);
/// let ex = response.ensure_success_status_code().unwrap_err();
/// assert_eq!(ex.status_code(), Some(HttpStatusCode::NOT_FOUND));
/// assert_eq!(ex.http_request_error(), HttpRequestError::Unknown);
/// ```
pub trait HttpRequestExceptionExt {
    /// `StatusCode`: set when the exception came from
    /// `EnsureSuccessStatusCode` (or a helper such as `GetStringAsync`).
    fn status_code(&self) -> Option<HttpStatusCode>;

    /// `HttpRequestError`
    fn http_request_error(&self) -> HttpRequestError;
}

impl HttpRequestExceptionExt for Exception {
    fn status_code(&self) -> Option<HttpStatusCode> {
        self.data()
            .iter()
            .find(|(k, _)| k == STATUS_CODE_KEY)
            .and_then(|(_, v)| v.parse::<u16>().ok())
            .map(HttpStatusCode::from)
    }

    fn http_request_error(&self) -> HttpRequestError {
        self.data()
            .iter()
            .find(|(k, _)| k == ERROR_KEY)
            .map_or(HttpRequestError::Unknown, |(_, v)| HttpRequestError::from_name(v))
    }
}
