//! # rustnet-aspnetcore-cookie-policy
//!
//! `Microsoft.AspNetCore.CookiePolicy` for Rust: rules for every cookie that
//! an application sets, and asking users whether they agree to cookies.
//!
//! ```
//! use rustnet_aspnetcore_cookie_policy::*;
//! use rustnet_aspnetcore_http::{CookieSecurePolicy, IApplicationBuilder, SameSiteMode};
//! use rustnet_extensions_dependency_injection_abstractions::ServiceCollection;
//!
//! fn configure(services: &mut ServiceCollection) {
//!     services.add_cookie_policy(|options| {
//!         options.secure = CookieSecurePolicy::Always;
//!         options.minimum_same_site_policy = SameSiteMode::Lax;
//!         options.check_consent_needed(|_| true);
//!     });
//! }
//!
//! fn build(app: &impl IApplicationBuilder) {
//!     app.use_cookie_policy();
//!     // use_authentication() and the rest
//! }
//! ```
//!
//! With `check_consent_needed`, cookies that don't say `is_essential` are
//! left out until the user agrees. A page asks when
//! [`tracking_consent`](TrackingConsentExtensions::tracking_consent) says
//! that it must, and an endpoint calls
//! [`grant_consent`](TrackingConsentFeature::grant_consent). The cookie of
//! cookie authentication is essential.
//!
//! | .NET | rustnet |
//! |---|---|
//! | `AddCookiePolicy(options => ...)`, `UseCookiePolicy()` | [`add_cookie_policy`](CookiePolicyServiceCollectionExtensions::add_cookie_policy), [`use_cookie_policy`](CookiePolicyAppBuilderExtensions::use_cookie_policy) |
//! | `CookiePolicyOptions`, `HttpOnlyPolicy` | [`CookiePolicyOptions`], [`HttpOnlyPolicy`] |
//! | `AppendCookieContext`, `DeleteCookieContext` | [`AppendCookieContext`], [`DeleteCookieContext`] |
//! | `Features.Get<ITrackingConsentFeature>()` | [`context.tracking_consent()`](TrackingConsentExtensions::tracking_consent) |
//!
//! The policy applies to cookies set through `response.cookies()`, not to a
//! `Set-Cookie` header that code writes itself, as in .NET.

mod middleware;
mod options;

pub use middleware::*;
pub use options::*;
