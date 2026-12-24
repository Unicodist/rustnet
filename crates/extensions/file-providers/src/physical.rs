//! `Microsoft.Extensions.FileProviders.Physical`.

use crate::{IDirectoryContents, IFileInfo, IFileProvider, NotFoundDirectoryContents, NotFoundFileInfo};
use rustnet_io::{FileAccess, FileStream, Stream};
use rustnet_system::{DateTimeOffset, Exception, Result, TimeSpan};
use std::fs::{self, File, Metadata};
use std::path::{Path, PathBuf, is_separator};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

/// `ExclusionFilters`: files a [`PhysicalFileProvider`] pretends not to
/// have. As in .NET they apply to the file or directory that is asked for,
/// not to the directories above it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExclusionFilters {
    /// `DotPrefixed`: names that start with a period.
    pub dot_prefixed: bool,
    /// `Hidden`: files with the hidden attribute (Windows).
    pub hidden: bool,
    /// `System`: files with the system attribute (Windows).
    pub system: bool,
}

impl ExclusionFilters {
    /// `ExclusionFilters.Sensitive`, the default: all of them.
    pub const SENSITIVE: Self = Self { dot_prefixed: true, hidden: true, system: true };
    /// `ExclusionFilters.None`
    pub const NONE: Self = Self { dot_prefixed: false, hidden: false, system: false };

    fn excludes(self, name: &str, metadata: &Metadata) -> bool {
        (self.dot_prefixed && name.starts_with('.')) || self.excludes_attributes(metadata)
    }

    #[cfg(windows)]
    fn excludes_attributes(self, metadata: &Metadata) -> bool {
        use std::os::windows::fs::MetadataExt;
        const HIDDEN: u32 = 2;
        const SYSTEM: u32 = 4;
        let attributes = metadata.file_attributes();
        (self.hidden && attributes & HIDDEN != 0) || (self.system && attributes & SYSTEM != 0)
    }

    #[cfg(not(windows))]
    fn excludes_attributes(self, _metadata: &Metadata) -> bool {
        false
    }
}

impl Default for ExclusionFilters {
    fn default() -> Self {
        Self::SENSITIVE
    }
}

/// `PhysicalFileProvider`: the files under a directory on disk. A path can't
/// name anything outside it, though a symbolic link in it can point there.
#[derive(Debug, Clone)]
pub struct PhysicalFileProvider {
    root: PathBuf,
    filters: ExclusionFilters,
}

impl PhysicalFileProvider {
    /// `new PhysicalFileProvider(root)`: `root` is an absolute path to a
    /// directory that exists. Leaves out files whose name starts with a
    /// period, and hidden and system files.
    pub fn new(root: impl Into<PathBuf>) -> Result<Self> {
        Self::with_filters(root, ExclusionFilters::SENSITIVE)
    }

    /// `new PhysicalFileProvider(root, filters)`
    pub fn with_filters(root: impl Into<PathBuf>, filters: ExclusionFilters) -> Result<Self> {
        let root = root.into();
        if !root.is_absolute() {
            return Err(Exception::argument("root", "The path must be absolute."));
        }
        if !root.is_dir() {
            return Err(Exception::directory_not_found(root.display().to_string()));
        }
        Ok(Self { root, filters })
    }

    /// `Root`
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The path on disk, or `None` if `subpath` isn't one or leaves the root.
    fn full_path(&self, subpath: &str) -> Option<PathBuf> {
        let mut names: Vec<&str> = Vec::new();
        for name in subpath.split(is_separator) {
            match name {
                "" | "." => {}
                ".." => {
                    names.pop()?;
                }
                _ if is_valid_name(name) => names.push(name),
                _ => return None,
            }
        }
        let mut path = self.root.clone();
        path.extend(names);
        Some(path)
    }
}

/// Whether `name` can only mean an entry of the directory it is looked up in.
fn is_valid_name(name: &str) -> bool {
    if cfg!(windows) { is_valid_windows_name(name) } else { !name.contains('\0') }
}

/// Windows gives some names another meaning: drives and streams (`a:b`),
/// devices (`NUL.txt`), wildcards, and trailing periods and spaces, which it
/// ignores.
fn is_valid_windows_name(name: &str) -> bool {
    let device = name.split('.').next().unwrap_or_default().trim_end();
    let is_device = ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].iter().any(|d| device.eq_ignore_ascii_case(d))
        || device.get(..3).is_some_and(|port| {
            (port.eq_ignore_ascii_case("COM") || port.eq_ignore_ascii_case("LPT"))
                && matches!(&device[3..], "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")
        });
    !is_device && !name.ends_with(['.', ' ']) && !name.contains(|c: char| c < ' ' || "\"<>|:*?\\/".contains(c))
}

impl IFileProvider for PhysicalFileProvider {
    fn get_file_info(&self, subpath: &str) -> Arc<dyn IFileInfo> {
        // A trailing separator names a directory.
        if !subpath.ends_with(is_separator) {
            if let Some(file) = self.full_path(subpath).and_then(PhysicalFileInfo::find) {
                if !file.directory && !self.filters.excludes(&file.name, &file.metadata) {
                    return Arc::new(file);
                }
            }
        }
        Arc::new(NotFoundFileInfo::new(subpath))
    }

    fn get_directory_contents(&self, subpath: &str) -> Arc<dyn IDirectoryContents> {
        match self.full_path(subpath).filter(|path| path.is_dir()) {
            Some(path) => Arc::new(PhysicalDirectoryContents { path, filters: self.filters }),
            None => Arc::new(NotFoundDirectoryContents),
        }
    }
}

/// `PhysicalFileInfo`: a file on disk, as it was when it was looked up.
#[derive(Debug, Clone)]
pub struct PhysicalFileInfo {
    path: PathBuf,
    name: String,
    metadata: Metadata,
    directory: bool,
}

impl PhysicalFileInfo {
    /// The regular file or directory at `path`, following links.
    fn find(path: PathBuf) -> Option<Self> {
        let metadata = fs::metadata(&path).ok()?;
        let directory = metadata.is_dir();
        if !directory && !metadata.is_file() {
            return None;
        }
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        Some(Self { path, name, metadata, directory })
    }
}

impl IFileInfo for PhysicalFileInfo {
    fn exists(&self) -> bool {
        true
    }

    fn length(&self) -> u64 {
        if self.directory { 0 } else { self.metadata.len() }
    }

    fn physical_path(&self) -> Option<&Path> {
        Some(&self.path)
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn last_modified(&self) -> DateTimeOffset {
        self.metadata.modified().map_or(DateTimeOffset::UNIX_EPOCH, to_date_time_offset)
    }

    fn is_directory(&self) -> bool {
        self.directory
    }

    fn create_read_stream(&self) -> Result<Box<dyn Stream + Send>> {
        if self.directory {
            return Err(Exception::invalid_operation("Cannot create a stream for a directory."));
        }
        let file = File::open(&self.path).map_err(Exception::from)?;
        Ok(Box::new(FileStream::from_file(file, FileAccess::Read)))
    }
}

fn to_date_time_offset(time: SystemTime) -> DateTimeOffset {
    let ticks = |duration: std::time::Duration| i64::try_from(duration.as_nanos() / 100).unwrap_or(i64::MAX);
    let since_epoch = match time.duration_since(UNIX_EPOCH) {
        Ok(after) => ticks(after),
        Err(before) => -ticks(before.duration()),
    };
    let ticks = DateTimeOffset::UNIX_EPOCH
        .ticks()
        .saturating_add(since_epoch)
        .clamp(DateTimeOffset::MIN_VALUE.ticks(), DateTimeOffset::MAX_VALUE.ticks());
    DateTimeOffset::from_ticks(ticks, TimeSpan::ZERO).unwrap_or(DateTimeOffset::UNIX_EPOCH)
}

/// `PhysicalDirectoryContents`: a directory on disk, read when its
/// [`files`](IDirectoryContents::files) are asked for.
#[derive(Debug, Clone)]
pub struct PhysicalDirectoryContents {
    path: PathBuf,
    filters: ExclusionFilters,
}

impl IDirectoryContents for PhysicalDirectoryContents {
    fn exists(&self) -> bool {
        true
    }

    fn files(&self) -> Vec<Arc<dyn IFileInfo>> {
        let Ok(entries) = fs::read_dir(&self.path) else { return Vec::new() };
        entries
            .flatten()
            .filter_map(|entry| PhysicalFileInfo::find(entry.path()))
            .filter(|file| !self.filters.excludes(&file.name, &file.metadata))
            .map(|file| Arc::new(file) as Arc<dyn IFileInfo>)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_names_with_another_meaning_are_refused() {
        for name in
            ["a:b", "C:", "nul", "NUL.txt", "con .x", "Com1", "LPT9.log", "COM²", "a.", "a ", "...", "a*", "a\tb"]
        {
            assert!(!is_valid_windows_name(name), "{name:?}");
        }
        for name in ["a.b", "com", "com10", "console", "lpt", "é.txt", ".hidden", "a b"] {
            assert!(is_valid_windows_name(name), "{name:?}");
        }
    }
}
