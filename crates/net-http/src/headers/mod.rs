//! `System.Net.Http.Headers`: the header collections of requests,
//! responses and content, and the typed header values.
//!
//! Headers are stored in an [`http::HeaderMap`], so they move to and from
//! the transport without copying. Names are case-insensitive; known
//! headers are shown with their usual casing (`Content-Type`), other names
//! in lower case, the form HTTP/2 puts on the wire.

mod known;
pub(crate) mod rules;
mod values;

use std::fmt;
use std::marker::PhantomData;
use std::ops::{Deref, DerefMut};

use http::header::{HeaderMap, HeaderName, HeaderValue};
use rustnet_system::{Convert, DateTimeOffset, Exception, Result, TimeSpan};
use rustnet_uri::{Uri, UriKind};

pub use values::{
    AuthenticationHeaderValue, CacheControlHeaderValue, ContentDispositionHeaderValue, ContentRangeHeaderValue,
    EntityTagHeaderValue, HeaderValueElement, MediaTypeHeaderValue, MediaTypeWithQualityHeaderValue,
    NameValueHeaderValue, ProductHeaderValue, ProductInfoHeaderValue, RangeHeaderValue, RangeItemHeaderValue,
    RetryConditionHeaderValue, StringWithQualityHeaderValue,
};

use known::{Category, KnownHeader};
pub(crate) use known::{is_content_header, lookup as lookup_known};

pub(crate) use values::invalid_format;

/// Which collection a set of headers belongs to; decides which known
/// headers it accepts, as .NET's `HttpHeaderType` does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HeaderKind {
    Request,
    Response,
    Content,
}

/// `HttpHeaders`: a case-insensitive, multi-valued collection of headers,
/// the common base of [`HttpRequestHeaders`], [`HttpResponseHeaders`] and
/// [`HttpContentHeaders`] (which dereference to it).
///
/// [`add`](Self::add) validates values of known headers (`Accept`,
/// `Authorization`, ...) and refuses headers that belong to another
/// collection (`Content-Type` on request headers is a content header);
/// [`try_add_without_validation`](Self::try_add_without_validation) skips
/// the value check.
#[derive(Clone)]
pub struct HttpHeaders {
    map: HeaderMap,
    kind: HeaderKind,
}

impl HttpHeaders {
    pub(crate) fn new(kind: HeaderKind) -> Self {
        HttpHeaders { map: HeaderMap::new(), kind }
    }

    pub(crate) fn from_map(map: HeaderMap, kind: HeaderKind) -> Self {
        HttpHeaders { map, kind }
    }

    fn name(&self, name: &str) -> Result<(HeaderName, Option<&'static KnownHeader>)> {
        let header_name = HeaderName::from_bytes(name.as_bytes())
            .map_err(|_| Exception::format(format!("The header name '{name}' format is invalid.")))?;
        let known = known::lookup(header_name.as_str());
        if let Some(k) = known {
            let allowed = match self.kind {
                HeaderKind::Request => {
                    !k.category.contains(Category::CONTENT) || k.category.contains(Category::REQUEST)
                }
                HeaderKind::Response => {
                    !k.category.contains(Category::CONTENT) || k.category.contains(Category::RESPONSE)
                }
                HeaderKind::Content => k.category.contains(Category::CONTENT),
            };
            if !allowed {
                return Err(Exception::invalid_operation(format!(
                    "Misused header name, '{name}'. Make sure request headers are used with HttpRequestMessage, response headers with HttpResponseMessage, and content headers with HttpContent objects."
                )));
            }
        }
        Ok((header_name, known))
    }

    /// Whether `known` is validated in this collection: request headers
    /// treat response-only headers as custom ones, and vice versa.
    fn validates(&self, known: &KnownHeader) -> bool {
        match self.kind {
            HeaderKind::Request => known.category.intersects(Category::REQUEST | Category::GENERAL),
            HeaderKind::Response => known.category.intersects(Category::RESPONSE | Category::GENERAL),
            HeaderKind::Content => true,
        }
    }

    fn value(value: &str) -> Result<HeaderValue> {
        if rules::contains_new_line_or_nul(value) {
            return Err(Exception::format(format!(
                "New-line or NUL characters are not allowed in header values. The header value '{value}' is invalid."
            )));
        }
        HeaderValue::from_bytes(value.trim_matches(|c| c == ' ' || c == '\t').as_bytes())
            .map_err(|_| invalid_format(value))
    }

    /// `Add(name, value)`: appends a value. Fails with `FormatException` for
    /// an invalid name or a value a known header can't parse, and with
    /// `InvalidOperationException` for a header of another collection.
    pub fn add(&mut self, name: &str, value: &str) -> Result<()> {
        let (header_name, known) = self.name(name)?;
        if let Some(k) = known.filter(|k| self.validates(k)) {
            if !(k.validate)(value) {
                return Err(invalid_format(value));
            }
            if k.single && self.map.contains_key(&header_name) {
                return Err(Exception::format(format!(
                    "Cannot add value because header '{}' does not support multiple values.",
                    k.name
                )));
            }
        }
        let value = Self::value(value)?;
        self.map.append(header_name, value);
        Ok(())
    }

    /// `Add(name, values)`: appends each value, stopping at the first
    /// invalid one.
    pub fn add_values<I, S>(&mut self, name: &str, values: I) -> Result<()>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        for v in values {
            self.add(name, v.as_ref())?;
        }
        Ok(())
    }

    /// `TryAddWithoutValidation(name, value)`: appends a value without
    /// parsing it. Returns `false` (adding nothing) for an invalid name, a
    /// header of another collection, or a value with new lines.
    pub fn try_add_without_validation(&mut self, name: &str, value: &str) -> bool {
        let Ok((header_name, _)) = self.name(name) else {
            return false;
        };
        match Self::value(value) {
            Ok(v) => {
                self.map.append(header_name, v);
                true
            }
            Err(_) => false,
        }
    }

    /// `TryAddWithoutValidation(name, values)`
    pub fn try_add_values_without_validation<I, S>(&mut self, name: &str, values: I) -> bool
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        values.into_iter().all(|v| self.try_add_without_validation(name, v.as_ref()))
    }

    /// `Remove(name)`: removes every value; `false` if there were none.
    pub fn remove(&mut self, name: &str) -> bool {
        match HeaderName::from_bytes(name.as_bytes()) {
            Ok(n) => self.map.remove(&n).is_some(),
            Err(_) => false,
        }
    }

    /// `Clear()`
    pub fn clear(&mut self) {
        self.map.clear();
    }

    /// `Contains(name)`
    pub fn contains(&self, name: &str) -> bool {
        HeaderName::from_bytes(name.as_bytes()).is_ok_and(|n| self.map.contains_key(&n))
    }

    /// `GetValues(name)`. List headers (`Accept`, `Vary`, ...) are split into
    /// their elements, as .NET does. Fails with `InvalidOperationException`
    /// if the header is missing.
    pub fn get_values(&self, name: &str) -> Result<Vec<String>> {
        self.try_get_values(name).ok_or_else(|| Exception::invalid_operation("The given header was not found."))
    }

    /// `TryGetValues(name, out values)`
    pub fn try_get_values(&self, name: &str) -> Option<Vec<String>> {
        let header_name = HeaderName::from_bytes(name.as_bytes()).ok()?;
        let mut lines = self.map.get_all(&header_name).iter().peekable();
        lines.peek()?;
        let known = known::lookup(header_name.as_str());
        let mut out = Vec::new();
        for line in lines {
            let line = decode(line);
            match known.and_then(|k| k.split) {
                Some(split) => out.extend(split(&line).into_iter().map(str::to_owned)),
                None => out.push(line),
            }
        }
        Some(out)
    }

    /// The first value of `name`, as sent.
    pub(crate) fn first(&self, name: &HeaderName) -> Option<String> {
        self.map.get(name).map(decode)
    }

    /// Every line of `name`, as sent.
    pub(crate) fn lines(&self, name: &HeaderName) -> Vec<String> {
        self.map.get_all(name).iter().map(decode).collect()
    }

    /// The number of distinct header names.
    pub fn len(&self) -> usize {
        self.map.keys_len()
    }

    /// Whether there are no headers.
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// Enumerates `(name, values)` pairs, the way `foreach` over .NET's
    /// `HttpHeaders` does. Known headers use their usual casing.
    pub fn iter(&self) -> impl Iterator<Item = (&str, Vec<String>)> + '_ {
        self.names().map(move |name| (name, self.try_get_values(name).unwrap_or_default()))
    }

    /// The distinct names, known headers in their usual casing.
    pub(crate) fn names(&self) -> impl Iterator<Item = &str> + '_ {
        self.map.keys().map(|name| known::lookup(name.as_str()).map_or(name.as_str(), |k| k.name))
    }

    /// The underlying [`HeaderMap`], for interop with the `http` crate.
    pub fn as_header_map(&self) -> &HeaderMap {
        &self.map
    }

    /// Consumes the collection, returning the underlying [`HeaderMap`].
    pub fn into_header_map(self) -> HeaderMap {
        self.map
    }

    /// Adds every header of `other` that isn't already present, the way
    /// `HttpClient` merges its `DefaultRequestHeaders` into a request.
    pub(crate) fn add_missing_from(&mut self, other: &HttpHeaders) {
        for name in other.map.keys() {
            if !self.map.contains_key(name) {
                for v in other.map.get_all(name) {
                    self.map.append(name.clone(), v.clone());
                }
            }
        }
    }

    // Typed access helpers -------------------------------------------------

    fn get_parsed<T: HeaderValueElement>(&self, name: &HeaderName) -> Option<T> {
        self.map.get_all(name).iter().find_map(|line| {
            let line = decode(line);
            T::split_line(&line).first().and_then(|e| T::parse_element(e))
        })
    }

    fn set_value<T: fmt::Display>(&mut self, name: HeaderName, value: Option<T>) {
        match value {
            Some(v) => {
                let text = v.to_string();
                match HeaderValue::from_bytes(text.as_bytes()) {
                    Ok(hv) => {
                        self.map.insert(name, hv);
                    }
                    // The typed values refuse control characters, so this can't
                    // happen; never store half a value if it somehow does.
                    Err(_) => {
                        self.map.remove(&name);
                    }
                }
            }
            None => {
                self.map.remove(&name);
            }
        }
    }

    fn get_date(&self, name: &HeaderName) -> Option<DateTimeOffset> {
        rules::parse_date(&self.first(name)?)
    }

    fn set_date(&mut self, name: HeaderName, value: Option<DateTimeOffset>) {
        self.set_value(name, value.map(|d| rules::format_date(&d)));
    }

    fn get_uri(&self, name: &HeaderName) -> Option<Uri> {
        Uri::with_kind(self.first(name)?.trim(), UriKind::RelativeOrAbsolute).ok()
    }

    fn set_uri(&mut self, name: HeaderName, value: Option<&Uri>) {
        self.set_value(name, value.map(|u| u.original_string().to_owned()));
    }

    fn get_bool_token(&self, name: &HeaderName, token: &str) -> Option<bool> {
        let lines = self.lines(name);
        if lines.is_empty() {
            return None;
        }
        Some(lines.iter().any(|l| rules::split_list(l).iter().any(|e| e.eq_ignore_ascii_case(token))))
    }

    fn set_bool_token(&mut self, name: HeaderName, token: &str, value: Option<bool>) {
        let mut collection: HttpHeaderValueCollection<'_, String> = HttpHeaderValueCollection::new(self, name);
        collection.remove_token(token);
        if value == Some(true) {
            collection.push_raw(token);
        }
    }

    fn collection<T: HeaderValueElement>(&mut self, name: HeaderName) -> HttpHeaderValueCollection<'_, T> {
        HttpHeaderValueCollection::new(self, name)
    }
}

/// Decodes a header value: UTF-8 when it is valid UTF-8, else Latin-1 (what
/// .NET uses for response headers by default).
pub(crate) fn decode(value: &HeaderValue) -> String {
    match std::str::from_utf8(value.as_bytes()) {
        Ok(s) => s.to_owned(),
        Err(_) => value.as_bytes().iter().map(|&b| char::from(b)).collect(),
    }
}

impl fmt::Display for HttpHeaders {
    /// `ToString()`: one `Name: value` line per header, values joined the
    /// way they are sent.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for name in self.map.keys() {
            let known = known::lookup(name.as_str());
            let display = known.map_or(name.as_str(), |k| k.name);
            let sep = known.map_or(", ", |k| k.separator);
            let values: Vec<String> = self.map.get_all(name).iter().map(decode).collect();
            writeln!(f, "{display}: {}\r", values.join(sep))?;
        }
        Ok(())
    }
}

impl fmt::Debug for HttpHeaders {
    /// Like enumerating the headers, but without the values of credentials,
    /// cookies and, in a request, custom headers (often API keys), so that
    /// a logged message doesn't leak them. `Display` shows everything.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        const SECRET: [&str; 4] = ["Authorization", "Proxy-Authorization", "Cookie", "Set-Cookie"];
        let hidden = |name: &str| {
            let custom = self.kind == HeaderKind::Request && known::lookup(&name.to_ascii_lowercase()).is_none();
            custom || SECRET.contains(&name)
        };
        let entries = self.iter().map(|(name, values)| {
            let values = if hidden(name) { vec!["***".to_owned()] } else { values };
            (name, values)
        });
        f.debug_map().entries(entries).finish()
    }
}

/// Marks the typed header values whose `add` can't fail (anything but
/// plain tokens, whose `add` validates).
pub trait TypedHeaderValue: HeaderValueElement + private::Sealed {}

mod private {
    pub trait Sealed {}
}

macro_rules! typed {
    ($($t:ty),*) => {$(
        impl private::Sealed for $t {}
        impl TypedHeaderValue for $t {}
    )*};
}
typed!(
    AuthenticationHeaderValue,
    EntityTagHeaderValue,
    MediaTypeWithQualityHeaderValue,
    MediaTypeHeaderValue,
    NameValueHeaderValue,
    ProductHeaderValue,
    ProductInfoHeaderValue,
    StringWithQualityHeaderValue
);

/// `HttpHeaderValueCollection<T>`: a live, typed view of one list header,
/// such as `Accept` or `User-Agent`.
///
/// ```
/// use rustnet_net_http::HttpRequestMessage;
/// use rustnet_net_http::headers::MediaTypeWithQualityHeaderValue;
///
/// let mut request = HttpRequestMessage::new();
/// request.headers.accept().add(MediaTypeWithQualityHeaderValue::new("application/json")?);
/// request.headers.accept().parse_add("text/plain; q=0.5")?;
/// assert_eq!(request.headers.accept().count(), 2);
/// assert_eq!(request.headers.get_values("Accept")?, ["application/json", "text/plain; q=0.5"]);
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
pub struct HttpHeaderValueCollection<'a, T> {
    headers: &'a mut HttpHeaders,
    name: HeaderName,
    _marker: PhantomData<fn() -> T>,
}

impl<'a, T: HeaderValueElement> HttpHeaderValueCollection<'a, T> {
    fn new(headers: &'a mut HttpHeaders, name: HeaderName) -> Self {
        HttpHeaderValueCollection { headers, name, _marker: PhantomData }
    }

    fn elements(&self) -> Vec<String> {
        self.headers
            .lines(&self.name)
            .iter()
            .flat_map(|l| T::split_line(l).into_iter().map(str::to_owned).collect::<Vec<_>>())
            .collect()
    }

    /// The values that parse; invalid ones (added without validation) are
    /// skipped, as in .NET.
    pub fn to_vec(&self) -> Vec<T> {
        self.elements().iter().filter_map(|e| T::parse_element(e)).collect()
    }

    /// Enumerates the values.
    pub fn iter(&self) -> std::vec::IntoIter<T> {
        self.to_vec().into_iter()
    }

    /// `Count`
    pub fn count(&self) -> usize {
        self.to_vec().len()
    }

    /// Whether the collection is empty.
    pub fn is_empty(&self) -> bool {
        self.count() == 0
    }

    /// `Contains(item)`
    pub fn contains(&self, item: &T) -> bool {
        self.to_vec().iter().any(|v| v == item)
    }

    /// `Clear()`
    pub fn clear(&mut self) {
        self.headers.map.remove(&self.name);
    }

    /// `Remove(item)`: removes the first equal value.
    pub fn remove(&mut self, item: &T) -> bool {
        let elements = self.elements();
        let Some(index) = elements.iter().position(|e| T::parse_element(e).as_ref() == Some(item)) else {
            return false;
        };
        self.rewrite(elements.into_iter().enumerate().filter(|(i, _)| *i != index).map(|(_, e)| e));
        true
    }

    /// `ParseAdd(input)`: parses and appends one or more values. Fails with
    /// `FormatException` if any element is invalid.
    pub fn parse_add(&mut self, input: &str) -> Result<()> {
        if self.try_parse_add(input) { Ok(()) } else { Err(invalid_format(input)) }
    }

    /// `TryParseAdd(input)`
    pub fn try_parse_add(&mut self, input: &str) -> bool {
        let elements = T::split_line(input);
        if elements.is_empty() || !elements.iter().all(|e| T::parse_element(e).is_some()) {
            return false;
        }
        if rules::contains_new_line_or_nul(input) {
            return false;
        }
        self.push_raw(input.trim());
        true
    }

    fn push_raw(&mut self, text: &str) {
        if let Ok(v) = HeaderValue::from_bytes(text.as_bytes()) {
            self.headers.map.append(self.name.clone(), v);
        }
    }

    fn rewrite(&mut self, elements: impl Iterator<Item = String>) {
        let sep = known::lookup(self.name.as_str()).map_or(", ", |k| k.separator);
        let joined = elements.collect::<Vec<_>>().join(sep);
        self.headers.map.remove(&self.name);
        if !joined.is_empty() {
            self.push_raw(&joined);
        }
    }
}

impl<T: TypedHeaderValue> HttpHeaderValueCollection<'_, T> {
    /// `Add(item)`
    pub fn add(&mut self, item: T) {
        let text = item.to_string();
        self.push_raw(&text);
    }
}

impl HttpHeaderValueCollection<'_, String> {
    /// `Add(item)`: fails with `FormatException` unless `item` is a token.
    pub fn add(&mut self, item: &str) -> Result<()> {
        if !rules::is_token(item) {
            return Err(invalid_format(item));
        }
        self.push_raw(item);
        Ok(())
    }

    fn remove_token(&mut self, token: &str) {
        let elements = self.elements();
        if elements.iter().any(|e| e.eq_ignore_ascii_case(token)) {
            self.rewrite(elements.into_iter().filter(|e| !e.eq_ignore_ascii_case(token)));
        }
    }
}

impl<T: HeaderValueElement> IntoIterator for &HttpHeaderValueCollection<'_, T> {
    type Item = T;
    type IntoIter = std::vec::IntoIter<T>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<T: HeaderValueElement> fmt::Display for HttpHeaderValueCollection<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let sep = known::lookup(self.name.as_str()).map_or(", ", |k| k.separator);
        f.write_str(&self.elements().join(sep))
    }
}

impl<T: HeaderValueElement + fmt::Debug> fmt::Debug for HttpHeaderValueCollection<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.to_vec()).finish()
    }
}

// ---------------------------------------------------------------------------
// The three concrete collections.

macro_rules! header_collection {
    ($(#[$meta:meta])* $name:ident, $kind:expr) => {
        $(#[$meta])*
        #[derive(Clone)]
        pub struct $name(HttpHeaders);

        impl $name {
            /// An empty collection.
            pub fn new() -> Self {
                $name(HttpHeaders::new($kind))
            }

            #[allow(dead_code)]
            pub(crate) fn from_map(map: HeaderMap) -> Self {
                $name(HttpHeaders::from_map(map, $kind))
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self::new()
            }
        }

        impl Deref for $name {
            type Target = HttpHeaders;
            fn deref(&self) -> &HttpHeaders {
                &self.0
            }
        }

        impl DerefMut for $name {
            fn deref_mut(&mut self) -> &mut HttpHeaders {
                &mut self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                fmt::Display::fmt(&self.0, f)
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                fmt::Debug::fmt(&self.0, f)
            }
        }
    };
}

header_collection!(
    /// `HttpRequestHeaders`: the headers of an
    /// [`HttpRequestMessage`](crate::HttpRequestMessage) (and of
    /// `HttpClient::default_request_headers`), with typed accessors for the
    /// request headers.
    HttpRequestHeaders,
    HeaderKind::Request
);
header_collection!(
    /// `HttpResponseHeaders`: the headers of an
    /// [`HttpResponseMessage`](crate::HttpResponseMessage), with typed
    /// accessors for the response headers.
    HttpResponseHeaders,
    HeaderKind::Response
);
header_collection!(
    /// `HttpContentHeaders`: the headers that describe a body
    /// (`Content-Type`, `Content-Length`, ...), on
    /// [`HttpContent`](crate::HttpContent).
    HttpContentHeaders,
    HeaderKind::Content
);

use http::header as h;

macro_rules! single {
    ($(#[$meta:meta])* $get:ident, $set:ident, $header:expr, $t:ty) => {
        $(#[$meta])*
        pub fn $get(&self) -> Option<$t> {
            self.0.get_parsed(&$header)
        }

        #[doc = concat!("Sets (or with `None` removes) the value read by [`", stringify!($get), "`](Self::", stringify!($get), ").")]
        pub fn $set(&mut self, value: Option<$t>) {
            self.0.set_value($header, value);
        }
    };
}

macro_rules! date {
    ($(#[$meta:meta])* $get:ident, $set:ident, $header:expr) => {
        $(#[$meta])*
        pub fn $get(&self) -> Option<DateTimeOffset> {
            self.0.get_date(&$header)
        }

        #[doc = concat!("Sets (or with `None` removes) the value read by [`", stringify!($get), "`](Self::", stringify!($get), ").")]
        pub fn $set(&mut self, value: Option<DateTimeOffset>) {
            self.0.set_date($header, value);
        }
    };
}

macro_rules! list {
    ($(#[$meta:meta])* $get:ident, $header:expr, $t:ty) => {
        $(#[$meta])*
        pub fn $get(&mut self) -> HttpHeaderValueCollection<'_, $t> {
            self.0.collection($header)
        }
    };
}

macro_rules! bool_token {
    ($(#[$meta:meta])* $get:ident, $set:ident, $header:expr, $token:literal) => {
        $(#[$meta])*
        pub fn $get(&self) -> Option<bool> {
            self.0.get_bool_token(&$header, $token)
        }

        #[doc = concat!("Sets the value read by [`", stringify!($get), "`](Self::", stringify!($get), "): `Some(true)` adds `", $token, "`, anything else removes it.")]
        pub fn $set(&mut self, value: Option<bool>) {
            self.0.set_bool_token($header, $token, value);
        }
    };
}

/// Accessors every request and response share (`HttpHeaders` "general" headers).
macro_rules! general_headers {
    () => {
        /// `CacheControl`: the directives of every `Cache-Control` line
        /// together. A line that doesn't parse is left out.
        pub fn cache_control(&self) -> Option<CacheControlHeaderValue> {
            CacheControlHeaderValue::parse_lines(self.0.lines(&h::CACHE_CONTROL).iter().map(String::as_str))
        }

        /// Sets (or with `None` removes) the value read by
        /// [`cache_control`](Self::cache_control).
        pub fn set_cache_control(&mut self, value: Option<CacheControlHeaderValue>) {
            self.0.set_value(h::CACHE_CONTROL, value);
        }
        list!(
            /// `Connection`
            connection,
            h::CONNECTION,
            String
        );
        bool_token!(
            /// `ConnectionClose`: whether `Connection` contains `close`.
            connection_close,
            set_connection_close,
            h::CONNECTION,
            "close"
        );
        date!(
            /// `Date`
            date,
            set_date,
            h::DATE
        );
        list!(
            /// `Pragma`
            pragma,
            h::PRAGMA,
            NameValueHeaderValue
        );
        list!(
            /// `Trailer`
            trailer,
            h::TRAILER,
            String
        );
        bool_token!(
            /// `TransferEncodingChunked`: whether `Transfer-Encoding` contains `chunked`.
            transfer_encoding_chunked,
            set_transfer_encoding_chunked,
            h::TRANSFER_ENCODING,
            "chunked"
        );
    };
}

impl HttpRequestHeaders {
    general_headers!();
    list!(
        /// `Accept`
        accept,
        h::ACCEPT,
        MediaTypeWithQualityHeaderValue
    );
    list!(
        /// `AcceptCharset`
        accept_charset,
        h::ACCEPT_CHARSET,
        StringWithQualityHeaderValue
    );
    list!(
        /// `AcceptEncoding`
        accept_encoding,
        h::ACCEPT_ENCODING,
        StringWithQualityHeaderValue
    );
    list!(
        /// `AcceptLanguage`
        accept_language,
        h::ACCEPT_LANGUAGE,
        StringWithQualityHeaderValue
    );
    single!(
        /// `Authorization`
        authorization,
        set_authorization,
        h::AUTHORIZATION,
        AuthenticationHeaderValue
    );
    single!(
        /// `ProxyAuthorization`
        proxy_authorization,
        set_proxy_authorization,
        h::PROXY_AUTHORIZATION,
        AuthenticationHeaderValue
    );
    bool_token!(
        /// `ExpectContinue`: whether `Expect` contains `100-continue`.
        expect_continue,
        set_expect_continue,
        h::EXPECT,
        "100-continue"
    );
    list!(
        /// `IfMatch`
        if_match,
        h::IF_MATCH,
        EntityTagHeaderValue
    );
    list!(
        /// `IfNoneMatch`
        if_none_match,
        h::IF_NONE_MATCH,
        EntityTagHeaderValue
    );
    date!(
        /// `IfModifiedSince`
        if_modified_since,
        set_if_modified_since,
        h::IF_MODIFIED_SINCE
    );
    date!(
        /// `IfUnmodifiedSince`
        if_unmodified_since,
        set_if_unmodified_since,
        h::IF_UNMODIFIED_SINCE
    );
    single!(
        /// `Range`
        range,
        set_range,
        h::RANGE,
        RangeHeaderValue
    );
    list!(
        /// `UserAgent`
        user_agent,
        h::USER_AGENT,
        ProductInfoHeaderValue
    );

    /// `From`: the user's e-mail address.
    pub fn from(&self) -> Option<String> {
        self.0.first(&h::FROM)
    }

    /// `From = value`
    pub fn set_from(&mut self, value: Option<&str>) -> Result<()> {
        let value = value.filter(|v| !v.is_empty());
        if let Some(v) = value.filter(|v| v.bytes().any(|b| b.is_ascii_control() && b != b'\t') || !v.contains('@')) {
            return Err(invalid_format(v));
        }
        self.0.set_value(h::FROM, value);
        Ok(())
    }

    /// `Host`: overrides the host (and port) sent for the request.
    pub fn host(&self) -> Option<String> {
        self.0.first(&h::HOST)
    }

    /// `Host = value`. Fails with `FormatException` unless the value is a
    /// host name with an optional port.
    pub fn set_host(&mut self, value: Option<&str>) -> Result<()> {
        let value = value.filter(|v| !v.is_empty());
        if let Some(v) = value.filter(|v| !known::is_host(v)) {
            return Err(invalid_format(v));
        }
        self.0.set_value(h::HOST, value);
        Ok(())
    }

    /// `MaxForwards`
    pub fn max_forwards(&self) -> Option<i32> {
        rules::parse_int64(self.0.first(&h::MAX_FORWARDS)?.trim()).and_then(|n| i32::try_from(n).ok())
    }

    /// `MaxForwards = value`
    pub fn set_max_forwards(&mut self, value: Option<i32>) {
        self.0.set_value(h::MAX_FORWARDS, value.map(|v| v.max(0)));
    }

    /// `Referrer` (the `Referer` header).
    pub fn referrer(&self) -> Option<Uri> {
        self.0.get_uri(&h::REFERER)
    }

    /// `Referrer = value`
    pub fn set_referrer(&mut self, value: Option<&Uri>) {
        self.0.set_uri(h::REFERER, value);
    }
}

impl HttpResponseHeaders {
    general_headers!();
    list!(
        /// `AcceptRanges`
        accept_ranges,
        h::ACCEPT_RANGES,
        String
    );
    single!(
        /// `ETag`
        e_tag,
        set_e_tag,
        h::ETAG,
        EntityTagHeaderValue
    );
    list!(
        /// `ProxyAuthenticate`
        proxy_authenticate,
        h::PROXY_AUTHENTICATE,
        AuthenticationHeaderValue
    );
    single!(
        /// `RetryAfter`
        retry_after,
        set_retry_after,
        h::RETRY_AFTER,
        RetryConditionHeaderValue
    );
    list!(
        /// `Server`
        server,
        h::SERVER,
        ProductInfoHeaderValue
    );
    list!(
        /// `Vary`
        vary,
        h::VARY,
        String
    );
    list!(
        /// `WwwAuthenticate`
        www_authenticate,
        h::WWW_AUTHENTICATE,
        AuthenticationHeaderValue
    );

    /// `Age`
    pub fn age(&self) -> Option<TimeSpan> {
        rules::parse_delta_seconds(self.0.first(&h::AGE)?.trim())
    }

    /// `Age = value`
    pub fn set_age(&mut self, value: Option<TimeSpan>) {
        self.0.set_value(h::AGE, value.map(rules::format_delta_seconds));
    }

    /// `Location`: absolute or relative to the request URI.
    pub fn location(&self) -> Option<Uri> {
        self.0.get_uri(&h::LOCATION)
    }

    /// `Location = value`
    pub fn set_location(&mut self, value: Option<&Uri>) {
        self.0.set_uri(h::LOCATION, value);
    }
}

impl HttpContentHeaders {
    list!(
        /// `Allow`
        allow,
        h::ALLOW,
        String
    );
    single!(
        /// `ContentDisposition`
        content_disposition,
        set_content_disposition,
        h::CONTENT_DISPOSITION,
        ContentDispositionHeaderValue
    );
    list!(
        /// `ContentEncoding`
        content_encoding,
        h::CONTENT_ENCODING,
        String
    );
    list!(
        /// `ContentLanguage`
        content_language,
        h::CONTENT_LANGUAGE,
        String
    );
    single!(
        /// `ContentRange`
        content_range,
        set_content_range,
        h::CONTENT_RANGE,
        ContentRangeHeaderValue
    );
    single!(
        /// `ContentType`
        content_type,
        set_content_type,
        h::CONTENT_TYPE,
        MediaTypeHeaderValue
    );
    date!(
        /// `Expires`
        expires,
        set_expires,
        h::EXPIRES
    );
    date!(
        /// `LastModified`
        last_modified,
        set_last_modified,
        h::LAST_MODIFIED
    );

    /// `ContentLength`
    pub fn content_length(&self) -> Option<i64> {
        rules::parse_int64(self.0.first(&h::CONTENT_LENGTH)?.trim())
    }

    /// `ContentLength = value`. Fails with `ArgumentOutOfRangeException` if
    /// negative.
    pub fn set_content_length(&mut self, value: Option<i64>) -> Result<()> {
        if value.is_some_and(|v| v < 0) {
            return Err(Exception::argument_out_of_range("value", "Non-negative number required."));
        }
        self.0.set_value(h::CONTENT_LENGTH, value);
        Ok(())
    }

    /// `ContentLocation`
    pub fn content_location(&self) -> Option<Uri> {
        self.0.get_uri(&h::CONTENT_LOCATION)
    }

    /// `ContentLocation = value`
    pub fn set_content_location(&mut self, value: Option<&Uri>) {
        self.0.set_uri(h::CONTENT_LOCATION, value);
    }

    /// `ContentMD5`: the base64-decoded digest.
    pub fn content_md5(&self) -> Option<Vec<u8>> {
        Convert::from_base64_string(self.0.first(&known::CONTENT_MD5)?.trim()).ok()
    }

    /// `ContentMD5 = value`
    pub fn set_content_md5(&mut self, value: Option<&[u8]>) {
        self.0.set_value(known::CONTENT_MD5, value.map(Convert::to_base64_string));
    }
}

#[cfg(test)]
mod tests;
