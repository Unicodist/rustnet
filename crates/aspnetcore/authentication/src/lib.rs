//! # rustnet-aspnetcore-authentication
//!
//! `Microsoft.AspNetCore.Authentication` for Rust: finds out who sent a
//! request. How is up to *schemes*, such as cookies
//! (`rustnet-aspnetcore-authentication-cookies`), JWT bearer tokens
//! (`rustnet-aspnetcore-authentication-jwt-bearer`) or one of your own:
//!
//! ```
//! use rustnet_aspnetcore_authentication::*;
//! use rustnet_aspnetcore_http::{Claim, ClaimTypes, ClaimsIdentity, ClaimsPrincipal};
//! use rustnet_extensions_dependency_injection_abstractions::{Injectable, ServiceCollection};
//!
//! #[derive(Default)]
//! struct ApiKeyOptions {
//!     /// Users by key.
//!     keys: std::collections::HashMap<String, String>,
//! }
//!
//! #[derive(Injectable)]
//! struct ApiKeyHandler {}
//!
//! impl AuthenticationHandler for ApiKeyHandler {
//!     type Options = ApiKeyOptions;
//!
//!     async fn handle_authenticate_async(
//!         &self,
//!         context: &AuthenticationHandlerContext<ApiKeyOptions>,
//!     ) -> rustnet_system::Result<AuthenticateResult> {
//!         let Some(key) = context.http_context().request().headers().get("X-Api-Key") else {
//!             return Ok(AuthenticateResult::no_result());
//!         };
//!         let Some(user) = context.options().keys.get(&key) else {
//!             return Ok(AuthenticateResult::fail_with_message("Unknown API key."));
//!         };
//!         let identity = ClaimsIdentity::new([Claim::new(ClaimTypes::NAME, user)], context.scheme().name().to_owned());
//!         Ok(AuthenticateResult::success(AuthenticationTicket::new(ClaimsPrincipal::new(identity), context.scheme().name())))
//!     }
//! }
//!
//! fn configure(services: &mut ServiceCollection) {
//!     services.add_authentication().add_scheme::<ApiKeyHandler>("ApiKey", |options| {
//!         options.keys.insert("s3cret".into(), "Ada".into());
//!     });
//! }
//! ```
//!
//! `WebApplication` authenticates each request with the default scheme by
//! itself once `add_authentication` was called; the user is
//! `context.user()`. That alone refuses nobody: see
//! `rustnet-aspnetcore-authorization` for `require_authorization`.
//!
//! | .NET | rustnet |
//! |---|---|
//! | `services.AddAuthentication()`, `(defaultScheme)`, `(options => ...)` | [`AuthenticationServiceCollectionExtensions`] |
//! | `AuthenticationBuilder.AddScheme<TOptions, THandler>` | [`AuthenticationBuilder::add_scheme`] |
//! | `AuthenticationHandler<TOptions>` | [`AuthenticationHandler`], [`AuthenticationHandlerContext`] |
//! | `AuthenticateResult`, `AuthenticationTicket`, `AuthenticationProperties` | same names |
//! | `context.AuthenticateAsync()`, `ChallengeAsync`, `ForbidAsync`, `GetTokenAsync` | [`AuthenticationHttpContextExtensions`] |
//! | `context.SignInAsync()`, `SignOutAsync()` | the same trait |
//! | `Results.Challenge()`, `Forbid()`, `SignIn()`, `SignOut()` | [`AuthenticationResultsExtensions`] |
//! | `AuthenticationSchemeOptions.ForwardDefault`, `ForwardChallenge`, ... | [`AuthenticationSchemeOptions`] |
//! | `AddPolicyScheme` | [`AuthenticationBuilder::add_policy_scheme`] |
//! | `ISecureDataFormat<T>`, `TicketDataFormat`, `TicketSerializer` | same names |
//! | `app.UseAuthentication()` | [`AuthAppBuilderExtensions::use_authentication`] |
//! | `IClaimsTransformation` | [`IClaimsTransformation`] |
//!
//! ## Default schemes
//!
//! With one scheme, it is the default for everything. With several, choose
//! with [`AuthenticationOptions`] or the setting
//! `Authentication:DefaultScheme`.
//!
//! ## Differences from .NET
//!
//! - A handler gets the request, its options and its scheme as an argument
//!   instead of from its base class. It is created once per request and
//!   scheme, and authenticates at most once.
//! - `IAuthenticationService` and `IAuthenticationSchemeProvider` are the
//!   structs [`AuthenticationService`] and [`AuthenticationSchemeProvider`].
//! - Every handler has the methods to sign in and out; they fail unless it
//!   implements them. A handler that can't do it, such as the one for JWT
//!   bearer tokens, can forward it, which fails in .NET.
//! - Schemes that forward to each other in a circle are an error. .NET
//!   overflows the stack.
//! - Not available yet: remote sign-in (OAuth, OpenID Connect).

#![forbid(unsafe_code)]
#![warn(missing_docs)]

#[doc(hidden)]
pub mod events;
mod extensions;
mod handler;
mod options;
mod policy_scheme;
mod properties;
mod result;
mod scheme_options;
mod service;
mod ticket;

#[doc(hidden)]
pub use extensions::AuthenticationAdded;
pub use extensions::{
    AuthAppBuilderExtensions, AuthenticationBuilder, AuthenticationHttpContextExtensions,
    AuthenticationResultsExtensions, AuthenticationServiceCollectionExtensions,
};
pub use handler::{
    AuthenticationFeature, AuthenticationFuture, AuthenticationHandler, AuthenticationHandlerContext,
    IClaimsTransformation,
};
pub use options::{AuthenticationOptions, AuthenticationScheme};
pub use policy_scheme::{PolicySchemeHandler, PolicySchemeOptions};
pub use properties::AuthenticationProperties;
pub use result::{AuthenticateResult, AuthenticationTicket};
pub use scheme_options::AuthenticationSchemeOptions;
pub use service::{AuthenticationSchemeProvider, AuthenticationService};
pub use ticket::{ISecureDataFormat, TicketDataFormat, TicketSerializer};
