//! The asynchronous members, against the real file system and against a
//! stream that suspends on every operation.

use rustnet_io::*;
use rustnet_system::{Encoding, ExceptionKind, IAsyncDisposable, IDisposable, Result, using_async};
use rustnet_threading::{CancellationToken, CancellationTokenSource, Task};
use std::future::Future;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::pin::pin;
use std::task::{Context, Waker};
use std::time::Duration;

/// A temporary directory removed when dropped.
struct Sandbox(String);

impl Sandbox {
    fn new() -> Sandbox {
        Sandbox(Directory::create_temp_subdirectory(Some("rustnet-io-async-")).unwrap().full_name().to_owned())
    }

    fn path(&self, relative: &str) -> String {
        Path::combine(&self.0, relative)
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Polls `future` once and drops it, as a lost `select` branch does. (A very
/// fast blocking thread may have finished by then.)
fn abandon<F: Future>(future: F) {
    let _ = pin!(future).poll(&mut Context::from_waker(Waker::noop()));
}

fn canceled() -> CancellationToken {
    CancellationToken::new(true)
}

/// A memory stream whose asynchronous members suspend before they work, and
/// transfer at most `max` bytes per read.
struct Slow {
    inner: MemoryStream,
    max: usize,
}

impl Slow {
    fn new(bytes: &[u8], max: usize) -> Slow {
        Slow { inner: MemoryStream::from(bytes), max }
    }
}

impl Read for Slow {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = buf.len().min(self.max);
        self.inner.read(&mut buf[..n])
    }
}
impl Write for Slow {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.inner.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
impl Seek for Slow {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.inner.seek(pos)
    }
}
impl IDisposable for Slow {
    fn dispose(&mut self) {
        self.inner.dispose();
    }
}
impl Stream for Slow {
    fn can_read(&self) -> bool {
        self.inner.can_read()
    }
    fn can_write(&self) -> bool {
        self.inner.can_write()
    }
    fn can_seek(&self) -> bool {
        self.inner.can_seek()
    }
    fn length(&self) -> Result<u64> {
        self.inner.length()
    }
    fn position(&self) -> Result<u64> {
        self.inner.position()
    }
    fn set_length(&mut self, value: u64) -> Result<()> {
        self.inner.set_length(value)
    }
    fn read_async<'a>(&'a mut self, buffer: &'a mut [u8]) -> IoFuture<'a, usize> {
        IoFuture::new(async move {
            Task::yield_().await;
            Ok(self.read(buffer)?)
        })
    }
    fn write_async<'a>(&'a mut self, buffer: &'a [u8]) -> IoFuture<'a, ()> {
        IoFuture::new(async move {
            Task::yield_().await;
            Ok(self.write_all(buffer)?)
        })
    }
    fn flush_async(&mut self) -> IoFuture<'_, ()> {
        IoFuture::new(async move {
            Task::yield_().await;
            Ok(())
        })
    }
}

#[test]
fn types_can_cross_threads() {
    fn send<T: Send>() {}
    fn sync<T: Sync>() {}
    send::<FileStream>();
    sync::<FileStream>();
    send::<StreamReader<FileStream>>();
    sync::<StreamWriter<FileStream>>();
    send::<BufferedStream<Box<dyn Stream>>>();
    send::<IoFuture<'static, Vec<u8>>>();
    send::<ReadLinesAsync>();
    sync::<ReadLinesAsync>();
}

#[tokio::test]
async fn file_text_round_trips() -> Result<()> {
    let sb = Sandbox::new();
    let p = sb.path("t.txt");
    for encoding in [Encoding::DEFAULT, Encoding::UTF8, Encoding::UNICODE, Encoding::UTF32, Encoding::LATIN1] {
        let q = sb.path("sync.txt");
        File::write_all_text_async_with_encoding(&p, "héllo", encoding).await?;
        File::append_all_text_async_with_encoding(&p, "wörld", encoding).await?;
        File::append_all_lines_async_with_encoding(&p, ["", "x"], encoding).await?;
        File::write_all_text_with_encoding(&q, "héllo", encoding)?;
        File::append_all_text_with_encoding(&q, "wörld", encoding)?;
        File::append_all_lines_with_encoding(&q, ["", "x"], encoding)?;
        assert_eq!(File::read_all_bytes_async(&p).await?, File::read_all_bytes(&q)?);
        assert_eq!(
            File::read_all_text_async_with_encoding(&p, encoding).await?,
            File::read_all_text_with_encoding(&q, encoding)?
        );
        assert_eq!(File::read_all_lines_async_with_encoding(&p, encoding).await?, ["héllowörld", "x"]);
        File::delete(&p)?;

        // Appending to a missing file writes the preamble.
        File::append_all_text_async_with_encoding(&p, "", encoding).await?;
        assert_eq!(File::read_all_bytes(&p)?, encoding.get_preamble());
        let borrowed = vec!["a".to_owned(), "b".to_owned()];
        File::write_all_lines_async_with_encoding(&p, &borrowed, encoding).await?;
        File::write_all_lines_with_encoding(&q, &borrowed, encoding)?;
        assert_eq!(File::read_all_bytes(&p)?, File::read_all_bytes(&q)?);
    }
    File::write_all_bytes_async(&p, [1, 2]).await?;
    File::append_all_bytes_async(&p, vec![3]).await?;
    assert_eq!(File::read_all_bytes_async(&p).await?, [1, 2, 3]);
    Ok(())
}

#[tokio::test]
async fn cancelable_file_operations() -> Result<()> {
    let sb = Sandbox::new();
    let p = sb.path("big.bin");
    let cts = CancellationTokenSource::new();
    let token = cts.token();
    // More than two chunks, and exactly two.
    for len in [0, 1, 2 << 20, (2 << 20) + 5] {
        let data: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
        File::write_all_bytes_async_with_token(&p, data.clone(), &token).await?;
        assert!(File::read_all_bytes_async_with_token(&p, &token).await? == data);
    }

    let len = File::read_all_bytes(&p)?.len();
    let e = File::write_all_text_async_with_token(&p, "x", &canceled()).await.unwrap_err();
    assert_eq!(e.kind(), &ExceptionKind::TaskCanceledException);
    assert_eq!(File::read_all_bytes(&p)?.len(), len, "a canceled write must not truncate the file");
    assert!(File::write_all_lines_async_with_token(&p, ["x"], &canceled()).is_canceled());
    assert!(File::read_all_text_async_with_token(&p, &canceled()).is_canceled());
    assert!(File::read_all_lines_async_with_token(&p, &canceled()).is_canceled());
    Ok(())
}

#[tokio::test]
async fn file_errors_are_in_the_task() {
    let sb = Sandbox::new();
    let missing = sb.path("missing.txt");
    let e = File::read_all_text_async(&missing).await.unwrap_err();
    assert_eq!(e.kind(), &ExceptionKind::FileNotFoundException);
    let e = File::read_all_bytes_async("").await.unwrap_err();
    assert_eq!(e.kind(), &ExceptionKind::ArgumentException);
    let e = File::write_all_text_async(&sb.path("no/dir.txt"), "x").await.unwrap_err();
    assert_eq!(e.kind(), &ExceptionKind::DirectoryNotFoundException);
    assert_eq!(File::read_lines_async(&missing).unwrap_err().kind(), &ExceptionKind::FileNotFoundException);
}

#[test]
fn works_without_a_runtime() -> Result<()> {
    let sb = Sandbox::new();
    let p = sb.path("t.txt");
    File::write_all_text_async(&p, "pool").result()?;
    assert_eq!(File::read_all_text_async(&p).result()?, "pool");
    Ok(())
}

#[tokio::test]
async fn read_lines_async_matches_read_lines() -> Result<()> {
    let sb = Sandbox::new();
    let p = sb.path("lines.txt");
    let mut text = String::new();
    for i in 0..20_000 {
        text.push_str(&"é".repeat(i % 40));
        text.push_str(["\n", "\r\n", "\r"][i % 3]);
    }
    text.push_str("last");
    File::write_all_text(&p, &text)?;
    let expected = File::read_all_lines(&p)?;
    let mut lines = File::read_lines_async(&p)?;
    let mut actual = Vec::new();
    while let Some(line) = lines.next_line_async().await? {
        actual.push(line);
    }
    assert!(actual == expected);
    assert_eq!(lines.next_line_async().await?, None);

    let cts = CancellationTokenSource::new();
    let mut lines = File::read_lines_async_with_token(&p, &cts.token())?;
    assert_eq!(lines.next_line_async().await?.as_deref(), Some(""));
    cts.cancel();
    assert_eq!(lines.next_line_async().await.unwrap_err().kind(), &ExceptionKind::TaskCanceledException);
    assert_eq!(lines.next_line_async().await?, None);
    Ok(())
}

/// A small deterministic generator (xorshift).
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

/// Runs the same random operations on `stream` asynchronously (mixed with
/// synchronous and, with `drop_some`, abandoned reads) and on a `MemoryStream`.
async fn compare_with_memory(stream: &mut dyn Stream, seed: u64, sizes: usize, drop_some: bool) -> Result<()> {
    let mut rng = Rng(seed);
    let mut model = MemoryStream::new();
    for step in 0..400 {
        let len = rng.below(sizes);
        match rng.below(8) {
            0..=2 => {
                let data: Vec<u8> = (0..len).map(|i| (i + step) as u8).collect();
                stream.write_async(&data).await?;
                model.write_all(&data)?;
            }
            3 | 4 => {
                let (mut a, mut b) = (vec![0; len], vec![0; len]);
                if drop_some {
                    // Whether it finished at once or not, put the position back.
                    let before = stream.position()?;
                    let _ = pin!(stream.read_async(&mut a)).poll(&mut Context::from_waker(Waker::noop()));
                    stream.set_position(before)?;
                }
                let n = stream.read_at_least_async(&mut a, len, false).await?;
                let m = model.read_at_least(&mut b, len, false)?;
                assert_eq!(n, m, "step {step}");
                assert!(a == b, "step {step}");
            }
            5 => {
                let position = rng.below(model.length()? as usize + 10) as u64;
                stream.set_position(position)?;
                model.set_position(position)?;
            }
            6 => {
                stream.write_all(&[step as u8; 3])?;
                model.write_all(&[step as u8; 3])?;
                assert_eq!(stream.read_byte()?, model.read_byte()?);
            }
            _ => stream.flush_async().await?,
        }
        assert_eq!(stream.position()?, model.position()?, "step {step}");
        assert_eq!(stream.length()?, model.length()?, "step {step}");
    }
    stream.flush_async().await?;
    stream.set_position(0)?;
    let mut all = MemoryStream::new();
    stream.copy_to_async(&mut all).await?;
    assert!(all.to_array() == model.to_array());
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn file_stream_behaves_like_memory() -> Result<()> {
    let sb = Sandbox::new();
    for (seed, buffer_size) in [(1, 0), (2, 16), (3, 4096), (4, 100_000)] {
        for drop_some in [false, true] {
            let p = sb.path(&format!("{seed}{drop_some}"));
            let options = FileStreamOptions::new(FileMode::Create, FileAccess::ReadWrite).with_buffer_size(buffer_size);
            let mut stream = FileStream::with_options(&p, &options)?;
            compare_with_memory(&mut stream, seed, 9000, drop_some).await?;
        }
    }
    Ok(())
}

#[tokio::test]
async fn buffered_stream_behaves_like_memory() -> Result<()> {
    let sb = Sandbox::new();
    for buffer_size in [1, 16, 4096] {
        let mut stream = BufferedStream::with_buffer_size(Slow::new(b"", 1000), buffer_size)?;
        compare_with_memory(&mut stream, 7, 5000, true).await?;
        let file = FileStream::new(&sb.path("b"), FileMode::Create)?;
        let mut stream = BufferedStream::with_buffer_size(file, buffer_size)?;
        compare_with_memory(&mut stream, 8, 5000, true).await?;
    }
    Ok(())
}

#[tokio::test]
async fn large_transfers() -> Result<()> {
    let sb = Sandbox::new();
    let p = sb.path("big");
    let data: Vec<u8> = (0..(5 << 20) + 123).map(|i: usize| (i % 253) as u8).collect();
    let mut stream = FileStream::new(&p, FileMode::Create)?;
    stream.write_async(b"head").await?;
    stream.write_async(&data).await?;
    stream.set_position(4)?;
    let mut back = vec![0; data.len()];
    stream.read_exactly_async(&mut back).await?;
    assert!(back == data);
    let e = stream.read_exactly_async(&mut back[..1]).await.unwrap_err();
    assert_eq!(e.kind(), &ExceptionKind::EndOfStreamException);
    let e = stream.read_at_least_async(&mut [0; 2], 3, true).await.unwrap_err();
    assert_eq!(e.kind(), &ExceptionKind::ArgumentOutOfRangeException);
    Ok(())
}

#[tokio::test]
async fn abandoned_write_finishes_in_the_background() -> Result<()> {
    let sb = Sandbox::new();
    let p = sb.path("w");
    let mut stream = FileStream::new(&p, FileMode::Create)?;
    abandon(stream.write_async(&[7; 10_000]));
    assert!(stream.can_seek() && stream.can_write());
    stream.length()?;
    stream.write_async(b"end").await?;
    assert_eq!(stream.position()?, 10_003);
    // A synchronous member waits too, even on a current-thread runtime.
    abandon(stream.write_async(&[8; 10_000]));
    stream.write_all(b"!")?;
    assert_eq!(stream.length()?, 20_004);
    abandon(stream.write_async(&[9; 10_000]));
    stream.dispose_async().await;
    assert_eq!(File::read_all_bytes(&p)?.len(), 30_004);
    assert_eq!(stream.write_async(b"x").await.unwrap_err().kind(), &ExceptionKind::ObjectDisposedException);

    let mut stream = FileStream::new(&p, FileMode::Create)?;
    abandon(stream.write_async(&[7; 10_000]));
    assert_eq!(stream.into_file()?.metadata()?.len(), 10_000);
    Ok(())
}

#[tokio::test]
async fn dropping_a_stream_in_flight_flushes_and_deletes() -> Result<()> {
    let sb = Sandbox::new();
    let p = sb.path("d");
    let options = FileStreamOptions::new(FileMode::Create, FileAccess::ReadWrite)
        .with_options(FileOptions::DELETE_ON_CLOSE | FileOptions::ASYNCHRONOUS);
    let mut stream = FileStream::with_options(&p, &options)?;
    assert!(stream.is_async());
    abandon(stream.write_async(&[1; 10_000]));
    drop(stream);
    for _ in 0..500 {
        if !File::exists(&p) {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the file was not deleted");
}

/// A pipe blocks its reader, which no regular file does.
#[cfg(unix)]
#[tokio::test]
async fn canceled_pipe_read_loses_no_data() -> Result<()> {
    let sb = Sandbox::new();
    let p = sb.path("fifo");
    assert!(std::process::Command::new("mkfifo").arg(&p).status()?.success());
    // Read/write access, so that opening does not wait for the other end.
    let mut reader = FileStream::with_access(&p, FileMode::Open, FileAccess::ReadWrite)?;
    let mut writer = std::fs::OpenOptions::new().write(true).open(&p)?;
    assert!(!reader.can_seek());

    let mut buffer = [0; 16];
    let cts = CancellationTokenSource::with_delay(Duration::from_millis(50))?;
    let e = reader.read_async_with_token(&mut buffer, &cts.token()).await.unwrap_err();
    assert_eq!(e.kind(), &ExceptionKind::TaskCanceledException);
    writer.write_all(b"hello\nrest")?;
    assert_eq!(reader.read_async(&mut buffer[..3]).await?, 3);
    assert_eq!(&buffer[..3], b"hel");

    let mut lines = StreamReader::new(reader);
    assert_eq!(lines.read_line_async().await?.as_deref(), Some("lo"));
    // Give up on an unfinished line, twice; nothing of it is lost.
    for _ in 0..2 {
        let line = tokio::time::timeout(Duration::from_millis(30), lines.read_line_async()).await;
        assert!(line.is_err());
    }
    writer.write_all(b" of it\n")?;
    assert_eq!(lines.read_line_async().await?.as_deref(), Some("rest of it"));

    // Neither disposal nor dropping waits for a read that never ends.
    let mut reader = lines.into_inner();
    abandon(reader.read_async(&mut buffer));
    reader.dispose_async().await;
    writer.write_all(b"unblock the pool thread")?;
    Ok(())
}

#[tokio::test]
async fn unsupported_and_closed_streams() -> Result<()> {
    let sb = Sandbox::new();
    let p = sb.path("x");
    File::write_all_text(&p, "abc")?;
    let mut stream = File::open_read(&p)?;
    assert_eq!(stream.write_async(b"x").await.unwrap_err().kind(), &ExceptionKind::NotSupportedException);
    let mut target = File::open_write(&sb.path("y"))?;
    assert_eq!(target.read_async(&mut [0; 1]).await.unwrap_err().kind(), &ExceptionKind::NotSupportedException);
    let e = target.copy_to_async(&mut MemoryStream::new()).await.unwrap_err();
    assert_eq!(e.message(), "Stream does not support reading.");
    let mut read_only = MemoryStream::from_buffer_writable(vec![0; 9], false);
    assert_eq!(stream.copy_to_async(&mut read_only).await.unwrap_err().message(), "Stream does not support writing.");
    let e = stream.copy_to_async_with_buffer_size(&mut NullStream, 0).await.unwrap_err();
    assert_eq!(e.kind(), &ExceptionKind::ArgumentOutOfRangeException);

    stream.dispose_async().await;
    stream.dispose_async().await;
    let e = stream.read_async(&mut [0; 1]).await.unwrap_err();
    assert_eq!(e.kind(), &ExceptionKind::ObjectDisposedException);
    assert_eq!(stream.flush_async().await.unwrap_err().kind(), &ExceptionKind::ObjectDisposedException);
    Ok(())
}

#[tokio::test]
async fn canceled_tokens_do_nothing() -> Result<()> {
    let token = canceled();
    let mut stream = MemoryStream::from(&b"abc"[..]);
    let mut buffer = [0; 3];
    assert!(stream.read_async_with_token(&mut buffer, &token).await.is_err());
    assert!(stream.read_exactly_async_with_token(&mut buffer, &token).await.is_err());
    assert!(stream.write_async_with_token(b"x", &token).await.is_err());
    assert!(stream.copy_to_async_with_token(&mut NullStream, &token).await.is_err());
    assert!(stream.flush_async_with_token(&token).await.is_err());
    assert_eq!(stream.position()?, 0);
    assert_eq!(stream.to_array(), b"abc");

    let mut reader = StreamReader::new(stream);
    assert!(reader.read_line_async_with_token(&token).await.is_err());
    assert!(reader.read_to_end_async_with_token(&token).await.is_err());
    assert_eq!(reader.read_to_end_async_with_token(&CancellationToken::none()).await?, "abc");
    let mut writer = StreamWriter::new(MemoryStream::new());
    assert!(writer.write_line_async_with_token("x", &token).await.is_err());
    assert!(writer.write_str_async_with_token("x", &token).await.is_err());
    assert!(writer.flush_async_with_token(&token).await.is_err());
    assert_eq!(writer.into_inner()?.to_array(), b"");
    Ok(())
}

#[tokio::test]
async fn reader_matches_the_synchronous_one() -> Result<()> {
    let texts = ["", "a", "\r", "\r\n", "a\r\nb\rc\n\nd", "é\r\n😀\r", &format!("{}\r\nx", "y".repeat(127))];
    for text in texts {
        for encoding in [Encoding::DEFAULT, Encoding::UTF8, Encoding::UNICODE, Encoding::UTF32] {
            let mut bytes = encoding.get_preamble().to_vec();
            bytes.extend(encoding.get_bytes(text));
            for max in [1, 3, 1000] {
                let new = || StreamReader::with_options(Slow::new(&bytes, max), encoding, true, 128);
                let expected: Vec<String> = new().lines().collect::<Result<_>>()?;
                let mut reader = new();
                let mut lines = Vec::new();
                while let Some(line) = reader.read_line_async().await? {
                    lines.push(line);
                }
                assert_eq!(lines, expected, "{text:?} {max}");
                assert_eq!(new().read_to_end_async().await?, text);

                let mut reader = new();
                let mut head = String::new();
                let n = reader.read_block_async(&mut head, 3).await?;
                assert_eq!(n, text.chars().count().min(3));
                assert_eq!(head + &reader.read_to_end_async().await?, text);
                // Synchronous and asynchronous reads share one position.
                let mut reader = new();
                let first = reader.read()?;
                let rest = reader.read_to_end_async().await?;
                assert_eq!(first.into_iter().chain(rest.chars()).collect::<String>(), text);
            }
        }
    }
    Ok(())
}

#[tokio::test]
async fn dropped_line_reads_lose_no_text() -> Result<()> {
    let text = "first line\r\nsecond\rthird\n\nlast";
    let mut reader = StreamReader::with_options(Slow::new(text.as_bytes(), 1), Encoding::UTF8, true, 128);
    let mut lines = Vec::new();
    for polls in (1..5).cycle() {
        let next = {
            let mut line = pin!(reader.read_line_async());
            let mut next = None;
            for _ in 0..polls {
                if let std::task::Poll::Ready(line) = line.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
                    next = Some(line?);
                    break;
                }
            }
            next
        };
        match next {
            Some(Some(line)) => lines.push(line),
            Some(None) => break,
            None => {}
        }
    }
    assert_eq!(lines, ["first line", "second", "third", "", "last"]);
    Ok(())
}

#[tokio::test]
async fn read_to_end_replaces_invalid_bytes() -> Result<()> {
    let sb = Sandbox::new();
    let p = sb.path("bad");
    let mut bytes = b"\xEF\xBB\xBFok \xFF ".to_vec();
    bytes.extend(vec![b'x'; 3 << 20]);
    bytes.push(0xC3);
    File::write_all_bytes(&p, &bytes)?;
    let expected = File::read_all_text(&p)?;
    assert!(File::open_text(&p)?.read_to_end_async().await? == expected);
    assert!(File::open_text(&p)?.read_to_end()? == expected);
    Ok(())
}

#[tokio::test]
async fn writer_matches_the_synchronous_one() -> Result<()> {
    let big = "é".repeat(3000);
    for encoding in [Encoding::DEFAULT, Encoding::UTF8, Encoding::UNICODE] {
        for auto_flush in [false, true] {
            let mut a = StreamWriter::with_options(Slow::new(b"", 9), encoding, 128);
            let mut b = StreamWriter::with_options(MemoryStream::new(), encoding, 128);
            a.set_auto_flush(auto_flush)?;
            a.set_new_line("|\r\n");
            b.set_new_line("|\r\n");
            for i in 0..100 {
                a.write_async(i).await?;
                a.write_line_async(format_args!("-{i:>4}")).await?;
                a.write_char_async('ß').await?;
                a.write_fmt_async(format_args!("{i}{i}")).await?;
                a.write_line_empty_async().await?;
                b.write(i)?;
                b.write_line(format_args!("-{i:>4}"))?;
                b.write_char('ß')?;
                write!(b, "{i}{i}")?;
                b.write_line_empty()?;
                if i % 25 == 0 {
                    a.write_str_async(&big).await?;
                    b.write_str(&big)?;
                }
            }
            if !auto_flush {
                AsyncTextWriter::flush_async(&mut a).await?;
            }
            assert!(a.base_stream()?.inner.to_array() == b.into_inner()?.to_array());
        }
    }
    let mut empty = StreamWriter::with_encoding(Slow::new(b"", 9), Encoding::UTF8);
    empty.flush_async().await?;
    assert_eq!(empty.base_stream()?.inner.to_array(), Encoding::UTF8.get_preamble());

    let mut text = StringWriter::new();
    text.write_async(1).await?;
    text.write_line_async("x").await?;
    assert_eq!(text.as_str(), format!("1x{NEW_LINE}"));
    Ok(())
}

#[tokio::test]
async fn failed_display_writes_nothing() -> Result<()> {
    struct Bad;
    impl std::fmt::Display for Bad {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("partial")?;
            Err(std::fmt::Error)
        }
    }
    let mut writer = StreamWriter::new(MemoryStream::new());
    assert_eq!(writer.write_line_async(Bad).await.unwrap_err().kind(), &ExceptionKind::FormatException);
    writer.dispose_async().await;
    assert_eq!(writer.write_async("x").await.unwrap_err().kind(), &ExceptionKind::ObjectDisposedException);
    assert_eq!(writer.write_line_empty_async().await.unwrap_err().kind(), &ExceptionKind::ObjectDisposedException);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn await_using_and_spawned_work() -> Result<()> {
    let sb = Sandbox::new();
    let p = sb.path("log.txt");
    let path = p.clone();
    // The futures are `Send`, so whole methods can run as tasks.
    let copied = Task::run(async move {
        using_async(File::create_text(&path)?, async |w| {
            for i in 0..5000 {
                write_line_async!(w, "{i}").await?;
            }
            write_async!(w, "{}", "").await?;
            Ok::<(), rustnet_system::Exception>(())
        })
        .await?;
        let mut source: Box<dyn Stream> = Box::new(File::open_read(&path)?);
        let mut copy = MemoryStream::new();
        source.copy_to_async(&mut copy).await?;
        Ok(copy)
    })
    .await?;
    assert_eq!(copied.to_array(), File::read_all_bytes(&p)?);
    assert_eq!(File::read_all_lines(&p)?.len(), 5000);

    let q = sb.path("bin");
    let mut binary = BinaryWriter::new(FileStream::new(&q, FileMode::Create)?);
    binary.write(7i32)?;
    binary.dispose_async().await;
    assert_eq!(File::read_all_bytes(&q)?, 7i32.to_le_bytes());
    Ok(())
}

/// The runtime an operation was started on may be gone before the stream is.
#[test]
fn runtime_shutdown_keeps_buffered_writes() -> Result<()> {
    let sb = Sandbox::new();
    let p = sb.path("s");
    let mut stream = FileStream::new(&p, FileMode::Create)?;
    let runtime = tokio::runtime::Builder::new_current_thread().build()?;
    runtime.block_on(async {
        stream.write_async(b"buffered").await.unwrap();
        abandon(stream.flush_async());
    });
    drop(runtime);
    // Finished, or dropped unstarted, which closes the stream after flushing.
    let _ = stream.flush();
    drop(stream);
    assert_eq!(File::read_all_text(&p)?, "buffered");
    Ok(())
}

#[tokio::test]
async fn abandoned_flush_is_not_written_twice() -> Result<()> {
    let sb = Sandbox::new();
    let p = sb.path("f");
    for end in 0..4 {
        let file = FileStream::new(&p, FileMode::Create)?;
        let mut stream = BufferedStream::with_buffer_size(file, 64 * 1024)?;
        stream.write_async(&[1; 10_000]).await?;
        abandon(stream.flush_async());
        assert_eq!(stream.position()?, 10_000);
        assert_eq!(stream.length()?, 10_000);
        match end {
            0 => drop(stream),
            1 => stream.dispose_async().await,
            2 => drop(stream.into_inner()?),
            _ => {
                stream.write_async(b"!").await?;
                stream.dispose();
                assert_eq!(File::read_all_bytes(&p)?.pop(), Some(b'!'));
                continue;
            }
        }
        assert_eq!(File::read_all_bytes(&p)?.len(), 10_000);
    }
    // A stream that had not started writing still gets everything.
    let mut slow = Slow::new(b"", 100);
    let mut stream = BufferedStream::new(&mut slow)?;
    stream.write_async(b"kept").await?;
    abandon(stream.flush_async());
    drop(stream);
    assert_eq!(slow.inner.to_array(), b"kept");
    Ok(())
}

#[tokio::test]
async fn positions_and_lengths_after_an_abandoned_flush() -> Result<()> {
    let mut stream = BufferedStream::new(Slow::new(&[5; 9000], 9000))?;
    stream.read_exactly_async(&mut [0; 4]).await?;
    abandon(stream.flush_async());
    assert_eq!(stream.position()?, 4);
    stream.read_exactly_async(&mut [0; 4]).await?;
    assert_eq!(stream.position()?, 8);

    let sb = Sandbox::new();
    let mut file = FileStream::new(&sb.path("f"), FileMode::Create)?;
    file.write_async(&[1; 100]).await?;
    abandon(file.flush_async());
    assert_eq!((file.position()?, file.length()?), (100, 100));
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn disposing_a_buffered_pipe_does_not_wait() -> Result<()> {
    let sb = Sandbox::new();
    let p = sb.path("fifo");
    assert!(std::process::Command::new("mkfifo").arg(&p).status()?.success());
    let open = || FileStream::with_access(&p, FileMode::Open, FileAccess::ReadWrite);
    let mut keep = std::fs::OpenOptions::new().read(true).write(true).open(&p)?;
    let mut stream = BufferedStream::new(open()?)?;
    abandon(stream.read_async(&mut [0; 4]));
    drop(stream);
    let mut stream = BufferedStream::new(open()?)?;
    abandon(stream.read_async(&mut [0; 4]));
    stream.dispose_async().await;
    // An abandoned write is waited for.
    let q = sb.path("fifo2");
    assert!(std::process::Command::new("mkfifo").arg(&q).status()?.success());
    let mut other = std::fs::OpenOptions::new().read(true).write(true).open(&q)?;
    let mut stream = FileStream::with_access(&q, FileMode::Open, FileAccess::ReadWrite)?;
    abandon(stream.write_async(&[7; 5000]));
    stream.dispose_async().await;
    let mut stream = BufferedStream::new(FileStream::with_access(&q, FileMode::Open, FileAccess::ReadWrite)?)?;
    stream.write_async(&[7; 100]).await?;
    abandon(stream.flush_async());
    stream.dispose_async().await;
    other.read_exact(&mut [0; 5100])?;
    // Unblock the pool threads, each of which takes up to 4096 bytes.
    keep.write_all(&[0; 8192])?;
    Ok(())
}

#[tokio::test]
async fn chained_tokens_all_cancel() -> Result<()> {
    for which in 0..3 {
        let sources = [(); 3].map(|()| CancellationTokenSource::new());
        let never = IoFuture::<()>::new(std::future::pending());
        let operation = sources.iter().fold(never, |f, s| f.with_token(&s.token()));
        sources[which].cancel_after(Duration::from_millis(5))?;
        assert_eq!(operation.await.unwrap_err().kind(), &ExceptionKind::TaskCanceledException);
    }
    Ok(())
}

/// Never ends and never waits.
struct Endless;

impl Read for Endless {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        buf.fill(b'x');
        Ok(buf.len().min(64))
    }
}
impl Write for Endless {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
impl Seek for Endless {
    fn seek(&mut self, _: SeekFrom) -> io::Result<u64> {
        Err(io::ErrorKind::Unsupported.into())
    }
}
impl IDisposable for Endless {
    fn dispose(&mut self) {}
}
impl Stream for Endless {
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
        Err(rustnet_system::Exception::not_supported("Endless"))
    }
    fn position(&self) -> Result<u64> {
        self.length()
    }
    fn set_length(&mut self, _: u64) -> Result<()> {
        self.length().map(drop)
    }
}

/// On one thread, so the timer needs the loops to yield.
#[tokio::test]
async fn loops_that_never_wait_can_be_canceled() -> Result<()> {
    let soon = || CancellationTokenSource::with_delay(Duration::from_millis(10));
    let cts = soon()?;
    assert!(Endless.copy_to_async_with_token(&mut NullStream, &cts.token()).await.is_err());
    let cts = soon()?;
    assert!(StreamReader::new(Endless).read_line_async_with_token(&cts.token()).await.is_err());
    let cts = soon()?;
    assert!(StreamReader::new(Endless).read_to_end_async_with_token(&cts.token()).await.is_err());
    Ok(())
}
