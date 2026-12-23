use super::*;
use crate::{HttpRequestExceptionExt, ReadOnlyMemoryContent};
use bytes::Bytes;
use rustnet_system::ExceptionKind;
use std::pin::Pin;
use std::task::{Context, Poll};

fn block_on<F: std::future::Future>(f: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(f)
}

fn chunked(chunks: &[&'static [u8]]) -> HttpContent {
    let items: Vec<Result<Bytes>> = chunks.iter().map(|c| Ok(Bytes::from_static(c))).collect();
    let stream = StreamContentTest(items.into_iter());
    StreamContent::from_stream(stream).into()
}

struct StreamContentTest(std::vec::IntoIter<Result<Bytes>>);

impl futures_core::Stream for StreamContentTest {
    type Item = Result<Bytes>;
    fn poll_next(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Option<Result<Bytes>>> {
        Poll::Ready(self.get_mut().0.next())
    }
}

#[test]
fn streaming_content_buffers_on_first_read() {
    block_on(async {
        let mut c = chunked(&[b"hel", b"lo"]);
        assert!(!c.is_buffered());
        assert_eq!(c.headers.content_length(), None);
        assert_eq!(c.read_as_string_async().await.unwrap(), "hello");
        assert!(c.is_buffered());
        assert_eq!(c.read_as_byte_array_async().await.unwrap(), b"hello");
        let mut s = c.read_as_stream_async().await.unwrap();
        assert_eq!(s.read_to_end_async().await.unwrap(), b"hello");
    });
}

#[test]
fn stream_is_handed_over_once() {
    block_on(async {
        let mut c = chunked(&[b"ab", b"cd"]);
        let mut s = c.read_as_stream_async().await.unwrap();
        let mut buf = [0u8; 3];
        assert_eq!(s.read_async(&mut buf).await.unwrap(), 2);
        assert_eq!(&buf[..2], b"ab");
        assert_eq!(s.read_async(&mut buf).await.unwrap(), 2);
        assert_eq!(s.read_async(&mut buf).await.unwrap(), 0);
        let err = c.read_as_string_async().await.unwrap_err();
        assert!(err.is(&ExceptionKind::InvalidOperationException));
    });
}

#[test]
fn buffer_limit() {
    block_on(async {
        let mut c = chunked(&[b"abc", b"def"]);
        let err = c.load_into_buffer_with_max_async(4).await.unwrap_err();
        assert!(err.is(&ExceptionKind::HttpRequestException));
        assert_eq!(err.http_request_error(), crate::HttpRequestError::ConfigurationLimitExceeded);
    });
}

#[test]
fn string_decoding_follows_charset_and_bom() {
    assert_eq!(decode_string(b"\xEF\xBB\xBFhi", None).unwrap(), "hi");
    assert_eq!(decode_string(b"\xFF\xFEh\0i\0", None).unwrap(), "hi");
    assert_eq!(decode_string(b"caf\xE9", Some("iso-8859-1")).unwrap(), "café");
    assert_eq!(decode_string(b"\xEF\xBB\xBFhi", Some("\"utf-8\"")).unwrap(), "hi");
    assert!(decode_string(b"x", Some("no-such-charset")).unwrap_err().is(&ExceptionKind::InvalidOperationException));
}

#[test]
fn string_content_encodings() {
    block_on(async {
        let mut c: HttpContent = StringContent::with_encoding("hé", Encoding::LATIN1, "text/plain").unwrap().into();
        assert_eq!(c.headers.content_type().unwrap().char_set(), Some("iso-8859-1"));
        assert_eq!(c.read_as_byte_array_async().await.unwrap(), b"h\xE9");
        assert_eq!(c.read_as_string_async().await.unwrap(), "hé");
        assert!(StringContent::with_media_type("x", "bad").is_err());
    });
}

#[test]
fn byte_ranges() {
    let c = ByteArrayContent::with_range(vec![1u8, 2, 3, 4], 1, 2).unwrap();
    let c: HttpContent = c.into();
    assert_eq!(c.try_compute_length(), Some(2));
    assert!(ByteArrayContent::with_range(vec![1u8], 1, 1).is_err());
    let m: HttpContent = ReadOnlyMemoryContent::new(Bytes::from_static(b"xyz")).into();
    assert_eq!(m.headers.content_length(), Some(3));
}

#[test]
fn multipart_streams_when_a_part_streams() {
    block_on(async {
        let mut mp = MultipartContent::with_boundary("mixed", "b").unwrap();
        mp.add(StringContent::new("one"));
        mp.add(chunked(&[b"tw", b"o"]));
        let mut c: HttpContent = mp.into();
        assert!(!c.is_buffered());
        assert_eq!(c.headers.content_length(), None, "unknown when a part's length is");
        let body = c.read_as_string_async().await.unwrap();
        assert_eq!(body, "--b\r\nContent-Type: text/plain; charset=utf-8\r\n\r\none\r\n--b\r\n\r\ntwo\r\n--b--\r\n");
        let empty: HttpContent = MultipartContent::with_boundary("mixed", "e").unwrap().into();
        assert_eq!(empty.try_compute_length(), Some(14));
        assert!(MultipartContent::with_boundary("mixed", "bad\"boundary").is_err());
        assert!(MultipartContent::with_boundary("mixed", &"x".repeat(71)).is_err());
    });
}

#[test]
fn multipart_length_matches_body() {
    block_on(async {
        let mut form = MultipartFormDataContent::new();
        form.add_with_name(StringContent::new("v"), "ünï");
        form.add_with_file_name(ByteArrayContent::new(vec![0u8; 10]), "f", "a b.bin");
        let mut c: HttpContent = form.into();
        let len = c.headers.content_length().unwrap();
        let body = c.read_as_byte_array_async().await.unwrap();
        assert_eq!(len as usize, body.len());
        let text = String::from_utf8_lossy(&body);
        assert!(text.contains("name=\"=?utf-8?B?w7xuw68=?=\""));
        assert!(text.contains("filename*=utf-8''a%20b.bin"));
    });
}

#[test]
fn copy_to_writer() {
    block_on(async {
        let mut c = chunked(&[b"12", b"34"]);
        let mut out = Vec::new();
        c.copy_to_async(&mut out).await.unwrap();
        assert_eq!(out, b"1234");
    });
}
