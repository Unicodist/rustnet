//! The logger `LoggerFactory` hands out: fans entries out to every
//! provider's logger, applying the filter rules.

use crate::filter::{LogFilter, LoggerFilterOptions, select};
use arc_swap::ArcSwap;
use rustnet_extensions_logging_abstractions::{
    EventId, IExternalScopeProvider, ILogger, LogLevel, LogState, LoggerScope, ScopeState,
};
use rustnet_system::Exception;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

/// One provider's logger for a category, as created (filters not applied).
#[derive(Clone)]
pub(crate) struct ProviderLogger {
    pub logger: Arc<dyn ILogger>,
    pub provider_type_name: &'static str,
    pub alias: Option<&'static str>,
    pub external_scope: bool,
}

struct MessageLogger {
    logger: Arc<dyn ILogger>,
    provider_type_name: &'static str,
    min_level: Option<LogLevel>,
    filter: Option<LogFilter>,
}

impl MessageLogger {
    #[inline]
    fn is_enabled(&self, level: LogLevel, category: &str) -> bool {
        if self.min_level.is_some_and(|min| level < min) {
            return false;
        }
        match &self.filter {
            Some(filter) => filter(Some(self.provider_type_name), Some(category), level),
            None => true,
        }
    }
}

enum ScopeLogger {
    Provider(Arc<dyn ILogger>),
    External(Arc<dyn IExternalScopeProvider>),
}

/// The filtered view, swapped atomically when providers or filters change.
struct Snapshot {
    message_loggers: Box<[MessageLogger]>,
    scope_loggers: Option<Box<[ScopeLogger]>>,
}

/// `Microsoft.Extensions.Logging.Logger`: the logger for one category.
pub(crate) struct AggregateLogger {
    category: Box<str>,
    /// The lowest level any provider may accept (`LogLevel::None as u8`
    /// when none will): a single atomic load rejects disabled levels.
    min_level: AtomicU8,
    snapshot: ArcSwap<Snapshot>,
    /// The per-provider loggers, kept to rebuild the snapshot.
    pub(crate) providers: std::sync::Mutex<Vec<ProviderLogger>>,
}

impl AggregateLogger {
    pub(crate) fn new(
        category: &str,
        providers: Vec<ProviderLogger>,
        options: &LoggerFilterOptions,
        scope_provider: Option<&Arc<dyn IExternalScopeProvider>>,
    ) -> Self {
        let (snapshot, min) = build_snapshot(category, &providers, options, scope_provider);
        Self {
            category: category.into(),
            min_level: AtomicU8::new(min as u8),
            snapshot: ArcSwap::from_pointee(snapshot),
            providers: std::sync::Mutex::new(providers),
        }
    }

    /// Re-applies filters (after a filter change or a new provider).
    pub(crate) fn refresh(
        &self,
        options: &LoggerFilterOptions,
        scope_provider: Option<&Arc<dyn IExternalScopeProvider>>,
    ) {
        let providers = self.providers.lock().unwrap_or_else(|e| e.into_inner());
        let (snapshot, min) = build_snapshot(&self.category, &providers, options, scope_provider);
        self.snapshot.store(Arc::new(snapshot));
        self.min_level.store(min as u8, Ordering::Release);
    }
}

fn build_snapshot(
    category: &str,
    providers: &[ProviderLogger],
    options: &LoggerFilterOptions,
    scope_provider: Option<&Arc<dyn IExternalScopeProvider>>,
) -> (Snapshot, LogLevel) {
    let mut message_loggers = Vec::with_capacity(providers.len());
    let mut scope_loggers = options.capture_scopes.then(Vec::new);
    let mut min = LogLevel::None;
    for p in providers {
        let (min_level, filter) = select(options, p.provider_type_name, p.alias, category);
        if min_level.is_some_and(|l| l > LogLevel::Critical) {
            continue;
        }
        let lowest = if filter.is_some() { LogLevel::Trace } else { min_level.unwrap_or(LogLevel::Trace) };
        min = min.min(lowest);
        message_loggers.push(MessageLogger {
            logger: p.logger.clone(),
            provider_type_name: p.provider_type_name,
            min_level,
            filter,
        });
        if let Some(scopes) = scope_loggers.as_mut().filter(|_| !p.external_scope) {
            scopes.push(ScopeLogger::Provider(p.logger.clone()));
        }
    }
    if let (Some(scopes), Some(external)) = (scope_loggers.as_mut(), scope_provider) {
        scopes.push(ScopeLogger::External(external.clone()));
    }
    let snapshot = Snapshot {
        message_loggers: message_loggers.into_boxed_slice(),
        scope_loggers: scope_loggers.map(Vec::into_boxed_slice),
    };
    (snapshot, min)
}

impl ILogger for AggregateLogger {
    fn log(&self, log_level: LogLevel, event_id: EventId, state: &dyn LogState, exception: Option<&Exception>) {
        if (log_level as u8) < self.min_level.load(Ordering::Acquire) || log_level == LogLevel::None {
            return;
        }
        let snapshot = self.snapshot.load();
        for logger in snapshot.message_loggers.iter() {
            if logger.is_enabled(log_level, &self.category) {
                logger.logger.log(log_level, event_id, state, exception);
            }
        }
    }

    #[inline]
    fn is_enabled(&self, log_level: LogLevel) -> bool {
        if (log_level as u8) < self.min_level.load(Ordering::Acquire) || log_level == LogLevel::None {
            return false;
        }
        let snapshot = self.snapshot.load();
        snapshot
            .message_loggers
            .iter()
            .any(|l| l.is_enabled(log_level, &self.category) && l.logger.is_enabled(log_level))
    }

    fn begin_scope(&self, state: ScopeState) -> LoggerScope {
        let snapshot = self.snapshot.load();
        let Some(scopes) = snapshot.scope_loggers.as_deref() else { return LoggerScope::none() };
        let begin = |s: &ScopeLogger| match s {
            ScopeLogger::Provider(l) => l.begin_scope(state.clone()),
            ScopeLogger::External(p) => p.push(state.clone()),
        };
        match scopes {
            [] => LoggerScope::none(),
            [one] => begin(one),
            many => LoggerScope::combine(many.iter().map(begin).collect()),
        }
    }
}
