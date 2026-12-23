//! `AutomaticDecompression`: gzip, deflate and Brotli response bodies.

use std::ops::{BitOr, BitOrAssign};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use async_compression::tokio::bufread::{BrotliDecoder, DeflateDecoder, GzipDecoder, ZlibDecoder};
use bytes::Bytes;
use futures_core::Stream;
use http_body::Frame;
use http_body_util::{BodyExt, StreamBody};
use rustnet_system::Exception;
use std::task::{Context, Poll, ready};
use tokio::io::{AsyncBufRead, AsyncRead, ReadBuf};
use tokio_util::io::{ReaderStream, StreamReader};

use crate::content::BoxBody;
use crate::error::{HttpRequestError, http_io_exception};

/// `DecompressionMethods`: which `Content-Encoding`s a handler decodes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct DecompressionMethods(i32);

impl DecompressionMethods {
    /// `None` (the default)
    pub const NONE: Self = Self(0);
    /// `GZip`
    pub const GZIP: Self = Self(1);
    /// `Deflate` (the zlib format, as HTTP's `deflate` is)
    pub const DEFLATE: Self = Self(2);
    /// `Brotli`
    pub const BROTLI: Self = Self(4);
    /// `All`
    pub const ALL: Self = Self(-1);

    /// `HasFlag(flag)`
    pub const fn has_flag(self, flag: Self) -> bool {
        self.0 & flag.0 == flag.0
    }

    /// The `Accept-Encoding` value for these methods.
    pub(crate) fn accept_encoding(self) -> Option<&'static str> {
        match (self.has_flag(Self::GZIP), self.has_flag(Self::DEFLATE), self.has_flag(Self::BROTLI)) {
            (false, false, false) => None,
            (true, false, false) => Some("gzip"),
            (false, true, false) => Some("deflate"),
            (false, false, true) => Some("br"),
            (true, true, false) => Some("gzip, deflate"),
            (true, false, true) => Some("gzip, br"),
            (false, true, true) => Some("deflate, br"),
            (true, true, true) => Some("gzip, deflate, br"),
        }
    }

    /// The decoder for a `Content-Encoding` token, if enabled.
    pub(crate) fn decoder_for(self, encoding: &str) -> Option<Self> {
        let method = if encoding.eq_ignore_ascii_case("gzip") || encoding.eq_ignore_ascii_case("x-gzip") {
            Self::GZIP
        } else if encoding.eq_ignore_ascii_case("deflate") {
            Self::DEFLATE
        } else if encoding.eq_ignore_ascii_case("br") {
            Self::BROTLI
        } else {
            return None;
        };
        self.has_flag(method).then_some(method)
    }
}

impl BitOr for DecompressionMethods {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}

impl BitOrAssign for DecompressionMethods {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

/// Wraps `body` in the decoder for `method`. A body that ends before
/// sending any bytes (a HEAD response, 204, 304) decodes to an empty body
/// instead of failing, as in .NET.
pub(crate) fn decode(body: BoxBody, method: DecompressionMethods) -> BoxBody {
    let empty = Arc::new(AtomicBool::new(false));
    let reader = StreamReader::new(MapIo { inner: body.into_data_stream(), seen_data: false, empty: empty.clone() });
    let finish = |reader: Pin<Box<dyn tokio::io::AsyncRead + Send>>| -> BoxBody {
        StreamBody::new(MapFrames { inner: ReaderStream::new(reader), empty }).boxed_unsync()
    };
    if method == DecompressionMethods::GZIP {
        finish(Box::pin(GzipMembers::Decoding(GzipDecoder::new(reader))))
    } else if method == DecompressionMethods::DEFLATE {
        finish(Box::pin(Deflate::Detecting(Some(reader))))
    } else {
        finish(Box::pin(BrotliDecoder::new(reader)))
    }
}

/// gzip with .NET's member rules: concatenated members are one stream, and
/// bytes after a member that don't start another (`1F 8B`) are ignored.
enum GzipMembers<R> {
    Decoding(GzipDecoder<R>),
    Between(Option<R>),
    Done,
}

impl<R: AsyncBufRead + Unpin> AsyncRead for GzipMembers<R> {
    fn poll_read(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        let this = self.get_mut();
        loop {
            match this {
                GzipMembers::Decoding(decoder) => {
                    let before = buf.filled().len();
                    ready!(Pin::new(&mut *decoder).poll_read(cx, buf))?;
                    if buf.filled().len() > before || buf.remaining() == 0 {
                        return Poll::Ready(Ok(()));
                    }
                    // End of a member: look at what follows.
                    let GzipMembers::Decoding(decoder) = std::mem::replace(this, GzipMembers::Done) else {
                        unreachable!()
                    };
                    *this = GzipMembers::Between(Some(decoder.into_inner()));
                }
                GzipMembers::Between(reader) => {
                    let r = reader.as_mut().expect("present until replaced");
                    let available = ready!(Pin::new(&mut *r).poll_fill_buf(cx))?;
                    let next_member = available.len() >= 2 && available[..2] == [0x1F, 0x8B];
                    if next_member {
                        let mut decoder = GzipDecoder::new(reader.take().expect("present"));
                        decoder.multiple_members(false);
                        *this = GzipMembers::Decoding(decoder);
                    } else {
                        *this = GzipMembers::Done;
                    }
                }
                GzipMembers::Done => return Poll::Ready(Ok(())),
            }
        }
    }
}

/// `deflate` as .NET reads it: zlib-wrapped if the first two bytes are a
/// zlib header, raw DEFLATE otherwise (some servers send that).
enum Deflate<R> {
    Detecting(Option<R>),
    Zlib(ZlibDecoder<R>),
    Raw(DeflateDecoder<R>),
}

impl<R: AsyncBufRead + Unpin> AsyncRead for Deflate<R> {
    fn poll_read(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        let this = self.get_mut();
        loop {
            match this {
                Deflate::Detecting(reader) => {
                    let r = reader.as_mut().expect("present until replaced");
                    let available = ready!(Pin::new(&mut *r).poll_fill_buf(cx))?;
                    let zlib = match available {
                        [cmf, flg, ..] => cmf & 0x0F == 8 && (u16::from(*cmf) << 8 | u16::from(*flg)) % 31 == 0,
                        // One byte so far: decide on the compression method nibble.
                        [cmf] => cmf & 0x0F == 8,
                        [] => true,
                    };
                    let reader = reader.take().expect("present");
                    *this = if zlib {
                        Deflate::Zlib(ZlibDecoder::new(reader))
                    } else {
                        Deflate::Raw(DeflateDecoder::new(reader))
                    };
                }
                Deflate::Zlib(d) => return Pin::new(d).poll_read(cx, buf),
                Deflate::Raw(d) => return Pin::new(d).poll_read(cx, buf),
            }
        }
    }
}

/// Body chunks as `io::Result`, for `StreamReader`; records a body that
/// ended without data.
struct MapIo<S> {
    inner: S,
    seen_data: bool,
    empty: Arc<AtomicBool>,
}

impl<S: Stream<Item = Result<Bytes, Exception>> + Unpin> Stream for MapIo<S> {
    type Item = std::io::Result<Bytes>;
    fn poll_next(self: Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> std::task::Poll<Option<Self::Item>> {
        let this = self.get_mut();
        let next = std::task::ready!(Pin::new(&mut this.inner).poll_next(cx));
        match &next {
            Some(Ok(chunk)) if !chunk.is_empty() => this.seen_data = true,
            None if !this.seen_data => this.empty.store(true, Ordering::Relaxed),
            _ => {}
        }
        std::task::Poll::Ready(next.map(|r| r.map_err(std::io::Error::from)))
    }
}

/// Decoded chunks as body frames; a decoding error is an `HttpIOException`.
struct MapFrames<S> {
    inner: S,
    empty: Arc<AtomicBool>,
}

impl<S: Stream<Item = std::io::Result<Bytes>> + Unpin> Stream for MapFrames<S> {
    type Item = Result<Frame<Bytes>, Exception>;
    fn poll_next(self: Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> std::task::Poll<Option<Self::Item>> {
        let this = self.get_mut();
        let empty = &this.empty;
        Pin::new(&mut this.inner).poll_next(cx).map(|o| {
            // The decoder fails on an empty input (no header); that's an
            // empty body, not a corrupt one.
            if matches!(o, Some(Err(_))) && empty.load(Ordering::Relaxed) {
                return None;
            }
            o.map(|r| {
                r.map(Frame::data).map_err(|e| {
                    // An error from the connection keeps its own exception.
                    let inner = Exception::from(e);
                    if inner.is(&rustnet_system::ExceptionKind::HttpIOException) {
                        inner
                    } else {
                        http_io_exception(
                            HttpRequestError::InvalidResponse,
                            "The response content could not be decompressed.",
                            Some(inner),
                        )
                    }
                })
            })
        })
    }
}
