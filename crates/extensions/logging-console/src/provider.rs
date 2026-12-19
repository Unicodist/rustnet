//! `ConsoleLoggerProvider` and `ConsoleLogger`.

use crate::formatter::{ConsoleFormatter, ConsoleFormatterNames};
use crate::json::JsonConsoleFormatter;
use crate::options::{
    ConsoleFormatterOptions, ConsoleLoggerOptions, JsonConsoleFormatterOptions, OptionsSource,
    SimpleConsoleFormatterOptions,
};
use crate::processor::{Output, Processor};
use crate::simple::SimpleConsoleFormatter;
use crate::systemd::SystemdConsoleFormatter;
use arc_swap::{ArcSwap, ArcSwapOption};
use rustnet_extensions_dependency_injection_abstractions::{
    Dependency, DependencyKind, IServiceProvider, Injectable, ServiceProviderExt, implements,
};
use rustnet_extensions_logging::{
    EventId, IExternalScopeProvider, ILogger, ILoggerProvider, ISupportExternalScope, LogEntry, LogLevel, LogState,
    LoggerScope, ProviderAlias, ScopeState,
};
use rustnet_extensions_options::IOptionsMonitor;
use rustnet_system::{Exception, Result};
use std::io::Write;
use std::sync::Arc;

struct ScopeProviderHolder(Arc<dyn IExternalScopeProvider>);

/// The formatter chosen for a given options instance.
struct Selection {
    options: Arc<ConsoleLoggerOptions>,
    formatter: Arc<dyn ConsoleFormatter>,
}

struct Shared {
    processor: Processor,
    options: OptionsSource<ConsoleLoggerOptions>,
    formatters: Vec<Arc<dyn ConsoleFormatter>>,
    selection: ArcSwap<Selection>,
    scope_provider: ArcSwapOption<ScopeProviderHolder>,
}

impl Shared {
    fn select(formatters: &[Arc<dyn ConsoleFormatter>], options: Arc<ConsoleLoggerOptions>) -> Selection {
        let by_name = |name: &str| formatters.iter().find(|f| f.name().eq_ignore_ascii_case(name)).cloned();
        let formatter = options
            .formatter_name
            .as_deref()
            .and_then(by_name)
            .or_else(|| by_name(ConsoleFormatterNames::SIMPLE))
            .expect("a simple formatter is always registered");
        Selection { options, formatter }
    }

    /// The selection for the current options, recomputed after a reload.
    fn selection(&self) -> arc_swap::Guard<Arc<Selection>> {
        let current = self.selection.load();
        let options = self.options.get();
        if Arc::ptr_eq(&current.options, &options) {
            return current;
        }
        self.selection.store(Arc::new(Self::select(&self.formatters, Arc::clone(&options))));
        self.selection.load()
    }
}

/// `ConsoleLoggerProvider` (alias `Console`): writes entries to stdout and
/// stderr through a background thread, formatted by the selected
/// [`ConsoleFormatter`]. Dropping the provider writes everything queued.
pub struct ConsoleLoggerProvider {
    shared: Arc<Shared>,
}

implements!(ConsoleLoggerProvider: dyn ILoggerProvider);

impl ConsoleLoggerProvider {
    /// A provider writing to the process's stdout and stderr.
    pub fn new(options: OptionsSource<ConsoleLoggerOptions>, formatters: Vec<Arc<dyn ConsoleFormatter>>) -> Self {
        Self::with_output(options, formatters, Box::new(std::io::stdout()), Box::new(std::io::stderr()))
    }

    /// A provider writing to the given streams instead of the console (for
    /// tests, or to tee console output elsewhere). Colors follow the simple
    /// formatter's `color_behavior`.
    pub fn with_output(
        options: OptionsSource<ConsoleLoggerOptions>,
        mut formatters: Vec<Arc<dyn ConsoleFormatter>>,
        stdout: Box<dyn Write + Send>,
        stderr: Box<dyn Write + Send>,
    ) -> Self {
        if !formatters.iter().any(|f| f.name().eq_ignore_ascii_case(ConsoleFormatterNames::SIMPLE)) {
            formatters.push(Arc::new(SimpleConsoleFormatter::new(OptionsSource::fixed(Default::default()))));
        }
        let current = options.get_full();
        let processor = Processor::new(Output::new(stdout, stderr), current.max_queue_length);
        let selection = ArcSwap::from_pointee(Shared::select(&formatters, current));
        Self {
            shared: Arc::new(Shared {
                processor,
                options,
                formatters,
                selection,
                scope_provider: ArcSwapOption::empty(),
            }),
        }
    }

    /// The built-in formatters (`simple`, `systemd`, `json`) with default options.
    pub fn default_formatters() -> Vec<Arc<dyn ConsoleFormatter>> {
        vec![
            Arc::new(SimpleConsoleFormatter::new(OptionsSource::fixed(SimpleConsoleFormatterOptions::default()))),
            Arc::new(SystemdConsoleFormatter::new(OptionsSource::fixed(ConsoleFormatterOptions::default()))),
            Arc::new(JsonConsoleFormatter::new(OptionsSource::fixed(JsonConsoleFormatterOptions::default()))),
        ]
    }
}

impl Default for ConsoleLoggerProvider {
    /// Default options and the built-in formatters.
    fn default() -> Self {
        Self::new(OptionsSource::fixed(ConsoleLoggerOptions::default()), Self::default_formatters())
    }
}

impl Drop for ConsoleLoggerProvider {
    fn drop(&mut self) {
        self.shared.processor.shutdown();
    }
}

impl std::fmt::Debug for ConsoleLoggerProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConsoleLoggerProvider").field("options", &*self.shared.options.get()).finish()
    }
}

/// Resolved by `add_console()`: options from `IOptionsMonitor<ConsoleLoggerOptions>`
/// and every registered `dyn ConsoleFormatter`.
impl Injectable for ConsoleLoggerProvider {
    fn create(services: &dyn IServiceProvider) -> Result<Self> {
        let options = services.get_required_service::<dyn IOptionsMonitor<ConsoleLoggerOptions>>()?;
        let formatters = services.get_services::<dyn ConsoleFormatter>()?;
        Ok(Self::new(OptionsSource::monitor(&*options)?, formatters))
    }

    fn dependencies() -> Vec<Dependency> {
        vec![
            Dependency::of::<dyn IOptionsMonitor<ConsoleLoggerOptions>>(DependencyKind::Required, None),
            Dependency::of::<dyn ConsoleFormatter>(DependencyKind::All, None),
        ]
    }
}

impl ProviderAlias for ConsoleLoggerProvider {
    const ALIAS: Option<&'static str> = Some("Console");
}

impl ILoggerProvider for ConsoleLoggerProvider {
    fn create_logger(&self, category_name: &str) -> Arc<dyn ILogger> {
        Arc::new(ConsoleLogger { category: category_name.into(), shared: self.shared.clone() })
    }

    fn alias(&self) -> Option<&'static str> {
        <Self as ProviderAlias>::ALIAS
    }

    fn as_support_external_scope(&self) -> Option<&dyn ISupportExternalScope> {
        Some(self)
    }
}

impl ISupportExternalScope for ConsoleLoggerProvider {
    fn set_scope_provider(&self, scope_provider: Arc<dyn IExternalScopeProvider>) {
        self.shared.scope_provider.store(Some(Arc::new(ScopeProviderHolder(scope_provider))));
    }
}

/// `ConsoleLogger`
struct ConsoleLogger {
    category: Box<str>,
    shared: Arc<Shared>,
}

impl ILogger for ConsoleLogger {
    fn log(&self, log_level: LogLevel, event_id: EventId, state: &dyn LogState, exception: Option<&Exception>) {
        if !self.is_enabled(log_level) {
            return;
        }
        let selection = self.shared.selection();
        let scopes = self.shared.scope_provider.load();
        let entry = LogEntry { log_level, category: &self.category, event_id, state, exception };
        let mut text = String::with_capacity(128);
        selection.formatter.write(&entry, scopes.as_ref().map(|s| &*s.0), &mut text);
        if text.is_empty() {
            return;
        }
        let options = &selection.options;
        self.shared.processor.enqueue(
            text,
            log_level >= options.log_to_standard_error_threshold,
            options.queue_full_mode,
        );
    }

    #[inline]
    fn is_enabled(&self, log_level: LogLevel) -> bool {
        log_level != LogLevel::None
    }

    fn begin_scope(&self, state: ScopeState) -> LoggerScope {
        match &*self.shared.scope_provider.load() {
            Some(scopes) => scopes.0.push(state),
            None => LoggerScope::none(),
        }
    }
}
