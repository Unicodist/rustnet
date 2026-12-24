//! # rustnet-aspnetcore-authorization
//!
//! `Microsoft.AspNetCore.Authorization` for Rust: decides what a user may do.
//!
//! ```
//! use rustnet_aspnetcore_authorization::*;
//! use rustnet_aspnetcore_routing::IEndpointRouteBuilder;
//! use rustnet_extensions_dependency_injection_abstractions::ServiceCollection;
//!
//! fn add_services(services: &mut ServiceCollection) {
//!     services.add_authorization_with(|options| {
//!         options.add_policy("CanShip", |policy| policy.require_role(["clerk", "admin"]).require_claim("warehouse"));
//!     });
//! }
//!
//! fn map(app: &impl IEndpointRouteBuilder) {
//!     let orders = app.map_group("/orders");
//!     orders.require_authorization(); // any user who signed in
//!     orders.map_get("/", || "orders");
//!     orders.map_post("/{id}/ship", || "shipped").require_authorization_policy("CanShip");
//!     orders.map_delete("/{id}", || "deleted").require_authorization_with(|policy| policy.require_role(["admin"]));
//!     app.map_get("/health", || "ok").allow_anonymous();
//! }
//! ```
//!
//! An anonymous user gets a *challenge* (401) from the authentication
//! scheme, and one who lacks permission is *forbidden* (403). `WebApplication`
//! checks all this by itself once `add_authorization` was called.
//!
//! | .NET | rustnet |
//! |---|---|
//! | `services.AddAuthorization()`, `(options => ...)` | [`AuthorizationServiceCollectionExtensions`] |
//! | `RequireAuthorization()`, `(policyNames)`, `(policy => ...)`, `(authorizeData)`, `AllowAnonymous()` | [`AuthorizationEndpointConventionBuilderExtensions`] |
//! | `app.UseAuthorization()` | [`AuthorizationAppBuilderExtensions::use_authorization`] |
//! | `AuthorizationPolicy`, `AuthorizationPolicyBuilder`, `AuthorizationOptions` | same names |
//! | `IAuthorizationRequirement`, `AuthorizationHandler<TRequirement>`, `IAuthorizationHandler` | same names |
//! | `IAuthorizationService` | [`AuthorizationService`] |
//! | `IAuthorizationPolicyProvider` | [`IAuthorizationPolicyProvider`] |
//!
//! ## Requirements of your own
//!
//! ```
//! use rustnet_aspnetcore_authorization::*;
//! use rustnet_extensions_dependency_injection_abstractions::{Injectable, ServiceCollection};
//!
//! struct MinimumAge(u32);
//! impl IAuthorizationRequirement for MinimumAge {}
//!
//! #[derive(Injectable)]
//! #[injectable(implements(dyn IAuthorizationHandler))]
//! struct MinimumAgeHandler {}
//!
//! impl AuthorizationHandler for MinimumAgeHandler {
//!     type Requirement = MinimumAge;
//!
//!     async fn handle_requirement_async(
//!         &self,
//!         context: &AuthorizationHandlerContext,
//!         requirement: &MinimumAge,
//!     ) -> rustnet_system::Result<()> {
//!         let age = context.user().find_first_value("age").and_then(|age| age.parse::<u32>().ok());
//!         if age.is_some_and(|age| age >= requirement.0) {
//!             context.succeed(requirement);
//!         }
//!         Ok(())
//!     }
//! }
//!
//! fn add_services(services: &mut ServiceCollection) {
//!     services.add_singleton::<dyn IAuthorizationHandler, MinimumAgeHandler>();
//!     services.add_authorization_with(|options| {
//!         options.add_policy("Adults", |policy| policy.add_requirement(MinimumAge(18)));
//!     });
//! }
//! ```
//!
//! ## Differences from .NET
//!
//! - A plain `require_authorization()` always adds the default policy. .NET
//!   leaves it out when the endpoint also has a policy built in place
//!   (`RequireAuthorization(policy => ...)`), so that such a policy can let
//!   anonymous users into a group that requires signing in.
//! - A mistake in a policy, such as one without requirements, is reported when
//!   the application starts, or by the endpoint it was built for.
//! - `IAuthorizationMiddlewareResultHandler` doesn't exist yet.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod extensions;
mod handler;
mod middleware;
mod options;
mod policy;
mod requirements;
mod service;

#[doc(hidden)]
pub use extensions::AuthorizationAdded;
pub use extensions::{
    AuthorizationAppBuilderExtensions, AuthorizationEndpointConventionBuilderExtensions,
    AuthorizationServiceCollectionExtensions,
};
pub use handler::{
    AuthorizationFuture, AuthorizationHandler, AuthorizationHandlerContext, AuthorizationRequirement,
    IAuthorizationHandler, IAuthorizationRequirement,
};
pub use options::{AuthorizationOptions, DefaultAuthorizationPolicyProvider, IAuthorizationPolicyProvider};
pub use policy::{AuthorizationPolicy, AuthorizationPolicyBuilder};
pub use requirements::{
    AssertionRequirement, ClaimsAuthorizationRequirement, DenyAnonymousAuthorizationRequirement,
    NameAuthorizationRequirement, OperationAuthorizationRequirement, RolesAuthorizationRequirement,
};
pub use rustnet_aspnetcore_http::{AllowAnonymousAttribute, AuthorizeAttribute};
pub use service::{AuthorizationFailure, AuthorizationResult, AuthorizationService};
