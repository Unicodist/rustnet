//! `HttpResponseMessage`.

use std::fmt;

use http::header::{CONTENT_LENGTH, HeaderMap, HeaderName};
use rustnet_system::{Result, Version};

use crate::content::HttpContent;
use crate::error::{HttpRequestError, http_request_exception};
use crate::headers::{HttpContentHeaders, HttpResponseHeaders, is_content_header};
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

    /// A message for a response of the `http` crate, whose body is read
    /// from `body` as it arrives.
    pub fn from_http<B>(response: http::Response<B>) -> Self
    where
        B: http_body::Body<Data = bytes::Bytes> + Send + 'static,
        B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
    {
        let (mut parts, body) = response.into_parts();
        let mut content_headers = HeaderMap::new();
        let mut message = Self::from_parts(&mut parts, &mut content_headers);
        message.content = HttpContent::from_body(body);
        // The length of the body, unless the response says otherwise.
        if let Some(length) = message.content.headers.as_header_map().get(CONTENT_LENGTH) {
            content_headers.entry(CONTENT_LENGTH).or_insert(length.clone());
        }
        message.content.headers = HttpContentHeaders::from_map(content_headers);
        message
    }

    /// The message without its content, whose headers go to `content_headers`.
    pub(crate) fn from_parts(parts: &mut http::response::Parts, content_headers: &mut HeaderMap) -> Self {
        let mut message = Self::with_status(HttpStatusCode::from(parts.status));
        message.version = match parts.version {
            http::Version::HTTP_09 => Version::from_major_minor(0, 9),
            http::Version::HTTP_10 => HttpVersion::VERSION10,
            http::Version::HTTP_2 => HttpVersion::VERSION20,
            http::Version::HTTP_3 => HttpVersion::VERSION30,
            _ => HttpVersion::VERSION11,
        };
        let mut headers = HeaderMap::with_capacity(parts.headers.len());
        let mut current: Option<HeaderName> = None;
        for (name, value) in std::mem::take(&mut parts.headers) {
            if let Some(name) = name {
                current = Some(name);
            }
            let name = current.clone().expect("the first entry has a name");
            if is_content_header(name.as_str()) {
                content_headers.append(name, value);
            } else {
                headers.append(name, value);
            }
        }
        message.headers = HttpResponseHeaders::from_map(headers);
        message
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

#[cfg(test)]
mod tests {
    use super::*;
    use http_body_util::Full;

    #[test]
    fn from_http_separates_the_headers_of_the_content() {
        let response = http::Response::builder()
            .status(201)
            .version(http::Version::HTTP_2)
            .header("content-type", "text/plain")
            .header("set-cookie", "a=1")
            .header("set-cookie", "b=2")
            .body(Full::new(bytes::Bytes::from("hello")))
            .unwrap();
        let mut message = HttpResponseMessage::from_http(response);
        assert_eq!(message.status_code, HttpStatusCode::CREATED);
        assert_eq!(message.version, HttpVersion::VERSION20);
        assert_eq!(message.headers.try_get_values("Set-Cookie").unwrap(), ["a=1", "b=2"]);
        assert!(!message.headers.contains("Content-Type"));
        assert_eq!(message.content.headers.content_type().unwrap().to_string(), "text/plain");
        assert_eq!(message.content.headers.content_length(), Some(5));
        let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
        assert_eq!(runtime.block_on(message.content.read_as_string_async()).unwrap(), "hello");
    }

    #[test]
    fn the_header_map_of_a_request_is_what_is_sent() {
        let mut request = HttpRequestMessage::with_uri(crate::HttpMethod::POST, "http://localhost/").unwrap();
        request.headers.add("X-Many", "1").unwrap();
        request.headers.add("X-Many", "2").unwrap();
        request.content = Some(crate::StringContent::new("abc").into());
        let headers = request.to_header_map();
        assert_eq!(headers["x-many"], "1, 2");
        assert_eq!(headers["content-type"], "text/plain; charset=utf-8");
    }
}
