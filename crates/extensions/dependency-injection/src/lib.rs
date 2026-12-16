//! # rustnet-extensions-dependency-injection
//!
//! `Microsoft.Extensions.DependencyInjection` for Rust: the default
//! container. Register services on a [`ServiceCollection`], build a
//! [`ServiceProvider`], and resolve them from it or from a [`ServiceScope`].
//!
//! ```
//! use rustnet_extensions_dependency_injection::*;
//! use std::sync::Arc;
//!
//! trait IClock: Send + Sync {
//!     fn now(&self) -> u64;
//! }
//!
//! #[derive(Injectable)]
//! #[injectable(implements(dyn IClock))]
//! struct FixedClock;
//! impl IClock for FixedClock {
//!     fn now(&self) -> u64 { 42 }
//! }
//!
//! #[derive(Injectable)]
//! struct Greeter {
//!     clock: Arc<dyn IClock>,
//! }
//!
//! let mut services = ServiceCollection::new();
//! services
//!     .add_singleton::<dyn IClock, FixedClock>()
//!     .add_scoped::<Greeter, Greeter>();
//!
//! let provider = services.build_service_provider_with_options(ServiceProviderOptions::STRICT)?;
//! let scope = provider.create_scope();
//! let greeter = scope.get_required_service::<Greeter>()?;
//! assert_eq!(greeter.clock.now(), 42);
//!
//! // Scoped services are per scope; singletons are shared.
//! assert!(Arc::ptr_eq(&greeter, &scope.get_required_service::<Greeter>()?));
//! assert!(!Arc::ptr_eq(&greeter, &provider.create_scope().get_required_service::<Greeter>()?));
//! # Ok::<(), rustnet_system::Exception>(())
//! ```
//!
//! ## Behaviour
//!
//! - **Lifetimes**: singletons are created once per provider, scoped
//!   services once per scope, transients on every resolution. Creation is
//!   thread-safe and each singleton or scoped instance is built exactly once.
//! - **Last registration wins** for `get_service`; `get_services` returns
//!   every registration in order.
//! - **Disposal**: a scope (or the provider, for singletons) owns the
//!   instances it created and releases them in reverse creation order when
//!   dropped, so `Drop` impls run like .NET's `Dispose`. Instances passed to
//!   `add_singleton_instance` are shared with the caller, as in .NET.
//! - **Validation** ([`ServiceProviderOptions`]): `validate_scopes` rejects
//!   scoped services resolved from the root or captured by singletons;
//!   `validate_on_build` checks every type registration's dependencies up
//!   front, reporting all problems in one `AggregateException`.
//! - **Cycles** are reported as `InvalidOperationException` with the
//!   chain, both at resolution time and by `validate_on_build`. Resolution
//!   also reports a singleton or scoped instance that re-enters itself
//!   through a scope created inside a factory. As in .NET, a factory that
//!   recursively resolves its own registration through a *new* scope (or a
//!   transient that resolves itself through a captured provider) recurses
//!   instead, because each step legitimately builds a different instance. The one
//!   case that cannot be reported is a singleton cycle split across two
//!   threads that each start from a different end of it at the same moment
//!   (each waits for the other's instance), as in any lazily initialised
//!   container; `validate_on_build` finds such cycles in type registrations.
//! - **Built-ins**: `dyn IServiceScopeFactory` is always resolvable.

mod provider;
mod validation;

pub use provider::{ServiceProvider, ServiceProviderOptions, ServiceScope};
pub use rustnet_extensions_dependency_injection_abstractions::*;

/// The abstractions crate, for paths like `abstractions::ServiceCast`.
pub use rustnet_extensions_dependency_injection_abstractions as abstractions;

/// `ServiceCollectionContainerBuilderExtensions`: `services.BuildServiceProvider()`.
pub trait ServiceCollectionContainerBuilderExtensions {
    /// `BuildServiceProvider()` with default options (no validation).
    fn build_service_provider(&self) -> rustnet_system::Result<ServiceProvider>;

    /// `BuildServiceProvider(options)`: fails with an `AggregateException`
    /// when `validate_on_build` finds problems.
    fn build_service_provider_with_options(
        &self,
        options: ServiceProviderOptions,
    ) -> rustnet_system::Result<ServiceProvider>;
}

impl ServiceCollectionContainerBuilderExtensions for ServiceCollection {
    fn build_service_provider(&self) -> rustnet_system::Result<ServiceProvider> {
        ServiceProvider::new(self, ServiceProviderOptions::default())
    }

    fn build_service_provider_with_options(
        &self,
        options: ServiceProviderOptions,
    ) -> rustnet_system::Result<ServiceProvider> {
        ServiceProvider::new(self, options)
    }
}
