//! `HttpRequestMessage` and `HttpRequestOptions`.

use std::any::Any;
use std::collections::HashMap;
use std::fmt;
use std::marker::PhantomData;

use rustnet_system::{Result, Version};
use rustnet_uri::{Uri, UriKind};

use crate::content::HttpContent;
use crate::headers::HttpRequestHeaders;
use crate::sockets::coalesce_into;
use crate::{HttpMethod, HttpVersion, HttpVersionPolicy};

/// Anything a request URI can be given as: a string (absolute, or relative
/// to `HttpClient::base_address`) or a [`Uri`], like the `string` and
/// `Uri` overloads in .NET. An empty string means "no URI" (the base
/// address alone).
pub trait IntoRequestUri {
    /// Converts to a URI; fails with `UriFormatException` for a malformed
    /// string.
    fn into_request_uri(self) -> Result<Option<Uri>>;
}

impl IntoRequestUri for &str {
    fn into_request_uri(self) -> Result<Option<Uri>> {
        if self.is_empty() { Ok(None) } else { Uri::with_kind(self, UriKind::RelativeOrAbsolute).map(Some) }
    }
}

impl IntoRequestUri for String {
    fn into_request_uri(self) -> Result<Option<Uri>> {
        self.as_str().into_request_uri()
    }
}

impl IntoRequestUri for &String {
    fn into_request_uri(self) -> Result<Option<Uri>> {
        self.as_str().into_request_uri()
    }
}

impl IntoRequestUri for Uri {
    fn into_request_uri(self) -> Result<Option<Uri>> {
        Ok(Some(self))
    }
}

impl IntoRequestUri for &Uri {
    fn into_request_uri(self) -> Result<Option<Uri>> {
        Ok(Some(self.clone()))
    }
}

impl IntoRequestUri for Option<Uri> {
    fn into_request_uri(self) -> Result<Option<Uri>> {
        Ok(self)
    }
}

/// `HttpRequestOptionsKey<TValue>`: a typed key into [`HttpRequestOptions`].
pub struct HttpRequestOptionsKey<T> {
    key: &'static str,
    _marker: PhantomData<fn() -> T>,
}

impl<T> HttpRequestOptionsKey<T> {
    /// `new HttpRequestOptionsKey<TValue>(key)`
    pub const fn new(key: &'static str) -> Self {
        HttpRequestOptionsKey { key, _marker: PhantomData }
    }

    /// `Key`
    pub fn key(&self) -> &'static str {
        self.key
    }
}

impl<T> Clone for HttpRequestOptionsKey<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for HttpRequestOptionsKey<T> {}

impl<T> fmt::Debug for HttpRequestOptionsKey<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("HttpRequestOptionsKey").field(&self.key).finish()
    }
}

/// `HttpRequestOptions`: per-request values that handlers in the pipeline
/// can read (a retry count, a tracing context, ...). Never sent.
///
/// ```
/// use rustnet_net_http::{HttpRequestMessage, HttpRequestOptionsKey};
///
/// const ATTEMPT: HttpRequestOptionsKey<u32> = HttpRequestOptionsKey::new("Attempt");
/// let mut request = HttpRequestMessage::new();
/// request.options.set(ATTEMPT, 2);
/// assert_eq!(request.options.try_get_value(ATTEMPT), Some(&2));
/// ```
#[derive(Default)]
pub struct HttpRequestOptions {
    values: HashMap<&'static str, Box<dyn Any + Send + Sync>>,
}

impl HttpRequestOptions {
    /// `Set(key, value)`
    pub fn set<T: Send + Sync + 'static>(&mut self, key: HttpRequestOptionsKey<T>, value: T) {
        self.values.insert(key.key, Box::new(value));
    }

    /// `TryGetValue(key, out value)`: `None` if missing or of another type.
    pub fn try_get_value<T: 'static>(&self, key: HttpRequestOptionsKey<T>) -> Option<&T> {
        self.values.get(key.key)?.downcast_ref()
    }

    /// The value, mutably.
    pub fn get_mut<T: 'static>(&mut self, key: HttpRequestOptionsKey<T>) -> Option<&mut T> {
        self.values.get_mut(key.key)?.downcast_mut()
    }

    /// Removes a value, returning it.
    pub fn remove<T: 'static>(&mut self, key: HttpRequestOptionsKey<T>) -> Option<T> {
        let boxed = self.values.remove(key.key)?;
        match boxed.downcast::<T>() {
            Ok(v) => Some(*v),
            Err(other) => {
                self.values.insert(key.key, other);
                None
            }
        }
    }

    /// Whether a value is set for `key`.
    pub fn contains_key(&self, key: &str) -> bool {
        self.values.contains_key(key)
    }

    /// The number of values.
    pub fn len(&self) -> usize {
        self.values.len()
    }

    /// Whether there are no values.
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }
}

impl fmt::Debug for HttpRequestOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_set().entries(self.values.keys()).finish()
    }
}

/// `HttpRequestMessage`: a request to send with `HttpClient::send_async`.
///
/// The .NET properties are public fields; set them directly.
///
/// ```
/// use rustnet_net_http::{HttpMethod, HttpRequestMessage, HttpVersion, StringContent};
///
/// let mut request = HttpRequestMessage::with_uri(HttpMethod::POST, "https://example.com/api/items")?;
/// request.headers.add("X-Trace", "abc")?;
/// request.content = Some(StringContent::new("hi").into());
/// request.version = HttpVersion::VERSION20;
/// assert_eq!(request.request_uri.as_ref().unwrap().to_string(), "https://example.com/api/items");
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
pub struct HttpRequestMessage {
    /// `Method` (default `GET`)
    pub method: HttpMethod,
    /// `RequestUri`: absolute, or relative to the client's base address.
    pub request_uri: Option<Uri>,
    /// `Headers`
    pub headers: HttpRequestHeaders,
    /// `Content`
    pub content: Option<HttpContent>,
    /// `Version` (default 1.1)
    pub version: Version,
    /// `VersionPolicy`
    pub version_policy: HttpVersionPolicy,
    /// `Options`
    pub options: HttpRequestOptions,
    sent: bool,
}

impl HttpRequestMessage {
    /// `new HttpRequestMessage()`: `GET` with no URI.
    pub fn new() -> Self {
        HttpRequestMessage {
            method: HttpMethod::GET,
            request_uri: None,
            headers: HttpRequestHeaders::new(),
            content: None,
            version: HttpVersion::VERSION11,
            version_policy: HttpVersionPolicy::RequestVersionOrLower,
            options: HttpRequestOptions::default(),
            sent: false,
        }
    }

    /// `new HttpRequestMessage(method, requestUri)`: `request_uri` is a
    /// string or a [`Uri`]. Fails with `UriFormatException` for a
    /// malformed string.
    pub fn with_uri(method: HttpMethod, request_uri: impl IntoRequestUri) -> Result<Self> {
        let mut request = Self::new();
        request.method = method;
        request.request_uri = request_uri.into_request_uri()?;
        Ok(request)
    }
}

impl HttpRequestMessage {
    /// The headers of the request and its content as they are sent: repeated
    /// ones joined into one line. For handlers that send requests themselves.
    pub fn to_header_map(&self) -> http::HeaderMap {
        let mut headers = http::HeaderMap::with_capacity(self.headers.len() + 4);
        coalesce_into(&mut headers, self.headers.as_header_map());
        if let Some(content) = &self.content {
            coalesce_into(&mut headers, content.headers.as_header_map());
        }
        headers
    }

    /// Marks the request as sent; `false` if it already was (.NET refuses
    /// to send a request twice).
    pub(crate) fn mark_as_sent(&mut self) -> bool {
        !std::mem::replace(&mut self.sent, true)
    }
}

impl Default for HttpRequestMessage {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for HttpRequestMessage {
    /// `ToString()`, in .NET's format.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Method: {}, RequestUri: '", self.method)?;
        match &self.request_uri {
            Some(u) => write!(f, "{u}")?,
            None => f.write_str("<null>")?,
        }
        write!(f, "', Version: {}, Content: ", self.version)?;
        f.write_str(if self.content.is_some() { "HttpContent" } else { "<null>" })?;
        f.write_str(", Headers:\r\n")?;
        write_headers(f, &self.headers.to_string(), self.content.as_ref().map(|c| c.headers.to_string()))
    }
}

pub(crate) fn write_headers(f: &mut fmt::Formatter<'_>, headers: &str, content: Option<String>) -> fmt::Result {
    f.write_str("{\r\n")?;
    for line in headers.lines().chain(content.as_deref().unwrap_or("").lines()) {
        let line = line.trim_end_matches('\r');
        if !line.is_empty() {
            write!(f, "  {line}\r\n")?;
        }
    }
    f.write_str("}")
}

impl fmt::Debug for HttpRequestMessage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpRequestMessage")
            .field("method", &self.method)
            .field("request_uri", &self.request_uri.as_ref().map(crate::util::without_user_info))
            .field("version", &self.version)
            .field("version_policy", &self.version_policy)
            .field("headers", &self.headers)
            .field("content", &self.content)
            .field("options", &self.options)
            .finish()
    }
}
