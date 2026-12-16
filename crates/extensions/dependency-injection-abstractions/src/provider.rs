//! `IServiceProvider` and the traits services implement to be constructed by it.

use crate::{ServiceIdentifier, ServiceKey, ServiceType};
use rustnet_system::{Exception, Result};
use std::any::Any;
use std::borrow::Cow;
use std::sync::Arc;

/// A resolved service, type-erased. Holds an `Arc<TService>` for the
/// service type it was resolved as; cloning it is one atomic increment.
#[derive(Clone)]
pub struct ServiceInstance(Arc<dyn Any + Send + Sync>);

impl ServiceInstance {
    /// Wraps a service resolved as `TService`.
    pub fn new<TService: ?Sized + Send + Sync + 'static>(service: Arc<TService>) -> Self {
        Self(Arc::new(service))
    }

    /// The service as `Arc<TService>`, or `None` if it was registered for
    /// another service type.
    pub fn downcast<TService: ?Sized + Send + Sync + 'static>(&self) -> Option<Arc<TService>> {
        self.0.downcast_ref::<Arc<TService>>().cloned()
    }
}

impl std::fmt::Debug for ServiceInstance {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ServiceInstance")
    }
}

/// `System.IServiceProvider`: resolves services.
///
/// This trait is object-safe and works on type-erased
/// [`ServiceIdentifier`]s; call the typed methods of [`ServiceProviderExt`]
/// (`get_service::<T>()`, `get_required_service::<T>()`, ...) instead.
pub trait IServiceProvider: Send + Sync {
    /// Resolves the last registration for `id`. `Ok(None)` when nothing is
    /// registered; `Err` when construction fails. Cached instances
    /// (singletons, scoped) are returned borrowed, so resolving them costs a
    /// single reference-count increment in the typed accessors.
    fn resolve(&self, id: &ServiceIdentifier) -> Result<Option<Cow<'_, ServiceInstance>>>;

    /// Resolves every registration for `id`, in registration order.
    fn resolve_all(&self, id: &ServiceIdentifier) -> Result<Vec<ServiceInstance>>;

    /// `IServiceProviderIsService.IsService(type)`: whether `id` can be resolved.
    fn is_service(&self, id: &ServiceIdentifier) -> bool;
}

fn downcast_failure(id: &ServiceIdentifier) -> Exception {
    Exception::invalid_operation(format!("The service registered for '{id}' has a different type than requested."))
}

/// The generic `IServiceProvider` extension methods
/// (`ServiceProviderServiceExtensions` in .NET).
pub trait ServiceProviderExt: IServiceProvider {
    /// `GetService<T>()`: `Ok(None)` when `T` is not registered.
    fn get_service<T: ?Sized + Send + Sync + 'static>(&self) -> Result<Option<Arc<T>>> {
        let id = ServiceIdentifier::of::<T>();
        match self.resolve(&id)? {
            Some(s) => s.downcast::<T>().map(Some).ok_or_else(|| downcast_failure(&id)),
            None => Ok(None),
        }
    }

    /// `GetRequiredService<T>()`: fails with `InvalidOperationException`
    /// when `T` is not registered.
    fn get_required_service<T: ?Sized + Send + Sync + 'static>(&self) -> Result<Arc<T>> {
        let id = ServiceIdentifier::of::<T>();
        self.get_service::<T>()?.ok_or_else(|| no_service(&id))
    }

    /// `GetServices<T>()`: every registration, in order.
    fn get_services<T: ?Sized + Send + Sync + 'static>(&self) -> Result<Vec<Arc<T>>> {
        let id = ServiceIdentifier::of::<T>();
        self.resolve_all(&id)?.iter().map(|s| s.downcast::<T>().ok_or_else(|| downcast_failure(&id))).collect()
    }

    /// `GetKeyedService<T>(key)`
    fn get_keyed_service<T: ?Sized + Send + Sync + 'static>(
        &self,
        key: impl Into<ServiceKey>,
    ) -> Result<Option<Arc<T>>> {
        let id = ServiceIdentifier::keyed::<T>(key);
        match self.resolve(&id)? {
            Some(s) => s.downcast::<T>().map(Some).ok_or_else(|| downcast_failure(&id)),
            None => Ok(None),
        }
    }

    /// `GetRequiredKeyedService<T>(key)`
    fn get_required_keyed_service<T: ?Sized + Send + Sync + 'static>(
        &self,
        key: impl Into<ServiceKey>,
    ) -> Result<Arc<T>> {
        let id = ServiceIdentifier::keyed::<T>(key);
        match self.resolve(&id)? {
            Some(s) => s.downcast::<T>().ok_or_else(|| downcast_failure(&id)),
            None => Err(no_service(&id)),
        }
    }

    /// `GetKeyedServices<T>(key)`
    fn get_keyed_services<T: ?Sized + Send + Sync + 'static>(&self, key: impl Into<ServiceKey>) -> Result<Vec<Arc<T>>> {
        let id = ServiceIdentifier::keyed::<T>(key);
        self.resolve_all(&id)?.iter().map(|s| s.downcast::<T>().ok_or_else(|| downcast_failure(&id))).collect()
    }

    /// `IServiceProviderIsService.IsService(typeof(T))`
    fn is_service_of<T: ?Sized + 'static>(&self) -> bool {
        self.is_service(&ServiceIdentifier::of::<T>())
    }

    /// `CreateScope()`: resolves [`IServiceScopeFactory`] and creates a scope.
    fn create_scope(&self) -> Result<Box<dyn IServiceScope>> {
        self.get_required_service::<dyn IServiceScopeFactory>()?.create_scope()
    }
}

impl<P: IServiceProvider + ?Sized> ServiceProviderExt for P {}

/// The exception .NET throws when a required service is missing.
pub fn no_service(id: &ServiceIdentifier) -> Exception {
    Exception::invalid_operation(format!("No service for type '{id}' has been registered."))
}

/// `IServiceScope`: a scope whose scoped services are released when it is dropped
/// (the equivalent of `Dispose`).
pub trait IServiceScope: Send + Sync {
    /// `ServiceProvider`: resolves services within this scope.
    fn service_provider(&self) -> &dyn IServiceProvider;
}

/// `IServiceScopeFactory`: creates scopes. Always registered by the container.
pub trait IServiceScopeFactory: Send + Sync {
    /// `CreateScope()`
    fn create_scope(&self) -> Result<Box<dyn IServiceScope>>;
}

/// How a constructor dependency is requested.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DependencyKind {
    /// `Arc<T>`: must be registered.
    Required,
    /// `Option<Arc<T>>`: may be missing.
    Optional,
    /// `Vec<Arc<T>>`: all registrations (`IEnumerable<T>`).
    All,
}

/// One constructor dependency of an [`Injectable`] type, used by
/// `ValidateOnBuild` to find missing services, cycles and captive
/// dependencies before anything is resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dependency {
    /// What is requested.
    pub id: ServiceIdentifier,
    /// How it is requested.
    pub kind: DependencyKind,
}

impl Dependency {
    /// A dependency on `T`.
    pub fn of<T: ?Sized + 'static>(kind: DependencyKind, key: Option<ServiceKey>) -> Self {
        Self { id: ServiceIdentifier { service_type: ServiceType::of::<T>(), key }, kind }
    }
}

/// A type the container can construct: the equivalent of a .NET class with an
/// injectable constructor. Usually derived with `#[derive(Injectable)]`.
///
/// ```
/// use rustnet_extensions_dependency_injection_abstractions::*;
/// use std::sync::Arc;
///
/// struct Clock;
/// struct Greeter { clock: Arc<Clock> }
///
/// impl Injectable for Greeter {
///     fn create(services: &dyn IServiceProvider) -> rustnet_system::Result<Self> {
///         Ok(Greeter { clock: services.get_required_service::<Clock>()? })
///     }
///     fn dependencies() -> Vec<Dependency> {
///         vec![Dependency::of::<Clock>(DependencyKind::Required, None)]
///     }
/// }
/// ```
pub trait Injectable: Sized + Send + Sync + 'static {
    /// The constructor: resolves dependencies from `services`.
    fn create(services: &dyn IServiceProvider) -> Result<Self>;

    /// The dependencies `create` resolves, for build-time validation.
    /// Defaults to none (validation then skips this type).
    fn dependencies() -> Vec<Dependency> {
        Vec::new()
    }
}

/// A constructor field that is built from the provider rather than resolved
/// as a registered `Arc<T>`: the extension point for services that .NET
/// registers as open generics, which Rust cannot register once for every `T`.
///
/// `#[derive(Injectable)]` uses it for any field that is not `Arc<T>`,
/// `Option<Arc<T>>` or `Vec<Arc<T>>`. Logging implements it for `Logger<T>`
/// (.NET's `ILogger<T>`), so a service declares `logger: Logger<OrderService>`.
///
/// ```
/// use rustnet_extensions_dependency_injection_abstractions::*;
/// use std::marker::PhantomData;
/// use std::sync::Arc;
///
/// pub struct Clock;
///
/// /// `IClockFor<T>`: a per-type view over the shared clock.
/// pub struct ClockFor<T> { clock: Arc<Clock>, _of: PhantomData<fn() -> T> }
///
/// impl<T> FromServiceProvider for ClockFor<T> {
///     fn from_service_provider(services: &dyn IServiceProvider) -> rustnet_system::Result<Self> {
///         Ok(ClockFor { clock: services.get_required_service::<Clock>()?, _of: PhantomData })
///     }
///     fn dependencies() -> Vec<Dependency> {
///         vec![Dependency::of::<Clock>(DependencyKind::Required, None)]
///     }
/// }
///
/// #[derive(Injectable)]
/// struct OrderService { clock: ClockFor<OrderService> }
/// assert_eq!(OrderService::dependencies().len(), 1);
/// ```
#[diagnostic::on_unimplemented(
    message = "`{Self}` cannot be injected",
    label = "injected fields must be Arc<T>, Option<Arc<T>>, Vec<Arc<T>> or a FromServiceProvider type",
    note = "mark fields that are not dependencies #[inject(default)]"
)]
pub trait FromServiceProvider: Sized {
    /// Builds the value from `services`.
    fn from_service_provider(services: &dyn IServiceProvider) -> Result<Self>;

    /// The services `from_service_provider` resolves, so `validate_on_build`
    /// can report a missing registration (for example a missing
    /// `add_logging`) before anything is resolved. Defaults to none.
    fn dependencies() -> Vec<Dependency> {
        Vec::new()
    }
}

/// Converts an implementation into the service type it is registered as:
/// `Arc<Greeter>` into `Arc<dyn IGreeter>`. Every type casts to itself;
/// casts to trait objects come from `#[injectable(implements(dyn IGreeter))]`
/// or [`implements!`](crate::implements).
pub trait ServiceCast<TService: ?Sized> {
    /// Performs the (free) unsizing conversion.
    fn cast(self: Arc<Self>) -> Arc<TService>;
}

impl<T: ?Sized> ServiceCast<T> for T {
    fn cast(self: Arc<Self>) -> Arc<T> {
        self
    }
}

/// Declares which service interfaces (`dyn Trait`s) a type implements, so it
/// can be registered as them: `implements!(SmtpSender: dyn IEmailSender, dyn IHealthCheck);`
#[macro_export]
macro_rules! implements {
    ($ty:ty : $($svc:ty),+ $(,)?) => {
        $(
            impl $crate::ServiceCast<$svc> for $ty {
                fn cast(self: ::std::sync::Arc<Self>) -> ::std::sync::Arc<$svc> {
                    self
                }
            }
        )+
    };
}
