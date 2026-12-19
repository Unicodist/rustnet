//! `ILoggingBuilder`, its extension methods and `services.add_logging(...)`.

use crate::LoggerFactory;
use crate::filter::{LogFilter, LoggerFilterOptions, LoggerFilterRule};
use rustnet_extensions_dependency_injection_abstractions::{
    Injectable, ServiceCast, ServiceCollection, ServiceDescriptor, ServiceProviderExt,
};
use rustnet_extensions_logging_abstractions::{ILoggerFactory, ILoggerProvider, LogLevel};
use rustnet_extensions_options::{IOptionsMonitor, OptionsServiceCollectionExtensions};
use rustnet_system::Result;
use std::sync::Arc;

/// `ILoggingBuilder`: configures logging providers and filters. Provider
/// crates add their `add_*` methods as extension traits on it, the way
/// .NET packages add extension methods.
pub trait ILoggingBuilder {
    /// `Services`
    fn services(&mut self) -> &mut ServiceCollection;
}

/// The builder `add_logging` passes to its callback.
pub struct LoggingBuilder<'a> {
    services: &'a mut ServiceCollection,
}

impl<'a> LoggingBuilder<'a> {
    /// A builder over `services`.
    pub fn new(services: &'a mut ServiceCollection) -> Self {
        Self { services }
    }
}

impl ILoggingBuilder for LoggingBuilder<'_> {
    fn services(&mut self) -> &mut ServiceCollection {
        self.services
    }
}

/// `LoggingBuilderExtensions` and `FilterLoggingBuilderExtensions`.
pub trait LoggingBuilderExtensions: ILoggingBuilder {
    /// `SetMinimumLevel(level)`: the level for categories no rule matches.
    fn set_minimum_level(&mut self, level: LogLevel) -> &mut Self {
        self.services().configure::<LoggerFilterOptions>(move |o| o.min_level = level);
        self
    }

    /// `AddProvider(provider)`: adds a provider instance.
    fn add_provider_instance(&mut self, provider: Arc<dyn ILoggerProvider>) -> &mut Self {
        self.services().add_singleton_instance::<dyn ILoggerProvider>(provider);
        self
    }

    /// `services.TryAddEnumerable(ServiceDescriptor.Singleton<ILoggerProvider, TProvider>())`:
    /// adds a provider type once, however often it is requested.
    fn add_provider<P>(&mut self) -> &mut Self
    where
        P: Injectable + ServiceCast<dyn ILoggerProvider>,
    {
        self.services()
            .try_add_enumerable(ServiceDescriptor::singleton::<dyn ILoggerProvider, P>())
            .expect("type descriptors always have an implementation type");
        self
    }

    /// `ClearProviders()`: removes every registered provider.
    fn clear_providers(&mut self) -> &mut Self {
        self.services().remove_all::<dyn ILoggerProvider>();
        self
    }

    /// `AddFilter(rule)`: adds a filter rule.
    fn add_filter_rule(&mut self, rule: LoggerFilterRule) -> &mut Self {
        self.services().configure::<LoggerFilterOptions>(move |o| o.rules.push(rule.clone()));
        self
    }

    /// `AddFilter(category, level)`: the minimum level for categories that
    /// start with `category` (one `*` wildcard allowed), on every provider.
    fn add_filter(&mut self, category: &str, level: LogLevel) -> &mut Self {
        self.add_filter_rule(LoggerFilterRule::new(None::<String>, Some(category), Some(level), None))
    }

    /// `AddFilter(Func<string?, string?, LogLevel, bool>)`: a filter over
    /// provider type name, category and level.
    fn add_filter_fn(
        &mut self,
        filter: impl Fn(Option<&str>, Option<&str>, LogLevel) -> bool + Send + Sync + 'static,
    ) -> &mut Self {
        self.add_filter_rule(LoggerFilterRule::new(None::<String>, None::<String>, None, Some(Arc::new(filter))))
    }

    /// `AddFilter(Func<string?, LogLevel, bool>)`: a filter over category and level.
    fn add_filter_category_fn(
        &mut self,
        filter: impl Fn(Option<&str>, LogLevel) -> bool + Send + Sync + 'static,
    ) -> &mut Self {
        let filter: LogFilter = Arc::new(move |_, category, level| filter(category, level));
        self.add_filter_rule(LoggerFilterRule::new(None::<String>, None::<String>, None, Some(filter)))
    }

    /// `AddFilter(Func<LogLevel, bool>)`: a filter over the level only.
    fn add_filter_level_fn(&mut self, filter: impl Fn(LogLevel) -> bool + Send + Sync + 'static) -> &mut Self {
        let filter: LogFilter = Arc::new(move |_, _, level| filter(level));
        self.add_filter_rule(LoggerFilterRule::new(None::<String>, None::<String>, None, Some(filter)))
    }

    /// `AddFilter(category, Func<LogLevel, bool>)`
    fn add_filter_category_level_fn(
        &mut self,
        category: &str,
        filter: impl Fn(LogLevel) -> bool + Send + Sync + 'static,
    ) -> &mut Self {
        let filter: LogFilter = Arc::new(move |_, _, level| filter(level));
        self.add_filter_rule(LoggerFilterRule::new(None::<String>, Some(category), None, Some(filter)))
    }

    /// `AddFilter<TProvider>(category, level)`: a rule for one provider type.
    fn add_provider_filter<P: ILoggerProvider + ?Sized>(
        &mut self,
        category: Option<&str>,
        level: LogLevel,
    ) -> &mut Self {
        self.add_filter_rule(LoggerFilterRule::new(Some(std::any::type_name::<P>()), category, Some(level), None))
    }

    /// `AddFilter<TProvider>(Func<string?, LogLevel, bool>)`
    fn add_provider_filter_fn<P: ILoggerProvider + ?Sized>(
        &mut self,
        filter: impl Fn(Option<&str>, LogLevel) -> bool + Send + Sync + 'static,
    ) -> &mut Self {
        let filter: LogFilter = Arc::new(move |_, category, level| filter(category, level));
        self.add_filter_rule(LoggerFilterRule::new(
            Some(std::any::type_name::<P>()),
            None::<String>,
            None,
            Some(filter),
        ))
    }

    /// `Services.Configure<LoggerFilterOptions>(...)`: edits the filter
    /// options directly (for example `capture_scopes`).
    fn configure_filter_options(
        &mut self,
        configure: impl Fn(&mut LoggerFilterOptions) + Send + Sync + 'static,
    ) -> &mut Self {
        self.services().configure::<LoggerFilterOptions>(configure);
        self
    }
}

impl<B: ILoggingBuilder + ?Sized> LoggingBuilderExtensions for B {}

/// `LoggingServiceCollectionExtensions`: `services.AddLogging(...)`.
pub trait LoggingServiceCollectionExtensions {
    /// `AddLogging(builder => ...)`: the callback receives the builder and
    /// returns it, so calls chain: `|logging| logging.add_console().add_debug()`.
    /// Registers `ILoggerFactory` (so
    /// `Logger<T>` fields resolve) and runs `configure` to add providers
    /// and filters. Calling it again only adds the new configuration.
    ///
    /// ```
    /// use rustnet_extensions_dependency_injection::*;
    /// use rustnet_extensions_logging::*;
    ///
    /// #[derive(Injectable)]
    /// struct Worker {
    ///     logger: Logger<Worker>,
    /// }
    ///
    /// let mut services = ServiceCollection::new();
    /// services
    ///     .add_logging(|logging| logging.set_minimum_level(LogLevel::Warning).add_filter("noisy", LogLevel::None))
    ///     .add_singleton::<Worker, Worker>();
    /// let provider = services.build_service_provider_with_options(ServiceProviderOptions::STRICT)?;
    /// let worker = provider.get_required_service::<Worker>()?;
    /// assert!(!worker.logger.is_enabled(LogLevel::Information)); // no providers yet
    /// # Ok::<(), rustnet_system::Exception>(())
    /// ```
    fn add_logging(
        &mut self,
        configure: impl for<'b, 'c> FnOnce(&'b mut LoggingBuilder<'c>) -> &'b mut LoggingBuilder<'c>,
    ) -> &mut Self;

    /// `AddLogging()` with no configuration.
    fn add_logging_defaults(&mut self) -> &mut Self {
        self.add_logging(|logging| logging)
    }
}

impl LoggingServiceCollectionExtensions for ServiceCollection {
    fn add_logging(
        &mut self,
        configure: impl for<'b, 'c> FnOnce(&'b mut LoggingBuilder<'c>) -> &'b mut LoggingBuilder<'c>,
    ) -> &mut Self {
        if !self.contains::<LoggerFactory>() {
            self.add_options::<LoggerFilterOptions>();
            // DefaultLoggerLevelConfigureOptions(LogLevel.Information), registered once.
            self.configure::<LoggerFilterOptions>(|o| o.min_level = LogLevel::Information);
            self.try_add_singleton_factory::<LoggerFactory, _>(|services| -> Result<Arc<LoggerFactory>> {
                let providers = services.get_services::<dyn ILoggerProvider>()?;
                let options = services.get_required_service::<dyn IOptionsMonitor<LoggerFilterOptions>>()?;
                Ok(Arc::new(LoggerFactory::with_options_monitor(providers, options)?))
            });
            self.try_add_singleton_factory::<dyn ILoggerFactory, _>(|services| {
                Ok(services.get_required_service::<LoggerFactory>()? as Arc<dyn ILoggerFactory>)
            });
        }
        configure(&mut LoggingBuilder::new(self));
        self
    }
}
