//! `CookiePolicyOptions`

use rustnet_aspnetcore_http::{CookieBuilder, CookieOptions, CookieSecurePolicy, HttpContext, SameSiteMode};
use rustnet_system::TimeSpan;
use std::fmt;
use std::sync::Arc;

/// `HttpOnlyPolicy`: whether scripts of a page can read the cookies.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum HttpOnlyPolicy {
    /// As each cookie says.
    #[default]
    None,
    /// They can't.
    Always,
}

type CheckConsentNeeded = Arc<dyn Fn(&HttpContext) -> bool + Send + Sync>;
type OnAppendCookie = Arc<dyn Fn(&mut AppendCookieContext<'_>) + Send + Sync>;
type OnDeleteCookie = Arc<dyn Fn(&mut DeleteCookieContext<'_>) + Send + Sync>;

/// `CookiePolicyOptions`: the least that every cookie must comply with. A
/// cookie that says less gets the attribute.
///
/// ```
/// use rustnet_aspnetcore_cookie_policy::{CookiePolicyOptions, HttpOnlyPolicy};
/// use rustnet_aspnetcore_http::{CookieSecurePolicy, SameSiteMode};
///
/// let mut options = CookiePolicyOptions {
///     secure: CookieSecurePolicy::Always,
///     http_only: HttpOnlyPolicy::Always,
///     minimum_same_site_policy: SameSiteMode::Lax,
///     ..Default::default()
/// };
/// // Only essential cookies until the user agrees.
/// options.check_consent_needed(|_| true);
/// ```
#[derive(Clone)]
pub struct CookiePolicyOptions {
    /// `MinimumSameSitePolicy`: `Unspecified`, the default, changes nothing.
    /// The order is `Unspecified`, `None`, `Lax`, `Strict`.
    pub minimum_same_site_policy: SameSiteMode,
    /// `HttpOnly`
    pub http_only: HttpOnlyPolicy,
    /// `Secure`: `None`, the default, changes nothing.
    pub secure: CookieSecurePolicy,
    /// `ConsentCookie`: remembers that the user agreed: `.AspNet.Consent`,
    /// for a year.
    pub consent_cookie: CookieBuilder,
    /// `ConsentCookieValue`: `yes` by default. After changing it, users must
    /// agree again.
    pub consent_cookie_value: String,
    // Public for `..Default::default()`.
    #[doc(hidden)]
    pub check_consent_needed: Option<CheckConsentNeeded>,
    #[doc(hidden)]
    pub on_append_cookie: Option<OnAppendCookie>,
    #[doc(hidden)]
    pub on_delete_cookie: Option<OnDeleteCookie>,
}

impl Default for CookiePolicyOptions {
    fn default() -> Self {
        Self {
            minimum_same_site_policy: SameSiteMode::Unspecified,
            http_only: HttpOnlyPolicy::None,
            secure: CookieSecurePolicy::None,
            consent_cookie: CookieBuilder {
                name: Some(".AspNet.Consent".to_owned()),
                expiration: Some(TimeSpan::from_ticks(365 * TimeSpan::TICKS_PER_DAY)),
                is_essential: true,
                ..Default::default()
            },
            consent_cookie_value: "yes".to_owned(),
            check_consent_needed: None,
            on_append_cookie: None,
            on_delete_cookie: None,
        }
    }
}

impl CookiePolicyOptions {
    /// `CheckConsentNeeded`: whether this user must agree to cookies. If so,
    /// and they haven't, only cookies with `is_essential` are set. Nobody
    /// must by default.
    pub fn check_consent_needed(&mut self, check: impl Fn(&HttpContext) -> bool + Send + Sync + 'static) -> &mut Self {
        self.check_consent_needed = Some(Arc::new(check));
        self
    }

    /// `OnAppendCookie`: called for each cookie that a response sets. Can
    /// change it or leave it out.
    pub fn on_append_cookie(
        &mut self,
        callback: impl Fn(&mut AppendCookieContext<'_>) + Send + Sync + 'static,
    ) -> &mut Self {
        self.on_append_cookie = Some(Arc::new(callback));
        self
    }

    /// `OnDeleteCookie`: called for each cookie that a response deletes.
    pub fn on_delete_cookie(
        &mut self,
        callback: impl Fn(&mut DeleteCookieContext<'_>) + Send + Sync + 'static,
    ) -> &mut Self {
        self.on_delete_cookie = Some(Arc::new(callback));
        self
    }
}

impl fmt::Debug for CookiePolicyOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CookiePolicyOptions")
            .field("minimum_same_site_policy", &self.minimum_same_site_policy)
            .field("http_only", &self.http_only)
            .field("secure", &self.secure)
            .field("consent_cookie", &self.consent_cookie)
            .field("consent_cookie_value", &self.consent_cookie_value)
            .finish_non_exhaustive()
    }
}

/// `AppendCookieContext`: a cookie that a response sets.
pub struct AppendCookieContext<'a> {
    pub(crate) context: &'a HttpContext,
    pub(crate) is_consent_needed: bool,
    pub(crate) has_consent: bool,
    /// `CookieOptions`: its attributes, which already comply with the policy.
    pub cookie_options: &'a mut CookieOptions,
    /// `CookieName`
    pub cookie_name: &'a mut String,
    /// `CookieValue`
    pub cookie_value: &'a mut String,
    /// `IssueCookie`: whether the response sets the cookie.
    pub issue_cookie: bool,
}

/// `DeleteCookieContext`: a cookie that a response deletes.
pub struct DeleteCookieContext<'a> {
    pub(crate) context: &'a HttpContext,
    pub(crate) is_consent_needed: bool,
    pub(crate) has_consent: bool,
    /// `CookieOptions`: its attributes, which already comply with the policy.
    pub cookie_options: &'a mut CookieOptions,
    /// `CookieName`
    pub cookie_name: &'a mut String,
    /// `IssueCookie`: whether the response deletes the cookie.
    pub issue_cookie: bool,
}

macro_rules! context {
    ($context:ident) => {
        impl $context<'_> {
            /// `Context`: the request.
            pub fn context(&self) -> &HttpContext {
                self.context
            }

            /// `IsConsentNeeded`: whether the user must agree to cookies.
            pub fn is_consent_needed(&self) -> bool {
                self.is_consent_needed
            }

            /// `HasConsent`: whether the user did.
            pub fn has_consent(&self) -> bool {
                self.has_consent
            }
        }

        impl fmt::Debug for $context<'_> {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                // The value may be a secret.
                f.debug_struct(stringify!($context))
                    .field("cookie_name", &self.cookie_name)
                    .field("cookie_options", &self.cookie_options)
                    .field("issue_cookie", &self.issue_cookie)
                    .finish_non_exhaustive()
            }
        }
    };
}
context!(AppendCookieContext);
context!(DeleteCookieContext);
