//! `HttpResponseMessage`.

use std::fmt;

use rustnet_system::{Result, Version};

use crate::content::HttpContent;
use crate::error::{HttpRequestError, http_request_exception};
use crate::headers::HttpResponseHeaders;
use crate::request::write_headers;
use crate::{HttpRequestMessage, HttpStatusCode, HttpVersion};

/// `HttpResponseMessage`: the status, headers and body of a response.
///
/// The .NET properties are public fields, except the reason phrase, which
/// falls back to the standard one for the status code.
///
/// ```
/// use rustnet_net_http::{HttpResponseMessage, HttpStatusCode};
///
/// let response = HttpResponseMessage::with_status(HttpStatusCode::NOT_FOUND);
/// assert!(!response.is_success_status_code());
/// assert_eq!(response.reason_phrase(), Some("Not Found"));
/// let ex = response.ensure_success_status_code().unwrap_err();
/// assert_eq!(ex.message(), "Response status code does not indicate success: 404 (Not Found).");
/// ```
pub struct HttpResponseMessage {
    /// `StatusCode` (default `200 OK`)
    pub status_code: HttpStatusCode,
    /// `Headers`
    pub headers: HttpResponseHeaders,
    /// `TrailingHeaders`: trailers sent after the body (HTTP/2 or chunked).
    pub trailing_headers: HttpResponseHeaders,
    /// `Content`: never null, like .NET; empty if the response has no body.
    pub content: HttpContent,
    /// `Version`
    pub version: Version,
    /// `RequestMessage`: the request that led to this response (after
    /// redirects, the last one), when sent through `HttpClient`.
    pub request_message: Option<HttpRequestMessage>,
    reason_phrase: Option<String>,
}

impl HttpResponseMessage {
    /// `new HttpResponseMessage()`: `200 OK`.
    pub fn new() -> Self {
        Self::with_status(HttpStatusCode::OK)
    }

    /// `new HttpResponseMessage(statusCode)`
    pub fn with_status(status_code: HttpStatusCode) -> Self {
        HttpResponseMessage {
            status_code,
            headers: HttpResponseHeaders::new(),
            trailing_headers: HttpResponseHeaders::new(),
            content: HttpContent::empty(),
            version: HttpVersion::VERSION11,
            request_message: None,
            reason_phrase: None,
        }
    }

    /// `ReasonPhrase`: the phrase the server sent, else the standard one.
    pub fn reason_phrase(&self) -> Option<&str> {
        self.reason_phrase.as_deref().or_else(|| self.status_code.reason_phrase())
    }

    /// `ReasonPhrase = value`
    pub fn set_reason_phrase(&mut self, reason_phrase: Option<String>) {
        self.reason_phrase = reason_phrase;
    }

    /// `IsSuccessStatusCode`: the status code is 2xx.
    pub fn is_success_status_code(&self) -> bool {
        self.status_code.is_success()
    }

    /// `EnsureSuccessStatusCode()`: fails with `HttpRequestException`
    /// (with [`status_code`](crate::HttpRequestExceptionExt::status_code)
    /// set) unless the status code is 2xx.
    pub fn ensure_success_status_code(&self) -> Result<&Self> {
        if self.is_success_status_code() {
            return Ok(self);
        }
        let message = match self.reason_phrase() {
            Some(phrase) => {
                format!("Response status code does not indicate success: {} ({phrase}).", self.status_code.value())
            }
            None => format!("Response status code does not indicate success: {}.", self.status_code.value()),
        };
        Err(http_request_exception(HttpRequestError::Unknown, message, None, Some(self.status_code)))
    }
}

impl Default for HttpResponseMessage {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for HttpResponseMessage {
    /// `ToString()`, in .NET's format.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "StatusCode: {}, ReasonPhrase: '{}', Version: {}, Content: HttpContent, Headers:\r\n",
            self.status_code.value(),
            self.reason_phrase().unwrap_or("<null>"),
            self.version
        )?;
        write_headers(f, &self.headers.to_string(), Some(self.content.headers.to_string()))
    }
}

impl fmt::Debug for HttpResponseMessage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpResponseMessage")
            .field("status_code", &self.status_code)
            .field("reason_phrase", &self.reason_phrase())
            .field("version", &self.version)
            .field("headers", &self.headers)
            .field("content", &self.content)
            .finish()
    }
}
