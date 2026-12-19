//! # rustnet-extensions-configuration-file-extensions
//!
//! `Microsoft.Extensions.Configuration.FileExtensions` for Rust: the shared
//! machinery of file-based configuration providers (JSON, and any format
//! you add): resolving paths against a base path, optional files, and
//! reloading when the file changes.
//!
//! | .NET | rustnet |
//! |---|---|
//! | `FileConfigurationSource` (`Path`, `Optional`, `ReloadOnChange`, `ReloadDelay`, `OnLoadException`) | [`FileConfigurationSource`] |
//! | `FileConfigurationProvider` | [`FileConfigurationProvider`] over a [`FileConfigurationParser`] |
//! | `SetBasePath`, `GetFileProvider` | [`FileConfigurationExtensions`] |
//! | `FileLoadExceptionContext` | [`FileLoadExceptionContext`] |
//!
//! Changes are detected by polling the file's modification time and size
//! every 250 ms on one shared background thread, which works the same on
//! every platform and on network and container file systems.

mod watcher;

use rustnet_extensions_configuration::abstractions::IConfigurationProvider;
use rustnet_extensions_configuration::{ConfigurationData, ConfigurationProvider, IConfigurationBuilder};
use rustnet_extensions_primitives::IChangeToken;
use rustnet_system::{Exception, ExceptionKind, Result};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::Duration;
use watcher::FileWatch;

/// The builder property that holds the base path (`Properties["FileProvider"]`).
pub const BASE_PATH_PROPERTY: &str = "BasePath";

/// Parses the bytes of a configuration file into flat `:`-delimited data.
pub trait FileConfigurationParser: Send + Sync + 'static {
    /// The provider's name in diagnostics, such as `"JsonConfigurationProvider"`.
    fn provider_name(&self) -> &'static str;

    /// Parses `content`. Errors are wrapped by the provider in an
    /// `InvalidDataException` naming the file.
    fn parse(&self, content: &[u8]) -> Result<ConfigurationData>;
}

/// `FileLoadExceptionContext`: passed to
/// [`FileConfigurationSource::on_load_exception`] when a file fails to load.
pub struct FileLoadExceptionContext<'a> {
    /// `Provider`: the provider's display name.
    pub provider: &'a str,
    /// `Exception`
    pub exception: &'a Exception,
    /// `Ignore`: set to `true` to continue without this file's data
    /// instead of failing.
    pub ignore: bool,
}

/// The handler type of [`FileConfigurationSource::on_load_exception`].
pub type LoadExceptionHandler = Arc<dyn Fn(&mut FileLoadExceptionContext<'_>) + Send + Sync>;

/// `FileConfigurationSource`: the settings every file source shares.
#[derive(Clone)]
pub struct FileConfigurationSource {
    /// `Path`: relative to the base path (see
    /// [`set_base_path`](FileConfigurationExtensions::set_base_path)), or
    /// absolute.
    pub path: PathBuf,
    /// `Optional`: a missing file is empty rather than an error.
    pub optional: bool,
    /// `ReloadOnChange`: reload when the file is created, changed or deleted.
    pub reload_on_change: bool,
    /// `ReloadDelay`: wait this long after the last change before
    /// reloading (default 250 ms).
    pub reload_delay: Duration,
    /// `OnLoadException`: decides whether a load failure is ignored.
    pub on_load_exception: Option<LoadExceptionHandler>,
}

impl FileConfigurationSource {
    /// A required file that does not reload.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            optional: false,
            reload_on_change: false,
            reload_delay: Duration::from_millis(250),
            on_load_exception: None,
        }
    }

    /// `EnsureDefaults` + `ResolveFileProvider`: the absolute path, using
    /// the builder's base path, else the current directory.
    pub fn resolve_path(&self, builder: &dyn IConfigurationBuilder) -> Result<PathBuf> {
        if self.path.as_os_str().is_empty() {
            return Err(Exception::argument("path", "File path must be a non-empty string."));
        }
        if self.path.is_absolute() {
            return Ok(self.path.clone());
        }
        let base = match builder.property(BASE_PATH_PROPERTY).and_then(|p| p.downcast_ref::<PathBuf>().cloned()) {
            Some(base) => base,
            None => std::env::current_dir().map_err(|e| {
                Exception::of_kind(ExceptionKind::IOException, format!("Could not read the current directory: {e}"))
            })?,
        };
        Ok(base.join(&self.path))
    }

    /// Builds the provider for this source with `parser`.
    pub fn build_provider<P: FileConfigurationParser>(
        &self,
        builder: &dyn IConfigurationBuilder,
        parser: P,
    ) -> Result<Arc<dyn IConfigurationProvider>> {
        Ok(FileConfigurationProvider::new(self.clone(), self.resolve_path(builder)?, parser))
    }
}

impl fmt::Debug for FileConfigurationSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FileConfigurationSource")
            .field("path", &self.path)
            .field("optional", &self.optional)
            .field("reload_on_change", &self.reload_on_change)
            .field("reload_delay", &self.reload_delay)
            .finish_non_exhaustive()
    }
}

/// `FileConfigurationProvider`: loads a file with a
/// [`FileConfigurationParser`] and, with `reload_on_change`, reloads it
/// when it changes.
///
/// A failed reload keeps the previous data (and is reported to
/// `on_load_exception`), so a half-written file never empties a running
/// app's configuration.
pub struct FileConfigurationProvider<P> {
    base: ConfigurationProvider,
    source: FileConfigurationSource,
    full_path: PathBuf,
    parser: P,
    watch: Mutex<Option<FileWatch>>,
}

impl<P: FileConfigurationParser> FileConfigurationProvider<P> {
    /// Creates the provider for the file at `full_path` (not loaded yet).
    pub fn new(source: FileConfigurationSource, full_path: PathBuf, parser: P) -> Arc<Self> {
        let provider =
            Arc::new(Self { base: ConfigurationProvider::new(), source, full_path, parser, watch: Mutex::new(None) });
        if provider.source.reload_on_change {
            let weak: Weak<Self> = Arc::downgrade(&provider);
            let callback: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
                if let Some(p) = weak.upgrade() {
                    p.reload_from_watch();
                }
            });
            let watch = FileWatch::new(provider.full_path.clone(), provider.source.reload_delay, callback);
            *provider.watch.lock().unwrap_or_else(PoisonError::into_inner) = Some(watch);
        }
        provider
    }

    /// `Source`
    pub fn source(&self) -> &FileConfigurationSource {
        &self.source
    }

    /// The absolute path of the file.
    pub fn full_path(&self) -> &Path {
        &self.full_path
    }

    /// The data as last loaded.
    pub fn base(&self) -> &ConfigurationProvider {
        &self.base
    }

    fn read(&self, reload: bool) -> Result<ConfigurationData> {
        match std::fs::read(&self.full_path) {
            Ok(bytes) => self.parser.parse(&bytes).map_err(|e| {
                Exception::custom(
                    "System.IO.InvalidDataException",
                    format!("Failed to load configuration from file '{}'.", self.full_path.display()),
                )
                .with_inner(e)
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if self.source.optional || reload {
                    Ok(ConfigurationData::new())
                } else {
                    Err(Exception::of_kind(
                        ExceptionKind::FileNotFoundException,
                        format!(
                            "The configuration file '{}' was not found and is not optional. The expected physical path was '{}'.",
                            self.source.path.display(),
                            self.full_path.display()
                        ),
                    ))
                }
            }
            Err(e) => Err(Exception::of_kind(
                ExceptionKind::IOException,
                format!("Could not read the configuration file '{}': {e}", self.full_path.display()),
            )),
        }
    }

    /// Runs `on_load_exception`; `Ok(())` when the handler ignored the error.
    fn handle(&self, error: Exception) -> Result<()> {
        if let Some(handler) = &self.source.on_load_exception {
            let name = self.display();
            let mut context = FileLoadExceptionContext { provider: &name, exception: &error, ignore: false };
            handler(&mut context);
            if context.ignore {
                return Ok(());
            }
        }
        Err(error)
    }

    fn reload_from_watch(&self) {
        match self.read(true) {
            Ok(data) => {
                self.base.set_data(data);
                self.base.on_reload();
            }
            // Keep the previous data; the handler (if any) is told.
            Err(e) => {
                let _ = self.handle(e);
            }
        }
    }

    fn display(&self) -> String {
        format!(
            "{} for '{}' ({})",
            self.parser.provider_name(),
            self.source.path.display(),
            if self.source.optional { "Optional" } else { "Required" }
        )
    }
}

impl<P: FileConfigurationParser> IConfigurationProvider for FileConfigurationProvider<P> {
    fn try_get(&self, key: &str) -> Option<Option<String>> {
        self.base.try_get(key)
    }

    fn set(&self, key: &str, value: Option<&str>) {
        self.base.set(key, value)
    }

    fn get_reload_token(&self) -> Arc<dyn IChangeToken> {
        self.base.get_reload_token()
    }

    /// `Load()`: reads and parses the file. A missing optional file is
    /// empty; on a reload (`IConfigurationRoot::reload`) the data is
    /// replaced and the reload token fires.
    fn load(&self) -> Result<()> {
        match self.read(false) {
            Ok(data) => {
                self.base.set_data(data);
                self.base.on_reload();
                Ok(())
            }
            Err(e) => {
                self.handle(e)?;
                self.base.set_data(ConfigurationData::new());
                Ok(())
            }
        }
    }

    fn get_child_keys(&self, earlier_keys: Vec<String>, parent_path: Option<&str>) -> Vec<String> {
        self.base.get_child_keys(earlier_keys, parent_path)
    }

    fn display_name(&self) -> String {
        self.display()
    }
}

impl<P: FileConfigurationParser> fmt::Debug for FileConfigurationProvider<P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.display())
    }
}

/// `FileConfigurationExtensions`
pub trait FileConfigurationExtensions: IConfigurationBuilder {
    /// `SetBasePath(basePath)`: the directory relative file paths are
    /// resolved against. Defaults to the current directory.
    fn set_base_path(&mut self, base_path: impl Into<PathBuf>) -> &mut Self {
        self.set_property(BASE_PATH_PROPERTY, Arc::new(base_path.into()));
        self
    }

    /// The base path set by [`set_base_path`](Self::set_base_path).
    fn get_base_path(&self) -> Option<PathBuf> {
        self.property(BASE_PATH_PROPERTY).and_then(|p| p.downcast_ref::<PathBuf>().cloned())
    }
}

impl<B: IConfigurationBuilder + ?Sized> FileConfigurationExtensions for B {}
