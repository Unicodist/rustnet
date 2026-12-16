//! Resolving a set of dependencies at once, for factories and callbacks.

use crate::{Dependency, DependencyKind, IServiceProvider, ServiceProviderExt};
use rustnet_system::Result;
use std::sync::Arc;

/// A value a callback can ask the provider for: the Rust form of the extra
/// type parameters in .NET APIs such as
/// `OptionsBuilder<T>.Configure<TDep1, TDep2>(Action<T, TDep1, TDep2>)` and
/// of `[FromServices]` handler parameters.
///
/// | Request | Resolves as |
/// |---|---|
/// | `Arc<T>` | `GetRequiredService<T>()` |
/// | `Option<Arc<T>>` | `GetService<T>()` |
/// | `Vec<Arc<T>>` | `GetServices<T>()` |
/// | a tuple of up to eight of these | each element in order |
///
/// Other types (such as `ILogger<T>` wrappers) implement it to become
/// injectable the same way.
///
/// ```
/// use rustnet_extensions_dependency_injection_abstractions::*;
/// use std::sync::Arc;
///
/// fn describe(services: &dyn IServiceProvider) -> rustnet_system::Result<String> {
///     let (name, missing): (Option<Arc<String>>, Option<Arc<u32>>) = FromServiceProvider::from_service_provider(services)?;
///     Ok(format!("{name:?} {missing:?}"))
/// }
/// ```
#[diagnostic::on_unimplemented(
    message = "`{Self}` cannot be injected",
    label = "injected fields must be Arc<T>, Option<Arc<T>>, Vec<Arc<T>> or a FromServiceProvider type",
    note = "mark fields that are not dependencies #[inject(default)]"
)]
pub trait FromServiceProvider: Sized + Send + Sync + 'static {
    /// Resolves `Self` from `services`.
    fn from_service_provider(services: &dyn IServiceProvider) -> Result<Self>;

    /// The services [`from_service_provider`](Self::from_service_provider)
    /// resolves, for build-time validation. Defaults to none.
    fn dependencies() -> Vec<Dependency> {
        Vec::new()
    }
}

impl<T: ?Sized + Send + Sync + 'static> FromServiceProvider for Arc<T> {
    fn from_service_provider(services: &dyn IServiceProvider) -> Result<Self> {
        services.get_required_service::<T>()
    }
    fn dependencies() -> Vec<Dependency> {
        vec![Dependency::of::<T>(DependencyKind::Required, None)]
    }
}

impl<T: ?Sized + Send + Sync + 'static> FromServiceProvider for Option<Arc<T>> {
    fn from_service_provider(services: &dyn IServiceProvider) -> Result<Self> {
        services.get_service::<T>()
    }
    fn dependencies() -> Vec<Dependency> {
        vec![Dependency::of::<T>(DependencyKind::Optional, None)]
    }
}

impl<T: ?Sized + Send + Sync + 'static> FromServiceProvider for Vec<Arc<T>> {
    fn from_service_provider(services: &dyn IServiceProvider) -> Result<Self> {
        services.get_services::<T>()
    }
    fn dependencies() -> Vec<Dependency> {
        vec![Dependency::of::<T>(DependencyKind::All, None)]
    }
}

macro_rules! tuples {
    ($($name:ident),+) => {
        impl<$($name: FromServiceProvider),+> FromServiceProvider for ($($name,)+) {
            fn from_service_provider(services: &dyn IServiceProvider) -> Result<Self> {
                Ok(($($name::from_service_provider(services)?,)+))
            }
            fn dependencies() -> Vec<Dependency> {
                let mut all = Vec::new();
                $(all.extend($name::dependencies());)+
                all
            }
        }
    };
}
tuples!(A);
tuples!(A, B);
tuples!(A, B, C);
tuples!(A, B, C, D);
tuples!(A, B, C, D, E);
tuples!(A, B, C, D, E, F);
tuples!(A, B, C, D, E, F, G);
tuples!(A, B, C, D, E, F, G, H);
