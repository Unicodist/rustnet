//! The read/write buffer shared by `FileStream` and `BufferedStream`, the
//! same strategy as .NET's `BufferedFileStreamStrategy`: one buffer that
//! holds either unread data or unwritten data, never both.

use crate::error;
use crate::stream::Stream;
use rustnet_system::{Exception, Result};
use std::io::{self, Read, Seek, SeekFrom, Write};

pub(crate) struct Buffered<T> {
    pub(crate) inner: T,
    buf: Vec<u8>,
    capacity: usize,
    read_pos: usize,
    read_len: usize,
    write_pos: usize,
    /// The position of `inner` (only meaningful when `seekable`).
    pos: u64,
    pub(crate) seekable: bool,
    /// For `FileMode.Append`: the position data may not be overwritten before.
    pub(crate) append_start: Option<u64>,
}

impl<T: Read + Write + Seek> Buffered<T> {
    pub(crate) fn new(inner: T, capacity: usize, seekable: bool, pos: u64) -> Self {
        // A buffer of 0 or 1 byte means "unbuffered", as in .NET.
        let capacity = if capacity <= 1 { 0 } else { capacity };
        Self {
            inner,
            buf: Vec::new(),
            capacity,
            read_pos: 0,
            read_len: 0,
            write_pos: 0,
            pos,
            seekable,
            append_start: None,
        }
    }

    pub(crate) fn buffer_size(&self) -> usize {
        self.capacity
    }

    /// Makes `buf` at least `len` bytes. The async members may make it
    /// longer than `capacity`.
    fn ensure_buffer(&mut self, len: usize) {
        if self.buf.len() < len {
            self.buf.resize(len, 0);
        }
    }

    /// Serves a read from the buffer, without I/O. `None` when it needs I/O.
    #[cfg(feature = "threading")]
    pub(crate) fn try_read(&mut self, out: &mut [u8]) -> Option<usize> {
        if out.is_empty() {
            return Some(0);
        }
        if self.write_pos > 0 || self.read_pos == self.read_len {
            return None;
        }
        Some(self.take_read(out))
    }

    /// Whether [`write`](Self::write) would only copy `len` bytes to the buffer.
    #[cfg(feature = "threading")]
    pub(crate) fn can_buffer(&self, len: usize) -> bool {
        self.read_pos == self.read_len && len < self.capacity && self.write_pos + len <= self.capacity
    }

    /// Reads up to `max(len, capacity)` bytes ahead into the buffer and
    /// returns how many. Data read this way stays available to the next
    /// read, whoever asked for it.
    #[cfg(feature = "threading")]
    pub(crate) fn fill(&mut self, len: usize) -> io::Result<usize> {
        self.flush_write()?;
        if self.read_pos == self.read_len {
            let len = len.max(self.capacity);
            self.read_pos = 0;
            self.read_len = 0;
            self.ensure_buffer(len);
            let n = crate::stream::read_retry(&mut self.inner, &mut self.buf[..len])?;
            self.pos += n as u64;
            self.read_len = n;
        }
        Ok(self.read_len - self.read_pos)
    }

    #[cfg(feature = "threading")]
    pub(crate) fn write_all(&mut self, mut data: &[u8]) -> io::Result<()> {
        while !data.is_empty() {
            match self.write(data) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(n) => data = &data[n..],
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    fn take_read(&mut self, out: &mut [u8]) -> usize {
        let n = out.len().min(self.read_len - self.read_pos);
        out[..n].copy_from_slice(&self.buf[self.read_pos..self.read_pos + n]);
        self.read_pos += n;
        n
    }

    /// The logical position: the inner position adjusted for buffered data.
    pub(crate) fn position(&self) -> u64 {
        self.pos - (self.read_len - self.read_pos) as u64 + self.write_pos as u64
    }

    /// Bytes read ahead but not consumed yet.
    pub(crate) fn unread(&self) -> usize {
        self.read_len - self.read_pos
    }

    /// Bytes written but not yet passed to `inner`.
    pub(crate) fn pending_write(&self) -> usize {
        self.write_pos
    }

    pub(crate) fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        if self.write_pos > 0 {
            self.flush_write()?;
        }
        if self.read_pos == self.read_len {
            if self.capacity == 0 || out.len() >= self.capacity {
                let n = self.inner.read(out)?;
                self.pos += n as u64;
                self.read_pos = 0;
                self.read_len = 0;
                return Ok(n);
            }
            self.ensure_buffer(self.capacity);
            let n = self.inner.read(&mut self.buf[..self.capacity])?;
            self.pos += n as u64;
            self.read_pos = 0;
            self.read_len = n;
            if n == 0 {
                return Ok(0);
            }
        }
        Ok(self.take_read(out))
    }

    /// `ReadByte` without going through a one-byte slice copy.
    pub(crate) fn read_byte(&mut self) -> io::Result<Option<u8>> {
        if self.read_pos < self.read_len {
            let b = self.buf[self.read_pos];
            self.read_pos += 1;
            return Ok(Some(b));
        }
        let mut one = [0u8; 1];
        loop {
            match self.read(&mut one) {
                Ok(0) => return Ok(None),
                Ok(_) => return Ok(Some(one[0])),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
    }

    /// Drops unread buffered data, moving `inner` back so its position is
    /// the logical position again.
    fn discard_read(&mut self) -> io::Result<()> {
        let unread = self.read_len - self.read_pos;
        if unread > 0 {
            if !self.seekable {
                return Err(Exception::not_supported(
                    "Cannot write to a BufferedStream while the read buffer is not empty if the underlying stream \
                     is not seekable. Ensure that the stream underlying this BufferedStream can seek or avoid \
                     interleaving read and write operations on this BufferedStream.",
                )
                .into());
            }
            self.inner.seek(SeekFrom::Current(-(unread as i64)))?;
            self.pos -= unread as u64;
        }
        self.read_pos = 0;
        self.read_len = 0;
        Ok(())
    }

    pub(crate) fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if self.read_len > 0 {
            self.discard_read()?;
        }
        if self.capacity == 0 {
            let n = self.inner.write(data)?;
            self.pos += n as u64;
            return Ok(n);
        }
        if self.write_pos + data.len() > self.capacity {
            self.flush_write()?;
        }
        if data.len() >= self.capacity {
            self.inner.write_all(data)?;
            self.pos += data.len() as u64;
        } else {
            self.ensure_buffer(self.capacity);
            self.buf[self.write_pos..self.write_pos + data.len()].copy_from_slice(data);
            self.write_pos += data.len();
        }
        Ok(data.len())
    }

    /// Passes buffered writes to `inner` (without flushing `inner` itself).
    pub(crate) fn flush_write(&mut self) -> io::Result<()> {
        if self.write_pos > 0 {
            let n = self.write_pos;
            // Clear first so a failed write does not leave the data queued for
            // a second attempt at a wrong position.
            self.write_pos = 0;
            self.inner.write_all(&self.buf[..n])?;
            self.pos += n as u64;
        }
        Ok(())
    }

    /// `Flush()`: buffered writes go to `inner`, and `inner` is flushed.
    pub(crate) fn flush(&mut self) -> io::Result<()> {
        self.flush_write()?;
        self.inner.flush()
    }

    pub(crate) fn seek(&mut self, target: SeekFrom) -> Result<u64> {
        if !self.seekable {
            return Err(error::unseekable());
        }
        let current = self.position();
        let absolute: Option<i128> = match target {
            SeekFrom::Start(n) => Some(i128::from(n)),
            SeekFrom::Current(d) => Some(i128::from(current) + i128::from(d)),
            SeekFrom::End(_) => None,
        };
        if let Some(abs) = absolute {
            if abs < 0 {
                return Err(error::seek_before_begin());
            }
            let abs =
                u64::try_from(abs).map_err(|_| Exception::argument_out_of_range("offset", "Offset too large."))?;
            if let Some(start) = self.append_start {
                if abs < start {
                    return Err(append_overwrite());
                }
            }
            // Stay inside the read buffer when possible: no system call.
            if self.write_pos == 0 && self.read_len > 0 {
                let buffer_start = self.pos - self.read_len as u64;
                if abs >= buffer_start && abs <= self.pos {
                    self.read_pos = (abs - buffer_start) as usize;
                    return Ok(abs);
                }
            }
            self.flush_write().map_err(Exception::from)?;
            self.read_pos = 0;
            self.read_len = 0;
            self.pos = self.inner.seek(SeekFrom::Start(abs))?;
            return Ok(self.pos);
        }
        self.flush_write().map_err(Exception::from)?;
        self.read_pos = 0;
        self.read_len = 0;
        let before = self.pos;
        let new_pos = match self.inner.seek(target) {
            Ok(p) => p,
            Err(e) if e.kind() == io::ErrorKind::InvalidInput => return Err(error::seek_before_begin()),
            Err(e) => return Err(e.into()),
        };
        self.pos = new_pos;
        if let Some(start) = self.append_start {
            if new_pos < start {
                self.pos = self.inner.seek(SeekFrom::Start(before))?;
                return Err(append_overwrite());
            }
        }
        Ok(new_pos)
    }

    /// Prepares for `SetLength`: flushes writes, drops read data and
    /// returns the logical position.
    pub(crate) fn prepare_set_length(&mut self, value: u64) -> Result<u64> {
        if let Some(start) = self.append_start {
            if value < start {
                return Err(Exception::io(
                    "Unable to truncate data that previously existed in a file opened in Append mode.",
                ));
            }
        }
        let position = self.position();
        self.flush_write()?;
        self.discard_read()?;
        Ok(position)
    }

    /// After the length changed: moves to `min(position, value)`.
    pub(crate) fn finish_set_length(&mut self, position: u64, value: u64) -> Result<()> {
        let target = position.min(value);
        if target != self.pos {
            self.pos = self.inner.seek(SeekFrom::Start(target))?;
        }
        Ok(())
    }

    /// Drops unread data and syncs `inner` to the logical position, for
    /// handing `inner` back to the caller.
    pub(crate) fn release(&mut self) -> io::Result<()> {
        self.flush_write()?;
        if self.read_len > self.read_pos && self.seekable {
            self.discard_read()?;
        }
        self.read_pos = 0;
        self.read_len = 0;
        Ok(())
    }
}

impl<S: Stream> Buffered<S> {
    /// Takes the position from `inner`, after an operation on it was abandoned.
    pub(crate) fn resync(&mut self) -> Result<()> {
        if self.seekable {
            let pos = self.inner.stream_position()?;
            // If the operation was to write out the buffer, keep what it did not get to.
            let written = usize::try_from(pos.saturating_sub(self.pos)).unwrap_or(usize::MAX).min(self.write_pos);
            self.buf.copy_within(written..self.write_pos, 0);
            self.write_pos -= written;
            self.pos = pos;
        }
        Ok(())
    }
}

/// The asynchronous members of `BufferedStream`. If a future is dropped,
/// [`resync`](Buffered::resync) must run before anything else uses the buffer.
#[cfg(feature = "threading")]
impl<S: Stream> Buffered<S> {
    pub(crate) async fn read_async(&mut self, out: &mut [u8]) -> Result<usize> {
        self.flush_write_async().await?;
        if self.read_pos == self.read_len {
            self.read_pos = 0;
            self.read_len = 0;
            if out.len() >= self.capacity {
                let n = self.inner.read_async(out).await?;
                self.pos += n as u64;
                return Ok(n);
            }
            self.ensure_buffer(self.capacity);
            let n = self.inner.read_async(&mut self.buf[..self.capacity]).await?;
            self.pos += n as u64;
            self.read_len = n;
        }
        Ok(self.take_read(out))
    }

    pub(crate) async fn write_async(&mut self, data: &[u8]) -> Result<()> {
        if self.read_len > 0 {
            self.discard_read()?;
        }
        if self.write_pos + data.len() > self.capacity {
            self.flush_write_async().await?;
        }
        if data.len() >= self.capacity {
            self.inner.write_async(data).await?;
            self.pos += data.len() as u64;
            Ok(())
        } else {
            Ok(self.write_all(data)?)
        }
    }

    async fn flush_write_async(&mut self) -> Result<()> {
        if self.write_pos > 0 {
            let n = self.write_pos;
            if !self.seekable {
                // `resync` could not tell what was written if this is
                // dropped: rather lose data than write it twice.
                self.write_pos = 0;
            }
            let result = self.inner.write_async(&self.buf[..n]).await;
            // Clear even on failure, like `flush_write`.
            self.write_pos = 0;
            result?;
            self.pos += n as u64;
        }
        Ok(())
    }

    pub(crate) async fn flush_async(&mut self) -> Result<()> {
        self.flush_write_async().await?;
        self.inner.flush_async().await
    }
}

fn append_overwrite() -> Exception {
    Exception::io("Unable seek backward to overwrite data that previously existed in a file opened in Append mode.")
}
