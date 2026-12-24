//! Registration, middleware and endpoint conventions.

use crate::middleware::{AuthorizationMiddleware, InvalidPolicy};
use crate::{
    AllowAnonymousAttribute, AuthorizationOptions, AuthorizationPolicyBuilder, AuthorizationService,
    AuthorizeAttribute, DefaultAuthorizationPolicyProvider, IAuthorizationPolicyProvider,
};
use rustnet_aspnetcore_http::{AuthorizationRequired, IApplicationBuilder, RequestDelegate};
use rustnet_aspnetcore_routing::{EndpointConventionBuilderExtensions, IEndpointConventionBuilder};
use rustnet_extensions_dependency_injection_abstractions::{ServiceCollection, ServiceProviderExt};
use rustnet_extensions_options::OptionsServiceCollectionExtensions;
use std::sync::Arc;

/// `PolicyServiceCollectionExtensions`
pub trait AuthorizationServiceCollectionExtensions {
    /// `AddAuthorization()`: registers the authorization services.
    fn add_authorization(&mut self) -> &mut Self;

    /// `AddAuthorization(options => ...)`: also adds policies.
    fn add_authorization_with(
        &mut self,
        configure: impl Fn(&mut AuthorizationOptions) + Send + Sync + 'static,
    ) -> &mut Self;
}

impl AuthorizationServiceCollectionExtensions for ServiceCollection {
    fn add_authorization(&mut self) -> &mut Self {
        self.add_options::<AuthorizationOptions>();
        self.try_add_singleton_factory::<dyn IAuthorizationPolicyProvider, _>(|sp| {
            Ok(Arc::new(DefaultAuthorizationPolicyProvider::new(sp.get_required_service()?)))
        });
        self.try_add_transient_factory::<AuthorizationService, _>(|sp| {
            Ok(Arc::new(AuthorizationService::from_services(sp)?))
        })
    }

    fn add_authorization_with(
        &mut self,
        configure: impl Fn(&mut AuthorizationOptions) + Send + Sync + 'static,
    ) -> &mut Self {
        self.add_authorization().configure::<AuthorizationOptions>(configure)
    }
}

/// The builder property that says `use_authorization` was called.
#[doc(hidden)]
#[derive(Debug)]
pub struct AuthorizationAdded;

/// `AuthorizationAppBuilderExtensions`
pub trait AuthorizationAppBuilderExtensions: IApplicationBuilder {
    /// `UseAuthorization()`: lets a request through only if the user may use
    /// its endpoint.
    ///
    /// `WebApplication` adds this by itself, after routing and
    /// authentication, once `add_authorization` was called. When you call
    /// `use_routing` yourself, call `use_authentication` and this after it.
    fn use_authorization(&self) -> &Self {
        let builder = self.application_builder();
        builder.set_property(Arc::new(AuthorizationAdded));
        builder.add(Box::new(|next, services| {
            let middleware = Arc::new(AuthorizationMiddleware::new(next, services)?);
            Ok(RequestDelegate::new(move |context| middleware.clone().invoke(context)))
        }));
        self
    }
}

impl<T: IApplicationBuilder + ?Sized> AuthorizationAppBuilderExtensions for T {}

/// `AuthorizationEndpointConventionBuilderExtensions`: who may use an
/// endpoint, or the endpoints of a group. What a group and its endpoint
/// require adds up.
pub trait AuthorizationEndpointConventionBuilderExtensions: IEndpointConventionBuilder {
    /// `RequireAuthorization()`: requires the default policy, a user who has
    /// signed in.
    fn require_authorization(&self) -> &Self {
        self.with_metadata(AuthorizeAttribute::new())
    }

    /// `RequireAuthorization(policyName)`: requires a policy of
    /// [`AuthorizationOptions`]. If it doesn't exist, requests fail.
    fn require_authorization_policy(&self, policy_name: impl Into<String>) -> &Self {
        self.with_metadata(AuthorizeAttribute::with_policy(policy_name))
    }

    /// `RequireAuthorization(policy => ...)`: requires a policy made in
    /// place.
    fn require_authorization_with(
        &self,
        configure: impl FnOnce(AuthorizationPolicyBuilder) -> AuthorizationPolicyBuilder,
    ) -> &Self {
        self.with_metadata(AuthorizationRequired);
        match configure(AuthorizationPolicyBuilder::new()).build() {
            Ok(policy) => self.with_metadata(policy),
            Err(error) => self.with_metadata(InvalidPolicy(error)),
        }
    }

    /// `RequireAuthorization(authorizeData)`: as with `[Authorize(...)]`.
    fn require_authorization_data(&self, authorize_data: AuthorizeAttribute) -> &Self {
        self.with_metadata(authorize_data)
    }

    /// `AllowAnonymous()`: lets everyone in, whatever else the endpoint, its
    /// group or the fallback policy requires. On a group, this wins over
    /// `require_authorization` on its endpoints.
    fn allow_anonymous(&self) -> &Self {
        self.with_metadata(AllowAnonymousAttribute)
    }
}

impl<T: IEndpointConventionBuilder + ?Sized> AuthorizationEndpointConventionBuilderExtensions for T {}
