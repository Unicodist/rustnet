//! `ServiceDescriptor` and `ServiceLifetime`.

use crate::{
    Dependency, IServiceProvider, Injectable, ServiceCast, ServiceIdentifier, ServiceInstance, ServiceKey, ServiceType,
};
use rustnet_system::Result;
use std::fmt;
use std::sync::Arc;

/// `ServiceLifetime`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ServiceLifetime {
    /// One instance for the root provider and all its scopes.
    Singleton,
    /// One instance per scope.
    Scoped,
    /// A new instance on every resolution.
    Transient,
}

impl fmt::Display for ServiceLifetime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Singleton => "Singleton",
            Self::Scoped => "Scoped",
            Self::Transient => "Transient",
        })
    }
}

/// A factory that builds a service from the provider and its key.
pub type ServiceFactory =
    Arc<dyn Fn(&dyn IServiceProvider, Option<&ServiceKey>) -> Result<ServiceInstance> + Send + Sync>;

/// How a descriptor produces its service.
#[derive(Clone)]
pub enum ServiceImplementation {
    /// `ImplementationType`: constructed through [`Injectable`].
    Type {
        /// The implementation type, for diagnostics and `TryAddEnumerable`.
        implementation_type: ServiceType,
        /// Calls `Injectable::create` and casts to the service type.
        factory: ServiceFactory,
        /// The constructor's dependencies, for validation.
        dependencies: Vec<Dependency>,
    },
    /// `ImplementationFactory`
    Factory(ServiceFactory),
    /// `ImplementationInstance` (singletons only).
    Instance(ServiceInstance),
}

impl fmt::Debug for ServiceImplementation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Type { implementation_type, .. } => write!(f, "Type({implementation_type})"),
            Self::Factory(_) => f.write_str("Factory"),
            Self::Instance(_) => f.write_str("Instance"),
        }
    }
}

/// `ServiceDescriptor`: one registration in a [`ServiceCollection`](crate::ServiceCollection).
#[derive(Debug, Clone)]
pub struct ServiceDescriptor {
    service_type: ServiceType,
    key: Option<ServiceKey>,
    lifetime: ServiceLifetime,
    implementation: ServiceImplementation,
}

impl ServiceDescriptor {
    /// `ServiceDescriptor.Describe(typeof(TService), typeof(TImpl), lifetime)`
    pub fn describe<TService, TImpl>(lifetime: ServiceLifetime) -> Self
    where
        TService: ?Sized + Send + Sync + 'static,
        TImpl: Injectable + ServiceCast<TService>,
    {
        Self::describe_keyed::<TService, TImpl>(lifetime, None)
    }

    /// The keyed form of [`describe`](Self::describe).
    pub fn describe_keyed<TService, TImpl>(lifetime: ServiceLifetime, key: Option<ServiceKey>) -> Self
    where
        TService: ?Sized + Send + Sync + 'static,
        TImpl: Injectable + ServiceCast<TService>,
    {
        Self::describe_with_cast::<TService, TImpl>(lifetime, key, <TImpl as ServiceCast<TService>>::cast)
    }

    /// A type registration whose conversion to the service type is passed in
    /// explicitly instead of coming from [`ServiceCast`].
    ///
    /// Packages use it to register implementations of their own interfaces
    /// generically (`AddHostedService<T>()` registers any `T: IHostedService`
    /// as `dyn IHostedService`), where Rust's orphan rule rules out a blanket
    /// `ServiceCast` impl. The descriptor keeps `TImpl` as its
    /// implementation type, so `TryAddEnumerable` and `ValidateOnBuild` treat
    /// it like [`describe`](Self::describe).
    pub fn describe_with_cast<TService, TImpl>(
        lifetime: ServiceLifetime,
        key: Option<ServiceKey>,
        cast: fn(Arc<TImpl>) -> Arc<TService>,
    ) -> Self
    where
        TService: ?Sized + Send + Sync + 'static,
        TImpl: Injectable,
    {
        let factory: ServiceFactory = Arc::new(move |services: &dyn IServiceProvider, _key: Option<&ServiceKey>| {
            let instance = Arc::new(TImpl::create(services)?);
            Ok(ServiceInstance::new::<TService>(cast(instance)))
        });
        Self {
            service_type: ServiceType::of::<TService>(),
            key,
            lifetime,
            implementation: ServiceImplementation::Type {
                implementation_type: ServiceType::of::<TImpl>(),
                factory,
                dependencies: TImpl::dependencies(),
            },
        }
    }

    /// A descriptor built by `factory`.
    pub fn from_factory<TService, F>(lifetime: ServiceLifetime, key: Option<ServiceKey>, factory: F) -> Self
    where
        TService: ?Sized + Send + Sync + 'static,
        F: Fn(&dyn IServiceProvider, Option<&ServiceKey>) -> Result<Arc<TService>> + Send + Sync + 'static,
    {
        let factory: ServiceFactory = Arc::new(move |services: &dyn IServiceProvider, key: Option<&ServiceKey>| {
            Ok(ServiceInstance::new::<TService>(factory(services, key)?))
        });
        Self {
            service_type: ServiceType::of::<TService>(),
            key,
            lifetime,
            implementation: ServiceImplementation::Factory(factory),
        }
    }

    /// A singleton descriptor for an existing instance.
    pub fn from_instance<TService>(key: Option<ServiceKey>, instance: Arc<TService>) -> Self
    where
        TService: ?Sized + Send + Sync + 'static,
    {
        Self {
            service_type: ServiceType::of::<TService>(),
            key,
            lifetime: ServiceLifetime::Singleton,
            implementation: ServiceImplementation::Instance(ServiceInstance::new(instance)),
        }
    }

    /// `ServiceDescriptor.Singleton<TService, TImpl>()`
    pub fn singleton<TService, TImpl>() -> Self
    where
        TService: ?Sized + Send + Sync + 'static,
        TImpl: Injectable + ServiceCast<TService>,
    {
        Self::describe::<TService, TImpl>(ServiceLifetime::Singleton)
    }

    /// `ServiceDescriptor.Scoped<TService, TImpl>()`
    pub fn scoped<TService, TImpl>() -> Self
    where
        TService: ?Sized + Send + Sync + 'static,
        TImpl: Injectable + ServiceCast<TService>,
    {
        Self::describe::<TService, TImpl>(ServiceLifetime::Scoped)
    }

    /// `ServiceDescriptor.Transient<TService, TImpl>()`
    pub fn transient<TService, TImpl>() -> Self
    where
        TService: ?Sized + Send + Sync + 'static,
        TImpl: Injectable + ServiceCast<TService>,
    {
        Self::describe::<TService, TImpl>(ServiceLifetime::Transient)
    }

    /// `ServiceType`
    pub fn service_type(&self) -> ServiceType {
        self.service_type
    }
    /// `ServiceKey`
    pub fn service_key(&self) -> Option<&ServiceKey> {
        self.key.as_ref()
    }
    /// `IsKeyedService`
    pub fn is_keyed_service(&self) -> bool {
        self.key.is_some()
    }
    /// The type and key this descriptor answers.
    pub fn identifier(&self) -> ServiceIdentifier {
        ServiceIdentifier { service_type: self.service_type, key: self.key.clone() }
    }
    /// `Lifetime`
    pub fn lifetime(&self) -> ServiceLifetime {
        self.lifetime
    }
    /// How the service is produced.
    pub fn implementation(&self) -> &ServiceImplementation {
        &self.implementation
    }
    /// `ImplementationType`, when registered by type.
    pub fn implementation_type(&self) -> Option<ServiceType> {
        match &self.implementation {
            ServiceImplementation::Type { implementation_type, .. } => Some(*implementation_type),
            _ => None,
        }
    }
}

impl fmt::Display for ServiceDescriptor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ServiceType: {} Lifetime: {} ", self.identifier(), self.lifetime)?;
        match &self.implementation {
            ServiceImplementation::Type { implementation_type, .. } => {
                write!(f, "ImplementationType: {implementation_type}")
            }
            ServiceImplementation::Factory(_) => f.write_str("ImplementationFactory"),
            ServiceImplementation::Instance(_) => f.write_str("ImplementationInstance"),
        }
    }
}
