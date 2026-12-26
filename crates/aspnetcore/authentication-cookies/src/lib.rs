//! # rustnet-aspnetcore-authentication-cookies
//!
//! `Microsoft.AspNetCore.Authentication.Cookies` for Rust: keeps users signed
//! in with an encrypted cookie.
//!
//! ```
//! use rustnet_aspnetcore_authentication::*;
//! use rustnet_aspnetcore_authentication_cookies::*;
//! use rustnet_aspnetcore_http::{HttpContext, IResult, Results};
//! use rustnet_extensions_dependency_injection_abstractions::ServiceCollection;
//! use rustnet_security_claims::{Claim, ClaimTypes, ClaimsIdentity};
//! use rustnet_system::{Result, TimeSpan};
//!
//! fn configure(services: &mut ServiceCollection) {
//!     services.add_authentication().add_cookie_with(|options| {
//!         options.login_path = "/login".into();
//!         options.expire_time_span = TimeSpan::from_ticks(TimeSpan::TICKS_PER_HOUR);
//!     });
//! }
//!
//! /// Once the password is right.
//! async fn sign_in(context: HttpContext, name: String) -> Result<()> {
//!     let claims = [Claim::new(ClaimTypes::NAME, name)];
//!     let identity = ClaimsIdentity::new(claims, CookieAuthenticationDefaults::AUTHENTICATION_SCHEME);
//!     context.sign_in_async(identity).await
//! }
//!
//! async fn sign_out(context: HttpContext) -> Result<()> {
//!     context.sign_out_async().await
//! }
//! ```
//!
//! | .NET | rustnet |
//! |---|---|
//! | `AddCookie()`, `(options => ...)`, `(scheme, options => ...)` | [`CookieExtensions`] |
//! | `CookieAuthenticationOptions`, `CookieAuthenticationDefaults` | [`CookieAuthenticationOptions`], [`CookieAuthenticationDefaults`] |
//! | `CookieAuthenticationEvents` and its contexts | [`CookieAuthenticationEvents`], [`CookieValidatePrincipalContext`], [`CookieSlidingExpirationContext`], [`CookieSigningInContext`], [`CookieSignedInContext`], [`CookieSigningOutContext`], [`RedirectContext`] |
//! | `ICookieManager`, `ChunkingCookieManager` | [`ICookieManager`], [`ChunkingCookieManager`] |
//! | `ITicketStore` | [`ITicketStore`] |
//!
//! A user who isn't signed in is sent to
//! [`login_path`](CookieAuthenticationOptions::login_path), with the page
//! they wanted in the query; one who lacks permission, to
//! [`access_denied_path`](CookieAuthenticationOptions::access_denied_path).
//! Endpoints that read or write JSON, and controllers' actions, answer 401
//! and 403 instead, as in .NET 10. `allow_cookie_redirect()` and
//! `disable_cookie_redirect()` change that for an endpoint.
//!
//! ## Keys
//!
//! Data Protection encrypts the cookies. Its keys are kept in a directory of
//! the user who runs the application. Where that doesn't last, such as in a
//! container, or if the application runs on several machines, choose
//! another with `persist_keys_to_file_system`, or users must sign in again
//! after each restart. The cookies are those of ASP.NET Core: applications in
//! .NET and rustnet that share keys, application name and scheme also share
//! their users.
//!
//! ## Forged requests
//!
//! Browsers add the cookie to requests that other sites cause. `SameSite=Lax`,
//! the default, keeps it out of all but links, so an endpoint that `GET`
//! calls must not change anything.
//!
//! ## Differences from .NET
//!
//! - A user whom `on_validate_principal` rejects doesn't get a new cookie. In
//!   .NET they do, if theirs was due for one.
//! - With a session store, signing in as another user makes a new session and
//!   removes the old one. .NET keeps its key, so somebody who planted it in
//!   the browser would be that user. It is another user unless both have the
//!   same `ClaimTypes::NAME_IDENTIFIER` claim, so add one.
//! - A cookie that only holds a session key is refused if there is no session
//!   store. .NET lets it in as a user without a name.
//! - There is no `OnRedirectToLogout`, which .NET never calls, and no
//!   `EventsType`: an event has the request's services.

mod cookie_manager;
mod events;
mod extensions;
mod handler;
mod options;
mod store;

pub use cookie_manager::*;
pub use events::*;
pub use extensions::*;
pub use handler::*;
pub use options::*;
pub use store::*;
