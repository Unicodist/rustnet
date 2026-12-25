//! # rustnet-aspnetcore-authentication-jwt-bearer
//!
//! `Microsoft.AspNetCore.Authentication.JwtBearer` for Rust: authenticates
//! requests by the JSON Web Token in their `Authorization: Bearer` header.
//!
//! ```
//! use rustnet_aspnetcore_authentication::AuthenticationServiceCollectionExtensions;
//! use rustnet_aspnetcore_authentication_jwt_bearer::*;
//! use rustnet_extensions_dependency_injection_abstractions::ServiceCollection;
//!
//! fn configure(services: &mut ServiceCollection, public_key: &str) -> rustnet_system::Result<()> {
//!     let key = RsaSecurityKey::from_pem(public_key)?;
//!     services.add_authentication().add_jwt_bearer_with(move |options| {
//!         options.audience = Some("orders-api".into());
//!         options.token_validation_parameters.valid_issuer = Some("https://login.example.com".into());
//!         options.token_validation_parameters.issuer_signing_key = Some(key.clone().into());
//!     });
//!     Ok(())
//! }
//! ```
//!
//! | .NET | rustnet |
//! |---|---|
//! | `AddJwtBearer()`, `(options => ...)`, `(scheme, options => ...)` | [`JwtBearerExtensions`] |
//! | `JwtBearerOptions`, `JwtBearerDefaults` | [`JwtBearerOptions`], [`JwtBearerDefaults`] |
//! | `JwtBearerEvents` and its contexts | [`JwtBearerEvents`], [`MessageReceivedContext`], [`TokenValidatedContext`], [`AuthenticationFailedContext`], [`JwtBearerChallengeContext`], [`ForbiddenContext`] |
//! | `TokenValidationParameters`, `SymmetricSecurityKey`, ... | the same, from `rustnet-identity-model` |
//!
//! The token's signature, issuer, audience and lifetime must all be valid.
//! A request without a token is anonymous; one with an invalid token is too,
//! and the `WWW-Authenticate` header of its 401 response says what is wrong.
//!
//! ## Settings
//!
//! The section `Authentication:Schemes:Bearer` (or another scheme's name) is
//! read before the application's code changes the options, and again when it
//! changes. It has the format of `dotnet user-jwts`:
//!
//! ```json
//! {
//!   "Authentication": {
//!     "Schemes": {
//!       "Bearer": {
//!         "ValidIssuer": "my-app",
//!         "ValidAudiences": ["http://localhost:5000"],
//!         "SigningKeys": [{ "Id": "k1", "Issuer": "my-app", "Value": "<base64 of at least 32 bytes>" }]
//!       }
//!     }
//!   }
//! }
//! ```
//!
//! Every key must be valid base64, or all requests fail.
//!
//! Also read: `ValidIssuers`, `ValidAudience`, `ValidateIssuer`,
//! `ValidateAudience`, `MapInboundClaims`, `SaveToken`, `IncludeErrorDetails`
//! and `Challenge`. Keep keys out of source control: use environment
//! variables, such as `Authentication__Schemes__Bearer__SigningKeys__0__Value`.
//!
//! ## Differences from .NET
//!
//! - `Authority`, which downloads an identity provider's keys, isn't
//!   available yet: a setting of that name is an error. Set the keys, for
//!   example with [`JsonWebKeySet`].
//! - In settings, issuer and audience are checked even if none is
//!   configured, so that every token is refused. .NET turns the check off.
//! - A key in the settings that names an `Issuer` only checks that issuer's
//!   tokens. In .NET it checks those of every valid issuer.
//! - Events are functions set with `on_...` methods.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod configuration;
mod events;
mod extensions;
mod handler;
mod options;

pub use events::{
    AuthenticationFailedContext, ForbiddenContext, JwtBearerChallengeContext, JwtBearerEvents, MessageReceivedContext,
    TokenValidatedContext,
};
pub use extensions::JwtBearerExtensions;
pub use handler::JwtBearerHandler;
pub use options::{JwtBearerDefaults, JwtBearerOptions};
pub use rustnet_identity_model::*;
