//! `System.IO.FileStream` and the enums that control how files are opened.

#[cfg(feature = "threading")]
use crate::IoFuture;
use crate::Path;
use crate::buffered::Buffered;
use crate::error::{self, Target};
use crate::flags::dotnet_flags;
use crate::stream::Stream;
use rustnet_system::{Exception, IDisposable, Result};
use std::fs::OpenOptions;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::sync::Arc;

/// `System.IO.FileMode`: how to open or create a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileMode {
    /// Create a new file; fail with `IOException` if it exists.
    CreateNew,
    /// Create a new file, truncating an existing one.
    Create,
    /// Open an existing file; fail with `FileNotFoundException` otherwise.
    Open,
    /// Open the file if it exists, otherwise create it.
    OpenOrCreate,
    /// Open an existing file and truncate it to zero bytes.
    Truncate,
    /// Open or create the file and seek to its end. Data before that point
    /// cannot be overwritten. Requires [`FileAccess::Write`].
    Append,
}

/// `System.IO.FileAccess`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileAccess {
    /// Read access.
    Read,
    /// Write access.
    Write,
    /// Read and write access.
    ReadWrite,
}

impl FileAccess {
    /// Whether reading is allowed.
    pub const fn can_read(self) -> bool {
        matches!(self, FileAccess::Read | FileAccess::ReadWrite)
    }

    /// Whether writing is allowed.
    pub const fn can_write(self) -> bool {
        matches!(self, FileAccess::Write | FileAccess::ReadWrite)
    }
}

dotnet_flags! {
    /// `System.IO.FileShare`: the access other handles to the same file may
    /// have while this one is open.
    ///
    /// Windows enforces sharing for every handle. On Unix, as in .NET, it is
    /// an advisory lock (`flock`): [`FileShare::NONE`] takes an exclusive
    /// lock and anything else a shared one, so rustnet and .NET processes
    /// respect each other's locks but other programs may not.
    pub struct FileShare: u32 {
        /// No sharing.
        const NONE = 0;
        /// Others may open the file for reading.
        const READ = 1;
        /// Others may open the file for writing.
        const WRITE = 2;
        /// Others may read and write.
        const READ_WRITE = 3;
        /// Others may delete or rename the file.
        const DELETE = 4;
        /// The handle is inherited by child processes (ignored, as in .NET Core).
        const INHERITABLE = 16;
    }
}

dotnet_flags! {
    /// `System.IO.FileOptions`
    pub struct FileOptions: u32 {
        /// No options.
        const NONE = 0;
        /// The file is encrypted (Windows only; ignored elsewhere).
        const ENCRYPTED = 0x4000;
        /// Delete the file when the stream is closed.
        const DELETE_ON_CLOSE = 0x0400_0000;
        /// Hint that the file is read sequentially.
        const SEQUENTIAL_SCAN = 0x0800_0000;
        /// Hint that the file is accessed randomly.
        const RANDOM_ACCESS = 0x1000_0000;
        /// Open for asynchronous I/O. As in .NET on Unix this only sets
        /// [`FileStream::is_async`]: the asynchronous members always run on
        /// the thread pool's blocking threads.
        const ASYNCHRONOUS = 0x4000_0000;
        /// Write through any cache to the device (`O_SYNC`).
        const WRITE_THROUGH = 0x8000_0000;
    }
}

dotnet_flags! {
    /// `System.IO.UnixFileMode`: Unix permission bits.
    pub struct UnixFileMode: u32 {
        /// No permissions.
        const NONE = 0;
        /// Execute for others.
        const OTHER_EXECUTE = 0o1;
        /// Write for others.
        const OTHER_WRITE = 0o2;
        /// Read for others.
        const OTHER_READ = 0o4;
        /// Execute for the group.
        const GROUP_EXECUTE = 0o10;
        /// Write for the group.
        const GROUP_WRITE = 0o20;
        /// Read for the group.
        const GROUP_READ = 0o40;
        /// Execute for the owner.
        const USER_EXECUTE = 0o100;
        /// Write for the owner.
        const USER_WRITE = 0o200;
        /// Read for the owner.
        const USER_READ = 0o400;
        /// The sticky bit.
        const STICKY_BIT = 0o1000;
        /// Set group ID on execution.
        const SET_GROUP = 0o2000;
        /// Set user ID on execution.
        const SET_USER = 0o4000;
    }
}

/// The buffer size `FileStream` uses by default, as in .NET.
pub const DEFAULT_BUFFER_SIZE: usize = 4096;

/// `System.IO.FileStreamOptions`: everything that controls how a
/// [`FileStream`] is opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileStreamOptions {
    /// `Mode` (default [`FileMode::Open`]).
    pub mode: FileMode,
    /// `Access` (default [`FileAccess::Read`]).
    pub access: FileAccess,
    /// `Share` (default [`FileShare::READ`]).
    pub share: FileShare,
    /// `Options` (default [`FileOptions::NONE`]).
    pub options: FileOptions,
    /// `BufferSize` (default 4096; 0 or 1 disables buffering).
    pub buffer_size: usize,
    /// `PreallocationSize`: disk space to reserve for a new file (a hint;
    /// the file's length stays 0).
    pub preallocation_size: u64,
    /// `UnixCreateMode`: the permissions of a newly created file on Unix
    /// (default `0o666` less the umask).
    pub unix_create_mode: Option<UnixFileMode>,
}

impl Default for FileStreamOptions {
    fn default() -> Self {
        Self {
            mode: FileMode::Open,
            access: FileAccess::Read,
            share: FileShare::READ,
            options: FileOptions::NONE,
            buffer_size: DEFAULT_BUFFER_SIZE,
            preallocation_size: 0,
            unix_create_mode: None,
        }
    }
}

impl FileStreamOptions {
    /// Options for `mode` and `access`, with the other values at their defaults.
    pub fn new(mode: FileMode, access: FileAccess) -> Self {
        Self { mode, access, ..Self::default() }
    }

    /// Sets `Share`.
    pub fn with_share(mut self, share: FileShare) -> Self {
        self.share = share;
        self
    }

    /// Sets `Options`.
    pub fn with_options(mut self, options: FileOptions) -> Self {
        self.options = options;
        self
    }

    /// Sets `BufferSize`.
    pub fn with_buffer_size(mut self, buffer_size: usize) -> Self {
        self.buffer_size = buffer_size;
        self
    }

    /// Sets `PreallocationSize`.
    pub fn with_preallocation_size(mut self, size: u64) -> Self {
        self.preallocation_size = size;
        self
    }

    /// Sets `UnixCreateMode`.
    pub fn with_unix_create_mode(mut self, mode: UnixFileMode) -> Self {
        self.unix_create_mode = Some(mode);
        self
    }

    fn validate(&self) -> Result<()> {
        let FileStreamOptions { mode, access, .. } = *self;
        if !access.can_write()
            && matches!(mode, FileMode::Truncate | FileMode::CreateNew | FileMode::Create | FileMode::Append)
        {
            return Err(Exception::argument(
                "access",
                format!("Combining FileMode: {mode:?} with FileAccess: {access:?} is invalid."),
            ));
        }
        if mode == FileMode::Append && access.can_read() {
            return Err(Exception::argument("access", "Append access can be requested only in write-only mode."));
        }
        if self.preallocation_size > 0 {
            if !access.can_write() {
                return Err(Exception::argument("value", "Preallocation size can be requested only in write mode."));
            }
            if !matches!(mode, FileMode::Create | FileMode::CreateNew) {
                return Err(Exception::argument("value", "Preallocation size can be requested only for new files."));
            }
        }
        if let Some(mode) = self.unix_create_mode {
            if !matches!(self.mode, FileMode::Create | FileMode::CreateNew | FileMode::OpenOrCreate | FileMode::Append)
            {
                return Err(Exception::argument(
                    "UnixCreateMode",
                    "UnixCreateMode can only be used with file modes that can create a new file.",
                ));
            }
            if mode.bits() & !0o7777 != 0 {
                return Err(Exception::argument_out_of_range("UnixCreateMode", "Invalid Unix file mode."));
            }
        }
        Ok(())
    }
}

/// An open OS file plus what `FileStream` learned while opening it.
pub(crate) struct OpenedFile {
    pub(crate) file: std::fs::File,
    pub(crate) full_path: String,
    pub(crate) seekable: bool,
    pub(crate) position: u64,
}

/// Opens a file the way .NET's `SafeFileHandle.Open` does, translating
/// errors to .NET exceptions.
pub(crate) fn open_file(path: &str, options: &FileStreamOptions) -> Result<OpenedFile> {
    error::validate_path(path, "path")?;
    options.validate()?;
    let full_path = Path::get_full_path(path)?;
    let mut open = OpenOptions::new();
    let access = options.access;
    open.read(access.can_read());
    open.write(access.can_write());
    match options.mode {
        FileMode::CreateNew => {
            open.create_new(true);
        }
        FileMode::Create => {
            open.create(true);
            platform::truncate_on_open(&mut open);
        }
        FileMode::Open => {}
        FileMode::OpenOrCreate | FileMode::Append => {
            if access.can_write() {
                open.create(true);
            } else {
                platform::create_read_only(&mut open);
            }
        }
        FileMode::Truncate => {
            platform::truncate_on_open(&mut open);
        }
    }
    platform::configure(&mut open, options);
    let file = open.open(path).map_err(|e| error::map(e, &full_path, Target::File))?;
    let meta = file.metadata().map_err(|e| error::map(e, &full_path, Target::File))?;
    if meta.is_dir() {
        return Err(error::access_denied(&full_path));
    }
    platform::after_open(&file, options, &full_path)?;
    if matches!(options.mode, FileMode::Create | FileMode::Truncate) && platform::TRUNCATE_AFTER_LOCK && meta.is_file()
    {
        // Truncate only once the lock is held, so a locked file is never emptied.
        // FIFOs, ttys and devices can't be truncated (O_TRUNC is ignored on them).
        file.set_len(0).map_err(|e| error::map(e, &full_path, Target::File))?;
    }
    let mut file = file;
    let (seekable, mut position) = match file.stream_position() {
        Ok(pos) => (meta.is_file() || pos > 0, pos),
        Err(_) => (false, 0),
    };
    if options.mode == FileMode::Append && seekable {
        position = file.seek(SeekFrom::End(0)).map_err(|e| error::map(e, &full_path, Target::File))?;
    }
    if options.preallocation_size > 0 {
        platform::preallocate(&file, options.preallocation_size, &full_path)?;
    }
    Ok(OpenedFile { file, full_path, seekable, position })
}

/// `System.IO.FileStream`: a buffered stream over a file.
///
/// Reads and writes go through one buffer (4096 bytes by default), so small
/// operations cost no system call. Call [`flush`](Write::flush) (or
/// [`flush_to_disk`](FileStream::flush_to_disk)) to observe write errors:
/// dropping the stream flushes too, but a destructor cannot report failure.
///
/// ```
/// use rustnet_io::{FileMode, FileStream, Path, Stream};
/// use std::io::{Read, Write};
///
/// let path = Path::combine(&Path::get_temp_path(), &Path::get_random_file_name());
/// let mut fs = FileStream::new(&path, FileMode::Create)?;
/// fs.write_all(b"hello, file")?;
/// fs.set_position(7)?;
/// let mut tail = String::new();
/// fs.read_to_string(&mut tail)?;
/// assert_eq!(tail, "file");
/// assert_eq!(fs.length()?, 11);
/// # drop(fs); rustnet_io::File::delete(&path)?;
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
///
/// # Asynchronous members
///
/// With the `threading` feature, `read_async` and the
/// other asynchronous members run system calls on the thread pool's blocking
/// threads. Each one costs a thread switch, so read and write in large pieces
/// or open the file with a larger
/// [`buffer_size`](FileStreamOptions::buffer_size) when throughput matters.
///
/// An asynchronous operation that is canceled or dropped finishes in the
/// background, because the operating system cannot take it back. The next
/// member called on the stream waits for it, and reports the error if it
/// failed. An abandoned read leaves its data in the buffer for the next one.
/// If the stream is dropped instead, the file closes when the operation ends.
pub struct FileStream {
    state: State,
    name: String,
    access: FileAccess,
    is_async: bool,
}

/// The open file and its buffer. Boxed, so that handing it to a blocking
/// thread and back moves one pointer.
struct Core {
    file: Buffered<Arc<std::fs::File>>,
    /// The path to delete once closed.
    delete_on_close: Option<String>,
    /// A copy of the bytes an asynchronous write works on, kept to reuse its memory.
    #[cfg(feature = "threading")]
    scratch: Vec<u8>,
}

impl Core {
    fn new(file: std::fs::File, buffer_size: usize, seekable: bool, position: u64) -> Box<Core> {
        // Shared only so that `length` works while an operation is in flight.
        Box::new(Core {
            file: Buffered::new(Arc::new(file), buffer_size, seekable, position),
            delete_on_close: None,
            #[cfg(feature = "threading")]
            scratch: Vec::new(),
        })
    }
}

impl Drop for Core {
    fn drop(&mut self) {
        let _ = self.file.flush_write();
        if let Some(path) = &self.delete_on_close {
            let _ = std::fs::remove_file(path);
        }
    }
}

enum State {
    Open(Box<Core>),
    /// A blocking thread has the core.
    #[cfg(feature = "threading")]
    InFlight(Box<asynchronous::InFlight>),
    Closed,
}

impl FileStream {
    /// `new FileStream(path, mode)`: read/write access (write-only for
    /// [`FileMode::Append`]), shared for reading.
    pub fn new(path: &str, mode: FileMode) -> Result<FileStream> {
        let access = if mode == FileMode::Append { FileAccess::Write } else { FileAccess::ReadWrite };
        Self::with_options(path, &FileStreamOptions::new(mode, access))
    }

    /// `new FileStream(path, mode, access)`
    pub fn with_access(path: &str, mode: FileMode, access: FileAccess) -> Result<FileStream> {
        Self::with_options(path, &FileStreamOptions::new(mode, access))
    }

    /// `new FileStream(path, mode, access, share)`
    pub fn with_share(path: &str, mode: FileMode, access: FileAccess, share: FileShare) -> Result<FileStream> {
        Self::with_options(path, &FileStreamOptions::new(mode, access).with_share(share))
    }

    /// `new FileStream(path, mode, access, share, bufferSize, options)`
    pub fn with_buffer(
        path: &str,
        mode: FileMode,
        access: FileAccess,
        share: FileShare,
        buffer_size: usize,
        options: FileOptions,
    ) -> Result<FileStream> {
        let opts = FileStreamOptions::new(mode, access).with_share(share).with_buffer_size(buffer_size);
        Self::with_options(path, &opts.with_options(options))
    }

    /// `new FileStream(path, FileStreamOptions)`
    pub fn with_options(path: &str, options: &FileStreamOptions) -> Result<FileStream> {
        let opened = open_file(path, options)?;
        let mut core = Core::new(opened.file, options.buffer_size, opened.seekable, opened.position);
        if options.mode == FileMode::Append && opened.seekable {
            core.file.append_start = Some(opened.position);
        }
        // Windows deletes the file itself.
        if options.options.has_flag(FileOptions::DELETE_ON_CLOSE) && !cfg!(windows) {
            core.delete_on_close = Some(opened.full_path.clone());
        }
        Ok(FileStream {
            state: State::Open(core),
            name: opened.full_path,
            access: options.access,
            is_async: options.options.has_flag(FileOptions::ASYNCHRONOUS),
        })
    }

    /// Wraps an already open `std::fs::File`, like `new FileStream(handle, access)`.
    /// The stream starts at the file's current position.
    pub fn from_file(file: std::fs::File, access: FileAccess) -> FileStream {
        Self::from_file_with_buffer_size(file, access, DEFAULT_BUFFER_SIZE)
    }

    /// `new FileStream(handle, access, bufferSize)`
    pub fn from_file_with_buffer_size(mut file: std::fs::File, access: FileAccess, buffer_size: usize) -> FileStream {
        let is_file = file.metadata().is_ok_and(|m| m.is_file());
        let (seekable, pos) = match file.stream_position() {
            Ok(pos) => (is_file, pos),
            Err(_) => (false, 0),
        };
        FileStream {
            state: State::Open(Core::new(file, buffer_size, seekable, pos)),
            name: String::new(),
            access,
            is_async: false,
        }
    }

    /// `Name`: the full path the stream was opened with (empty for a stream
    /// made from a handle).
    pub fn name(&self) -> &str {
        &self.name
    }

    /// `IsAsync`: whether the stream was opened with
    /// [`FileOptions::ASYNCHRONOUS`]. The asynchronous members work either way.
    pub fn is_async(&self) -> bool {
        self.is_async
    }

    /// The buffer size in use (0 when unbuffered).
    pub fn buffer_size(&self) -> usize {
        match &self.state {
            State::Open(core) => core.file.buffer_size(),
            #[cfg(feature = "threading")]
            State::InFlight(op) => op.buffer_size,
            State::Closed => 0,
        }
    }

    /// `Flush(flushToDisk: true)`: flushes the buffer and asks the OS to
    /// write the file's data and metadata to the device.
    pub fn flush_to_disk(&mut self) -> Result<()> {
        let name = self.name.clone();
        let core = self.core_mut()?;
        core.flush().map_err(|e| error::map(e, &name, Target::File))?;
        core.inner.sync_all().map_err(|e| error::map(e, &name, Target::File))
    }

    /// The `std::fs::File` underneath, after flushing buffered writes and
    /// moving the OS position to the stream's position (`SafeFileHandle`).
    pub fn into_file(mut self) -> Result<std::fs::File> {
        self.core_mut()?;
        let State::Open(mut core) = std::mem::replace(&mut self.state, State::Closed) else {
            return Err(error::file_closed());
        };
        core.file.release().map_err(|e| self.map(e))?;
        core.delete_on_close = None;
        let file = core.file.inner.clone();
        drop(core);
        match Arc::try_unwrap(file) {
            Ok(file) => Ok(file),
            Err(shared) => shared.try_clone().map_err(|e| self.map(e)),
        }
    }

    /// The open file, once an abandoned asynchronous operation has finished.
    fn core_mut(&mut self) -> Result<&mut Buffered<Arc<std::fs::File>>> {
        #[cfg(feature = "threading")]
        if let State::InFlight(_) = self.state {
            self.wait_in_flight()?;
        }
        match &mut self.state {
            State::Open(core) => Ok(&mut core.file),
            _ => Err(error::file_closed()),
        }
    }

    fn is_open(&self) -> bool {
        !matches!(self.state, State::Closed)
    }

    /// Whether the file can seek, and its logical position. During an
    /// abandoned operation, the position from before it.
    fn seekable_position(&self) -> Result<Option<u64>> {
        match &self.state {
            State::Open(core) => Ok(core.file.seekable.then(|| core.file.position())),
            #[cfg(feature = "threading")]
            State::InFlight(op) => Ok(op.position),
            State::Closed => Err(error::file_closed()),
        }
    }

    fn map(&self, err: io::Error) -> Exception {
        error::map(err, &self.name, Target::File)
    }

    fn check_read(&mut self) -> Result<&mut Buffered<Arc<std::fs::File>>> {
        let access = self.access;
        let core = self.core_mut()?;
        if !access.can_read() {
            return Err(error::unreadable());
        }
        Ok(core)
    }

    fn check_write(&mut self) -> Result<&mut Buffered<Arc<std::fs::File>>> {
        let access = self.access;
        let core = self.core_mut()?;
        if !access.can_write() {
            return Err(error::unwritable());
        }
        Ok(core)
    }
}

impl Read for FileStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let core = self.check_read()?;
        match core.read(buf) {
            Ok(n) => Ok(n),
            Err(e) => Err(self.map(e).into()),
        }
    }
}

impl Write for FileStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let core = self.check_write()?;
        match core.write(buf) {
            Ok(n) => Ok(n),
            Err(e) => Err(self.map(e).into()),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        let core = self.core_mut()?;
        match core.flush() {
            Ok(()) => Ok(()),
            Err(e) => Err(self.map(e).into()),
        }
    }
}

impl Seek for FileStream {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let core = self.core_mut()?;
        Ok(core.seek(pos)?)
    }
}

impl IDisposable for FileStream {
    /// `Dispose()`: flushes and closes the file. Errors are ignored here;
    /// call `flush` first to observe them.
    fn dispose(&mut self) {
        // Dropping the core flushes and closes. An operation in flight owns
        // the core, and drops it when it ends.
        self.state = State::Closed;
    }
}

impl Drop for FileStream {
    fn drop(&mut self) {
        self.dispose();
    }
}

impl Stream for FileStream {
    fn can_read(&self) -> bool {
        self.is_open() && self.access.can_read()
    }

    fn can_write(&self) -> bool {
        self.is_open() && self.access.can_write()
    }

    fn can_seek(&self) -> bool {
        self.seekable_position().is_ok_and(|p| p.is_some())
    }

    fn length(&self) -> Result<u64> {
        let position = self.seekable_position()?.ok_or_else(error::unseekable)?;
        let (file, pending_write) = match &self.state {
            State::Open(core) => (&core.file.inner, core.file.pending_write() > 0),
            #[cfg(feature = "threading")]
            State::InFlight(op) => (&op.file, op.pending_write),
            State::Closed => return Err(error::file_closed()),
        };
        let len = file.metadata().map_err(|e| self.map(e))?.len();
        Ok(if pending_write { len.max(position) } else { len })
    }

    fn position(&self) -> Result<u64> {
        self.seekable_position()?.ok_or_else(error::unseekable)
    }

    fn set_length(&mut self, value: u64) -> Result<()> {
        let name = self.name.clone();
        let access = self.access;
        let core = self.core_mut()?;
        if !core.seekable {
            return Err(error::unseekable());
        }
        if !access.can_write() {
            return Err(error::unwritable());
        }
        let position = core.prepare_set_length(value)?;
        core.inner.set_len(value).map_err(|e| error::map(e, &name, Target::File))?;
        core.finish_set_length(position, value)
    }

    fn read_byte(&mut self) -> Result<Option<u8>> {
        let core = self.check_read()?;
        match core.read_byte() {
            Ok(b) => Ok(b),
            Err(e) => Err(self.map(e)),
        }
    }

    #[cfg(feature = "threading")]
    fn read_async<'a>(&'a mut self, buffer: &'a mut [u8]) -> IoFuture<'a, usize> {
        asynchronous::read(self, buffer)
    }

    #[cfg(feature = "threading")]
    fn write_async<'a>(&'a mut self, buffer: &'a [u8]) -> IoFuture<'a, ()> {
        asynchronous::write(self, buffer)
    }

    #[cfg(feature = "threading")]
    fn flush_async(&mut self) -> IoFuture<'_, ()> {
        asynchronous::flush(self)
    }
}

impl std::fmt::Debug for FileStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FileStream")
            .field("name", &self.name)
            .field("access", &self.access)
            .field("closed", &!self.is_open())
            .finish()
    }
}

/// The asynchronous members: system calls on the thread pool's blocking threads.
#[cfg(feature = "threading")]
mod asynchronous {
    use super::*;
    use rustnet_system::{DisposeAsyncFuture, IAsyncDisposable};
    use rustnet_threading::Task;
    use std::sync::{Mutex, PoisonError};

    /// The most one blocking call transfers, which bounds the memory an
    /// operation needs and lets a cancellation take effect in between.
    const MAX_TRANSFER: usize = 1024 * 1024;

    /// An operation running on a blocking thread, and what the stream can
    /// report about the file meanwhile.
    pub(super) struct InFlight {
        /// In a mutex only to be `Sync`; it is never locked.
        task: Mutex<Task<Finished>>,
        pub(super) file: Arc<std::fs::File>,
        /// The position before the operation; `None` if the file cannot seek.
        pub(super) position: Option<u64>,
        pub(super) buffer_size: usize,
        /// Whether the buffer held unwritten data before the operation.
        pub(super) pending_write: bool,
        reading: bool,
    }

    struct Finished {
        core: Box<Core>,
        result: io::Result<usize>,
    }

    impl FileStream {
        fn finish(&mut self, finished: Result<Finished>) -> Result<usize> {
            match finished {
                Ok(Finished { core, result }) => {
                    self.state = State::Open(core);
                    result.map_err(|e| self.map(e))
                }
                Err(e) => {
                    // The runtime shut down before the operation ran, which closed the file.
                    self.state = State::Closed;
                    Err(e)
                }
            }
        }

        /// Blocks until an abandoned operation ends, and reports its error.
        pub(super) fn wait_in_flight(&mut self) -> Result<()> {
            match std::mem::replace(&mut self.state, State::Closed) {
                State::InFlight(op) => {
                    let finished = op.task.into_inner().unwrap_or_else(PoisonError::into_inner).result();
                    self.finish(finished).map(drop)
                }
                state => {
                    self.state = state;
                    Ok(())
                }
            }
        }

        /// Waits for the operation in flight, if any. Dropping the future
        /// leaves the operation in flight.
        async fn join(&mut self) -> Result<usize> {
            let State::InFlight(op) = &mut self.state else { return Ok(0) };
            let finished = op.task.get_mut().unwrap_or_else(PoisonError::into_inner).await;
            self.finish(finished)
        }

        /// The core, once an abandoned operation has finished.
        async fn core_async(&mut self) -> Result<&mut Box<Core>> {
            self.join().await?;
            match &mut self.state {
                State::Open(core) => Ok(core),
                _ => Err(error::file_closed()),
            }
        }

        /// Runs `operation` on a blocking thread and waits for it.
        async fn run<F>(&mut self, reading: bool, operation: F) -> Result<usize>
        where
            F: FnOnce(&mut Core) -> io::Result<usize> + Send + 'static,
        {
            self.join().await?;
            let mut core = match std::mem::replace(&mut self.state, State::Closed) {
                State::Open(core) => core,
                _ => return Err(error::file_closed()),
            };
            let file = core.file.inner.clone();
            let position = core.file.seekable.then(|| core.file.position());
            let buffer_size = core.file.buffer_size();
            let pending_write = core.file.pending_write() > 0;
            let task = Task::run_blocking(move || {
                let result = operation(&mut core);
                Ok(Finished { core, result })
            });
            self.state = State::InFlight(Box::new(InFlight {
                task: Mutex::new(task),
                file,
                position,
                buffer_size,
                pending_write,
                reading,
            }));
            self.join().await
        }
    }

    pub(super) fn read<'a>(stream: &'a mut FileStream, buffer: &'a mut [u8]) -> IoFuture<'a, usize> {
        if stream.is_open() && !stream.access.can_read() {
            return IoFuture::from_exception(error::unreadable());
        }
        match &mut stream.state {
            State::Open(core) => {
                if let Some(n) = core.file.try_read(buffer) {
                    return IoFuture::from_result(Ok(n));
                }
            }
            State::InFlight(_) => {}
            State::Closed => return IoFuture::from_exception(error::file_closed()),
        }
        IoFuture::new(async move {
            // An abandoned read may already have what we need.
            if let Some(n) = stream.core_async().await?.file.try_read(buffer) {
                return Ok(n);
            }
            let wanted = buffer.len().min(MAX_TRANSFER);
            stream.run(true, move |core| core.file.fill(wanted)).await?;
            // Nothing in the buffer after filling it is the end of the file.
            Ok(stream.core_async().await?.file.try_read(buffer).unwrap_or(0))
        })
    }

    pub(super) fn write<'a>(stream: &'a mut FileStream, buffer: &'a [u8]) -> IoFuture<'a, ()> {
        if stream.is_open() && !stream.access.can_write() {
            return IoFuture::from_exception(error::unwritable());
        }
        match &mut stream.state {
            State::Open(core) if core.file.can_buffer(buffer.len()) => {
                let result = core.file.write_all(buffer);
                return IoFuture::from_result(result.map_err(|e| stream.map(e)));
            }
            State::Open(_) | State::InFlight(_) => {}
            State::Closed => return IoFuture::from_exception(error::file_closed()),
        }
        IoFuture::new(async move {
            let mut rest = buffer;
            loop {
                let core = stream.core_async().await?;
                if rest.is_empty() {
                    return Ok(());
                }
                if core.file.can_buffer(rest.len()) {
                    return core.file.write_all(rest).map_err(|e| stream.map(e));
                }
                let (chunk, tail) = rest.split_at(rest.len().min(MAX_TRANSFER));
                let mut bytes = std::mem::take(&mut core.scratch);
                bytes.clear();
                bytes.extend_from_slice(chunk);
                stream
                    .run(false, move |core| {
                        let result = core.file.write_all(&bytes);
                        core.scratch = bytes;
                        result.map(|()| 0)
                    })
                    .await?;
                rest = tail;
            }
        })
    }

    pub(super) fn flush(stream: &mut FileStream) -> IoFuture<'_, ()> {
        match &stream.state {
            // `File::flush` does nothing, so only buffered data needs a system call.
            State::Open(core) if core.file.pending_write() == 0 => return IoFuture::from_result(Ok(())),
            State::Open(_) | State::InFlight(_) => {}
            State::Closed => return IoFuture::from_exception(error::file_closed()),
        }
        IoFuture::new(async move {
            if stream.core_async().await?.file.pending_write() > 0 {
                stream.run(false, |core| core.file.flush().map(|()| 0)).await?;
            }
            Ok(())
        })
    }

    impl IAsyncDisposable for FileStream {
        /// `DisposeAsync()`: flushes and closes the file without blocking
        /// the caller. Errors are ignored here; await
        /// [`flush_async`](Stream::flush_async) first to observe them.
        fn dispose_async(&mut self) -> DisposeAsyncFuture<'_> {
            Box::pin(async move {
                // An abandoned read of a pipe or terminal may never end.
                let endless_read = matches!(&self.state, State::InFlight(op) if op.reading && op.position.is_none());
                if !endless_read {
                    let _ = self.join().await;
                }
                if let State::Open(core) = std::mem::replace(&mut self.state, State::Closed) {
                    let _ = Task::run_blocking(move || {
                        drop(core);
                        Ok(())
                    })
                    .await;
                }
            })
        }
    }
}

#[cfg(unix)]
mod platform {
    use super::*;
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::io::AsRawFd;

    pub(super) const TRUNCATE_AFTER_LOCK: bool = true;

    /// The lock is taken after open(2), so truncation waits until then.
    pub(super) fn truncate_on_open(_open: &mut OpenOptions) {}

    pub(super) fn create_read_only(_open: &mut OpenOptions) {
        // std refuses `create` without write access; `configure` adds
        // O_CREAT itself, as .NET opens with O_RDONLY | O_CREAT.
    }

    pub(super) fn configure(open: &mut OpenOptions, options: &FileStreamOptions) {
        let mut flags = 0;
        if matches!(options.mode, FileMode::OpenOrCreate | FileMode::Append) && !options.access.can_write() {
            flags |= libc::O_CREAT;
        }
        if options.options.has_flag(FileOptions::WRITE_THROUGH) {
            flags |= libc::O_SYNC;
        }
        open.custom_flags(flags);
        if let Some(mode) = options.unix_create_mode {
            open.mode(mode.bits());
        }
    }

    pub(super) fn after_open(file: &std::fs::File, options: &FileStreamOptions, path: &str) -> Result<()> {
        let fd = file.as_raw_fd();
        let operation = if options.share == FileShare::NONE { libc::LOCK_EX } else { libc::LOCK_SH };
        // SAFETY: `fd` is a valid descriptor owned by `file`.
        if unsafe { libc::flock(fd, operation | libc::LOCK_NB) } != 0 {
            let err = io::Error::last_os_error();
            // Only "somebody else holds the lock" matters; file systems
            // without flock support are ignored, as in .NET.
            if err.raw_os_error() == Some(libc::EWOULDBLOCK) {
                return Err(error::sharing_violation(path));
            }
        }
        #[cfg(any(target_os = "linux", target_os = "android"))]
        {
            let advice = if options.options.has_flag(FileOptions::SEQUENTIAL_SCAN) {
                Some(libc::POSIX_FADV_SEQUENTIAL)
            } else if options.options.has_flag(FileOptions::RANDOM_ACCESS) {
                Some(libc::POSIX_FADV_RANDOM)
            } else {
                None
            };
            if let Some(advice) = advice {
                // SAFETY: valid descriptor; advice is only a hint.
                unsafe { libc::posix_fadvise(fd, 0, 0, advice) };
            }
        }
        Ok(())
    }

    pub(super) fn preallocate(file: &std::fs::File, size: u64, path: &str) -> Result<()> {
        #[cfg(any(target_os = "linux", target_os = "android"))]
        {
            let len = libc::off_t::try_from(size)
                .map_err(|_| Exception::argument_out_of_range("value", "Preallocation size is too large."))?;
            // SAFETY: valid descriptor.
            let rc = unsafe { libc::fallocate(file.as_raw_fd(), libc::FALLOC_FL_KEEP_SIZE, 0, len) };
            if rc != 0 {
                let err = io::Error::last_os_error();
                // Other errors mean the file system cannot preallocate: it is only a hint.
                if let Some(libc::ENOSPC | libc::EFBIG) = err.raw_os_error() {
                    let _ = std::fs::remove_file(path);
                    return Err(Exception::io(format!(
                        "Failed to create '{path}' with allocation size '{size}' because the disk was full."
                    )));
                }
            }
        }
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        let _ = (file, size, path);
        Ok(())
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;

    const GENERIC_READ: u32 = 0x8000_0000;
    const GENERIC_WRITE: u32 = 0x4000_0000;

    /// Windows checks sharing before truncating, so it is safe at open time.
    pub(super) const TRUNCATE_AFTER_LOCK: bool = false;

    pub(super) fn truncate_on_open(open: &mut OpenOptions) {
        open.truncate(true);
    }

    pub(super) fn create_read_only(open: &mut OpenOptions) {
        // std only allows `create` with write access; request read access
        // explicitly so the handle is still read-only, as in .NET.
        open.write(true).create(true).access_mode(GENERIC_READ);
    }

    pub(super) fn configure(open: &mut OpenOptions, options: &FileStreamOptions) {
        let access = match options.access {
            FileAccess::Read => GENERIC_READ,
            FileAccess::Write => GENERIC_WRITE,
            FileAccess::ReadWrite => GENERIC_READ | GENERIC_WRITE,
        };
        open.access_mode(access);
        open.share_mode(options.share.bits() & 0x7);
        let mut flags = 0u32;
        let o = options.options;
        if o.has_flag(FileOptions::WRITE_THROUGH) {
            flags |= 0x8000_0000;
        }
        if o.has_flag(FileOptions::DELETE_ON_CLOSE) {
            flags |= 0x0400_0000;
        }
        if o.has_flag(FileOptions::SEQUENTIAL_SCAN) {
            flags |= 0x0800_0000;
        }
        if o.has_flag(FileOptions::RANDOM_ACCESS) {
            flags |= 0x1000_0000;
        }
        open.custom_flags(flags);
        if o.has_flag(FileOptions::ENCRYPTED) {
            open.attributes(0x4000);
        }
    }

    pub(super) fn after_open(_file: &std::fs::File, _options: &FileStreamOptions, _path: &str) -> Result<()> {
        Ok(())
    }

    pub(super) fn preallocate(file: &std::fs::File, size: u64, path: &str) -> Result<()> {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_ALLOCATION_INFO, FileAllocationInfo, SetFileInformationByHandle,
        };
        let info = FILE_ALLOCATION_INFO { AllocationSize: size as i64 };
        // SAFETY: valid handle and a correctly sized info struct.
        let ok = unsafe {
            SetFileInformationByHandle(
                file.as_raw_handle() as _,
                FileAllocationInfo,
                (&info as *const FILE_ALLOCATION_INFO).cast(),
                std::mem::size_of::<FILE_ALLOCATION_INFO>() as u32,
            )
        };
        if ok == 0 {
            let err = io::Error::last_os_error();
            // ERROR_DISK_FULL / ERROR_FILE_TOO_LARGE
            if matches!(err.raw_os_error(), Some(112 | 223)) {
                return Err(Exception::io(format!(
                    "Failed to create '{path}' with allocation size '{size}' because the disk was full."
                )));
            }
        }
        Ok(())
    }
}

#[cfg(not(any(unix, windows)))]
mod platform {
    use super::*;

    pub(super) const TRUNCATE_AFTER_LOCK: bool = false;

    pub(super) fn truncate_on_open(open: &mut OpenOptions) {
        open.truncate(true);
    }

    pub(super) fn create_read_only(open: &mut OpenOptions) {
        open.write(true).create(true);
    }

    pub(super) fn configure(_open: &mut OpenOptions, _options: &FileStreamOptions) {}

    pub(super) fn after_open(_file: &std::fs::File, _options: &FileStreamOptions, _path: &str) -> Result<()> {
        Ok(())
    }

    pub(super) fn preallocate(_file: &std::fs::File, _size: u64, _path: &str) -> Result<()> {
        Ok(())
    }
}
