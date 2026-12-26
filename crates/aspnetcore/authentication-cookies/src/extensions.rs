//! `CookieExtensions`

use crate::options::PostConfigureCookieAuthenticationOptions;
use crate::{CookieAuthenticationDefaults, CookieAuthenticationHandler, CookieAuthenticationOptions};
use rustnet_aspnetcore_authentication::AuthenticationBuilder;
use rustnet_extensions_dependency_injection_abstractions::ServiceDescriptor;
use rustnet_extensions_options::{IPostConfigureOptions, OptionsServiceCollectionExtensions};

/// `CookieExtensions`
pub trait CookieExtensions: Sized {
    /// `AddCookie()`: adds the scheme `Cookies`.
    fn add_cookie(self) -> Self {
        self.add_cookie_with(|_| {})
    }

    /// `AddCookie(options => ...)`
    fn add_cookie_with(self, configure: impl Fn(&mut CookieAuthenticationOptions) + Send + Sync + 'static) -> Self {
        self.add_cookie_scheme(CookieAuthenticationDefaults::AUTHENTICATION_SCHEME, configure)
    }

    /// `AddCookie(authenticationScheme, options => ...)`: adds a scheme of
    /// another name, which has its own cookie.
    fn add_cookie_scheme(
        self,
        authentication_scheme: impl Into<String>,
        configure: impl Fn(&mut CookieAuthenticationOptions) + Send + Sync + 'static,
    ) -> Self;
}

impl CookieExtensions for AuthenticationBuilder<'_> {
    fn add_cookie_scheme(
        mut self,
        authentication_scheme: impl Into<String>,
        configure: impl Fn(&mut CookieAuthenticationOptions) + Send + Sync + 'static,
    ) -> Self {
        let scheme = authentication_scheme.into();
        let services = self.services();
        services
            .try_add_enumerable(ServiceDescriptor::singleton::<
                dyn IPostConfigureOptions<CookieAuthenticationOptions>,
                PostConfigureCookieAuthenticationOptions,
            >())
            .expect("the descriptor has an implementation type");
        services.add_options_named::<CookieAuthenticationOptions>(scheme.as_str()).validate_with_message(
            |options| options.cookie.expiration.is_none(),
            "cookie.expiration is ignored, use expire_time_span instead.",
        );
        self.add_scheme::<CookieAuthenticationHandler>(scheme, configure)
    }
}
