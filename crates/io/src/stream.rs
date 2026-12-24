//! `System.IO.Stream`: the byte stream abstraction.

use crate::error;
#[cfg(feature = "threading")]
use crate::io_future::{Cooperate, IoFuture};
use rustnet_system::{Exception, IDisposable, Result};
#[cfg(feature = "threading")]
use rustnet_threading::CancellationToken;
use std::io::{self, Read, Seek, SeekFrom, Write};

/// `System.IO.SeekOrigin`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SeekOrigin {
    /// From the start of the stream.
    Begin,
    /// From the current position.
    Current,
    /// From the end of the stream.
    End,
}

impl SeekOrigin {
    /// The `std::io::SeekFrom` for `Seek(offset, origin)`.
    ///
    /// Throws `IOException` for a negative offset from [`SeekOrigin::Begin`],
    /// as `Stream.Seek` does.
    pub fn to_seek_from(self, offset: i64) -> Result<SeekFrom> {
        match self {
            SeekOrigin::Begin => u64::try_from(offset).map(SeekFrom::Start).map_err(|_| error::seek_before_begin()),
            SeekOrigin::Current => Ok(SeekFrom::Current(offset)),
            SeekOrigin::End => Ok(SeekFrom::End(offset)),
        }
    }
}

/// The buffer size `Stream.CopyTo` uses by default.
pub const DEFAULT_COPY_BUFFER_SIZE: usize = 81_920;

/// `System.IO.Stream`: a sequence of bytes that can be read, written and
/// sought, depending on the stream.
///
/// The byte transfer members come from the standard library, because Rust
/// already has them under the same names: `Read`, `Write`, `Flush` and
/// `Seek` are [`std::io::Read::read`], [`std::io::Write::write`],
/// [`std::io::Write::flush`] and [`std::io::Seek::seek`]. This trait adds
/// the rest of .NET's `Stream`. Every stream therefore also works with
/// anything that accepts `std::io` readers and writers.
///
/// An operation a stream does not support (writing to a read-only stream,
/// seeking a pipe) fails with `NotSupportedException`, as in .NET. The
/// `std::io` methods carry the exception inside their `io::Error`, and `?`
/// into [`rustnet_system::Result`] recovers it unchanged.
///
/// Streams are `Send`, because async code moves them between threads.
/// The `*_async` members need the `threading` feature.
///
/// ```
/// use rustnet_io::{MemoryStream, Stream};
/// use std::io::{Read, Write};
///
/// let mut stream = MemoryStream::new();
/// stream.write_all(b"hello")?;
/// stream.set_position(0)?;
/// let mut buffer = [0u8; 5];
/// stream.read_exactly(&mut buffer)?;
/// assert_eq!(&buffer, b"hello");
/// assert_eq!(stream.read_byte()?, None);
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
pub trait Stream: Read + Write + Seek + IDisposable + Send {
    /// `CanRead`
    fn can_read(&self) -> bool;

    /// `CanWrite`
    fn can_write(&self) -> bool;

    /// `CanSeek`
    fn can_seek(&self) -> bool;

    /// `CanTimeout`
    fn can_timeout(&self) -> bool {
        false
    }

    /// `Length`. Throws `NotSupportedException` when the stream cannot seek.
    fn length(&self) -> Result<u64>;

    /// `Position`. Throws `NotSupportedException` when the stream cannot seek.
    fn position(&self) -> Result<u64>;

    /// `Position = value`
    fn set_position(&mut self, value: u64) -> Result<()> {
        self.seek(SeekFrom::Start(value))?;
        Ok(())
    }

    /// `SetLength(value)`: truncates or extends the stream.
    fn set_length(&mut self, value: u64) -> Result<()>;

    /// `Seek(offset, origin)`: moves the position and returns the new one.
    fn seek_origin(&mut self, offset: i64, origin: SeekOrigin) -> Result<u64> {
        Ok(self.seek(origin.to_seek_from(offset)?)?)
    }

    /// `ReadByte()`: the next byte, or `None` at the end of the stream.
    fn read_byte(&mut self) -> Result<Option<u8>> {
        let mut byte = [0u8; 1];
        loop {
            match self.read(&mut byte) {
                Ok(0) => return Ok(None),
                Ok(_) => return Ok(Some(byte[0])),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e.into()),
            }
        }
    }

    /// `WriteByte(value)`
    fn write_byte(&mut self, value: u8) -> Result<()> {
        self.write_all(&[value])?;
        Ok(())
    }

    /// `ReadExactly(buffer)`: fills `buffer` completely or throws
    /// `EndOfStreamException`.
    fn read_exactly(&mut self, buffer: &mut [u8]) -> Result<()> {
        self.read_at_least(buffer, buffer.len(), true).map(drop)
    }

    /// `ReadAtLeast(buffer, minimumBytes, throwOnEndOfStream)`: reads until at
    /// least `minimum_bytes` bytes are in `buffer` and returns how many were
    /// read. At the end of the stream it throws `EndOfStreamException`, or
    /// returns the shorter count when `throw_on_end_of_stream` is false.
    fn read_at_least(
        &mut self,
        buffer: &mut [u8],
        minimum_bytes: usize,
        throw_on_end_of_stream: bool,
    ) -> Result<usize> {
        if minimum_bytes > buffer.len() {
            return Err(minimum_too_large(minimum_bytes, buffer.len()));
        }
        let mut total = 0;
        while total < minimum_bytes {
            match self.read(&mut buffer[total..]) {
                Ok(0) if throw_on_end_of_stream => return Err(Exception::end_of_stream()),
                Ok(0) => break,
                Ok(n) => total += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e.into()),
            }
        }
        Ok(total)
    }

    /// `CopyTo(destination)`: copies the rest of this stream to
    /// `destination` and returns the number of bytes copied.
    fn copy_to(&mut self, destination: &mut dyn Write) -> Result<u64> {
        self.copy_to_with_buffer_size(destination, DEFAULT_COPY_BUFFER_SIZE)
    }

    /// `CopyTo(destination, bufferSize)`
    fn copy_to_with_buffer_size(&mut self, destination: &mut dyn Write, buffer_size: usize) -> Result<u64> {
        if buffer_size == 0 {
            return Err(Exception::argument_out_of_range("bufferSize", "Positive number required."));
        }
        if !self.can_read() {
            return Err(error::unreadable());
        }
        let mut buffer = vec![0u8; buffer_size];
        let mut total = 0u64;
        loop {
            let n = match self.read(&mut buffer) {
                Ok(0) => return Ok(total),
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e.into()),
            };
            destination.write_all(&buffer[..n])?;
            total += n as u64;
        }
    }

    /// `ReadAsync(buffer)`: reads up to `buffer.len()` bytes and returns how
    /// many were read; 0 means the end of the stream.
    ///
    /// The default runs the synchronous read right away, which suits streams
    /// that never block. A stream over something slow should override this,
    /// [`write_async`](Self::write_async) and
    /// [`flush_async`](Self::flush_async), as [`FileStream`](crate::FileStream) does.
    #[cfg(feature = "threading")]
    fn read_async<'a>(&'a mut self, buffer: &'a mut [u8]) -> IoFuture<'a, usize> {
        IoFuture::from_result(read_retry(self, buffer).map_err(Exception::from))
    }

    /// `ReadAsync(buffer, cancellationToken)`
    #[cfg(feature = "threading")]
    fn read_async_with_token<'a>(&'a mut self, buffer: &'a mut [u8], token: &CancellationToken) -> IoFuture<'a, usize> {
        if token.is_cancellation_requested() {
            return IoFuture::from_canceled();
        }
        self.read_async(buffer).with_token(token)
    }

    /// `WriteAsync(buffer)`: writes all of `buffer`.
    #[cfg(feature = "threading")]
    fn write_async<'a>(&'a mut self, buffer: &'a [u8]) -> IoFuture<'a, ()> {
        IoFuture::from_result(self.write_all(buffer).map_err(Exception::from))
    }

    /// `WriteAsync(buffer, cancellationToken)`. After a cancellation, part of
    /// `buffer` may have been written, as in .NET.
    #[cfg(feature = "threading")]
    fn write_async_with_token<'a>(&'a mut self, buffer: &'a [u8], token: &CancellationToken) -> IoFuture<'a, ()> {
        if token.is_cancellation_requested() {
            return IoFuture::from_canceled();
        }
        self.write_async(buffer).with_token(token)
    }

    /// `FlushAsync()`
    #[cfg(feature = "threading")]
    fn flush_async(&mut self) -> IoFuture<'_, ()> {
        IoFuture::from_result(self.flush().map_err(Exception::from))
    }

    /// `FlushAsync(cancellationToken)`
    #[cfg(feature = "threading")]
    fn flush_async_with_token(&mut self, token: &CancellationToken) -> IoFuture<'_, ()> {
        if token.is_cancellation_requested() {
            return IoFuture::from_canceled();
        }
        self.flush_async().with_token(token)
    }

    /// `ReadExactlyAsync(buffer)`: fills `buffer` completely or throws
    /// `EndOfStreamException`.
    #[cfg(feature = "threading")]
    fn read_exactly_async<'a>(&'a mut self, buffer: &'a mut [u8]) -> IoFuture<'a, ()> {
        IoFuture::new(async move {
            let minimum_bytes = buffer.len();
            self.read_at_least_async(buffer, minimum_bytes, true).await.map(drop)
        })
    }

    /// `ReadExactlyAsync(buffer, cancellationToken)`
    #[cfg(feature = "threading")]
    fn read_exactly_async_with_token<'a>(
        &'a mut self,
        buffer: &'a mut [u8],
        token: &CancellationToken,
    ) -> IoFuture<'a, ()> {
        self.read_exactly_async(buffer).with_token(token)
    }

    /// `ReadAtLeastAsync(buffer, minimumBytes, throwOnEndOfStream)`: see
    /// [`read_at_least`](Self::read_at_least).
    #[cfg(feature = "threading")]
    fn read_at_least_async<'a>(
        &'a mut self,
        buffer: &'a mut [u8],
        minimum_bytes: usize,
        throw_on_end_of_stream: bool,
    ) -> IoFuture<'a, usize> {
        if minimum_bytes > buffer.len() {
            return IoFuture::from_exception(minimum_too_large(minimum_bytes, buffer.len()));
        }
        IoFuture::new(async move {
            let mut total = 0;
            let mut cooperate = Cooperate::default();
            while total < minimum_bytes {
                cooperate.step().await;
                match self.read_async(&mut buffer[total..]).await? {
                    0 if throw_on_end_of_stream => return Err(Exception::end_of_stream()),
                    0 => break,
                    n => total += n,
                }
            }
            Ok(total)
        })
    }

    /// `ReadAtLeastAsync(buffer, minimumBytes, throwOnEndOfStream, cancellationToken)`
    #[cfg(feature = "threading")]
    fn read_at_least_async_with_token<'a>(
        &'a mut self,
        buffer: &'a mut [u8],
        minimum_bytes: usize,
        throw_on_end_of_stream: bool,
        token: &CancellationToken,
    ) -> IoFuture<'a, usize> {
        self.read_at_least_async(buffer, minimum_bytes, throw_on_end_of_stream).with_token(token)
    }

    /// `CopyToAsync(destination)`: copies the rest of this stream to
    /// `destination` and returns the number of bytes copied. Like `CopyTo`,
    /// it does not flush `destination`.
    #[cfg(feature = "threading")]
    fn copy_to_async<'a>(&'a mut self, destination: &'a mut dyn Stream) -> IoFuture<'a, u64> {
        self.copy_to_async_with_buffer_size(destination, DEFAULT_COPY_BUFFER_SIZE)
    }

    /// `CopyToAsync(destination, cancellationToken)`
    #[cfg(feature = "threading")]
    fn copy_to_async_with_token<'a>(
        &'a mut self,
        destination: &'a mut dyn Stream,
        token: &CancellationToken,
    ) -> IoFuture<'a, u64> {
        self.copy_to_async(destination).with_token(token)
    }

    /// `CopyToAsync(destination, bufferSize)`
    #[cfg(feature = "threading")]
    fn copy_to_async_with_buffer_size<'a>(
        &'a mut self,
        destination: &'a mut dyn Stream,
        buffer_size: usize,
    ) -> IoFuture<'a, u64> {
        if buffer_size == 0 {
            return IoFuture::from_exception(Exception::argument_out_of_range(
                "bufferSize",
                "Positive number required.",
            ));
        }
        if !self.can_read() {
            return IoFuture::from_exception(error::unreadable());
        }
        if !destination.can_write() {
            return IoFuture::from_exception(error::unwritable());
        }
        IoFuture::new(async move {
            let mut buffer = vec![0u8; buffer_size];
            let mut total = 0u64;
            let mut cooperate = Cooperate::default();
            loop {
                cooperate.step().await;
                let n = self.read_async(&mut buffer).await?;
                if n == 0 {
                    return Ok(total);
                }
                destination.write_async(&buffer[..n]).await?;
                total += n as u64;
            }
        })
    }

    /// `CopyToAsync(destination, bufferSize, cancellationToken)`
    #[cfg(feature = "threading")]
    fn copy_to_async_with_buffer_size_and_token<'a>(
        &'a mut self,
        destination: &'a mut dyn Stream,
        buffer_size: usize,
        token: &CancellationToken,
    ) -> IoFuture<'a, u64> {
        self.copy_to_async_with_buffer_size(destination, buffer_size).with_token(token)
    }

    /// `Close()`: the same as `Dispose()`.
    fn close(&mut self) {
        self.dispose();
    }
}

fn minimum_too_large(minimum_bytes: usize, len: usize) -> Exception {
    Exception::argument_out_of_range(
        "minimumBytes",
        format!("minimumBytes ('{minimum_bytes}') must be less than or equal to '{len}'."),
    )
}

/// `read`, retried when a signal interrupts it.
pub(crate) fn read_retry<R: Read + ?Sized>(reader: &mut R, buf: &mut [u8]) -> io::Result<usize> {
    loop {
        match reader.read(buf) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            result => return result,
        }
    }
}

/// `Stream.Null`: a stream that reads nothing and discards what is written.
#[derive(Debug, Default, Clone, Copy)]
pub struct NullStream;

impl Read for NullStream {
    fn read(&mut self, _buf: &mut [u8]) -> io::Result<usize> {
        Ok(0)
    }
}

impl Write for NullStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Seek for NullStream {
    fn seek(&mut self, _pos: SeekFrom) -> io::Result<u64> {
        Ok(0)
    }
}

impl IDisposable for NullStream {
    fn dispose(&mut self) {}
}

impl Stream for NullStream {
    fn can_read(&self) -> bool {
        true
    }
    fn can_write(&self) -> bool {
        true
    }
    fn can_seek(&self) -> bool {
        true
    }
    fn length(&self) -> Result<u64> {
        Ok(0)
    }
    fn position(&self) -> Result<u64> {
        Ok(0)
    }
    fn set_length(&mut self, _value: u64) -> Result<()> {
        Ok(())
    }
}

/// Forwards every member through a mutable reference, so `&mut S` is a
/// stream too and can be handed to a reader or writer without giving the
/// stream away (.NET's `leaveOpen: true`).
impl<S: Stream + ?Sized> Stream for &mut S {
    fn can_read(&self) -> bool {
        (**self).can_read()
    }
    fn can_write(&self) -> bool {
        (**self).can_write()
    }
    fn can_seek(&self) -> bool {
        (**self).can_seek()
    }
    fn can_timeout(&self) -> bool {
        (**self).can_timeout()
    }
    fn length(&self) -> Result<u64> {
        (**self).length()
    }
    fn position(&self) -> Result<u64> {
        (**self).position()
    }
    fn set_position(&mut self, value: u64) -> Result<()> {
        (**self).set_position(value)
    }
    fn set_length(&mut self, value: u64) -> Result<()> {
        (**self).set_length(value)
    }
    fn read_byte(&mut self) -> Result<Option<u8>> {
        (**self).read_byte()
    }
    fn write_byte(&mut self, value: u8) -> Result<()> {
        (**self).write_byte(value)
    }
    #[cfg(feature = "threading")]
    fn read_async<'a>(&'a mut self, buffer: &'a mut [u8]) -> IoFuture<'a, usize> {
        (**self).read_async(buffer)
    }
    #[cfg(feature = "threading")]
    fn write_async<'a>(&'a mut self, buffer: &'a [u8]) -> IoFuture<'a, ()> {
        (**self).write_async(buffer)
    }
    #[cfg(feature = "threading")]
    fn flush_async(&mut self) -> IoFuture<'_, ()> {
        (**self).flush_async()
    }
}

/// Forwards every member through a box, so `Box<dyn Stream>` is a stream.
impl<S: Stream + ?Sized> Stream for Box<S> {
    fn can_read(&self) -> bool {
        (**self).can_read()
    }
    fn can_write(&self) -> bool {
        (**self).can_write()
    }
    fn can_seek(&self) -> bool {
        (**self).can_seek()
    }
    fn can_timeout(&self) -> bool {
        (**self).can_timeout()
    }
    fn length(&self) -> Result<u64> {
        (**self).length()
    }
    fn position(&self) -> Result<u64> {
        (**self).position()
    }
    fn set_position(&mut self, value: u64) -> Result<()> {
        (**self).set_position(value)
    }
    fn set_length(&mut self, value: u64) -> Result<()> {
        (**self).set_length(value)
    }
    fn read_byte(&mut self) -> Result<Option<u8>> {
        (**self).read_byte()
    }
    fn write_byte(&mut self, value: u8) -> Result<()> {
        (**self).write_byte(value)
    }
    #[cfg(feature = "threading")]
    fn read_async<'a>(&'a mut self, buffer: &'a mut [u8]) -> IoFuture<'a, usize> {
        (**self).read_async(buffer)
    }
    #[cfg(feature = "threading")]
    fn write_async<'a>(&'a mut self, buffer: &'a [u8]) -> IoFuture<'a, ()> {
        (**self).write_async(buffer)
    }
    #[cfg(feature = "threading")]
    fn flush_async(&mut self) -> IoFuture<'_, ()> {
        (**self).flush_async()
    }
}
