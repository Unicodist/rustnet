//! Behavioural tests for the container, mirroring the .NET specification
//! tests for Microsoft.Extensions.DependencyInjection.

use rustnet_extensions_dependency_injection::*;
use rustnet_system::{ExceptionKind, Result};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

trait IGreeter: Send + Sync {
    fn greet(&self) -> String;
}

#[derive(Injectable)]
#[injectable(implements(dyn IGreeter))]
struct English;
impl IGreeter for English {
    fn greet(&self) -> String {
        "hello".into()
    }
}

#[derive(Injectable)]
#[injectable(implements(dyn IGreeter))]
struct French;
impl IGreeter for French {
    fn greet(&self) -> String {
        "bonjour".into()
    }
}

#[derive(Injectable)]
struct Counter;

#[derive(Injectable)]
struct UsesGreeter {
    greeter: Arc<dyn IGreeter>,
    all: Vec<Arc<dyn IGreeter>>,
    missing: Option<Arc<Counter>>,
    #[inject(default)]
    calls: AtomicUsize,
}

fn build(configure: impl FnOnce(&mut ServiceCollection)) -> ServiceProvider {
    let mut services = ServiceCollection::new();
    configure(&mut services);
    services.build_service_provider().unwrap()
}

#[test]
fn lifetimes() -> Result<()> {
    let sp = build(|s| {
        s.add_singleton::<English, English>().add_scoped::<French, French>().add_transient::<Counter, Counter>();
    });
    let scope1 = sp.create_scope();
    let scope2 = sp.create_scope();
    assert!(Arc::ptr_eq(&scope1.get_required_service::<English>()?, &scope2.get_required_service::<English>()?));
    assert!(Arc::ptr_eq(&scope1.get_required_service::<French>()?, &scope1.get_required_service::<French>()?));
    assert!(!Arc::ptr_eq(&scope1.get_required_service::<French>()?, &scope2.get_required_service::<French>()?));
    assert!(!Arc::ptr_eq(&scope1.get_required_service::<Counter>()?, &scope1.get_required_service::<Counter>()?));
    Ok(())
}

#[test]
fn last_registration_wins_and_get_services_keeps_order() -> Result<()> {
    let sp = build(|s| {
        s.add_singleton::<dyn IGreeter, English>().add_singleton::<dyn IGreeter, French>();
    });
    assert_eq!(sp.get_required_service::<dyn IGreeter>()?.greet(), "bonjour");
    let all: Vec<String> = sp.get_services::<dyn IGreeter>()?.iter().map(|g| g.greet()).collect();
    assert_eq!(all, ["hello", "bonjour"]);
    // Each registration has its own singleton instance, shared with get_service.
    assert!(Arc::ptr_eq(&sp.get_services::<dyn IGreeter>()?[1], &sp.get_required_service::<dyn IGreeter>()?));
    Ok(())
}

#[test]
fn derive_resolves_required_optional_all_and_default() -> Result<()> {
    let sp = build(|s| {
        s.add_singleton::<dyn IGreeter, English>()
            .add_singleton::<dyn IGreeter, French>()
            .add_transient::<UsesGreeter, UsesGreeter>();
    });
    let u = sp.get_required_service::<UsesGreeter>()?;
    assert_eq!(u.greeter.greet(), "bonjour");
    assert_eq!(u.all.len(), 2);
    assert!(u.missing.is_none());
    assert_eq!(u.calls.load(Ordering::Relaxed), 0);
    Ok(())
}

#[test]
fn missing_services() {
    let sp = build(|_| {});
    assert!(sp.get_service::<English>().unwrap().is_none());
    assert!(sp.get_services::<English>().unwrap().is_empty());
    let err = sp.get_required_service::<English>().err().unwrap();
    assert_eq!(err.kind(), &ExceptionKind::InvalidOperationException);
    assert!(err.message().starts_with("No service for type 'container::English' has been registered."));
    assert!(!sp.is_service_of::<English>());
    assert!(sp.is_service_of::<dyn IServiceScopeFactory>());
}

#[test]
fn missing_constructor_dependency_fails_resolution() {
    let sp = build(|s| {
        s.add_transient::<UsesGreeter, UsesGreeter>();
    });
    let err = sp.get_required_service::<UsesGreeter>().err().unwrap();
    assert!(err.message().contains("dyn container::IGreeter"));
}

#[derive(Injectable)]
struct KeyedConsumer {
    #[inject(key = "fr")]
    greeter: Arc<dyn IGreeter>,
    #[inject(key = 7)]
    numbered: Option<Arc<dyn IGreeter>>,
}

#[test]
fn keyed_services() -> Result<()> {
    let sp = build(|s| {
        s.add_keyed_singleton::<dyn IGreeter, English>("en")
            .add_keyed_singleton::<dyn IGreeter, French>("fr")
            .add_keyed_transient_factory::<String, _>("echo", |_, key| Ok(Arc::new(format!("key={key}"))))
            .add_transient::<KeyedConsumer, KeyedConsumer>();
    });
    assert_eq!(sp.get_required_keyed_service::<dyn IGreeter>("en")?.greet(), "hello");
    assert!(sp.get_service::<dyn IGreeter>()?.is_none(), "keyed registrations do not answer unkeyed requests");
    assert!(sp.get_keyed_service::<dyn IGreeter>("de")?.is_none());
    assert_eq!(*sp.get_required_keyed_service::<String>("echo")?, "key=echo");
    let c = sp.get_required_service::<KeyedConsumer>()?;
    assert_eq!(c.greeter.greet(), "bonjour");
    assert!(c.numbered.is_none());
    assert_eq!(sp.get_keyed_services::<dyn IGreeter>("en")?.len(), 1);
    Ok(())
}

#[test]
fn factories_and_instances() -> Result<()> {
    let shared = Arc::new(English);
    let sp = build(|s| {
        s.add_singleton_instance::<English>(shared.clone())
            .add_scoped_factory::<dyn IGreeter, _>(|sp| {
                let english = sp.get_required_service::<English>()?;
                Ok(english as Arc<dyn IGreeter>)
            })
            .add_transient_factory::<u32, _>(|_| Err(rustnet_system::Exception::invalid_operation("boom")));
    });
    assert!(Arc::ptr_eq(&sp.get_required_service::<English>()?, &shared));
    assert_eq!(sp.create_scope().get_required_service::<dyn IGreeter>()?.greet(), "hello");
    assert_eq!(sp.get_service::<u32>().err().unwrap().message(), "boom");
    Ok(())
}

#[test]
fn try_add_replace_remove() {
    let mut s = ServiceCollection::new();
    s.try_add_singleton::<dyn IGreeter, English>().try_add_singleton::<dyn IGreeter, French>();
    assert_eq!(s.count(), 1);
    s.try_add_enumerable(ServiceDescriptor::singleton::<dyn IGreeter, French>()).unwrap();
    s.try_add_enumerable(ServiceDescriptor::singleton::<dyn IGreeter, French>()).unwrap();
    assert_eq!(s.count(), 2);
    let err = s
        .try_add_enumerable(ServiceDescriptor::from_factory::<dyn IGreeter, _>(
            ServiceLifetime::Singleton,
            None,
            |_, _| Ok(Arc::new(English) as Arc<dyn IGreeter>),
        ))
        .err()
        .unwrap();
    assert_eq!(err.kind(), &ExceptionKind::ArgumentException);
    s.replace(ServiceDescriptor::transient::<dyn IGreeter, French>());
    assert_eq!(s.descriptors()[1].lifetime(), ServiceLifetime::Transient);
    assert_eq!(s.descriptors()[0].implementation_type().unwrap().name(), "container::French");
    s.try_add_singleton_instance::<English>(Arc::new(English));
    s.try_add_singleton_instance::<English>(Arc::new(English));
    assert_eq!(s.count(), 3);
    assert!(s.contains::<English>());
    s.remove_all::<dyn IGreeter>();
    assert_eq!(s.count(), 1);
    assert!(s.remove_at(5).is_err());
    assert!(s.descriptors()[0].to_string().contains("ImplementationInstance"));
}

#[derive(Injectable)]
struct SingletonNeedsScoped {
    _french: Arc<French>,
}

#[derive(Injectable)]
struct TransientNeedsScoped {
    _french: Arc<French>,
}

#[derive(Injectable)]
struct SingletonNeedsTransient {
    _inner: Arc<TransientNeedsScoped>,
}

#[test]
fn validate_scopes_at_resolution() {
    let mut s = ServiceCollection::new();
    s.add_scoped::<French, French>()
        .add_singleton::<SingletonNeedsScoped, SingletonNeedsScoped>()
        .add_transient::<TransientNeedsScoped, TransientNeedsScoped>()
        .add_singleton::<SingletonNeedsTransient, SingletonNeedsTransient>();
    let strict = s
        .build_service_provider_with_options(ServiceProviderOptions { validate_scopes: true, validate_on_build: false })
        .unwrap();
    let root_err = strict.get_required_service::<French>().err().unwrap();
    assert_eq!(root_err.message(), "Cannot resolve scoped service 'container::French' from root provider.");
    let scope = strict.create_scope();
    assert!(scope.get_required_service::<French>().is_ok());
    let captive = scope.get_required_service::<SingletonNeedsScoped>().err().unwrap();
    assert_eq!(
        captive.message(),
        "Cannot consume scoped service 'container::French' from singleton 'container::SingletonNeedsScoped'."
    );
    let via_transient = scope.get_required_service::<SingletonNeedsTransient>().err().unwrap();
    assert!(via_transient.message().contains("from singleton 'container::SingletonNeedsTransient'"));
    assert!(scope.get_required_service::<TransientNeedsScoped>().is_ok());

    // Without validation the root resolves scoped services from its own root scope.
    let lax = s.build_service_provider().unwrap();
    assert!(Arc::ptr_eq(
        &lax.get_required_service::<French>().unwrap(),
        &lax.get_required_service::<French>().unwrap()
    ));
    assert!(lax.get_required_service::<SingletonNeedsScoped>().is_ok());
}

#[derive(Injectable)]
struct CycleA {
    _b: Arc<CycleB>,
}
#[derive(Injectable)]
struct CycleB {
    _a: Arc<CycleA>,
}

#[test]
fn cycles_are_detected_at_resolution() {
    let sp = build(|s| {
        s.add_transient::<CycleA, CycleA>().add_singleton::<CycleB, CycleB>();
    });
    let err = sp.get_required_service::<CycleA>().err().unwrap();
    assert!(
        err.message().ends_with("container::CycleA -> container::CycleB -> container::CycleA"),
        "{}",
        err.message()
    );
    // The failed singleton was not cached, and the container still works.
    assert!(sp.get_required_service::<CycleB>().is_err());
}

#[test]
fn factory_cycles_are_detected() {
    let sp = build(|s| {
        s.add_singleton_factory::<u8, _>(|sp| sp.get_required_service::<u8>());
    });
    assert!(sp.get_required_service::<u8>().err().unwrap().message().contains("circular dependency"));
}

#[test]
fn validate_on_build_reports_everything_at_once() {
    let mut s = ServiceCollection::new();
    s.add_transient::<UsesGreeter, UsesGreeter>()
        .add_transient::<CycleA, CycleA>()
        .add_transient::<CycleB, CycleB>()
        .add_scoped::<French, French>()
        .add_singleton::<SingletonNeedsTransient, SingletonNeedsTransient>()
        .add_transient::<TransientNeedsScoped, TransientNeedsScoped>();
    let err = s.build_service_provider_with_options(ServiceProviderOptions::STRICT).err().unwrap();
    assert_eq!(err.kind().full_name(), "System.AggregateException");
    let msg = err.message();
    assert!(msg.starts_with("Some services are not able to be constructed"));
    assert!(msg.contains(
        "Unable to resolve service for type 'dyn container::IGreeter' while attempting to activate 'container::UsesGreeter'."
    ));
    assert!(msg.contains("A circular dependency was detected for the service of type 'container::CycleA'."));
    assert!(msg.contains(
        "Cannot consume scoped service 'container::French' from singleton 'container::SingletonNeedsTransient'."
    ));
    assert!(err.inner_exception().is_some());

    // The same collection is fine once fixed.
    let mut ok = ServiceCollection::new();
    ok.add_singleton::<dyn IGreeter, English>().add_transient::<UsesGreeter, UsesGreeter>();
    assert!(ok.build_service_provider_with_options(ServiceProviderOptions::STRICT).is_ok());
}

struct Tracked {
    name: &'static str,
    log: Arc<Mutex<Vec<&'static str>>>,
}
impl Drop for Tracked {
    fn drop(&mut self) {
        self.log.lock().unwrap().push(self.name);
    }
}

struct First(#[allow(dead_code)] Tracked);
struct Second(#[allow(dead_code)] Tracked, #[allow(dead_code)] Arc<First>);

#[test]
fn scopes_release_instances_in_reverse_creation_order() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let (l1, l2, l3) = (log.clone(), log.clone(), log.clone());
    let sp = build(move |s| {
        s.add_scoped_factory::<First, _>(move |_| Ok(Arc::new(First(Tracked { name: "first", log: l1.clone() }))))
            .add_scoped_factory::<Second, _>(move |sp| {
                Ok(Arc::new(Second(Tracked { name: "second", log: l2.clone() }, sp.get_required_service::<First>()?)))
            })
            .add_singleton_factory::<Tracked, _>(move |_| Ok(Arc::new(Tracked { name: "singleton", log: l3.clone() })));
    });
    sp.get_required_service::<Tracked>().unwrap();
    {
        let scope = sp.create_scope();
        scope.get_required_service::<Second>().unwrap();
        assert!(log.lock().unwrap().is_empty());
    }
    assert_eq!(*log.lock().unwrap(), ["second", "first"]);
    drop(sp);
    assert_eq!(*log.lock().unwrap(), ["second", "first", "singleton"]);
}

#[test]
fn scope_factory_is_builtin_and_does_not_keep_the_container_alive() -> Result<()> {
    let sp = build(|s| {
        s.add_scoped::<French, French>();
    });
    let factory = sp.get_required_service::<dyn IServiceScopeFactory>()?;
    let scope = factory.create_scope()?;
    assert!(scope.service_provider().get_required_service::<French>().is_ok());
    assert!(sp.create_scope().get_required_service::<French>().is_ok());
    let via_ext = sp.create_scope();
    assert!(via_ext.get_service::<French>()?.is_some());
    drop((scope, via_ext));
    drop(sp);
    let err = factory.create_scope().err().unwrap();
    assert_eq!(err.kind(), &ExceptionKind::ObjectDisposedException);
    Ok(())
}

#[test]
fn singletons_are_created_once_across_threads() {
    static CREATED: AtomicUsize = AtomicUsize::new(0);
    struct Slow;
    let sp = Arc::new(build(|s| {
        s.add_singleton_factory::<Slow, _>(|_| {
            CREATED.fetch_add(1, Ordering::SeqCst);
            std::thread::sleep(std::time::Duration::from_millis(20));
            Ok(Arc::new(Slow))
        });
    }));
    let handles: Vec<_> = (0..16)
        .map(|_| {
            let sp = sp.clone();
            std::thread::spawn(move || sp.get_required_service::<Slow>().unwrap())
        })
        .collect();
    let instances: Vec<Arc<Slow>> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    assert_eq!(CREATED.load(Ordering::SeqCst), 1);
    assert!(instances.windows(2).all(|w| Arc::ptr_eq(&w[0], &w[1])));
}

#[derive(Injectable)]
struct Wrapper<T: Send + Sync + 'static>(Arc<T>, #[inject(default)] Vec<u8>);

#[test]
fn generic_and_tuple_structs() -> Result<()> {
    let sp = build(|s| {
        s.add_singleton::<English, English>().add_transient::<Wrapper<English>, Wrapper<English>>();
    });
    let w = sp.get_required_service::<Wrapper<English>>()?;
    assert_eq!(w.0.greet(), "hello");
    assert!(w.1.is_empty());
    let deps = <Wrapper<English> as Injectable>::dependencies();
    assert_eq!(deps, vec![Dependency::of::<English>(DependencyKind::Required, None)]);
    assert!(ActivatorUtilities::create_instance::<Wrapper<English>>(&sp).is_ok());
    Ok(())
}

#[test]
fn dependencies_metadata_from_derive() {
    let deps = <KeyedConsumer as Injectable>::dependencies();
    assert_eq!(
        deps,
        vec![
            Dependency::of::<dyn IGreeter>(DependencyKind::Required, Some("fr".into())),
            Dependency::of::<dyn IGreeter>(DependencyKind::Optional, Some(7.into())),
        ]
    );
    assert!(<Counter as Injectable>::dependencies().is_empty());
}

#[test]
fn provider_is_usable_as_dyn() -> Result<()> {
    let sp = build(|s| {
        s.add_singleton::<English, English>();
    });
    let dynamic: &dyn IServiceProvider = &sp;
    assert!(dynamic.get_required_service::<English>().is_ok());
    let boxed: Box<dyn IServiceScope> = ServiceProviderExt::create_scope(&sp)?;
    assert!(boxed.service_provider().get_required_service::<English>().is_ok());
    Ok(())
}

struct ScopeHopper;
#[derive(Injectable)]
struct NeedsHopper {
    _hopper: Arc<ScopeHopper>,
}

#[test]
fn cycle_through_a_scope_created_in_a_factory_is_reported() {
    let sp = build(|s| {
        s.add_singleton_factory::<ScopeHopper, _>(|sp| {
            let scope = ServiceProviderExt::create_scope(sp)?;
            scope.service_provider().get_required_service::<NeedsHopper>()?;
            Ok(Arc::new(ScopeHopper))
        })
        .add_scoped::<NeedsHopper, NeedsHopper>();
    });
    let err = sp.get_required_service::<ScopeHopper>().err().unwrap();
    assert!(err.message().contains("circular dependency"), "{}", err.message());
    // Nothing is left marked as building after the failure.
    let err2 = sp.get_required_service::<ScopeHopper>().err().unwrap();
    assert!(err2.message().contains("circular dependency"));
}

#[test]
fn two_containers_do_not_interfere() -> Result<()> {
    let inner = Arc::new(build(|s| {
        s.add_singleton::<English, English>();
    }));
    let inner2 = inner.clone();
    let outer = build(move |s| {
        s.add_singleton_factory::<English, _>(move |_| inner2.get_required_service::<English>());
    });
    assert!(Arc::ptr_eq(&outer.get_required_service::<English>()?, &inner.get_required_service::<English>()?));
    Ok(())
}

// 25 layers of two singletons, each depending on both singletons of the next
// layer: 2^25 paths. Strict validation must stay linear.
macro_rules! layers {
    ($( ($a:ident, $b:ident, $na:ident, $nb:ident) ),* ; $last_a:ident, $last_b:ident) => {
        $(
            #[derive(Injectable)]
            #[allow(dead_code)]
            struct $a { x: Arc<$na>, y: Arc<$nb> }
            #[derive(Injectable)]
            #[allow(dead_code)]
            struct $b { x: Arc<$na>, y: Arc<$nb> }
        )*
        #[derive(Injectable)]
        struct $last_a;
        #[derive(Injectable)]
        struct $last_b;
        fn register_layers(s: &mut ServiceCollection) {
            $( s.add_singleton::<$a, $a>().add_singleton::<$b, $b>(); )*
            s.add_singleton::<$last_a, $last_a>().add_scoped::<$last_b, $last_b>();
        }
    };
}

layers!(
    (A0, B0, A1, B1), (A1, B1, A2, B2), (A2, B2, A3, B3), (A3, B3, A4, B4), (A4, B4, A5, B5),
    (A5, B5, A6, B6), (A6, B6, A7, B7), (A7, B7, A8, B8), (A8, B8, A9, B9), (A9, B9, A10, B10),
    (A10, B10, A11, B11), (A11, B11, A12, B12), (A12, B12, A13, B13), (A13, B13, A14, B14),
    (A14, B14, A15, B15), (A15, B15, A16, B16), (A16, B16, A17, B17), (A17, B17, A18, B18),
    (A18, B18, A19, B19), (A19, B19, A20, B20), (A20, B20, A21, B21), (A21, B21, A22, B22),
    (A22, B22, A23, B23), (A23, B23, A24, B24), (A24, B24, A25, B25)
    ; A25, B25
);

#[test]
fn strict_validation_is_linear_on_wide_singleton_graphs() {
    let mut s = ServiceCollection::new();
    register_layers(&mut s);
    let started = std::time::Instant::now();
    let err = s.build_service_provider_with_options(ServiceProviderOptions::STRICT).err().unwrap();
    assert!(started.elapsed() < std::time::Duration::from_secs(2), "{:?}", started.elapsed());
    // Only the last layer's singletons capture the scoped B25.
    let msg = err.message();
    assert!(msg.contains("Cannot consume scoped service 'container::B25' from singleton 'container::A24'."));
    assert!(msg.contains("Cannot consume scoped service 'container::B25' from singleton 'container::B24'."));
    assert_eq!(msg.matches("Cannot consume").count(), 2);
}

struct Outer;
struct Probe;

#[test]
fn cached_scoped_instance_in_another_scope_is_not_a_cycle() -> Result<()> {
    // `Probe` (scoped) resolves `Probe` from a different, outer scope where it
    // already exists: that returns the cached instance, it is not a cycle.
    let outer_scope: Arc<Mutex<Option<ServiceScope>>> = Arc::new(Mutex::new(None));
    let captured = outer_scope.clone();
    let sp = build(move |s| {
        let captured = captured.clone();
        s.add_scoped_factory::<Probe, _>(move |_| {
            if let Some(scope) = captured.lock().unwrap().as_ref() {
                scope.get_required_service::<Probe>()?;
            }
            Ok(Arc::new(Probe))
        })
        .add_singleton_factory::<Outer, _>(|_| Ok(Arc::new(Outer)));
    });
    let first = sp.create_scope();
    first.get_required_service::<Probe>()?; // built while no outer scope is captured
    *outer_scope.lock().unwrap() = Some(first);
    let second = sp.create_scope();
    assert!(second.get_required_service::<Probe>().is_ok());
    sp.get_required_service::<Outer>()?;
    Ok(())
}

struct Reentrant;

#[test]
fn unrelated_resolutions_sharing_a_thread_are_not_cycles() -> Result<()> {
    // A transient factory that, mid-construction, runs another resolution of
    // the same registration on the same thread (as work stealing or block_on
    // can) builds two instances instead of reporting a cycle.
    let depth = Arc::new(AtomicUsize::new(0));
    let d = depth.clone();
    let mut services = ServiceCollection::new();
    services.add_transient_factory::<Reentrant, _>(move |sp| {
        if d.fetch_add(1, Ordering::SeqCst) == 0 {
            let scope = ServiceProviderExt::create_scope(sp)?;
            scope.service_provider().get_required_service::<Reentrant>()?;
        }
        Ok(Arc::new(Reentrant))
    });
    let provider = services.build_service_provider()?;
    let scope = provider.create_scope();
    scope.get_required_service::<Reentrant>()?;
    assert_eq!(depth.load(Ordering::SeqCst), 2);
    Ok(())
}

/// An open-generic-style field (like `ILogger<T>`), built from the provider.
struct Tagged<T> {
    greeter: Arc<dyn IGreeter>,
    _of: std::marker::PhantomData<fn() -> T>,
}

impl<T: 'static> FromServiceProvider for Tagged<T> {
    fn from_service_provider(services: &dyn IServiceProvider) -> Result<Self> {
        Ok(Tagged { greeter: services.get_required_service::<dyn IGreeter>()?, _of: std::marker::PhantomData })
    }
    fn dependencies() -> Vec<Dependency> {
        vec![Dependency::of::<dyn IGreeter>(DependencyKind::Required, None)]
    }
}

#[derive(Injectable)]
struct UsesTagged {
    tagged: Tagged<UsesTagged>,
    missing: Option<Arc<NotRegistered>>,
}

struct NotRegistered;

#[test]
fn from_service_provider_fields_resolve_and_report_dependencies() -> Result<()> {
    let deps = UsesTagged::dependencies();
    assert_eq!(deps.len(), 2);
    assert!(deps.iter().any(|d| d.id == ServiceIdentifier::of::<dyn IGreeter>() && d.kind == DependencyKind::Required));

    let p = build(|s| {
        s.add_singleton::<dyn IGreeter, English>().add_transient::<UsesTagged, UsesTagged>();
    });
    let svc = p.get_required_service::<UsesTagged>()?;
    assert_eq!(svc.tagged.greeter.greet(), "hello");
    assert!(svc.missing.is_none());

    // validate_on_build sees through the field to its dependency.
    let mut missing = ServiceCollection::new();
    missing.add_transient::<UsesTagged, UsesTagged>();
    let err = missing.build_service_provider_with_options(ServiceProviderOptions::STRICT).err().unwrap();
    assert!(err.to_string().contains("IGreeter"), "{err}");
    Ok(())
}
