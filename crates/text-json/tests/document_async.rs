//! The members of `JsonDocument` and `Utf8JsonWriter` for async streams.

use rustnet_io::{IoFuture, MemoryStream, Stream};
use rustnet_linq_async::prelude::*;
use rustnet_system::{Exception, ExceptionKind, IAsyncDisposable, IDisposable, Result};
use rustnet_text_json::{
    JsonCommentHandling, JsonDocument, JsonDocumentOptions, JsonElement, JsonExceptionExt, JsonSerializer,
    JsonSerializerOptions, Utf8JsonWriter,
};
use rustnet_threading::CancellationTokenSource;
use std::io::{self, Read, Seek, SeekFrom, Write};

/// What an asynchronous write does after half of the text.
#[derive(Clone, Copy, PartialEq)]
enum Then {
    Goes,
    Fails,
    Hangs,
}

/// Only works asynchronously, and reads 3 bytes at a time.
struct AsyncOnly {
    input: Vec<u8>,
    written: Vec<u8>,
    flushes: usize,
    then: Then,
}

impl AsyncOnly {
    fn new(input: &[u8]) -> Self {
        Self { input: input.to_vec(), written: Vec::new(), flushes: 0, then: Then::Goes }
    }

    fn text(&self) -> &str {
        std::str::from_utf8(&self.written).unwrap()
    }
}

impl Read for AsyncOnly {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        panic!("a synchronous read");
    }
}

impl Write for AsyncOnly {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        panic!("a synchronous write");
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Seek for AsyncOnly {
    fn seek(&mut self, _: SeekFrom) -> io::Result<u64> {
        Err(Exception::not_supported("seek").into())
    }
}

impl IDisposable for AsyncOnly {
    fn dispose(&mut self) {}
}

impl Stream for AsyncOnly {
    fn can_read(&self) -> bool {
        true
    }
    fn can_write(&self) -> bool {
        true
    }
    fn can_seek(&self) -> bool {
        false
    }
    fn length(&self) -> Result<u64> {
        Err(Exception::not_supported("length"))
    }
    fn position(&self) -> Result<u64> {
        Err(Exception::not_supported("position"))
    }
    fn set_length(&mut self, _: u64) -> Result<()> {
        Err(Exception::not_supported("length"))
    }
    fn read_async<'a>(&'a mut self, buffer: &'a mut [u8]) -> IoFuture<'a, usize> {
        IoFuture::new(async move {
            tokio::task::yield_now().await;
            let count = self.input.len().min(buffer.len()).min(3);
            buffer[..count].copy_from_slice(&self.input[..count]);
            self.input.drain(..count);
            Ok(count)
        })
    }
    fn write_async<'a>(&'a mut self, buffer: &'a [u8]) -> IoFuture<'a, ()> {
        IoFuture::new(async move {
            let (first, rest) = buffer.split_at(buffer.len() / 2);
            self.written.extend(first);
            tokio::task::yield_now().await;
            match self.then {
                Then::Goes => self.written.extend(rest),
                Then::Fails => return Err(Exception::io("the disk is full")),
                Then::Hangs => std::future::pending().await,
            }
            Ok(())
        })
    }
    fn flush_async(&mut self) -> IoFuture<'_, ()> {
        self.flushes += 1;
        IoFuture::from_result(Ok(()))
    }
}

#[tokio::test]
async fn documents_from_streams() {
    let json = format!(r#"{{"name":"é","list":[{}1]}}"#, "1.50,".repeat(5000));
    for prefix in ["", "\u{feff}"] {
        let mut stream = AsyncOnly::new(format!("{prefix}{json}").as_bytes());
        let document = JsonDocument::parse_async(&mut stream).await.unwrap();
        assert_eq!(document.root_element().get_raw_text().unwrap(), json);
    }

    let error = JsonDocument::parse_async(&mut AsyncOnly::new(b"[1,\n2,]")).await.unwrap_err();
    assert_eq!((error.line_number(), error.byte_position_in_line()), (Some(1), Some(2)));
    assert_eq!(
        JsonDocument::parse_async(&mut AsyncOnly::new(b"")).await.unwrap_err().message(),
        JsonDocument::parse("").unwrap_err().message()
    );

    let mut options = JsonDocumentOptions { allow_trailing_commas: true, ..Default::default() };
    let mut stream = AsyncOnly::new(b"[1,]");
    assert!(JsonDocument::parse_async_with_options(&mut stream, &options).await.is_ok());
    // Wrong options are reported before anything is read.
    options.comment_handling = JsonCommentHandling::Allow;
    let mut stream = AsyncOnly::new(b"[1]");
    let error = JsonDocument::parse_async_with_options(&mut stream, &options).await.unwrap_err();
    assert_eq!(error.kind(), &ExceptionKind::ArgumentOutOfRangeException);
    assert_eq!(stream.input, b"[1]");
}

#[tokio::test]
async fn comments_cannot_be_kept_by_the_serializer() {
    let options = JsonSerializerOptions { read_comment_handling: JsonCommentHandling::Allow, ..Default::default() };
    let mut stream = AsyncOnly::new(b"[1]");
    let errors = [
        JsonSerializer::deserialize_async_with_options::<Vec<i32>>(&mut stream, &options).await.unwrap_err(),
        JsonSerializer::deserialize_stream_with_options::<Vec<i32>>(&mut stream, &options).unwrap_err(),
        JsonSerializer::deserialize_async_enumerable_with_options::<i32>(&mut stream, &options)
            .next_async()
            .await
            .unwrap()
            .unwrap_err(),
    ];
    for error in errors {
        assert_eq!(error.kind(), &ExceptionKind::ArgumentOutOfRangeException);
    }
    assert_eq!(stream.input, b"[1]");
}

#[tokio::test]
async fn elements_of_an_async_enumerable() {
    let stream = AsyncOnly::new(br#"[{"a": 1.50}, 2, null]"#);
    let elements = JsonSerializer::deserialize_async_enumerable::<JsonElement>(stream);
    let elements = elements.try_to_array_async().await.unwrap();
    let texts: Vec<_> = elements.iter().map(|element| element.get_raw_text().unwrap()).collect();
    assert_eq!(texts, [r#"{"a": 1.50}"#, "2", "null"]);
}

#[tokio::test]
async fn writers_flush_to_streams() {
    let mut stream = AsyncOnly::new(b"");
    let mut writer = Utf8JsonWriter::new(&mut stream);
    writer.write_start_array().unwrap();
    for number in 1..4 {
        writer.write_number_value(number).unwrap();
        assert_ne!(writer.bytes_pending(), 0);
        writer.flush_async().await.unwrap();
        assert_eq!(writer.bytes_pending(), 0);
    }
    assert_eq!(writer.bytes_committed(), 6);
    writer.write_end_array().unwrap();
    writer.dispose_async().await;
    writer.dispose_async().await;
    assert_eq!(writer.flush_async().await.unwrap_err().kind(), &ExceptionKind::ObjectDisposedException);
    drop(writer);
    assert_eq!((stream.text(), stream.flushes), ("[1,2,3]", 4));
}

/// How much of it was written isn't known, so nothing is written twice.
#[tokio::test]
async fn a_flush_that_stops_halfway() {
    for then in [Then::Fails, Then::Hangs] {
        let mut stream = AsyncOnly { then, ..AsyncOnly::new(b"") };
        let mut writer = Utf8JsonWriter::new(&mut stream);
        writer.write_string_value("abcdef").unwrap();
        let cts = CancellationTokenSource::new();
        let (result, ()) = tokio::join!(writer.flush_async().with_token(&cts.token()), async {
            for _ in 0..5 {
                tokio::task::yield_now().await;
            }
            cts.cancel();
        });
        let kind = if then == Then::Fails { ExceptionKind::IOException } else { ExceptionKind::TaskCanceledException };
        assert_eq!(result.unwrap_err().kind(), &kind);
        assert_eq!((writer.bytes_pending(), writer.bytes_committed()), (0, 0));
        // Later text would come after a hole.
        writer.write_comment_value("x").unwrap();
        assert_eq!(writer.flush_async().await.unwrap_err().kind(), &ExceptionKind::InvalidOperationException);
        assert_eq!(writer.flush().unwrap_err().kind(), &ExceptionKind::InvalidOperationException);
        // Would panic if it wrote anything.
        drop(writer);
        assert_eq!(stream.text(), "\"abc");

        stream.then = Then::Hangs;
        let mut writer = Utf8JsonWriter::new(&mut stream);
        writer.write_null_value().unwrap();
        let timeout = tokio::time::timeout(std::time::Duration::from_millis(5), writer.flush_async());
        assert!(timeout.await.is_err());
        writer.reset().unwrap();
        writer.flush_async().await.unwrap();
        drop(writer);
        assert_eq!(stream.text(), "\"abcnu");
    }

    // Canceled before it starts, nothing is lost.
    let cts = CancellationTokenSource::new();
    cts.cancel();
    let mut stream = MemoryStream::new();
    let mut writer = Utf8JsonWriter::new(&mut stream);
    writer.write_null_value().unwrap();
    assert!(writer.flush_async().with_token(&cts.token()).await.is_err());
    assert_eq!(writer.bytes_pending(), 4);
    writer.flush_async().await.unwrap();
    drop(writer);
    assert_eq!(stream.to_array(), b"null");
}
