//! `System.IO.MemoryStream` and `System.IO.BufferedStream`.

#[cfg(feature = "threading")]
use crate::IoFuture;
use crate::buffered::Buffered;
use crate::error;
use crate::stream::Stream;
use rustnet_system::{Exception, IDisposable, Result};
use std::io::{self, Read, Seek, SeekFrom, Write};

/// `System.IO.MemoryStream`: a stream over a byte buffer in memory.
///
/// ```
/// use rustnet_io::{MemoryStream, Stream};
/// use std::io::Write;
///
/// let mut ms = MemoryStream::new();
/// ms.write_all(b"abc")?;
/// ms.set_position(5)?;
/// ms.write_byte(b'!')?;                // the gap is zero-filled
/// assert_eq!(ms.to_array(), b"abc\0\0!");
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
#[derive(Clone)]
pub struct MemoryStream {
    buf: Vec<u8>,
    position: u64,
    /// `Some(max)` for a stream over a caller's buffer, which cannot grow.
    fixed_capacity: Option<usize>,
    writable: bool,
    exposable: bool,
    open: bool,
}

impl MemoryStream {
    /// `new MemoryStream()`: an empty, expandable stream.
    pub fn new() -> MemoryStream {
        Self::with_capacity(0)
    }

    /// `new MemoryStream(capacity)`
    pub fn with_capacity(capacity: usize) -> MemoryStream {
        MemoryStream {
            buf: Vec::with_capacity(capacity),
            position: 0,
            fixed_capacity: None,
            writable: true,
            exposable: true,
            open: true,
        }
    }

    /// `new MemoryStream(byte[] buffer)`: a writable stream over `buffer`
    /// that cannot grow beyond its length, as in .NET.
    pub fn from_buffer(buffer: Vec<u8>) -> MemoryStream {
        Self::from_buffer_writable(buffer, true)
    }

    /// `new MemoryStream(byte[] buffer, bool writable)`
    pub fn from_buffer_writable(buffer: Vec<u8>, writable: bool) -> MemoryStream {
        let capacity = buffer.len();
        MemoryStream {
            buf: buffer,
            position: 0,
            fixed_capacity: Some(capacity),
            writable,
            exposable: false,
            open: true,
        }
    }

    /// `new MemoryStream(byte[], int, int, bool writable, bool publiclyVisible)`
    /// for a whole buffer: `publicly_visible` allows [`get_buffer`](Self::get_buffer).
    pub fn from_buffer_with_visibility(buffer: Vec<u8>, writable: bool, publicly_visible: bool) -> MemoryStream {
        MemoryStream { exposable: publicly_visible, ..Self::from_buffer_writable(buffer, writable) }
    }

    /// `Capacity`
    pub fn capacity(&self) -> Result<usize> {
        self.ensure_open()?;
        Ok(self.fixed_capacity.unwrap_or_else(|| self.buf.capacity()))
    }

    /// `Capacity = value`
    pub fn set_capacity(&mut self, value: usize) -> Result<()> {
        self.ensure_open()?;
        if value < self.buf.len() {
            return Err(Exception::argument_out_of_range("value", "capacity was less than the current size."));
        }
        match self.fixed_capacity {
            Some(capacity) if capacity != value => Err(not_expandable()),
            Some(_) => Ok(()),
            None => {
                if value > self.buf.capacity() {
                    self.buf.reserve_exact(value - self.buf.len());
                } else {
                    self.buf.shrink_to(value);
                }
                Ok(())
            }
        }
    }

    /// `ToArray()`: a copy of the stream's contents (works after disposal,
    /// as in .NET).
    pub fn to_array(&self) -> Vec<u8> {
        self.buf.clone()
    }

    /// `GetBuffer()`: the contents without copying. Throws
    /// `UnauthorizedAccessException` for a stream over a caller's buffer
    /// that was not created publicly visible.
    pub fn get_buffer(&self) -> Result<&[u8]> {
        self.try_get_buffer()
            .ok_or_else(|| Exception::unauthorized_access("MemoryStream's internal buffer cannot be accessed."))
    }

    /// `TryGetBuffer(out ArraySegment<byte>)`
    pub fn try_get_buffer(&self) -> Option<&[u8]> {
        self.exposable.then_some(self.buf.as_slice())
    }

    /// `WriteTo(stream)`: writes the whole contents to `destination`.
    pub fn write_to(&self, destination: &mut dyn Write) -> Result<()> {
        self.ensure_open()?;
        destination.write_all(&self.buf)?;
        Ok(())
    }

    /// The buffer, consuming the stream.
    pub fn into_inner(self) -> Vec<u8> {
        self.buf
    }

    fn ensure_open(&self) -> Result<()> {
        if self.open { Ok(()) } else { Err(error::stream_closed()) }
    }

    fn ensure_writable(&self) -> Result<()> {
        self.ensure_open()?;
        if self.writable { Ok(()) } else { Err(error::unwritable()) }
    }

    fn grow_to(&mut self, len: usize) -> Result<()> {
        if let Some(capacity) = self.fixed_capacity {
            if len > capacity {
                return Err(not_expandable());
            }
        }
        if len > self.buf.len() {
            if self.fixed_capacity.is_none() && len > self.buf.capacity() {
                // .NET grows to max(256, 2 * capacity, needed).
                let target = len.max(256).max(self.buf.capacity().saturating_mul(2));
                self.buf.reserve(target - self.buf.len());
            }
            self.buf.resize(len, 0);
        }
        Ok(())
    }

    fn write_bytes(&mut self, data: &[u8]) -> Result<usize> {
        self.ensure_writable()?;
        let start = usize::try_from(self.position).map_err(|_| stream_too_long())?;
        let end = start.checked_add(data.len()).ok_or_else(stream_too_long)?;
        if end > self.buf.len() {
            self.grow_to(end)?;
        }
        self.buf[start..end].copy_from_slice(data);
        self.position = end as u64;
        Ok(data.len())
    }
}

fn not_expandable() -> Exception {
    Exception::not_supported("Memory stream is not expandable.")
}

fn stream_too_long() -> Exception {
    Exception::io("Stream was too long.")
}

impl Default for MemoryStream {
    fn default() -> Self {
        Self::new()
    }
}

impl From<Vec<u8>> for MemoryStream {
    /// An expandable, writable stream that starts with `bytes` at position 0.
    /// (Unlike [`MemoryStream::from_buffer`], it can grow.)
    fn from(bytes: Vec<u8>) -> Self {
        MemoryStream { buf: bytes, position: 0, fixed_capacity: None, writable: true, exposable: true, open: true }
    }
}

impl From<&[u8]> for MemoryStream {
    /// An expandable stream holding a copy of `bytes`.
    fn from(bytes: &[u8]) -> Self {
        Self::from(bytes.to_vec())
    }
}

impl From<MemoryStream> for Vec<u8> {
    fn from(stream: MemoryStream) -> Self {
        stream.buf
    }
}

impl std::fmt::Debug for MemoryStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MemoryStream").field("length", &self.buf.len()).field("position", &self.position).finish()
    }
}

impl Read for MemoryStream {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        self.ensure_open()?;
        let len = self.buf.len() as u64;
        if self.position >= len {
            return Ok(0);
        }
        let start = self.position as usize;
        let n = out.len().min(self.buf.len() - start);
        out[..n].copy_from_slice(&self.buf[start..start + n]);
        self.position += n as u64;
        Ok(n)
    }
}

impl Write for MemoryStream {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        Ok(self.write_bytes(data)?)
    }

    fn write_all(&mut self, data: &[u8]) -> io::Result<()> {
        self.write_bytes(data)?;
        Ok(())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Seek for MemoryStream {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.ensure_open()?;
        let target = match pos {
            SeekFrom::Start(n) => i128::from(n),
            SeekFrom::Current(d) => i128::from(self.position) + i128::from(d),
            SeekFrom::End(d) => self.buf.len() as i128 + i128::from(d),
        };
        if target < 0 {
            return Err(error::seek_before_begin().into());
        }
        self.position = u64::try_from(target).map_err(|_| stream_too_long())?;
        Ok(self.position)
    }
}

impl IDisposable for MemoryStream {
    /// `Dispose()`: further reads, writes and seeks throw
    /// `ObjectDisposedException`; [`MemoryStream::to_array`] still works.
    fn dispose(&mut self) {
        self.open = false;
    }
}

impl Stream for MemoryStream {
    fn can_read(&self) -> bool {
        self.open
    }

    fn can_write(&self) -> bool {
        self.open && self.writable
    }

    fn can_seek(&self) -> bool {
        self.open
    }

    fn length(&self) -> Result<u64> {
        self.ensure_open()?;
        Ok(self.buf.len() as u64)
    }

    fn position(&self) -> Result<u64> {
        self.ensure_open()?;
        Ok(self.position)
    }

    fn set_position(&mut self, value: u64) -> Result<()> {
        self.ensure_open()?;
        self.position = value;
        Ok(())
    }

    fn set_length(&mut self, value: u64) -> Result<()> {
        self.ensure_writable()?;
        let len = usize::try_from(value).map_err(|_| stream_too_long())?;
        if len > self.buf.len() {
            self.grow_to(len)?;
        } else {
            self.buf.truncate(len);
        }
        if self.position > value {
            self.position = value;
        }
        Ok(())
    }

    fn read_byte(&mut self) -> Result<Option<u8>> {
        self.ensure_open()?;
        let b = usize::try_from(self.position).ok().and_then(|p| self.buf.get(p).copied());
        if b.is_some() {
            self.position += 1;
        }
        Ok(b)
    }

    fn write_byte(&mut self, value: u8) -> Result<()> {
        self.write_bytes(&[value]).map(drop)
    }
}

#[cfg(feature = "threading")]
impl rustnet_system::IAsyncDisposable for MemoryStream {
    /// `DisposeAsync()`: the same as `Dispose()`.
    fn dispose_async(&mut self) -> rustnet_system::DisposeAsyncFuture<'_> {
        self.dispose();
        Box::pin(std::future::ready(()))
    }
}

/// `System.IO.BufferedStream`: adds a read/write buffer to another stream.
///
/// Useful over streams where each operation is expensive (network,
/// unbuffered files). [`FileStream`](crate::FileStream) is already
/// buffered.
///
/// After an asynchronous operation is canceled or dropped, the stream carries
/// on from where the underlying stream stopped. If that stream cannot seek,
/// buffered data that was being written may be lost.
pub struct BufferedStream<S: Stream> {
    core: Option<Buffered<S>>,
    /// An asynchronous operation on the underlying stream was abandoned, so
    /// the position the buffer assumes for it may be wrong.
    interrupted: bool,
    /// Whether that operation was a read.
    interrupted_read: bool,
}

impl<S: Stream> BufferedStream<S> {
    /// `new BufferedStream(stream)`, with a 4096-byte buffer.
    pub fn new(stream: S) -> Result<BufferedStream<S>> {
        Self::with_buffer_size(stream, 4096)
    }

    /// `new BufferedStream(stream, bufferSize)`
    pub fn with_buffer_size(stream: S, buffer_size: usize) -> Result<BufferedStream<S>> {
        if buffer_size == 0 {
            return Err(Exception::argument_out_of_range("bufferSize", "Positive number required."));
        }
        let seekable = stream.can_seek();
        let pos = if seekable { stream.position()? } else { 0 };
        // A buffer size of one still buffers in BufferedStream.
        let core = Buffered::new(stream, buffer_size.max(2), seekable, pos);
        Ok(BufferedStream { core: Some(core), interrupted: false, interrupted_read: false })
    }

    /// `UnderlyingStream`
    pub fn underlying_stream(&self) -> Result<&S> {
        Ok(&self.core()?.inner)
    }

    /// `BufferSize`
    pub fn buffer_size(&self) -> Result<usize> {
        Ok(self.core()?.buffer_size())
    }

    /// Flushes and returns the underlying stream, positioned at this
    /// stream's position.
    pub fn into_inner(mut self) -> Result<S> {
        self.core_mut()?;
        let mut core = self.core.take().ok_or_else(error::stream_closed)?;
        core.release()?;
        Ok(core.inner)
    }

    /// Whether an abandoned read may block the underlying stream for good (a
    /// pipe that nobody writes to). Disposing must not wait for that, and
    /// there is nothing to flush: a read starts by writing the buffer out.
    fn may_never_finish(&self) -> bool {
        self.interrupted && self.interrupted_read && self.core.as_ref().is_some_and(|c| !c.seekable)
    }

    fn core(&self) -> Result<&Buffered<S>> {
        self.core.as_ref().ok_or_else(error::stream_closed)
    }

    fn core_mut(&mut self) -> Result<&mut Buffered<S>> {
        let core = self.core.as_mut().ok_or_else(error::stream_closed)?;
        if self.interrupted {
            core.resync()?;
            self.interrupted = false;
        }
        Ok(core)
    }
}

impl<S: Stream> Read for BufferedStream<S> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let core = self.core_mut()?;
        if !core.inner.can_read() {
            return Err(error::unreadable().into());
        }
        core.read(buf)
    }
}

impl<S: Stream> Write for BufferedStream<S> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let core = self.core_mut()?;
        if !core.inner.can_write() {
            return Err(error::unwritable().into());
        }
        core.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.core_mut()?.flush()
    }
}

impl<S: Stream> Seek for BufferedStream<S> {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        Ok(self.core_mut()?.seek(pos)?)
    }
}

impl<S: Stream> IDisposable for BufferedStream<S> {
    /// Flushes (ignoring errors) and disposes the underlying stream.
    fn dispose(&mut self) {
        let endless_read = self.may_never_finish();
        if let Some(mut core) = self.core.take() {
            // After an abandoned operation, first find out what is left to write.
            if !endless_read && (!self.interrupted || core.resync().is_ok()) {
                let _ = core.flush();
            }
            core.inner.dispose();
        }
    }
}

impl<S: Stream> Drop for BufferedStream<S> {
    fn drop(&mut self) {
        self.dispose();
    }
}

impl<S: Stream> Stream for BufferedStream<S> {
    fn can_read(&self) -> bool {
        self.core.as_ref().is_some_and(|c| c.inner.can_read())
    }

    fn can_write(&self) -> bool {
        self.core.as_ref().is_some_and(|c| c.inner.can_write())
    }

    fn can_seek(&self) -> bool {
        self.core.as_ref().is_some_and(|c| c.inner.can_seek())
    }

    fn length(&self) -> Result<u64> {
        let core = self.core()?;
        let len = core.inner.length()?;
        Ok(if core.pending_write() > 0 { len.max(core.position()) } else { len })
    }

    fn position(&self) -> Result<u64> {
        let core = self.core()?;
        if !core.seekable {
            return Err(error::unseekable());
        }
        if self.interrupted && core.pending_write() == 0 {
            return Ok(core.inner.position()?.saturating_sub(core.unread() as u64));
        }
        Ok(core.position())
    }

    fn set_length(&mut self, value: u64) -> Result<()> {
        let core = self.core_mut()?;
        if !core.seekable {
            return Err(error::unseekable());
        }
        if !core.inner.can_write() {
            return Err(error::unwritable());
        }
        let position = core.prepare_set_length(value)?;
        core.inner.set_length(value)?;
        // The inner stream may have moved its position; resync.
        let target = position.min(value);
        core.inner.set_position(target)?;
        core.finish_set_length(target, target)
    }

    fn read_byte(&mut self) -> Result<Option<u8>> {
        let core = self.core_mut()?;
        if !core.inner.can_read() {
            return Err(error::unreadable());
        }
        Ok(core.read_byte()?)
    }

    #[cfg(feature = "threading")]
    fn read_async<'a>(&'a mut self, buffer: &'a mut [u8]) -> IoFuture<'a, usize> {
        let Some(core) = &mut self.core else { return IoFuture::from_exception(error::stream_closed()) };
        if !core.inner.can_read() {
            return IoFuture::from_exception(error::unreadable());
        }
        if !self.interrupted {
            if let Some(n) = core.try_read(buffer) {
                return IoFuture::from_result(Ok(n));
            }
        }
        IoFuture::new(async move {
            let core = self.start_async(true).await?;
            let result = core.read_async(buffer).await;
            self.interrupted = false;
            result
        })
    }

    #[cfg(feature = "threading")]
    fn write_async<'a>(&'a mut self, buffer: &'a [u8]) -> IoFuture<'a, ()> {
        let Some(core) = &mut self.core else { return IoFuture::from_exception(error::stream_closed()) };
        if !core.inner.can_write() {
            return IoFuture::from_exception(error::unwritable());
        }
        if !self.interrupted && core.can_buffer(buffer.len()) {
            return IoFuture::from_result(core.write_all(buffer).map_err(Exception::from));
        }
        IoFuture::new(async move {
            let core = self.start_async(false).await?;
            let result = core.write_async(buffer).await;
            self.interrupted = false;
            result
        })
    }

    #[cfg(feature = "threading")]
    fn flush_async(&mut self) -> IoFuture<'_, ()> {
        if self.core.is_none() {
            return IoFuture::from_exception(error::stream_closed());
        }
        IoFuture::new(async move {
            let core = self.start_async(false).await?;
            let result = core.flush_async().await;
            self.interrupted = false;
            result
        })
    }
}

#[cfg(feature = "threading")]
impl<S: Stream> BufferedStream<S> {
    /// The buffer, in step with the underlying stream, to run an operation on.
    /// Marks the operation as interrupted until the caller clears the mark,
    /// which it does not get to do if its future is dropped.
    async fn start_async(&mut self, reading: bool) -> Result<&mut Buffered<S>> {
        let core = self.core.as_mut().ok_or_else(error::stream_closed)?;
        if self.interrupted {
            // Waits for what the abandoned operation left behind, without blocking.
            core.inner.flush_async().await?;
            core.resync()?;
        }
        self.interrupted = true;
        self.interrupted_read = reading;
        Ok(core)
    }
}

#[cfg(feature = "threading")]
impl<S: Stream> rustnet_system::IAsyncDisposable for BufferedStream<S> {
    /// `DisposeAsync()`: flushes (ignoring errors) without blocking the
    /// caller, then disposes the underlying stream.
    fn dispose_async(&mut self) -> rustnet_system::DisposeAsyncFuture<'_> {
        Box::pin(async move {
            if self.core.is_some() && !self.may_never_finish() {
                let _ = self.flush_async().await;
            }
            self.dispose();
        })
    }
}
