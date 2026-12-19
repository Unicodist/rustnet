//! `System.IO.FileStream` and the enums that control how files are opened.

use crate::Path;
use crate::buffered::Buffered;
use crate::error::{self, Target};
use crate::flags::dotnet_flags;
use crate::stream::Stream;
use rustnet_system::{Exception, IDisposable, Result};
use std::fs::OpenOptions;
use std::io::{self, Read, Seek, SeekFrom, Write};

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
        /// Asynchronous I/O. Accepted for compatibility; rustnet's async
        /// file API arrives with the async phase.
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
pub struct FileStream {
    core: Option<Buffered<std::fs::File>>,
    name: String,
    access: FileAccess,
    delete_on_close: bool,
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
        let mut core = Buffered::new(opened.file, options.buffer_size, opened.seekable, opened.position);
        if options.mode == FileMode::Append && opened.seekable {
            core.append_start = Some(opened.position);
        }
        Ok(FileStream {
            core: Some(core),
            name: opened.full_path,
            access: options.access,
            delete_on_close: options.options.has_flag(FileOptions::DELETE_ON_CLOSE) && !cfg!(windows),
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
            core: Some(Buffered::new(file, buffer_size, seekable, pos)),
            name: String::new(),
            access,
            delete_on_close: false,
        }
    }

    /// `Name`: the full path the stream was opened with (empty for a stream
    /// made from a handle).
    pub fn name(&self) -> &str {
        &self.name
    }

    /// `IsAsync`: always `false` for this synchronous stream.
    pub fn is_async(&self) -> bool {
        false
    }

    /// The buffer size in use (0 when unbuffered).
    pub fn buffer_size(&self) -> usize {
        self.core.as_ref().map_or(0, Buffered::buffer_size)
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
        let name = self.name.clone();
        let mut core = self.core.take().ok_or_else(error::file_closed)?;
        core.release().map_err(|e| error::map(e, &name, Target::File))?;
        self.delete_on_close = false;
        Ok(core.inner)
    }

    fn core(&self) -> Result<&Buffered<std::fs::File>> {
        self.core.as_ref().ok_or_else(error::file_closed)
    }

    fn core_mut(&mut self) -> Result<&mut Buffered<std::fs::File>> {
        self.core.as_mut().ok_or_else(error::file_closed)
    }

    fn map(&self, err: io::Error) -> Exception {
        error::map(err, &self.name, Target::File)
    }

    fn check_read(&mut self) -> Result<&mut Buffered<std::fs::File>> {
        let access = self.access;
        let core = self.core_mut()?;
        if !access.can_read() {
            return Err(error::unreadable());
        }
        Ok(core)
    }

    fn check_write(&mut self) -> Result<&mut Buffered<std::fs::File>> {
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
        if let Some(mut core) = self.core.take() {
            let _ = core.flush_write();
            drop(core);
            if self.delete_on_close && !self.name.is_empty() {
                let _ = std::fs::remove_file(&self.name);
            }
        }
    }
}

impl Drop for FileStream {
    fn drop(&mut self) {
        self.dispose();
    }
}

impl Stream for FileStream {
    fn can_read(&self) -> bool {
        self.core.is_some() && self.access.can_read()
    }

    fn can_write(&self) -> bool {
        self.core.is_some() && self.access.can_write()
    }

    fn can_seek(&self) -> bool {
        self.core.as_ref().is_some_and(|c| c.seekable)
    }

    fn length(&self) -> Result<u64> {
        let core = self.core()?;
        if !core.seekable {
            return Err(error::unseekable());
        }
        let len = core.inner.metadata().map_err(|e| self.map(e))?.len();
        let written_end = core.position();
        Ok(if core.pending_write() > 0 { len.max(written_end) } else { len })
    }

    fn position(&self) -> Result<u64> {
        let core = self.core()?;
        if !core.seekable {
            return Err(error::unseekable());
        }
        Ok(core.position())
    }

    fn set_length(&mut self, value: u64) -> Result<()> {
        let name = self.name.clone();
        let core = self.core_mut()?;
        if !core.seekable {
            return Err(error::unseekable());
        }
        if !self.access.can_write() {
            return Err(error::unwritable());
        }
        let core = self.core.as_mut().expect("checked");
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
}

impl std::fmt::Debug for FileStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FileStream")
            .field("name", &self.name)
            .field("access", &self.access)
            .field("closed", &self.core.is_none())
            .finish()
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
