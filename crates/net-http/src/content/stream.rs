//! The stream `ReadAsStreamAsync` returns.

use std::fmt;
use std::pin::Pin;
use std::task::{Context, Poll, ready};

use bytes::{Buf, Bytes};
use futures_core::Stream;
use http_body::Body;
use rustnet_system::Result;
use tokio::io::{AsyncRead, ReadBuf};

use super::BoxBody;

/// The body of an [`HttpContent`](super::HttpContent) as an async stream,
/// from [`read_as_stream_async`](super::HttpContent::read_as_stream_async).
///
/// It is a [`tokio::io::AsyncRead`] (use `AsyncReadExt` to read into
/// buffers or `tokio::io::copy` to a file) and a [`Stream`] of
/// [`Bytes`] chunks (zero-copy). [`read_async`](Self::read_async) and
/// [`next_chunk`](Self::next_chunk) work without either trait in scope.
pub struct HttpContentStream {
    chunk: Bytes,
    body: Option<BoxBody>,
}

impl HttpContentStream {
    pub(crate) fn buffered(bytes: Bytes) -> Self {
        HttpContentStream { chunk: bytes, body: None }
    }

    pub(crate) fn body(body: BoxBody) -> Self {
        HttpContentStream { chunk: Bytes::new(), body: Some(body) }
    }

    fn poll_chunk(&mut self, cx: &mut Context<'_>) -> Poll<Option<Result<Bytes>>> {
        if !self.chunk.is_empty() {
            return Poll::Ready(Some(Ok(std::mem::take(&mut self.chunk))));
        }
        loop {
            let Some(body) = self.body.as_mut() else { return Poll::Ready(None) };
            match ready!(Pin::new(body).poll_frame(cx)) {
                None => {
                    self.body = None;
                    return Poll::Ready(None);
                }
                Some(Err(e)) => {
                    self.body = None;
                    return Poll::Ready(Some(Err(e)));
                }
                Some(Ok(frame)) => {
                    // Trailers are skipped; empty data frames too.
                    match frame.into_data() {
                        Ok(data) if !data.is_empty() => return Poll::Ready(Some(Ok(data))),
                        _ => {}
                    }
                }
            }
        }
    }

    /// The next chunk of the body as it arrived, or `None` at the end.
    pub async fn next_chunk(&mut self) -> Result<Option<Bytes>> {
        std::future::poll_fn(|cx| self.poll_chunk(cx)).await.transpose()
    }

    /// `ReadAsync(buffer)`: reads up to `buf.len()` bytes; `0` at the end.
    pub async fn read_async(&mut self, buf: &mut [u8]) -> Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if self.chunk.is_empty() {
            match self.next_chunk().await? {
                Some(c) => self.chunk = c,
                None => return Ok(0),
            }
        }
        let n = buf.len().min(self.chunk.len());
        buf[..n].copy_from_slice(&self.chunk[..n]);
        self.chunk.advance(n);
        Ok(n)
    }

    /// Reads the rest of the stream into a vector.
    pub async fn read_to_end_async(&mut self) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        while let Some(chunk) = self.next_chunk().await? {
            out.extend_from_slice(&chunk);
        }
        Ok(out)
    }
}

impl Stream for HttpContentStream {
    type Item = Result<Bytes>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<Bytes>>> {
        self.get_mut().poll_chunk(cx)
    }
}

impl AsyncRead for HttpContentStream {
    fn poll_read(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        let this = self.get_mut();
        if this.chunk.is_empty() {
            match ready!(this.poll_chunk(cx)) {
                Some(Ok(c)) => this.chunk = c,
                Some(Err(e)) => return Poll::Ready(Err(std::io::Error::from(e))),
                None => return Poll::Ready(Ok(())),
            }
        }
        let n = buf.remaining().min(this.chunk.len());
        buf.put_slice(&this.chunk[..n]);
        this.chunk.advance(n);
        Poll::Ready(Ok(()))
    }
}

impl fmt::Debug for HttpContentStream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpContentStream")
            .field("buffered", &self.chunk.len())
            .field("ended", &self.body.is_none())
            .finish()
    }
}
