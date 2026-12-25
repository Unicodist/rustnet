//! # rustnet-io
//!
//! The `System.IO` namespace of rustnet.
//!
//! | .NET | rustnet |
//! |------|---------|
//! | `Path` | [`Path`] |
//! | `Stream`, `SeekOrigin`, `Stream.Null` | [`Stream`], [`SeekOrigin`], [`NullStream`] |
//! | `FileStream`, `FileStreamOptions`, `FileMode`, `FileAccess`, `FileShare`, `FileOptions` | [`FileStream`], [`FileStreamOptions`], [`FileMode`], [`FileAccess`], [`FileShare`], [`FileOptions`] |
//! | `MemoryStream`, `BufferedStream` | [`MemoryStream`], [`BufferedStream`] |
//! | `File`, `Directory` | [`File`], [`Directory`] |
//! | `FileSystemInfo`, `FileInfo`, `DirectoryInfo` | [`FileSystemInfo`], [`FileInfo`], [`DirectoryInfo`] |
//! | `FileAttributes`, `UnixFileMode` | [`FileAttributes`], [`UnixFileMode`] |
//! | `SearchOption`, `EnumerationOptions`, `MatchType`, `MatchCasing` | [`SearchOption`], [`EnumerationOptions`], [`MatchType`], [`MatchCasing`] |
//! | `TextReader`, `StreamReader`, `StringReader` | [`TextReader`], [`StreamReader`], [`StringReader`] |
//! | `TextWriter`, `StreamWriter`, `StringWriter` | [`TextWriter`], [`StreamWriter`], [`StringWriter`] |
//! | `BinaryReader`, `BinaryWriter` | [`BinaryReader`], [`BinaryWriter`] |
//! | `System.IO.Compression`: `CompressionLevel`, `ZstandardCompressionOptions` | [`compression`] |
//!
//! Paths are `&str`, as .NET paths are strings.
//!
//! Streams implement `std::io::Read`, `Write` and `Seek`, so the .NET
//! members that Rust already has under the same name (`Read`, `Write`,
//! `Flush`, `Seek`) are the standard ones and every stream works with
//! `std::io` code. Members that throw in .NET return
//! [`rustnet_system::Result`].
//!
//! ## Asynchronous I/O
//!
//! The `threading` feature adds the asynchronous members:
//!
//! | .NET | rustnet |
//! |------|---------|
//! | `File.ReadAllTextAsync`, `WriteAllBytesAsync`, `AppendAllLinesAsync`, ... | `File::read_all_text_async`, ...: a hot `Task` |
//! | `File.ReadLinesAsync` | `File::read_lines_async`: an `IAsyncEnumerable` of lines |
//! | `Stream.ReadAsync`, `WriteAsync`, `FlushAsync`, `CopyToAsync`, `ReadExactlyAsync`, ... | `Stream::read_async`, ...: an `IoFuture` |
//! | `TextReader.ReadLineAsync`, `ReadToEndAsync`, ... | the `AsyncTextReader` trait |
//! | `TextWriter.WriteAsync`, `WriteLineAsync`, `FlushAsync` | the `AsyncTextWriter` trait |
//! | `await using` (`DisposeAsync`) | `IAsyncDisposable` with `using_async` |
//!
//! Overloads that take a `CancellationToken` end in `_with_token`. File
//! operations run on the thread pool's blocking threads, so they never hold
//! up async tasks.

#![cfg_attr(docsrs, feature(doc_cfg))]

mod binary;
mod buffered;
pub mod compression;
mod directory;
mod enumeration;
mod error;
mod file;
#[cfg(feature = "threading")]
mod file_async;
mod file_stream;
mod file_system;
mod file_system_info;
mod flags;
#[cfg(feature = "threading")]
mod io_future;
mod memory_stream;
mod path;
mod stream;
#[cfg(feature = "threading")]
mod text_async;
mod text_reader;
mod text_writer;

pub use binary::{BinaryReader, BinaryWritable, BinaryWriter};
pub use directory::{Directory, PathEnumerator};
pub use enumeration::{EnumerationOptions, MatchCasing, MatchType, SearchOption};
pub use file::{File, ReadLines};
pub use file_system::FileAttributes;
pub use file_system_info::{
    DirectoryInfo, DirectoryInfoEnumerator, FileInfo, FileInfoEnumerator, FileSystemInfo, FileSystemInfoEnumerator,
};
pub use text_reader::{Lines, StreamReader, StringReader, TextReader};
pub use text_writer::{NEW_LINE, StreamWriter, StringWriter, TextWriter};

pub use file_stream::{
    DEFAULT_BUFFER_SIZE, FileAccess, FileMode, FileOptions, FileShare, FileStream, FileStreamOptions, UnixFileMode,
};
pub use memory_stream::{BufferedStream, MemoryStream};
pub use path::Path;
pub use stream::{DEFAULT_COPY_BUFFER_SIZE, NullStream, SeekOrigin, Stream};
#[cfg(feature = "threading")]
pub use {
    file_async::ReadLinesAsync,
    io_future::IoFuture,
    text_async::{AsyncTextReader, AsyncTextWriter},
};

/// Fills `buf` with random bytes for temporary names.
pub(crate) fn random_bytes(buf: &mut [u8]) {
    if getrandom::fill(buf).is_err() {
        // Fall back to a time-and-counter mix; names only need to be unlikely to collide.
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let nanos =
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
        let mut state =
            nanos ^ COUNTER.fetch_add(0x9E37_79B9_7F4A_7C15, Ordering::Relaxed) ^ u64::from(std::process::id());
        for b in buf {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            *b = state as u8;
        }
    }
}
