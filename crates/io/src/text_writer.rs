//! `System.IO.TextWriter`, `StreamWriter` and `StringWriter`.

use crate::error;
use crate::file_stream::{FileAccess, FileMode, FileShare, FileStream, FileStreamOptions};
use crate::stream::Stream;
#[cfg(feature = "threading")]
use crate::text_reader::MAX_ASYNC_BUFFER_SIZE;
#[cfg(feature = "threading")]
use crate::{AsyncTextWriter, IoFuture};
use rustnet_system::{Encoding, Exception, IDisposable, Result};
use std::fmt::{self, Display};
use std::io::Write;

/// `Environment.NewLine`.
pub const NEW_LINE: &str = if cfg!(windows) { "\r\n" } else { "\n" };

/// `System.IO.TextWriter`: writes text.
///
/// .NET's many `Write` overloads are one generic [`write`](Self::write)
/// taking anything `Display`, and the formatting overloads are the
/// standard `write!` and `writeln!` macros, which work on every
/// `TextWriter` and return [`rustnet_system::Result`]. (`writeln!` always
/// ends the line with `\n`; [`write_line`](Self::write_line) uses
/// [`new_line`](Self::new_line).)
///
/// ```
/// use rustnet_io::{StringWriter, TextWriter};
///
/// let mut writer = StringWriter::new();
/// writer.write("total: ")?;
/// writer.write(42)?;
/// writer.write_line_empty()?;
/// write!(writer, "{:>5}|", 3.5)?;
/// assert_eq!(writer.to_string(), format!("total: 42{}  3.5|", rustnet_io::NEW_LINE));
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
pub trait TextWriter {
    /// `Write(string)`: writes text as is.
    fn write_str(&mut self, value: &str) -> Result<()>;

    /// `NewLine`: the line terminator `write_line` uses
    /// (`Environment.NewLine` by default).
    fn new_line(&self) -> &str;

    /// `NewLine = value`
    fn set_new_line(&mut self, value: &str);

    /// `Encoding`: the encoding the text ends up in.
    fn encoding(&self) -> Encoding;

    /// `Flush()`: pushes buffered text to the underlying device.
    fn flush(&mut self) -> Result<()> {
        Ok(())
    }

    /// `Write(char)`
    fn write_char(&mut self, value: char) -> Result<()> {
        self.write_str(value.encode_utf8(&mut [0u8; 4]))
    }

    /// `Write(value)`: writes the `Display` form of any value.
    fn write<T: Display>(&mut self, value: T) -> Result<()>
    where
        Self: Sized,
    {
        self.write_fmt(format_args!("{value}"))
    }

    /// `WriteLine(value)`: writes the value and then [`new_line`](Self::new_line).
    fn write_line<T: Display>(&mut self, value: T) -> Result<()>
    where
        Self: Sized,
    {
        self.write_fmt(format_args!("{value}"))?;
        self.write_new_line()
    }

    /// `WriteLine()`: writes just the line terminator.
    fn write_line_empty(&mut self) -> Result<()> {
        self.write_new_line()
    }

    /// Writes [`new_line`](Self::new_line).
    #[doc(hidden)]
    fn write_new_line(&mut self) -> Result<()>;

    /// `Write(format, args)`: the target of `write!` and `writeln!`.
    fn write_fmt(&mut self, args: fmt::Arguments<'_>) -> Result<()> {
        if let Some(s) = args.as_str() {
            return self.write_str(s);
        }
        struct Adapter<'a, W: ?Sized> {
            writer: &'a mut W,
            error: Option<Exception>,
        }
        impl<W: TextWriter + ?Sized> fmt::Write for Adapter<'_, W> {
            fn write_str(&mut self, s: &str) -> fmt::Result {
                self.writer.write_str(s).map_err(|e| {
                    self.error = Some(e);
                    fmt::Error
                })
            }
        }
        let mut adapter = Adapter { writer: self, error: None };
        match fmt::write(&mut adapter, args) {
            Ok(()) => Ok(()),
            Err(_) => Err(adapter.error.unwrap_or_else(display_failed)),
        }
    }
}

fn display_failed() -> Exception {
    Exception::format("A Display implementation returned an error.")
}

/// The default buffer size of `StreamWriter`, in bytes.
const DEFAULT_BUFFER_SIZE: usize = 4096;

/// `System.IO.StreamWriter`: writes text to a byte stream in a given
/// encoding (UTF-8 without a byte order mark by default).
///
/// Text is buffered; call [`flush`](TextWriter::flush) to observe write
/// errors. Dropping the writer flushes too, ignoring errors.
///
/// ```
/// use rustnet_io::{MemoryStream, StreamWriter, TextWriter};
///
/// let mut writer = StreamWriter::new(MemoryStream::new());
/// writer.set_new_line("\n");
/// writer.write_line("first")?;
/// writeln!(writer, "{} + {} = {}", 1, 2, 1 + 2)?;
/// let bytes = writer.into_inner()?.to_array();
/// assert_eq!(bytes, b"first\n1 + 2 = 3\n");
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
pub struct StreamWriter<W: Write = FileStream> {
    inner: Option<W>,
    encoding: Encoding,
    buf: Vec<u8>,
    capacity: usize,
    new_line: String,
    auto_flush: bool,
    preamble_pending: bool,
    /// Whether asynchronous writes may enlarge the buffer: the caller did not
    /// choose its size.
    #[cfg(feature = "threading")]
    grow: bool,
}

impl<W: Write> StreamWriter<W> {
    fn with_default_buffer(stream: W, encoding: Encoding) -> StreamWriter<W> {
        #[allow(unused_mut)]
        let mut writer = Self::with_options(stream, encoding, DEFAULT_BUFFER_SIZE);
        #[cfg(feature = "threading")]
        {
            writer.grow = true;
        }
        writer
    }

    /// `new StreamWriter(stream)`: UTF-8 without a byte order mark.
    pub fn new(stream: W) -> StreamWriter<W> {
        Self::with_default_buffer(stream, Encoding::DEFAULT)
    }

    /// `new StreamWriter(stream, encoding)`: the encoding's preamble (if
    /// any) is written before the first text.
    pub fn with_encoding(stream: W, encoding: Encoding) -> StreamWriter<W> {
        Self::with_default_buffer(stream, encoding)
    }

    /// `new StreamWriter(stream, encoding, bufferSize)`
    pub fn with_options(stream: W, encoding: Encoding, buffer_size: usize) -> StreamWriter<W> {
        let capacity = buffer_size.max(128);
        StreamWriter {
            inner: Some(stream),
            encoding,
            buf: Vec::with_capacity(capacity),
            capacity,
            new_line: NEW_LINE.to_owned(),
            auto_flush: false,
            preamble_pending: !encoding.get_preamble().is_empty(),
            #[cfg(feature = "threading")]
            grow: false,
        }
    }

    /// `AutoFlush`
    pub fn auto_flush(&self) -> bool {
        self.auto_flush
    }

    /// `AutoFlush = value`: flush the buffer and the stream after every write.
    pub fn set_auto_flush(&mut self, value: bool) -> Result<()> {
        self.auto_flush = value;
        if value { TextWriter::flush(self) } else { Ok(()) }
    }

    /// `BaseStream`
    pub fn base_stream(&self) -> Result<&W> {
        self.inner.as_ref().ok_or_else(error::writer_closed)
    }

    /// Flushes and returns the underlying stream.
    pub fn into_inner(mut self) -> Result<W> {
        self.flush_buffer(true)?;
        Ok(self.inner.take().expect("checked by flush_buffer"))
    }

    fn flush_buffer(&mut self, flush_stream: bool) -> Result<()> {
        let inner = self.inner.as_mut().ok_or_else(error::writer_closed)?;
        if self.preamble_pending {
            self.preamble_pending = false;
            inner.write_all(self.encoding.get_preamble())?;
        }
        if !self.buf.is_empty() {
            // Clear first: on failure the text is dropped, as .NET does.
            let result = inner.write_all(&self.buf);
            self.buf.clear();
            result?;
        }
        if flush_stream {
            inner.flush()?;
        }
        Ok(())
    }
}

impl StreamWriter<FileStream> {
    /// `new StreamWriter(path)`: creates or truncates the file; UTF-8
    /// without a byte order mark.
    pub fn from_path(path: &str) -> Result<StreamWriter<FileStream>> {
        Self::from_path_with_encoding(path, false, Encoding::DEFAULT)
    }

    /// `new StreamWriter(path, append)`
    pub fn from_path_append(path: &str, append: bool) -> Result<StreamWriter<FileStream>> {
        Self::from_path_with_encoding(path, append, Encoding::DEFAULT)
    }

    /// `new StreamWriter(path, append, encoding)`. When appending to a
    /// non-empty file the preamble is not written again.
    pub fn from_path_with_encoding(path: &str, append: bool, encoding: Encoding) -> Result<StreamWriter<FileStream>> {
        let mode = if append { FileMode::Append } else { FileMode::Create };
        let options = FileStreamOptions::new(mode, FileAccess::Write).with_share(FileShare::READ).with_buffer_size(0);
        Self::from_path_with_options(path, encoding, &options)
    }

    /// `new StreamWriter(path, encoding, FileStreamOptions)`
    pub fn from_path_with_options(
        path: &str,
        encoding: Encoding,
        options: &FileStreamOptions,
    ) -> Result<StreamWriter<FileStream>> {
        if !options.access.can_write() {
            return Err(Exception::argument("options", "Stream was not writable."));
        }
        let stream = FileStream::with_options(path, options)?;
        let at_start = !stream.can_seek() || stream.position()? == 0;
        let mut writer = Self::with_default_buffer(stream, encoding);
        writer.preamble_pending &= at_start;
        Ok(writer)
    }
}

impl<W: Write> TextWriter for StreamWriter<W> {
    fn write_str(&mut self, value: &str) -> Result<()> {
        if self.inner.is_none() {
            return Err(error::writer_closed());
        }
        if self.encoding.code_page() == Encoding::DEFAULT.code_page() {
            if self.preamble_pending || self.buf.len() + value.len() > self.capacity {
                self.flush_buffer(false)?;
            }
            if value.len() >= self.capacity {
                let inner = self.inner.as_mut().expect("checked");
                inner.write_all(value.as_bytes())?;
            } else {
                self.buf.extend_from_slice(value.as_bytes());
            }
        } else {
            self.encoding.get_bytes_into(value, &mut self.buf);
            if self.buf.len() >= self.capacity {
                self.flush_buffer(false)?;
            }
        }
        if self.auto_flush {
            self.flush_buffer(true)?;
        }
        Ok(())
    }

    fn write_new_line(&mut self) -> Result<()> {
        let new_line = std::mem::take(&mut self.new_line);
        let result = self.write_str(&new_line);
        self.new_line = new_line;
        result
    }

    fn new_line(&self) -> &str {
        &self.new_line
    }

    fn set_new_line(&mut self, value: &str) {
        value.clone_into(&mut self.new_line);
    }

    fn encoding(&self) -> Encoding {
        self.encoding
    }

    fn flush(&mut self) -> Result<()> {
        self.flush_buffer(true)
    }
}

/// Writing asynchronously: text is encoded into the buffer right away, and
/// awaiting the future writes the buffer to the stream if it is full.
#[cfg(feature = "threading")]
impl<W: Stream> StreamWriter<W> {
    /// Appends encoded text to the buffer, whatever its size.
    fn push(&mut self, text: &str) {
        if self.encoding.code_page() == Encoding::DEFAULT.code_page() {
            self.buf.extend_from_slice(text.as_bytes());
        } else {
            self.encoding.get_bytes_into(text, &mut self.buf);
        }
    }

    fn push_fmt(&mut self, args: fmt::Arguments<'_>) -> Result<()> {
        struct Adapter<'a, W: Stream>(&'a mut StreamWriter<W>);
        impl<W: Stream> fmt::Write for Adapter<'_, W> {
            fn write_str(&mut self, s: &str) -> fmt::Result {
                self.0.push(s);
                Ok(())
            }
        }
        if self.inner.is_none() {
            return Err(error::writer_closed());
        }
        let len = self.buf.len();
        fmt::write(&mut Adapter(self), args).map_err(|_| {
            self.buf.truncate(len);
            display_failed()
        })
    }

    /// Writes the buffer out if it is full or the writer flushes after every write.
    fn after_push(&mut self) -> IoFuture<'_, ()> {
        if self.auto_flush || self.buf.len() >= self.capacity {
            let flush_stream = self.auto_flush;
            if self.grow && !flush_stream && self.capacity < MAX_ASYNC_BUFFER_SIZE {
                // Each write may cost a thread switch, so make them rarer.
                self.capacity *= 2;
            }
            IoFuture::new(self.flush_buffer_async(flush_stream))
        } else {
            IoFuture::from_result(Ok(()))
        }
    }

    async fn flush_buffer_async(&mut self, flush_stream: bool) -> Result<()> {
        let inner = self.inner.as_mut().ok_or_else(error::writer_closed)?;
        if self.preamble_pending {
            self.preamble_pending = false;
            self.buf.splice(..0, self.encoding.get_preamble().iter().copied());
        }
        if !self.buf.is_empty() {
            // Take the text first: on failure it is dropped, as .NET does.
            let mut bytes = std::mem::take(&mut self.buf);
            let result = inner.write_async(&bytes).await;
            bytes.clear();
            self.buf = bytes;
            result?;
        }
        if flush_stream {
            inner.flush_async().await?;
        }
        Ok(())
    }
}

/// ```
/// use rustnet_io::{AsyncTextWriter, MemoryStream, StreamWriter, TextWriter};
/// use rustnet_threading::Task;
///
/// # Task::run(async {
/// let mut writer = StreamWriter::new(MemoryStream::new());
/// writer.set_new_line("\n");
/// writer.write_async("total: ").await?;
/// writer.write_line_async(42).await?;
/// writer.flush_async().await?;
/// assert_eq!(writer.base_stream()?.to_array(), b"total: 42\n");
/// # Ok(()) }).result().unwrap();
/// ```
#[cfg(feature = "threading")]
impl<W: Stream> AsyncTextWriter for StreamWriter<W> {
    fn write_str_async<'a>(&'a mut self, value: &'a str) -> IoFuture<'a, ()> {
        if self.inner.is_none() {
            return IoFuture::from_exception(error::writer_closed());
        }
        if value.len() >= self.capacity && self.encoding.code_page() == Encoding::DEFAULT.code_page() {
            // Skip the buffer: the text is already in the right encoding.
            return IoFuture::new(async move {
                self.flush_buffer_async(false).await?;
                let inner = self.inner.as_mut().ok_or_else(error::writer_closed)?;
                inner.write_async(value.as_bytes()).await?;
                if self.auto_flush {
                    inner.flush_async().await?;
                }
                Ok(())
            });
        }
        self.push(value);
        self.after_push()
    }

    fn write_fmt_async(&mut self, args: fmt::Arguments<'_>) -> IoFuture<'_, ()> {
        match self.push_fmt(args) {
            Ok(()) => self.after_push(),
            Err(e) => IoFuture::from_exception(e),
        }
    }

    fn write_line_async<T: Display>(&mut self, value: T) -> IoFuture<'_, ()> {
        if let Err(e) = self.push_fmt(format_args!("{value}")) {
            return IoFuture::from_exception(e);
        }
        self.write_line_empty_async()
    }

    fn write_line_empty_async(&mut self) -> IoFuture<'_, ()> {
        if self.inner.is_none() {
            return IoFuture::from_exception(error::writer_closed());
        }
        let new_line = std::mem::take(&mut self.new_line);
        self.push(&new_line);
        self.new_line = new_line;
        self.after_push()
    }

    fn flush_async(&mut self) -> IoFuture<'_, ()> {
        IoFuture::new(self.flush_buffer_async(true))
    }
}

#[cfg(feature = "threading")]
impl<W: Stream> rustnet_system::IAsyncDisposable for StreamWriter<W> {
    /// `DisposeAsync()`: flushes (ignoring errors) without blocking the
    /// caller, then closes the stream.
    fn dispose_async(&mut self) -> rustnet_system::DisposeAsyncFuture<'_> {
        Box::pin(async move {
            if self.inner.is_some() {
                let _ = self.flush_buffer_async(true).await;
                self.inner = None;
            }
        })
    }
}

impl<W: Write> IDisposable for StreamWriter<W> {
    /// `Dispose()`: flushes (ignoring errors) and closes the stream.
    fn dispose(&mut self) {
        if self.inner.is_some() {
            let _ = self.flush_buffer(true);
            self.inner = None;
        }
    }
}

impl<W: Write> Drop for StreamWriter<W> {
    fn drop(&mut self) {
        self.dispose();
    }
}

impl<W: Write> fmt::Debug for StreamWriter<W> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StreamWriter").field("encoding", &self.encoding).field("buffered", &self.buf.len()).finish()
    }
}

/// `System.IO.StringWriter`: a [`TextWriter`] that builds a string.
#[derive(Debug, Clone)]
pub struct StringWriter {
    buf: String,
    new_line: String,
}

impl StringWriter {
    /// `new StringWriter()`
    pub fn new() -> StringWriter {
        StringWriter { buf: String::new(), new_line: NEW_LINE.to_owned() }
    }

    /// A writer that appends to an existing string.
    pub fn from_string(s: String) -> StringWriter {
        StringWriter { buf: s, new_line: NEW_LINE.to_owned() }
    }

    /// The text written so far.
    pub fn as_str(&self) -> &str {
        &self.buf
    }

    /// The text written, consuming the writer.
    pub fn into_string(self) -> String {
        self.buf
    }
}

impl Default for StringWriter {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for StringWriter {
    /// `ToString()`: the text written so far.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.buf)
    }
}

impl TextWriter for StringWriter {
    fn write_str(&mut self, value: &str) -> Result<()> {
        self.buf.push_str(value);
        Ok(())
    }

    fn write_char(&mut self, value: char) -> Result<()> {
        self.buf.push(value);
        Ok(())
    }

    fn write_new_line(&mut self) -> Result<()> {
        self.buf.push_str(&self.new_line);
        Ok(())
    }

    fn new_line(&self) -> &str {
        &self.new_line
    }

    fn set_new_line(&mut self, value: &str) {
        value.clone_into(&mut self.new_line);
    }

    /// `Encoding`: UTF-16 (`Encoding.Unicode`), as in .NET.
    fn encoding(&self) -> Encoding {
        Encoding::UNICODE
    }
}

impl IDisposable for StringWriter {
    fn dispose(&mut self) {}
}

#[cfg(feature = "threading")]
impl AsyncTextWriter for StringWriter {
    fn write_str_async<'a>(&'a mut self, value: &'a str) -> IoFuture<'a, ()> {
        IoFuture::from_result(self.write_str(value))
    }

    fn write_fmt_async(&mut self, args: fmt::Arguments<'_>) -> IoFuture<'_, ()> {
        IoFuture::from_result(self.write_fmt(args))
    }

    fn write_line_empty_async(&mut self) -> IoFuture<'_, ()> {
        IoFuture::from_result(self.write_line_empty())
    }

    fn flush_async(&mut self) -> IoFuture<'_, ()> {
        IoFuture::from_result(Ok(()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MemoryStream;

    #[test]
    fn writes_preamble_and_encodes() {
        let mut w = StreamWriter::with_encoding(MemoryStream::new(), Encoding::UNICODE);
        w.write("hi").unwrap();
        assert_eq!(w.into_inner().unwrap().to_array(), [0xFF, 0xFE, b'h', 0, b'i', 0]);
        let mut w = StreamWriter::with_encoding(MemoryStream::new(), Encoding::UTF8);
        w.flush().unwrap();
        assert_eq!(w.into_inner().unwrap().to_array(), [0xEF, 0xBB, 0xBF]);
    }

    #[test]
    fn preamble_precedes_a_large_first_write() {
        let mut w = StreamWriter::with_options(MemoryStream::new(), Encoding::UTF8, 128);
        w.write_str(&"x".repeat(128)).unwrap();
        let bytes = w.into_inner().unwrap().to_array();
        assert_eq!(&bytes[..3], [0xEF, 0xBB, 0xBF]);
        assert_eq!(bytes.len(), 131);
    }

    #[test]
    fn large_and_small_writes_keep_order() {
        let mut w = StreamWriter::with_options(MemoryStream::new(), Encoding::DEFAULT, 128);
        let big = "x".repeat(1000);
        w.write("a").unwrap();
        w.write(&big).unwrap();
        w.write_char('é').unwrap();
        w.write(1.5).unwrap();
        let out = String::from_utf8(w.into_inner().unwrap().to_array()).unwrap();
        assert_eq!(out, format!("a{big}é1.5"));
    }

    #[test]
    fn auto_flush_and_write_line() {
        let mut w = StreamWriter::new(MemoryStream::new());
        w.set_auto_flush(true).unwrap();
        w.set_new_line("|");
        w.write_line("x").unwrap();
        writeln!(w, "{}", 7).unwrap();
        // `writeln!` always ends with "\n"; `write_line` uses NewLine.
        assert_eq!(w.base_stream().unwrap().to_array(), b"x|7\n");
    }

    #[test]
    fn display_errors_become_format_exceptions() {
        struct Bad;
        impl fmt::Display for Bad {
            fn fmt(&self, _: &mut fmt::Formatter<'_>) -> fmt::Result {
                Err(fmt::Error)
            }
        }
        let mut w = StringWriter::new();
        assert_eq!(w.write(Bad).unwrap_err().kind(), &rustnet_system::ExceptionKind::FormatException);
    }

    #[test]
    fn disposed_writer_throws() {
        let mut w = StreamWriter::new(MemoryStream::new());
        w.dispose();
        assert_eq!(w.write("x").unwrap_err().kind(), &rustnet_system::ExceptionKind::ObjectDisposedException);
    }
}
