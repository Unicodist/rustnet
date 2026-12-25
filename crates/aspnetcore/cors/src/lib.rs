//! # rustnet-aspnetcore-cors
//!
//! `Microsoft.AspNetCore.Cors` for Rust: Cross-Origin Resource Sharing. A
//! browser keeps the scripts of a website from using an API at another
//! origin (scheme, host and port) unless the API allows it.
//!
//! ```
//! use rustnet_aspnetcore_cors::*;
//! use rustnet_aspnetcore_http::IApplicationBuilder;
//! use rustnet_aspnetcore_routing::{EndpointConventionBuilderExtensions, IEndpointRouteBuilder};
//! use rustnet_extensions_dependency_injection_abstractions::ServiceCollection;
//!
//! fn add_services(services: &mut ServiceCollection) {
//!     services.add_cors_with(|options| {
//!         options.add_default_policy(|policy| {
//!             policy.with_origins(["https://shop.example.com"]).allow_any_header().allow_any_method()
//!         });
//!         options.add_policy("Public", |policy| policy.allow_any_origin());
//!     });
//! }
//!
//! fn configure(app: &(impl IApplicationBuilder + IEndpointRouteBuilder)) {
//!     app.use_cors(); // before use_authentication and use_authorization
//!     app.map_get("/cart", || "the default policy");
//!     app.map_get("/prices", || "everyone").require_cors_policy("Public");
//!     app.map_get("/partners", || "one site").require_cors_with(|policy| policy.with_origins(["https://partner.example"]));
//!     app.map_get("/admin", || "no other origin").with_metadata(DisableCorsAttribute);
//! }
//! ```
//!
//! CORS relaxes a rule of browsers. It protects nothing by itself: requests
//! from other origins still reach the endpoint, only their scripts can't
//! read the response. Use authorization to protect an endpoint.
//!
//! | .NET | rustnet |
//! |---|---|
//! | `services.AddCors()`, `(options => ...)` | [`CorsServiceCollectionExtensions`] |
//! | `app.UseCors()`, `(policyName)`, `(policy => ...)` | [`CorsMiddlewareExtensions`] |
//! | `RequireCors()`, `(policyName)`, `(policy => ...)` | [`CorsEndpointConventionBuilderExtensions`] |
//! | `[EnableCors]`, `[DisableCors]` | [`EnableCorsAttribute`], [`DisableCorsAttribute`], with `with_metadata`; `#[enable_cors]`, `#[disable_cors]` on controllers |
//! | `CorsOptions`, `CorsPolicy`, `CorsPolicyBuilder` | same names |
//! | `ICorsPolicyProvider`, `ICorsService`, `CorsResult` | same names |
//!
//! ## Differences from .NET
//!
//! - A mistake in a policy, such as any origin together with credentials or
//!   `with_methods(["GET, PUT"])`, is reported when the application starts.
//! - A preflight request for an endpoint whose policy doesn't exist gets an
//!   empty 204 response. .NET runs the endpoint, even one for `DELETE`.
//! - Where one path has endpoints for some methods and one for all, a
//!   preflight request for another method finds the latter and its policy.
//! - `with_origins` drops a slash or a default port (`:443`) at the end, with
//!   which an origin would never match.
//! - Unless a policy allows any origin, every response under it has
//!   `Vary: Origin`, also to a refused origin or without one. Otherwise a
//!   cache could give such a response to a website that is allowed, whose
//!   browser would block it. For requests without an origin, a custom
//!   [`ICorsPolicyProvider`] must say that it
//!   [allows this](ICorsPolicyProvider::allows_caching_policies).
//! - Requested headers and methods that aren't ASCII are left out of the
//!   response.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod extensions;
mod middleware;
mod options;
mod policy;
mod service;

#[doc(hidden)]
pub use extensions::CorsAdded;
pub use extensions::{
    CorsEndpointConventionBuilderExtensions, CorsMiddlewareExtensions, CorsServiceCollectionExtensions,
};
pub use options::{CorsOptions, CorsPolicyFuture, DefaultCorsPolicyProvider, ICorsPolicyProvider};
pub use policy::{CorsPolicy, CorsPolicyBuilder};
pub use rustnet_aspnetcore_http::{DisableCorsAttribute, EnableCorsAttribute};
pub use service::{CorsConstants, CorsResult, CorsService, ICorsService};
