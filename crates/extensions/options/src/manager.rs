//! `Options`, `OptionsWrapper`, `UnnamedOptionsManager` and `OptionsManager`.

use crate::{IOptions, IOptionsFactory, IOptionsMonitorCache, IOptionsSnapshot, OptionsCache};
use rustnet_system::Result;
use std::fmt;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

/// `Options`: static helpers.
pub struct Options;

impl Options {
    /// `Options.DefaultName`: the name of the unnamed instance (`""`).
    pub const DEFAULT_NAME: &'static str = "";

    /// `Options.Create(options)`: wraps an instance as [`IOptions`], for
    /// tests and for code that is not using dependency injection.
    ///
    /// ```
    /// use rustnet_extensions_options::{IOptions, Options};
    ///
    /// #[derive(Default)]
    /// struct SmtpOptions { port: u16 }
    ///
    /// let options = Options::create(SmtpOptions { port: 25 });
    /// assert_eq!(options.value()?.port, 25);
    /// # Ok::<(), rustnet_system::Exception>(())
    /// ```
    pub fn create<T: Send + Sync + 'static>(options: T) -> OptionsWrapper<T> {
        OptionsWrapper::new(options)
    }
}

/// `OptionsWrapper<TOptions>`: an [`IOptions`] over a fixed instance.
pub struct OptionsWrapper<T> {
    value: Arc<T>,
}

impl<T> OptionsWrapper<T> {
    /// `new OptionsWrapper<TOptions>(options)`
    pub fn new(options: T) -> Self {
        Self { value: Arc::new(options) }
    }

    /// Wraps an instance that is already shared.
    pub fn from_arc(options: Arc<T>) -> Self {
        Self { value: options }
    }
}

impl<T: Send + Sync + 'static> IOptions<T> for OptionsWrapper<T> {
    fn value(&self) -> Result<Arc<T>> {
        Ok(self.value.clone())
    }
}

impl<T: fmt::Debug> fmt::Debug for OptionsWrapper<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OptionsWrapper").field("value", &self.value).finish()
    }
}

/// `UnnamedOptionsManager<TOptions>`: the singleton behind [`IOptions`].
/// Creates the default instance on first access and then returns it
/// without locking.
pub struct UnnamedOptionsManager<T> {
    factory: Arc<dyn IOptionsFactory<T>>,
    value: OnceLock<Arc<T>>,
    create_lock: Mutex<()>,
}

impl<T> UnnamedOptionsManager<T> {
    /// `new UnnamedOptionsManager<TOptions>(factory)`
    pub fn new(factory: Arc<dyn IOptionsFactory<T>>) -> Self {
        Self { factory, value: OnceLock::new(), create_lock: Mutex::new(()) }
    }
}

impl<T: Send + Sync + 'static> IOptions<T> for UnnamedOptionsManager<T> {
    fn value(&self) -> Result<Arc<T>> {
        if let Some(value) = self.value.get() {
            return Ok(value.clone());
        }
        // One creator at a time, so configure callbacks run once; a failure
        // leaves the cell empty and the next caller tries again.
        let _guard = self.create_lock.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(value) = self.value.get() {
            return Ok(value.clone());
        }
        let created = Arc::new(self.factory.create(Options::DEFAULT_NAME)?);
        Ok(self.value.get_or_init(|| created).clone())
    }
}

impl<T> fmt::Debug for UnnamedOptionsManager<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UnnamedOptionsManager").field("created", &self.value.get().is_some()).finish()
    }
}

/// `OptionsManager<TOptions>`: the scoped [`IOptionsSnapshot`], which
/// caches each named instance for the lifetime of its scope.
pub struct OptionsManager<T> {
    factory: Arc<dyn IOptionsFactory<T>>,
    cache: OptionsCache<T>,
}

impl<T> OptionsManager<T> {
    /// `new OptionsManager<TOptions>(factory)`
    pub fn new(factory: Arc<dyn IOptionsFactory<T>>) -> Self {
        Self { factory, cache: OptionsCache::new() }
    }
}

impl<T: Send + Sync + 'static> IOptions<T> for OptionsManager<T> {
    fn value(&self) -> Result<Arc<T>> {
        self.get(Options::DEFAULT_NAME)
    }
}

impl<T: Send + Sync + 'static> IOptionsSnapshot<T> for OptionsManager<T> {
    fn get(&self, name: &str) -> Result<Arc<T>> {
        self.cache.get_or_add(name, &mut || self.factory.create(name))
    }
}

impl<T> fmt::Debug for OptionsManager<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OptionsManager").field("cache", &self.cache).finish()
    }
}
