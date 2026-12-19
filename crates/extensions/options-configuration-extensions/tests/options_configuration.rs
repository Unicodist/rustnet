use rustnet_extensions_configuration::*;
use rustnet_extensions_dependency_injection::*;
use rustnet_extensions_options::*;
use rustnet_extensions_options_configuration_extensions::*;
use rustnet_system::{ExceptionKind, Result};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Smtp {
    host: String,
    port: u16,
    #[serde(default)]
    tags: Vec<String>,
}

fn config(pairs: &[(&str, &str)]) -> Arc<ConfigurationRoot> {
    ConfigurationBuilder::new().add_in_memory_collection(pairs.iter().copied()).build().unwrap()
}

fn provider(services: &ServiceCollection) -> ServiceProvider {
    services.build_service_provider_with_options(ServiceProviderOptions::STRICT).unwrap()
}

#[test]
fn configure_from_binds_the_default_instance() -> Result<()> {
    let config = config(&[("Smtp:Host", "mail"), ("Smtp:Port", "25"), ("Smtp:Tags:0", "a"), ("Smtp:Tags:1", "b")]);
    let mut services = ServiceCollection::new();
    services.configure_from::<Smtp>(config.get_section("Smtp"));
    let sp = provider(&services);
    let value = sp.get_required_service::<dyn IOptions<Smtp>>()?.value()?;
    assert_eq!(*value, Smtp { host: "mail".into(), port: 25, tags: vec!["a".into(), "b".into()] });
    Ok(())
}

#[test]
fn configure_from_runs_in_order_with_other_configure_calls() -> Result<()> {
    let config = config(&[("Port", "25")]);
    let mut services = ServiceCollection::new();
    services
        .configure::<Smtp>(|o| o.host = "before".into())
        .configure_from::<Smtp>(&config)
        .configure::<Smtp>(|o| o.port += 1);
    let sp = provider(&services);
    let value = sp.get_required_service::<dyn IOptions<Smtp>>()?.value()?;
    assert_eq!((value.host.as_str(), value.port), ("before", 26));
    Ok(())
}

#[test]
fn named_binding_only_touches_its_name() -> Result<()> {
    let config = config(&[("A:Port", "1"), ("B:Port", "2")]);
    let mut services = ServiceCollection::new();
    services
        .configure_named_from::<Smtp>("a", config.get_section("A"))
        .configure_named_from::<Smtp>("b", config.get_section("B"));
    let sp = provider(&services);
    let monitor = sp.get_required_service::<dyn IOptionsMonitor<Smtp>>()?;
    assert_eq!(monitor.get("a")?.port, 1);
    assert_eq!(monitor.get("b")?.port, 2);
    assert_eq!(monitor.current_value()?.port, 0);
    Ok(())
}

#[test]
fn monitor_recomputes_on_reload_and_notifies_listeners() -> Result<()> {
    let config = config(&[("Smtp:Port", "25")]);
    let mut services = ServiceCollection::new();
    services.add_options::<Smtp>().bind(config.get_section("Smtp"));
    let sp = provider(&services);
    let monitor = sp.get_required_service::<dyn IOptionsMonitor<Smtp>>()?;
    let calls = Arc::new(AtomicUsize::new(0));
    let c = calls.clone();
    let _listener = monitor.on_change(Box::new(move |o: Arc<Smtp>, name: &str| {
        assert_eq!(name, "");
        assert_eq!(o.port, 2525);
        c.fetch_add(1, Ordering::SeqCst);
    }));
    assert_eq!(monitor.current_value()?.port, 25);

    config.set("Smtp:Port", Some("2525"))?;
    assert_eq!(monitor.current_value()?.port, 25, "set alone does not fire the reload token");
    config.reload()?;
    assert_eq!(monitor.current_value()?.port, 2525);
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    // The token is re-registered after each reload.
    config.reload()?;
    assert_eq!(calls.load(Ordering::SeqCst), 2);

    // IOptions<T> stays cached; a new snapshot scope sees the new value.
    let scope = sp.create_scope();
    assert_eq!(scope.get_required_service::<dyn IOptionsSnapshot<Smtp>>()?.value()?.port, 2525);
    Ok(())
}

#[test]
fn bind_on_named_builder_uses_the_builder_name() -> Result<()> {
    let config = config(&[("Port", "7")]);
    let mut services = ServiceCollection::new();
    services.add_options_named::<Smtp>("x").bind(&config);
    let sp = provider(&services);
    let monitor = sp.get_required_service::<dyn IOptionsMonitor<Smtp>>()?;
    assert_eq!(monitor.get("x")?.port, 7);
    assert_eq!(monitor.current_value()?.port, 0);
    Ok(())
}

#[test]
fn bind_configuration_resolves_the_registered_configuration() -> Result<()> {
    let config = config(&[("Mail:Smtp:Host", "h"), ("Mail:Smtp:Port", "9")]);
    let mut services = ServiceCollection::new();
    services.add_singleton_instance::<dyn IConfiguration>(config.clone());
    services.add_options::<Smtp>().bind_configuration("Mail:Smtp");
    let sp = provider(&services);
    let monitor = sp.get_required_service::<dyn IOptionsMonitor<Smtp>>()?;
    assert_eq!(monitor.current_value()?.host, "h");

    config.set("Mail:Smtp:Port", Some("10"))?;
    config.reload()?;
    assert_eq!(monitor.current_value()?.port, 10);
    Ok(())
}

#[test]
fn bind_configuration_with_an_empty_path_binds_the_root() -> Result<()> {
    let config = config(&[("Host", "root")]);
    let mut services = ServiceCollection::new();
    services.add_singleton_instance::<dyn IConfiguration>(config);
    services.add_options::<Smtp>().bind_configuration("");
    let sp = provider(&services);
    assert_eq!(sp.get_required_service::<dyn IOptions<Smtp>>()?.value()?.host, "root");
    Ok(())
}

#[test]
fn bind_configuration_without_a_registered_configuration_fails() {
    let mut services = ServiceCollection::new();
    services.add_options::<Smtp>().bind_configuration("Smtp");
    let sp = services.build_service_provider().unwrap();
    let err = sp.get_required_service::<dyn IOptions<Smtp>>().and_then(|o| o.value()).unwrap_err();
    assert_eq!(*err.kind(), ExceptionKind::InvalidOperationException, "{err}");
}

#[test]
fn conversion_errors_surface_from_value() {
    let config = config(&[("Port", "not a number")]);
    let mut services = ServiceCollection::new();
    services.configure_from::<Smtp>(&config);
    let sp = provider(&services);
    let err = sp.get_required_service::<dyn IOptions<Smtp>>().unwrap().value().unwrap_err();
    assert_eq!(*err.kind(), ExceptionKind::InvalidOperationException, "{err}");
    assert!(err.message().contains("'Port'"), "{err}");
}

#[test]
fn error_on_unknown_configuration_is_honoured() {
    let config = config(&[("Port", "1"), ("Hots", "typo")]);
    let mut services = ServiceCollection::new();
    services
        .configure_from_with::<Smtp>(&config, ConfigurationBinderOptions::new().error_on_unknown_configuration(true));
    let sp = provider(&services);
    let err = sp.get_required_service::<dyn IOptions<Smtp>>().unwrap().value().unwrap_err();
    assert!(err.message().contains("Hots"), "{err}");
}

#[test]
fn validation_runs_after_binding_and_after_reload() -> Result<()> {
    let config = config(&[("Port", "25")]);
    let mut services = ServiceCollection::new();
    services.add_options::<Smtp>().bind(&config).validate_with_message(|o| o.port < 1000, "port too high");
    let sp = provider(&services);
    let monitor = sp.get_required_service::<dyn IOptionsMonitor<Smtp>>()?;
    assert_eq!(monitor.current_value()?.port, 25);

    config.set("Port", Some("5000"))?;
    config.reload()?;
    let err = monitor.current_value().unwrap_err();
    assert!(err.message().contains("port too high"), "{err}");
    Ok(())
}

#[test]
fn configuration_manager_is_accepted() -> Result<()> {
    let mut manager = ConfigurationManager::new();
    manager.add_in_memory_collection([("Port", "3")]);
    let mut services = ServiceCollection::new();
    services.configure_from::<Smtp>(&manager);
    let sp = provider(&services);
    let monitor = sp.get_required_service::<dyn IOptionsMonitor<Smtp>>()?;
    assert_eq!(monitor.current_value()?.port, 3);
    // Adding a source to the manager reloads it, which the monitor sees.
    manager.add_in_memory_collection([("Port", "4")]);
    assert_eq!(monitor.current_value()?.port, 4);
    Ok(())
}
