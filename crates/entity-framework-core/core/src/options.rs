//! `DbContextOptions` and its builder.

use std::fmt;
use std::marker::PhantomData;
use std::sync::Arc;

use rustnet_extensions_logging_abstractions::ILoggerFactory;

use crate::storage::IDatabaseProvider;

/// `CoreOptionsExtension`: the options themselves, without the type of the
/// context. Providers get them.
#[derive(Clone, Default)]
pub struct CoreOptions {
    provider: Option<Arc<dyn IDatabaseProvider>>,
    logger_factory: Option<Arc<dyn ILoggerFactory>>,
    sensitive_data_logging: bool,
}

impl CoreOptions {
    /// The database provider.
    pub fn provider(&self) -> Option<&Arc<dyn IDatabaseProvider>> {
        self.provider.as_ref()
    }

    /// Where the context writes its log.
    pub fn logger_factory(&self) -> Option<&Arc<dyn ILoggerFactory>> {
        self.logger_factory.as_ref()
    }

    /// `IsSensitiveDataLoggingEnabled`: whether messages may contain values
    /// from the database.
    pub fn is_sensitive_data_logging_enabled(&self) -> bool {
        self.sensitive_data_logging
    }
}

impl fmt::Debug for CoreOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CoreOptions")
            .field("provider", &self.provider.as_ref().map(|p| p.name().to_owned()))
            .field("logger_factory", &self.logger_factory.is_some())
            .field("sensitive_data_logging", &self.sensitive_data_logging)
            .finish()
    }
}

/// `DbContextOptions<TContext>`: which database a context uses, and how.
/// Create it with a [`DbContextOptionsBuilder`]; `add_db_context` does it for
/// contexts from the container. The default has no provider: the context's
/// `on_configuring` has to set one.
pub struct DbContextOptions<TContext> {
    core: Arc<CoreOptions>,
    _context: PhantomData<fn() -> TContext>,
}

impl<TContext> DbContextOptions<TContext> {
    /// The options themselves.
    pub fn core(&self) -> &Arc<CoreOptions> {
        &self.core
    }
}

impl<TContext> Clone for DbContextOptions<TContext> {
    fn clone(&self) -> Self {
        Self { core: self.core.clone(), _context: PhantomData }
    }
}

impl<TContext> Default for DbContextOptions<TContext> {
    fn default() -> Self {
        DbContextOptionsBuilder::new().options()
    }
}

impl<TContext> fmt::Debug for DbContextOptions<TContext> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("DbContextOptions").field(&self.core).finish()
    }
}

/// `DbContextOptionsBuilder`: sets the database provider and other options.
/// Provider crates add their `use_*` methods with an extension trait.
#[derive(Debug, Clone, Default)]
pub struct DbContextOptionsBuilder {
    core: CoreOptions,
}

impl DbContextOptionsBuilder {
    /// `new DbContextOptionsBuilder()`
    pub fn new() -> Self {
        Self::default()
    }

    pub(crate) fn from_core(core: CoreOptions) -> Self {
        Self { core }
    }

    pub(crate) fn into_core(self) -> CoreOptions {
        self.core
    }

    /// `IsConfigured`: whether a provider is set. Check it in
    /// `on_configuring` to set one only for contexts that weren't given any.
    pub fn is_configured(&self) -> bool {
        self.core.provider.is_some()
    }

    /// Sets the database provider. Applications call the method of the
    /// provider's crate instead, such as `use_in_memory_database`.
    pub fn use_provider(&mut self, provider: Arc<dyn IDatabaseProvider>) -> &mut Self {
        self.core.provider = Some(provider);
        self
    }

    /// `UseLoggerFactory(factory)`: where the context writes its log.
    /// `add_db_context` uses the application's logging without this.
    pub fn use_logger_factory(&mut self, factory: Arc<dyn ILoggerFactory>) -> &mut Self {
        self.core.logger_factory = Some(factory);
        self
    }

    /// `EnableSensitiveDataLogging()`: puts key values and other data into
    /// exceptions and the log, where they help to find mistakes. Don't enable
    /// it in production.
    pub fn enable_sensitive_data_logging(&mut self) -> &mut Self {
        self.enable_sensitive_data_logging_if(true)
    }

    /// `EnableSensitiveDataLogging(enabled)`
    pub fn enable_sensitive_data_logging_if(&mut self, enabled: bool) -> &mut Self {
        self.core.sensitive_data_logging = enabled;
        self
    }

    /// `Options`: the finished options.
    pub fn options<TContext>(&self) -> DbContextOptions<TContext> {
        DbContextOptions { core: Arc::new(self.core.clone()), _context: PhantomData }
    }
}
