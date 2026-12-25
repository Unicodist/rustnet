//! `IXmlRepository`: where keys are kept.

use parking_lot::Mutex;
use rustnet_extensions_logging_abstractions::{ILogger, NullLogger, log_debug, log_information};
use rustnet_system::{Environment, Exception, Guid, Result, SpecialFolder, SpecialFolderOption};
use std::fmt;
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// `IXmlRepository`: stores the key ring. Implement it to keep keys in a
/// database or a cache that all servers of an application share.
///
/// Stored elements contain secrets: whoever reads them can forge every
/// protected payload.
pub trait IXmlRepository: Send + Sync {
    /// `GetAllElements()`: the XML documents that were stored, in any order.
    fn get_all_elements(&self) -> Result<Vec<String>>;

    /// `StoreElement(element, friendlyName)`: adds an XML document.
    /// `friendly_name` is a name for it, such as `key-{id}`.
    fn store_element(&self, element: &str, friendly_name: &str) -> Result<()>;
}

/// `FileSystemXmlRepository`: a file for each element, in the format of
/// ASP.NET Core.
pub struct FileSystemXmlRepository {
    directory: PathBuf,
    logger: Arc<dyn ILogger>,
}

impl FileSystemXmlRepository {
    /// `new FileSystemXmlRepository(directory, loggerFactory)`. The
    /// directory is created with the first key.
    pub fn new(directory: impl Into<PathBuf>) -> Self {
        Self::with_logger(directory, NullLogger::instance())
    }

    pub(crate) fn with_logger(directory: impl Into<PathBuf>, logger: Arc<dyn ILogger>) -> Self {
        Self { directory: directory.into(), logger }
    }

    /// `Directory`
    pub fn directory(&self) -> &Path {
        &self.directory
    }

    /// `DefaultKeyStorageDirectory`: `rustnet/data-protection-keys` in the
    /// user's local application data. `None` for a user without a home.
    ///
    /// It isn't the directory of ASP.NET Core, which encrypts its keys for
    /// the Windows user: see the [crate's documentation](crate).
    pub fn default_key_storage_directory() -> Option<PathBuf> {
        let option = SpecialFolderOption::DoNotVerify;
        let data = Environment::get_folder_path_with_option(SpecialFolder::LocalApplicationData, option).ok()?;
        (!data.is_empty()).then(|| Path::new(&data).join("rustnet").join("data-protection-keys"))
    }

    /// Whether keys can be kept here, or were. Also true if keys that may be
    /// here can't be read: that is an error to show, not a reason to go on
    /// without them.
    pub(crate) fn is_usable(&self) -> bool {
        let probe = self.directory.join(format!("{}.tmp", Guid::new_guid()));
        let writable = create_directory(&self.directory).and_then(|()| write_new_file(&probe, &[])).is_ok();
        let _ = fs::remove_file(&probe);
        writable || self.directory.is_dir() && self.get_all_elements().map_or(true, |elements| !elements.is_empty())
    }

    fn failed(action: &str, path: &Path, error: std::io::Error) -> Exception {
        Exception::io(format!("Could not {action} '{}': {error}", path.display()))
    }
}

/// Creates a directory that only this user can open.
fn create_directory(path: &Path) -> std::io::Result<()> {
    let mut builder = DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(path)
}

/// Writes a new file that only this user can read.
fn write_new_file(path: &Path, content: &[u8]) -> std::io::Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(path)?;
    file.write_all(content)?;
    file.sync_all()
}

impl IXmlRepository for FileSystemXmlRepository {
    fn get_all_elements(&self) -> Result<Vec<String>> {
        let entries = match fs::read_dir(&self.directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(Self::failed("read the directory", &self.directory, error)),
        };
        let mut elements = Vec::new();
        for entry in entries {
            let path = entry.map_err(|error| Self::failed("read the directory", &self.directory, error))?.path();
            if !path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("xml")) {
                continue;
            }
            log_debug!(self.logger, event_id = 37, "Reading data from file '{FullPath}'.", path.display().to_string());
            elements.push(fs::read_to_string(&path).map_err(|error| Self::failed("read", &path, error))?);
        }
        Ok(elements)
    }

    fn store_element(&self, element: &str, friendly_name: &str) -> Result<()> {
        let safe = !friendly_name.is_empty()
            && friendly_name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'));
        let name = if safe { friendly_name.to_owned() } else { Guid::new_guid().to_string() };
        create_directory(&self.directory).map_err(|e| Self::failed("create the directory", &self.directory, e))?;
        let path = self.directory.join(format!("{name}.xml"));
        log_information!(self.logger, event_id = 39, "Writing data to file '{FileName}'.", path.display().to_string());
        // Another server must never see half a file.
        let temporary = self.directory.join(format!("{}.tmp", Guid::new_guid()));
        let written = write_new_file(&temporary, element.as_bytes()).and_then(|()| fs::rename(&temporary, &path));
        written.map_err(|error| {
            let _ = fs::remove_file(&temporary);
            Self::failed("write", &path, error)
        })
    }
}

impl fmt::Debug for FileSystemXmlRepository {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "FileSystemXmlRepository({})", self.directory.display())
    }
}

/// `EphemeralXmlRepository`: in memory, lost when the application ends.
#[derive(Default)]
pub(crate) struct EphemeralXmlRepository {
    elements: Mutex<Vec<String>>,
}

impl IXmlRepository for EphemeralXmlRepository {
    fn get_all_elements(&self) -> Result<Vec<String>> {
        Ok(self.elements.lock().clone())
    }

    fn store_element(&self, element: &str, _friendly_name: &str) -> Result<()> {
        self.elements.lock().push(element.to_owned());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_directory_that_cannot_exist_is_not_usable() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("file");
        fs::write(&file, "").unwrap();
        assert!(!FileSystemXmlRepository::new(file.join("keys")).is_usable());
        let good = FileSystemXmlRepository::new(directory.path().join("a/keys"));
        assert!(good.is_usable());
        assert_eq!(fs::read_dir(good.directory()).unwrap().count(), 0, "leaves nothing behind");
    }

    #[test]
    fn keys_that_cannot_be_read_are_not_ignored() {
        let directory = tempfile::tempdir().unwrap();
        // Not a file, so it can't be read, also not by root.
        fs::create_dir(directory.path().join("key-1.xml")).unwrap();
        let repository = FileSystemXmlRepository::new(directory.path());
        assert!(repository.get_all_elements().is_err());
        assert!(repository.is_usable());
    }

    #[test]
    fn unsafe_names_are_replaced() {
        let directory = tempfile::tempdir().unwrap();
        let repository = FileSystemXmlRepository::new(directory.path().join("keys"));
        for name in ["../up", "", "a/b", "é"] {
            repository.store_element("<a/>", name).unwrap();
        }
        assert_eq!(repository.get_all_elements().unwrap(), ["<a/>"; 4]);
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
    }
}
