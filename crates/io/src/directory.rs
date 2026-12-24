//! `System.IO.Directory`: static operations on directories.

use crate::Path;
use crate::enumeration::{EnumerationOptions, Enumerator, Kind, SearchOption};
use crate::error::{self, Target};
use crate::file_stream::UnixFileMode;
use crate::file_system::{self, TimeKind};
use crate::file_system_info::{DirectoryInfo, FileSystemInfo};
use rustnet_system::{DateTime, Exception, Result};
use std::fs;

/// `System.IO.Directory`: creating, enumerating, moving and deleting
/// directories.
///
/// ```
/// use rustnet_io::{Directory, File, Path, SearchOption};
///
/// let root = Directory::create_temp_subdirectory(Some("demo"))?.full_name().to_owned();
/// Directory::create_directory(&Path::combine(&root, "logs/old"))?;
/// File::write_all_text(&Path::combine(&root, "logs/today.log"), "ok")?;
/// File::write_all_text(&Path::combine(&root, "logs/old/2025.log"), "old")?;
///
/// let mut logs = Directory::get_files_with_search_option(&root, "*.log", SearchOption::AllDirectories)?;
/// logs.sort();
/// assert_eq!(logs.len(), 2);
/// assert!(logs[1].ends_with("today.log"));
/// Directory::delete_recursive(&root)?;
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
pub struct Directory(());

/// The lazy sequence of paths returned by `Directory.Enumerate*`. Each item
/// is a path, or the error that stopped the enumeration.
pub struct PathEnumerator(pub(crate) Enumerator);

impl Iterator for PathEnumerator {
    type Item = Result<String>;

    fn next(&mut self) -> Option<Result<String>> {
        self.0.next()
    }
}

impl std::iter::FusedIterator for PathEnumerator {}

impl std::fmt::Debug for PathEnumerator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PathEnumerator")
    }
}

macro_rules! enumerate_family {
    ($kind:expr, $what:literal,
     $get:ident, $get_pattern:ident, $get_search:ident, $get_options:ident,
     $enumerate:ident, $enum_pattern:ident, $enum_search:ident, $enum_options:ident) => {
        #[doc = concat!("`Directory.Get", $what, "(path)`: every match in `path`, eagerly.")]
        pub fn $get(path: &str) -> Result<Vec<String>> {
            Self::$enumerate(path)?.collect()
        }

        #[doc = concat!("`Directory.Get", $what, "(path, searchPattern)`")]
        pub fn $get_pattern(path: &str, search_pattern: &str) -> Result<Vec<String>> {
            Self::$enum_pattern(path, search_pattern)?.collect()
        }

        #[doc = concat!("`Directory.Get", $what, "(path, searchPattern, searchOption)`")]
        pub fn $get_search(path: &str, search_pattern: &str, search_option: SearchOption) -> Result<Vec<String>> {
            Self::$enum_search(path, search_pattern, search_option)?.collect()
        }

        #[doc = concat!("`Directory.Get", $what, "(path, searchPattern, enumerationOptions)`")]
        pub fn $get_options(path: &str, search_pattern: &str, options: &EnumerationOptions) -> Result<Vec<String>> {
            Self::$enum_options(path, search_pattern, options)?.collect()
        }

        #[doc = concat!("`Directory.Enumerate", $what, "(path)`: opens `path` now and yields matches lazily.")]
        pub fn $enumerate(path: &str) -> Result<PathEnumerator> {
            Self::$enum_search(path, "*", SearchOption::TopDirectoryOnly)
        }

        #[doc = concat!("`Directory.Enumerate", $what, "(path, searchPattern)`")]
        pub fn $enum_pattern(path: &str, search_pattern: &str) -> Result<PathEnumerator> {
            Self::$enum_search(path, search_pattern, SearchOption::TopDirectoryOnly)
        }

        #[doc = concat!("`Directory.Enumerate", $what, "(path, searchPattern, searchOption)`: Win32 wildcard rules, nothing skipped.")]
        pub fn $enum_search(path: &str, search_pattern: &str, search_option: SearchOption) -> Result<PathEnumerator> {
            Self::$enum_options(path, search_pattern, &EnumerationOptions::compatible(search_option))
        }

        #[doc = concat!("`Directory.Enumerate", $what, "(path, searchPattern, enumerationOptions)`")]
        pub fn $enum_options(path: &str, search_pattern: &str, options: &EnumerationOptions) -> Result<PathEnumerator> {
            Ok(PathEnumerator(Enumerator::new(path, search_pattern, options, $kind)?))
        }
    };
}

impl Directory {
    enumerate_family!(
        Kind::Files,
        "Files",
        get_files,
        get_files_with_pattern,
        get_files_with_search_option,
        get_files_with_options,
        enumerate_files,
        enumerate_files_with_pattern,
        enumerate_files_with_search_option,
        enumerate_files_with_options
    );

    enumerate_family!(
        Kind::Directories,
        "Directories",
        get_directories,
        get_directories_with_pattern,
        get_directories_with_search_option,
        get_directories_with_options,
        enumerate_directories,
        enumerate_directories_with_pattern,
        enumerate_directories_with_search_option,
        enumerate_directories_with_options
    );

    enumerate_family!(
        Kind::Both,
        "FileSystemEntries",
        get_file_system_entries,
        get_file_system_entries_with_pattern,
        get_file_system_entries_with_search_option,
        get_file_system_entries_with_options,
        enumerate_file_system_entries,
        enumerate_file_system_entries_with_pattern,
        enumerate_file_system_entries_with_search_option,
        enumerate_file_system_entries_with_options
    );

    /// `Directory.CreateDirectory(path)`: creates the directory and any
    /// missing parents. An existing directory is fine; an existing file is
    /// an `IOException`.
    pub fn create_directory(path: &str) -> Result<DirectoryInfo> {
        let full = checked_full_path(path)?;
        create_all(&full, None)?;
        DirectoryInfo::new(path)
    }

    /// `Directory.CreateDirectory(path, unixCreateMode)`: as
    /// [`create_directory`](Self::create_directory), giving new directories
    /// the permissions `unix_create_mode` (less the umask). Throws
    /// `PlatformNotSupportedException` on Windows.
    pub fn create_directory_with_mode(path: &str, unix_create_mode: UnixFileMode) -> Result<DirectoryInfo> {
        let full = checked_full_path(path)?;
        if cfg!(not(unix)) {
            return Err(Exception::of_kind(
                rustnet_system::ExceptionKind::PlatformNotSupportedException,
                "Unix file modes are not supported on this platform.",
            ));
        }
        if unix_create_mode.bits() & !0o7777 != 0 {
            return Err(Exception::argument_out_of_range("unixCreateMode", "Invalid Unix file mode."));
        }
        create_all(&full, Some(unix_create_mode.bits()))?;
        DirectoryInfo::new(path)
    }

    /// `Directory.CreateTempSubdirectory(prefix)`: a new, uniquely named
    /// directory in the temporary directory, readable only by its owner.
    pub fn create_temp_subdirectory(prefix: Option<&str>) -> Result<DirectoryInfo> {
        let prefix = prefix.unwrap_or("");
        if prefix.contains(|c| c == '/' || (cfg!(windows) && c == '\\')) || prefix.contains('\0') {
            return Err(Exception::argument("prefix", "The value may not contain directory separator characters."));
        }
        let temp = Path::get_temp_path();
        loop {
            let mut bytes = [0u8; 6];
            crate::random_bytes(&mut bytes);
            const ALPHABET: &[u8; 36] = b"abcdefghijklmnopqrstuvwxyz0123456789";
            let suffix: String = bytes.iter().map(|b| char::from(ALPHABET[usize::from(*b) % 36])).collect();
            let path = format!("{temp}{prefix}{suffix}");
            #[cfg_attr(not(unix), allow(unused_mut))]
            let mut builder = fs::DirBuilder::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            match builder.create(&path) {
                Ok(()) => return DirectoryInfo::new(&path),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(error::map(e, &path, Target::Directory)),
            }
        }
    }

    /// `Directory.Exists(path)`: never throws.
    pub fn exists(path: &str) -> bool {
        !path.is_empty() && !path.as_bytes().contains(&0) && fs::metadata(path).is_ok_and(|m| m.is_dir())
    }

    /// `Directory.Delete(path)`: deletes an empty directory.
    pub fn delete(path: &str) -> Result<()> {
        let full = checked_full_path(path)?;
        match fs::symlink_metadata(&full) {
            Err(e) => return Err(error::map(e, &full, Target::Directory)),
            Ok(m) if !m.is_dir() && !m.file_type().is_symlink() => return Err(invalid_directory_name(&full)),
            Ok(_) => {}
        }
        let result = if fs::symlink_metadata(&full).is_ok_and(|m| m.file_type().is_symlink()) {
            remove_link(&full)
        } else {
            fs::remove_dir(&full)
        };
        result.map_err(|e| error::map(e, &full, Target::Directory))
    }

    /// `Directory.Delete(path, recursive: true)`: deletes the directory and
    /// everything in it. A symbolic link is removed without touching its
    /// target.
    pub fn delete_recursive(path: &str) -> Result<()> {
        let full = checked_full_path(path)?;
        match fs::symlink_metadata(&full) {
            Err(e) => Err(error::map(e, &full, Target::Directory)),
            Ok(m) if m.file_type().is_symlink() => {
                remove_link(&full).map_err(|e| error::map(e, &full, Target::Directory))
            }
            Ok(m) if !m.is_dir() => Err(invalid_directory_name(&full)),
            Ok(_) => fs::remove_dir_all(&full).map_err(|e| error::map(e, &full, Target::Directory)),
        }
    }

    /// `Directory.Move(sourceDirName, destDirName)`: renames a directory
    /// (or file). The destination must not exist.
    pub fn move_(source_dir_name: &str, dest_dir_name: &str) -> Result<()> {
        error::validate_path(source_dir_name, "sourceDirName")?;
        error::validate_path(dest_dir_name, "destDirName")?;
        let source = Path::get_full_path(source_dir_name)?;
        let dest = Path::get_full_path(dest_dir_name)?;
        let source_cmp = Path::trim_ending_directory_separator(&source);
        let dest_cmp = Path::trim_ending_directory_separator(&dest);
        if source_cmp == dest_cmp {
            return Err(Exception::io("Source and destination path must be different."));
        }
        let roots_differ = match (Path::get_path_root(&source), Path::get_path_root(&dest)) {
            (Some(a), Some(b)) if crate::path::IGNORE_CASE => !a.eq_ignore_ascii_case(&b),
            (a, b) => a != b,
        };
        if roots_differ {
            return Err(different_roots());
        }
        if fs::symlink_metadata(source_cmp).is_err() {
            return Err(error::directory_not_found(&source));
        }
        if fs::symlink_metadata(dest_cmp).is_ok() {
            // Changing only the case of the name on a case-insensitive
            // volume is allowed.
            if !file_system::is_respelling(source_cmp, dest_cmp) {
                return Err(Exception::io(format!(
                    "Cannot create '{dest}' because a file or directory with the same name already exists."
                )));
            }
        }
        fs::rename(source_cmp, dest_cmp).map_err(|e| {
            #[cfg(unix)]
            if e.raw_os_error() == Some(libc::EXDEV) {
                return different_roots();
            }
            error::map(e, &dest, Target::Directory)
        })
    }

    /// `Directory.GetCurrentDirectory()`
    pub fn get_current_directory() -> Result<String> {
        let cwd = std::env::current_dir().map_err(error::map_no_path)?;
        Ok(cwd.to_string_lossy().into_owned())
    }

    /// `Directory.SetCurrentDirectory(path)`
    pub fn set_current_directory(path: &str) -> Result<()> {
        let full = checked_full_path(path)?;
        std::env::set_current_dir(&full).map_err(|e| error::map(e, &full, Target::Directory))
    }

    /// `Directory.GetParent(path)`: the parent directory, or `None` for a root.
    pub fn get_parent(path: &str) -> Result<Option<DirectoryInfo>> {
        let full = checked_full_path(path)?;
        match Path::get_directory_name(Path::trim_ending_directory_separator(&full)) {
            Some(parent) => DirectoryInfo::new(&parent).map(Some),
            None => Ok(None),
        }
    }

    /// `Directory.GetDirectoryRoot(path)`: `/` or `C:\`, for example.
    pub fn get_directory_root(path: &str) -> Result<String> {
        let full = checked_full_path(path)?;
        Ok(Path::get_path_root(&full).unwrap_or_default())
    }

    /// `Directory.GetLogicalDrives()`: the drives (`C:\`) on Windows; the
    /// mount points on Unix.
    pub fn get_logical_drives() -> Result<Vec<String>> {
        logical_drives()
    }

    /// `Directory.GetCreationTimeUtc(path)` (1601-01-01 UTC when missing).
    pub fn get_creation_time_utc(path: &str) -> Result<DateTime> {
        time_of(path, |s| s.creation_time)
    }

    /// `Directory.GetLastAccessTimeUtc(path)`
    pub fn get_last_access_time_utc(path: &str) -> Result<DateTime> {
        time_of(path, |s| s.last_access_time)
    }

    /// `Directory.GetLastWriteTimeUtc(path)`
    pub fn get_last_write_time_utc(path: &str) -> Result<DateTime> {
        time_of(path, |s| s.last_write_time)
    }

    /// `Directory.SetCreationTimeUtc(path, value)`
    pub fn set_creation_time_utc(path: &str, value: DateTime) -> Result<()> {
        file_system::set_time(&checked_full_path(path)?, TimeKind::Creation, value, Target::Directory)
    }

    /// `Directory.SetLastAccessTimeUtc(path, value)`
    pub fn set_last_access_time_utc(path: &str, value: DateTime) -> Result<()> {
        file_system::set_time(&checked_full_path(path)?, TimeKind::LastAccess, value, Target::Directory)
    }

    /// `Directory.SetLastWriteTimeUtc(path, value)`
    pub fn set_last_write_time_utc(path: &str, value: DateTime) -> Result<()> {
        file_system::set_time(&checked_full_path(path)?, TimeKind::LastWrite, value, Target::Directory)
    }

    /// `Directory.GetCreationTime(path)`: the local time, with `Kind` `Local`.
    pub fn get_creation_time(path: &str) -> Result<DateTime> {
        Ok(Self::get_creation_time_utc(path)?.to_local_time())
    }

    /// `Directory.GetLastAccessTime(path)`: the local time, with `Kind` `Local`.
    pub fn get_last_access_time(path: &str) -> Result<DateTime> {
        Ok(Self::get_last_access_time_utc(path)?.to_local_time())
    }

    /// `Directory.GetLastWriteTime(path)`: the local time, with `Kind` `Local`.
    pub fn get_last_write_time(path: &str) -> Result<DateTime> {
        Ok(Self::get_last_write_time_utc(path)?.to_local_time())
    }

    /// `Directory.SetCreationTime(path, value)`: an `Unspecified` value is a local time.
    pub fn set_creation_time(path: &str, value: DateTime) -> Result<()> {
        Self::set_creation_time_utc(path, value.to_universal_time())
    }

    /// `Directory.SetLastAccessTime(path, value)`: an `Unspecified` value is a local time.
    pub fn set_last_access_time(path: &str, value: DateTime) -> Result<()> {
        Self::set_last_access_time_utc(path, value.to_universal_time())
    }

    /// `Directory.SetLastWriteTime(path, value)`: an `Unspecified` value is a local time.
    pub fn set_last_write_time(path: &str, value: DateTime) -> Result<()> {
        Self::set_last_write_time_utc(path, value.to_universal_time())
    }

    /// `Directory.CreateSymbolicLink(path, pathToTarget)`
    pub fn create_symbolic_link(path: &str, path_to_target: &str) -> Result<FileSystemInfo> {
        file_system::create_symbolic_link(path, path_to_target, true)?;
        Ok(FileSystemInfo::Directory(DirectoryInfo::new(path)?))
    }

    /// `Directory.ResolveLinkTarget(linkPath, returnFinalTarget)`
    pub fn resolve_link_target(link_path: &str, return_final_target: bool) -> Result<Option<FileSystemInfo>> {
        let full = checked_full_path(link_path)?;
        let target = file_system::resolve_link_target(&full, return_final_target, Target::Directory)?;
        target.map(|t| DirectoryInfo::new(&t).map(FileSystemInfo::Directory)).transpose()
    }
}

fn checked_full_path(path: &str) -> Result<String> {
    error::validate_path(path, "path")?;
    Path::get_full_path(path)
}

fn time_of(path: &str, pick: impl Fn(&file_system::Status) -> DateTime) -> Result<DateTime> {
    let full = checked_full_path(path)?;
    Ok(file_system::status(&full)?.as_ref().map_or_else(file_system::missing_time, pick))
}

fn invalid_directory_name(path: &str) -> Exception {
    Exception::io(format!("The directory name '{path}' is invalid."))
}

fn different_roots() -> Exception {
    Exception::io("Source and destination path must have identical roots. Move will not work across volumes.")
}

fn remove_link(path: &str) -> std::io::Result<()> {
    // A directory symlink is removed with remove_dir on Windows.
    fs::remove_file(path).or_else(|e| if cfg!(windows) { fs::remove_dir(path) } else { Err(e) })
}

pub(crate) fn create_all(full: &str, mode: Option<u32>) -> Result<()> {
    if let Ok(meta) = fs::metadata(full) {
        return if meta.is_dir() { Ok(()) } else { Err(error::already_exists(full)) };
    }
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    if let Some(mode) = mode {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(mode);
    }
    #[cfg(not(unix))]
    let _ = mode;
    builder.create(full).map_err(|e| {
        if fs::metadata(full).is_ok_and(|m| !m.is_dir()) || e.kind() == std::io::ErrorKind::AlreadyExists {
            // A file is in the way, at `full` or at one of its parents.
            error::already_exists(full)
        } else {
            error::map(e, full, Target::Directory)
        }
    })
}

#[cfg(windows)]
fn logical_drives() -> Result<Vec<String>> {
    // SAFETY: no preconditions.
    let mask = unsafe { windows_sys::Win32::Storage::FileSystem::GetLogicalDrives() };
    if mask == 0 {
        return Err(error::map_no_path(std::io::Error::last_os_error()));
    }
    Ok((0..26).filter(|i| mask & (1 << i) != 0).map(|i| format!("{}:\\", char::from(b'A' + i as u8))).collect())
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn logical_drives() -> Result<Vec<String>> {
    let mounts = fs::read_to_string("/proc/self/mounts").map_err(error::map_no_path)?;
    let mut drives: Vec<String> = Vec::new();
    for line in mounts.lines() {
        if let Some(mount_point) = line.split(' ').nth(1) {
            let decoded = unescape_mount(mount_point);
            if !drives.contains(&decoded) {
                drives.push(decoded);
            }
        }
    }
    Ok(drives)
}

/// `/proc/mounts` escapes space, tab, newline and backslash as octal.
#[cfg(any(target_os = "linux", target_os = "android", test))]
fn unescape_mount(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 4 <= bytes.len() && bytes[i + 1..i + 4].iter().all(|b| (b'0'..=b'7').contains(b)) {
            let value = (bytes[i + 1] - b'0') * 64 + (bytes[i + 2] - b'0') * 8 + (bytes[i + 3] - b'0');
            out.push(value);
            i += 4;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(target_vendor = "apple")]
fn logical_drives() -> Result<Vec<String>> {
    let mut buf: *mut libc::statfs = std::ptr::null_mut();
    // SAFETY: getmntinfo fills `buf` with a pointer to static storage.
    let count = unsafe { libc::getmntinfo(&mut buf, libc::MNT_NOWAIT) };
    if count <= 0 || buf.is_null() {
        return Err(error::map_no_path(std::io::Error::last_os_error()));
    }
    // SAFETY: `count` entries are valid at `buf`.
    let entries = unsafe { std::slice::from_raw_parts(buf, count as usize) };
    Ok(entries
        .iter()
        .map(|e| {
            // SAFETY: f_mntonname is NUL-terminated.
            unsafe { std::ffi::CStr::from_ptr(e.f_mntonname.as_ptr()) }.to_string_lossy().into_owned()
        })
        .collect())
}

#[cfg(not(any(windows, target_os = "linux", target_os = "android", target_vendor = "apple")))]
fn logical_drives() -> Result<Vec<String>> {
    Ok(vec!["/".to_owned()])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mount_escapes() {
        assert_eq!(unescape_mount(r"/mnt/my\040disk"), "/mnt/my disk");
        assert_eq!(unescape_mount(r"/plain"), "/plain");
        assert_eq!(unescape_mount(r"/end\04"), r"/end\04");
    }
}
