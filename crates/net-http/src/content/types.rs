//! The concrete content types: bytes, strings, forms and streams.

use std::fmt;
use std::pin::Pin;
use std::task::{Context, Poll, ready};

use bytes::Bytes;
use futures_core::Stream;
use http_body::{Body, Frame};
use http_body_util::BodyExt;
use rustnet_system::{Encoding, Exception, Result};
use rustnet_uri::Uri;
use tokio::io::{AsyncRead, ReadBuf};

use super::HttpContent;
use crate::headers::{HttpContentHeaders, MediaTypeHeaderValue};

macro_rules! content_common {
    ($t:ident) => {
        impl From<$t> for HttpContent {
            fn from(c: $t) -> HttpContent {
                c.into_content()
            }
        }

        impl fmt::Debug for $t {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_struct(stringify!($t)).field("headers", &self.headers).finish_non_exhaustive()
            }
        }
    };
}

/// `ByteArrayContent`: a body from bytes in memory. No `Content-Type` is
/// set; add one to [`headers`](Self::headers) if the server needs it.
///
/// ```
/// use rustnet_net_http::{ByteArrayContent, HttpContent};
///
/// let content: HttpContent = ByteArrayContent::new(vec![1, 2, 3]).into();
/// assert_eq!(content.headers.content_length(), Some(3));
/// ```
pub struct ByteArrayContent {
    /// `Headers`
    pub headers: HttpContentHeaders,
    bytes: Bytes,
}

impl ByteArrayContent {
    /// `new ByteArrayContent(content)`
    pub fn new(content: impl Into<Bytes>) -> Self {
        ByteArrayContent { headers: HttpContentHeaders::new(), bytes: content.into() }
    }

    /// `new ByteArrayContent(content, offset, count)`. Fails with
    /// `ArgumentOutOfRangeException` if the range is outside `content`.
    pub fn with_range(content: impl Into<Bytes>, offset: usize, count: usize) -> Result<Self> {
        let bytes: Bytes = content.into();
        if offset > bytes.len() {
            return Err(Exception::argument_out_of_range(
                "offset",
                "Specified argument was out of the range of valid values.",
            ));
        }
        if count > bytes.len() - offset {
            return Err(Exception::argument_out_of_range(
                "count",
                "Specified argument was out of the range of valid values.",
            ));
        }
        Ok(Self::new(bytes.slice(offset..offset + count)))
    }

    fn into_content(self) -> HttpContent {
        HttpContent::buffered(self.bytes, self.headers)
    }
}
content_common!(ByteArrayContent);

/// `ReadOnlyMemoryContent`: a body over shared, read-only memory. The same
/// as [`ByteArrayContent`] here, since [`Bytes`] is already shared.
pub struct ReadOnlyMemoryContent {
    /// `Headers`
    pub headers: HttpContentHeaders,
    bytes: Bytes,
}

impl ReadOnlyMemoryContent {
    /// `new ReadOnlyMemoryContent(content)`
    pub fn new(content: impl Into<Bytes>) -> Self {
        ReadOnlyMemoryContent { headers: HttpContentHeaders::new(), bytes: content.into() }
    }

    fn into_content(self) -> HttpContent {
        HttpContent::buffered(self.bytes, self.headers)
    }
}
content_common!(ReadOnlyMemoryContent);

/// `StringContent`: a text body, `text/plain; charset=utf-8` unless told
/// otherwise.
///
/// ```
/// use rustnet_net_http::{HttpContent, StringContent};
///
/// let json: HttpContent = StringContent::with_media_type(r#"{"id":1}"#, "application/json")?.into();
/// assert_eq!(json.headers.content_type().unwrap().to_string(), "application/json; charset=utf-8");
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
pub struct StringContent {
    /// `Headers`
    pub headers: HttpContentHeaders,
    bytes: Bytes,
}

impl StringContent {
    /// `new StringContent(content)`: UTF-8, `text/plain`.
    pub fn new(content: impl Into<String>) -> Self {
        let media_type = MediaTypeHeaderValue::with_char_set("text/plain", Some("utf-8")).expect("valid media type");
        Self::build(Bytes::from(content.into()), media_type)
    }

    /// `new StringContent(content, mediaType)`: UTF-8 with the given media
    /// type. Fails with `FormatException` for an invalid media type.
    pub fn with_media_type(content: impl Into<String>, media_type: &str) -> Result<Self> {
        let media_type = MediaTypeHeaderValue::with_char_set(media_type, Some("utf-8"))?;
        Ok(Self::build(Bytes::from(content.into()), media_type))
    }

    /// `new StringContent(content, encoding, mediaType)`: encoded with
    /// `encoding` (its `charset` is added to the media type; no byte order
    /// mark is written).
    pub fn with_encoding(content: &str, encoding: Encoding, media_type: &str) -> Result<Self> {
        let media_type = MediaTypeHeaderValue::with_char_set(media_type, Some(encoding.web_name()))?;
        Ok(Self::build(Bytes::from(encoding.get_bytes(content)), media_type))
    }

    /// `new StringContent(content, mediaType)` with a full
    /// [`MediaTypeHeaderValue`], used as given (a missing `charset` is not
    /// added); the text is sent as UTF-8.
    pub fn with_media_type_header(content: impl Into<String>, media_type: MediaTypeHeaderValue) -> Self {
        Self::build(Bytes::from(content.into()), media_type)
    }

    fn build(bytes: Bytes, media_type: MediaTypeHeaderValue) -> Self {
        let mut headers = HttpContentHeaders::new();
        headers.set_content_type(Some(media_type));
        StringContent { headers, bytes }
    }

    fn into_content(self) -> HttpContent {
        HttpContent::buffered(self.bytes, self.headers)
    }
}
content_common!(StringContent);

/// `FormUrlEncodedContent`: `application/x-www-form-urlencoded` name/value
/// pairs, encoded like .NET (`Uri.EscapeDataString`, spaces as `+`).
///
/// ```
/// use rustnet_net_http::{FormUrlEncodedContent, HttpContent};
///
/// # tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(async {
/// let mut form: HttpContent = FormUrlEncodedContent::new([("q", "rust net"), ("lang", "en&fr")]).into();
/// assert_eq!(form.read_as_string_async().await?, "q=rust+net&lang=en%26fr");
/// # Ok::<(), rustnet_system::Exception>(())
/// # }).unwrap();
/// ```
pub struct FormUrlEncodedContent {
    /// `Headers`
    pub headers: HttpContentHeaders,
    bytes: Bytes,
}

impl FormUrlEncodedContent {
    /// `new FormUrlEncodedContent(nameValueCollection)`
    pub fn new<I, K, V>(name_value_collection: I) -> Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: AsRef<str>,
        V: AsRef<str>,
    {
        let mut body = String::new();
        for (name, value) in name_value_collection {
            if !body.is_empty() {
                body.push('&');
            }
            encode(&mut body, name.as_ref());
            body.push('=');
            encode(&mut body, value.as_ref());
        }
        let mut headers = HttpContentHeaders::new();
        headers.set_content_type(Some(
            MediaTypeHeaderValue::new("application/x-www-form-urlencoded").expect("valid media type"),
        ));
        FormUrlEncodedContent { headers, bytes: Bytes::from(body) }
    }

    fn into_content(self) -> HttpContent {
        HttpContent::buffered(self.bytes, self.headers)
    }
}
content_common!(FormUrlEncodedContent);

fn encode(out: &mut String, data: &str) {
    if data.is_empty() {
        return;
    }
    out.push_str(&Uri::escape_data_string(data).replace("%20", "+"));
}

/// `StreamContent`: a body read from an async reader (a file, a pipe, ...)
/// or a [`Stream`] of chunks, sent as it is read.
///
/// The stream is read once, so a request with stream content can't be
/// re-sent automatically after a `307`/`308` redirect; set
/// `Content-Length` in [`headers`](Self::headers) if you know it, so the
/// request isn't sent chunked.
pub struct StreamContent {
    /// `Headers`
    pub headers: HttpContentHeaders,
    body: super::BoxBody,
}

const DEFAULT_BUFFER_SIZE: usize = 16 * 1024;

impl StreamContent {
    /// `new StreamContent(content)`
    pub fn new<R: AsyncRead + Send + 'static>(content: R) -> Self {
        Self::with_buffer_size(content, DEFAULT_BUFFER_SIZE)
    }

    /// `new StreamContent(content, bufferSize)`: reads `buffer_size` bytes
    /// at a time (at least 1).
    pub fn with_buffer_size<R: AsyncRead + Send + 'static>(content: R, buffer_size: usize) -> Self {
        let body = ReaderBody { reader: Box::pin(content), buf: vec![0; buffer_size.max(1)], done: false };
        StreamContent { headers: HttpContentHeaders::new(), body: body.boxed_unsync() }
    }

    /// A body from a [`Stream`] of [`Bytes`] chunks, sent without copying.
    pub fn from_stream<S>(stream: S) -> Self
    where
        S: Stream<Item = Result<Bytes>> + Send + 'static,
    {
        StreamContent { headers: HttpContentHeaders::new(), body: StreamBody(Box::pin(stream)).boxed_unsync() }
    }

    fn into_content(self) -> HttpContent {
        HttpContent::streaming(self.body, self.headers)
    }
}
content_common!(StreamContent);

struct ReaderBody {
    reader: Pin<Box<dyn AsyncRead + Send>>,
    buf: Vec<u8>,
    done: bool,
}

impl Body for ReaderBody {
    type Data = Bytes;
    type Error = Exception;

    fn poll_frame(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<Frame<Bytes>>>> {
        let this = self.get_mut();
        if this.done {
            return Poll::Ready(None);
        }
        let mut read_buf = ReadBuf::new(&mut this.buf);
        match ready!(this.reader.as_mut().poll_read(cx, &mut read_buf)) {
            Err(e) => {
                this.done = true;
                Poll::Ready(Some(Err(Exception::from(e))))
            }
            Ok(()) if read_buf.filled().is_empty() => {
                this.done = true;
                Poll::Ready(None)
            }
            Ok(()) => Poll::Ready(Some(Ok(Frame::data(Bytes::copy_from_slice(read_buf.filled()))))),
        }
    }

    fn is_end_stream(&self) -> bool {
        self.done
    }
}

struct StreamBody(Pin<Box<dyn Stream<Item = Result<Bytes>> + Send>>);

impl Body for StreamBody {
    type Data = Bytes;
    type Error = Exception;

    fn poll_frame(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<Frame<Bytes>>>> {
        self.get_mut().0.as_mut().poll_next(cx).map(|item| item.map(|r| r.map(Frame::data)))
    }
}
