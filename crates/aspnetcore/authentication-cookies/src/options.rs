//! `CookieAuthenticationOptions` and `CookieAuthenticationDefaults`

use crate::{ChunkingCookieManager, CookieAuthenticationEvents, ICookieManager, ITicketStore};
use rustnet_aspnetcore_authentication::{
    __inherit_scheme_options, AuthenticationSchemeOptions, AuthenticationTicket, ISecureDataFormat, TicketDataFormat,
};
use rustnet_aspnetcore_data_protection::{DataProtectionProviderExtensions, IDataProtectionProvider};
use rustnet_aspnetcore_http::{CookieBuilder, CookieSecurePolicy, PathString, SameSiteMode};
use rustnet_extensions_dependency_injection_abstractions::Injectable;
use rustnet_extensions_options::IPostConfigureOptions;
use rustnet_system::{Exception, Result, TimeSpan};
use rustnet_uri::Uri;
use std::fmt;
use std::sync::Arc;

/// `CookieAuthenticationDefaults`
#[derive(Debug)]
pub struct CookieAuthenticationDefaults;

impl CookieAuthenticationDefaults {
    /// `AuthenticationScheme`
    pub const AUTHENTICATION_SCHEME: &'static str = "Cookies";
    /// `CookiePrefix`: cookies are called this and the name of the scheme.
    pub const COOKIE_PREFIX: &'static str = ".AspNetCore.";
    /// `LoginPath`
    pub const LOGIN_PATH: &'static str = "/Account/Login";
    /// `LogoutPath`
    pub const LOGOUT_PATH: &'static str = "/Account/Logout";
    /// `AccessDeniedPath`
    pub const ACCESS_DENIED_PATH: &'static str = "/Account/AccessDenied";
    /// `ReturnUrlParameter`
    pub const RETURN_URL_PARAMETER: &'static str = "ReturnUrl";
}

/// `CookieAuthenticationOptions`: how a scheme signs users in with a cookie.
/// Also has the options of [`AuthenticationSchemeOptions`], such as
/// `forward_challenge`.
#[derive(Clone)]
pub struct CookieAuthenticationOptions {
    /// `Cookie`: the cookie's name and attributes. By default its name is
    /// `.AspNetCore.` and the scheme's, its path the application's base path,
    /// it is hidden from scripts, `SameSite=Lax`, and `Secure` if the user
    /// signs in over HTTPS.
    pub cookie: CookieBuilder,
    /// `ExpireTimeSpan`: how long users stay signed in: 14 days by default.
    /// Also ends sign-ins whose cookie the browser forgets when it closes.
    pub expire_time_span: TimeSpan,
    /// `SlidingExpiration`: whether that time starts again when a user is
    /// active in its second half. True by default.
    pub sliding_expiration: bool,
    /// `LoginPath`: where users who must sign in are sent, `/Account/Login`
    /// by default.
    pub login_path: PathString,
    /// `LogoutPath`: signing out at this path goes on to the return URL in
    /// the query. `/Account/Logout` by default.
    pub logout_path: PathString,
    /// `AccessDeniedPath`: where users who lack permission are sent,
    /// `/Account/AccessDenied` by default.
    pub access_denied_path: PathString,
    /// `ReturnUrlParameter`: the query parameter that says where to go after
    /// signing in, `ReturnUrl` by default.
    pub return_url_parameter: String,
    /// `Events`: functions of yours to call while users sign in and out and
    /// requests are authenticated.
    pub events: CookieAuthenticationEvents,
    /// `SessionStore`: keeps the users on the server, and only a key in the
    /// cookie. See [`ITicketStore`].
    pub session_store: Option<Arc<dyn ITicketStore>>,
    /// `CookieManager`: reads and writes the cookie. By default a
    /// [`ChunkingCookieManager`].
    pub cookie_manager: Option<Arc<dyn ICookieManager>>,
    /// `DataProtectionProvider`: encrypts the cookie. By default the
    /// application's.
    pub data_protection_provider: Option<Arc<dyn IDataProtectionProvider>>,
    /// `TicketDataFormat`: the contents of the cookie. By default a
    /// [`TicketDataFormat`] with
    /// [`data_protection_provider`](Self::data_protection_provider).
    pub ticket_data_format: Option<Arc<dyn ISecureDataFormat<AuthenticationTicket>>>,
    /// The options of the base class.
    pub base: AuthenticationSchemeOptions,
}

__inherit_scheme_options!(CookieAuthenticationOptions);

impl Default for CookieAuthenticationOptions {
    fn default() -> Self {
        Self {
            cookie: CookieBuilder {
                same_site: SameSiteMode::Lax,
                http_only: true,
                secure_policy: CookieSecurePolicy::SameAsRequest,
                is_essential: true,
                ..Default::default()
            },
            expire_time_span: TimeSpan::from_ticks(14 * TimeSpan::TICKS_PER_DAY),
            sliding_expiration: true,
            login_path: CookieAuthenticationDefaults::LOGIN_PATH.into(),
            logout_path: CookieAuthenticationDefaults::LOGOUT_PATH.into(),
            access_denied_path: CookieAuthenticationDefaults::ACCESS_DENIED_PATH.into(),
            return_url_parameter: CookieAuthenticationDefaults::RETURN_URL_PARAMETER.to_owned(),
            events: CookieAuthenticationEvents::default(),
            session_store: None,
            cookie_manager: None,
            data_protection_provider: None,
            ticket_data_format: None,
            base: AuthenticationSchemeOptions::default(),
        }
    }
}

impl fmt::Debug for CookieAuthenticationOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CookieAuthenticationOptions")
            .field("cookie", &self.cookie)
            .field("expire_time_span", &self.expire_time_span)
            .field("sliding_expiration", &self.sliding_expiration)
            .field("login_path", &self.login_path)
            .field("logout_path", &self.logout_path)
            .field("access_denied_path", &self.access_denied_path)
            .field("return_url_parameter", &self.return_url_parameter)
            .field("events", &self.events)
            .field("session_store", &self.session_store.is_some())
            .field("base", &self.base)
            .finish_non_exhaustive()
    }
}

/// What [`PostConfigureCookieAuthenticationOptions`] sets.
fn not_configured(option: &str) -> Exception {
    Exception::invalid_operation(format!("CookieAuthenticationOptions::{option} isn't set. Use add_cookie()."))
}

impl CookieAuthenticationOptions {
    pub(crate) fn cookie_name(&self) -> Result<&str> {
        self.cookie.name.as_deref().ok_or_else(|| not_configured("cookie.name"))
    }

    pub(crate) fn manager(&self) -> Result<&dyn ICookieManager> {
        self.cookie_manager.as_deref().ok_or_else(|| not_configured("cookie_manager"))
    }

    pub(crate) fn data_format(&self) -> Result<&dyn ISecureDataFormat<AuthenticationTicket>> {
        self.ticket_data_format.as_deref().ok_or_else(|| not_configured("ticket_data_format"))
    }
}

/// `PostConfigureCookieAuthenticationOptions`: the defaults that depend on
/// the scheme and on services.
#[derive(Injectable)]
#[injectable(implements(dyn IPostConfigureOptions<CookieAuthenticationOptions>))]
pub(crate) struct PostConfigureCookieAuthenticationOptions {
    data_protection: Option<Arc<dyn IDataProtectionProvider>>,
}

impl IPostConfigureOptions<CookieAuthenticationOptions> for PostConfigureCookieAuthenticationOptions {
    fn post_configure(&self, name: &str, options: &mut CookieAuthenticationOptions) -> Result<()> {
        if options.cookie.name.as_deref().is_none_or(str::is_empty) {
            let name = Uri::escape_data_string(name);
            options.cookie.name = Some(format!("{}{name}", CookieAuthenticationDefaults::COOKIE_PREFIX));
        }
        if options.ticket_data_format.is_none() {
            let provider = options.data_protection_provider.clone().or_else(|| self.data_protection.clone());
            let provider = provider.ok_or_else(|| not_configured("data_protection_provider"))?;
            let protector = provider.create_protector_for([
                "Microsoft.AspNetCore.Authentication.Cookies.CookieAuthenticationMiddleware",
                name,
                "v2",
            ])?;
            options.ticket_data_format = Some(Arc::new(TicketDataFormat::new(protector)));
            options.data_protection_provider = Some(provider);
        }
        options.cookie_manager.get_or_insert_with(|| Arc::new(ChunkingCookieManager::default()));
        for (path, default) in [
            (&mut options.login_path, CookieAuthenticationDefaults::LOGIN_PATH),
            (&mut options.logout_path, CookieAuthenticationDefaults::LOGOUT_PATH),
            (&mut options.access_denied_path, CookieAuthenticationDefaults::ACCESS_DENIED_PATH),
        ] {
            if !path.has_value() {
                *path = default.into();
            }
        }
        Ok(())
    }
}
