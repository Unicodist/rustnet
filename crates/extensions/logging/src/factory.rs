//! `LoggerFactory`.

use crate::filter::LoggerFilterOptions;
use crate::logger::{AggregateLogger, ProviderLogger};
use rustnet_extensions_logging_abstractions::{
    IExternalScopeProvider, ILogger, ILoggerFactory, ILoggerProvider, LoggerExternalScopeProvider,
};
use rustnet_extensions_options::IOptionsMonitor;
use rustnet_extensions_options::primitives::CallbackRegistration;
use rustnet_system::{IDisposable, Result};
use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex, RwLock, Weak};

struct State {
    providers: Vec<Arc<dyn ILoggerProvider>>,
    /// Bumped whenever `providers` changes, so a logger built from an
    /// older provider list is rebuilt rather than cached.
    providers_version: u64,
    filter_options: Arc<LoggerFilterOptions>,
    scope_provider: Option<Arc<dyn IExternalScopeProvider>>,
}

/// Lock order: `state`, then `loggers`, then an `AggregateLogger`'s own
/// lock. Providers are never called with any of them held, so a provider
/// that logs (or creates loggers) while it creates a logger cannot deadlock.
struct Inner {
    loggers: RwLock<HashMap<Box<str>, Arc<AggregateLogger>>>,
    state: Mutex<State>,
    change_registration: Mutex<Option<CallbackRegistration>>,
    /// The monitor the registration listens to: an options monitor stops
    /// tracking reloads when it is dropped, so the factory keeps it alive
    /// (a factory from [`LoggerFactory::create`] outlives its container).
    _options_monitor: Mutex<Option<Arc<dyn IOptionsMonitor<LoggerFilterOptions>>>>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        if let Some(mut registration) = self.change_registration.get_mut().unwrap_or_else(|e| e.into_inner()).take() {
            registration.dispose();
        }
    }
}

/// `LoggerFactory`: creates loggers that write to every registered
/// provider, filtered by [`LoggerFilterOptions`].
///
/// Usually registered by `services.add_logging(...)`; standalone use goes
/// through [`LoggerFactory::create`]:
///
/// ```
/// use rustnet_extensions_logging::*;
///
/// let factory = LoggerFactory::create(|logging| logging.set_minimum_level(LogLevel::Debug))?;
/// let logger = factory.create_logger("Program");
/// log_debug!(logger, "Started with {Count} providers", 0);
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
///
/// Loggers are cached per category and stay valid when providers are added
/// or the filter options change (for example, when configuration reloads):
/// the factory updates them in place. Cloning the factory is cheap and
/// shares it; providers are released when the last clone and the last
/// logger are dropped.
#[derive(Clone)]
pub struct LoggerFactory {
    inner: Arc<Inner>,
}

impl LoggerFactory {
    /// `new LoggerFactory()`: no providers, default filter options.
    pub fn new() -> Self {
        Self::from_parts(Vec::new(), Arc::new(LoggerFilterOptions::default()))
    }

    /// `new LoggerFactory(providers, filterOptions)`. Fails with
    /// `InvalidOperationException` for a rule with more than one wildcard.
    pub fn with_providers(
        providers: impl IntoIterator<Item = Arc<dyn ILoggerProvider>>,
        filter_options: LoggerFilterOptions,
    ) -> Result<Self> {
        filter_options.validate()?;
        Ok(Self::from_parts(providers.into_iter().collect(), Arc::new(filter_options)))
    }

    /// `new LoggerFactory(providers, IOptionsMonitor<LoggerFilterOptions>)`:
    /// follows filter changes (configuration reloads).
    pub fn with_options_monitor(
        providers: impl IntoIterator<Item = Arc<dyn ILoggerProvider>>,
        filter_options: Arc<dyn IOptionsMonitor<LoggerFilterOptions>>,
    ) -> Result<Self> {
        let current = filter_options.current_value()?;
        current.validate()?;
        let factory = Self::from_parts(providers.into_iter().collect(), current);
        let weak: Weak<Inner> = Arc::downgrade(&factory.inner);
        let registration = filter_options.on_change(Box::new(move |options, _name| {
            if let Some(inner) = weak.upgrade() {
                // .NET would throw from the change callback; keep the last
                // valid rules instead of breaking every logger.
                if options.validate().is_ok() {
                    LoggerFactory { inner }.refresh_filters(options);
                }
            }
        }));
        *factory.inner.change_registration.lock().unwrap_or_else(|e| e.into_inner()) = Some(registration);
        *factory.inner._options_monitor.lock().unwrap_or_else(|e| e.into_inner()) = Some(filter_options);
        Ok(factory)
    }

    fn from_parts(providers: Vec<Arc<dyn ILoggerProvider>>, filter_options: Arc<LoggerFilterOptions>) -> Self {
        let factory = Self {
            inner: Arc::new(Inner {
                loggers: RwLock::new(HashMap::new()),
                state: Mutex::new(State {
                    providers: Vec::new(),
                    providers_version: 0,
                    filter_options,
                    scope_provider: None,
                }),
                change_registration: Mutex::new(None),
                _options_monitor: Mutex::new(None),
            }),
        };
        for provider in providers {
            factory.add_provider_registration(provider);
        }
        factory
    }

    /// `LoggerFactory.Create(builder => ...)`: builds a factory from a
    /// logging builder, without an application container.
    pub fn create(
        configure: impl for<'b, 'c> FnOnce(&'b mut crate::LoggingBuilder<'c>) -> &'b mut crate::LoggingBuilder<'c>,
    ) -> Result<Self> {
        use crate::LoggingServiceCollectionExtensions;
        use rustnet_extensions_dependency_injection::{
            ServiceCollection, ServiceCollectionContainerBuilderExtensions, ServiceProviderExt,
        };
        let mut services = ServiceCollection::new();
        services.add_logging(configure);
        let provider = services.build_service_provider()?;
        let factory = provider.get_required_service::<LoggerFactory>()?;
        Ok((*factory).clone())
    }

    /// The providers, in registration order.
    pub fn providers(&self) -> Vec<Arc<dyn ILoggerProvider>> {
        self.lock_state().providers.clone()
    }

    /// The current filter options.
    pub fn filter_options(&self) -> Arc<LoggerFilterOptions> {
        self.lock_state().filter_options.clone()
    }

    fn lock_state(&self) -> std::sync::MutexGuard<'_, State> {
        self.inner.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn provider_logger(provider: &Arc<dyn ILoggerProvider>, category: &str) -> ProviderLogger {
        ProviderLogger {
            logger: provider.create_logger(category),
            provider_type_name: provider.provider_type_name(),
            alias: provider.alias(),
            external_scope: provider.as_support_external_scope().is_some(),
        }
    }

    fn add_provider_registration(&self, provider: Arc<dyn ILoggerProvider>) {
        let (scope_provider, existing) = {
            let mut state = self.lock_state();
            let scope_provider = provider.as_support_external_scope().map(|_| {
                state
                    .scope_provider
                    .get_or_insert_with(|| {
                        Arc::new(LoggerExternalScopeProvider::new()) as Arc<dyn IExternalScopeProvider>
                    })
                    .clone()
            });
            state.providers.push(provider.clone());
            state.providers_version += 1;
            // Loggers created from now on include the provider; these
            // existing ones get it below.
            let loggers = self.inner.loggers.read().unwrap_or_else(|e| e.into_inner());
            let existing: Vec<_> =
                loggers.iter().map(|(category, logger)| (category.clone(), logger.clone())).collect();
            (scope_provider, existing)
        };
        if let (Some(support), Some(scope_provider)) = (provider.as_support_external_scope(), scope_provider) {
            support.set_scope_provider(scope_provider);
        }
        let created: Vec<_> = existing
            .into_iter()
            .map(|(category, logger)| (Self::provider_logger(&provider, &category), logger))
            .collect();
        let state = self.lock_state();
        for (provider_logger, logger) in created {
            logger.providers.lock().unwrap_or_else(|e| e.into_inner()).push(provider_logger);
            logger.refresh(&state.filter_options, state.scope_provider.as_ref());
        }
    }

    fn refresh_filters(&self, options: Arc<LoggerFilterOptions>) {
        let mut state = self.lock_state();
        state.filter_options = options;
        let loggers = self.inner.loggers.read().unwrap_or_else(|e| e.into_inner());
        for logger in loggers.values() {
            logger.refresh(&state.filter_options, state.scope_provider.as_ref());
        }
    }
}

impl Default for LoggerFactory {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for LoggerFactory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = self.lock_state();
        f.debug_struct("LoggerFactory")
            .field("providers", &state.providers.iter().map(|p| p.provider_type_name()).collect::<Vec<_>>())
            .field("filter_options", &state.filter_options)
            .finish()
    }
}

impl ILoggerFactory for LoggerFactory {
    fn create_logger(&self, category_name: &str) -> Arc<dyn ILogger> {
        if let Some(logger) = self.inner.loggers.read().unwrap_or_else(|e| e.into_inner()).get(category_name) {
            return logger.clone();
        }
        loop {
            let (providers, version) = {
                let state = self.lock_state();
                (state.providers.clone(), state.providers_version)
            };
            // Providers are called without locks held (see `Inner`).
            let provider_loggers = providers.iter().map(|p| Self::provider_logger(p, category_name)).collect();
            let state = self.lock_state();
            if state.providers_version != version {
                continue; // A provider was added meanwhile: build again with it.
            }
            let mut loggers = self.inner.loggers.write().unwrap_or_else(|e| e.into_inner());
            if let Some(logger) = loggers.get(category_name) {
                return logger.clone();
            }
            let logger = Arc::new(AggregateLogger::new(
                category_name,
                provider_loggers,
                &state.filter_options,
                state.scope_provider.as_ref(),
            ));
            loggers.insert(category_name.into(), logger.clone());
            return logger;
        }
    }

    fn add_provider(&self, provider: Arc<dyn ILoggerProvider>) {
        self.add_provider_registration(provider);
    }
}
