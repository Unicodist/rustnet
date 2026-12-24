//! The request body.

use crate::{StatusCodes, bad_http_request_exception};
use bytes::{Buf, Bytes, BytesMut};
use futures_core::Stream;
use http_body::Body;
use rustnet_system::{Exception, Result};
use std::fmt;
use std::future::poll_fn;
use std::pin::Pin;
use std::task::{Context, Poll, ready};
use tokio::io::{AsyncRead, ReadBuf};

type BoxedBody = Pin<Box<dyn Body<Data = Bytes, Error = Exception> + Send>>;

/// `HttpRequest.Body`: the request body, read forward once. It is a
/// `Stream` of [`Bytes`] and a Tokio `AsyncRead`.
///
/// ```
/// use rustnet_aspnetcore_http::RequestBody;
/// # tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(async {
/// let body = RequestBody::from("hello");
/// assert_eq!(body.read_to_end_async().await?, "hello");
/// # Ok::<(), rustnet_system::Exception>(()) }).unwrap();
/// ```
#[derive(Default)]
pub struct RequestBody {
    kind: Kind,
    /// Received by `poll_read` but not yet copied out.
    leftover: Bytes,
    /// `MaxRequestBodySize`, and how much has been read.
    limit: Option<u64>,
    read: u64,
}

#[derive(Default)]
enum Kind {
    #[default]
    Empty,
    Full(Bytes),
    Streaming(BoxedBody),
}

impl RequestBody {
    /// `Stream.Null`
    pub fn empty() -> Self {
        Self::default()
    }

    /// A body read from an `http_body::Body`, such as a server's connection.
    pub fn from_body(body: impl Body<Data = Bytes, Error = Exception> + Send + 'static) -> Self {
        Self { kind: Kind::Streaming(Box::pin(body)), ..Self::default() }
    }

    /// Fails reads past `limit` bytes with a 413 `BadHttpRequestException`.
    pub fn with_limit(mut self, limit: Option<u64>) -> Self {
        self.limit = limit;
        self
    }

    fn too_large(limit: u64) -> Exception {
        bad_http_request_exception(
            format!("Request body too large. The max request body size is {limit} bytes."),
            StatusCodes::STATUS_413_PAYLOAD_TOO_LARGE,
        )
    }

    /// `IHttpRequestBodyDetectionFeature.CanHaveBody`: whether there may be
    /// anything to read.
    pub fn can_have_body(&self) -> bool {
        !self.leftover.is_empty() || !matches!(self.kind, Kind::Empty)
    }

    /// The next piece of the body, or `None` at its end.
    pub async fn read_async(&mut self) -> Result<Option<Bytes>> {
        poll_fn(|cx| self.poll_chunk(cx)).await
    }

    fn poll_chunk(&mut self, cx: &mut Context<'_>) -> Poll<Result<Option<Bytes>>> {
        if !self.leftover.is_empty() {
            return Poll::Ready(Ok(Some(std::mem::take(&mut self.leftover))));
        }
        let chunk = loop {
            match &mut self.kind {
                Kind::Empty => return Poll::Ready(Ok(None)),
                Kind::Full(bytes) => {
                    let bytes = std::mem::take(bytes);
                    self.kind = Kind::Empty;
                    if !bytes.is_empty() {
                        break bytes;
                    }
                }
                Kind::Streaming(body) => {
                    // Refuse a body that announces it is too large before
                    // asking the client to send it.
                    if let Some(limit) = self.limit.filter(|limit| body.size_hint().lower() > limit - self.read) {
                        return Poll::Ready(Err(Self::too_large(limit)));
                    }
                    match ready!(body.as_mut().poll_frame(cx)) {
                        Some(Ok(frame)) => match frame.into_data() {
                            Ok(data) if !data.is_empty() => break data,
                            _ => {} // trailers
                        },
                        Some(Err(error)) => return Poll::Ready(Err(error)),
                        None => self.kind = Kind::Empty,
                    }
                }
            }
        };
        let read = self.read + chunk.len() as u64;
        if let Some(limit) = self.limit.filter(|limit| read > *limit) {
            return Poll::Ready(Err(Self::too_large(limit)));
        }
        self.read = read;
        Poll::Ready(Ok(Some(chunk)))
    }

    /// Reads the rest of the body.
    pub async fn read_to_end_async(mut self) -> Result<Bytes> {
        let Some(first) = self.read_async().await? else { return Ok(Bytes::new()) };
        let Some(second) = self.read_async().await? else { return Ok(first) };
        let mut all = BytesMut::with_capacity((first.len() + second.len()) * 2);
        all.extend_from_slice(&first);
        all.extend_from_slice(&second);
        while let Some(chunk) = self.read_async().await? {
            all.extend_from_slice(&chunk);
        }
        Ok(all.freeze())
    }
}

impl From<Bytes> for RequestBody {
    fn from(bytes: Bytes) -> Self {
        Self { kind: Kind::Full(bytes), ..Self::default() }
    }
}

impl From<Vec<u8>> for RequestBody {
    fn from(bytes: Vec<u8>) -> Self {
        Bytes::from(bytes).into()
    }
}

impl From<String> for RequestBody {
    fn from(text: String) -> Self {
        Bytes::from(text).into()
    }
}

impl From<&'static str> for RequestBody {
    fn from(text: &'static str) -> Self {
        Bytes::from_static(text.as_bytes()).into()
    }
}

impl Stream for RequestBody {
    type Item = Result<Bytes>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<Bytes>>> {
        self.get_mut().poll_chunk(cx).map(Result::transpose)
    }
}

impl AsyncRead for RequestBody {
    fn poll_read(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        let this = self.get_mut();
        if let Some(mut chunk) = ready!(this.poll_chunk(cx))? {
            let n = chunk.len().min(buf.remaining());
            buf.put_slice(&chunk[..n]);
            chunk.advance(n);
            this.leftover = chunk;
        }
        Poll::Ready(Ok(()))
    }
}

impl fmt::Debug for RequestBody {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kind = match &self.kind {
            Kind::Empty => "empty",
            Kind::Full(_) => "buffered",
            Kind::Streaming(_) => "streaming",
        };
        f.debug_tuple("RequestBody").field(&kind).finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BadHttpRequestExceptionExt;
    use tokio::io::AsyncReadExt;

    struct Chunks(Vec<&'static [u8]>);

    impl Body for Chunks {
        type Data = Bytes;
        type Error = Exception;
        fn poll_frame(
            mut self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
        ) -> Poll<Option<Result<http_body::Frame<Bytes>>>> {
            if self.0.is_empty() {
                return Poll::Ready(None);
            }
            let chunk = self.0.remove(0);
            Poll::Ready(Some(Ok(http_body::Frame::data(Bytes::from_static(chunk)))))
        }
    }

    #[tokio::test]
    async fn reads_as_bytes_and_as_a_reader() {
        let body = || RequestBody::from_body(Chunks(vec![b"ab", b"", b"cde", b"f"]));
        assert_eq!(body().read_to_end_async().await.unwrap(), "abcdef");
        let mut reader = body();
        let mut buffer = [0; 4];
        reader.read_exact(&mut buffer).await.unwrap();
        assert_eq!(&buffer, b"abcd");
        assert_eq!(reader.read_to_end_async().await.unwrap(), "ef");
        assert!(RequestBody::empty().read_to_end_async().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn the_limit_stops_reading() {
        let body = |limit| RequestBody::from_body(Chunks(vec![b"abc", b"def"])).with_limit(Some(limit));
        assert_eq!(body(6).read_to_end_async().await.unwrap(), "abcdef");
        let error = body(5).read_to_end_async().await.unwrap_err();
        assert_eq!(error.bad_request_status_code(), Some(413));
    }
}
