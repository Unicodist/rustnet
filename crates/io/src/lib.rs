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
//!
//! Streams implement `std::io::Read`, `Write` and `Seek`, so the .NET
//! members that Rust already has under the same name (`Read`, `Write`,
//! `Flush`, `Seek`) are the standard ones and every stream works with
//! `std::io` code. Members that throw in .NET return
//! [`rustnet_system::Result`].

mod buffered;
mod error;
mod file_stream;
mod flags;
mod memory_stream;
mod path;
mod stream;

pub use file_stream::{
    DEFAULT_BUFFER_SIZE, FileAccess, FileMode, FileOptions, FileShare, FileStream, FileStreamOptions, UnixFileMode,
};
pub use memory_stream::{BufferedStream, MemoryStream};
pub use path::Path;
pub use stream::{DEFAULT_COPY_BUFFER_SIZE, NullStream, SeekOrigin, Stream};

/// Fills `buf` with random bytes for temporary names.
pub(crate) fn random_bytes(buf: &mut [u8]) {
    if getrandom::fill(buf).is_err() {
        // Fall back to a time-and-counter mix; names only need to be unlikely to collide.
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos() as u64);
        let mut state = nanos ^ COUNTER.fetch_add(0x9E37_79B9_7F4A_7C15, Ordering::Relaxed) ^ u64::from(std::process::id());
        for b in buf {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            *b = state as u8;
        }
    }
}
