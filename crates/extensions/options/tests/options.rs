use rustnet_extensions_dependency_injection::*;
use rustnet_extensions_options::primitives::{IChangeToken, TriggerChangeToken};
use rustnet_extensions_options::*;
use rustnet_system::{ExceptionKind, IDisposable, Result};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Default, Debug, Clone, PartialEq)]
struct Settings {
    value: i32,
    log: Vec<&'static str>,
}

fn provider(services: &ServiceCollection) -> ServiceProvider {
    services.build_service_provider_with_options(ServiceProviderOptions::STRICT).unwrap()
}

#[test]
fn unconfigured_options_are_default() -> Result<()> {
    let mut services = ServiceCollection::new();
    services.add_options::<Settings>();
    let sp = provider(&services);
    assert_eq!(*sp.get_required_service::<dyn IOptions<Settings>>()?.value()?, Settings::default());
    Ok(())
}

#[test]
fn add_options_is_idempotent_and_replaceable() {
    let mut services = ServiceCollection::new();
    services.add_options::<Settings>();
    let n = services.count();
    services.add_options::<Settings>();
    services.add_options_named::<Settings>("x");
    assert_eq!(services.count(), n);
    assert_eq!(n, 5);
}

#[test]
fn configure_runs_in_registration_order_then_post_configure() -> Result<()> {
    let mut services = ServiceCollection::new();
    services
        .post_configure::<Settings>(|s| s.log.push("post"))
        .configure::<Settings>(|s| s.log.push("a"))
        .configure_all::<Settings>(|s| s.log.push("all"))
        .configure_named::<Settings>("other", |s| s.log.push("other"))
        .configure::<Settings>(|s| s.log.push("b"))
        .post_configure_all::<Settings>(|s| s.log.push("post-all"));
    let sp = provider(&services);
    let scope = sp.create_scope();
    let snap = scope.get_required_service::<dyn IOptionsSnapshot<Settings>>()?;
    assert_eq!(snap.value()?.log, ["a", "all", "b", "post", "post-all"]);
    assert_eq!(snap.get("other")?.log, ["all", "other", "post-all"]);
    assert_eq!(snap.get("unknown")?.log, ["all", "post-all"]);
    Ok(())
}

#[test]
fn options_is_a_cached_singleton() -> Result<()> {
    let created = Arc::new(AtomicUsize::new(0));
    let c = created.clone();
    let mut services = ServiceCollection::new();
    services.configure::<Settings>(move |_| {
        c.fetch_add(1, Ordering::SeqCst);
    });
    let sp = provider(&services);
    let a = sp.get_required_service::<dyn IOptions<Settings>>()?.value()?;
    let b = sp.create_scope().get_required_service::<dyn IOptions<Settings>>()?.value()?;
    assert!(Arc::ptr_eq(&a, &b));
    assert_eq!(created.load(Ordering::SeqCst), 1);
    Ok(())
}

#[test]
fn options_created_once_under_contention() -> Result<()> {
    let created = Arc::new(AtomicUsize::new(0));
    let c = created.clone();
    let mut services = ServiceCollection::new();
    services.configure::<Settings>(move |_| {
        c.fetch_add(1, Ordering::SeqCst);
        std::thread::sleep(std::time::Duration::from_millis(5));
    });
    let sp = Arc::new(provider(&services));
    let options = sp.get_required_service::<dyn IOptions<Settings>>()?;
    let handles: Vec<_> = (0..8)
        .map(|_| {
            let o = options.clone();
            std::thread::spawn(move || o.value().unwrap())
        })
        .collect();
    let values: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    assert!(values.iter().all(|v| Arc::ptr_eq(v, &values[0])));
    assert_eq!(created.load(Ordering::SeqCst), 1);
    Ok(())
}

#[test]
fn snapshot_is_per_scope() -> Result<()> {
    let counter = Arc::new(AtomicUsize::new(0));
    let c = counter.clone();
    let mut services = ServiceCollection::new();
    services.configure::<Settings>(move |s| s.value = c.fetch_add(1, Ordering::SeqCst) as i32);
    let sp = provider(&services);
    let s1 = sp.create_scope();
    let s2 = sp.create_scope();
    let a = s1.get_required_service::<dyn IOptionsSnapshot<Settings>>()?;
    assert_eq!(a.value()?.value, 0);
    assert_eq!(a.value()?.value, 0);
    assert_eq!(s2.get_required_service::<dyn IOptionsSnapshot<Settings>>()?.value()?.value, 1);
    Ok(())
}

#[test]
fn snapshot_from_root_is_rejected_by_scope_validation() {
    let mut services = ServiceCollection::new();
    services.add_options::<Settings>();
    let sp = provider(&services);
    let Err(err) = sp.get_required_service::<dyn IOptionsSnapshot<Settings>>() else { panic!("resolved") };
    assert!(err.is(&ExceptionKind::InvalidOperationException));
}

#[test]
fn validation_failures_are_aggregated_and_not_cached() -> Result<()> {
    let valid = Arc::new(Mutex::new(false));
    let v = valid.clone();
    let mut services = ServiceCollection::new();
    services
        .add_options::<Settings>()
        .configure(move |s| s.value = if *v.lock().unwrap() { 5 } else { -1 })
        .validate(|s| s.value > 0)
        .validate_with_message(|s| s.value < 10, "too big")
        .validate_with_message(|s| s.value != -1, "minus one");
    let sp = provider(&services);
    let options = sp.get_required_service::<dyn IOptions<Settings>>()?;
    let err = options.value().unwrap_err();
    assert!(OptionsValidationException::is(&err));
    assert_eq!(err.message(), "A validation error has occurred.; minus one");
    let parsed = OptionsValidationException::from_exception(&err).unwrap();
    assert_eq!(parsed.options_name(), "");
    assert!(parsed.options_type().ends_with("Settings"));
    assert_eq!(parsed.failures().len(), 2);

    *valid.lock().unwrap() = true;
    assert_eq!(options.value()?.value, 5);
    Ok(())
}

#[test]
fn named_validation_only_checks_its_name() -> Result<()> {
    let mut services = ServiceCollection::new();
    services.add_options_named::<Settings>("strict").validate_with_message(|s| s.value > 0, "positive");
    let sp = provider(&services);
    let monitor = sp.get_required_service::<dyn IOptionsMonitor<Settings>>()?;
    assert!(monitor.current_value().is_ok());
    assert_eq!(monitor.get("strict").unwrap_err().message(), "positive");
    Ok(())
}

struct Multiplier(i32);

#[test]
fn configure_and_validate_with_services() -> Result<()> {
    let mut services = ServiceCollection::new();
    services.add_singleton_instance(Arc::new(Multiplier(3)));
    services
        .add_options::<Settings>()
        .configure(|s| s.value = 2)
        .configure_with_services(|s, m: &Arc<Multiplier>| s.value *= m.0)
        .post_configure_with_services(|s, (m, missing): &(Arc<Multiplier>, Option<Arc<String>>)| {
            assert!(missing.is_none());
            s.value += m.0;
        })
        .validate_with_services(|s, all: &Vec<Arc<Multiplier>>| all.len() == 1 && s.value == 9)
        .validate_with_services_and_message(|s, m: &Arc<Multiplier>| s.value % m.0 == 0, "not a multiple");
    let sp = provider(&services);
    assert_eq!(sp.get_required_service::<dyn IOptions<Settings>>()?.value()?.value, 9);
    Ok(())
}

#[test]
fn missing_service_dependency_is_an_error() {
    let mut services = ServiceCollection::new();
    services.add_options::<Settings>().configure_with_services(|_, _: &Arc<Multiplier>| {});
    let sp = provider(&services);
    let err = sp.get_required_service::<dyn IOptions<Settings>>().and_then(|o| o.value()).unwrap_err();
    assert!(err.message().contains("Multiplier"), "{}", err.message());
}

#[derive(Injectable)]
#[injectable(implements(dyn IConfigureOptions<Settings>))]
struct ConfigureFromMultiplier {
    multiplier: Arc<Multiplier>,
}

impl IConfigureOptions<Settings> for ConfigureFromMultiplier {
    fn configure(&self, options: &mut Settings) -> Result<()> {
        options.value = self.multiplier.0;
        Ok(())
    }
}

#[test]
fn configure_options_type() -> Result<()> {
    let mut services = ServiceCollection::new();
    services.add_singleton_instance(Arc::new(Multiplier(7)));
    services.configure_options::<Settings, ConfigureFromMultiplier>();
    let sp = provider(&services);
    assert_eq!(sp.get_required_service::<dyn IOptions<Settings>>()?.value()?.value, 7);
    Ok(())
}

struct FailingSetup;
impl IConfigureOptions<Settings> for FailingSetup {
    fn configure(&self, _: &mut Settings) -> Result<()> {
        Err(rustnet_system::Exception::invalid_operation("bad config"))
    }
}

#[test]
fn configure_errors_propagate() {
    let mut services = ServiceCollection::new();
    services.add_options::<Settings>();
    services.add_singleton_instance::<dyn IConfigureOptions<Settings>>(Arc::new(FailingSetup));
    let sp = provider(&services);
    let err = sp.get_required_service::<dyn IOptions<Settings>>().unwrap().value().unwrap_err();
    assert_eq!(err.message(), "bad config");
}

struct TestSource {
    name: String,
    token: Mutex<Arc<TriggerChangeToken>>,
}

impl TestSource {
    fn new(name: &str) -> Arc<Self> {
        Arc::new(Self { name: name.into(), token: Mutex::new(Arc::new(TriggerChangeToken::new())) })
    }
    fn change(&self) {
        let old = std::mem::replace(&mut *self.token.lock().unwrap(), Arc::new(TriggerChangeToken::new()));
        old.trigger();
    }
}

impl IOptionsChangeTokenSource<Settings> for TestSource {
    fn name(&self) -> &str {
        &self.name
    }
    fn get_change_token(&self) -> Arc<dyn IChangeToken> {
        self.token.lock().unwrap().clone()
    }
}

#[test]
fn monitor_recomputes_on_change_and_notifies() -> Result<()> {
    let version = Arc::new(AtomicUsize::new(1));
    let v = version.clone();
    let source = TestSource::new("");
    let named_source = TestSource::new("n");
    let mut services = ServiceCollection::new();
    services.configure_all::<Settings>(move |s| s.value = v.load(Ordering::SeqCst) as i32);
    services.add_singleton_instance::<dyn IOptionsChangeTokenSource<Settings>>(source.clone());
    services.add_singleton_instance::<dyn IOptionsChangeTokenSource<Settings>>(named_source.clone());
    let sp = provider(&services);
    let monitor = sp.get_required_service::<dyn IOptionsMonitor<Settings>>()?;

    let seen = Arc::new(Mutex::new(Vec::new()));
    let s = seen.clone();
    let mut registration =
        monitor.on_change(Box::new(move |o, name| s.lock().unwrap().push((o.value, name.to_owned()))));

    let first = monitor.current_value()?;
    assert_eq!(first.value, 1);
    assert!(Arc::ptr_eq(&first, &monitor.current_value()?));

    version.store(2, Ordering::SeqCst);
    assert_eq!(monitor.current_value()?.value, 1, "cached until a change");
    source.change();
    assert_eq!(monitor.current_value()?.value, 2);
    assert_eq!(monitor.get("n")?.value, 2);

    version.store(3, Ordering::SeqCst);
    named_source.change();
    assert_eq!(monitor.get("n")?.value, 3);
    assert_eq!(monitor.current_value()?.value, 2);

    registration.dispose();
    source.change();
    assert_eq!(*seen.lock().unwrap(), [(2, String::new()), (3, "n".to_owned())]);
    Ok(())
}

#[test]
fn monitor_skips_listeners_when_recompute_fails() -> Result<()> {
    let value = Arc::new(AtomicUsize::new(1));
    let v = value.clone();
    let source = TestSource::new("");
    let mut services = ServiceCollection::new();
    services
        .add_options::<Settings>()
        .configure(move |s| s.value = v.load(Ordering::SeqCst) as i32)
        .validate(|s| s.value > 0);
    services.add_singleton_instance::<dyn IOptionsChangeTokenSource<Settings>>(source.clone());
    let sp = provider(&services);
    let monitor = sp.get_required_service::<dyn IOptionsMonitor<Settings>>()?;
    let calls = Arc::new(AtomicUsize::new(0));
    let c = calls.clone();
    monitor.on_change(Box::new(move |_, _| {
        c.fetch_add(1, Ordering::SeqCst);
    }));
    value.store(0, Ordering::SeqCst);
    source.change();
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert!(monitor.current_value().is_err());
    value.store(4, Ordering::SeqCst);
    source.change();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(monitor.current_value()?.value, 4);
    Ok(())
}

#[test]
fn dropped_monitor_stops_listening() {
    let source = TestSource::new("");
    let factory: Arc<dyn IOptionsFactory<Settings>> = Arc::new(OptionsFactory::new(vec![], vec![], vec![]));
    let monitor = OptionsMonitor::new(
        factory,
        vec![source.clone() as Arc<dyn IOptionsChangeTokenSource<Settings>>],
        Arc::new(OptionsCache::new()),
    );
    monitor.on_change(Box::new(|_, _| panic!("monitor was dropped")));
    drop(monitor);
    source.change();
}

#[test]
fn monitor_cache_can_be_cleared_externally() -> Result<()> {
    let counter = Arc::new(AtomicUsize::new(0));
    let c = counter.clone();
    let mut services = ServiceCollection::new();
    services.configure::<Settings>(move |s| s.value = c.fetch_add(1, Ordering::SeqCst) as i32);
    let sp = provider(&services);
    let monitor = sp.get_required_service::<dyn IOptionsMonitor<Settings>>()?;
    assert_eq!(monitor.current_value()?.value, 0);
    sp.get_required_service::<dyn IOptionsMonitorCache<Settings>>()?.clear();
    assert_eq!(monitor.current_value()?.value, 1);
    Ok(())
}

#[derive(Default)]
struct Other {
    ok: bool,
}

#[test]
fn validate_on_start_reports_every_failure() -> Result<()> {
    let mut services = ServiceCollection::new();
    services.add_options::<Settings>().validate_with_message(|s| s.value > 0, "settings invalid").validate_on_start();
    services.add_options::<Settings>().validate_on_start(); // same key: registered once
    services.add_options::<Other>().validate_with_message(|o| o.ok, "other invalid").validate_on_start();
    let sp = provider(&services);
    let err = sp.get_required_service::<dyn IStartupValidator>()?.validate().unwrap_err();
    assert_eq!(err.kind().full_name(), "System.AggregateException");
    assert_eq!(err.message(), "One or more errors occurred. (settings invalid) (other invalid)");
    assert_eq!(sp.get_required_service::<dyn IOptions<StartupValidatorOptions>>()?.value()?.len(), 2);
    Ok(())
}

#[test]
fn validate_on_start_passes_when_valid() -> Result<()> {
    let mut services = ServiceCollection::new();
    services.add_options::<Settings>().configure(|s| s.value = 1).validate(|s| s.value > 0).validate_on_start();
    let sp = provider(&services);
    sp.get_required_service::<dyn IStartupValidator>()?.validate()
}

#[test]
fn options_wrapper() -> Result<()> {
    let o = Options::create(Settings { value: 4, log: vec![] });
    assert_eq!(o.value()?.value, 4);
    let shared = Arc::new(Settings::default());
    assert!(Arc::ptr_eq(&OptionsWrapper::from_arc(shared.clone()).value()?, &shared));
    Ok(())
}
