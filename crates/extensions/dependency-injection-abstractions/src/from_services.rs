//! Resolving a set of dependencies at once, for factories and callbacks.

use crate::{IServiceProvider, ServiceProviderExt};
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
/// ```
/// use rustnet_extensions_dependency_injection_abstractions::*;
/// use std::sync::Arc;
///
/// fn describe(services: &dyn IServiceProvider) -> rustnet_system::Result<String> {
///     let (name, missing): (Option<Arc<String>>, Option<Arc<u32>>) = FromServices::from_services(services)?;
///     Ok(format!("{name:?} {missing:?}"))
/// }
/// ```
pub trait FromServices: Sized + Send + Sync + 'static {
    /// Resolves `Self` from `services`.
    fn from_services(services: &dyn IServiceProvider) -> Result<Self>;
}

impl<T: ?Sized + Send + Sync + 'static> FromServices for Arc<T> {
    fn from_services(services: &dyn IServiceProvider) -> Result<Self> {
        services.get_required_service::<T>()
    }
}

impl<T: ?Sized + Send + Sync + 'static> FromServices for Option<Arc<T>> {
    fn from_services(services: &dyn IServiceProvider) -> Result<Self> {
        services.get_service::<T>()
    }
}

impl<T: ?Sized + Send + Sync + 'static> FromServices for Vec<Arc<T>> {
    fn from_services(services: &dyn IServiceProvider) -> Result<Self> {
        services.get_services::<T>()
    }
}

macro_rules! tuples {
    ($($name:ident),+) => {
        impl<$($name: FromServices),+> FromServices for ($($name,)+) {
            fn from_services(services: &dyn IServiceProvider) -> Result<Self> {
                Ok(($($name::from_services(services)?,)+))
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
