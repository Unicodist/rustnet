//! `System.IO.TextReader`, `StreamReader` and `StringReader`.

use crate::error;
use crate::file_stream::{FileAccess, FileMode, FileOptions, FileShare, FileStream, FileStreamOptions};
#[cfg(feature = "threading")]
use crate::io_future::Cooperate;
#[cfg(feature = "threading")]
use crate::stream::Stream;
use crate::stream::read_retry;
#[cfg(feature = "threading")]
use crate::{AsyncTextReader, IoFuture};
use rustnet_system::{Decoder, Encoding, Exception, IDisposable, Result};
use std::io::Read;

/// `System.IO.TextReader`: reads characters and lines.
///
/// A `char` here is a Unicode scalar value, so a character outside the
/// Basic Multilingual Plane is one `char` rather than the two UTF-16 code
/// units .NET would return.
pub trait TextReader {
    /// `Peek()`: the next character without consuming it, or `None` at the end.
    fn peek(&mut self) -> Result<Option<char>>;

    /// `Read()`: the next character, or `None` at the end.
    fn read(&mut self) -> Result<Option<char>>;

    /// `ReadLine()`: the next line without its terminator (`\n`, `\r` or
    /// `\r\n`), or `None` at the end.
    fn read_line(&mut self) -> Result<Option<String>> {
        let mut line = String::new();
        Ok(self.read_line_into(&mut line)?.then_some(line))
    }

    /// Appends the next line to `line`, returning `false` at the end. Lets a
    /// loop reuse one buffer instead of allocating a string per line.
    fn read_line_into(&mut self, line: &mut String) -> Result<bool>;

    /// `ReadToEnd()`: everything that is left.
    fn read_to_end(&mut self) -> Result<String>;

    /// `ReadBlock(buffer, index, count)`: appends up to `count` characters
    /// to `buffer`, stopping early only at the end, and returns how many
    /// were read.
    fn read_block(&mut self, buffer: &mut String, count: usize) -> Result<usize> {
        let mut n = 0;
        while n < count {
            match self.read()? {
                Some(c) => {
                    buffer.push(c);
                    n += 1;
                }
                None => break,
            }
        }
        Ok(n)
    }

    /// The remaining lines as an iterator, like `File.ReadLines` gives.
    fn lines(&mut self) -> Lines<'_, Self>
    where
        Self: Sized,
    {
        Lines { reader: self }
    }
}

/// The iterator returned by [`TextReader::lines`].
#[derive(Debug)]
pub struct Lines<'a, R: TextReader> {
    reader: &'a mut R,
}

impl<R: TextReader> Iterator for Lines<'_, R> {
    type Item = Result<String>;

    fn next(&mut self) -> Option<Result<String>> {
        self.reader.read_line().transpose()
    }
}

/// The default buffer size of `StreamReader`, in bytes.
const DEFAULT_BUFFER_SIZE: usize = 4096;
/// How far asynchronous members let a default-sized buffer grow, in bytes.
#[cfg(feature = "threading")]
pub(crate) const MAX_ASYNC_BUFFER_SIZE: usize = 64 * 1024;
/// The minimum buffer size `StreamReader` accepts, as in .NET.
const MIN_BUFFER_SIZE: usize = 128;

/// `System.IO.StreamReader`: reads text from a byte stream in a given
/// encoding (UTF-8 by default), detecting a byte order mark.
///
/// It works over any `std::io::Read`: a [`FileStream`], a
/// [`MemoryStream`](crate::MemoryStream), a `&[u8]`, a socket.
///
/// ```
/// use rustnet_io::{StreamReader, TextReader};
///
/// let mut reader = StreamReader::new(&b"\xEF\xBB\xBFfirst\r\nsecond\nthird"[..]);
/// assert_eq!(reader.read_line()?.as_deref(), Some("first"));
/// assert_eq!(reader.current_encoding().web_name(), "utf-8");
/// let rest: Vec<String> = reader.lines().collect::<Result<_, _>>()?;
/// assert_eq!(rest, ["second", "third"]);
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
pub struct StreamReader<R: Read = FileStream> {
    inner: R,
    encoding: Encoding,
    decoder: Decoder,
    bytes: Vec<u8>,
    /// Decoded text not yet consumed: `text[pos..]`.
    text: String,
    pos: usize,
    detect_encoding: bool,
    /// Whether the start of the stream is still to be checked for a BOM.
    check_preamble: bool,
    /// Bytes at the start of `bytes` gathered for that check so far.
    gathered: usize,
    eof: bool,
    disposed: bool,
    /// Whether asynchronous reads may enlarge `bytes`: the caller did not
    /// choose its size.
    #[cfg(feature = "threading")]
    grow: bool,
}

impl<R: Read> StreamReader<R> {
    fn with_default_buffer(stream: R, encoding: Encoding, detect_encoding: bool) -> StreamReader<R> {
        #[allow(unused_mut)]
        let mut reader = Self::with_options(stream, encoding, detect_encoding, DEFAULT_BUFFER_SIZE);
        #[cfg(feature = "threading")]
        {
            reader.grow = true;
        }
        reader
    }

    /// `new StreamReader(stream)`: UTF-8, detecting a byte order mark.
    pub fn new(stream: R) -> StreamReader<R> {
        Self::with_default_buffer(stream, Encoding::UTF8, true)
    }

    /// `new StreamReader(stream, encoding)`, still detecting a byte order mark.
    pub fn with_encoding(stream: R, encoding: Encoding) -> StreamReader<R> {
        Self::with_default_buffer(stream, encoding, true)
    }

    /// `new StreamReader(stream, encoding, detectEncodingFromByteOrderMarks, bufferSize)`
    pub fn with_options(
        stream: R,
        encoding: Encoding,
        detect_encoding_from_byte_order_marks: bool,
        buffer_size: usize,
    ) -> StreamReader<R> {
        let buffer_size = buffer_size.max(MIN_BUFFER_SIZE);
        StreamReader {
            inner: stream,
            encoding,
            decoder: encoding.get_decoder(),
            bytes: vec![0; buffer_size],
            text: String::with_capacity(buffer_size),
            pos: 0,
            detect_encoding: detect_encoding_from_byte_order_marks,
            check_preamble: true,
            gathered: 0,
            eof: false,
            disposed: false,
            #[cfg(feature = "threading")]
            grow: false,
        }
    }

    /// `CurrentEncoding`: the encoding in use, which reflects a detected
    /// byte order mark once the first data has been read.
    pub fn current_encoding(&self) -> Encoding {
        self.encoding
    }

    /// `BaseStream`
    pub fn base_stream(&self) -> &R {
        &self.inner
    }

    /// `BaseStream`, mutably. Reading from it directly desynchronizes the
    /// reader; call [`discard_buffered_data`](Self::discard_buffered_data)
    /// after moving the stream.
    pub fn base_stream_mut(&mut self) -> &mut R {
        &mut self.inner
    }

    /// The underlying stream. Buffered, unread text is lost.
    pub fn into_inner(self) -> R {
        self.inner
    }

    /// `DiscardBufferedData()`: drops buffered text and decoder state, for
    /// use after seeking the underlying stream.
    pub fn discard_buffered_data(&mut self) {
        self.text.clear();
        self.pos = 0;
        self.decoder.reset();
        self.gathered = 0;
        self.eof = false;
    }

    /// `EndOfStream`: whether everything has been read. May read from the
    /// stream to find out.
    pub fn end_of_stream(&mut self) -> Result<bool> {
        self.ensure_open()?;
        Ok(!self.ensure_text()?)
    }

    fn ensure_open(&self) -> Result<()> {
        if self.disposed { Err(error::reader_closed()) } else { Ok(()) }
    }

    /// Makes sure `text[pos..]` is non-empty, reading if needed. Returns
    /// `false` at the end of the stream.
    fn ensure_text(&mut self) -> Result<bool> {
        while self.pos == self.text.len() {
            if !self.fill()? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Reads and decodes one chunk. Returns `false` once the stream is
    /// exhausted and no text was produced.
    fn fill(&mut self) -> Result<bool> {
        if self.eof {
            return Ok(false);
        }
        self.text.clear();
        self.pos = 0;
        loop {
            let n = read_retry(&mut self.inner, &mut self.bytes[self.gathered..])?;
            if self.gather(n) {
                break;
            }
        }
        Ok(self.decode_gathered())
    }

    /// Counts `n` bytes just read into `bytes`. Returns whether to decode
    /// them now: at the start of the stream, first gathers enough bytes to
    /// recognise any byte order mark.
    fn gather(&mut self, n: usize) -> bool {
        self.gathered += n;
        n == 0 || !self.check_preamble || self.gathered >= 4
    }

    /// Decodes the gathered bytes, appending to `text`. Returns `false` once
    /// the stream is exhausted and no text was produced.
    fn decode_gathered(&mut self) -> bool {
        let n = std::mem::take(&mut self.gathered);
        let mut start = 0;
        if self.check_preamble {
            self.check_preamble = false;
            let mut head = [0u8; 4];
            let head_len = n.min(4);
            head[..head_len].copy_from_slice(&self.bytes[..head_len]);
            start = self.skip_preamble(&head[..head_len]);
        }
        if n == 0 {
            self.eof = true;
            let before = self.text.len();
            self.decoder.get_chars(&[], &mut self.text, true);
            return self.text.len() > before;
        }
        self.decoder.get_chars(&self.bytes[start..n], &mut self.text, false);
        true
    }

    /// Handles a byte order mark at the start of the stream, returning its length.
    fn skip_preamble(&mut self, head: &[u8]) -> usize {
        if self.detect_encoding {
            if let Some((detected, len)) = Encoding::detect_byte_order_mark(head) {
                self.encoding = detected;
                self.decoder = detected.get_decoder();
                return len;
            }
        }
        // .NET always skips the given encoding's own preamble.
        let preamble = self.encoding.get_preamble();
        if !preamble.is_empty() && head.starts_with(preamble) { preamble.len() } else { 0 }
    }

    fn take_char(&mut self, consume: bool) -> Result<Option<char>> {
        self.ensure_open()?;
        if !self.ensure_text()? {
            return Ok(None);
        }
        let c = self.text[self.pos..].chars().next().expect("non-empty");
        if consume {
            self.pos += c.len_utf8();
        }
        Ok(Some(c))
    }
}

impl StreamReader<FileStream> {
    /// `new StreamReader(path)`: opens the file for reading (shared for
    /// reading), UTF-8 with byte order mark detection.
    pub fn from_path(path: &str) -> Result<StreamReader<FileStream>> {
        Self::from_path_with_encoding(path, Encoding::UTF8, true)
    }

    /// `new StreamReader(path, encoding, detectEncodingFromByteOrderMarks)`
    pub fn from_path_with_encoding(
        path: &str,
        encoding: Encoding,
        detect_encoding_from_byte_order_marks: bool,
    ) -> Result<StreamReader<FileStream>> {
        // The reader buffers, so the file stream does not need to.
        let options = FileStreamOptions::new(FileMode::Open, FileAccess::Read)
            .with_share(FileShare::READ)
            .with_options(FileOptions::SEQUENTIAL_SCAN)
            .with_buffer_size(0);
        Self::from_path_with_options(path, encoding, detect_encoding_from_byte_order_marks, &options)
    }

    /// `new StreamReader(path, encoding, detectEncodingFromByteOrderMarks, FileStreamOptions)`
    pub fn from_path_with_options(
        path: &str,
        encoding: Encoding,
        detect_encoding_from_byte_order_marks: bool,
        options: &FileStreamOptions,
    ) -> Result<StreamReader<FileStream>> {
        if !options.access.can_read() {
            return Err(Exception::argument("options", "Stream was not readable."));
        }
        let stream = FileStream::with_options(path, options)?;
        Ok(Self::with_default_buffer(stream, encoding, detect_encoding_from_byte_order_marks))
    }
}

/// What [`StreamReader::try_line`] found in the decoded text.
#[cfg(feature = "threading")]
pub(crate) enum TryLine {
    /// A line, appended to the caller's string.
    Line,
    /// The end of the stream.
    End,
    /// More text is needed.
    More,
}

/// Reading asynchronously. Nothing is consumed from `text` before the result
/// is complete, so a dropped future loses no text unless its documentation
/// says so.
#[cfg(feature = "threading")]
impl<R: Stream> StreamReader<R> {
    /// Takes a line that is completely decoded. `scanned` counts the bytes of
    /// `text[pos..]` known to hold no line terminator; start with 0.
    pub(crate) fn try_line(&mut self, scanned: &mut usize, line: &mut String) -> TryLine {
        let rest = &self.text[self.pos..];
        let bytes = rest.as_bytes();
        match memchr::memchr2(b'\r', b'\n', &bytes[*scanned..]) {
            Some(i) => {
                let end = *scanned + i;
                let mut next = end + 1;
                if bytes[end] == b'\r' {
                    match bytes.get(next) {
                        Some(b'\n') => next += 1,
                        None if !self.eof => {
                            // A `\n` may follow in the next chunk.
                            *scanned = end;
                            return TryLine::More;
                        }
                        _ => {}
                    }
                }
                line.push_str(&rest[..end]);
                self.pos += next;
                TryLine::Line
            }
            None if !self.eof => {
                *scanned = bytes.len();
                TryLine::More
            }
            None if rest.is_empty() => TryLine::End,
            None => {
                line.push_str(rest);
                self.pos = self.text.len();
                TryLine::Line
            }
        }
    }

    /// Reads and decodes one chunk, appending it to the unread text. Returns
    /// `false` once the stream is exhausted and no text was produced.
    pub(crate) async fn fill_async(&mut self) -> Result<bool> {
        if self.eof {
            return Ok(false);
        }
        loop {
            let n = self.inner.read_async(&mut self.bytes[self.gathered..]).await?;
            if self.gather(n) {
                break;
            }
        }
        // Each read may cost a thread switch, so read more at a time from a
        // stream that keeps filling the buffer.
        let full = self.gathered == self.bytes.len();
        self.text.drain(..self.pos);
        self.pos = 0;
        let decoded = self.decode_gathered();
        if full && self.grow && self.bytes.len() < MAX_ASYNC_BUFFER_SIZE {
            self.bytes.resize(self.bytes.len() * 2, 0);
        }
        Ok(decoded)
    }

    /// Moves up to `count` characters from the decoded text to `buffer`.
    fn take_chars(&mut self, buffer: &mut String, count: usize) -> usize {
        let rest = &self.text[self.pos..];
        let (end, taken) = if rest.len() <= count && rest.is_ascii() {
            (rest.len(), rest.len())
        } else {
            match rest.char_indices().nth(count) {
                Some((end, _)) => (end, count),
                None => (rest.len(), rest.chars().count()),
            }
        };
        buffer.push_str(&rest[..end]);
        self.pos += end;
        taken
    }

    async fn finish_line(&mut self, mut scanned: usize, line: &mut String) -> Result<bool> {
        let mut cooperate = Cooperate::default();
        loop {
            cooperate.step().await;
            self.fill_async().await?;
            match self.try_line(&mut scanned, line) {
                TryLine::Line => return Ok(true),
                TryLine::End => return Ok(false),
                TryLine::More => {}
            }
        }
    }

    async fn finish_read_to_end(&mut self) -> Result<String> {
        // The first chunk settles the encoding.
        if self.check_preamble {
            self.fill_async().await?;
        }
        let mut out = self.text.split_off(self.pos);
        self.text.clear();
        self.pos = 0;
        if self.eof {
            return Ok(out);
        }
        // Read large chunks: each one may cost a thread switch.
        let left = match (self.inner.length(), self.inner.position()) {
            (Ok(length), Ok(position)) if self.inner.can_seek() => length.saturating_sub(position),
            _ => 0,
        };
        let mut chunk = usize::try_from(left).unwrap_or(usize::MAX).clamp(MIN_READ_TO_END, MAX_READ_TO_END);
        let mut cooperate = Cooperate::default();
        let plain_utf8 = self.encoding.code_page() == Encoding::UTF8.code_page() && !self.decoder.has_state();
        if plain_utf8 {
            // Validate once, at the end, and keep the bytes where they are.
            let mut bytes = std::mem::take(&mut out).into_bytes();
            let mut len = bytes.len();
            loop {
                cooperate.step().await;
                bytes.resize(len + chunk, 0);
                match self.inner.read_async(&mut bytes[len..]).await? {
                    0 => break,
                    n => len += n,
                }
                chunk = chunk.saturating_mul(2).min(MAX_READ_TO_END);
            }
            bytes.truncate(len);
            self.eof = true;
            return Ok(match String::from_utf8(bytes) {
                Ok(text) => text,
                Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned(),
            });
        }
        let mut bytes = vec![0; chunk];
        loop {
            cooperate.step().await;
            let n = self.inner.read_async(&mut bytes).await?;
            self.decoder.get_chars(&bytes[..n], &mut out, n == 0);
            if n == 0 {
                self.eof = true;
                return Ok(out);
            }
        }
    }
}

/// The smallest and largest chunk `read_to_end_async` asks the stream for.
#[cfg(feature = "threading")]
const MIN_READ_TO_END: usize = 16 * 1024;
#[cfg(feature = "threading")]
const MAX_READ_TO_END: usize = 1024 * 1024;

/// ```
/// use rustnet_io::{AsyncTextReader, MemoryStream, StreamReader};
/// use rustnet_threading::Task;
///
/// # Task::run(async {
/// let mut reader = StreamReader::new(MemoryStream::from(&b"first\r\nsecond"[..]));
/// while let Some(line) = reader.read_line_async().await? {
///     println!("{line}");
/// }
/// # Ok(()) }).result().unwrap();
/// ```
#[cfg(feature = "threading")]
impl<R: Stream> AsyncTextReader for StreamReader<R> {
    fn read_line_into_async<'a>(&'a mut self, line: &'a mut String) -> IoFuture<'a, bool> {
        if let Err(e) = self.ensure_open() {
            return IoFuture::from_exception(e);
        }
        let mut scanned = 0;
        match self.try_line(&mut scanned, line) {
            TryLine::Line => IoFuture::from_result(Ok(true)),
            TryLine::End => IoFuture::from_result(Ok(false)),
            TryLine::More => IoFuture::new(self.finish_line(scanned, line)),
        }
    }

    fn read_line_async(&mut self) -> IoFuture<'_, Option<String>> {
        if let Err(e) = self.ensure_open() {
            return IoFuture::from_exception(e);
        }
        let (mut scanned, mut line) = (0, String::new());
        match self.try_line(&mut scanned, &mut line) {
            TryLine::Line => IoFuture::from_result(Ok(Some(line))),
            TryLine::End => IoFuture::from_result(Ok(None)),
            TryLine::More => {
                IoFuture::new(async move { Ok(self.finish_line(scanned, &mut line).await?.then_some(line)) })
            }
        }
    }

    fn read_async<'a>(&'a mut self, buffer: &'a mut String, count: usize) -> IoFuture<'a, usize> {
        if let Err(e) = self.ensure_open() {
            return IoFuture::from_exception(e);
        }
        if count == 0 || self.pos < self.text.len() {
            return IoFuture::from_result(Ok(self.take_chars(buffer, count)));
        }
        IoFuture::new(async move {
            while self.pos == self.text.len() {
                if !self.fill_async().await? {
                    return Ok(0);
                }
            }
            Ok(self.take_chars(buffer, count))
        })
    }

    fn read_to_end_async(&mut self) -> IoFuture<'_, String> {
        match self.ensure_open() {
            Ok(()) => IoFuture::new(self.finish_read_to_end()),
            Err(e) => IoFuture::from_exception(e),
        }
    }
}

impl<R: Read> TextReader for StreamReader<R> {
    fn peek(&mut self) -> Result<Option<char>> {
        self.take_char(false)
    }

    fn read(&mut self) -> Result<Option<char>> {
        self.take_char(true)
    }

    fn read_line_into(&mut self, line: &mut String) -> Result<bool> {
        self.ensure_open()?;
        if !self.ensure_text()? {
            return Ok(false);
        }
        loop {
            let rest = &self.text.as_bytes()[self.pos..];
            if let Some(i) = memchr::memchr2(b'\r', b'\n', rest) {
                let was_cr = rest[i] == b'\r';
                line.push_str(&self.text[self.pos..self.pos + i]);
                self.pos += i + 1;
                if was_cr && self.ensure_text()? && self.text.as_bytes()[self.pos] == b'\n' {
                    self.pos += 1;
                }
                return Ok(true);
            }
            line.push_str(&self.text[self.pos..]);
            self.pos = self.text.len();
            if !self.ensure_text()? {
                return Ok(true);
            }
        }
    }

    fn read_to_end(&mut self) -> Result<String> {
        self.ensure_open()?;
        let mut out = String::new();
        if !self.ensure_text()? {
            return Ok(out);
        }
        out.push_str(&self.text[self.pos..]);
        self.pos = self.text.len();
        if self.encoding.code_page() == Encoding::UTF8.code_page() && !self.decoder.has_state() && !self.eof {
            // Fast path: read the rest in one go and validate once.
            let mut rest = Vec::new();
            self.inner.read_to_end(&mut rest)?;
            self.eof = true;
            match std::str::from_utf8(&rest) {
                Ok(s) => out.push_str(s),
                Err(_) => out.push_str(&String::from_utf8_lossy(&rest)),
            }
            return Ok(out);
        }
        while self.fill()? {
            out.push_str(&self.text);
            self.pos = self.text.len();
        }
        Ok(out)
    }
}

impl<R: Read> IDisposable for StreamReader<R> {
    /// `Dispose()`: later reads throw `ObjectDisposedException`. The stream
    /// itself closes when the reader is dropped.
    fn dispose(&mut self) {
        self.disposed = true;
        self.text = String::new();
        self.pos = 0;
    }
}

impl<R: Read> std::fmt::Debug for StreamReader<R> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StreamReader")
            .field("encoding", &self.encoding)
            .field("buffered", &(self.text.len() - self.pos))
            .finish()
    }
}

#[cfg(feature = "threading")]
impl<S: AsRef<str>> AsyncTextReader for StringReader<S> {
    fn read_line_into_async<'a>(&'a mut self, line: &'a mut String) -> IoFuture<'a, bool> {
        IoFuture::from_result(self.read_line_into(line))
    }

    fn read_async<'a>(&'a mut self, buffer: &'a mut String, count: usize) -> IoFuture<'a, usize> {
        IoFuture::from_result(self.read_block(buffer, count))
    }

    fn read_to_end_async(&mut self) -> IoFuture<'_, String> {
        IoFuture::from_result(self.read_to_end())
    }
}

/// `System.IO.StringReader`: a [`TextReader`] over a string.
///
/// ```
/// use rustnet_io::{StringReader, TextReader};
///
/// let mut reader = StringReader::new("a\r\nb");
/// assert_eq!(reader.read_line()?.as_deref(), Some("a"));
/// assert_eq!(reader.read_to_end()?, "b");
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
#[derive(Debug, Clone)]
pub struct StringReader<S: AsRef<str> = String> {
    s: S,
    pos: usize,
    disposed: bool,
}

impl<S: AsRef<str>> StringReader<S> {
    /// `new StringReader(s)`
    pub fn new(s: S) -> StringReader<S> {
        StringReader { s, pos: 0, disposed: false }
    }

    fn rest(&self) -> Result<&str> {
        if self.disposed {
            return Err(error::reader_closed());
        }
        Ok(&self.s.as_ref()[self.pos..])
    }
}

impl<S: AsRef<str>> TextReader for StringReader<S> {
    fn peek(&mut self) -> Result<Option<char>> {
        Ok(self.rest()?.chars().next())
    }

    fn read(&mut self) -> Result<Option<char>> {
        let c = self.rest()?.chars().next();
        if let Some(c) = c {
            self.pos += c.len_utf8();
        }
        Ok(c)
    }

    fn read_line_into(&mut self, line: &mut String) -> Result<bool> {
        let rest = self.rest()?;
        if rest.is_empty() {
            return Ok(false);
        }
        match memchr::memchr2(b'\r', b'\n', rest.as_bytes()) {
            Some(i) => {
                line.push_str(&rest[..i]);
                let skip =
                    if rest.as_bytes()[i] == b'\r' && rest.as_bytes().get(i + 1) == Some(&b'\n') { 2 } else { 1 };
                self.pos += i + skip;
            }
            None => {
                line.push_str(rest);
                self.pos += rest.len();
            }
        }
        Ok(true)
    }

    fn read_to_end(&mut self) -> Result<String> {
        let rest = self.rest()?.to_owned();
        self.pos += rest.len();
        Ok(rest)
    }
}

impl<S: AsRef<str>> IDisposable for StringReader<S> {
    fn dispose(&mut self) {
        self.disposed = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines_of(data: &[u8], buffer: usize) -> Vec<String> {
        let mut reader = StreamReader::with_options(data, Encoding::UTF8, true, buffer);
        reader.lines().collect::<Result<_>>().unwrap()
    }

    #[test]
    fn line_terminators_match_dotnet() {
        assert_eq!(lines_of(b"a\nb\r\nc\rd", 128), ["a", "b", "c", "d"]);
        assert_eq!(lines_of(b"a\n\nb\n", 128), ["a", "", "b"]);
        assert_eq!(lines_of(b"\r\n", 128), [""]);
        assert_eq!(lines_of(b"", 128), Vec::<String>::new());
        assert_eq!(lines_of(b"x\r", 128), ["x"]);
    }

    #[test]
    fn crlf_split_across_buffers() {
        let mut data = vec![b'a'; 127];
        data.extend_from_slice(b"\r\nb");
        assert_eq!(lines_of(&data, 128), ["a".repeat(127), "b".to_owned()]);
        let long = "é".repeat(500);
        assert_eq!(lines_of(format!("{long}\n{long}").as_bytes(), 128), [long.clone(), long]);
    }

    #[test]
    fn detects_byte_order_marks() {
        for enc in [Encoding::UTF8, Encoding::UNICODE, Encoding::BIG_ENDIAN_UNICODE, Encoding::UTF32] {
            let mut data = enc.get_preamble().to_vec();
            data.extend(enc.get_bytes("héllo\nwörld"));
            let mut reader = StreamReader::new(&data[..]);
            assert_eq!(reader.read_to_end().unwrap(), "héllo\nwörld");
            assert_eq!(reader.current_encoding(), enc);
        }
        // Without detection the BOM of a different encoding is just data.
        let data = [0xFF, 0xFE, b'a', 0];
        let mut reader = StreamReader::with_options(&data[..], Encoding::LATIN1, false, 128);
        assert_eq!(reader.read_to_end().unwrap(), "ÿþa\0");
        // The given encoding's own preamble is skipped even without detection.
        let mut reader = StreamReader::with_options(&b"\xEF\xBB\xBFx"[..], Encoding::UTF8, false, 128);
        assert_eq!(reader.read_to_end().unwrap(), "x");
    }

    #[test]
    fn peek_read_and_end() {
        let mut reader = StreamReader::new("a😀".as_bytes());
        assert!(!reader.end_of_stream().unwrap());
        assert_eq!(reader.peek().unwrap(), Some('a'));
        assert_eq!(reader.read().unwrap(), Some('a'));
        assert_eq!(reader.read().unwrap(), Some('😀'));
        assert_eq!(reader.read().unwrap(), None);
        assert!(reader.end_of_stream().unwrap());
        reader.dispose();
        assert!(reader.read().is_err());
    }

    #[test]
    fn read_block_and_invalid_data() {
        let mut reader = StreamReader::new(&b"abc\xFFdef"[..]);
        let mut buf = String::new();
        assert_eq!(reader.read_block(&mut buf, 5).unwrap(), 5);
        assert_eq!(buf, "abc\u{FFFD}d");
        assert_eq!(reader.read_to_end().unwrap(), "ef");
    }

    #[test]
    fn string_reader() {
        let mut r = StringReader::new("x\r\ny\rz\n");
        let lines: Vec<_> = r.lines().collect::<Result<_>>().unwrap();
        assert_eq!(lines, ["x", "y", "z"]);
        assert_eq!(r.read().unwrap(), None);
    }
}
