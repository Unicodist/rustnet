//! `HttpContent` and its concrete types.

mod multipart;
mod stream;
mod types;

use std::fmt;
use std::sync::{Arc, OnceLock};

use bytes::{Bytes, BytesMut};
use http_body::Body;
use http_body_util::BodyExt;
use http_body_util::combinators::UnsyncBoxBody;
use rustnet_system::{Encoding, Exception, ExceptionKind, Result};
use rustnet_threading::CancellationToken;
use sync_wrapper::SyncWrapper;
use tokio::io::{AsyncWrite, AsyncWriteExt};
use tokio::sync::OwnedSemaphorePermit;

use crate::error::{HttpRequestError, http_request_exception};
use crate::headers::HttpContentHeaders;
use crate::util::cancellable;

pub use multipart::{MultipartContent, MultipartFormDataContent};
pub use stream::HttpContentStream;
pub use types::{ByteArrayContent, FormUrlEncodedContent, ReadOnlyMemoryContent, StreamContent, StringContent};

/// A boxed body: what streaming content and response bodies are.
pub(crate) type BoxBody = UnsyncBoxBody<Bytes, Exception>;

pub(crate) enum Payload {
    /// In memory; can be read any number of times and re-sent.
    Buffered(Bytes),
    /// A stream, read once.
    Streaming(SyncWrapper<BoxBody>),
    /// A stream that was already handed out by `read_as_stream_async`.
    Consumed,
}

/// `HttpContent`: a message body plus the headers that describe it
/// (`Content-Type`, `Content-Length`, ...).
///
/// Build one from a concrete type ([`StringContent`],
/// [`ByteArrayContent`], [`FormUrlEncodedContent`], [`StreamContent`],
/// [`MultipartFormDataContent`], ...), which all convert with `into()`. A
/// response's content streams from the connection; the `read_as_*`
/// methods read it, and buffer it so it can be read again, as .NET does.
///
/// ```
/// use rustnet_net_http::{HttpContent, StringContent};
///
/// # tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(async {
/// let mut content: HttpContent = StringContent::new("hello").into();
/// assert_eq!(content.headers.content_type().unwrap().to_string(), "text/plain; charset=utf-8");
/// assert_eq!(content.headers.content_length(), Some(5));
/// assert_eq!(content.read_as_string_async().await?, "hello");
/// assert_eq!(content.read_as_byte_array_async().await?, b"hello");
/// # Ok::<(), rustnet_system::Exception>(())
/// # }).unwrap();
/// ```
pub struct HttpContent {
    /// `Headers`
    pub headers: HttpContentHeaders,
    payload: Payload,
    /// Whether `Content-Length` was filled in from the body rather than set
    /// by the user (.NET computes it lazily, so multipart parts omit it).
    computed_length: bool,
}

impl HttpContent {
    /// Empty content with no headers: what a response without a body has
    /// (.NET's internal `EmptyContent`).
    pub fn empty() -> Self {
        HttpContent {
            headers: HttpContentHeaders::new(),
            payload: Payload::Buffered(Bytes::new()),
            computed_length: false,
        }
    }

    /// Content over bytes already in memory, with `Content-Length` set.
    pub(crate) fn buffered(bytes: Bytes, mut headers: HttpContentHeaders) -> Self {
        let computed_length = !headers.contains("Content-Length");
        if computed_length {
            let _ = headers.set_content_length(Some(bytes.len() as i64));
        }
        HttpContent { headers, payload: Payload::Buffered(bytes), computed_length }
    }

    /// Content that streams from any [`http_body::Body`], read once. A
    /// `Content-Length` header, if the body has an exact size hint, is set.
    pub fn from_body<B>(body: B) -> Self
    where
        B: Body<Data = Bytes> + Send + 'static,
        B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
    {
        let mut headers = HttpContentHeaders::new();
        let length = body.size_hint().exact();
        if let Some(len) = length {
            let _ = headers.set_content_length(Some(len as i64));
        }
        let body = body.map_err(|e| copy_error(e.into())).boxed_unsync();
        let mut content = Self::streaming(body, headers);
        content.computed_length = length.is_some();
        content
    }

    pub(crate) fn streaming(body: BoxBody, headers: HttpContentHeaders) -> Self {
        HttpContent { headers, payload: Payload::Streaming(SyncWrapper::new(body)), computed_length: false }
    }

    /// The headers a multipart part writes: without a `Content-Length` that
    /// was only filled in from the body.
    pub(crate) fn part_headers(&self) -> String {
        if self.computed_length {
            let mut headers = self.headers.clone();
            headers.remove("Content-Length");
            headers.to_string()
        } else {
            self.headers.to_string()
        }
    }

    /// Whether the whole body is in memory (it was built from bytes or a
    /// string, or has been read), so it can be read again and re-sent.
    pub fn is_buffered(&self) -> bool {
        matches!(self.payload, Payload::Buffered(_))
    }

    /// The body length, if known without reading it: the `Content-Length`
    /// header or the size of buffered content (.NET's `TryComputeLength`).
    pub fn try_compute_length(&self) -> Option<u64> {
        match &self.payload {
            Payload::Buffered(b) => Some(b.len() as u64),
            Payload::Streaming(_) => self.headers.content_length().map(|l| l as u64),
            Payload::Consumed => None,
        }
    }

    /// Takes the body out for sending, leaving the content consumed.
    pub(crate) fn take_payload(&mut self) -> Payload {
        match &self.payload {
            Payload::Buffered(b) => Payload::Buffered(b.clone()),
            _ => std::mem::replace(&mut self.payload, Payload::Consumed),
        }
    }

    /// `LoadIntoBufferAsync()`: reads a streaming body into memory, so it
    /// can be read more than once.
    pub async fn load_into_buffer_async(&mut self) -> Result<()> {
        self.load_into_buffer_with_max_async(usize::MAX).await
    }

    /// `LoadIntoBufferAsync(maxBufferSize)`: fails with
    /// `HttpRequestException` (`ConfigurationLimitExceeded`) if the body is
    /// larger than `max_buffer_size` bytes.
    pub async fn load_into_buffer_with_max_async(&mut self, max_buffer_size: usize) -> Result<()> {
        self.buffer(max_buffer_size).await.map(|_| ())
    }

    /// `LoadIntoBufferAsync(maxBufferSize, cancellationToken)`
    pub async fn load_into_buffer_with_token_async(
        &mut self,
        max_buffer_size: usize,
        cancellation_token: &CancellationToken,
    ) -> Result<()> {
        cancellable(self.buffer(max_buffer_size), cancellation_token).await.map(|_| ())
    }

    async fn buffer(&mut self, max: usize) -> Result<Bytes> {
        match &mut self.payload {
            Payload::Buffered(b) => {
                if b.len() > max {
                    return Err(too_large(max));
                }
                Ok(b.clone())
            }
            Payload::Consumed => Err(consumed()),
            Payload::Streaming(_) => {
                let hint = self.headers.content_length().and_then(|l| usize::try_from(l).ok());
                if hint.is_some_and(|l| l > max) {
                    return Err(too_large(max));
                }
                // Consumed while reading: a read that fails or is canceled
                // part way leaves nothing that could pass for the body.
                let Payload::Streaming(mut body) = std::mem::replace(&mut self.payload, Payload::Consumed) else {
                    unreachable!("matched above")
                };
                let bytes = read_all(body.get_mut(), hint.unwrap_or(0), max).await.map_err(wrap_stream_copy)?;
                self.payload = Payload::Buffered(bytes.clone());
                Ok(bytes)
            }
        }
    }

    /// `ReadAsStringAsync()`: decodes the body with the `charset` of
    /// `Content-Type`, else by its byte order mark, else as UTF-8.
    pub async fn read_as_string_async(&mut self) -> Result<String> {
        let bytes = self.buffer(usize::MAX).await?;
        decode_string(&bytes, self.headers.content_type().as_ref().and_then(|c| c.char_set()))
    }

    /// `ReadAsStringAsync(cancellationToken)`
    pub async fn read_as_string_with_token_async(&mut self, cancellation_token: &CancellationToken) -> Result<String> {
        cancellable(self.read_as_string_async(), cancellation_token).await
    }

    /// `ReadAsByteArrayAsync()`
    pub async fn read_as_byte_array_async(&mut self) -> Result<Vec<u8>> {
        Ok(self.buffer(usize::MAX).await?.to_vec())
    }

    /// `ReadAsByteArrayAsync(cancellationToken)`
    pub async fn read_as_byte_array_with_token_async(
        &mut self,
        cancellation_token: &CancellationToken,
    ) -> Result<Vec<u8>> {
        cancellable(self.read_as_byte_array_async(), cancellation_token).await
    }

    /// Reads the whole body as shared [`Bytes`], without the copy
    /// `read_as_byte_array_async` makes.
    pub async fn read_as_bytes_async(&mut self) -> Result<Bytes> {
        self.buffer(usize::MAX).await
    }

    /// [`read_as_bytes_async`](Self::read_as_bytes_async) with a
    /// cancellation token.
    pub async fn read_as_bytes_with_token_async(&mut self, cancellation_token: &CancellationToken) -> Result<Bytes> {
        cancellable(self.read_as_bytes_async(), cancellation_token).await
    }

    /// `ReadAsStreamAsync()`: the body as an async stream. Streaming content
    /// is handed over (a second call fails with `InvalidOperationException`);
    /// buffered content can be streamed any number of times.
    pub async fn read_as_stream_async(&mut self) -> Result<HttpContentStream> {
        match std::mem::replace(&mut self.payload, Payload::Consumed) {
            Payload::Buffered(b) => {
                self.payload = Payload::Buffered(b.clone());
                Ok(HttpContentStream::buffered(b))
            }
            Payload::Streaming(body) => Ok(HttpContentStream::body(body.into_inner())),
            Payload::Consumed => Err(consumed()),
        }
    }

    /// `ReadAsStreamAsync(cancellationToken)`
    pub async fn read_as_stream_with_token_async(
        &mut self,
        cancellation_token: &CancellationToken,
    ) -> Result<HttpContentStream> {
        cancellable(self.read_as_stream_async(), cancellation_token).await
    }

    /// `CopyToAsync(stream)`: writes the body to `writer` without buffering
    /// streaming content.
    pub async fn copy_to_async<W: AsyncWrite + Unpin + ?Sized>(&mut self, writer: &mut W) -> Result<()> {
        self.copy_to_core(writer).await.map_err(wrap_stream_copy)
    }

    async fn copy_to_core<W: AsyncWrite + Unpin + ?Sized>(&mut self, writer: &mut W) -> Result<()> {
        match &mut self.payload {
            Payload::Buffered(b) => writer.write_all(b).await.map_err(Exception::from)?,
            Payload::Consumed => return Err(consumed()),
            Payload::Streaming(_) => {
                let mut stream = self.read_as_stream_async().await?;
                while let Some(chunk) = stream.next_chunk().await? {
                    writer.write_all(&chunk).await.map_err(Exception::from)?;
                }
            }
        }
        writer.flush().await.map_err(Exception::from)
    }

    /// `CopyToAsync(stream, cancellationToken)`
    pub async fn copy_to_with_token_async<W: AsyncWrite + Unpin + ?Sized>(
        &mut self,
        writer: &mut W,
        cancellation_token: &CancellationToken,
    ) -> Result<()> {
        cancellable(self.copy_to_async(writer), cancellation_token).await
    }
}

impl Default for HttpContent {
    fn default() -> Self {
        Self::empty()
    }
}

impl fmt::Debug for HttpContent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = match &self.payload {
            Payload::Buffered(b) => format!("Buffered({} bytes)", b.len()),
            Payload::Streaming(_) => "Streaming".to_owned(),
            Payload::Consumed => "Consumed".to_owned(),
        };
        f.debug_struct("HttpContent").field("headers", &self.headers).field("payload", &state).finish()
    }
}

pub(crate) fn consumed() -> Exception {
    Exception::invalid_operation("The stream was already consumed. It cannot be read again.")
}

fn too_large(max: usize) -> Exception {
    http_request_exception(
        HttpRequestError::ConfigurationLimitExceeded,
        format!("Cannot write more bytes to the buffer than the configured maximum buffer size: {max}."),
        None,
        None,
    )
}

fn copy_error(e: Box<dyn std::error::Error + Send + Sync>) -> Exception {
    match e.downcast::<Exception>() {
        Ok(ex) => *ex,
        Err(e) => Exception::io(e.to_string()),
    }
}

/// .NET's `HttpContent.WrapStreamCopyException`: I/O failures while
/// buffering or copying a body surface as `HttpRequestException` ("Error
/// while copying content to a stream."), keeping an `HttpIOException`'s
/// `HttpRequestError`.
pub(crate) fn wrap_stream_copy(e: Exception) -> Exception {
    if !e.is(&ExceptionKind::IOException) && e.kind() != &ExceptionKind::ObjectDisposedException {
        return e;
    }
    let error = if e.kind() == &ExceptionKind::HttpIOException {
        crate::HttpRequestExceptionExt::http_request_error(&e)
    } else {
        HttpRequestError::Unknown
    };
    http_request_exception(error, "Error while copying content to a stream.", Some(e), None)
}

const PREALLOCATION_LIMIT: usize = 1 << 20;

/// Reads a whole body, failing once it passes `max` bytes.
pub(crate) async fn read_all(body: &mut BoxBody, capacity_hint: usize, max: usize) -> Result<Bytes> {
    let mut first: Option<Bytes> = None;
    let mut buf: Option<BytesMut> = None;
    let mut total = 0usize;
    while let Some(frame) = body.frame().await {
        let Ok(data) = frame?.into_data() else { continue };
        total = total.saturating_add(data.len());
        if total > max {
            return Err(too_large(max));
        }
        // A single-chunk body is returned without copying.
        match (&mut first, &mut buf) {
            (None, None) => first = Some(data),
            (Some(f), None) => {
                // Content-Length comes from the server: trust it for at most
                // PREALLOCATION_LIMIT bytes and grow past that as data arrives.
                let mut b =
                    BytesMut::with_capacity(capacity_hint.min(PREALLOCATION_LIMIT).max(f.len() + data.len()).min(max));
                b.extend_from_slice(f);
                b.extend_from_slice(&data);
                buf = Some(b);
                first = None;
            }
            (_, Some(b)) => b.extend_from_slice(&data),
        }
    }
    Ok(match (first, buf) {
        (_, Some(b)) => b.freeze(),
        (Some(f), None) => f,
        (None, None) => Bytes::new(),
    })
}

/// Decodes a body the way `ReadAsStringAsync` does.
pub(crate) fn decode_string(bytes: &[u8], char_set: Option<&str>) -> Result<String> {
    let (encoding, skip) = match char_set {
        Some(name) => {
            let name = crate::headers::rules::unquote(name);
            let encoding = Encoding::get_encoding(&name).map_err(|e| {
                Exception::invalid_operation(
                    "The character set provided in ContentType is invalid. Cannot read content as string using an invalid character set.",
                )
                .with_inner(e)
            })?;
            // A byte order mark of the declared encoding is skipped.
            let skip = Encoding::detect_byte_order_mark(bytes)
                .filter(|(e, _)| e.code_page() == encoding.code_page())
                .map_or(0, |(_, len)| len);
            (encoding, skip)
        }
        None => Encoding::detect_byte_order_mark(bytes).unwrap_or((Encoding::UTF8, 0)),
    };
    Ok(encoding.get_string(&bytes[skip..]))
}

/// The body that is sent for a request: a buffered payload, a stream, or
/// nothing.
pub(crate) enum RequestBody {
    Empty,
    Full(Option<Bytes>),
    Stream(StreamBody),
}

pub(crate) struct StreamBody {
    body: SyncWrapper<BoxBody>,
    /// Where the error is kept that ends the stream early: hyper reports
    /// only that the body failed, over HTTP/2 not even that.
    failure: Arc<OnceLock<Exception>>,
    /// Kept until the stream ends, as its connection is in use until then.
    permit: Option<Arc<OwnedSemaphorePermit>>,
}

impl RequestBody {
    pub(crate) fn from_payload(payload: Option<Payload>) -> Result<Self> {
        Ok(match payload {
            None => RequestBody::Empty,
            Some(Payload::Buffered(b)) => RequestBody::Full(Some(b)),
            Some(Payload::Streaming(body)) => {
                RequestBody::Stream(StreamBody { body, failure: Arc::default(), permit: None })
            }
            Some(Payload::Consumed) => return Err(consumed()),
        })
    }

    /// Where the exception that ends a streamed body early will be.
    pub(crate) fn failure(&self) -> Option<Arc<OnceLock<Exception>>> {
        match self {
            RequestBody::Stream(s) => Some(s.failure.clone()),
            _ => None,
        }
    }

    /// Holds on to `permit` until a streamed body has been sent.
    pub(crate) fn hold(&mut self, permit: Option<Arc<OwnedSemaphorePermit>>) {
        if let RequestBody::Stream(s) = self {
            s.permit = permit;
        }
    }
}

impl Body for RequestBody {
    type Data = Bytes;
    type Error = Exception;

    fn poll_frame(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Result<http_body::Frame<Bytes>>>> {
        use std::task::Poll;
        match self.get_mut() {
            RequestBody::Empty => Poll::Ready(None),
            RequestBody::Full(b) => {
                Poll::Ready(b.take().filter(|b| !b.is_empty()).map(|b| Ok(http_body::Frame::data(b))))
            }
            RequestBody::Stream(s) => {
                let frame = std::pin::Pin::new(s.body.get_mut()).poll_frame(cx);
                match &frame {
                    Poll::Ready(Some(Err(e))) => {
                        let _ = s.failure.set(e.clone());
                    }
                    Poll::Ready(None) => s.permit = None,
                    _ => {}
                }
                frame
            }
        }
    }

    fn is_end_stream(&self) -> bool {
        match self {
            RequestBody::Empty => true,
            RequestBody::Full(b) => b.as_ref().is_none_or(Bytes::is_empty),
            RequestBody::Stream(_) => false,
        }
    }

    fn size_hint(&self) -> http_body::SizeHint {
        match self {
            RequestBody::Empty => http_body::SizeHint::with_exact(0),
            RequestBody::Full(b) => http_body::SizeHint::with_exact(b.as_ref().map_or(0, |b| b.len() as u64)),
            RequestBody::Stream(_) => http_body::SizeHint::default(),
        }
    }
}

#[cfg(test)]
mod tests;
