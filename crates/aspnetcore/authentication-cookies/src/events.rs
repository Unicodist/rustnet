//! `CookieAuthenticationEvents` and its contexts

use crate::CookieAuthenticationOptions;
use parking_lot::Mutex;
use rustnet_aspnetcore_authentication::events::{BaseContext, Event};
use rustnet_aspnetcore_authentication::{
    __authentication_context, __authentication_events, AuthenticationHandlerContext, AuthenticationProperties,
    AuthenticationTicket,
};
use rustnet_aspnetcore_http::{
    AllowCookieRedirectAttribute, CookieOptions, DisableCookieRedirectMetadata, HttpContext, StatusCodes,
};
use rustnet_security_claims::ClaimsPrincipal;
use rustnet_system::{Result, TimeSpan};
use std::sync::Arc;

type Context = AuthenticationHandlerContext<CookieAuthenticationOptions>;
type Base = BaseContext<CookieAuthenticationOptions>;

/// `CookieAuthenticationEvents`: functions called while users sign in and out
/// and requests are authenticated. Setting one replaces the one before.
///
/// ```
/// use rustnet_aspnetcore_authentication_cookies::CookieAuthenticationOptions;
///
/// let mut options = CookieAuthenticationOptions::default();
/// // Users who were banned after they signed in.
/// options.events.on_validate_principal(|context| async move {
///     let banned = context.principal().is_some_and(|user| user.name() == Some("Mallory"));
///     if banned {
///         context.reject_principal();
///     }
///     Ok(())
/// });
/// // An API, whose clients can't do anything with a login page.
/// options.events.on_redirect_to_login(|context| async move {
///     context.http_context().response().set_status_code(401)
/// });
/// ```
///
/// An event can use the request's services, such as a database, through
/// `context.http_context().request_services()` (.NET has `EventsType` for
/// that). It can't authenticate the request with the same scheme.
#[derive(Clone, Default)]
pub struct CookieAuthenticationEvents {
    pub(crate) validate_principal: Event<CookieValidatePrincipalContext>,
    pub(crate) check_sliding_expiration: Event<CookieSlidingExpirationContext>,
    pub(crate) signing_in: Event<CookieSigningInContext>,
    pub(crate) signed_in: Event<CookieSignedInContext>,
    pub(crate) signing_out: Event<CookieSigningOutContext>,
    pub(crate) redirect_to_login: Event<RedirectContext>,
    pub(crate) redirect_to_access_denied: Event<RedirectContext>,
    pub(crate) redirect_to_return_url: Event<RedirectContext>,
}

__authentication_events! {
    CookieAuthenticationEvents {
        /// `OnValidatePrincipal`: the request has a valid cookie. Can still
        /// refuse the user, or change them. Runs for every request, so it
        /// should be fast.
        on_validate_principal => validate_principal(CookieValidatePrincipalContext);
        /// `OnCheckSlidingExpiration`: can change whether the user gets a new
        /// cookie, which expires later.
        on_check_sliding_expiration => check_sliding_expiration(CookieSlidingExpirationContext);
        /// `OnSigningIn`: before the cookie is made. Can change what goes
        /// into it.
        on_signing_in => signing_in(CookieSigningInContext);
        /// `OnSignedIn`: the response has the cookie.
        on_signed_in => signed_in(CookieSignedInContext);
        /// `OnSigningOut`: before the cookie is deleted.
        on_signing_out => signing_out(CookieSigningOutContext);
        /// `OnRedirectToLogin`: the user must sign in. By default a redirect,
        /// but 401 with the login page as `Location` for scripts
        /// (`X-Requested-With: XMLHttpRequest`) and for endpoints with
        /// [`DisableCookieRedirectMetadata`], such as those for JSON.
        on_redirect_to_login => redirect_to_login(RedirectContext);
        /// `OnRedirectToAccessDenied`: the user lacks permission. By default
        /// like [`on_redirect_to_login`](Self::on_redirect_to_login), with
        /// 403.
        on_redirect_to_access_denied => redirect_to_access_denied(RedirectContext);
        /// `OnRedirectToReturnUrl`: the user signed in or out and goes on. By
        /// default a redirect; for scripts, only a `Location`.
        on_redirect_to_return_url => redirect_to_return_url(RedirectContext);
    }
}

impl CookieAuthenticationEvents {
    pub(crate) async fn login(&self, context: RedirectContext) -> Result<()> {
        match &self.redirect_to_login {
            Some(event) => event(context).await,
            None => context.redirect_or(StatusCodes::STATUS_401_UNAUTHORIZED),
        }
    }

    pub(crate) async fn access_denied(&self, context: RedirectContext) -> Result<()> {
        match &self.redirect_to_access_denied {
            Some(event) => event(context).await,
            None => context.redirect_or(StatusCodes::STATUS_403_FORBIDDEN),
        }
    }

    pub(crate) async fn return_url(&self, context: RedirectContext) -> Result<()> {
        match &self.redirect_to_return_url {
            Some(event) => event(context).await,
            None if is_ajax_request(context.http_context()) => context.set_location(),
            None => context.http_context().response().redirect(&context.redirect_uri()),
        }
    }
}

/// Whether a script of a page sent the request, which can't show another one.
fn is_ajax_request(context: &HttpContext) -> bool {
    const NAME: &str = "X-Requested-With";
    const VALUE: &str = "XMLHttpRequest";
    let request = context.request();
    request.headers().get(NAME).as_deref() == Some(VALUE) || request.query().get(NAME) == Some(VALUE)
}

fn is_redirect_disabled(context: &HttpContext) -> bool {
    context.get_endpoint().is_some_and(|endpoint| {
        let metadata = endpoint.metadata();
        metadata.get_metadata::<DisableCookieRedirectMetadata>().is_some()
            && metadata.get_metadata::<AllowCookieRedirectAttribute>().is_none()
    })
}

/// Getters and setters of fields that the clones of a context share.
macro_rules! shared {
    ($context:ident { $($(#[$doc:meta])* $get:ident, $set:ident: $type:ty;)* }) => {
        impl $context {
            $($(#[$doc])*
            pub fn $get(&self) -> $type {
                self.$get.lock().clone()
            }

            #[doc = concat!("Sets [`", stringify!($get), "`](Self::", stringify!($get), ").")]
            pub fn $set(&self, $get: $type) {
                *self.$get.lock() = $get;
            })*
        }
    };
}

fn share<T>(value: T) -> Arc<Mutex<T>> {
    Arc::new(Mutex::new(value))
}

/// `CookieValidatePrincipalContext`
#[derive(Clone)]
pub struct CookieValidatePrincipalContext {
    base: Base,
    principal: Arc<Mutex<Option<ClaimsPrincipal>>>,
    properties: Arc<Mutex<AuthenticationProperties>>,
    should_renew: Arc<Mutex<bool>>,
}

__authentication_context!(CookieValidatePrincipalContext, CookieAuthenticationOptions);
shared!(CookieValidatePrincipalContext {
    /// `Properties`: what was remembered with the user.
    properties, set_properties: AuthenticationProperties;
    /// `ShouldRenew`: whether to send a new cookie, with this user and these
    /// properties.
    should_renew, set_should_renew: bool;
});

impl CookieValidatePrincipalContext {
    pub(crate) fn new(context: &Context, ticket: &AuthenticationTicket) -> Self {
        Self {
            base: Base::new(context),
            principal: share(Some(ticket.principal().clone())),
            properties: share(ticket.properties().clone()),
            should_renew: share(false),
        }
    }

    /// `Principal`: the user in the cookie. `None` if they were rejected.
    pub fn principal(&self) -> Option<ClaimsPrincipal> {
        self.principal.lock().clone()
    }

    /// `ReplacePrincipal(principal)`: for this request, and if you also set
    /// [`should_renew`](Self::should_renew), for the next ones.
    pub fn replace_principal(&self, principal: ClaimsPrincipal) {
        *self.principal.lock() = Some(principal);
    }

    /// `RejectPrincipal()`: the request goes on as an anonymous one. The
    /// client keeps its cookie, unless you also sign out.
    pub fn reject_principal(&self) {
        *self.principal.lock() = None;
    }
}

/// `CookieSlidingExpirationContext`
#[derive(Clone)]
pub struct CookieSlidingExpirationContext {
    base: Base,
    ticket: AuthenticationTicket,
    elapsed_time: TimeSpan,
    remaining_time: TimeSpan,
    should_renew: Arc<Mutex<bool>>,
}

__authentication_context!(CookieSlidingExpirationContext, CookieAuthenticationOptions);
shared!(CookieSlidingExpirationContext {
    /// `ShouldRenew`: whether to send a new cookie. If not set, whether more
    /// than half of the time has passed.
    should_renew, set_should_renew: bool;
});

impl CookieSlidingExpirationContext {
    pub(crate) fn new(
        context: &Context,
        ticket: AuthenticationTicket,
        elapsed_time: TimeSpan,
        remaining_time: TimeSpan,
    ) -> Self {
        let should_renew = share(remaining_time < elapsed_time);
        Self { base: Base::new(context), ticket, elapsed_time, remaining_time, should_renew }
    }

    /// `Principal`
    pub fn principal(&self) -> &ClaimsPrincipal {
        self.ticket.principal()
    }

    /// `Properties`
    pub fn properties(&self) -> &AuthenticationProperties {
        self.ticket.properties()
    }

    /// `ElapsedTime`: since the cookie was made.
    pub fn elapsed_time(&self) -> TimeSpan {
        self.elapsed_time
    }

    /// `RemainingTime`: until the cookie expires.
    pub fn remaining_time(&self) -> TimeSpan {
        self.remaining_time
    }
}

/// `CookieSigningInContext`
#[derive(Clone)]
pub struct CookieSigningInContext {
    base: Base,
    principal: Arc<Mutex<ClaimsPrincipal>>,
    properties: Arc<Mutex<AuthenticationProperties>>,
    cookie_options: Arc<Mutex<CookieOptions>>,
}

__authentication_context!(CookieSigningInContext, CookieAuthenticationOptions);
shared!(CookieSigningInContext {
    /// `Principal`: the user.
    principal, set_principal: ClaimsPrincipal;
    /// `Properties`: what is remembered with the user, such as when the
    /// cookie expires.
    properties, set_properties: AuthenticationProperties;
    /// `CookieOptions`: the attributes of the cookie. `expires` is set
    /// afterwards, from the properties. Set another domain or path in the
    /// scheme's options: a cookie that is renewed later only has those, and
    /// would be a second one next to this.
    cookie_options, set_cookie_options: CookieOptions;
});

impl CookieSigningInContext {
    pub(crate) fn new(
        context: &Context,
        principal: ClaimsPrincipal,
        properties: AuthenticationProperties,
        cookie_options: CookieOptions,
    ) -> Self {
        Self {
            base: Base::new(context),
            principal: share(principal),
            properties: share(properties),
            cookie_options: share(cookie_options),
        }
    }
}

/// `CookieSignedInContext`
#[derive(Clone)]
pub struct CookieSignedInContext {
    base: Base,
    principal: ClaimsPrincipal,
    properties: Arc<Mutex<AuthenticationProperties>>,
}

__authentication_context!(CookieSignedInContext, CookieAuthenticationOptions);
shared!(CookieSignedInContext {
    /// `Properties`: the `redirect_uri` can still be changed.
    properties, set_properties: AuthenticationProperties;
});

impl CookieSignedInContext {
    pub(crate) fn new(context: &Context, principal: ClaimsPrincipal, properties: AuthenticationProperties) -> Self {
        Self { base: Base::new(context), principal, properties: share(properties) }
    }

    /// `Principal`: the user.
    pub fn principal(&self) -> &ClaimsPrincipal {
        &self.principal
    }
}

/// `CookieSigningOutContext`
#[derive(Clone)]
pub struct CookieSigningOutContext {
    base: Base,
    properties: Arc<Mutex<AuthenticationProperties>>,
    cookie_options: Arc<Mutex<CookieOptions>>,
}

__authentication_context!(CookieSigningOutContext, CookieAuthenticationOptions);
shared!(CookieSigningOutContext {
    /// `Properties`
    properties, set_properties: AuthenticationProperties;
    /// `CookieOptions`: the attributes of the cookie. Its domain and path
    /// must be those it was made with.
    cookie_options, set_cookie_options: CookieOptions;
});

impl CookieSigningOutContext {
    pub(crate) fn new(context: &Context, properties: AuthenticationProperties, cookie_options: CookieOptions) -> Self {
        Self { base: Base::new(context), properties: share(properties), cookie_options: share(cookie_options) }
    }
}

/// `RedirectContext<CookieAuthenticationOptions>`
#[derive(Clone)]
pub struct RedirectContext {
    base: Base,
    redirect_uri: Arc<Mutex<String>>,
    properties: AuthenticationProperties,
}

__authentication_context!(RedirectContext, CookieAuthenticationOptions);
shared!(RedirectContext {
    /// `RedirectUri`: where to send the user.
    redirect_uri, set_redirect_uri: String;
});

impl RedirectContext {
    pub(crate) fn new(context: &Context, properties: AuthenticationProperties, redirect_uri: String) -> Self {
        Self { base: Base::new(context), redirect_uri: share(redirect_uri), properties }
    }

    /// `Properties`
    pub fn properties(&self) -> &AuthenticationProperties {
        &self.properties
    }

    fn set_location(&self) -> Result<()> {
        self.http_context().response().headers().set("Location", &self.redirect_uri())
    }

    fn redirect_or(&self, status_code: u16) -> Result<()> {
        let context = self.http_context();
        if is_ajax_request(context) || is_redirect_disabled(context) {
            self.set_location()?;
            return context.response().set_status_code(status_code);
        }
        context.response().redirect(&self.redirect_uri())
    }
}
