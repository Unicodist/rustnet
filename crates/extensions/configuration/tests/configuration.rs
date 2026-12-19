use rustnet_extensions_configuration::*;
use rustnet_system::{ExceptionKind, Result};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

fn sample() -> Arc<ConfigurationRoot> {
    ConfigurationBuilder::new()
        .add_in_memory_collection([
            ("Logging:LogLevel:Default", "Warning"),
            ("Logging:LogLevel:Microsoft", "Error"),
            ("Servers:10", "ten"),
            ("Servers:2", "two"),
            ("Servers:0", "zero"),
            ("Name", "app"),
        ])
        .add_in_memory_collection([("logging:loglevel:DEFAULT", Some("Information")), ("Empty", None)])
        .build()
        .unwrap()
}

#[test]
fn later_providers_win_and_keys_ignore_case() {
    let c = sample();
    assert_eq!(c.get("Logging:LogLevel:Default").as_deref(), Some("Information"));
    assert_eq!(c.get("LOGGING:LOGLEVEL:MICROSOFT").as_deref(), Some("Error"));
    assert_eq!(c.get("Empty"), None);
    assert_eq!(c.get("Nope"), None);
}

#[test]
fn sections_and_children() {
    let c = sample();
    let keys: Vec<String> = c.get_children().iter().map(|s| s.key().to_owned()).collect();
    assert_eq!(keys, ["Empty", "Logging", "Name", "Servers"]);
    let servers = c.get_section("servers");
    let values: Vec<_> = servers.get_children().iter().map(|s| (s.key().to_owned(), s.value().unwrap())).collect();
    assert_eq!(values, [("0".into(), "zero".into()), ("2".into(), "two".into()), ("10".into(), "ten".into())]);
    let level = c.get_section("Logging").get_section("LogLevel");
    assert_eq!(level.path(), "Logging:LogLevel");
    assert_eq!(level.key(), "LogLevel");
    assert_eq!(level.get("Default").as_deref(), Some("Information"));
    assert_eq!(level.value(), None);
    let children = level.get_children();
    assert_eq!(children.len(), 2, "duplicate keys from two providers appear once");
    assert_eq!(children[0].path(), "Logging:LogLevel:Default");
}

#[test]
fn exists_and_required_sections() {
    let c = sample();
    assert!(c.get_section("Logging").exists());
    assert!(c.get_section("Name").exists());
    assert!(!c.get_section("Empty").exists());
    assert!(!c.get_section("Missing").exists());
    let err = c.get_required_section("Missing:Deep").unwrap_err();
    assert!(err.is(&ExceptionKind::InvalidOperationException));
    assert_eq!(err.message(), "Section 'Missing:Deep' not found in configuration.");
    assert_eq!(c.get_required_section("Logging").unwrap().key(), "Logging");
    assert!(c.exists());
}

#[test]
fn as_enumerable() {
    let c = ConfigurationBuilder::new()
        .add_in_memory_collection([("A:B", "1"), ("A:C:D", "2"), ("E", "3")])
        .build()
        .unwrap();
    let all = c.as_enumerable();
    let paths: Vec<_> = all.iter().map(|(k, v)| (k.as_str(), v.as_deref())).collect();
    assert_eq!(paths, [("A", None), ("A:B", Some("1")), ("A:C", None), ("A:C:D", Some("2")), ("E", Some("3"))]);
    let section = c.get_section("A");
    let rel: Vec<_> = section.as_enumerable_with(true).into_iter().map(|(k, _)| k).collect();
    assert_eq!(rel, ["B", "C", "C:D"]);
    let abs: Vec<_> = section.as_enumerable().into_iter().map(|(k, _)| k).collect();
    assert_eq!(abs, ["A", "A:B", "A:C", "A:C:D"]);
}

#[test]
fn set_writes_to_every_provider() -> Result<()> {
    let c = sample();
    c.set("Name", Some("changed"))?;
    assert_eq!(c.get("name").as_deref(), Some("changed"));
    for p in c.providers() {
        assert_eq!(p.try_get("Name"), Some(Some("changed".to_owned())));
    }
    c.get_section("Logging").set("New", Some("x"))?;
    assert_eq!(c.get("Logging:New").as_deref(), Some("x"));
    c.get_section("Logging:New").set_value(None)?;
    assert_eq!(c.get("Logging:New"), None);
    let empty = ConfigurationBuilder::new().build()?;
    assert!(empty.set("a", Some("b")).unwrap_err().is(&ExceptionKind::InvalidOperationException));
    Ok(())
}

#[test]
fn connection_strings() {
    let c = ConfigurationBuilder::new().add_in_memory_collection([("ConnectionStrings:Db", "x")]).build().unwrap();
    assert_eq!(c.get_connection_string("db").as_deref(), Some("x"));
    assert_eq!(c.get_connection_string("other"), None);
}

#[test]
fn reload_fires_root_token_and_rotates() -> Result<()> {
    let c = sample();
    let token = c.get_reload_token();
    let section_token = c.get_section("Logging").get_reload_token();
    c.reload()?;
    assert!(token.has_changed() && section_token.has_changed());
    assert!(!c.get_reload_token().has_changed());
    Ok(())
}

#[test]
fn provider_reload_propagates_to_root() {
    let provider = Arc::new(ConfigurationProvider::new());
    struct Source(Arc<ConfigurationProvider>);
    impl IConfigurationSource for Source {
        fn build(&self, _: &dyn IConfigurationBuilder) -> Result<Arc<dyn IConfigurationProvider>> {
            Ok(self.0.clone())
        }
    }
    let mut builder = ConfigurationBuilder::new();
    builder.add(Source(provider.clone()));
    let root = builder.build().unwrap();
    let fired = Arc::new(AtomicUsize::new(0));
    let f = fired.clone();
    rustnet_extensions_primitives::ChangeToken::on_change(
        {
            let root = root.clone();
            move || Some(root.get_reload_token())
        },
        move || {
            f.fetch_add(1, Ordering::SeqCst);
        },
    );
    provider.on_reload();
    provider.on_reload();
    assert_eq!(fired.load(Ordering::SeqCst), 2);
}

#[test]
fn failing_source_fails_build() {
    struct Bad;
    impl IConfigurationSource for Bad {
        fn build(&self, _: &dyn IConfigurationBuilder) -> Result<Arc<dyn IConfigurationProvider>> {
            Err(rustnet_system::Exception::invalid_operation("bad source"))
        }
    }
    let mut b = ConfigurationBuilder::new();
    b.add(Bad);
    assert_eq!(b.build().unwrap_err().message(), "bad source");

    let mut m = ConfigurationManager::new();
    m.add_in_memory_collection([("a", "1")]);
    m.add_source(Arc::new(Bad));
    assert_eq!(m.get("a").as_deref(), Some("1"));
    assert_eq!(IConfigurationBuilder::build(&m).err().unwrap().message(), "bad source");
}

#[test]
fn builder_properties_and_sources() {
    let mut b = ConfigurationBuilder::new();
    b.set_property("BasePath", Arc::new(String::from("/srv")));
    let v = b.property("BasePath").unwrap();
    assert_eq!(v.downcast_ref::<String>().unwrap(), "/srv");
    assert!(b.property("missing").is_none());
    b.add_in_memory();
    assert_eq!(b.sources().len(), 1);
}

#[test]
fn manager_reflects_sources_immediately_and_fires_reload() {
    let mut m = ConfigurationManager::new();
    let token = m.get_reload_token();
    m.add_in_memory_collection([("A", "1")]);
    assert!(token.has_changed());
    assert_eq!(m.get("a").as_deref(), Some("1"));
    let shared = m.as_configuration();
    m.add_in_memory_collection([("A", "2")]);
    assert_eq!(shared.get("A").as_deref(), Some("2"));
    assert_eq!(shared.get_section("A").value().as_deref(), Some("2"));
    assert_eq!(m.providers().len(), 2);
    m.clear_sources();
    assert_eq!(shared.get("A"), None);
    assert!(IConfigurationBuilder::sources(&m).is_empty());
}

#[test]
fn chained_configuration() {
    let inner = ConfigurationBuilder::new().add_in_memory_collection([("A:B", "1"), ("C", "2")]).build().unwrap();
    let outer = ConfigurationBuilder::new()
        .add_configuration(inner.clone())
        .add_in_memory_collection([("C", "3"), ("A:D", "4")])
        .build()
        .unwrap();
    assert_eq!(outer.get("A:B").as_deref(), Some("1"));
    assert_eq!(outer.get("C").as_deref(), Some("3"));
    let keys: Vec<_> = outer.get_section("A").get_children().iter().map(|s| s.key().to_owned()).collect();
    assert_eq!(keys, ["B", "D"]);
    let token = outer.get_reload_token();
    inner.reload().unwrap();
    assert!(token.has_changed(), "a reload of the chained configuration reloads the outer one");
}

#[test]
fn debug_view() {
    let c = ConfigurationBuilder::new().add_in_memory_collection([("A:B", "1"), ("C", "2")]).build().unwrap();
    assert_eq!(c.get_debug_view(), "A:\n  B=1 (MemoryConfigurationProvider)\nC=2 (MemoryConfigurationProvider)\n");
}

#[test]
fn concurrent_reads_during_reload() {
    let c = sample();
    let handles: Vec<_> = (0..4)
        .map(|_| {
            let c = c.clone();
            std::thread::spawn(move || {
                for _ in 0..1000 {
                    assert_eq!(c.get("Name").as_deref(), Some("app"));
                    assert_eq!(c.get_section("Servers").get_children().len(), 3);
                }
            })
        })
        .collect();
    for _ in 0..100 {
        c.reload().unwrap();
    }
    for h in handles {
        h.join().unwrap();
    }
}

#[test]
fn a_null_in_a_later_provider_hides_earlier_values() -> Result<()> {
    let config = ConfigurationBuilder::new()
        .add_in_memory_collection([("Key", "base"), ("Other", "kept")])
        .add(MemoryConfigurationSource { initial_data: vec![("Key".to_owned(), None)] })
        .build()?;
    assert_eq!(config.get("Key"), None);
    assert_eq!(config.get("Other").as_deref(), Some("kept"));
    assert!(config.get_debug_view().contains("Key= (MemoryConfigurationProvider)"), "{}", config.get_debug_view());
    Ok(())
}
