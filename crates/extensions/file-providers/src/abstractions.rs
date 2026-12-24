//! `Microsoft.Extensions.FileProviders.Abstractions`.

use rustnet_io::Stream;
use rustnet_system::{DateTimeOffset, Exception, Result};
use std::path::Path;
use std::sync::Arc;

/// `IFileProvider`: finds files and directories by path.
///
/// Paths are relative to the provider's root and separated by `/`; a
/// leading `/` is allowed. Implement it to serve files from elsewhere, such
/// as the executable:
///
/// ```
/// use rustnet_extensions_file_providers::*;
/// use rustnet_io::{MemoryStream, Stream};
/// use rustnet_system::DateTimeOffset;
/// use std::path::Path;
/// use std::sync::Arc;
///
/// struct Embedded(&'static str, &'static [u8]);
///
/// impl IFileInfo for Embedded {
///     fn exists(&self) -> bool { true }
///     fn length(&self) -> u64 { self.1.len() as u64 }
///     fn name(&self) -> &str { self.0 }
///     fn last_modified(&self) -> DateTimeOffset { DateTimeOffset::UNIX_EPOCH }
///     fn create_read_stream(&self) -> rustnet_system::Result<Box<dyn Stream + Send>> {
///         Ok(Box::new(MemoryStream::from_buffer_writable(self.1.to_vec(), false)))
///     }
/// }
///
/// struct EmbeddedFiles;
///
/// impl IFileProvider for EmbeddedFiles {
///     fn get_file_info(&self, subpath: &str) -> Arc<dyn IFileInfo> {
///         match subpath.trim_start_matches('/') {
///             "logo.svg" => Arc::new(Embedded("logo.svg", b"<svg/>")),
///             _ => Arc::new(NotFoundFileInfo::new(subpath)),
///         }
///     }
///     fn get_directory_contents(&self, _subpath: &str) -> Arc<dyn IDirectoryContents> {
///         Arc::new(NotFoundDirectoryContents)
///     }
/// }
/// assert_eq!(EmbeddedFiles.get_file_info("/logo.svg").length(), 6);
/// ```
pub trait IFileProvider: Send + Sync {
    /// `GetFileInfo(subpath)`: the file at `subpath`. Check
    /// [`exists`](IFileInfo::exists): a missing file is not an error.
    fn get_file_info(&self, subpath: &str) -> Arc<dyn IFileInfo>;

    /// `GetDirectoryContents(subpath)`: the directory at `subpath`.
    fn get_directory_contents(&self, subpath: &str) -> Arc<dyn IDirectoryContents>;
}

/// `IFileInfo`: a file, or a directory in a listing.
pub trait IFileInfo: Send + Sync {
    /// `Exists`
    fn exists(&self) -> bool;

    /// `Length`: in bytes. 0 for a directory or missing file (.NET: -1).
    fn length(&self) -> u64;

    /// `PhysicalPath`: where the file is on disk, if it is there. Whoever
    /// reads the file may open this path instead of calling
    /// [`create_read_stream`](Self::create_read_stream).
    fn physical_path(&self) -> Option<&Path> {
        None
    }

    /// `Name`: without the directory.
    fn name(&self) -> &str;

    /// `LastModified`
    fn last_modified(&self) -> DateTimeOffset;

    /// `IsDirectory`
    fn is_directory(&self) -> bool {
        false
    }

    /// `CreateReadStream()`: opens the file. Close the stream by dropping it.
    fn create_read_stream(&self) -> Result<Box<dyn Stream + Send>>;
}

/// `IDirectoryContents`: a directory's files and subdirectories.
pub trait IDirectoryContents: Send + Sync {
    /// `Exists`
    fn exists(&self) -> bool;

    /// The entries (enumerating it in .NET), in no particular order.
    fn files(&self) -> Vec<Arc<dyn IFileInfo>>;
}

/// `NotFoundFileInfo`: a file that doesn't exist.
#[derive(Debug, Clone)]
pub struct NotFoundFileInfo {
    name: String,
}

impl NotFoundFileInfo {
    /// `new NotFoundFileInfo(name)`
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into() }
    }
}

impl IFileInfo for NotFoundFileInfo {
    fn exists(&self) -> bool {
        false
    }

    fn length(&self) -> u64 {
        0
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn last_modified(&self) -> DateTimeOffset {
        DateTimeOffset::MIN_VALUE
    }

    fn create_read_stream(&self) -> Result<Box<dyn Stream + Send>> {
        Err(Exception::file_not_found(format!("The file {} does not exist.", self.name)))
    }
}

/// `NotFoundDirectoryContents`: a directory that doesn't exist.
#[derive(Debug, Clone, Copy, Default)]
pub struct NotFoundDirectoryContents;

impl IDirectoryContents for NotFoundDirectoryContents {
    fn exists(&self) -> bool {
        false
    }

    fn files(&self) -> Vec<Arc<dyn IFileInfo>> {
        Vec::new()
    }
}

/// `NullFileProvider`: a provider without files.
#[derive(Debug, Clone, Copy, Default)]
pub struct NullFileProvider;

impl IFileProvider for NullFileProvider {
    fn get_file_info(&self, subpath: &str) -> Arc<dyn IFileInfo> {
        Arc::new(NotFoundFileInfo::new(subpath))
    }

    fn get_directory_contents(&self, _subpath: &str) -> Arc<dyn IDirectoryContents> {
        Arc::new(NotFoundDirectoryContents)
    }
}
