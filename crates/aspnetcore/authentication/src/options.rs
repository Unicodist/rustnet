//! `AuthenticationOptions` and `AuthenticationScheme`

use crate::handler::{AuthenticationHandler, HandlerFactory, IAuthenticationHandler, SchemeHandler};
use rustnet_aspnetcore_http::HttpContext;
use rustnet_extensions_configuration_abstractions::IConfiguration;
use rustnet_extensions_dependency_injection_abstractions::Injectable;
use rustnet_extensions_options::IConfigureOptions;
use rustnet_system::{Exception, Result};
use std::fmt;
use std::sync::Arc;

/// `AuthenticationScheme`: a name for a handler and its options.
pub struct AuthenticationScheme {
    name: String,
    factory: HandlerFactory,
}

impl AuthenticationScheme {
    pub(crate) fn new<H: AuthenticationHandler + Injectable>(name: String) -> Self {
        Self { name, factory: SchemeHandler::<H>::create }
    }

    /// `Name`
    pub fn name(&self) -> &str {
        &self.name
    }

    pub(crate) fn create_handler(self: &Arc<Self>, context: &HttpContext) -> Result<Arc<dyn IAuthenticationHandler>> {
        (self.factory)(context, self)
    }
}

impl fmt::Debug for AuthenticationScheme {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "AuthenticationScheme({})", self.name)
    }
}

/// `AuthenticationOptions`: which scheme to use when none is named. The
/// `default_*_scheme`s fall back to [`default_scheme`](Self::default_scheme),
/// and that to the only scheme there is.
#[derive(Debug)]
pub struct AuthenticationOptions {
    /// `DefaultScheme`
    pub default_scheme: Option<String>,
    /// `DefaultAuthenticateScheme`: finds out who sends each request.
    pub default_authenticate_scheme: Option<String>,
    /// `DefaultChallengeScheme`: asks an anonymous user to sign in.
    pub default_challenge_scheme: Option<String>,
    /// `DefaultForbidScheme`: refuses a user who lacks permission. Falls
    /// back to the challenge scheme.
    pub default_forbid_scheme: Option<String>,
    /// `DefaultSignInScheme`: remembers who signed in.
    pub default_sign_in_scheme: Option<String>,
    /// `DefaultSignOutScheme`: forgets who signed in. Falls back to the
    /// sign-in scheme.
    pub default_sign_out_scheme: Option<String>,
    /// `RequireAuthenticatedSignIn`: whether only an identity with an
    /// authentication type can sign in. True by default.
    pub require_authenticated_sign_in: bool,
    schemes: Vec<Arc<AuthenticationScheme>>,
}

impl Default for AuthenticationOptions {
    fn default() -> Self {
        Self {
            default_scheme: None,
            default_authenticate_scheme: None,
            default_challenge_scheme: None,
            default_forbid_scheme: None,
            default_sign_in_scheme: None,
            default_sign_out_scheme: None,
            require_authenticated_sign_in: true,
            schemes: Vec::new(),
        }
    }
}

impl AuthenticationOptions {
    /// `Schemes`
    pub fn schemes(&self) -> &[Arc<AuthenticationScheme>] {
        &self.schemes
    }

    fn default_or<'a>(&'a self, scheme: &'a Option<String>) -> Option<&'a str> {
        scheme.as_deref().or(self.default_scheme.as_deref()).or(match self.schemes.as_slice() {
            [only] => Some(only.name()),
            _ => None,
        })
    }

    pub(crate) fn authenticate_scheme(&self) -> Option<&str> {
        self.default_or(&self.default_authenticate_scheme)
    }

    pub(crate) fn challenge_scheme(&self) -> Option<&str> {
        self.default_or(&self.default_challenge_scheme)
    }

    pub(crate) fn forbid_scheme(&self) -> Option<&str> {
        self.default_forbid_scheme.as_deref().or_else(|| self.challenge_scheme())
    }

    pub(crate) fn sign_in_scheme(&self) -> Option<&str> {
        self.default_or(&self.default_sign_in_scheme)
    }

    pub(crate) fn sign_out_scheme(&self) -> Option<&str> {
        self.default_sign_out_scheme.as_deref().or_else(|| self.sign_in_scheme())
    }
}

/// `AuthenticationOptions.AddScheme`
pub(crate) struct AddScheme(pub Arc<AuthenticationScheme>);

impl IConfigureOptions<AuthenticationOptions> for AddScheme {
    fn configure(&self, options: &mut AuthenticationOptions) -> Result<()> {
        if options.schemes.iter().any(|scheme| scheme.name == self.0.name) {
            return Err(Exception::invalid_operation(format!("Scheme already exists: {}", self.0.name)));
        }
        options.schemes.push(self.0.clone());
        Ok(())
    }
}

/// `Authentication:DefaultScheme`. The application's code overrides it.
pub(crate) struct ReadDefaultScheme(pub Option<Arc<dyn IConfiguration>>);

impl IConfigureOptions<AuthenticationOptions> for ReadDefaultScheme {
    fn configure(&self, options: &mut AuthenticationOptions) -> Result<()> {
        let scheme = self.0.as_ref().and_then(|configuration| configuration.get("Authentication:DefaultScheme"));
        if let Some(scheme) = scheme.filter(|scheme| !scheme.is_empty()) {
            options.default_scheme = Some(scheme);
        }
        Ok(())
    }
}
