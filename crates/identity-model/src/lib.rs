//! # rustnet-identity-model
//!
//! `Microsoft.IdentityModel.Tokens` and `Microsoft.IdentityModel.JsonWebTokens`
//! for Rust: creates and validates JSON Web Tokens (JWT). The cryptography is
//! [`aws-lc-rs`](aws_lc_rs)'s.
//!
//! ```
//! use rustnet_identity_model::*;
//! use rustnet_security_claims::{Claim, ClaimsIdentity};
//!
//! let key = SymmetricSecurityKey::new(b"a secret of at least thirty-two bytes");
//! let handler = JsonWebTokenHandler::new();
//!
//! let token = handler.create_token(&SecurityTokenDescriptor {
//!     issuer: Some("https://login.example.com".into()),
//!     audience: Some("orders-api".into()),
//!     subject: Some(ClaimsIdentity::new([Claim::new("sub", "42"), Claim::new("role", "admin")], "")),
//!     signing_credentials: Some(SigningCredentials::new(key.clone(), SecurityAlgorithms::HMAC_SHA256)),
//!     ..Default::default()
//! })?;
//!
//! let result = handler.validate_token(
//!     &token,
//!     &TokenValidationParameters {
//!         valid_issuer: Some("https://login.example.com".into()),
//!         valid_audience: Some("orders-api".into()),
//!         issuer_signing_key: Some(key.into()),
//!         ..Default::default()
//!     },
//! )?;
//! assert_eq!(result.claims_identity.find_first_value("sub"), Some("42"));
//! # Ok::<(), rustnet_system::Exception>(())
//! ```
//!
//! | .NET | rustnet |
//! |---|---|
//! | `JsonWebTokenHandler`, `JsonWebToken` | [`JsonWebTokenHandler`], [`JsonWebToken`] |
//! | `TokenValidationParameters`, `TokenValidationResult` | [`TokenValidationParameters`], [`TokenValidationResult`] |
//! | `SecurityTokenDescriptor`, `SigningCredentials` | [`SecurityTokenDescriptor`], [`SigningCredentials`] |
//! | `SecurityKey`, `SymmetricSecurityKey`, `RsaSecurityKey`, `ECDsaSecurityKey` | [`SecurityKey`], [`SymmetricSecurityKey`], [`RsaSecurityKey`], [`ECDsaSecurityKey`] |
//! | `JsonWebKey`, `JsonWebKeySet` | [`JsonWebKey`], [`JsonWebKeySet`] |
//! | `SecurityAlgorithms` | [`SecurityAlgorithms`] |
//! | `SecurityTokenException` and its subclasses | [`SecurityTokenError`], read with [`SecurityTokenExceptionExt`] |
//!
//! ## Differences from .NET
//!
//! - [`JsonWebTokenHandler::validate_token`] returns a `Result` instead of a
//!   `TokenValidationResult` with `IsValid` and `Exception`.
//! - Tokens must be signed: there is no `RequireSignedTokens = false`.
//!   Encrypted tokens (JWE) are not supported.
//! - A token with a `crit` header is refused, as RFC 7515 asks: .NET ignores
//!   the header.
//! - Validation has no delegates (`IssuerValidator`, `LifetimeValidator`, ...).

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod algorithms;
mod errors;
mod handler;
mod jwk;
mod keys;
mod parameters;
mod token;

pub use algorithms::SecurityAlgorithms;
pub use errors::{SecurityTokenError, SecurityTokenExceptionExt};
pub use handler::{JsonWebTokenHandler, TokenValidationResult};
pub use jwk::{JsonWebKey, JsonWebKeySet};
pub use keys::{ECDsaSecurityKey, RsaSecurityKey, SecurityKey, SymmetricSecurityKey};
pub use parameters::{SecurityTokenDescriptor, SigningCredentials, TokenValidationParameters};
pub use token::JsonWebToken;
