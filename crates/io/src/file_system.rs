//! Attributes, timestamps and permissions shared by `File`, `Directory`,
//! `FileInfo` and `DirectoryInfo`.

use crate::Path;
use crate::UnixFileMode;
use crate::error::{self, Target};
use crate::flags::dotnet_flags;
use rustnet_system::{DateTime, DateTimeKind, Exception, Result};
use std::fs::{self, Metadata};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

dotnet_flags! {
    /// `System.IO.FileAttributes`
    ///
    /// On Windows these are the file system's attributes. On Unix, as in
    /// .NET, they are derived: `DIRECTORY`, `REPARSE_POINT` for symbolic
    /// links, `HIDDEN` for names starting with `.` (and the `UF_HIDDEN` flag
    /// on macOS), `READ_ONLY` when the current user lacks write permission,
    /// and `NORMAL` when none of those apply.
    pub struct FileAttributes: u32 {
        /// The file is read-only.
        const READ_ONLY = 0x1;
        /// The file is hidden.
        const HIDDEN = 0x2;
        /// The file is part of the operating system.
        const SYSTEM = 0x4;
        /// The path is a directory.
        const DIRECTORY = 0x10;
        /// The file is marked for backup or removal.
        const ARCHIVE = 0x20;
        /// Reserved.
        const DEVICE = 0x40;
        /// A file with no other attributes.
        const NORMAL = 0x80;
        /// A temporary file.
        const TEMPORARY = 0x100;
        /// A sparse file.
        const SPARSE_FILE = 0x200;
        /// A reparse point, such as a symbolic link.
        const REPARSE_POINT = 0x400;
        /// The file is compressed.
        const COMPRESSED = 0x800;
        /// The file is offline.
        const OFFLINE = 0x1000;
        /// The file is not indexed by the content indexing service.
        const NOT_CONTENT_INDEXED = 0x2000;
        /// The file is encrypted.
        const ENCRYPTED = 0x4000;
        /// The file is protected by integrity streams (ReFS).
        const INTEGRITY_STREAM = 0x8000;
        /// The file is excluded from the data integrity scan (ReFS).
        const NO_SCRUB_DATA = 0x20000;
    }
}

/// `DateTime.FromFileTimeUtc(0)`: what .NET reports for the times of a
/// path that does not exist.
pub(crate) const FILE_TIME_EPOCH_TICKS: i64 = 504_911_232_000_000_000;
const UNIX_EPOCH_TICKS: i64 = 621_355_968_000_000_000;

pub(crate) fn missing_time() -> DateTime {
    DateTime::from_ticks(FILE_TIME_EPOCH_TICKS, DateTimeKind::Utc).expect("valid constant")
}

/// Converts a `SystemTime` to a UTC `DateTime`.
pub(crate) fn to_date_time(time: SystemTime) -> DateTime {
    let ticks = match time.duration_since(UNIX_EPOCH) {
        Ok(d) => UNIX_EPOCH_TICKS.saturating_add(duration_ticks(d)),
        Err(e) => UNIX_EPOCH_TICKS.saturating_sub(duration_ticks(e.duration())),
    };
    let ticks = ticks.clamp(0, DateTime::MAX_VALUE.ticks());
    DateTime::from_ticks(ticks, DateTimeKind::Utc).expect("clamped to range")
}

fn duration_ticks(d: Duration) -> i64 {
    i64::try_from(d.as_nanos() / 100).unwrap_or(i64::MAX)
}

/// Converts a `DateTime` to a `SystemTime`. `Local` values need
/// `TimeZoneInfo`, which rustnet does not have yet, so only `Utc` and
/// `Unspecified` (treated as UTC) are accepted.
pub(crate) fn to_system_time(value: DateTime, param: &str) -> Result<SystemTime> {
    if value.kind() == DateTimeKind::Local {
        return Err(Exception::argument(
            param,
            "A Local DateTime needs time zone conversion, which is not supported yet; pass a UTC DateTime.",
        ));
    }
    let delta = i128::from(value.ticks()) - i128::from(UNIX_EPOCH_TICKS);
    let nanos = delta * 100;
    let magnitude =
        Duration::new((nanos.unsigned_abs() / 1_000_000_000) as u64, (nanos.unsigned_abs() % 1_000_000_000) as u32);
    let time = if nanos >= 0 { UNIX_EPOCH.checked_add(magnitude) } else { UNIX_EPOCH.checked_sub(magnitude) };
    time.ok_or_else(|| {
        Exception::argument_out_of_range(param, "The file time is out of the range the platform supports.")
    })
}

/// A snapshot of what `FileSystemInfo` reports about a path.
#[derive(Debug, Clone)]
pub(crate) struct Status {
    pub(crate) attributes: FileAttributes,
    pub(crate) length: u64,
    pub(crate) is_directory: bool,
    pub(crate) creation_time: DateTime,
    pub(crate) last_access_time: DateTime,
    pub(crate) last_write_time: DateTime,
    pub(crate) unix_mode: u32,
}

/// The status of `path`, `None` when nothing exists there. A symbolic link
/// reports its target's type, times and length, plus `REPARSE_POINT`; a
/// broken link reports the link itself.
pub(crate) fn status(path: &str) -> Result<Option<Status>> {
    let link = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if is_not_found(&e) => return Ok(None),
        Err(e) => return Err(error::map(e, path, Target::File)),
    };
    let is_link = link.file_type().is_symlink();
    let meta = if is_link { fs::metadata(path).unwrap_or_else(|_| link.clone()) } else { link };
    let mut attributes = attributes_of(path, &meta);
    if is_link {
        attributes = (attributes & !FileAttributes::NORMAL) | FileAttributes::REPARSE_POINT;
    }
    Ok(Some(Status {
        attributes,
        length: if meta.is_dir() { 0 } else { meta.len() },
        is_directory: meta.is_dir(),
        creation_time: creation_time(&meta),
        last_access_time: meta.accessed().map_or_else(|_| missing_time(), to_date_time),
        last_write_time: meta.modified().map_or_else(|_| missing_time(), to_date_time),
        unix_mode: unix_mode(&meta),
    }))
}

pub(crate) fn is_not_found(e: &std::io::Error) -> bool {
    if e.kind() == std::io::ErrorKind::NotFound {
        return true;
    }
    #[cfg(unix)]
    if e.raw_os_error() == Some(libc::ENOTDIR) {
        return true;
    }
    #[cfg(windows)]
    if matches!(e.raw_os_error(), Some(3 | 123 | 161)) {
        // ERROR_PATH_NOT_FOUND, ERROR_INVALID_NAME, ERROR_BAD_PATHNAME
        return true;
    }
    false
}

fn creation_time(meta: &Metadata) -> DateTime {
    if let Ok(created) = meta.created() {
        return to_date_time(created);
    }
    // Without a birth time, .NET reports the older of ctime and mtime.
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let ctime =
            UNIX_EPOCH + Duration::new(meta.ctime().max(0) as u64, meta.ctime_nsec().clamp(0, 999_999_999) as u32);
        let oldest = meta.modified().map_or(ctime, |m| m.min(ctime));
        return to_date_time(oldest);
    }
    #[allow(unreachable_code)]
    meta.modified().map_or_else(|_| missing_time(), to_date_time)
}

#[cfg(unix)]
fn unix_mode(meta: &Metadata) -> u32 {
    use std::os::unix::fs::MetadataExt;
    meta.mode() & 0o7777
}

#[cfg(not(unix))]
fn unix_mode(_meta: &Metadata) -> u32 {
    0
}

#[cfg(windows)]
fn attributes_of(_path: &str, meta: &Metadata) -> FileAttributes {
    use std::os::windows::fs::MetadataExt;
    FileAttributes::from_bits(meta.file_attributes())
}

#[cfg(unix)]
fn attributes_of(path: &str, meta: &Metadata) -> FileAttributes {
    use std::os::unix::fs::MetadataExt;
    let mut attributes = FileAttributes::from_bits(0);
    if meta.is_dir() {
        attributes |= FileAttributes::DIRECTORY;
    }
    if is_read_only(meta.mode(), meta.uid(), meta.gid()) {
        attributes |= FileAttributes::READ_ONLY;
    }
    let name = crate::Path::get_file_name(crate::Path::trim_ending_directory_separator(path));
    if name.starts_with('.') && name != "." && name != ".." {
        attributes |= FileAttributes::HIDDEN;
    }
    #[cfg(target_vendor = "apple")]
    {
        use std::os::darwin::fs::MetadataExt as _;
        if meta.st_flags() & libc::UF_HIDDEN != 0 {
            attributes |= FileAttributes::HIDDEN;
        }
    }
    if attributes.is_empty() { FileAttributes::NORMAL } else { attributes }
}

#[cfg(not(any(unix, windows)))]
fn attributes_of(_path: &str, meta: &Metadata) -> FileAttributes {
    let mut attributes = FileAttributes::from_bits(0);
    if meta.is_dir() {
        attributes |= FileAttributes::DIRECTORY;
    }
    if meta.permissions().readonly() {
        attributes |= FileAttributes::READ_ONLY;
    }
    if attributes.is_empty() { FileAttributes::NORMAL } else { attributes }
}

/// Whether the permission bits that apply to the current user (owner,
/// group or other) allow reading but not writing, as .NET decides
/// `ReadOnly` on Unix.
#[cfg(unix)]
fn is_read_only(mode: u32, uid: u32, gid: u32) -> bool {
    let read_only = |read: u32, write: u32| mode & read != 0 && mode & write == 0;
    // SAFETY: no preconditions.
    if uid == unsafe { libc::geteuid() } {
        return read_only(0o400, 0o200);
    }
    if is_group_member(gid) {
        return read_only(0o040, 0o020);
    }
    read_only(0o004, 0o002)
}

#[cfg(unix)]
fn is_group_member(gid: u32) -> bool {
    // SAFETY: no preconditions.
    if unsafe { libc::getegid() } == gid {
        return true;
    }
    // SAFETY: a null buffer with size 0 asks for the count.
    let count = unsafe { libc::getgroups(0, std::ptr::null_mut()) };
    if count <= 0 {
        return false;
    }
    let mut groups = vec![0 as libc::gid_t; count as usize];
    // SAFETY: the buffer holds `count` entries.
    let n = unsafe { libc::getgroups(count, groups.as_mut_ptr()) };
    n > 0 && groups[..n as usize].contains(&gid)
}

/// Whether `a` and `b` name the same file system object (not following a
/// final symbolic link), e.g. two spellings that differ only in case on a
/// case-insensitive volume.
pub(crate) fn same_file(a: &str, b: &str) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        match (fs::symlink_metadata(a), fs::symlink_metadata(b)) {
            (Ok(x), Ok(y)) => x.dev() == y.dev() && x.ino() == y.ino(),
            _ => false,
        }
    }
    #[cfg(windows)]
    {
        match (file_id(a), file_id(b)) {
            (Some(x), Some(y)) => x == y,
            _ => false,
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (a, b);
        false
    }
}

/// Whether `a` and `b` are the same directory entry, not just the same file:
/// two spellings of one name (case, Unicode normalization, 8.3 short names,
/// a symlinked parent) rather than two hard links.
pub(crate) fn same_entry(a: &str, b: &str) -> bool {
    if !same_file(a, b) {
        return false;
    }
    if a == b {
        return true;
    }
    let (Some(dir_a), Some(dir_b)) = (Path::get_directory_name(a), Path::get_directory_name(b)) else {
        return true;
    };
    let (name_a, name_b) = (Path::get_file_name(a), Path::get_file_name(b));
    if !same_directory(&dir_a, &dir_b) {
        return false;
    }
    if name_a == name_b {
        return true;
    }
    // One directory, two spellings: find the listed entry each one names
    // (exactly, else ignoring case). Two different entries are two links; a
    // spelling the listing doesn't show (normalization, short names) can
    // only be another form of the one name.
    // When the directory can't be listed, say yes: callers then rename
    // (harmless) and never unlink what may be a file's only name.
    let Ok(entries) = fs::read_dir(if dir_a.is_empty() { "." } else { &dir_a }) else {
        return true;
    };
    let names: Vec<String> = entries.flatten().filter_map(|e| e.file_name().into_string().ok()).collect();
    let find = |name: &str| {
        names.iter().position(|n| n == name).or_else(|| names.iter().position(|n| crate::path::eq_ignore_case(n, name)))
    };
    match (find(name_a), find(name_b)) {
        (Some(x), Some(y)) => x == y,
        _ => true,
    }
}

/// Whether moving `a` to `b` only respells the path of one entry (e.g.
/// changing the case of its name or a parent's on a case-insensitive
/// volume), as opposed to reaching it again through a symlinked parent.
pub(crate) fn is_respelling(a: &str, b: &str) -> bool {
    a != b
        && (Path::get_file_name(a) != Path::get_file_name(b) || crate::path::eq_ignore_case(a, b))
        && same_entry(a, b)
}

fn same_directory(a: &str, b: &str) -> bool {
    let (a, b) = (if a.is_empty() { "." } else { a }, if b.is_empty() { "." } else { b });
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        match (fs::metadata(a), fs::metadata(b)) {
            (Ok(x), Ok(y)) => x.dev() == y.dev() && x.ino() == y.ino(),
            _ => false,
        }
    }
    #[cfg(not(unix))]
    {
        same_file(a, b)
    }
}

#[cfg(windows)]
fn file_id(path: &str) -> Option<(u32, u32, u32)> {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle};
    // No access rights needed; open reparse points and directories themselves.
    let file = fs::OpenOptions::new()
        .access_mode(0)
        .share_mode(0x7)
        .custom_flags(0x0200_0000 | 0x0020_0000)
        .open(path)
        .ok()?;
    // SAFETY: a zeroed plain-data struct, filled by the call.
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: valid handle and out pointer.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle() as _, &mut info) } == 0 {
        return None;
    }
    Some((info.dwVolumeSerialNumber, info.nFileIndexHigh, info.nFileIndexLow))
}

/// `File.SetAttributes` / `FileSystemInfo.Attributes = value`.
pub(crate) fn set_attributes(path: &str, attributes: FileAttributes) -> Result<()> {
    let meta = fs::metadata(path).map_err(|e| error::map(e, path, Target::File))?;
    platform_set_attributes(path, &meta, attributes)
}

#[cfg(unix)]
fn platform_set_attributes(path: &str, meta: &Metadata, attributes: FileAttributes) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mode = meta.permissions().mode();
    let new_mode = if attributes.has_flag(FileAttributes::READ_ONLY) { mode & !0o222 } else { mode | 0o200 };
    if new_mode != mode {
        fs::set_permissions(path, fs::Permissions::from_mode(new_mode))
            .map_err(|e| error::map(e, path, Target::File))?;
    }
    #[cfg(target_vendor = "apple")]
    {
        use std::os::darwin::fs::MetadataExt as _;
        let flags = meta.st_flags();
        let hidden = attributes.has_flag(FileAttributes::HIDDEN);
        let new_flags = if hidden { flags | libc::UF_HIDDEN } else { flags & !libc::UF_HIDDEN };
        if new_flags != flags {
            let c_path =
                std::ffi::CString::new(path).map_err(|_| Exception::argument("path", "Null character in path."))?;
            // SAFETY: valid NUL-terminated path.
            if unsafe { libc::chflags(c_path.as_ptr(), new_flags) } != 0 {
                return Err(error::map(std::io::Error::last_os_error(), path, Target::File));
            }
        }
    }
    Ok(())
}

#[cfg(windows)]
fn platform_set_attributes(path: &str, _meta: &Metadata, attributes: FileAttributes) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::SetFileAttributesW;
    let wide: Vec<u16> = std::ffi::OsStr::new(path).encode_wide().chain(Some(0)).collect();
    // SAFETY: `wide` is NUL-terminated.
    if unsafe { SetFileAttributesW(wide.as_ptr(), attributes.bits()) } == 0 {
        return Err(error::map(std::io::Error::last_os_error(), path, Target::File));
    }
    Ok(())
}

#[cfg(not(any(unix, windows)))]
fn platform_set_attributes(path: &str, meta: &Metadata, attributes: FileAttributes) -> Result<()> {
    let mut permissions = meta.permissions();
    permissions.set_readonly(attributes.has_flag(FileAttributes::READ_ONLY));
    fs::set_permissions(path, permissions).map_err(|e| error::map(e, path, Target::File))
}

/// Which timestamp to change.
#[derive(Clone, Copy)]
pub(crate) enum TimeKind {
    Creation,
    LastAccess,
    LastWrite,
}

/// Sets one timestamp of a file or directory.
pub(crate) fn set_time(path: &str, kind: TimeKind, value: DateTime, target: Target) -> Result<()> {
    let param = match kind {
        TimeKind::Creation => "creationTimeUtc",
        TimeKind::LastAccess => "lastAccessTimeUtc",
        TimeKind::LastWrite => "lastWriteTimeUtc",
    };
    let time = to_system_time(value, param)?;
    set_time_os(path, kind, time).map_err(|e| error::map(e, path, target))
}

/// Unix: `utimensat` on the path, which needs no read access and never
/// blocks (opening a FIFO would), as .NET does.
#[cfg(unix)]
fn set_time_os(path: &str, kind: TimeKind, time: SystemTime) -> std::io::Result<()> {
    let c_path = std::ffi::CString::new(path).map_err(|_| std::io::Error::from(std::io::ErrorKind::InvalidInput))?;
    let ts = to_timespec(time)?;
    #[cfg(target_vendor = "apple")]
    if let TimeKind::Creation = kind {
        // SAFETY: a zeroed plain-data struct.
        let mut attrs: libc::attrlist = unsafe { std::mem::zeroed() };
        attrs.bitmapcount = libc::ATTR_BIT_MAP_COUNT;
        attrs.commonattr = libc::ATTR_CMN_CRTIME;
        let mut buf = ts;
        // SAFETY: valid path, attribute list and buffer of the declared size.
        let rc = unsafe {
            libc::setattrlist(
                c_path.as_ptr(),
                (&mut attrs as *mut libc::attrlist).cast(),
                (&mut buf as *mut libc::timespec).cast(),
                std::mem::size_of::<libc::timespec>(),
                0,
            )
        };
        return if rc == 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) };
    }
    let omit = libc::timespec { tv_sec: 0, tv_nsec: libc::UTIME_OMIT };
    // Platforms without a settable birth time: like .NET, set the last write
    // time, which they report as the creation time when it is the oldest.
    let times = match kind {
        TimeKind::LastAccess => [ts, omit],
        TimeKind::LastWrite | TimeKind::Creation => [omit, ts],
    };
    // SAFETY: valid path and a two-element timespec array.
    if unsafe { libc::utimensat(libc::AT_FDCWD, c_path.as_ptr(), times.as_ptr(), 0) } == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(unix)]
fn to_timespec(time: SystemTime) -> std::io::Result<libc::timespec> {
    let (secs, nanos) = match time.duration_since(UNIX_EPOCH) {
        Ok(d) => (d.as_secs() as i64, i64::from(d.subsec_nanos())),
        Err(e) => {
            let d = e.duration();
            let (s, n) = (-(d.as_secs() as i64), i64::from(d.subsec_nanos()));
            if n == 0 { (s, 0) } else { (s - 1, 1_000_000_000 - n) }
        }
    };
    // A 32-bit time_t can't hold dates outside 1901-2038: fail, don't wrap.
    let tv_sec = libc::time_t::try_from(secs).map_err(|_| std::io::Error::from(std::io::ErrorKind::InvalidInput))?;
    Ok(libc::timespec { tv_sec, tv_nsec: nanos as _ })
}

#[cfg(not(unix))]
fn set_time_os(path: &str, kind: TimeKind, time: SystemTime) -> std::io::Result<()> {
    let file = open_for_times(path)?;
    let mut times = fs::FileTimes::new();
    match kind {
        TimeKind::LastAccess => times = times.set_accessed(time),
        TimeKind::LastWrite => times = times.set_modified(time),
        TimeKind::Creation => times = set_created(times, time),
    }
    file.set_times(times)
}

#[cfg(windows)]
fn set_created(times: fs::FileTimes, time: SystemTime) -> fs::FileTimes {
    use std::os::windows::fs::FileTimesExt;
    times.set_created(time)
}

#[cfg(not(any(unix, windows)))]
fn set_created(times: fs::FileTimes, time: SystemTime) -> fs::FileTimes {
    times.set_modified(time)
}

#[cfg(windows)]
fn open_for_times(path: &str) -> std::io::Result<fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    // FILE_WRITE_ATTRIBUTES, plus FILE_FLAG_BACKUP_SEMANTICS so directories open.
    fs::OpenOptions::new().access_mode(0x100).custom_flags(0x0200_0000).share_mode(0x7).open(path)
}

#[cfg(not(any(unix, windows)))]
fn open_for_times(path: &str) -> std::io::Result<fs::File> {
    fs::File::open(path)
}

/// `GetUnixFileMode`
#[cfg(unix)]
pub(crate) fn get_unix_file_mode(path: &str, target: Target) -> Result<UnixFileMode> {
    let meta = fs::metadata(path).map_err(|e| error::map(e, path, target))?;
    Ok(UnixFileMode::from_bits(unix_mode(&meta)))
}

/// `SetUnixFileMode`
#[cfg(unix)]
pub(crate) fn set_unix_file_mode(path: &str, mode: UnixFileMode, target: Target) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    if mode.bits() & !0o7777 != 0 {
        return Err(Exception::argument_out_of_range("mode", "Invalid Unix file mode."));
    }
    fs::set_permissions(path, fs::Permissions::from_mode(mode.bits())).map_err(|e| error::map(e, path, target))
}

#[cfg(not(unix))]
pub(crate) fn get_unix_file_mode(_path: &str, _target: Target) -> Result<UnixFileMode> {
    Err(unix_only())
}

#[cfg(not(unix))]
pub(crate) fn set_unix_file_mode(_path: &str, _mode: UnixFileMode, _target: Target) -> Result<()> {
    Err(unix_only())
}

#[cfg(not(unix))]
fn unix_only() -> Exception {
    Exception::of_kind(
        rustnet_system::ExceptionKind::PlatformNotSupportedException,
        "Unix file modes are not supported on this platform.",
    )
}

/// `File.CreateSymbolicLink` / `Directory.CreateSymbolicLink`.
pub(crate) fn create_symbolic_link(path: &str, target_path: &str, is_directory: bool) -> Result<()> {
    error::validate_path(path, "path")?;
    error::validate_path(target_path, "pathToTarget")?;
    let full = crate::Path::get_full_path(path)?;
    if fs::symlink_metadata(&full).is_ok() {
        return Err(error::already_exists(&full));
    }
    #[cfg(unix)]
    let result = {
        let _ = is_directory;
        std::os::unix::fs::symlink(target_path, &full)
    };
    #[cfg(windows)]
    let result = if is_directory {
        std::os::windows::fs::symlink_dir(target_path, &full)
    } else {
        std::os::windows::fs::symlink_file(target_path, &full)
    };
    #[cfg(not(any(unix, windows)))]
    let result: std::io::Result<()> = {
        let _ = is_directory;
        Err(std::io::Error::from(std::io::ErrorKind::Unsupported))
    };
    result.map_err(|e| error::map(e, &full, Target::File))
}

/// `LinkTarget`: the target a symbolic link points to, as stored.
pub(crate) fn link_target(path: &str) -> Option<String> {
    fs::read_link(path).ok().map(|p| p.to_string_lossy().into_owned())
}

/// `ResolveLinkTarget(returnFinalTarget)`: the full path of the link's
/// target (or of the final target of a chain), or `None` when `path` is
/// not a link.
pub(crate) fn resolve_link_target(path: &str, return_final_target: bool, target: Target) -> Result<Option<String>> {
    let full = crate::Path::get_full_path(path)?;
    let first = match fs::read_link(&full) {
        Ok(t) => t,
        Err(e) if is_not_found(&e) => return Err(error::map(e, &full, target)),
        Err(_) => return Ok(None),
    };
    let mut current_dir = crate::Path::get_directory_name(&full).unwrap_or_default();
    let mut resolved = crate::Path::get_full_path_with_base(&first.to_string_lossy(), &current_dir)?;
    if return_final_target {
        // Follow at most 40 links (Linux's MAXSYMLINKS), then report a loop.
        for _ in 0..40 {
            match fs::read_link(&resolved) {
                Ok(next) => {
                    current_dir = crate::Path::get_directory_name(&resolved).unwrap_or_default();
                    resolved = crate::Path::get_full_path_with_base(&next.to_string_lossy(), &current_dir)?;
                }
                Err(_) => return Ok(Some(resolved)),
            }
        }
        return Err(Exception::io(format!("Too many levels of symbolic links : '{full}'")));
    }
    Ok(Some(resolved))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_conversion_round_trips() {
        let t = UNIX_EPOCH + Duration::new(1_700_000_000, 123_456_700);
        let dt = to_date_time(t);
        assert_eq!(dt.kind(), DateTimeKind::Utc);
        assert_eq!(to_system_time(dt, "x").unwrap(), t);
        let before = UNIX_EPOCH - Duration::from_secs(86_400);
        assert_eq!(to_system_time(to_date_time(before), "x").unwrap(), before);
        assert_eq!(missing_time().year(), 1601);
        assert!(to_system_time(DateTime::utc_now().specify_kind(DateTimeKind::Local), "x").is_err());
    }

    #[test]
    fn flags_format_like_dotnet() {
        assert_eq!((FileAttributes::HIDDEN | FileAttributes::READ_ONLY).to_string(), "ReadOnly, Hidden");
        assert_eq!(FileAttributes::NORMAL.to_string(), "Normal");
        assert_eq!(FileAttributes::from_bits(0x0010_0000).to_string(), "1048576");
        assert!((FileAttributes::DIRECTORY | FileAttributes::HIDDEN).has_flag(FileAttributes::DIRECTORY));
    }
}
