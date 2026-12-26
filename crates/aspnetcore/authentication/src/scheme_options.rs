//! `AuthenticationSchemeOptions`

use crate::handler::Operation;
use rustnet_aspnetcore_http::HttpContext;
use rustnet_system::DateTimeOffset;
use std::fmt;
use std::sync::Arc;

type Selector = Arc<dyn Fn(&HttpContext) -> Option<String> + Send + Sync>;
type TimeProvider = Arc<dyn Fn() -> DateTimeOffset + Send + Sync>;

/// `AuthenticationSchemeOptions`: what the options of most schemes have in
/// common, mainly to leave some of the work to another scheme.
///
/// Options that contain it dereference to it, as they inherit from it in
/// .NET: `options.forward_challenge = Some("Cookies".into())`. For a handler
/// of your own, see
/// [`AuthenticationHandler::scheme_options`](crate::AuthenticationHandler::scheme_options).
///
/// An operation goes to the scheme that its `forward_*` option names, or else
/// to the one [`set_forward_default_selector`](Self::set_forward_default_selector)
/// chooses, or else to [`forward_default`](Self::forward_default). The scheme
/// handles it itself if there is none, or if it is its own name.
#[derive(Clone, Default)]
pub struct AuthenticationSchemeOptions {
    /// `ClaimsIssuer`: the issuer of claims that the scheme makes.
    pub claims_issuer: Option<String>,
    /// `ForwardDefault`
    pub forward_default: Option<String>,
    /// `ForwardAuthenticate`
    pub forward_authenticate: Option<String>,
    /// `ForwardChallenge`
    pub forward_challenge: Option<String>,
    /// `ForwardForbid`
    pub forward_forbid: Option<String>,
    /// `ForwardSignIn`
    pub forward_sign_in: Option<String>,
    /// `ForwardSignOut`
    pub forward_sign_out: Option<String>,
    forward_default_selector: Option<Selector>,
    time_provider: Option<TimeProvider>,
}

impl AuthenticationSchemeOptions {
    /// `ForwardDefaultSelector`: chooses a scheme for each request. `None`
    /// goes on with [`forward_default`](Self::forward_default).
    pub fn set_forward_default_selector(
        &mut self,
        selector: impl Fn(&HttpContext) -> Option<String> + Send + Sync + 'static,
    ) {
        self.forward_default_selector = Some(Arc::new(selector));
    }

    /// `TimeProvider`: tells the time instead of the system's clock, so that
    /// tests can let a sign-in expire.
    pub fn set_time_provider(&mut self, utc_now: impl Fn() -> DateTimeOffset + Send + Sync + 'static) {
        self.time_provider = Some(Arc::new(utc_now));
    }

    /// `TimeProvider.GetUtcNow()`
    pub fn utc_now(&self) -> DateTimeOffset {
        self.time_provider.as_ref().map_or_else(DateTimeOffset::utc_now, |utc_now| utc_now())
    }

    /// `ResolveTarget(scheme)`: where the scheme called `own` sends
    /// `operation`, unless it handles it itself.
    pub(crate) fn resolve_target(&self, operation: Operation, own: &str, context: &HttpContext) -> Option<String> {
        let forward = match operation {
            Operation::Authenticate => &self.forward_authenticate,
            Operation::Challenge => &self.forward_challenge,
            Operation::Forbid => &self.forward_forbid,
            Operation::SignIn => &self.forward_sign_in,
            Operation::SignOut => &self.forward_sign_out,
        };
        let target = forward
            .clone()
            .or_else(|| self.forward_default_selector.as_ref()?(context))
            .or_else(|| self.forward_default.clone());
        target.filter(|target| target != own)
    }
}

impl fmt::Debug for AuthenticationSchemeOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AuthenticationSchemeOptions")
            .field("claims_issuer", &self.claims_issuer)
            .field("forward_default", &self.forward_default)
            .field("forward_authenticate", &self.forward_authenticate)
            .field("forward_challenge", &self.forward_challenge)
            .field("forward_forbid", &self.forward_forbid)
            .field("forward_sign_in", &self.forward_sign_in)
            .field("forward_sign_out", &self.forward_sign_out)
            .field("forward_default_selector", &self.forward_default_selector.is_some())
            .finish_non_exhaustive()
    }
}

/// Makes scheme options dereference to the `AuthenticationSchemeOptions` in
/// their field `base`.
#[doc(hidden)]
#[macro_export]
macro_rules! __inherit_scheme_options {
    ($options:ty) => {
        impl ::std::ops::Deref for $options {
            type Target = $crate::AuthenticationSchemeOptions;

            fn deref(&self) -> &Self::Target {
                &self.base
            }
        }

        impl ::std::ops::DerefMut for $options {
            fn deref_mut(&mut self) -> &mut Self::Target {
                &mut self.base
            }
        }
    };
}
