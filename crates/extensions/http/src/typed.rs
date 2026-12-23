//! Typed clients: services that are constructed with an `HttpClient`.

use std::any::type_name;
use std::borrow::Cow;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rustnet_extensions_dependency_injection_abstractions::{
    IServiceProvider, Injectable, ServiceIdentifier, ServiceInstance, ServiceType,
};
use rustnet_net_http::HttpClient;
use rustnet_system::{Exception, Result};

/// `ITypedHttpClientFactory<TClient>.CreateClient(httpClient)`: constructs
/// `T` with `client` as its `Arc<HttpClient>`, and everything else from
/// `services`.
pub(crate) fn create_typed_client<T: Injectable>(services: &dyn IServiceProvider, client: HttpClient) -> Result<T> {
    let provider = TypedClientServices {
        services,
        client: ServiceInstance::new::<HttpClient>(Arc::new(client)),
        id: ServiceIdentifier::of::<HttpClient>(),
        used: AtomicBool::new(false),
    };
    let typed = T::create(&provider)?;
    if !provider.used.into_inner() {
        return Err(Exception::invalid_operation(format!(
            "A suitable constructor for type '{}' could not be located. A Typed client must have an 'Arc<HttpClient>' field.",
            type_name::<T>()
        )));
    }
    Ok(typed)
}

/// The services a typed client is constructed from. Only the client's own
/// dependency on `HttpClient` is answered here: its other services resolve
/// theirs from the container.
struct TypedClientServices<'a> {
    services: &'a dyn IServiceProvider,
    client: ServiceInstance,
    id: ServiceIdentifier,
    used: AtomicBool,
}

impl IServiceProvider for TypedClientServices<'_> {
    fn resolve(&self, id: &ServiceIdentifier) -> Result<Option<Cow<'_, ServiceInstance>>> {
        if *id == self.id {
            self.used.store(true, Ordering::Relaxed);
            return Ok(Some(Cow::Borrowed(&self.client)));
        }
        self.services.resolve(id)
    }

    fn resolve_all(&self, id: &ServiceIdentifier) -> Result<Vec<ServiceInstance>> {
        if *id == self.id {
            self.used.store(true, Ordering::Relaxed);
            return Ok(vec![self.client.clone()]);
        }
        self.services.resolve_all(id)
    }

    fn is_service(&self, id: &ServiceIdentifier) -> bool {
        *id == self.id || self.services.is_service(id)
    }
}

/// Which client name a typed client uses: .NET's `HttpClientMappingRegistry`.
pub(crate) struct TypedClientBinding {
    pub(crate) name: String,
    pub(crate) client_type: ServiceType,
    /// Whether the name was made from the type, and so may clash.
    pub(crate) implicit_name: bool,
}

/// Fails if `name` was made from the name of a type, but was already taken
/// by another type.
pub(crate) fn validate_bindings(bindings: &[Arc<TypedClientBinding>], name: &str) -> Result<()> {
    let mut bound: Option<ServiceType> = None;
    for binding in bindings.iter().filter(|binding| binding.name == name) {
        match bound {
            Some(other) if binding.implicit_name && other != binding.client_type => {
                return Err(Exception::invalid_operation(format!(
                    "The HttpClient factory already has a registered client with the name '{name}', bound to the type '{other}'. \
                     Client names are computed based on the type name without considering the module ('{}'). \
                     Use add_http_client_typed_named and provide a unique name to resolve the conflict.",
                    binding.client_type
                )));
            }
            _ => bound = Some(binding.client_type),
        }
    }
    Ok(())
}

/// `TypeNameHelper.GetTypeDisplayName(type, fullName: false)`: the type's
/// name without modules, such as `Repository<Order>`.
pub(crate) fn display_name<T: ?Sized>() -> String {
    short_name(type_name::<T>())
}

fn short_name(full: &str) -> String {
    let mut short = String::new();
    let mut segment = 0;
    let mut rest = full.strip_prefix("dyn ").unwrap_or(full);
    while let Some(c) = rest.chars().next() {
        if let Some(after) = rest.strip_prefix("::") {
            short.truncate(segment);
            rest = after;
            continue;
        }
        short.push(c);
        if !(c.is_alphanumeric() || c == '_') {
            segment = short.len();
        }
        rest = &rest[c.len_utf8()..];
    }
    short
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_drop_modules() {
        assert_eq!(short_name("app::github::GitHubClient"), "GitHubClient");
        assert_eq!(short_name("dyn app::IGitHubClient"), "IGitHubClient");
        assert_eq!(short_name("app::Repo<app::models::Order, alloc::string::String>"), "Repo<Order, String>");
        assert_eq!(short_name("Plain"), "Plain");
    }
}
