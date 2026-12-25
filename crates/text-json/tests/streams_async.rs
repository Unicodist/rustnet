//! Asynchronous streams, compared with the results of real .NET 10.

use rustnet_io::{IoFuture, MemoryStream, Stream};
use rustnet_linq_async::prelude::*;
use rustnet_system::{Exception, ExceptionKind, IDisposable, Result};
use rustnet_text_json::{
    DeserializeAsyncEnumerable, JsonCommentHandling, JsonExceptionExt, JsonSerializer, JsonSerializerOptions,
};
use rustnet_threading::{CancellationToken, CancellationTokenSource};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::time::Duration;

/// Gives and takes a few bytes at a time, and may wait before each piece.
struct Pieces {
    input: Vec<u8>,
    position: usize,
    size: usize,
    waits: bool,
    /// Never comes to the end of the input.
    hangs: bool,
    written: Vec<String>,
}

impl Pieces {
    fn new(input: impl AsRef<[u8]>, size: usize) -> Self {
        let input = input.as_ref().to_vec();
        Self { input, position: 0, size, waits: false, hangs: false, written: Vec::new() }
    }

    fn waiting(input: impl AsRef<[u8]>, size: usize) -> Self {
        Self { waits: true, ..Self::new(input, size) }
    }
}

impl Read for Pieces {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let count = self.size.min(buffer.len()).min(self.input.len() - self.position);
        buffer[..count].copy_from_slice(&self.input[self.position..][..count]);
        self.position += count;
        Ok(count)
    }
}

impl Write for Pieces {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.written.push(std::str::from_utf8(bytes).unwrap().to_owned());
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        panic!("the serializer must not flush");
    }
}

impl Seek for Pieces {
    fn seek(&mut self, _: SeekFrom) -> io::Result<u64> {
        Err(Exception::not_supported("seek").into())
    }
}

impl IDisposable for Pieces {
    fn dispose(&mut self) {}
}

impl Stream for Pieces {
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
            if self.waits {
                tokio::task::yield_now().await;
            }
            if self.hangs && self.position == self.input.len() {
                std::future::pending::<()>().await;
            }
            Ok(self.read(buffer)?)
        })
    }
}

fn lenient() -> JsonSerializerOptions {
    JsonSerializerOptions {
        read_comment_handling: JsonCommentHandling::Skip,
        allow_trailing_commas: true,
        ..Default::default()
    }
}

fn small(size: usize) -> JsonSerializerOptions {
    JsonSerializerOptions { default_buffer_size: size, ..lenient() }
}

/// The elements, and `END` or the message of the error.
async fn collect<T: DeserializeOwned + Serialize>(mut elements: DeserializeAsyncEnumerable<'_, T>) -> String {
    let mut result = String::new();
    while let Some(element) = elements.next_async().await {
        match element {
            Ok(element) => {
                result += &JsonSerializer::serialize(&element).unwrap();
                result.push(';');
            }
            Err(error) => {
                assert!(elements.next_async().await.is_none(), "it ends after an error");
                return result + &error.message();
            }
        }
    }
    assert!(elements.next_async().await.is_none());
    result + "END"
}

fn read<T: DeserializeOwned>(
    stream: Pieces,
    top_level_values: bool,
    options: &JsonSerializerOptions,
) -> DeserializeAsyncEnumerable<'static, T> {
    if top_level_values {
        JsonSerializer::deserialize_async_enumerable_top_level_values(stream, options)
    } else {
        JsonSerializer::deserialize_async_enumerable_with_options(stream, options)
    }
}

/// Checks that the result doesn't depend on the pieces and the buffer.
async fn check<T: DeserializeOwned + Serialize>(
    json: impl AsRef<[u8]>,
    top_level_values: bool,
    options: &JsonSerializerOptions,
    expected: &str,
) {
    let json = json.as_ref();
    for size in [1, 2, 3, 7, 100_000] {
        for buffer in [1, 5, 16 * 1024] {
            let options = JsonSerializerOptions { default_buffer_size: buffer, ..options.clone() };
            let stream = Pieces { waits: size == 2, ..Pieces::new(json, size) };
            let result = collect(read::<T>(stream, top_level_values, &options)).await;
            assert_eq!(result, expected, "{:?} {size} {buffer}", String::from_utf8_lossy(json));
        }
    }
}

const INT: &str = "The JSON value could not be converted to System.Int32.";

#[tokio::test]
async fn arrays_like_dotnet() {
    let strict = JsonSerializerOptions::new();
    let no_tokens = "The input does not contain any JSON tokens. Expected the input to start with a valid JSON token, \
                     when isFinalBlock is true.";
    let list = "The JSON value could not be converted to alloc::vec::Vec<i32>.";
    let open = "Expected depth to be zero at the end of the JSON payload. There is an open JSON object or array that \
                should be closed.";
    for (json, expected) in [
        ("[1,2]", "1;2;END".to_owned()),
        (" [ ] ", "END".to_owned()),
        ("null", "END".to_owned()),
        ("\u{feff}[1]", "1;END".to_owned()),
        ("\u{feff}[1,x]", "1;'x' is an invalid start of a value. Path: $[1] | LineNumber: 0 | BytePositionInLine: 3.".to_owned()),
        ("", format!("{no_tokens} Path: $ | LineNumber: 0 | BytePositionInLine: 0.")),
        ("  ", format!("{no_tokens} Path: $ | LineNumber: 0 | BytePositionInLine: 2.")),
        ("{}", format!("{list} Path: $ | LineNumber: 0 | BytePositionInLine: 1.")),
        ("5", format!("{list} Path: $ | LineNumber: 0 | BytePositionInLine: 1.")),
        ("\"x\"", format!("{list} Path: $ | LineNumber: 0 | BytePositionInLine: 3.")),
        ("[1 2]", "1;'2' is invalid after a value. Expected either ',', '}', or ']'. Path: $[1] | LineNumber: 0 | BytePositionInLine: 3.".to_owned()),
        ("[1,,2]", "1;',' is an invalid start of a value. Path: $[1] | LineNumber: 0 | BytePositionInLine: 3.".to_owned()),
        // .NET calls the last digit an invalid end of a number.
        ("[1,2", format!("1;{open} Path: $[1] | LineNumber: 0 | BytePositionInLine: 4.")),
        ("[1,", "1;Expected start of a property name or value, but instead reached end of data. Path: $[1] | LineNumber: 0 | BytePositionInLine: 2.".to_owned()),
        ("[", format!("{open} Path: $[0] | LineNumber: 0 | BytePositionInLine: 1.")),
        ("[1,2,]", "1;2;The JSON array contains a trailing comma at the end which is not supported in this mode. Change the reader options. Path: $[2] | LineNumber: 0 | BytePositionInLine: 5.".to_owned()),
        ("[1,2] x", "1;2;'x' is invalid after a single JSON value. Expected end of data. Path: $ | LineNumber: 0 | BytePositionInLine: 6.".to_owned()),
        ("[1,2] [3]", "1;2;'[' is invalid after a single JSON value. Expected end of data. Path: $ | LineNumber: 0 | BytePositionInLine: 6.".to_owned()),
        ("[1,\n2,\n \"x\",4]", format!("1;2;{INT} Path: $[2] | LineNumber: 2 | BytePositionInLine: 4.")),
        ("[1}", "1;'}' is invalid without a matching open. Path: $[1] | LineNumber: 0 | BytePositionInLine: 2.".to_owned()),
        ("[1,-]", "1;']' is invalid within a number, immediately after a sign character ('+' or '-'). Expected a digit ('0'-'9'). Path: $[1] | LineNumber: 0 | BytePositionInLine: 4.".to_owned()),
        ("[1/2]", "1;'/' is invalid after a value. Expected either ',', '}', or ']'. Path: $[1] | LineNumber: 0 | BytePositionInLine: 2.".to_owned()),
        ("[x]", "'x' is an invalid start of a value. Path: $[0] | LineNumber: 0 | BytePositionInLine: 1.".to_owned()),
        ("[1,99999999999]", format!("1;{INT} Path: $[1] | LineNumber: 0 | BytePositionInLine: 14.")),
    ] {
        check::<i32>(json, false, &strict, &expected).await;
    }
    check::<Vec<i32>>("[[1],[2,3]]", false, &strict, "[1];[2,3];END").await;
    check::<Option<Vec<i32>>>("[[1],null]", false, &strict, "[1];null;END").await;
    let expected = format!("[1];{INT} Path: $[1][1] | LineNumber: 0 | BytePositionInLine: 11.");
    check::<Vec<i32>>("[[1],[2,\"x\"]]", false, &strict, &expected).await;
}

#[tokio::test]
async fn comments_and_trailing_commas() {
    for (json, expected) in [
        ("[1,/*,*/2,]//x", "1;2;END"),
        ("[1/*a*/,//b\n2]", "1;2;END"),
        ("/***/[/*]*/1 , // ]\r\n ]/**//*x*/ ", "1;END"),
        (
            "//a\n[1]/*x",
            "1;Expected end of comment, but instead reached end of data. Path: $ | LineNumber: 1 | BytePositionInLine: 3.",
        ),
        ("[1,,]", "1;',' is an invalid start of a value. Path: $[1] | LineNumber: 0 | BytePositionInLine: 3."),
        ("[1,/x]", "1;'/' is an invalid start of a value. Path: $[1] | LineNumber: 0 | BytePositionInLine: 3."),
    ] {
        check::<i32>(json, false, &lenient(), expected).await;
    }
    check::<Vec<i32>>("[1,]//x\n[2]/*y*/", true, &lenient(), "[1];[2];END").await;
    check::<BTreeMap<String, String>>(
        r#"[{"a":"]//\"\\"/*}*/,},{"b\\":"é/*"}]"#,
        false,
        &JsonSerializerOptions { ..lenient() },
        r#"{"a":"]//\u0022\\"};{"b\\":"\u00E9/*"};END"#,
    )
    .await;
}

/// However the bytes come, the comments around the values are checked.
#[tokio::test]
async fn comments_are_checked() {
    let separator = "Found invalid line or paragraph separator character while reading a comment.";
    let at = |path, byte| format!("{separator} Path: {path} | LineNumber: 0 | BytePositionInLine: {byte}.");
    check::<i32>("//a\u{2028}b\n[1]", false, &lenient(), &at("$", 0)).await;
    check::<i32>("[//a\u{2028}b\n1]", false, &lenient(), &at("$[0]", 1)).await;
    check::<i32>("[1] //a\u{2029}b\n", false, &lenient(), &format!("1;{}", at("$", 4))).await;
    check::<i32>("1 //a\u{2029}b\n", true, &lenient(), &format!("1;{}", at("$[1]", 2))).await;
    let utf8 = "The JSON text is not valid UTF-8. Path: $[0] | LineNumber: 0 | BytePositionInLine: 4.";
    check::<i32>(b"[/* \xff */ 1]", false, &lenient(), utf8).await;
}

#[tokio::test]
async fn huge_buffer_size() {
    let options = small(usize::MAX);
    let mut stream = MemoryStream::from(&b"[1]"[..]);
    let numbers = JsonSerializer::deserialize_async_with_options::<Vec<i32>>(&mut stream, &options).await;
    assert_eq!(numbers.unwrap(), [1]);
    let elements = read::<i32>(Pieces::new("[1]", 9), false, &options);
    assert_eq!(collect(elements).await, "1;END");
}

#[tokio::test]
async fn top_level_values_like_dotnet() {
    let strict = JsonSerializerOptions::new();
    for (json, expected) in [
        ("1 2\n3", "1;2;3;END".to_owned()),
        ("", "END".to_owned()),
        (" \n ", "END".to_owned()),
        ("\u{feff}1 2", "1;2;END".to_owned()),
        ("1,2", "1;',' is an invalid start of a value. Path: $[1] | LineNumber: 0 | BytePositionInLine: 1.".to_owned()),
        ("1\n\"x\"\n3", format!("1;{INT} Path: $[1] | LineNumber: 1 | BytePositionInLine: 3.")),
        ("1 x", "1;'x' is an invalid start of a value. Path: $[1] | LineNumber: 0 | BytePositionInLine: 2.".to_owned()),
    ] {
        check::<i32>(json, true, &strict, &expected).await;
    }
    check::<bool>("truefalse true", true, &strict, "true;false;true;END").await;
    check::<String>("\"a\"\"b\"", true, &strict, "\"a\";\"b\";END").await;
    check::<Vec<i32>>("[1][2]", true, &strict, "[1];[2];END").await;
    let expected = format!("[1];{INT} Path: $[1][1] | LineNumber: 1 | BytePositionInLine: 6.");
    check::<Vec<i32>>("[1]\n[2,\"x\"]", true, &strict, &expected).await;
}

#[tokio::test]
async fn invalid_utf8() {
    let strict = JsonSerializerOptions::new();
    let error = |index, byte| {
        format!("The JSON text is not valid UTF-8. Path: $[{index}] | LineNumber: 0 | BytePositionInLine: {byte}.")
    };
    check::<String>(b"[\"a\",\"\xff\"]", false, &strict, &format!("\"a\";{}", error(1, 6))).await;
    check::<String>(b"[\"a\",\"\xc3", false, &strict, &format!("\"a\";{}", error(1, 6))).await;
    check::<i32>(b"[1,2\xff]", false, &strict, &format!("1;{}", error(1, 4))).await;
    check::<i32>(b"1 2\xff", true, &strict, &format!("1;{}", error(1, 3))).await;
    let end = "1;The JSON text is not valid UTF-8. Path: $ | LineNumber: 0 | BytePositionInLine: 3.";
    check::<i32>(b"[1]\xff", false, &strict, end).await;
}

#[tokio::test]
async fn depth_counts_the_array() {
    let options = JsonSerializerOptions { max_depth: 2, ..Default::default() };
    let message = "The maximum configured depth of 2 has been exceeded. Cannot read next JSON array.";
    check::<serde_json::Value>("[[1]]", false, &options, "[1];END").await;
    let expected = format!("{message} Path: $[0][0] | LineNumber: 0 | BytePositionInLine: 2.");
    check::<serde_json::Value>("[[[1]]]", false, &options, &expected).await;
    check::<serde_json::Value>("[[1]]", true, &options, "[[1]];END").await;
    let expected = format!("{message} Path: $[0][0][0] | LineNumber: 0 | BytePositionInLine: 2.");
    check::<serde_json::Value>("[[[1]]]", true, &options, &expected).await;
    // Found before the value is whole.
    let stream = Pieces { hangs: true, ..Pieces::new("[[[", 1) };
    assert!(collect(read::<serde_json::Value>(stream, false, &options)).await.starts_with(message));
}

/// Any cut of any prefix of a text gives the same as reading it whole.
#[tokio::test]
async fn prefixes_and_garbage() {
    let text = r#"[ {"a":[1,{"b":"x\"y\\"}],"é":null} , 12.5e3,"\u00e9" ,true ]"#;
    for end in 0..=text.len() {
        for change in [None, Some(b'"'), Some(b']'), Some(b','), Some(b'\\'), Some(b'/'), Some(b'1')] {
            let mut json = text.as_bytes()[..end].to_vec();
            json.extend(change);
            for top_level_values in [false, true] {
                let whole =
                    collect(read::<serde_json::Value>(Pieces::new(&json, 1000), top_level_values, &small(500))).await;
                for (size, buffer) in [(1, 1), (3, 4)] {
                    let stream = Pieces::new(&json, size);
                    let result = collect(read::<serde_json::Value>(stream, top_level_values, &small(buffer))).await;
                    assert_eq!(result, whole, "{}", String::from_utf8_lossy(&json));
                }
                if !top_level_values {
                    let is_valid = JsonSerializer::deserialize_utf8_bytes_with_options::<Vec<serde_json::Value>>(
                        &json,
                        &lenient(),
                    );
                    assert_eq!(is_valid.is_ok(), whole.ends_with("END"), "{}", String::from_utf8_lossy(&json));
                }
            }
        }
    }
}

#[tokio::test]
async fn elements_come_before_the_stream_ends() {
    let stream = Pieces { hangs: true, ..Pieces::waiting("[1,2,3", 2) };
    let mut elements = JsonSerializer::deserialize_async_enumerable::<i32>(stream);
    assert_eq!(elements.next_async().await.unwrap().unwrap(), 1);
    assert_eq!(elements.next_async().await.unwrap().unwrap(), 2);
    // 3 may be the start of 31.
    assert!(tokio::time::timeout(Duration::from_millis(20), elements.next_async()).await.is_err());
}

#[tokio::test]
async fn cancellation() {
    let cts = CancellationTokenSource::new();
    let stream = Pieces { hangs: true, ..Pieces::new("[1,2,", 100) };
    let mut elements = JsonSerializer::deserialize_async_enumerable::<i32>(stream).with_token(&cts.token());
    assert_eq!(elements.next_async().await.unwrap().unwrap(), 1);
    assert_eq!(elements.next_async().await.unwrap().unwrap(), 2);
    let cancel = async {
        tokio::time::sleep(Duration::from_millis(20)).await;
        cts.cancel();
    };
    let (next, ()) = tokio::join!(elements.next_async(), cancel);
    assert_eq!(next.unwrap().unwrap_err().kind(), &ExceptionKind::TaskCanceledException);
    assert!(elements.next_async().await.is_none());

    let canceled = CancellationToken::new(true);
    let mut elements = JsonSerializer::deserialize_async_enumerable::<i32>(MemoryStream::new()).with_token(&canceled);
    assert_eq!(elements.next_async().await.unwrap().unwrap_err().kind(), &ExceptionKind::TaskCanceledException);

    let mut stream = Pieces { hangs: true, ..Pieces::new("[1", 1) };
    let read = JsonSerializer::deserialize_async::<Vec<i32>>(&mut stream).with_token(&cts.token());
    assert_eq!(read.await.unwrap_err().kind(), &ExceptionKind::TaskCanceledException);
    let mut stream = MemoryStream::new();
    let write = JsonSerializer::serialize_async(&mut stream, &1).with_token(&canceled);
    assert_eq!(write.await.unwrap_err().kind(), &ExceptionKind::TaskCanceledException);
    assert_eq!(stream.to_array(), b"");

    // A source that never waits can be canceled too.
    let cts = CancellationTokenSource::new();
    let source = cts.clone();
    let endless = AsyncEnumerable::range(0, i32::MAX as usize).select(move |n| {
        if n == 100_000 {
            source.cancel();
        }
        n
    });
    let write = JsonSerializer::serialize_async_enumerable(&mut stream, endless).with_token(&cts.token());
    assert_eq!(write.await.unwrap_err().kind(), &ExceptionKind::TaskCanceledException);
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Item {
    item_id: u32,
    display_name: Option<String>,
    tags: Vec<String>,
}

fn items(count: u32) -> Vec<Item> {
    let item = |i: u32| Item {
        item_id: i,
        display_name: (i % 3 != 0).then(|| format!("Näme {i}\n")),
        tags: vec!["x".repeat(i as usize % 50); 2],
    };
    (0..count).map(item).collect()
}

#[tokio::test]
async fn round_trips() {
    let items = items(3000);
    for options in [
        JsonSerializerOptions::web(),
        JsonSerializerOptions { write_indented: true, default_buffer_size: 100, ..JsonSerializerOptions::web() },
    ] {
        let text = JsonSerializer::serialize_with_options(&items, &options).unwrap();

        let mut whole = MemoryStream::new();
        JsonSerializer::serialize_async_with_options(&mut whole, &items, &options).await.unwrap();
        assert!(whole.to_array() == text.as_bytes());
        let mut pieces = Pieces::new("", 1);
        let source = items.clone().to_async_enumerable();
        JsonSerializer::serialize_async_enumerable_with_options(&mut pieces, source, &options).await.unwrap();
        assert!(pieces.written.concat() == text);
        assert!(pieces.written.len() > 10);

        whole.set_position(0).unwrap();
        let read: Vec<Item> = JsonSerializer::deserialize_async_with_options(&mut whole, &options).await.unwrap();
        assert!(read == items);
        let read =
            JsonSerializer::deserialize_async_enumerable_with_options::<Item>(Pieces::waiting(&text, 777), &options);
        assert!(read.try_to_array_async().await.unwrap() == items);
    }
}

#[tokio::test]
async fn one_shot_reading() {
    let mut stream = Pieces::waiting("\u{feff}\n[1,\"x\"]", 1);
    let error = JsonSerializer::deserialize_async::<Vec<i32>>(&mut stream).await.unwrap_err();
    assert_eq!(error.message(), format!("{INT} Path: $[1] | LineNumber: 1 | BytePositionInLine: 6."));
    let mut stream: Box<dyn Stream> = Box::new(MemoryStream::from(&b"[1]"[..]));
    assert_eq!(JsonSerializer::deserialize_async::<Vec<i32>>(&mut *stream).await.unwrap(), [1]);
    let mut stream = MemoryStream::new();
    let error = JsonSerializer::deserialize_async::<i32>(&mut stream).await.unwrap_err();
    assert_eq!((error.path(), error.line_number()), (Some("$"), Some(0)));
}

/// What .NET 10 writes for the same `IAsyncEnumerable<int>`.
#[tokio::test]
async fn writes_what_there_is_before_waiting() {
    fn numbers() -> impl IAsyncEnumerable<Item = i32> + Send {
        async_enumerable(async |mut y| {
            y.yield_return(1).await;
            y.yield_return(2).await;
            tokio::time::sleep(Duration::from_millis(5)).await;
            y.yield_return(3).await;
            tokio::time::sleep(Duration::from_millis(5)).await;
        })
    }
    let mut stream = Pieces::new("", 1);
    JsonSerializer::serialize_async_enumerable(&mut stream, numbers()).await.unwrap();
    assert_eq!(stream.written, ["[1,2", ",3", "]"]);
    let mut options = JsonSerializerOptions { write_indented: true, new_line: "\n", ..Default::default() };
    let mut stream = Pieces::new("", 1);
    JsonSerializer::serialize_async_enumerable_with_options(&mut stream, numbers(), &options).await.unwrap();
    assert_eq!(stream.written, ["[\n  1,\n  2", ",\n  3", "\n]"]);
    let mut stream = Pieces::new("", 1);
    let empty = AsyncEnumerable::empty::<i32>();
    JsonSerializer::serialize_async_enumerable_with_options(&mut stream, empty, &options).await.unwrap();
    assert_eq!(stream.written, ["[]"]);

    options.default_buffer_size = 0;
    let write = JsonSerializer::serialize_async_enumerable_with_options(&mut stream, numbers(), &options);
    assert_eq!(write.await.unwrap_err().kind(), &ExceptionKind::ArgumentOutOfRangeException);
    let mut read = JsonSerializer::deserialize_async_enumerable_with_options::<i32>(&mut stream, &options);
    assert!(read.next_async().await.unwrap().is_err());
    assert!(read.next_async().await.is_none());
}

#[tokio::test]
async fn writing_errors() {
    let failing = try_async_enumerable(async |mut y| {
        y.yield_return(1).await;
        tokio::time::sleep(Duration::from_millis(5)).await;
        Err(Exception::invalid_operation("boom"))
    });
    let mut stream = Pieces::new("", 1);
    let error = JsonSerializer::try_serialize_async_enumerable(&mut stream, failing).await.unwrap_err();
    assert_eq!(error.message(), "boom");
    assert_eq!(stream.written, ["[1"]);

    let error = JsonSerializer::serialize_async(&mut stream, &f64::NAN).await.unwrap_err();
    assert_eq!(error.kind(), &ExceptionKind::ArgumentException);
    // The array counts for the depth.
    let options = JsonSerializerOptions { max_depth: 1, ..Default::default() };
    let values = vec![[1]].to_async_enumerable();
    let error = JsonSerializer::serialize_async_enumerable_with_options(&mut stream, values, &options).await;
    assert_eq!(error.unwrap_err().kind(), &ExceptionKind::JsonException);

    let mut read_only = MemoryStream::from_buffer_writable(vec![], false);
    let error = JsonSerializer::serialize_async(&mut read_only, &1).await.unwrap_err();
    assert_eq!(error.kind(), &ExceptionKind::NotSupportedException);
}

#[test]
fn futures_can_move_between_threads() {
    fn is_send<T: Send>(_: T) {}
    let mut stream = MemoryStream::new();
    // The value itself needs neither `Send` nor `Sync`.
    is_send(JsonSerializer::serialize_async(&mut stream, &std::cell::Cell::new(1)));
    is_send(JsonSerializer::deserialize_async::<std::cell::Cell<i32>>(&mut stream));
    is_send(JsonSerializer::deserialize_async_enumerable::<i32>(&mut stream));
}
