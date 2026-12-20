//! `AutomaticDecompression`: gzip, deflate and Brotli response bodies.

use std::ops::{BitOr, BitOrAssign};

use async_compression::tokio::bufread::{BrotliDecoder, GzipDecoder, ZlibDecoder};
use bytes::Bytes;
use futures_core::Stream;
use http_body::Frame;
use http_body_util::{BodyExt, StreamBody};
use rustnet_system::Exception;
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

/// Wraps `body` in the decoder for `method`.
pub(crate) fn decode(body: BoxBody, method: DecompressionMethods) -> BoxBody {
    let data = body.into_data_stream();
    let reader = StreamReader::new(MapIo(data));
    fn finish<R: tokio::io::AsyncRead + Send + 'static>(reader: R) -> BoxBody {
        let stream = ReaderStream::new(Box::pin(reader));
        StreamBody::new(MapFrames(stream)).boxed_unsync()
    }
    if method == DecompressionMethods::GZIP {
        finish(GzipDecoder::new(reader))
    } else if method == DecompressionMethods::DEFLATE {
        finish(ZlibDecoder::new(reader))
    } else {
        finish(BrotliDecoder::new(reader))
    }
}

/// Body chunks as `io::Result`, for `StreamReader`.
struct MapIo<S>(S);

impl<S: Stream<Item = Result<Bytes, Exception>> + Unpin> Stream for MapIo<S> {
    type Item = std::io::Result<Bytes>;
    fn poll_next(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        std::pin::Pin::new(&mut self.get_mut().0).poll_next(cx).map(|o| o.map(|r| r.map_err(std::io::Error::from)))
    }
}

/// Decoded chunks as body frames; a decoding error is an `HttpIOException`.
struct MapFrames<S>(S);

impl<S: Stream<Item = std::io::Result<Bytes>> + Unpin> Stream for MapFrames<S> {
    type Item = Result<Frame<Bytes>, Exception>;
    fn poll_next(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        std::pin::Pin::new(&mut self.get_mut().0).poll_next(cx).map(|o| {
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
