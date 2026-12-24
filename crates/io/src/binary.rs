//! `System.IO.BinaryReader` and `System.IO.BinaryWriter`: primitive values
//! in .NET's little-endian binary format.

use crate::error;
use rustnet_system::{Decimal, Encoding, Exception, IDisposable, Result};
use std::io::{self, Read, Seek, SeekFrom, Write};

/// `System.IO.BinaryReader`: reads primitives written by
/// [`BinaryWriter`] (or .NET's), little endian, with length-prefixed
/// strings.
///
/// ```
/// use rustnet_io::{BinaryReader, BinaryWriter, MemoryStream, Stream};
///
/// let mut writer = BinaryWriter::new(MemoryStream::new());
/// writer.write(42i32)?;
/// writer.write("héllo")?;
/// writer.write(2.5f64)?;
/// let mut stream = writer.into_inner()?;
/// stream.set_position(0)?;
///
/// let mut reader = BinaryReader::new(stream);
/// assert_eq!(reader.read_int32()?, 42);
/// assert_eq!(reader.read_string()?, "héllo");
/// assert_eq!(reader.read_double()?, 2.5);
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
pub struct BinaryReader<R: Read> {
    inner: R,
    encoding: Encoding,
    disposed: bool,
    /// Bytes read ahead while decoding a character but not part of it, to
    /// be returned by the next read (last byte first).
    pushback: Vec<u8>,
}

macro_rules! read_primitive {
    ($($(#[$doc:meta])* $name:ident -> $ty:ty;)*) => {
        $(
            $(#[$doc])*
            pub fn $name(&mut self) -> Result<$ty> {
                let mut bytes = [0u8; std::mem::size_of::<$ty>()];
                self.fill(&mut bytes)?;
                Ok(<$ty>::from_le_bytes(bytes))
            }
        )*
    };
}

impl<R: Read> BinaryReader<R> {
    /// `new BinaryReader(stream)`: UTF-8 for characters and strings.
    pub fn new(stream: R) -> BinaryReader<R> {
        Self::with_encoding(stream, Encoding::UTF8)
    }

    /// `new BinaryReader(stream, encoding)`
    pub fn with_encoding(stream: R, encoding: Encoding) -> BinaryReader<R> {
        BinaryReader { inner: stream, encoding, disposed: false, pushback: Vec::new() }
    }

    /// `BaseStream`. The reader may hold up to a few bytes read ahead (after
    /// invalid input, a failed character read, or a peek on a stream that
    /// cannot seek), so the stream can be slightly past the reader's
    /// logical position; the next read returns those bytes first.
    pub fn base_stream(&self) -> &R {
        &self.inner
    }

    /// `BaseStream`, mutably. Bytes the reader holds read ahead (see
    /// [`base_stream`](Self::base_stream)) are kept, so reading the position
    /// loses nothing; after seeking the stream, call
    /// [`discard_read_ahead`](Self::discard_read_ahead).
    pub fn base_stream_mut(&mut self) -> &mut R {
        &mut self.inner
    }

    /// Drops the bytes the reader holds read ahead, like
    /// `StreamReader.DiscardBufferedData`. Call it after seeking the stream.
    pub fn discard_read_ahead(&mut self) {
        self.pushback.clear();
    }

    /// The underlying stream. Bytes the reader held read ahead (see
    /// [`base_stream`](Self::base_stream)) are lost.
    pub fn into_inner(self) -> R {
        self.inner
    }

    /// Reads from the pushed-back bytes first, then from the stream.
    fn read_raw(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if !self.pushback.is_empty() {
            let mut n = 0;
            while n < buf.len() {
                match self.pushback.pop() {
                    Some(b) => {
                        buf[n] = b;
                        n += 1;
                    }
                    None => break,
                }
            }
            return Ok(n);
        }
        loop {
            match self.inner.read(buf) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                other => return other,
            }
        }
    }

    fn push_back(&mut self, bytes: &[u8]) {
        self.pushback.extend(bytes.iter().rev());
    }

    fn ensure_open(&self) -> Result<()> {
        if self.disposed { Err(error::file_closed()) } else { Ok(()) }
    }

    /// Fills `buf` or throws `EndOfStreamException`.
    fn fill(&mut self, buf: &mut [u8]) -> Result<()> {
        self.ensure_open()?;
        let mut n = 0;
        while n < buf.len() {
            match self.read_raw(&mut buf[n..])? {
                0 => return Err(Exception::end_of_stream()),
                k => n += k,
            }
        }
        Ok(())
    }

    /// `ReadBoolean()`
    pub fn read_boolean(&mut self) -> Result<bool> {
        Ok(self.read_byte()? != 0)
    }

    read_primitive! {
        /// `ReadByte()`
        read_byte -> u8;
        /// `ReadSByte()`
        read_sbyte -> i8;
        /// `ReadInt16()`
        read_int16 -> i16;
        /// `ReadUInt16()`
        read_uint16 -> u16;
        /// `ReadInt32()`
        read_int32 -> i32;
        /// `ReadUInt32()`
        read_uint32 -> u32;
        /// `ReadInt64()`
        read_int64 -> i64;
        /// `ReadUInt64()`
        read_uint64 -> u64;
        /// `ReadInt128()`
        read_int128 -> i128;
        /// `ReadUInt128()`
        read_uint128 -> u128;
        /// `ReadSingle()`
        read_single -> f32;
        /// `ReadDouble()`
        read_double -> f64;
    }

    /// `ReadDecimal()`: fails with `IOException` for 16 bytes that are no
    /// `Decimal`.
    pub fn read_decimal(&mut self) -> Result<Decimal> {
        let mut bytes = [0u8; 16];
        self.fill(&mut bytes)?;
        Decimal::from_le_bytes(bytes).map_err(|e| Exception::io(e.message()).with_inner(e))
    }

    /// `ReadBytes(count)`: up to `count` bytes; fewer only at the end of
    /// the stream.
    pub fn read_bytes(&mut self, count: usize) -> Result<Vec<u8>> {
        self.ensure_open()?;
        let mut out = Vec::new();
        while out.len() < count {
            match self.pushback.pop() {
                Some(b) => out.push(b),
                None => break,
            }
        }
        (&mut self.inner).take((count - out.len()) as u64).read_to_end(&mut out)?;
        Ok(out)
    }

    /// `Read(byte[] buffer, int index, int count)`: reads up to
    /// `buffer.len()` bytes and returns how many were read.
    pub fn read_into(&mut self, buffer: &mut [u8]) -> Result<usize> {
        self.ensure_open()?;
        Ok(self.read_raw(buffer)?)
    }

    /// `ReadChar()`: one character in the reader's encoding.
    pub fn read_char(&mut self) -> Result<char> {
        self.read_one_char()?.ok_or_else(Exception::end_of_stream)
    }

    /// `ReadChars(count)`: up to `count` characters; fewer only at the end.
    pub fn read_chars(&mut self, count: usize) -> Result<String> {
        let mut out = String::with_capacity(count);
        for _ in 0..count {
            match self.read_one_char()? {
                Some(c) => out.push(c),
                None => break,
            }
        }
        Ok(out)
    }

    fn read_one_char(&mut self) -> Result<Option<char>> {
        Ok(self.decode_one_char()?.map(|(c, _)| c))
    }

    /// Decodes one character, returning it with the bytes it used. Bytes
    /// read ahead that belong to the next character are pushed back.
    fn decode_one_char(&mut self) -> Result<Option<(char, Vec<u8>)>> {
        self.ensure_open()?;
        let mut decoder = self.encoding.get_decoder();
        let mut text = String::new();
        let mut consumed = Vec::with_capacity(4);
        let mut byte = [0u8; 1];
        loop {
            // On failure, give back what was read so nothing is lost.
            let n = match self.read_raw(&mut byte) {
                Ok(n) => n,
                Err(e) => {
                    self.push_back(&consumed);
                    return Err(e.into());
                }
            };
            if n == 0 {
                if consumed.is_empty() {
                    return Ok(None);
                }
                self.push_back(&consumed);
                return Err(Exception::end_of_stream());
            }
            consumed.push(byte[0]);
            decoder.get_chars(&byte, &mut text, false);
            let Some(first) = text.chars().next() else { continue };
            let rest = &text[first.len_utf8()..];
            if !rest.is_empty() || decoder.has_state() {
                // The last bytes started the next character (after invalid
                // input): find them and give them back.
                for k in 1..consumed.len() {
                    let tail = &consumed[consumed.len() - k..];
                    let mut probe = self.encoding.get_decoder();
                    let mut probe_text = String::new();
                    probe.get_chars(tail, &mut probe_text, false);
                    if probe_text == rest && probe == decoder {
                        let split = consumed.len() - k;
                        let tail = consumed.split_off(split);
                        self.push_back(&tail);
                        break;
                    }
                }
            }
            return Ok(Some((first, consumed)));
        }
    }

    /// `ReadString()`: a string prefixed with its byte length as a 7-bit
    /// encoded integer.
    pub fn read_string(&mut self) -> Result<String> {
        let len = self.read_7bit_encoded_int()?;
        let len = usize::try_from(len).map_err(|_| {
            Exception::io(format!("BinaryReader encountered an invalid string length of {len} characters."))
        })?;
        let mut bytes = vec![0u8; len];
        self.fill(&mut bytes)?;
        Ok(self.encoding.get_string_from_vec(bytes))
    }

    /// `Read7BitEncodedInt()`
    pub fn read_7bit_encoded_int(&mut self) -> Result<i32> {
        let mut result: u32 = 0;
        for shift in (0..35).step_by(7) {
            let b = self.read_byte()?;
            if shift == 28 && b > 0b1111 {
                return Err(bad_7bit());
            }
            result |= u32::from(b & 0x7F) << shift;
            if b & 0x80 == 0 {
                return Ok(result as i32);
            }
        }
        Err(bad_7bit())
    }

    /// `Read7BitEncodedInt64()`
    pub fn read_7bit_encoded_int64(&mut self) -> Result<i64> {
        let mut result: u64 = 0;
        for shift in (0..70).step_by(7) {
            let b = self.read_byte()?;
            if shift == 63 && b > 0b1 {
                return Err(bad_7bit());
            }
            result |= u64::from(b & 0x7F) << shift;
            if b & 0x80 == 0 {
                return Ok(result as i64);
            }
        }
        Err(bad_7bit())
    }
}

impl<R: Read + Seek> BinaryReader<R> {
    /// `PeekChar()`: the next character without consuming it, or `None` at
    /// the end. Like .NET it is offered for seekable streams; the position
    /// is restored afterwards, whatever the outcome. A stream that turns out
    /// not to seek (a pipe behind a file handle) still works: the bytes read
    /// are kept for the next read.
    pub fn peek_char(&mut self) -> Result<Option<char>> {
        self.ensure_open()?;
        let Ok(start) = self.inner.stream_position() else {
            let (c, bytes) = match self.decode_one_char()? {
                Some(found) => found,
                None => return Ok(None),
            };
            self.push_back(&bytes);
            return Ok(Some(c));
        };
        let saved = self.pushback.clone();
        let result = self.decode_one_char();
        self.inner.seek(SeekFrom::Start(start))?;
        self.pushback = saved;
        Ok(result?.map(|(c, _)| c))
    }
}

impl<R: Read> IDisposable for BinaryReader<R> {
    fn dispose(&mut self) {
        self.disposed = true;
    }
}

fn bad_7bit() -> Exception {
    Exception::format("Too many bytes in what should have been a 7-bit encoded integer.")
}

/// A value [`BinaryWriter::write`] can write: the `Write` overloads of .NET's
/// `BinaryWriter`.
pub trait BinaryWritable {
    /// Writes `self` in .NET's binary format.
    fn write_binary(&self, out: &mut dyn Write, encoding: Encoding) -> io::Result<()>;
}

macro_rules! writable_primitive {
    ($($ty:ty),*) => {
        $(
            impl BinaryWritable for $ty {
                fn write_binary(&self, out: &mut dyn Write, _encoding: Encoding) -> io::Result<()> {
                    out.write_all(&self.to_le_bytes())
                }
            }
        )*
    };
}

writable_primitive!(u8, i8, u16, i16, u32, i32, u64, i64, u128, i128, f32, f64);

impl BinaryWritable for Decimal {
    /// `Write(decimal)`: the 16 bytes of its `GetBits`.
    fn write_binary(&self, out: &mut dyn Write, _encoding: Encoding) -> io::Result<()> {
        out.write_all(&self.to_le_bytes())
    }
}

impl BinaryWritable for bool {
    /// `Write(bool)`: one byte, 0 or 1.
    fn write_binary(&self, out: &mut dyn Write, _encoding: Encoding) -> io::Result<()> {
        out.write_all(&[u8::from(*self)])
    }
}

impl BinaryWritable for char {
    /// `Write(char)`: the character in the writer's encoding.
    fn write_binary(&self, out: &mut dyn Write, encoding: Encoding) -> io::Result<()> {
        out.write_all(&encoding.get_bytes(self.encode_utf8(&mut [0u8; 4])))
    }
}

impl BinaryWritable for str {
    /// `Write(string)`: the encoded byte length as a 7-bit encoded integer,
    /// then the bytes.
    fn write_binary(&self, out: &mut dyn Write, encoding: Encoding) -> io::Result<()> {
        let bytes;
        let data = if encoding.code_page() == Encoding::UTF8.code_page() {
            self.as_bytes()
        } else {
            bytes = encoding.get_bytes(self);
            &bytes
        };
        let len = i32::try_from(data.len())
            .map_err(|_| io::Error::from(Exception::argument_out_of_range("value", "The string is too long.")))?;
        write_7bit(out, u64::from(len as u32))?;
        out.write_all(data)
    }
}

impl BinaryWritable for String {
    fn write_binary(&self, out: &mut dyn Write, encoding: Encoding) -> io::Result<()> {
        self.as_str().write_binary(out, encoding)
    }
}

impl BinaryWritable for [u8] {
    /// `Write(byte[])`: the raw bytes, without a length.
    fn write_binary(&self, out: &mut dyn Write, _encoding: Encoding) -> io::Result<()> {
        out.write_all(self)
    }
}

impl<const N: usize> BinaryWritable for [u8; N] {
    fn write_binary(&self, out: &mut dyn Write, _encoding: Encoding) -> io::Result<()> {
        out.write_all(self)
    }
}

impl BinaryWritable for Vec<u8> {
    fn write_binary(&self, out: &mut dyn Write, _encoding: Encoding) -> io::Result<()> {
        out.write_all(self)
    }
}

impl BinaryWritable for [char] {
    /// `Write(char[])`: the characters in the writer's encoding, without a length.
    fn write_binary(&self, out: &mut dyn Write, encoding: Encoding) -> io::Result<()> {
        let s: String = self.iter().collect();
        out.write_all(&encoding.get_bytes(&s))
    }
}

impl<T: BinaryWritable + ?Sized> BinaryWritable for &T {
    fn write_binary(&self, out: &mut dyn Write, encoding: Encoding) -> io::Result<()> {
        (**self).write_binary(out, encoding)
    }
}

fn write_7bit(out: &mut dyn Write, mut value: u64) -> io::Result<()> {
    let mut buf = [0u8; 10];
    let mut n = 0;
    while value >= 0x80 {
        buf[n] = (value as u8) | 0x80;
        value >>= 7;
        n += 1;
    }
    buf[n] = value as u8;
    out.write_all(&buf[..=n])
}

/// `System.IO.BinaryWriter`: writes primitives in .NET's little-endian
/// binary format. See [`BinaryReader`] for an example.
pub struct BinaryWriter<W: Write> {
    inner: Option<W>,
    encoding: Encoding,
}

impl<W: Write> BinaryWriter<W> {
    /// `new BinaryWriter(stream)`: UTF-8 for characters and strings.
    pub fn new(stream: W) -> BinaryWriter<W> {
        Self::with_encoding(stream, Encoding::UTF8)
    }

    /// `new BinaryWriter(stream, encoding)`
    pub fn with_encoding(stream: W, encoding: Encoding) -> BinaryWriter<W> {
        BinaryWriter { inner: Some(stream), encoding }
    }

    fn out(&mut self) -> Result<&mut W> {
        self.inner.as_mut().ok_or_else(error::file_closed)
    }

    /// `Write(value)`: every .NET overload in one generic method. Numbers
    /// and `bool` are written little endian, `&str`/`String` with a length
    /// prefix, `&[u8]` raw, `char` in the writer's encoding.
    pub fn write<T: BinaryWritable>(&mut self, value: T) -> Result<()> {
        let encoding = self.encoding;
        value.write_binary(self.out()?, encoding)?;
        Ok(())
    }

    /// `Write7BitEncodedInt(value)`
    pub fn write_7bit_encoded_int(&mut self, value: i32) -> Result<()> {
        write_7bit(self.out()?, u64::from(value as u32))?;
        Ok(())
    }

    /// `Write7BitEncodedInt64(value)`
    pub fn write_7bit_encoded_int64(&mut self, value: i64) -> Result<()> {
        write_7bit(self.out()?, value as u64)?;
        Ok(())
    }

    /// `Flush()`
    pub fn flush(&mut self) -> Result<()> {
        self.out()?.flush()?;
        Ok(())
    }

    /// `BaseStream`
    pub fn base_stream(&self) -> Result<&W> {
        self.inner.as_ref().ok_or_else(error::file_closed)
    }

    /// Flushes and returns the underlying stream.
    pub fn into_inner(mut self) -> Result<W> {
        self.flush()?;
        Ok(self.inner.take().expect("checked by flush"))
    }
}

impl<W: Write + Seek> BinaryWriter<W> {
    /// `Seek(offset, origin)`
    pub fn seek(&mut self, pos: SeekFrom) -> Result<u64> {
        Ok(self.out()?.seek(pos)?)
    }
}

impl<W: Write> IDisposable for BinaryWriter<W> {
    /// `Dispose()`: flushes (ignoring errors) and closes the stream.
    fn dispose(&mut self) {
        if let Some(mut inner) = self.inner.take() {
            let _ = inner.flush();
        }
    }
}

#[cfg(feature = "threading")]
impl<W: crate::Stream> rustnet_system::IAsyncDisposable for BinaryWriter<W> {
    /// `DisposeAsync()`: flushes (ignoring errors) without blocking the
    /// caller, then closes the stream.
    fn dispose_async(&mut self) -> rustnet_system::DisposeAsyncFuture<'_> {
        Box::pin(async move {
            if let Some(inner) = &mut self.inner {
                let _ = inner.flush_async().await;
            }
            self.inner = None;
        })
    }
}

impl<W: Write> Drop for BinaryWriter<W> {
    fn drop(&mut self) {
        self.dispose();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MemoryStream, Stream};

    fn written(f: impl FnOnce(&mut BinaryWriter<MemoryStream>)) -> Vec<u8> {
        let mut w = BinaryWriter::new(MemoryStream::new());
        f(&mut w);
        w.into_inner().unwrap().to_array()
    }

    #[test]
    fn matches_dotnet_wire_format() {
        assert_eq!(written(|w| w.write(0x0102_0304i32).unwrap()), [4, 3, 2, 1]);
        assert_eq!(written(|w| w.write(true).unwrap()), [1]);
        assert_eq!(written(|w| w.write("ab").unwrap()), [2, b'a', b'b']);
        assert_eq!(written(|w| w.write(&[9u8, 8][..]).unwrap()), [9, 8]);
        assert_eq!(written(|w| w.write('é').unwrap()), [0xC3, 0xA9]);
        assert_eq!(written(|w| w.write_7bit_encoded_int(300).unwrap()), [0xAC, 0x02]);
        assert_eq!(written(|w| w.write_7bit_encoded_int(-1).unwrap()), [0xFF, 0xFF, 0xFF, 0xFF, 0x0F]);
        let long = "x".repeat(200);
        let bytes = written(|w| w.write(long.as_str()).unwrap());
        assert_eq!(&bytes[..2], [0xC8, 0x01]);
    }

    #[test]
    fn round_trips_everything() {
        let bytes = written(|w| {
            w.write(-5i8).unwrap();
            w.write(u16::MAX).unwrap();
            w.write(i64::MIN).unwrap();
            w.write(u128::MAX).unwrap();
            w.write(1.25f32).unwrap();
            w.write("").unwrap();
            w.write(String::from("😀")).unwrap();
            w.write('z').unwrap();
            w.write_7bit_encoded_int(i32::MIN).unwrap();
            w.write_7bit_encoded_int64(i64::MAX).unwrap();
        });
        let mut r = BinaryReader::new(MemoryStream::from(bytes));
        assert_eq!(r.read_sbyte().unwrap(), -5);
        assert_eq!(r.read_uint16().unwrap(), u16::MAX);
        assert_eq!(r.read_int64().unwrap(), i64::MIN);
        assert_eq!(r.read_uint128().unwrap(), u128::MAX);
        assert_eq!(r.read_single().unwrap(), 1.25);
        assert_eq!(r.read_string().unwrap(), "");
        assert_eq!(r.read_string().unwrap(), "😀");
        assert_eq!(r.peek_char().unwrap(), Some('z'));
        assert_eq!(r.read_char().unwrap(), 'z');
        assert_eq!(r.read_7bit_encoded_int().unwrap(), i32::MIN);
        assert_eq!(r.read_7bit_encoded_int64().unwrap(), i64::MAX);
        assert_eq!(r.read_byte().unwrap_err().kind(), &rustnet_system::ExceptionKind::EndOfStreamException);
        assert_eq!(r.read_bytes(10).unwrap(), Vec::<u8>::new());
    }

    #[test]
    fn rejects_overlong_7bit() {
        let mut r = BinaryReader::new(&[0xFF, 0xFF, 0xFF, 0xFF, 0x1F][..]);
        assert_eq!(r.read_7bit_encoded_int().unwrap_err().kind(), &rustnet_system::ExceptionKind::FormatException);
    }

    #[test]
    fn invalid_bytes_do_not_swallow_the_next_char() {
        let mut r = BinaryReader::new(std::io::Cursor::new(&[0xF0, b'a', b'b'][..]));
        assert_eq!(r.read_char().unwrap(), '\u{FFFD}');
        assert_eq!(r.peek_char().unwrap(), Some('a'));
        assert_eq!(r.read_char().unwrap(), 'a');
        assert_eq!(r.read_byte().unwrap(), b'b');
        // A lone high surrogate followed by another character in UTF-16.
        let bytes = [0x00, 0xD8, b'x', 0x00];
        let mut r = BinaryReader::with_encoding(&bytes[..], Encoding::UNICODE);
        assert_eq!(r.read_char().unwrap(), '\u{FFFD}');
        assert_eq!(r.read_char().unwrap(), 'x');
        let mut r = BinaryReader::with_encoding(&[0x00, 0xD8, 0x00, 0xD8, b'y', 0][..], Encoding::UNICODE);
        assert_eq!(r.read_chars(3).unwrap(), "\u{FFFD}\u{FFFD}y");
    }

    #[test]
    fn peek_char_restores_position() {
        let mut r = BinaryReader::new(MemoryStream::from(vec![b'q', 0xE2, 0x82]));
        assert_eq!(r.peek_char().unwrap(), Some('q'));
        assert_eq!(r.base_stream_mut().position().unwrap(), 0);
        assert_eq!(r.read_byte().unwrap(), b'q');
        // A truncated trailing sequence fails the peek but consumes nothing.
        assert!(r.peek_char().is_err());
        assert_eq!(r.base_stream_mut().position().unwrap(), 1);
        assert_eq!(r.read_bytes(2).unwrap(), [0xE2, 0x82]);
        assert_eq!(r.peek_char().unwrap(), None);
    }

    #[test]
    fn read_ahead_after_failed_char_read() {
        let mut r = BinaryReader::new(MemoryStream::from(vec![b'x', 0xE2, 0x82]));
        assert_eq!(r.read_byte().unwrap(), b'x');
        assert!(r.read_char().is_err());
        // Held bytes survive plain access to the stream...
        assert_eq!(r.base_stream_mut().position().unwrap(), 3);
        assert_eq!(r.read_bytes(2).unwrap(), [0xE2, 0x82]);
        // ...and are dropped on request after a seek.
        assert!(r.read_char().is_err());
        r.base_stream_mut().set_position(0).unwrap();
        r.discard_read_ahead();
        assert_eq!(r.read_byte().unwrap(), b'x');
    }

    #[test]
    fn decimals() {
        let price = rustnet_system::decimal!(-19.990);
        let mut w = BinaryWriter::new(MemoryStream::new());
        w.write(price).unwrap();
        let mut bytes = w.into_inner().unwrap().to_array();
        assert_eq!(bytes, [0x16, 0x4E, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 3, 0x80]);
        let read = BinaryReader::new(&bytes[..]).read_decimal().unwrap();
        assert_eq!(read.to_string(), "-19.990");
        bytes[12] = 1;
        let e = BinaryReader::new(&bytes[..]).read_decimal().unwrap_err();
        assert_eq!(e.kind(), &rustnet_system::ExceptionKind::IOException);
        assert_eq!(e.message(), "Decimal constructor requires an array or span of four valid decimal bytes.");
    }

    #[test]
    fn chars_in_other_encodings() {
        let mut w = BinaryWriter::with_encoding(MemoryStream::new(), Encoding::UNICODE);
        w.write('é').unwrap();
        w.write("hi").unwrap();
        let bytes = w.into_inner().unwrap().to_array();
        assert_eq!(bytes, [0xE9, 0, 4, b'h', 0, b'i', 0]);
        let mut r = BinaryReader::with_encoding(&bytes[..], Encoding::UNICODE);
        assert_eq!(r.read_char().unwrap(), 'é');
        assert_eq!(r.read_string().unwrap(), "hi");
    }
}
