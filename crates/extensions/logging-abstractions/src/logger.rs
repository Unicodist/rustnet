//! `ILogger`, `ILogger<T>`, `ILoggerFactory`, `ILoggerProvider` and the null
//! implementations.

use crate::scope::{ISupportExternalScope, LoggerScope, ScopeState};
use crate::state::{FormattedLogValues, OwnedFormattedLogValues};
use crate::template::{MessageTemplate, ParsedTemplate};
use crate::{EventId, LogLevel, LogState, LogValue};
use rustnet_system::Exception;
use std::fmt;
use std::marker::PhantomData;
use std::sync::Arc;

/// `ILogger`: writes log entries for one category.
///
/// The trait is object-safe and allocation-free to call. Application code
/// usually calls it through the macros ([`log_information!`](crate::log_information)
/// and friends), which parse the message template at compile time and skip
/// all work, including evaluating the arguments, when the level is
/// disabled.
pub trait ILogger: Send + Sync {
    /// `Log<TState>(logLevel, eventId, state, exception, formatter)`: writes
    /// an entry. `state` formats to the message (it is the `formatter`) and
    /// carries the structured properties.
    fn log(&self, log_level: LogLevel, event_id: EventId, state: &dyn LogState, exception: Option<&Exception>);

    /// `IsEnabled(logLevel)`
    fn is_enabled(&self, log_level: LogLevel) -> bool;

    /// `BeginScope<TState>(state)`: begins a scope that providers attach to
    /// every entry written on this thread until the guard drops.
    fn begin_scope(&self, state: ScopeState) -> LoggerScope;
}

impl<T: ILogger + ?Sized> ILogger for &T {
    #[inline]
    fn log(&self, log_level: LogLevel, event_id: EventId, state: &dyn LogState, exception: Option<&Exception>) {
        (**self).log(log_level, event_id, state, exception)
    }
    #[inline]
    fn is_enabled(&self, log_level: LogLevel) -> bool {
        (**self).is_enabled(log_level)
    }
    #[inline]
    fn begin_scope(&self, state: ScopeState) -> LoggerScope {
        (**self).begin_scope(state)
    }
}

impl<T: ILogger + ?Sized> ILogger for Arc<T> {
    #[inline]
    fn log(&self, log_level: LogLevel, event_id: EventId, state: &dyn LogState, exception: Option<&Exception>) {
        (**self).log(log_level, event_id, state, exception)
    }
    #[inline]
    fn is_enabled(&self, log_level: LogLevel) -> bool {
        (**self).is_enabled(log_level)
    }
    #[inline]
    fn begin_scope(&self, state: ScopeState) -> LoggerScope {
        (**self).begin_scope(state)
    }
}

impl<T: ILogger + ?Sized> ILogger for Box<T> {
    #[inline]
    fn log(&self, log_level: LogLevel, event_id: EventId, state: &dyn LogState, exception: Option<&Exception>) {
        (**self).log(log_level, event_id, state, exception)
    }
    #[inline]
    fn is_enabled(&self, log_level: LogLevel) -> bool {
        (**self).is_enabled(log_level)
    }
    #[inline]
    fn begin_scope(&self, state: ScopeState) -> LoggerScope {
        (**self).begin_scope(state)
    }
}

/// `LoggerExtensions`: the `LogInformation(message, args)` family as
/// methods, for templates only known at run time. Templates are parsed once
/// and cached. Prefer the macros, which check templates at compile time and
/// do nothing at all for disabled levels.
///
/// ```
/// use rustnet_extensions_logging_abstractions::*;
/// let logger = NullLogger::instance();
/// logger.log_information("Processed {Count} items", &[LogValue::I32(3)]);
/// logger.log_error_exception(&rustnet_system::Exception::new("boom"), "Failed", &[]);
/// ```
pub trait LoggerExtensions: ILogger {
    /// `Log(logLevel, eventId, exception, message, args)`
    fn log_message(
        &self,
        log_level: LogLevel,
        event_id: EventId,
        exception: Option<&Exception>,
        message: &str,
        args: &[LogValue<'_>],
    ) {
        if !self.is_enabled(log_level) {
            return;
        }
        if args.is_empty() {
            // No arguments: .NET writes the template verbatim, no parse needed.
            self.log(
                log_level,
                event_id,
                &FormattedLogValues::new(MessageTemplate::from_parts(message, &[], &[]), &[]),
                exception,
            );
        } else {
            let template = ParsedTemplate::cached(message);
            self.log(log_level, event_id, &FormattedLogValues::new(template.as_template(), args), exception);
        }
    }

    /// `BeginScope(messageFormat, args)`
    fn begin_scope_message(&self, message: &str, args: &[LogValue<'_>]) -> LoggerScope {
        self.begin_scope(Arc::new(OwnedFormattedLogValues::parse(message, args)))
    }
}

impl<L: ILogger + ?Sized> LoggerExtensions for L {}

macro_rules! level_methods {
    ($($level:ident: $plain:ident, $event:ident, $exception:ident, $event_exception:ident);* $(;)?) => {
        /// The per-level `LoggerExtensions` methods (`LogInformation`, ...).
        pub trait LoggerLevelExtensions: LoggerExtensions {
            $(
                #[doc = concat!("`Log", stringify!($level), "(message, args)`")]
                fn $plain(&self, message: &str, args: &[LogValue<'_>]) {
                    self.log_message(LogLevel::$level, EventId::default(), None, message, args)
                }
                #[doc = concat!("`Log", stringify!($level), "(eventId, message, args)`")]
                fn $event(&self, event_id: EventId, message: &str, args: &[LogValue<'_>]) {
                    self.log_message(LogLevel::$level, event_id, None, message, args)
                }
                #[doc = concat!("`Log", stringify!($level), "(exception, message, args)`")]
                fn $exception(&self, exception: &Exception, message: &str, args: &[LogValue<'_>]) {
                    self.log_message(LogLevel::$level, EventId::default(), Some(exception), message, args)
                }
                #[doc = concat!("`Log", stringify!($level), "(eventId, exception, message, args)`")]
                fn $event_exception(&self, event_id: EventId, exception: &Exception, message: &str, args: &[LogValue<'_>]) {
                    self.log_message(LogLevel::$level, event_id, Some(exception), message, args)
                }
            )*
        }
    };
}

level_methods! {
    Trace: log_trace, log_trace_event, log_trace_exception, log_trace_event_exception;
    Debug: log_debug, log_debug_event, log_debug_exception, log_debug_event_exception;
    Information: log_information, log_information_event, log_information_exception, log_information_event_exception;
    Warning: log_warning, log_warning_event, log_warning_exception, log_warning_event_exception;
    Error: log_error, log_error_event, log_error_exception, log_error_event_exception;
    Critical: log_critical, log_critical_event, log_critical_exception, log_critical_event_exception;
}

impl<L: LoggerExtensions + ?Sized> LoggerLevelExtensions for L {}

/// `ILoggerProvider`: creates the loggers of one output (console, debug,
/// a file, ...). Providers are disposed by dropping them.
pub trait ILoggerProvider: Send + Sync {
    /// `CreateLogger(categoryName)`
    fn create_logger(&self, category_name: &str) -> Arc<dyn ILogger>;

    /// The provider's full type name, which filter rules match against
    /// (`Type.FullName` in .NET).
    fn provider_type_name(&self) -> &'static str {
        std::any::type_name::<Self>()
    }

    /// `[ProviderAlias("Console")]`: the short name filter rules and
    /// configuration may use instead of the type name.
    fn alias(&self) -> Option<&'static str> {
        None
    }

    /// The provider as `ISupportExternalScope`, if it reads scopes from the
    /// factory's shared scope provider.
    fn as_support_external_scope(&self) -> Option<&dyn ISupportExternalScope> {
        None
    }
}

/// `[ProviderAlias("...")]`: the short name a logger provider's filter
/// rules and configuration section use (`Logging:Console:...`). Implement it
/// for providers whose options come from configuration (see
/// `rustnet-extensions-logging-configuration`); keep
/// [`ILoggerProvider::alias`] returning the same value.
pub trait ProviderAlias: 'static {
    /// The alias, such as `"Console"`. `None` when the provider has none.
    const ALIAS: Option<&'static str>;

    /// The provider's type name, which configuration also matches when it
    /// is a single key. Defaults to [`std::any::type_name`].
    fn provider_type_name() -> &'static str {
        std::any::type_name::<Self>()
    }
}

/// `ILoggerFactory`: creates loggers and owns the providers.
pub trait ILoggerFactory: Send + Sync {
    /// `CreateLogger(categoryName)`: loggers are cached by category.
    fn create_logger(&self, category_name: &str) -> Arc<dyn ILogger>;

    /// `AddProvider(provider)`
    fn add_provider(&self, provider: Arc<dyn ILoggerProvider>);
}

/// `LoggerFactoryExtensions.CreateLogger<T>()` and `CreateLogger(Type)`.
pub trait LoggerFactoryExtensions: ILoggerFactory {
    /// `CreateLogger<T>()`: a typed logger whose category is `T`'s name.
    fn create_logger_of<T: ?Sized>(&self) -> Logger<T> {
        Logger::new(self)
    }
}

impl<F: ILoggerFactory + ?Sized> LoggerFactoryExtensions for F {}

/// The category name .NET derives for `ILogger<T>`: the type's full name
/// without generic arguments (`my_app::orders::OrderService`).
pub fn category_name_of<T: ?Sized>() -> &'static str {
    let name = std::any::type_name::<T>();
    match name.find('<') {
        Some(i) => &name[..i],
        None => name,
    }
}

/// `Logger<T>` / `ILogger<T>`: a logger whose category is the type `T`,
/// for dependency injection:
///
/// ```
/// use rustnet_extensions_dependency_injection::*;
/// use rustnet_extensions_logging_abstractions::*;
///
/// #[derive(Injectable)]
/// struct OrderService {
///     logger: Logger<OrderService>,
/// }
///
/// impl OrderService {
///     fn place(&self, id: u32) {
///         log_information!(self.logger, "Placed order {OrderId}", id);
///     }
/// }
///
/// let mut services = ServiceCollection::new();
/// services
///     .add_singleton_instance::<dyn ILoggerFactory>(std::sync::Arc::new(NullLoggerFactory))
///     .add_singleton::<OrderService, OrderService>();
/// let provider = services.build_service_provider()?;
/// provider.get_required_service::<OrderService>()?.place(7);
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
///
/// Cloning is one reference-count increment.
pub struct Logger<T: ?Sized> {
    logger: Arc<dyn ILogger>,
    _category: PhantomData<fn() -> *const T>,
}

impl<T: ?Sized> Logger<T> {
    /// `new Logger<T>(factory)`
    pub fn new<F: ILoggerFactory + ?Sized>(factory: &F) -> Self {
        Self { logger: factory.create_logger(category_name_of::<T>()), _category: PhantomData }
    }

    /// Wraps an existing logger (its category is whatever it was created with).
    pub fn from_logger(logger: Arc<dyn ILogger>) -> Self {
        Self { logger, _category: PhantomData }
    }

    /// The category name, `T`'s full name.
    pub fn category_name() -> &'static str {
        category_name_of::<T>()
    }

    /// The underlying logger.
    pub fn as_logger(&self) -> &Arc<dyn ILogger> {
        &self.logger
    }
}

impl<T: ?Sized> Clone for Logger<T> {
    fn clone(&self) -> Self {
        Self { logger: self.logger.clone(), _category: PhantomData }
    }
}

impl<T: ?Sized> fmt::Debug for Logger<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Logger").field("category", &category_name_of::<T>()).finish()
    }
}

impl<T: ?Sized> ILogger for Logger<T> {
    #[inline]
    fn log(&self, log_level: LogLevel, event_id: EventId, state: &dyn LogState, exception: Option<&Exception>) {
        self.logger.log(log_level, event_id, state, exception)
    }
    #[inline]
    fn is_enabled(&self, log_level: LogLevel) -> bool {
        self.logger.is_enabled(log_level)
    }
    #[inline]
    fn begin_scope(&self, state: ScopeState) -> LoggerScope {
        self.logger.begin_scope(state)
    }
}

#[cfg(feature = "dependency-injection")]
mod injection {
    use super::*;
    use rustnet_extensions_dependency_injection_abstractions::{
        Dependency, DependencyKind, FromServiceProvider, IServiceProvider, ServiceProviderExt,
    };

    /// `ILogger<T>` is registered as an open generic in .NET; here a
    /// `Logger<T>` field resolves `ILoggerFactory` and asks it for `T`'s
    /// category, so `add_logging` is all that needs registering.
    impl<T: ?Sized + 'static> FromServiceProvider for Logger<T> {
        fn from_service_provider(services: &dyn IServiceProvider) -> rustnet_system::Result<Self> {
            Ok(Logger::new(&*services.get_required_service::<dyn ILoggerFactory>()?))
        }

        fn dependencies() -> Vec<Dependency> {
            vec![Dependency::of::<dyn ILoggerFactory>(DependencyKind::Required, None)]
        }
    }
}

/// `NullLogger`: a logger that writes nothing and is never enabled.
#[derive(Debug, Clone, Copy, Default)]
pub struct NullLogger;

impl NullLogger {
    /// `NullLogger.Instance`
    pub fn instance() -> Arc<dyn ILogger> {
        static INSTANCE: std::sync::OnceLock<Arc<dyn ILogger>> = std::sync::OnceLock::new();
        INSTANCE.get_or_init(|| Arc::new(NullLogger)).clone()
    }
}

impl ILogger for NullLogger {
    fn log(&self, _: LogLevel, _: EventId, _: &dyn LogState, _: Option<&Exception>) {}
    #[inline]
    fn is_enabled(&self, _: LogLevel) -> bool {
        false
    }
    fn begin_scope(&self, _: ScopeState) -> LoggerScope {
        LoggerScope::none()
    }
}

/// `NullLoggerFactory`: creates [`NullLogger`]s and ignores providers.
#[derive(Debug, Clone, Copy, Default)]
pub struct NullLoggerFactory;

impl ILoggerFactory for NullLoggerFactory {
    fn create_logger(&self, _: &str) -> Arc<dyn ILogger> {
        NullLogger::instance()
    }
    fn add_provider(&self, _: Arc<dyn ILoggerProvider>) {}
}

/// `NullLoggerProvider`: creates [`NullLogger`]s.
#[derive(Debug, Clone, Copy, Default)]
pub struct NullLoggerProvider;

impl ILoggerProvider for NullLoggerProvider {
    fn create_logger(&self, _: &str) -> Arc<dyn ILogger> {
        NullLogger::instance()
    }
}

/// `LogEntry<TState>`: everything a formatter needs to write one entry.
#[derive(Clone, Copy)]
pub struct LogEntry<'a> {
    /// `LogLevel`
    pub log_level: LogLevel,
    /// `Category`
    pub category: &'a str,
    /// `EventId`
    pub event_id: EventId,
    /// `State`
    pub state: &'a dyn LogState,
    /// `Exception`
    pub exception: Option<&'a Exception>,
}

impl fmt::Debug for LogEntry<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LogEntry")
            .field("log_level", &self.log_level)
            .field("category", &self.category)
            .field("event_id", &self.event_id)
            .field("message", &self.state.to_string())
            .field("exception", &self.exception)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    mod inner {
        pub struct Generic<T>(T);
    }

    #[test]
    fn category_names_strip_generic_arguments() {
        assert_eq!(category_name_of::<inner::Generic<u8>>(), concat!(module_path!(), "::inner::Generic"));
        assert_eq!(
            Logger::<NullLogger>::category_name(),
            "rustnet_extensions_logging_abstractions::logger::NullLogger"
        );
    }

    #[test]
    fn null_logger_is_disabled() {
        let logger = NullLogger::instance();
        assert!(!logger.is_enabled(LogLevel::Critical));
        assert!(logger.begin_scope_message("x", &[]).is_none());
        assert!(!NullLoggerFactory.create_logger("a").is_enabled(LogLevel::Trace));
    }
}
