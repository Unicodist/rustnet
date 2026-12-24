//! # rustnet-security-claims
//!
//! `System.Security.Claims` for Rust: who a user is and what is known about
//! them, as a set of claims.
//!
//! ```
//! use rustnet_security_claims::{Claim, ClaimTypes, ClaimsIdentity, ClaimsPrincipal};
//!
//! let identity = ClaimsIdentity::new(
//!     [Claim::new(ClaimTypes::NAME, "Ada"), Claim::new(ClaimTypes::ROLE, "admin"), Claim::new("team", "engines")],
//!     "ApiKey",
//! );
//! let user = ClaimsPrincipal::new(identity);
//!
//! assert!(user.is_authenticated());
//! assert_eq!(user.name(), Some("Ada"));
//! assert!(user.is_in_role("admin"));
//! assert_eq!(user.find_first_value("team"), Some("engines"));
//! ```
//!
//! ## Differences from .NET
//!
//! - `IIdentity` and `IPrincipal` don't exist: [`ClaimsIdentity`] and
//!   [`ClaimsPrincipal`] are the only implementations.
//! - Claims are plain values without a `Subject`, and an identity has no
//!   `Actor` or `BootstrapContext`.
//! - A [`ClaimsPrincipal`] is cheap to clone. Changing a clone doesn't
//!   change the original.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod claim;
mod identity;
mod principal;
mod types;

pub use claim::Claim;
pub use identity::ClaimsIdentity;
pub use principal::ClaimsPrincipal;
pub use types::{ClaimTypes, ClaimValueTypes};
