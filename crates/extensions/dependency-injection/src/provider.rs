//! The service provider: resolution, scopes, validation.

use crate::validation;
use rustnet_extensions_dependency_injection_abstractions::__private::ProviderBuiltCallback;
use rustnet_extensions_dependency_injection_abstractions::{
    IServiceProvider, IServiceScope, IServiceScopeFactory, ServiceCollection, ServiceFactory, ServiceIdentifier,
    ServiceImplementation, ServiceInstance, ServiceKey, ServiceLifetime, ServiceProviderExt,
};
use rustnet_system::{Exception, ExceptionKind, Result};
use std::any::TypeId;
use std::borrow::Cow;
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::{Arc, Mutex, OnceLock, Weak};

/// `ServiceProviderOptions`
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ServiceProviderOptions {
    /// `ValidateScopes`: reject resolving scoped services from the root
    /// provider and consuming scoped services from singletons (captive
    /// dependencies). The generic host turns this on in Development.
    pub validate_scopes: bool,
    /// `ValidateOnBuild`: check every type registration's dependencies when
    /// the provider is built (missing services, cycles and, with
    /// `validate_scopes`, captive dependencies).
    pub validate_on_build: bool,
}

impl ServiceProviderOptions {
    /// Both validations on, as the generic host does in Development.
    pub const STRICT: Self = Self { validate_scopes: true, validate_on_build: true };
}

/// A fast hasher for `TypeId`, which is already a uniformly distributed hash.
#[derive(Default)]
struct TypeIdHasher(u64);

impl Hasher for TypeIdHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for chunk in bytes.chunks(8) {
            let mut buf = [0u8; 8];
            buf[..chunk.len()].copy_from_slice(chunk);
            self.0 = (self.0.rotate_left(5) ^ u64::from_le_bytes(buf)).wrapping_mul(0x51_7c_c1_b7_27_22_0a_95);
        }
    }
    fn write_u64(&mut self, n: u64) {
        self.0 = (self.0.rotate_left(5) ^ n).wrapping_mul(0x51_7c_c1_b7_27_22_0a_95);
    }
}

type TypeMap<V> = HashMap<TypeId, V, BuildHasherDefault<TypeIdHasher>>;

pub(crate) enum Producer {
    Factory(ServiceFactory),
    Instance(ServiceInstance),
}

pub(crate) struct Registration {
    pub(crate) id: ServiceIdentifier,
    pub(crate) lifetime: ServiceLifetime,
    pub(crate) producer: Producer,
    /// Index into the singleton or scoped slot table.
    slot: usize,
}

struct Slot {
    value: OnceLock<ServiceInstance>,
    init: Mutex<()>,
}

impl Slot {
    fn new() -> Self {
        Self { value: OnceLock::new(), init: Mutex::new(()) }
    }
}

/// The instances owned by one scope (or by the root).
struct ScopeState {
    slots: Box<[Slot]>,
    /// Creation order, so instances are released in reverse, like .NET's disposal order.
    created: Mutex<Vec<ServiceInstance>>,
}

impl ScopeState {
    fn new(slot_count: usize) -> Self {
        Self { slots: (0..slot_count).map(|_| Slot::new()).collect(), created: Mutex::new(Vec::new()) }
    }
}

impl Drop for ScopeState {
    fn drop(&mut self) {
        for slot in self.slots.iter_mut() {
            slot.value.take();
        }
        let mut created = std::mem::take(self.created.get_mut().unwrap_or_else(|e| e.into_inner()));
        while let Some(instance) = created.pop() {
            drop(instance);
        }
    }
}

pub(crate) struct Root {
    pub(crate) registrations: Vec<Registration>,
    unkeyed: TypeMap<Vec<usize>>,
    keyed: HashMap<ServiceIdentifier, Vec<usize>>,
    scoped_count: usize,
    options: ServiceProviderOptions,
    singleton_state: ScopeState,
    /// Scoped services resolved from the root when `validate_scopes` is off.
    root_scoped_state: ScopeState,
    self_ref: Weak<Root>,
}

impl Root {
    pub(crate) fn lookup(&self, id: &ServiceIdentifier) -> &[usize] {
        let found = match &id.key {
            None => self.unkeyed.get(&id.service_type.id()),
            Some(_) => self.keyed.get(id),
        };
        found.map(Vec::as_slice).unwrap_or(&[])
    }

    fn is_builtin(id: &ServiceIdentifier) -> bool {
        id.key.is_none() && id.service_type.id() == TypeId::of::<dyn IServiceScopeFactory>()
    }

    fn builtin(&self) -> ServiceInstance {
        let factory: Arc<dyn IServiceScopeFactory> = Arc::new(ScopeFactory { root: self.self_ref.clone() });
        ServiceInstance::new(factory)
    }
}

/// One frame of an in-progress resolution: the scope it resolves in, the
/// registration being built (for cycle detection) and the singleton that
/// (transitively) owns it (for captive-dependency detection).
struct Context<'a> {
    root: &'a Root,
    scope: &'a ScopeState,
    is_root_scope: bool,
    parent: Option<&'a Context<'a>>,
    building: Option<usize>,
    singleton_owner: Option<usize>,
}

impl<'a> Context<'a> {
    fn chain(&self, closing: usize) -> String {
        let mut names = Vec::new();
        let mut frame = Some(self);
        while let Some(f) = frame {
            if let Some(r) = f.building {
                names.push(self.root.registrations[r].id.to_string());
            }
            frame = f.parent;
        }
        names.reverse();
        names.push(self.root.registrations[closing].id.to_string());
        names.join(" -> ")
    }

    fn is_building(&self, reg: usize) -> bool {
        let mut frame = Some(self);
        while let Some(f) = frame {
            if f.building == Some(reg) {
                return true;
            }
            frame = f.parent;
        }
        false
    }

    fn resolve_registration(&self, reg_index: usize) -> Result<Cow<'a, ServiceInstance>> {
        let root: &'a Root = self.root;
        let reg = &root.registrations[reg_index];
        let factory = match &reg.producer {
            Producer::Instance(instance) => return Ok(Cow::Borrowed(instance)),
            Producer::Factory(f) => f,
        };
        // Where the instance lives (singleton and scoped registrations).
        let state: Option<&'a ScopeState> = match reg.lifetime {
            ServiceLifetime::Transient => None,
            ServiceLifetime::Singleton => Some(&root.singleton_state),
            ServiceLifetime::Scoped => {
                if root.options.validate_scopes {
                    if let Some(owner) = self.singleton_owner {
                        return Err(Exception::invalid_operation(format!(
                            "Cannot consume scoped service '{}' from singleton '{}'.",
                            reg.id, root.registrations[owner].id
                        )));
                    }
                    if self.is_root_scope {
                        return Err(Exception::invalid_operation(format!(
                            "Cannot resolve scoped service '{}' from root provider.",
                            reg.id
                        )));
                    }
                }
                Some(if self.is_root_scope { &root.root_scoped_state } else { self.scope })
            }
        };
        // Fast path: an instance that already exists needs no bookkeeping.
        if let Some(state) = state {
            if let Some(v) = state.slots[reg.slot].value.get() {
                return Ok(Cow::Borrowed(v));
            }
        }
        // Two cycle checks: the context chain gives the full path for the
        // message, and the per-thread guard catches re-entry into this exact
        // instance slot through a fresh chain (a scope created inside a
        // factory, or a captured provider). Re-entering the same slot on the
        // same thread can only be a cycle, and without the guard it would
        // deadlock on the slot's init lock. The guard is per slot, not per
        // registration, so two unrelated resolutions that share a thread (work
        // stealing, `block_on`) never see each other as a cycle.
        let slot_key = state.map(|st| BuildGuard::key(st, reg.slot));
        if self.is_building(reg_index) || slot_key.is_some_and(BuildGuard::is_active) {
            return Err(Exception::invalid_operation(format!(
                "A circular dependency was detected for the service of type '{}'.\n{}",
                reg.id,
                self.chain(reg_index)
            )));
        }
        let _guard = slot_key.map(BuildGuard::enter);
        match (reg.lifetime, state) {
            (ServiceLifetime::Singleton, Some(state)) => {
                let child = Context {
                    root,
                    scope: state,
                    is_root_scope: true,
                    parent: Some(self),
                    building: Some(reg_index),
                    singleton_owner: Some(reg_index),
                };
                get_or_create(state, reg.slot, || factory(&child, reg.id.key.as_ref())).map(Cow::Borrowed)
            }
            (ServiceLifetime::Scoped, Some(state)) => {
                let child = Context { scope: state, parent: Some(self), building: Some(reg_index), ..*self };
                get_or_create(state, reg.slot, || factory(&child, reg.id.key.as_ref())).map(Cow::Borrowed)
            }
            _ => {
                let child = Context { parent: Some(self), building: Some(reg_index), ..*self };
                factory(&child, reg.id.key.as_ref()).map(Cow::Owned)
            }
        }
    }
}

thread_local! {
    /// The instance slots this thread is currently building, as (scope state, slot).
    static BUILDING: std::cell::RefCell<Vec<(usize, usize)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Marks an instance slot as being built on this thread until dropped (also on panic).
struct BuildGuard {
    key: (usize, usize),
}

impl BuildGuard {
    fn key(state: &ScopeState, slot: usize) -> (usize, usize) {
        (std::ptr::from_ref(state) as usize, slot)
    }

    fn is_active(key: (usize, usize)) -> bool {
        BUILDING.with(|b| b.borrow().contains(&key))
    }

    fn enter(key: (usize, usize)) -> Self {
        BUILDING.with(|b| b.borrow_mut().push(key));
        Self { key }
    }
}

impl Drop for BuildGuard {
    fn drop(&mut self) {
        BUILDING.with(|b| {
            let mut b = b.borrow_mut();
            if let Some(i) = b.iter().rposition(|k| *k == self.key) {
                b.remove(i);
            }
        });
    }
}

fn get_or_create(
    state: &ScopeState,
    slot: usize,
    create: impl FnOnce() -> Result<ServiceInstance>,
) -> Result<&ServiceInstance> {
    let slot_ref = &state.slots[slot];
    if let Some(v) = slot_ref.value.get() {
        return Ok(v);
    }
    // Only one thread builds a given instance; others wait and reuse it.
    let _guard = slot_ref.init.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(v) = slot_ref.value.get() {
        return Ok(v);
    }
    let instance = create()?;
    state.created.lock().unwrap_or_else(|e| e.into_inner()).push(instance.clone());
    Ok(slot_ref.value.get_or_init(|| instance))
}

impl IServiceProvider for Context<'_> {
    fn resolve(&self, id: &ServiceIdentifier) -> Result<Option<Cow<'_, ServiceInstance>>> {
        match self.root.lookup(id).last() {
            Some(&r) => self.resolve_registration(r).map(Some),
            None if Root::is_builtin(id) => Ok(Some(Cow::Owned(self.root.builtin()))),
            None => Ok(None),
        }
    }

    fn resolve_all(&self, id: &ServiceIdentifier) -> Result<Vec<ServiceInstance>> {
        let regs = self.root.lookup(id);
        if regs.is_empty() && Root::is_builtin(id) {
            return Ok(vec![self.root.builtin()]);
        }
        regs.iter().map(|&r| self.resolve_registration(r).map(Cow::into_owned)).collect()
    }

    fn is_service(&self, id: &ServiceIdentifier) -> bool {
        !self.root.lookup(id).is_empty() || Root::is_builtin(id)
    }
}

/// The root `IServiceProvider` built from a [`ServiceCollection`].
///
/// Singletons live as long as the provider; dropping it releases them in
/// reverse creation order (the equivalent of `Dispose`). A clone is another
/// reference to the same provider, which lives until the last one is dropped.
#[derive(Clone)]
pub struct ServiceProvider {
    root: Arc<Root>,
}

impl ServiceProvider {
    /// Builds a provider. Prefer
    /// [`build_service_provider`](crate::ServiceCollectionContainerBuilderExtensions::build_service_provider).
    pub fn new(services: &ServiceCollection, options: ServiceProviderOptions) -> Result<Self> {
        let mut registrations = Vec::with_capacity(services.count());
        let mut unkeyed: TypeMap<Vec<usize>> = TypeMap::default();
        let mut keyed: HashMap<ServiceIdentifier, Vec<usize>> = HashMap::new();
        let (mut singletons, mut scoped) = (0usize, 0usize);
        for (index, d) in services.iter().enumerate() {
            let producer = match d.implementation() {
                ServiceImplementation::Type { factory, .. } | ServiceImplementation::Factory(factory) => {
                    Producer::Factory(factory.clone())
                }
                ServiceImplementation::Instance(instance) => Producer::Instance(instance.clone()),
            };
            let slot = match d.lifetime() {
                ServiceLifetime::Singleton => {
                    singletons += 1;
                    singletons - 1
                }
                ServiceLifetime::Scoped => {
                    scoped += 1;
                    scoped - 1
                }
                ServiceLifetime::Transient => 0,
            };
            let id = d.identifier();
            match &id.key {
                None => unkeyed.entry(id.service_type.id()).or_default().push(index),
                Some(_) => keyed.entry(id.clone()).or_default().push(index),
            }
            registrations.push(Registration { id, lifetime: d.lifetime(), producer, slot });
        }
        let root = Arc::new_cyclic(|self_ref| Root {
            registrations,
            unkeyed,
            keyed,
            scoped_count: scoped,
            options,
            singleton_state: ScopeState::new(singletons),
            root_scoped_state: ScopeState::new(scoped),
            self_ref: self_ref.clone(),
        });
        if options.validate_on_build {
            validation::validate(services, &root, options)?;
        }
        let provider = Self { root };
        for callback in provider.get_services::<ProviderBuiltCallback>()? {
            (callback.0)(&provider);
        }
        Ok(provider)
    }

    fn context(&self) -> Context<'_> {
        Context {
            root: &self.root,
            scope: &self.root.singleton_state,
            is_root_scope: true,
            parent: None,
            building: None,
            singleton_owner: None,
        }
    }

    /// `CreateScope()`: a new scope with its own scoped instances.
    pub fn create_scope(&self) -> ServiceScope {
        ServiceScope::new(self.root.clone())
    }
}

impl IServiceProvider for ServiceProvider {
    fn resolve(&self, id: &ServiceIdentifier) -> Result<Option<Cow<'_, ServiceInstance>>> {
        match self.root.lookup(id).last() {
            Some(&r) => self.context().resolve_registration(r).map(Some),
            None if Root::is_builtin(id) => Ok(Some(Cow::Owned(self.root.builtin()))),
            None => Ok(None),
        }
    }
    fn resolve_all(&self, id: &ServiceIdentifier) -> Result<Vec<ServiceInstance>> {
        self.context().resolve_all(id)
    }
    fn is_service(&self, id: &ServiceIdentifier) -> bool {
        self.context().is_service(id)
    }
}

impl std::fmt::Debug for ServiceProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServiceProvider").field("registrations", &self.root.registrations.len()).finish()
    }
}

/// `IServiceScope`: owns the scoped services resolved through it and releases
/// them, in reverse creation order, when dropped.
pub struct ServiceScope {
    root: Arc<Root>,
    state: ScopeState,
}

impl ServiceScope {
    fn new(root: Arc<Root>) -> Self {
        let state = ScopeState::new(root.scoped_count);
        Self { root, state }
    }

    fn context(&self) -> Context<'_> {
        Context {
            root: &self.root,
            scope: &self.state,
            is_root_scope: false,
            parent: None,
            building: None,
            singleton_owner: None,
        }
    }

    /// `ServiceProvider`: this scope as an `IServiceProvider`.
    pub fn service_provider(&self) -> &Self {
        self
    }
}

impl IServiceProvider for ServiceScope {
    fn resolve(&self, id: &ServiceIdentifier) -> Result<Option<Cow<'_, ServiceInstance>>> {
        match self.root.lookup(id).last() {
            Some(&r) => self.context().resolve_registration(r).map(Some),
            None if Root::is_builtin(id) => Ok(Some(Cow::Owned(self.root.builtin()))),
            None => Ok(None),
        }
    }
    fn resolve_all(&self, id: &ServiceIdentifier) -> Result<Vec<ServiceInstance>> {
        self.context().resolve_all(id)
    }
    fn is_service(&self, id: &ServiceIdentifier) -> bool {
        self.context().is_service(id)
    }
}

impl IServiceScope for ServiceScope {
    fn service_provider(&self) -> &dyn IServiceProvider {
        self
    }
}

impl std::fmt::Debug for ServiceScope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ServiceScope")
    }
}

/// The container's `IServiceScopeFactory`. Holds the root weakly, so a
/// singleton that keeps the factory does not keep the container alive.
struct ScopeFactory {
    root: Weak<Root>,
}

impl IServiceScopeFactory for ScopeFactory {
    fn create_scope(&self) -> Result<Box<dyn IServiceScope>> {
        let root = self.root.upgrade().ok_or_else(|| {
            Exception::of_kind(
                ExceptionKind::ObjectDisposedException,
                "Cannot access a disposed object.\nObject name: 'IServiceProvider'.",
            )
        })?;
        Ok(Box::new(ServiceScope::new(root)))
    }
}

#[allow(dead_code)]
fn _assert_send_sync() {
    fn check<T: Send + Sync>() {}
    check::<ServiceProvider>();
    check::<ServiceScope>();
    check::<ServiceKey>();
}
