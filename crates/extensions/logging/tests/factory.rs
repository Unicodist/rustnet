//! LoggerFactory, filters, scopes and add_logging against recording providers.

use rustnet_extensions_dependency_injection::*;
use rustnet_extensions_logging::*;
use rustnet_extensions_options::IOptionsChangeTokenSource;
use rustnet_extensions_options::primitives::{IChangeToken, TriggerChangeToken};
use rustnet_system::{Exception, Result};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

type Lines = Arc<Mutex<Vec<String>>>;

/// Records `provider|category|level|message|scopes`.
struct Recording {
    name: &'static str,
    lines: Lines,
    external: OnceLock<Arc<dyn IExternalScopeProvider>>,
    use_external: bool,
}

impl Recording {
    fn new(name: &'static str, use_external: bool) -> (Arc<Self>, Lines) {
        let lines = Lines::default();
        (Arc::new(Self { name, lines: lines.clone(), external: OnceLock::new(), use_external }), lines)
    }
}

struct RecordingLogger {
    name: &'static str,
    category: String,
    lines: Lines,
    provider: Arc<Recording>,
    own_scopes: LoggerExternalScopeProvider,
}

impl ILogger for RecordingLogger {
    fn log(&self, level: LogLevel, _: EventId, state: &dyn LogState, _: Option<&Exception>) {
        let mut scopes = Vec::new();
        let mut collect = |s: &(dyn LogState + Send + Sync)| scopes.push(s.to_string());
        match self.provider.external.get() {
            Some(external) => external.for_each_scope(&mut collect),
            None => self.own_scopes.for_each_scope(&mut collect),
        }
        self.lines.lock().unwrap().push(format!(
            "{}|{}|{}|{}|{}",
            self.name,
            self.category,
            level,
            state,
            scopes.join(">")
        ));
    }
    fn is_enabled(&self, _: LogLevel) -> bool {
        true
    }
    fn begin_scope(&self, state: ScopeState) -> LoggerScope {
        self.own_scopes.push(state)
    }
}

struct ProviderHandle(Arc<Recording>);

impl ILoggerProvider for ProviderHandle {
    fn create_logger(&self, category: &str) -> Arc<dyn ILogger> {
        Arc::new(RecordingLogger {
            name: self.0.name,
            category: category.into(),
            lines: self.0.lines.clone(),
            provider: self.0.clone(),
            own_scopes: LoggerExternalScopeProvider::new(),
        })
    }
    fn provider_type_name(&self) -> &'static str {
        self.0.name
    }
    fn alias(&self) -> Option<&'static str> {
        Some(if self.0.use_external { "External" } else { "Own" })
    }
    fn as_support_external_scope(&self) -> Option<&dyn ISupportExternalScope> {
        if self.0.use_external { Some(self) } else { None }
    }
}

impl ISupportExternalScope for ProviderHandle {
    fn set_scope_provider(&self, scope_provider: Arc<dyn IExternalScopeProvider>) {
        let _ = self.0.external.set(scope_provider);
    }
}

fn take(lines: &Lines) -> Vec<String> {
    std::mem::take(&mut lines.lock().unwrap())
}

#[test]
fn fans_out_to_providers_with_per_provider_rules() -> Result<()> {
    let (a, a_lines) = Recording::new("A", false);
    let (b, b_lines) = Recording::new("B", true);
    let options = LoggerFilterOptions {
        min_level: LogLevel::Information,
        rules: vec![
            LoggerFilterRule::new(Some("External"), Some("Noisy"), Some(LogLevel::Error), None),
            LoggerFilterRule::new(None::<String>, Some("Quiet"), Some(LogLevel::None), None),
        ],
        ..Default::default()
    };
    let factory = LoggerFactory::with_providers(
        [Arc::new(ProviderHandle(a)) as Arc<dyn ILoggerProvider>, Arc::new(ProviderHandle(b))],
        options,
    )?;
    let noisy = factory.create_logger("Noisy.Thing");
    assert!(Arc::ptr_eq(&noisy, &factory.create_logger("Noisy.Thing")), "cached per category");
    log_debug!(noisy, "dropped");
    log_information!(noisy, "info {N}", 1);
    log_error!(noisy, "error");
    let quiet = factory.create_logger("Quiet");
    assert!(!quiet.is_enabled(LogLevel::Critical));
    log_critical!(quiet, "never");
    assert_eq!(take(&a_lines), ["A|Noisy.Thing|Information|info 1|", "A|Noisy.Thing|Error|error|"]);
    assert_eq!(take(&b_lines), ["B|Noisy.Thing|Error|error|"]);
    Ok(())
}

#[test]
fn scopes_reach_own_and_external_scope_providers() -> Result<()> {
    let (a, a_lines) = Recording::new("A", false);
    let (b, b_lines) = Recording::new("B", true);
    let factory = LoggerFactory::new();
    factory.add_provider(Arc::new(ProviderHandle(a)));
    factory.add_provider(Arc::new(ProviderHandle(b)));
    let logger = factory.create_logger("C");
    {
        let _outer = begin_scope!(logger, "Request {Id}", 7);
        let _inner = begin_scope!(logger, "User {Name}", "ann");
        log_information!(logger, "hi");
    }
    log_information!(logger, "after");
    assert_eq!(take(&a_lines), ["A|C|Information|hi|Request 7>User ann", "A|C|Information|after|"]);
    assert_eq!(take(&b_lines), ["B|C|Information|hi|Request 7>User ann", "B|C|Information|after|"]);

    // capture_scopes = false turns scopes off.
    let (c, c_lines) = Recording::new("C", true);
    let options = LoggerFilterOptions { capture_scopes: false, ..Default::default() };
    let factory = LoggerFactory::with_providers([Arc::new(ProviderHandle(c)) as Arc<dyn ILoggerProvider>], options)?;
    let logger = factory.create_logger("C");
    let _s = begin_scope!(logger, "ignored");
    log_information!(logger, "x");
    assert_eq!(take(&c_lines), ["C|C|Information|x|"]);
    Ok(())
}

#[test]
fn providers_added_later_reach_existing_loggers() {
    let factory = LoggerFactory::new();
    let logger = factory.create_logger("Early");
    assert!(!logger.is_enabled(LogLevel::Critical), "no providers");
    let (a, lines) = Recording::new("A", false);
    factory.add_provider(Arc::new(ProviderHandle(a)));
    assert!(logger.is_enabled(LogLevel::Trace), "new LoggerFactory() has min level Trace");
    log_trace!(logger, "now");
    assert_eq!(take(&lines), ["A|Early|Trace|now|"]);
}

#[test]
fn invalid_rules_fail_construction() {
    let options = LoggerFilterOptions {
        rules: vec![LoggerFilterRule::new(None::<String>, Some("a*b*"), Some(LogLevel::Debug), None)],
        ..Default::default()
    };
    let err = LoggerFactory::with_providers([], options).err().unwrap();
    assert!(err.to_string().contains("Only one wildcard"), "{err}");
}

#[test]
fn filter_functions() -> Result<()> {
    let (a, lines) = Recording::new("A", false);
    let factory = LoggerFactory::create(|logging| {
        logging.add_provider_instance(Arc::new(ProviderHandle(a))).set_minimum_level(LogLevel::Trace).add_filter_fn(
            |provider, category, level| provider == Some("A") && category != Some("Hidden") && level != LogLevel::Debug,
        )
    })?;
    let shown = factory.create_logger("Shown");
    let hidden = factory.create_logger("Hidden");
    log_debug!(shown, "no");
    log_trace!(shown, "yes");
    log_error!(hidden, "no");
    assert_eq!(take(&lines), ["A|Shown|Trace|yes|"]);
    Ok(())
}

#[derive(Injectable)]
struct OrderService {
    logger: Logger<OrderService>,
}

#[test]
fn add_logging_registers_the_factory_and_typed_loggers() -> Result<()> {
    let (a, lines) = Recording::new("A", false);
    let mut services = ServiceCollection::new();
    services
        .add_logging(|logging| {
            logging.add_provider_instance(Arc::new(ProviderHandle(a))).add_filter("noisy", LogLevel::None)
        })
        .add_logging(|logging| logging.add_filter("factory::", LogLevel::Warning))
        .add_singleton::<OrderService, OrderService>();
    let provider = services.build_service_provider_with_options(ServiceProviderOptions::STRICT)?;
    let service = provider.get_required_service::<OrderService>()?;
    assert_eq!(Logger::<OrderService>::category_name(), "factory::OrderService");
    log_information!(service.logger, "dropped by the factory:: rule");
    log_warning!(service.logger, "kept");
    let factory = provider.get_required_service::<dyn ILoggerFactory>()?;
    log_debug!(factory.create_logger("Other"), "below the default Information");
    log_information!(factory.create_logger("Other"), "default level");
    assert_eq!(take(&lines), ["A|factory::OrderService|Warning|kept|", "A|Other|Information|default level|"]);
    assert_eq!(services.iter().filter(|d| d.service_type() == ServiceType::of::<LoggerFactory>()).count(), 1);
    Ok(())
}

#[test]
fn validate_on_build_reports_missing_add_logging() {
    let mut services = ServiceCollection::new();
    services.add_singleton::<OrderService, OrderService>();
    let err = services.build_service_provider_with_options(ServiceProviderOptions::STRICT).err().unwrap();
    assert!(err.to_string().contains("ILoggerFactory"), "{err}");
}

#[test]
fn clear_providers_and_provider_filters() -> Result<()> {
    let (a, a_lines) = Recording::new("A", false);
    let (b, b_lines) = Recording::new("B", false);
    let factory = LoggerFactory::create(|logging| {
        logging
            .add_provider_instance(Arc::new(ProviderHandle(a)))
            .clear_providers()
            .add_provider_instance(Arc::new(ProviderHandle(b)))
            .add_filter_rule(LoggerFilterRule::new(Some("B"), None::<String>, Some(LogLevel::Error), None))
    })?;
    let logger = factory.create_logger("X");
    log_warning!(logger, "w");
    log_error!(logger, "e");
    assert!(take(&a_lines).is_empty());
    assert_eq!(take(&b_lines), ["B|X|Error|e|"]);
    Ok(())
}

/// Reload: a change token source for LoggerFilterOptions.
struct Reload {
    token: Mutex<Arc<TriggerChangeToken>>,
}

impl IOptionsChangeTokenSource<LoggerFilterOptions> for Reload {
    fn name(&self) -> &str {
        ""
    }
    fn get_change_token(&self) -> Arc<dyn IChangeToken> {
        self.token.lock().unwrap().clone()
    }
}

#[test]
fn filter_changes_apply_to_existing_loggers() -> Result<()> {
    let level = Arc::new(AtomicU8::new(LogLevel::Warning as u8));
    let reload = Arc::new(Reload { token: Mutex::new(Arc::new(TriggerChangeToken::new())) });
    let (a, lines) = Recording::new("A", false);
    let l = level.clone();
    let mut services = ServiceCollection::new();
    services
        .add_logging(|logging| {
            logging.add_provider_instance(Arc::new(ProviderHandle(a))).configure_filter_options(move |o| {
                o.min_level = LogLevel::from_u8(l.load(Ordering::SeqCst)).unwrap();
            })
        })
        .add_singleton_instance::<dyn IOptionsChangeTokenSource<LoggerFilterOptions>>(reload.clone());
    let provider = services.build_service_provider()?;
    let logger = provider.get_required_service::<dyn ILoggerFactory>()?.create_logger("R");
    assert!(!logger.is_enabled(LogLevel::Information));
    level.store(LogLevel::Debug as u8, Ordering::SeqCst);
    let old = std::mem::replace(&mut *reload.token.lock().unwrap(), Arc::new(TriggerChangeToken::new()));
    old.trigger();
    assert!(logger.is_enabled(LogLevel::Debug));
    log_debug!(logger, "after reload");
    assert_eq!(take(&lines), ["A|R|Debug|after reload|"]);
    Ok(())
}

/// A provider that logs through the factory while it creates a logger, the
/// way a provider built on a library that uses the `log` bridge would.
struct Reentrant {
    factory: Mutex<Option<LoggerFactory>>,
    inner: ProviderHandle,
}

impl ILoggerProvider for Reentrant {
    fn create_logger(&self, category: &str) -> Arc<dyn ILogger> {
        let factory = self.factory.lock().unwrap().clone();
        if let (Some(factory), false) = (factory, category.starts_with("inner")) {
            log_information!(factory.create_logger(&format!("inner.{category}")), "creating {C}", category);
        }
        self.inner.create_logger(category)
    }
}

#[test]
fn providers_may_log_while_creating_loggers() {
    let (inner, lines) = Recording::new("R", false);
    let provider = Arc::new(Reentrant { factory: Mutex::new(None), inner: ProviderHandle(inner) });
    let factory = LoggerFactory::new();
    let _ = factory.create_logger("existing");
    *provider.factory.lock().unwrap() = Some(factory.clone());

    let (done, finished) = std::sync::mpsc::channel();
    let worker = {
        let factory = factory.clone();
        let provider = provider.clone();
        std::thread::spawn(move || {
            factory.add_provider(provider as Arc<dyn ILoggerProvider>); // creates a logger for "existing"
            log_information!(factory.create_logger("app"), "hello");
            done.send(()).unwrap();
        })
    };
    finished.recv_timeout(std::time::Duration::from_secs(10)).expect("deadlocked");
    worker.join().unwrap();
    *provider.factory.lock().unwrap() = None;
    let lines = take(&lines);
    assert!(lines.contains(&"R|app|Information|hello|".to_owned()), "{lines:?}");
    assert!(lines.iter().any(|l| l.starts_with("R|inner.app|Information|creating app")), "{lines:?}");
}

/// Fails a logger creation that happens before the scope provider is set.
struct NeedsScopes {
    scopes: OnceLock<Arc<dyn IExternalScopeProvider>>,
    missing: Arc<AtomicU8>,
}

impl ILoggerProvider for NeedsScopes {
    fn create_logger(&self, _: &str) -> Arc<dyn ILogger> {
        if self.scopes.get().is_none() {
            self.missing.store(1, Ordering::SeqCst);
        }
        Arc::new(NullLogger)
    }
    fn as_support_external_scope(&self) -> Option<&dyn ISupportExternalScope> {
        Some(self)
    }
}

impl ISupportExternalScope for NeedsScopes {
    fn set_scope_provider(&self, scope_provider: Arc<dyn IExternalScopeProvider>) {
        let _ = self.scopes.set(scope_provider);
    }
}

#[test]
fn providers_get_their_scope_provider_before_any_logger_is_created() {
    let missing = Arc::new(AtomicU8::new(0));
    for _ in 0..50 {
        let factory = LoggerFactory::new();
        let creator = {
            let factory = factory.clone();
            std::thread::spawn(move || {
                for i in 0..200 {
                    let _ = factory.create_logger(&format!("c{i}"));
                }
            })
        };
        for _ in 0..4 {
            factory.add_provider(Arc::new(NeedsScopes { scopes: OnceLock::new(), missing: missing.clone() }));
        }
        creator.join().unwrap();
    }
    assert_eq!(missing.load(Ordering::SeqCst), 0);
}
