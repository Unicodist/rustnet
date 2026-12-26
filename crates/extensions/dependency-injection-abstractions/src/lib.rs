//! # rustnet-extensions-dependency-injection-abstractions
//!
//! `Microsoft.Extensions.DependencyInjection.Abstractions` for Rust: the
//! types a library needs to register and consume services, without
//! depending on a container implementation.
//!
//! | .NET | rustnet |
//! |---|---|
//! | `IServiceCollection` | [`ServiceCollection`] |
//! | `ServiceDescriptor`, `ServiceLifetime` | [`ServiceDescriptor`], [`ServiceLifetime`] |
//! | `IServiceProvider` | [`IServiceProvider`] + [`ServiceProviderExt`] |
//! | `IServiceScope`, `IServiceScopeFactory` | [`IServiceScope`], [`IServiceScopeFactory`] |
//! | `IServiceProviderIsService` | [`IServiceProvider::is_service`] |
//! | `[FromKeyedServices]` keys | [`ServiceKey`] |
//! | a class with an injectable constructor | [`Injectable`] (usually derived) |
//! | `class Greeter : IGreeter` | [`ServiceCast`] / [`implements!`] |
//! | open generics such as `ILogger<T>` | [`FromServiceProvider`] fields |
//! | `ActivatorUtilities.CreateInstance<T>` | [`ActivatorUtilities::create_instance`] |
//! | extra `TDep` type parameters, `[FromServices]` | [`FromServiceProvider`] |
//!
//! ## `#[derive(Injectable)]` errors
//!
//! Fields must be injectable or opt out:
//!
//! ```compile_fail
//! use rustnet_extensions_dependency_injection_abstractions::Injectable;
//! #[derive(Injectable)]
//! struct Bad { name: String } // error: `String` cannot be injected (not Arc<T>, Option<Arc<T>>, Vec<Arc<T>>
//!                             // or FromServiceProvider); use #[inject(default)]
//! ```
//!
//! Keys apply only to `Arc<T>`, `Option<Arc<T>>` and `Vec<Arc<T>>` fields:
//!
//! ```compile_fail
//! use rustnet_extensions_dependency_injection_abstractions::*;
//! struct Tag;
//! impl FromServiceProvider for Tag {
//!     fn from_service_provider(_: &dyn IServiceProvider) -> rustnet_system::Result<Self> { Ok(Tag) }
//! }
//! #[derive(Injectable)]
//! struct Bad { #[inject(key = "a")] tag: Tag } // error: `key` needs an Arc<T>, Option<Arc<T>> or Vec<Arc<T>> field
//! ```
//!
//! Interfaces must be declared before registering a type as one:
//!
//! ```compile_fail
//! use rustnet_extensions_dependency_injection_abstractions::*;
//! trait IClock: Send + Sync {}
//! #[derive(Injectable)]
//! struct Clock;
//! impl IClock for Clock {}
//! let mut services = ServiceCollection::new();
//! services.add_singleton::<dyn IClock, Clock>(); // error: needs #[injectable(implements(dyn IClock))]
//! ```
//!
//! Services are shared as `Arc<T>`, where `T` is a concrete type or a
//! `dyn Trait` standing in for a .NET interface. Interfaces must be
//! `Send + Sync` (`trait IGreeter: Send + Sync { ... }`) because the
//! container is thread-safe.

// Lets `#[derive(Injectable)]` refer to this crate by name from its own tests.
extern crate self as rustnet_extensions_dependency_injection_abstractions;

mod collection;
mod descriptor;
mod from_service_provider;
mod key;
mod provider;

pub use collection::ServiceCollection;
pub use descriptor::{ServiceDescriptor, ServiceFactory, ServiceImplementation, ServiceLifetime};
pub use from_service_provider::FromServiceProvider;
pub use key::{ServiceIdentifier, ServiceKey, ServiceType};
pub use provider::{
    Dependency, DependencyKind, IServiceProvider, IServiceScope, IServiceScopeFactory, Injectable, ServiceCast,
    ServiceInstance, ServiceProviderExt, no_service,
};

/// `ActivatorUtilities`: constructs types that are not registered, resolving
/// their dependencies from a provider.
pub struct ActivatorUtilities;

impl ActivatorUtilities {
    /// `ActivatorUtilities.CreateInstance<T>(provider)`
    pub fn create_instance<T: Injectable>(services: &dyn IServiceProvider) -> rustnet_system::Result<T> {
        T::create(services)
    }
}

/// `#[derive(Injectable)]`: constructor injection. See the macro crate for the
/// field rules (`Arc<T>`, `Option<Arc<T>>`, `Vec<Arc<T>>`, `#[inject(key = ..)]`,
/// `#[inject(default)]`) and `#[injectable(implements(dyn ITrait))]`.
#[cfg(feature = "derive")]
pub use rustnet_extensions_dependency_injection_macros::Injectable;

#[doc(hidden)]
pub mod __private {
    pub use rustnet_system::Result;

    /// A service that is called with every service provider that has it, once
    /// the provider is built. `rustnet ef` finds the contexts of an application
    /// with it.
    #[derive(Debug)]
    pub struct ProviderBuiltCallback(pub fn(&dyn crate::IServiceProvider));
}
