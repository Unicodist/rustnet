//! The asynchronous members of `System.IO.File`.

use crate::error::{self, Target};
use crate::file::{decode, read_options, write_options};
use crate::file_stream::{FileMode, FileStream, open_file};
use crate::text_reader::TryLine;
use crate::text_writer::NEW_LINE;
use crate::{File, StreamReader};
use rustnet_system::{Encoding, Exception, Result};
use rustnet_threading::{CancellationToken, Task, WhenCanceled};
use std::fmt;
use std::future::Future;
use std::io::{Read, Write};
use std::pin::Pin;
use std::sync::{Mutex, PoisonError};
use std::task::{Context, Poll, ready};

/// How much a cancelable operation transfers between checks of its token.
const CHUNK: usize = 1024 * 1024;

fn check(token: &CancellationToken) -> Result<()> {
    if token.is_cancellation_requested() { Err(Exception::task_canceled()) } else { Ok(()) }
}

/// Runs `operation` on a blocking thread, unless `token` is canceled first.
fn run<T, F>(token: &CancellationToken, operation: F) -> Task<T>
where
    T: Send + 'static,
    F: FnOnce(&CancellationToken) -> Result<T> + Send + 'static,
{
    if token.is_cancellation_requested() {
        return Task::from_canceled();
    }
    let token = token.clone();
    Task::run_blocking(move || {
        check(&token)?;
        operation(&token)
    })
}

fn read_all(path: &str, token: &CancellationToken) -> Result<Vec<u8>> {
    if !token.can_be_canceled() {
        return File::read_all_bytes(path);
    }
    let opened = open_file(path, &read_options())?;
    let hint = opened.file.metadata().map_or(0, |m| m.len());
    let mut bytes = Vec::with_capacity(usize::try_from(hint).unwrap_or(0));
    let mut file = opened.file.take(0);
    loop {
        check(token)?;
        file.set_limit(CHUNK as u64);
        let n = file.read_to_end(&mut bytes).map_err(|e| error::map(e, &opened.full_path, Target::File))?;
        if n < CHUNK {
            return Ok(bytes);
        }
    }
}

/// Writes `preamble` (unless appending to a file that has content) and `bytes`.
fn write_all(path: &str, mode: FileMode, preamble: &[u8], bytes: &[u8], token: &CancellationToken) -> Result<()> {
    let opened = open_file(path, &write_options(mode))?;
    let mut file = opened.file;
    let preamble = if opened.seekable && opened.position > 0 { &[] } else { preamble };
    for chunk in std::iter::once(preamble).chain(bytes.chunks(CHUNK)) {
        check(token)?;
        file.write_all(chunk).map_err(|e| error::map(e, &opened.full_path, Target::File))?;
    }
    Ok(())
}

fn write_bytes(path: &str, mode: FileMode, bytes: Vec<u8>, token: &CancellationToken) -> Task {
    let path = path.to_owned();
    run(token, move |token| write_all(&path, mode, &[], &bytes, token))
}

fn write_text(path: &str, mode: FileMode, contents: String, encoding: Encoding, token: &CancellationToken) -> Task {
    let path = path.to_owned();
    run(token, move |token| {
        let bytes = if encoding.code_page() == Encoding::UTF8.code_page() {
            contents.into_bytes()
        } else {
            encoding.get_bytes(&contents)
        };
        write_all(&path, mode, encoding.get_preamble(), &bytes, token)
    })
}

fn write_lines<I>(path: &str, mode: FileMode, contents: I, encoding: Encoding, token: &CancellationToken) -> Task
where
    I: IntoIterator,
    I::Item: AsRef<str>,
{
    if token.is_cancellation_requested() {
        return Task::from_canceled();
    }
    let mut bytes = Vec::new();
    for line in contents {
        encoding.get_bytes_into(line.as_ref(), &mut bytes);
        encoding.get_bytes_into(NEW_LINE, &mut bytes);
    }
    let path = path.to_owned();
    run(token, move |token| write_all(&path, mode, encoding.get_preamble(), &bytes, token))
}

/// # Asynchronous members
///
/// Available with the `threading` feature. Each starts right away on one of
/// the thread pool's blocking threads and returns a [`Task`], so several can
/// run at once:
///
/// ```
/// use rustnet_io::{File, Path};
/// use rustnet_threading::Task;
///
/// # Task::run(async {
/// let path = Path::combine(&Path::get_temp_path(), &Path::get_random_file_name());
/// let other = path.clone() + ".2";
/// File::write_all_text_async(&path, "hello").await?;
/// File::write_all_lines_async(&other, ["a", "b"]).await?;
/// let texts = Task::when_all([File::read_all_text_async(&path), File::read_all_text_async(&other)]).await?;
/// assert_eq!(texts[0], "hello");
/// # File::delete(&path)?; File::delete(&other)?;
/// # Ok(()) }).result().unwrap();
/// ```
///
/// Everything that can go wrong, including an invalid path, is reported by
/// the task. A canceled token stops the operation before the file is opened
/// or between chunks of 1 MiB; a write canceled halfway leaves a partial
/// file, as in .NET.
impl File {
    /// `File.ReadAllBytesAsync(path)`
    pub fn read_all_bytes_async(path: &str) -> Task<Vec<u8>> {
        Self::read_all_bytes_async_with_token(path, &CancellationToken::none())
    }

    /// `File.ReadAllBytesAsync(path, cancellationToken)`
    pub fn read_all_bytes_async_with_token(path: &str, token: &CancellationToken) -> Task<Vec<u8>> {
        let path = path.to_owned();
        run(token, move |token| read_all(&path, token))
    }

    /// `File.ReadAllTextAsync(path)`: UTF-8 unless a byte order mark says otherwise.
    pub fn read_all_text_async(path: &str) -> Task<String> {
        Self::read_all_text_async_with_token(path, &CancellationToken::none())
    }

    /// `File.ReadAllTextAsync(path, cancellationToken)`
    pub fn read_all_text_async_with_token(path: &str, token: &CancellationToken) -> Task<String> {
        Self::read_all_text_async_with_encoding_and_token(path, Encoding::UTF8, token)
    }

    /// `File.ReadAllTextAsync(path, encoding)`
    pub fn read_all_text_async_with_encoding(path: &str, encoding: Encoding) -> Task<String> {
        Self::read_all_text_async_with_encoding_and_token(path, encoding, &CancellationToken::none())
    }

    /// `File.ReadAllTextAsync(path, encoding, cancellationToken)`
    pub fn read_all_text_async_with_encoding_and_token(
        path: &str,
        encoding: Encoding,
        token: &CancellationToken,
    ) -> Task<String> {
        let path = path.to_owned();
        run(token, move |token| Ok(decode(read_all(&path, token)?, encoding)))
    }

    /// `File.ReadAllLinesAsync(path)`
    pub fn read_all_lines_async(path: &str) -> Task<Vec<String>> {
        Self::read_all_lines_async_with_token(path, &CancellationToken::none())
    }

    /// `File.ReadAllLinesAsync(path, cancellationToken)`
    pub fn read_all_lines_async_with_token(path: &str, token: &CancellationToken) -> Task<Vec<String>> {
        Self::read_all_lines_async_with_encoding_and_token(path, Encoding::UTF8, token)
    }

    /// `File.ReadAllLinesAsync(path, encoding)`
    pub fn read_all_lines_async_with_encoding(path: &str, encoding: Encoding) -> Task<Vec<String>> {
        Self::read_all_lines_async_with_encoding_and_token(path, encoding, &CancellationToken::none())
    }

    /// `File.ReadAllLinesAsync(path, encoding, cancellationToken)`
    pub fn read_all_lines_async_with_encoding_and_token(
        path: &str,
        encoding: Encoding,
        token: &CancellationToken,
    ) -> Task<Vec<String>> {
        let path = path.to_owned();
        run(token, move |token| {
            let mut lines = Vec::new();
            for line in File::read_lines_with_encoding(&path, encoding)? {
                check(token)?;
                lines.push(line?);
            }
            Ok(lines)
        })
    }

    /// `File.ReadLinesAsync(path)`: opens the file now (so a missing file
    /// throws here) and reads lines as the returned stream is polled.
    ///
    /// The result is an `IAsyncEnumerable<string>`: any `futures` stream
    /// combinator works on it, as do the operators of `rustnet-linq-async`.
    ///
    /// ```
    /// use rustnet_io::File;
    /// use rustnet_threading::Task;
    /// # use rustnet_io::Path;
    ///
    /// # let path = Path::combine(&Path::get_temp_path(), &Path::get_random_file_name());
    /// # File::write_all_lines(&path, ["alpha", "beta"]).unwrap();
    /// # let p = path.clone();
    /// # Task::run(async move {
    /// let mut lines = File::read_lines_async(&path)?;
    /// while let Some(line) = lines.next_line_async().await? {
    ///     println!("{line}");
    /// }
    /// # Ok(()) }).result().unwrap();
    /// # File::delete(&p).unwrap();
    /// ```
    pub fn read_lines_async(path: &str) -> Result<ReadLinesAsync> {
        Self::read_lines_async_with_token(path, &CancellationToken::none())
    }

    /// `File.ReadLinesAsync(path, cancellationToken)`: once `token` is
    /// canceled, the stream yields `TaskCanceledException` and ends.
    pub fn read_lines_async_with_token(path: &str, token: &CancellationToken) -> Result<ReadLinesAsync> {
        Self::read_lines_async_with_encoding_and_token(path, Encoding::UTF8, token)
    }

    /// `File.ReadLinesAsync(path, encoding)`
    pub fn read_lines_async_with_encoding(path: &str, encoding: Encoding) -> Result<ReadLinesAsync> {
        Self::read_lines_async_with_encoding_and_token(path, encoding, &CancellationToken::none())
    }

    /// `File.ReadLinesAsync(path, encoding, cancellationToken)`
    pub fn read_lines_async_with_encoding_and_token(
        path: &str,
        encoding: Encoding,
        token: &CancellationToken,
    ) -> Result<ReadLinesAsync> {
        let reader = StreamReader::from_path_with_encoding(path, encoding, true)?;
        Ok(ReadLinesAsync {
            state: LinesState::Idle(Box::new(reader)),
            scanned: 0,
            token: token.clone(),
            canceled: token.can_be_canceled().then(|| token.when_canceled()),
        })
    }

    /// `File.WriteAllBytesAsync(path, bytes)`: creates or overwrites the
    /// file. A `Vec<u8>` is used as is; a slice is copied.
    pub fn write_all_bytes_async(path: &str, bytes: impl Into<Vec<u8>>) -> Task {
        Self::write_all_bytes_async_with_token(path, bytes, &CancellationToken::none())
    }

    /// `File.WriteAllBytesAsync(path, bytes, cancellationToken)`
    pub fn write_all_bytes_async_with_token(path: &str, bytes: impl Into<Vec<u8>>, token: &CancellationToken) -> Task {
        write_bytes(path, FileMode::Create, bytes.into(), token)
    }

    /// `File.AppendAllBytesAsync(path, bytes)`
    pub fn append_all_bytes_async(path: &str, bytes: impl Into<Vec<u8>>) -> Task {
        Self::append_all_bytes_async_with_token(path, bytes, &CancellationToken::none())
    }

    /// `File.AppendAllBytesAsync(path, bytes, cancellationToken)`
    pub fn append_all_bytes_async_with_token(path: &str, bytes: impl Into<Vec<u8>>, token: &CancellationToken) -> Task {
        write_bytes(path, FileMode::Append, bytes.into(), token)
    }

    /// `File.WriteAllTextAsync(path, contents)`: UTF-8 without a byte order
    /// mark. A `String` is used as is; a `&str` is copied.
    pub fn write_all_text_async(path: &str, contents: impl Into<String>) -> Task {
        Self::write_all_text_async_with_token(path, contents, &CancellationToken::none())
    }

    /// `File.WriteAllTextAsync(path, contents, cancellationToken)`
    pub fn write_all_text_async_with_token(path: &str, contents: impl Into<String>, token: &CancellationToken) -> Task {
        Self::write_all_text_async_with_encoding_and_token(path, contents, Encoding::DEFAULT, token)
    }

    /// `File.WriteAllTextAsync(path, contents, encoding)`: the encoding's
    /// preamble, then the text.
    pub fn write_all_text_async_with_encoding(path: &str, contents: impl Into<String>, encoding: Encoding) -> Task {
        Self::write_all_text_async_with_encoding_and_token(path, contents, encoding, &CancellationToken::none())
    }

    /// `File.WriteAllTextAsync(path, contents, encoding, cancellationToken)`
    pub fn write_all_text_async_with_encoding_and_token(
        path: &str,
        contents: impl Into<String>,
        encoding: Encoding,
        token: &CancellationToken,
    ) -> Task {
        write_text(path, FileMode::Create, contents.into(), encoding, token)
    }

    /// `File.AppendAllTextAsync(path, contents)`: creates the file if needed.
    pub fn append_all_text_async(path: &str, contents: impl Into<String>) -> Task {
        Self::append_all_text_async_with_token(path, contents, &CancellationToken::none())
    }

    /// `File.AppendAllTextAsync(path, contents, cancellationToken)`
    pub fn append_all_text_async_with_token(
        path: &str,
        contents: impl Into<String>,
        token: &CancellationToken,
    ) -> Task {
        Self::append_all_text_async_with_encoding_and_token(path, contents, Encoding::DEFAULT, token)
    }

    /// `File.AppendAllTextAsync(path, contents, encoding)`: the preamble is
    /// written only when the file is empty.
    pub fn append_all_text_async_with_encoding(path: &str, contents: impl Into<String>, encoding: Encoding) -> Task {
        Self::append_all_text_async_with_encoding_and_token(path, contents, encoding, &CancellationToken::none())
    }

    /// `File.AppendAllTextAsync(path, contents, encoding, cancellationToken)`
    pub fn append_all_text_async_with_encoding_and_token(
        path: &str,
        contents: impl Into<String>,
        encoding: Encoding,
        token: &CancellationToken,
    ) -> Task {
        write_text(path, FileMode::Append, contents.into(), encoding, token)
    }

    /// `File.WriteAllLinesAsync(path, contents)`: each line followed by
    /// `Environment.NewLine`.
    ///
    /// The lines are encoded in memory before this returns, so they can be
    /// borrowed. For more lines than fit in memory, write them to a
    /// [`StreamWriter`](crate::StreamWriter) with
    /// [`write_line_async`](crate::AsyncTextWriter::write_line_async).
    pub fn write_all_lines_async<I>(path: &str, contents: I) -> Task
    where
        I: IntoIterator,
        I::Item: AsRef<str>,
    {
        write_lines(path, FileMode::Create, contents, Encoding::DEFAULT, &CancellationToken::none())
    }

    /// `File.WriteAllLinesAsync(path, contents, cancellationToken)`
    pub fn write_all_lines_async_with_token<I>(path: &str, contents: I, token: &CancellationToken) -> Task
    where
        I: IntoIterator,
        I::Item: AsRef<str>,
    {
        write_lines(path, FileMode::Create, contents, Encoding::DEFAULT, token)
    }

    /// `File.WriteAllLinesAsync(path, contents, encoding)`
    pub fn write_all_lines_async_with_encoding<I>(path: &str, contents: I, encoding: Encoding) -> Task
    where
        I: IntoIterator,
        I::Item: AsRef<str>,
    {
        write_lines(path, FileMode::Create, contents, encoding, &CancellationToken::none())
    }

    /// `File.WriteAllLinesAsync(path, contents, encoding, cancellationToken)`
    pub fn write_all_lines_async_with_encoding_and_token<I>(
        path: &str,
        contents: I,
        encoding: Encoding,
        token: &CancellationToken,
    ) -> Task
    where
        I: IntoIterator,
        I::Item: AsRef<str>,
    {
        write_lines(path, FileMode::Create, contents, encoding, token)
    }

    /// `File.AppendAllLinesAsync(path, contents)`. See
    /// [`write_all_lines_async`](Self::write_all_lines_async) about memory.
    pub fn append_all_lines_async<I>(path: &str, contents: I) -> Task
    where
        I: IntoIterator,
        I::Item: AsRef<str>,
    {
        write_lines(path, FileMode::Append, contents, Encoding::DEFAULT, &CancellationToken::none())
    }

    /// `File.AppendAllLinesAsync(path, contents, cancellationToken)`
    pub fn append_all_lines_async_with_token<I>(path: &str, contents: I, token: &CancellationToken) -> Task
    where
        I: IntoIterator,
        I::Item: AsRef<str>,
    {
        write_lines(path, FileMode::Append, contents, Encoding::DEFAULT, token)
    }

    /// `File.AppendAllLinesAsync(path, contents, encoding)`
    pub fn append_all_lines_async_with_encoding<I>(path: &str, contents: I, encoding: Encoding) -> Task
    where
        I: IntoIterator,
        I::Item: AsRef<str>,
    {
        write_lines(path, FileMode::Append, contents, encoding, &CancellationToken::none())
    }

    /// `File.AppendAllLinesAsync(path, contents, encoding, cancellationToken)`
    pub fn append_all_lines_async_with_encoding_and_token<I>(
        path: &str,
        contents: I,
        encoding: Encoding,
        token: &CancellationToken,
    ) -> Task
    where
        I: IntoIterator,
        I::Item: AsRef<str>,
    {
        write_lines(path, FileMode::Append, contents, encoding, token)
    }
}

type Reader = Box<StreamReader<FileStream>>;
type Fill = Pin<Box<dyn Future<Output = (Reader, Result<bool>)> + Send>>;

enum LinesState {
    Idle(Reader),
    /// Reading a chunk. In a mutex only to be `Sync`; it is never locked.
    Filling(Mutex<Fill>),
    Done,
}

/// The asynchronous sequence returned by [`File::read_lines_async`]: yields
/// each line, or the error that stopped reading.
pub struct ReadLinesAsync {
    state: LinesState,
    scanned: usize,
    token: CancellationToken,
    canceled: Option<WhenCanceled>,
}

impl ReadLinesAsync {
    /// `MoveNextAsync()` and `Current` in one: the next line, or `None` at
    /// the end. Dropping the future loses no line.
    pub async fn next_line_async(&mut self) -> Result<Option<String>> {
        std::future::poll_fn(|cx| self.poll_line(cx)).await.transpose()
    }

    fn poll_line(&mut self, cx: &mut Context<'_>) -> Poll<Option<Result<String>>> {
        loop {
            if !matches!(self.state, LinesState::Done) && self.token.is_cancellation_requested() {
                self.state = LinesState::Done;
                return Poll::Ready(Some(Err(Exception::task_canceled())));
            }
            match &mut self.state {
                LinesState::Done => return Poll::Ready(None),
                LinesState::Idle(reader) => {
                    let mut line = String::new();
                    match reader.try_line(&mut self.scanned, &mut line) {
                        TryLine::Line => {
                            self.scanned = 0;
                            return Poll::Ready(Some(Ok(line)));
                        }
                        TryLine::End => self.state = LinesState::Done,
                        TryLine::More => {
                            let LinesState::Idle(mut reader) = std::mem::replace(&mut self.state, LinesState::Done)
                            else {
                                unreachable!("matched above")
                            };
                            self.state = LinesState::Filling(Mutex::new(Box::pin(async move {
                                let result = reader.fill_async().await;
                                (reader, result)
                            })));
                        }
                    }
                }
                LinesState::Filling(fill) => {
                    if let Some(canceled) = &mut self.canceled {
                        if Pin::new(canceled).poll(cx).is_ready() {
                            continue;
                        }
                    }
                    let fill = fill.get_mut().unwrap_or_else(PoisonError::into_inner);
                    let (reader, result) = ready!(fill.as_mut().poll(cx));
                    match result {
                        Ok(_) => self.state = LinesState::Idle(reader),
                        Err(e) => {
                            self.state = LinesState::Done;
                            return Poll::Ready(Some(Err(e)));
                        }
                    }
                }
            }
        }
    }
}

impl futures_core::Stream for ReadLinesAsync {
    type Item = Result<String>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<String>>> {
        self.get_mut().poll_line(cx)
    }
}

impl futures_core::FusedStream for ReadLinesAsync {
    fn is_terminated(&self) -> bool {
        matches!(self.state, LinesState::Done)
    }
}

impl fmt::Debug for ReadLinesAsync {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReadLinesAsync").field("done", &matches!(self.state, LinesState::Done)).finish()
    }
}
