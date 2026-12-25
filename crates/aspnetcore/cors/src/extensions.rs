//! Registration, middleware and endpoint conventions.

use crate::middleware::{CorsMiddleware, MiddlewarePolicy};
use crate::{
    CorsOptions, CorsPolicyBuilder, CorsService, DefaultCorsPolicyProvider, EnableCorsAttribute, ICorsPolicyProvider,
    ICorsService,
};
use rustnet_aspnetcore_http::{CorsPolicyMetadata, IApplicationBuilder, RequestDelegate};
use rustnet_aspnetcore_routing::{EndpointConventionBuilderExtensions, IEndpointConventionBuilder};
use rustnet_extensions_dependency_injection_abstractions::{IServiceProvider, ServiceCollection, ServiceProviderExt};
use rustnet_extensions_logging_abstractions::{ILogger, ILoggerFactory, NullLogger};
use rustnet_extensions_options::OptionsServiceCollectionExtensions;
use rustnet_system::Result;
use std::any::Any;
use std::sync::Arc;

pub(crate) fn logger(services: &dyn IServiceProvider, category: &str) -> Result<Arc<dyn ILogger>> {
    Ok(match services.get_service::<dyn ILoggerFactory>()? {
        Some(loggers) => loggers.create_logger(category),
        None => NullLogger::instance(),
    })
}

/// `CorsServiceCollectionExtensions`
pub trait CorsServiceCollectionExtensions {
    /// `AddCors()`: registers the CORS services.
    fn add_cors(&mut self) -> &mut Self;

    /// `AddCors(options => ...)`: also adds policies.
    fn add_cors_with(&mut self, configure: impl Fn(&mut CorsOptions) + Send + Sync + 'static) -> &mut Self;
}

impl CorsServiceCollectionExtensions for ServiceCollection {
    fn add_cors(&mut self) -> &mut Self {
        self.add_options::<CorsOptions>();
        self.try_add_singleton_factory::<dyn ICorsPolicyProvider, _>(|services| {
            Ok(Arc::new(DefaultCorsPolicyProvider::new(services.get_required_service()?)))
        });
        self.try_add_singleton_factory::<dyn ICorsService, _>(|services| {
            Ok(Arc::new(CorsService::new(logger(services, "Microsoft.AspNetCore.Cors.Infrastructure.CorsService")?)))
        })
    }

    fn add_cors_with(&mut self, configure: impl Fn(&mut CorsOptions) + Send + Sync + 'static) -> &mut Self {
        self.add_cors().configure::<CorsOptions>(configure)
    }
}

/// The builder property that says `use_cors` was called.
#[doc(hidden)]
#[derive(Debug)]
pub struct CorsAdded;

/// `CorsMiddlewareExtensions`: lets websites of other origins use the
/// application, as a policy says.
///
/// Call one of these before the middleware that answers requests. If the
/// application has authentication or authorization, call
/// `use_authentication` and `use_authorization` *after* it: browsers send
/// preflight requests without credentials, so authorization would refuse
/// them. An application that calls `use_routing` calls these after that.
///
/// An endpoint's own policy (`require_cors_policy`, `require_cors_with`)
/// goes before the one given here.
pub trait CorsMiddlewareExtensions: IApplicationBuilder {
    /// `UseCors()`: with the default policy, if there is one, and those of
    /// the endpoints.
    fn use_cors(&self) -> &Self {
        add(self, Ok(MiddlewarePolicy::Default))
    }

    /// `UseCors(policyName)`
    fn use_cors_policy(&self, policy_name: impl Into<String>) -> &Self {
        add(self, Ok(MiddlewarePolicy::Named(policy_name.into())))
    }

    /// `UseCors(policy => ...)`: with a policy made in place.
    fn use_cors_with(&self, configure: impl FnOnce(CorsPolicyBuilder) -> CorsPolicyBuilder) -> &Self {
        let policy = configure(CorsPolicyBuilder::new()).build();
        add(self, policy.map(|policy| MiddlewarePolicy::InPlace(Arc::new(policy))))
    }
}

impl<T: IApplicationBuilder + ?Sized> CorsMiddlewareExtensions for T {}

fn add<T: IApplicationBuilder + ?Sized>(app: &T, policy: Result<MiddlewarePolicy>) -> &T {
    let builder = app.application_builder();
    builder.set_property(Arc::new(CorsAdded));
    builder.add(Box::new(|next, services| {
        let middleware = Arc::new(CorsMiddleware::new(next, policy?, services)?);
        Ok(RequestDelegate::new(move |context| middleware.clone().invoke(context)))
    }));
    app
}

/// `CorsEndpointConventionBuilderExtensions`: which other origins may use an
/// endpoint, or the endpoints of a group. An endpoint's own policy replaces
/// its group's. `with_metadata(DisableCorsAttribute)` refuses them all.
///
/// The application must also call [`use_cors`](CorsMiddlewareExtensions::use_cors).
pub trait CorsEndpointConventionBuilderExtensions: IEndpointConventionBuilder {
    /// `RequireCors()`: the policy of `use_cors`.
    fn require_cors(&self) -> &Self {
        self.with_metadata(EnableCorsAttribute::new())
    }

    /// `RequireCors(policyName)`: a policy of [`CorsOptions`]. If it doesn't
    /// exist, other origins are refused.
    fn require_cors_policy(&self, policy_name: impl Into<String>) -> &Self {
        self.with_metadata(EnableCorsAttribute::with_policy(policy_name))
    }

    /// `RequireCors(policy => ...)`: a policy made in place.
    fn require_cors_with(&self, configure: impl FnOnce(CorsPolicyBuilder) -> CorsPolicyBuilder) -> &Self {
        let policy = configure(CorsPolicyBuilder::new()).build();
        self.with_metadata(CorsPolicyMetadata(policy.map(|policy| Arc::new(policy) as Arc<dyn Any + Send + Sync>)))
    }
}

impl<T: IEndpointConventionBuilder + ?Sized> CorsEndpointConventionBuilderExtensions for T {}
