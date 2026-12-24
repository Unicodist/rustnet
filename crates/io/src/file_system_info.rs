//! `System.IO.FileSystemInfo`, `FileInfo` and `DirectoryInfo`.

use crate::Path;
use crate::directory::{self, Directory};
use crate::enumeration::{EntryEnumerator, EnumerationOptions, Enumerator, Kind, SearchOption};
use crate::error::{self, Target};
use crate::file::File;
use crate::file_stream::{FileAccess, FileMode, FileShare, FileStream, FileStreamOptions, UnixFileMode};
use crate::file_system::{self, FileAttributes, Status, TimeKind};
use crate::text_reader::StreamReader;
use crate::text_writer::StreamWriter;
use rustnet_system::{DateTime, Exception, Result};
use std::fmt;
use std::sync::OnceLock;

/// The state shared by `FileInfo` and `DirectoryInfo`: the paths and the
/// cached status, loaded on first use like .NET's.
#[derive(Clone)]
struct Info {
    original: String,
    full: String,
    name: String,
    cache: OnceLock<std::result::Result<Option<Status>, Exception>>,
}

impl Info {
    fn new(original: &str, full: String, name: String) -> Info {
        Info { original: original.to_owned(), full, name, cache: OnceLock::new() }
    }

    fn status(&self) -> Result<Option<&Status>> {
        match self.cache.get_or_init(|| file_system::status(&self.full)) {
            Ok(status) => Ok(status.as_ref()),
            Err(e) => Err(e.clone()),
        }
    }

    fn invalidate(&mut self) {
        self.cache = OnceLock::new();
    }

    fn time(&self, pick: impl Fn(&Status) -> DateTime) -> Result<DateTime> {
        Ok(self.status()?.map_or_else(file_system::missing_time, pick))
    }
}

/// Members common to `FileInfo` and `DirectoryInfo` (the `FileSystemInfo`
/// base class in .NET).
macro_rules! common_members {
    ($target:expr) => {
        /// `FullName`: the full path.
        pub fn full_name(&self) -> &str {
            &self.info.full
        }

        /// `Name`
        pub fn name(&self) -> &str {
            &self.info.name
        }

        /// The path this object was created with (`OriginalPath`).
        pub fn original_path(&self) -> &str {
            &self.info.original
        }

        /// `Extension`: the extension including its period, or an empty string.
        pub fn extension(&self) -> &str {
            Path::get_extension(&self.info.full)
        }

        /// `Attributes`. Throws `FileNotFoundException` or
        /// `DirectoryNotFoundException` when nothing exists at the path
        /// (where .NET returns `-1`).
        pub fn attributes(&self) -> Result<FileAttributes> {
            match self.info.status()? {
                Some(status) => Ok(status.attributes),
                None => Err(error::map(std::io::Error::from(std::io::ErrorKind::NotFound), &self.info.full, $target)),
            }
        }

        /// `Attributes = value`
        pub fn set_attributes(&mut self, attributes: FileAttributes) -> Result<()> {
            self.info.invalidate();
            file_system::set_attributes(&self.info.full, attributes)
        }

        /// `CreationTimeUtc` (1601-01-01 UTC when nothing exists at the path).
        pub fn creation_time_utc(&self) -> Result<DateTime> {
            self.info.time(|s| s.creation_time)
        }

        /// `LastAccessTimeUtc`
        pub fn last_access_time_utc(&self) -> Result<DateTime> {
            self.info.time(|s| s.last_access_time)
        }

        /// `LastWriteTimeUtc`
        pub fn last_write_time_utc(&self) -> Result<DateTime> {
            self.info.time(|s| s.last_write_time)
        }

        /// `CreationTimeUtc = value`
        pub fn set_creation_time_utc(&mut self, value: DateTime) -> Result<()> {
            self.info.invalidate();
            file_system::set_time(&self.info.full, TimeKind::Creation, value, $target)
        }

        /// `LastAccessTimeUtc = value`
        pub fn set_last_access_time_utc(&mut self, value: DateTime) -> Result<()> {
            self.info.invalidate();
            file_system::set_time(&self.info.full, TimeKind::LastAccess, value, $target)
        }

        /// `LastWriteTimeUtc = value`
        pub fn set_last_write_time_utc(&mut self, value: DateTime) -> Result<()> {
            self.info.invalidate();
            file_system::set_time(&self.info.full, TimeKind::LastWrite, value, $target)
        }

        /// `CreationTime`: the local time, with `Kind` `Local`.
        pub fn creation_time(&self) -> Result<DateTime> {
            Ok(self.creation_time_utc()?.to_local_time())
        }

        /// `LastAccessTime`: the local time, with `Kind` `Local`.
        pub fn last_access_time(&self) -> Result<DateTime> {
            Ok(self.last_access_time_utc()?.to_local_time())
        }

        /// `LastWriteTime`: the local time, with `Kind` `Local`.
        pub fn last_write_time(&self) -> Result<DateTime> {
            Ok(self.last_write_time_utc()?.to_local_time())
        }

        /// `CreationTime = value`: an `Unspecified` value is a local time.
        pub fn set_creation_time(&mut self, value: DateTime) -> Result<()> {
            self.set_creation_time_utc(value.to_universal_time())
        }

        /// `LastAccessTime = value`: an `Unspecified` value is a local time.
        pub fn set_last_access_time(&mut self, value: DateTime) -> Result<()> {
            self.set_last_access_time_utc(value.to_universal_time())
        }

        /// `LastWriteTime = value`: an `Unspecified` value is a local time.
        pub fn set_last_write_time(&mut self, value: DateTime) -> Result<()> {
            self.set_last_write_time_utc(value.to_universal_time())
        }

        /// `UnixFileMode`. Throws `PlatformNotSupportedException` on Windows.
        pub fn unix_file_mode(&self) -> Result<UnixFileMode> {
            match self.info.status()? {
                Some(status) if cfg!(unix) => Ok(UnixFileMode::from_bits(status.unix_mode)),
                _ => file_system::get_unix_file_mode(&self.info.full, $target),
            }
        }

        /// `UnixFileMode = value`
        pub fn set_unix_file_mode(&mut self, mode: UnixFileMode) -> Result<()> {
            self.info.invalidate();
            file_system::set_unix_file_mode(&self.info.full, mode, $target)
        }

        /// `Refresh()`: forgets the cached state, so the next property read
        /// queries the file system again.
        pub fn refresh(&mut self) {
            self.info.invalidate();
        }

        /// `LinkTarget`: the target of a symbolic link as stored, or `None`.
        pub fn link_target(&self) -> Option<String> {
            file_system::link_target(&self.info.full)
        }
    };
}

/// `System.IO.FileInfo`: a file, with cached metadata and instance methods.
///
/// ```
/// use rustnet_io::{FileInfo, Path, File};
///
/// let path = Path::combine(&Path::get_temp_path(), &Path::get_random_file_name());
/// File::write_all_text(&path, "12345")?;
/// let info = FileInfo::new(&path)?;
/// assert!(info.exists());
/// assert_eq!(info.length()?, 5);
/// assert_eq!(info.name(), Path::get_file_name(&path));
/// File::delete(&path)?;
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
#[derive(Clone)]
pub struct FileInfo {
    info: Info,
}

impl FileInfo {
    /// `new FileInfo(fileName)`. Throws `ArgumentException` for an empty
    /// path or one with a null character.
    pub fn new(file_name: &str) -> Result<FileInfo> {
        error::validate_path(file_name, "fileName")?;
        let full = Path::get_full_path(file_name)?;
        let name = Path::get_file_name(file_name).to_owned();
        Ok(FileInfo { info: Info::new(file_name, full, name) })
    }

    common_members!(Target::File);

    /// `Exists`: whether a file (not a directory) exists at the path.
    pub fn exists(&self) -> bool {
        matches!(self.info.status(), Ok(Some(s)) if !s.is_directory)
    }

    /// `Length` in bytes. Throws `FileNotFoundException` when the file does
    /// not exist.
    pub fn length(&self) -> Result<u64> {
        match self.info.status()? {
            Some(s) if !s.is_directory => Ok(s.length),
            _ => Err(error::file_not_found(&self.info.full)),
        }
    }

    /// `DirectoryName`: the full path of the containing directory.
    pub fn directory_name(&self) -> Option<String> {
        Path::get_directory_name(&self.info.full)
    }

    /// `Directory`
    pub fn directory(&self) -> Option<DirectoryInfo> {
        self.directory_name().and_then(|d| DirectoryInfo::new(&d).ok())
    }

    /// `IsReadOnly`
    pub fn is_read_only(&self) -> Result<bool> {
        Ok(self.attributes()?.has_flag(FileAttributes::READ_ONLY))
    }

    /// `IsReadOnly = value`
    pub fn set_is_read_only(&mut self, value: bool) -> Result<()> {
        let mut attributes = self.attributes()?;
        attributes.set(FileAttributes::READ_ONLY, value);
        self.set_attributes(attributes)
    }

    /// `ResolveLinkTarget(returnFinalTarget)`
    pub fn resolve_link_target(&self, return_final_target: bool) -> Result<Option<FileSystemInfo>> {
        File::resolve_link_target(&self.info.full, return_final_target)
    }

    /// `CreateAsSymbolicLink(pathToTarget)`
    pub fn create_as_symbolic_link(&mut self, path_to_target: &str) -> Result<()> {
        self.info.invalidate();
        File::create_symbolic_link(&self.info.full, path_to_target).map(drop)
    }

    /// `Delete()`
    pub fn delete(&mut self) -> Result<()> {
        self.info.invalidate();
        File::delete(&self.info.full)
    }

    /// `Open(mode)`
    pub fn open(&self, mode: FileMode) -> Result<FileStream> {
        File::open(&self.info.full, mode)
    }

    /// `Open(mode, access)`
    pub fn open_with_access(&self, mode: FileMode, access: FileAccess) -> Result<FileStream> {
        File::open_with_access(&self.info.full, mode, access)
    }

    /// `Open(mode, access, share)`
    pub fn open_with_share(&self, mode: FileMode, access: FileAccess, share: FileShare) -> Result<FileStream> {
        File::open_with_share(&self.info.full, mode, access, share)
    }

    /// `Open(FileStreamOptions)`
    pub fn open_with_options(&self, options: &FileStreamOptions) -> Result<FileStream> {
        File::open_with_options(&self.info.full, options)
    }

    /// `OpenRead()`
    pub fn open_read(&self) -> Result<FileStream> {
        File::open_read(&self.info.full)
    }

    /// `OpenWrite()`
    pub fn open_write(&self) -> Result<FileStream> {
        File::open_write(&self.info.full)
    }

    /// `OpenText()`
    pub fn open_text(&self) -> Result<StreamReader<FileStream>> {
        File::open_text(&self.info.full)
    }

    /// `Create()`
    pub fn create(&mut self) -> Result<FileStream> {
        self.info.invalidate();
        File::create(&self.info.full)
    }

    /// `CreateText()`
    pub fn create_text(&mut self) -> Result<StreamWriter<FileStream>> {
        self.info.invalidate();
        File::create_text(&self.info.full)
    }

    /// `AppendText()`
    pub fn append_text(&mut self) -> Result<StreamWriter<FileStream>> {
        self.info.invalidate();
        File::append_text(&self.info.full)
    }

    /// `CopyTo(destFileName)`: fails if the destination exists.
    pub fn copy_to(&self, dest_file_name: &str) -> Result<FileInfo> {
        self.copy_to_with_overwrite(dest_file_name, false)
    }

    /// `CopyTo(destFileName, overwrite)`
    pub fn copy_to_with_overwrite(&self, dest_file_name: &str, overwrite: bool) -> Result<FileInfo> {
        File::copy_with_overwrite(&self.info.full, dest_file_name, overwrite)?;
        FileInfo::new(dest_file_name)
    }

    /// `MoveTo(destFileName)`: this object then refers to the new path.
    pub fn move_to(&mut self, dest_file_name: &str) -> Result<()> {
        self.move_to_with_overwrite(dest_file_name, false)
    }

    /// `MoveTo(destFileName, overwrite)`
    pub fn move_to_with_overwrite(&mut self, dest_file_name: &str, overwrite: bool) -> Result<()> {
        File::move_with_overwrite(&self.info.full, dest_file_name, overwrite)?;
        *self = FileInfo::new(dest_file_name)?;
        Ok(())
    }

    /// `Replace(destinationFileName, destinationBackupFileName)`: replaces
    /// the destination with this file and returns the destination.
    pub fn replace(&mut self, destination_file_name: &str, backup_file_name: Option<&str>) -> Result<FileInfo> {
        File::replace(&self.info.full, destination_file_name, backup_file_name)?;
        self.info.invalidate();
        FileInfo::new(destination_file_name)
    }
}

/// `System.IO.DirectoryInfo`: a directory, with cached metadata and
/// instance methods.
#[derive(Clone)]
pub struct DirectoryInfo {
    info: Info,
}

macro_rules! info_enumeration {
    ($item:ty, $kind:expr, $what:literal, $iter:ident,
     $get:ident, $get_pattern:ident, $get_search:ident, $get_options:ident,
     $enumerate:ident, $enum_pattern:ident, $enum_search:ident, $enum_options:ident) => {
        #[doc = concat!("`Get", $what, "()`")]
        pub fn $get(&self) -> Result<Vec<$item>> {
            self.$enumerate()?.collect()
        }

        #[doc = concat!("`Get", $what, "(searchPattern)`")]
        pub fn $get_pattern(&self, search_pattern: &str) -> Result<Vec<$item>> {
            self.$enum_pattern(search_pattern)?.collect()
        }

        #[doc = concat!("`Get", $what, "(searchPattern, searchOption)`")]
        pub fn $get_search(&self, search_pattern: &str, search_option: SearchOption) -> Result<Vec<$item>> {
            self.$enum_search(search_pattern, search_option)?.collect()
        }

        #[doc = concat!("`Get", $what, "(searchPattern, enumerationOptions)`")]
        pub fn $get_options(&self, search_pattern: &str, options: &EnumerationOptions) -> Result<Vec<$item>> {
            self.$enum_options(search_pattern, options)?.collect()
        }

        #[doc = concat!("`Enumerate", $what, "()`")]
        pub fn $enumerate(&self) -> Result<$iter> {
            self.$enum_search("*", SearchOption::TopDirectoryOnly)
        }

        #[doc = concat!("`Enumerate", $what, "(searchPattern)`")]
        pub fn $enum_pattern(&self, search_pattern: &str) -> Result<$iter> {
            self.$enum_search(search_pattern, SearchOption::TopDirectoryOnly)
        }

        #[doc = concat!("`Enumerate", $what, "(searchPattern, searchOption)`")]
        pub fn $enum_search(&self, search_pattern: &str, search_option: SearchOption) -> Result<$iter> {
            self.$enum_options(search_pattern, &EnumerationOptions::compatible(search_option))
        }

        #[doc = concat!("`Enumerate", $what, "(searchPattern, enumerationOptions)`")]
        pub fn $enum_options(&self, search_pattern: &str, options: &EnumerationOptions) -> Result<$iter> {
            Ok($iter(EntryEnumerator(Enumerator::new(&self.info.full, search_pattern, options, $kind)?)))
        }
    };
}

impl DirectoryInfo {
    /// `new DirectoryInfo(path)`
    pub fn new(path: &str) -> Result<DirectoryInfo> {
        error::validate_path(path, "path")?;
        let full = Path::get_full_path(path)?;
        let trimmed = Path::trim_ending_directory_separator(&full);
        let name = match Path::get_directory_name(trimmed) {
            Some(_) => Path::get_file_name(trimmed).to_owned(),
            None => full.clone(), // a root names itself
        };
        Ok(DirectoryInfo { info: Info::new(path, full, name) })
    }

    common_members!(Target::Directory);

    /// `Exists`: whether a directory exists at the path.
    pub fn exists(&self) -> bool {
        matches!(self.info.status(), Ok(Some(s)) if s.is_directory)
    }

    /// `Parent`, or `None` for a root.
    pub fn parent(&self) -> Option<DirectoryInfo> {
        Path::get_directory_name(Path::trim_ending_directory_separator(&self.info.full))
            .and_then(|p| DirectoryInfo::new(&p).ok())
    }

    /// `Root`
    pub fn root(&self) -> DirectoryInfo {
        let root = Path::get_path_root(&self.info.full).unwrap_or_default();
        DirectoryInfo::new(&root).unwrap_or_else(|_| self.clone())
    }

    /// `Create()`: creates the directory and missing parents.
    pub fn create(&mut self) -> Result<()> {
        self.info.invalidate();
        directory::create_all(&self.info.full, None)
    }

    /// `CreateSubdirectory(path)`: `path` must be relative and stay inside
    /// this directory.
    pub fn create_subdirectory(&self, path: &str) -> Result<DirectoryInfo> {
        error::validate_path(path, "path")?;
        let combined = Path::get_full_path(&Path::combine(&self.info.full, path))?;
        let base = Path::trim_ending_directory_separator(&self.info.full);
        // A root ("/", "C:\\") keeps its separator, so the child starts right after it.
        let base_has_sep = Path::ends_in_directory_separator(base);
        let inside = combined.len() > base.len()
            && (base_has_sep || crate::path::is_sep::<{ cfg!(windows) }>(combined.as_bytes()[base.len()]))
            && if crate::path::IGNORE_CASE {
                combined[..base.len()].to_lowercase() == base.to_lowercase()
            } else {
                &combined[..base.len()] == base
            };
        if !inside {
            return Err(Exception::argument(
                "path",
                format!("The directory specified, '{path}', is not a subdirectory of '{}'.", self.info.full),
            ));
        }
        Directory::create_directory(&combined)
    }

    /// `Delete()`: deletes the directory if it is empty.
    pub fn delete(&mut self) -> Result<()> {
        self.info.invalidate();
        Directory::delete(&self.info.full)
    }

    /// `Delete(recursive: true)`
    pub fn delete_recursive(&mut self) -> Result<()> {
        self.info.invalidate();
        Directory::delete_recursive(&self.info.full)
    }

    /// `MoveTo(destDirName)`: this object then refers to the new path.
    pub fn move_to(&mut self, dest_dir_name: &str) -> Result<()> {
        Directory::move_(&self.info.full, dest_dir_name)?;
        *self = DirectoryInfo::new(dest_dir_name)?;
        Ok(())
    }

    /// `ResolveLinkTarget(returnFinalTarget)`
    pub fn resolve_link_target(&self, return_final_target: bool) -> Result<Option<FileSystemInfo>> {
        Directory::resolve_link_target(&self.info.full, return_final_target)
    }

    /// `CreateAsSymbolicLink(pathToTarget)`
    pub fn create_as_symbolic_link(&mut self, path_to_target: &str) -> Result<()> {
        self.info.invalidate();
        Directory::create_symbolic_link(&self.info.full, path_to_target).map(drop)
    }

    info_enumeration!(
        FileInfo,
        Kind::Files,
        "Files",
        FileInfoEnumerator,
        get_files,
        get_files_with_pattern,
        get_files_with_search_option,
        get_files_with_options,
        enumerate_files,
        enumerate_files_with_pattern,
        enumerate_files_with_search_option,
        enumerate_files_with_options
    );

    info_enumeration!(
        DirectoryInfo,
        Kind::Directories,
        "Directories",
        DirectoryInfoEnumerator,
        get_directories,
        get_directories_with_pattern,
        get_directories_with_search_option,
        get_directories_with_options,
        enumerate_directories,
        enumerate_directories_with_pattern,
        enumerate_directories_with_search_option,
        enumerate_directories_with_options
    );

    info_enumeration!(
        FileSystemInfo,
        Kind::Both,
        "FileSystemInfos",
        FileSystemInfoEnumerator,
        get_file_system_infos,
        get_file_system_infos_with_pattern,
        get_file_system_infos_with_search_option,
        get_file_system_infos_with_options,
        enumerate_file_system_infos,
        enumerate_file_system_infos_with_pattern,
        enumerate_file_system_infos_with_search_option,
        enumerate_file_system_infos_with_options
    );
}

macro_rules! info_iterator {
    ($(#[$doc:meta])* $name:ident => $item:ty, |$entry:ident| $make:expr) => {
        $(#[$doc])*
        pub struct $name(EntryEnumerator);

        impl Iterator for $name {
            type Item = Result<$item>;

            fn next(&mut self) -> Option<Result<$item>> {
                self.0.next().map(|r| r.and_then(|$entry| $make))
            }
        }

        impl std::iter::FusedIterator for $name {}

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(stringify!($name))
            }
        }
    };
}

info_iterator!(
    /// The lazy sequence returned by `DirectoryInfo.EnumerateFiles`.
    FileInfoEnumerator => FileInfo, |entry| FileInfo::new(&entry.path)
);
info_iterator!(
    /// The lazy sequence returned by `DirectoryInfo.EnumerateDirectories`.
    DirectoryInfoEnumerator => DirectoryInfo, |entry| DirectoryInfo::new(&entry.path)
);
info_iterator!(
    /// The lazy sequence returned by `DirectoryInfo.EnumerateFileSystemInfos`.
    FileSystemInfoEnumerator => FileSystemInfo, |entry| if entry.is_directory {
        DirectoryInfo::new(&entry.path).map(FileSystemInfo::Directory)
    } else {
        FileInfo::new(&entry.path).map(FileSystemInfo::File)
    }
);

/// `System.IO.FileSystemInfo`: either a [`FileInfo`] or a
/// [`DirectoryInfo`]. Match on it where C# would write `fsi is FileInfo fi`.
#[derive(Clone)]
pub enum FileSystemInfo {
    /// A file.
    File(FileInfo),
    /// A directory.
    Directory(DirectoryInfo),
}

macro_rules! delegate {
    ($($(#[$doc:meta])* fn $name:ident(&self $(, $arg:ident: $ty:ty)*) -> $ret:ty;)*) => {
        $(
            $(#[$doc])*
            pub fn $name(&self $(, $arg: $ty)*) -> $ret {
                match self {
                    FileSystemInfo::File(f) => f.$name($($arg),*),
                    FileSystemInfo::Directory(d) => d.$name($($arg),*),
                }
            }
        )*
    };
}

macro_rules! delegate_mut {
    ($($(#[$doc:meta])* fn $name:ident(&mut self $(, $arg:ident: $ty:ty)*) -> $ret:ty;)*) => {
        $(
            $(#[$doc])*
            pub fn $name(&mut self $(, $arg: $ty)*) -> $ret {
                match self {
                    FileSystemInfo::File(f) => f.$name($($arg),*),
                    FileSystemInfo::Directory(d) => d.$name($($arg),*),
                }
            }
        )*
    };
}

impl FileSystemInfo {
    delegate! {
        /// `FullName`
        fn full_name(&self) -> &str;
        /// `Name`
        fn name(&self) -> &str;
        /// `Extension`
        fn extension(&self) -> &str;
        /// `Exists`
        fn exists(&self) -> bool;
        /// `Attributes`
        fn attributes(&self) -> Result<FileAttributes>;
        /// `CreationTimeUtc`
        fn creation_time_utc(&self) -> Result<DateTime>;
        /// `LastAccessTimeUtc`
        fn last_access_time_utc(&self) -> Result<DateTime>;
        /// `LastWriteTimeUtc`
        fn last_write_time_utc(&self) -> Result<DateTime>;
        /// `CreationTime`
        fn creation_time(&self) -> Result<DateTime>;
        /// `LastAccessTime`
        fn last_access_time(&self) -> Result<DateTime>;
        /// `LastWriteTime`
        fn last_write_time(&self) -> Result<DateTime>;
        /// `UnixFileMode`
        fn unix_file_mode(&self) -> Result<UnixFileMode>;
        /// `LinkTarget`
        fn link_target(&self) -> Option<String>;
        /// `ResolveLinkTarget(returnFinalTarget)`
        fn resolve_link_target(&self, return_final_target: bool) -> Result<Option<FileSystemInfo>>;
    }

    delegate_mut! {
        /// `Attributes = value`
        fn set_attributes(&mut self, attributes: FileAttributes) -> Result<()>;
        /// `CreationTimeUtc = value`
        fn set_creation_time_utc(&mut self, value: DateTime) -> Result<()>;
        /// `LastAccessTimeUtc = value`
        fn set_last_access_time_utc(&mut self, value: DateTime) -> Result<()>;
        /// `LastWriteTimeUtc = value`
        fn set_last_write_time_utc(&mut self, value: DateTime) -> Result<()>;
        /// `CreationTime = value`
        fn set_creation_time(&mut self, value: DateTime) -> Result<()>;
        /// `LastAccessTime = value`
        fn set_last_access_time(&mut self, value: DateTime) -> Result<()>;
        /// `LastWriteTime = value`
        fn set_last_write_time(&mut self, value: DateTime) -> Result<()>;
        /// `UnixFileMode = value`
        fn set_unix_file_mode(&mut self, mode: UnixFileMode) -> Result<()>;
        /// `Refresh()`
        fn refresh(&mut self) -> ();
        /// `Delete()` (a directory must be empty).
        fn delete(&mut self) -> Result<()>;
        /// `CreateAsSymbolicLink(pathToTarget)`
        fn create_as_symbolic_link(&mut self, path_to_target: &str) -> Result<()>;
    }

    /// The file, if this is one.
    pub fn as_file(&self) -> Option<&FileInfo> {
        match self {
            FileSystemInfo::File(f) => Some(f),
            FileSystemInfo::Directory(_) => None,
        }
    }

    /// The directory, if this is one.
    pub fn as_directory(&self) -> Option<&DirectoryInfo> {
        match self {
            FileSystemInfo::Directory(d) => Some(d),
            FileSystemInfo::File(_) => None,
        }
    }
}

impl From<FileInfo> for FileSystemInfo {
    fn from(f: FileInfo) -> Self {
        FileSystemInfo::File(f)
    }
}

impl From<DirectoryInfo> for FileSystemInfo {
    fn from(d: DirectoryInfo) -> Self {
        FileSystemInfo::Directory(d)
    }
}

macro_rules! display_and_debug {
    ($($ty:ty),*) => {
        $(
            impl fmt::Display for $ty {
                /// `ToString()`: the path the object was created with.
                fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                    f.write_str(&self.info.original)
                }
            }

            impl fmt::Debug for $ty {
                fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                    f.debug_tuple(stringify!($ty)).field(&self.info.full).finish()
                }
            }

            impl PartialEq for $ty {
                /// Two objects are equal when they refer to the same full path.
                fn eq(&self, other: &Self) -> bool {
                    self.info.full == other.info.full
                }
            }

            impl Eq for $ty {}

            impl AsRef<std::path::Path> for $ty {
                fn as_ref(&self) -> &std::path::Path {
                    std::path::Path::new(&self.info.full)
                }
            }
        )*
    };
}

display_and_debug!(FileInfo, DirectoryInfo);

impl fmt::Display for FileSystemInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FileSystemInfo::File(x) => fmt::Display::fmt(x, f),
            FileSystemInfo::Directory(x) => fmt::Display::fmt(x, f),
        }
    }
}

impl fmt::Debug for FileSystemInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FileSystemInfo::File(x) => fmt::Debug::fmt(x, f),
            FileSystemInfo::Directory(x) => fmt::Debug::fmt(x, f),
        }
    }
}

impl PartialEq for FileSystemInfo {
    fn eq(&self, other: &Self) -> bool {
        self.full_name() == other.full_name()
    }
}

impl Eq for FileSystemInfo {}
