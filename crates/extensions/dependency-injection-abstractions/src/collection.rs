//! `IServiceCollection`.

use crate::{
    IServiceProvider, Injectable, ServiceCast, ServiceDescriptor, ServiceIdentifier, ServiceKey, ServiceLifetime,
};
use rustnet_system::{Exception, Result};
use std::sync::Arc;

/// `IServiceCollection`: the list of registrations a provider is built from.
///
/// Packages add their services the .NET way, with an extension method. In
/// Rust that is an extension trait implemented for `ServiceCollection`:
///
/// ```
/// use rustnet_extensions_dependency_injection_abstractions::*;
/// use std::sync::Arc;
///
/// // In a hypothetical `rustnet-extensions-caching` crate:
/// pub trait IMemoryCache: Send + Sync {}
/// struct MemoryCache;
/// impl IMemoryCache for MemoryCache {}
///
/// pub trait MemoryCacheServiceCollectionExtensions {
///     /// `services.AddMemoryCache()`
///     fn add_memory_cache(&mut self) -> &mut Self;
/// }
///
/// impl MemoryCacheServiceCollectionExtensions for ServiceCollection {
///     fn add_memory_cache(&mut self) -> &mut Self {
///         self.try_add_singleton_factory::<dyn IMemoryCache, _>(|_| Ok(Arc::new(MemoryCache)))
///     }
/// }
///
/// // In the app:
/// let mut services = ServiceCollection::new();
/// services.add_memory_cache().add_memory_cache(); // idempotent, like .NET
/// assert_eq!(services.count(), 1);
/// ```
#[derive(Debug, Clone, Default)]
pub struct ServiceCollection {
    descriptors: Vec<ServiceDescriptor>,
}

macro_rules! lifetime_methods {
    ($lifetime:expr, $add:ident, $add_factory:ident, $add_keyed:ident, $add_keyed_factory:ident,
     $try_add:ident, $try_add_factory:ident, $try_add_keyed:ident, $name:literal) => {
        #[doc = concat!("`Add", $name, "<TService, TImplementation>()`")]
        pub fn $add<TService, TImpl>(&mut self) -> &mut Self
        where
            TService: ?Sized + Send + Sync + 'static,
            TImpl: Injectable + ServiceCast<TService>,
        {
            self.add(ServiceDescriptor::describe::<TService, TImpl>($lifetime))
        }

        #[doc = concat!("`Add", $name, "<TService>(sp => ...)`")]
        pub fn $add_factory<TService, F>(&mut self, factory: F) -> &mut Self
        where
            TService: ?Sized + Send + Sync + 'static,
            F: Fn(&dyn IServiceProvider) -> Result<Arc<TService>> + Send + Sync + 'static,
        {
            self.add(ServiceDescriptor::from_factory::<TService, _>($lifetime, None, move |sp, _| factory(sp)))
        }

        #[doc = concat!("`AddKeyed", $name, "<TService, TImplementation>(key)`")]
        pub fn $add_keyed<TService, TImpl>(&mut self, key: impl Into<ServiceKey>) -> &mut Self
        where
            TService: ?Sized + Send + Sync + 'static,
            TImpl: Injectable + ServiceCast<TService>,
        {
            self.add(ServiceDescriptor::describe_keyed::<TService, TImpl>($lifetime, Some(key.into())))
        }

        #[doc = concat!("`AddKeyed", $name, "<TService>(key, (sp, key) => ...)`")]
        pub fn $add_keyed_factory<TService, F>(&mut self, key: impl Into<ServiceKey>, factory: F) -> &mut Self
        where
            TService: ?Sized + Send + Sync + 'static,
            F: Fn(&dyn IServiceProvider, &ServiceKey) -> Result<Arc<TService>> + Send + Sync + 'static,
        {
            self.add(ServiceDescriptor::from_factory::<TService, _>($lifetime, Some(key.into()), move |sp, key| {
                factory(sp, key.expect("keyed descriptors always pass their key"))
            }))
        }

        #[doc = concat!("`TryAdd", $name, "<TService, TImplementation>()`: adds only if `TService` has no registration yet.")]
        pub fn $try_add<TService, TImpl>(&mut self) -> &mut Self
        where
            TService: ?Sized + Send + Sync + 'static,
            TImpl: Injectable + ServiceCast<TService>,
        {
            self.try_add(ServiceDescriptor::describe::<TService, TImpl>($lifetime))
        }

        #[doc = concat!("`TryAdd", $name, "<TService>(sp => ...)`")]
        pub fn $try_add_factory<TService, F>(&mut self, factory: F) -> &mut Self
        where
            TService: ?Sized + Send + Sync + 'static,
            F: Fn(&dyn IServiceProvider) -> Result<Arc<TService>> + Send + Sync + 'static,
        {
            if self.contains_identifier(&ServiceIdentifier::of::<TService>()) {
                return self;
            }
            self.$add_factory::<TService, F>(factory)
        }

        #[doc = concat!("`TryAddKeyed", $name, "<TService, TImplementation>(key)`")]
        pub fn $try_add_keyed<TService, TImpl>(&mut self, key: impl Into<ServiceKey>) -> &mut Self
        where
            TService: ?Sized + Send + Sync + 'static,
            TImpl: Injectable + ServiceCast<TService>,
        {
            self.try_add(ServiceDescriptor::describe_keyed::<TService, TImpl>($lifetime, Some(key.into())))
        }
    };
}

impl ServiceCollection {
    /// `new ServiceCollection()`
    pub fn new() -> Self {
        Self::default()
    }

    /// `Count`
    pub fn count(&self) -> usize {
        self.descriptors.len()
    }

    /// The registrations, in order.
    pub fn descriptors(&self) -> &[ServiceDescriptor] {
        &self.descriptors
    }

    /// Enumerates the registrations.
    pub fn iter(&self) -> std::slice::Iter<'_, ServiceDescriptor> {
        self.descriptors.iter()
    }

    /// `Add(descriptor)`
    pub fn add(&mut self, descriptor: ServiceDescriptor) -> &mut Self {
        self.descriptors.push(descriptor);
        self
    }

    /// `TryAdd(descriptor)`: adds only if the service type (and key) has no
    /// registration yet.
    pub fn try_add(&mut self, descriptor: ServiceDescriptor) -> &mut Self {
        if !self.contains_identifier(&descriptor.identifier()) {
            self.descriptors.push(descriptor);
        }
        self
    }

    /// `TryAddEnumerable(descriptor)`: adds unless the same implementation
    /// type is already registered for the service type, so several packages
    /// can contribute to `GetServices<T>()` without duplicates.
    ///
    /// Fails with `ArgumentException` for factory or instance descriptors,
    /// whose implementation type is unknown.
    pub fn try_add_enumerable(&mut self, descriptor: ServiceDescriptor) -> Result<&mut Self> {
        let Some(implementation_type) = descriptor.implementation_type() else {
            return Err(Exception::argument(
                "descriptor",
                format!(
                    "Implementation type cannot be determined for '{}' because it is registered with a factory or instance. Register it with an implementation type to use TryAddEnumerable.",
                    descriptor.service_type()
                ),
            ));
        };
        let id = descriptor.identifier();
        let exists = self
            .descriptors
            .iter()
            .any(|d| d.identifier() == id && d.implementation_type() == Some(implementation_type));
        if !exists {
            self.descriptors.push(descriptor);
        }
        Ok(self)
    }

    /// `Replace(descriptor)`: removes the first registration with the same
    /// service type and key, then adds `descriptor`.
    pub fn replace(&mut self, descriptor: ServiceDescriptor) -> &mut Self {
        let id = descriptor.identifier();
        if let Some(i) = self.descriptors.iter().position(|d| d.identifier() == id) {
            self.descriptors.remove(i);
        }
        self.descriptors.push(descriptor);
        self
    }

    /// `RemoveAll<TService>()`: removes every unkeyed registration of `TService`.
    pub fn remove_all<TService: ?Sized + 'static>(&mut self) -> &mut Self {
        let id = ServiceIdentifier::of::<TService>();
        self.descriptors.retain(|d| d.identifier() != id);
        self
    }

    /// `RemoveAllKeyed<TService>(key)`
    pub fn remove_all_keyed<TService: ?Sized + 'static>(&mut self, key: impl Into<ServiceKey>) -> &mut Self {
        let id = ServiceIdentifier::keyed::<TService>(key);
        self.descriptors.retain(|d| d.identifier() != id);
        self
    }

    /// Whether `TService` has an unkeyed registration.
    pub fn contains<TService: ?Sized + 'static>(&self) -> bool {
        self.contains_identifier(&ServiceIdentifier::of::<TService>())
    }

    fn contains_identifier(&self, id: &ServiceIdentifier) -> bool {
        self.descriptors.iter().any(|d| d.service_type() == id.service_type && d.service_key() == id.key.as_ref())
    }

    /// `Clear()`
    pub fn clear(&mut self) {
        self.descriptors.clear();
    }

    /// `RemoveAt(index)`
    pub fn remove_at(&mut self, index: usize) -> Result<ServiceDescriptor> {
        if index >= self.descriptors.len() {
            return Err(Exception::argument_out_of_range(
                "index",
                "Index was out of range. Must be non-negative and less than the size of the collection.",
            ));
        }
        Ok(self.descriptors.remove(index))
    }

    lifetime_methods!(
        ServiceLifetime::Singleton,
        add_singleton,
        add_singleton_factory,
        add_keyed_singleton,
        add_keyed_singleton_factory,
        try_add_singleton,
        try_add_singleton_factory,
        try_add_keyed_singleton,
        "Singleton"
    );
    lifetime_methods!(
        ServiceLifetime::Scoped,
        add_scoped,
        add_scoped_factory,
        add_keyed_scoped,
        add_keyed_scoped_factory,
        try_add_scoped,
        try_add_scoped_factory,
        try_add_keyed_scoped,
        "Scoped"
    );
    lifetime_methods!(
        ServiceLifetime::Transient,
        add_transient,
        add_transient_factory,
        add_keyed_transient,
        add_keyed_transient_factory,
        try_add_transient,
        try_add_transient_factory,
        try_add_keyed_transient,
        "Transient"
    );

    /// `AddSingleton<TService>(instance)`
    pub fn add_singleton_instance<TService>(&mut self, instance: Arc<TService>) -> &mut Self
    where
        TService: ?Sized + Send + Sync + 'static,
    {
        self.add(ServiceDescriptor::from_instance::<TService>(None, instance))
    }

    /// `AddKeyedSingleton<TService>(key, instance)`
    pub fn add_keyed_singleton_instance<TService>(
        &mut self,
        key: impl Into<ServiceKey>,
        instance: Arc<TService>,
    ) -> &mut Self
    where
        TService: ?Sized + Send + Sync + 'static,
    {
        self.add(ServiceDescriptor::from_instance::<TService>(Some(key.into()), instance))
    }

    /// `TryAddSingleton<TService>(instance)`
    pub fn try_add_singleton_instance<TService>(&mut self, instance: Arc<TService>) -> &mut Self
    where
        TService: ?Sized + Send + Sync + 'static,
    {
        self.try_add(ServiceDescriptor::from_instance::<TService>(None, instance))
    }
}

impl<'a> IntoIterator for &'a ServiceCollection {
    type Item = &'a ServiceDescriptor;
    type IntoIter = std::slice::Iter<'a, ServiceDescriptor>;
    fn into_iter(self) -> Self::IntoIter {
        self.descriptors.iter()
    }
}

impl Extend<ServiceDescriptor> for ServiceCollection {
    fn extend<I: IntoIterator<Item = ServiceDescriptor>>(&mut self, iter: I) {
        self.descriptors.extend(iter);
    }
}

impl FromIterator<ServiceDescriptor> for ServiceCollection {
    fn from_iter<I: IntoIterator<Item = ServiceDescriptor>>(iter: I) -> Self {
        Self { descriptors: iter.into_iter().collect() }
    }
}
