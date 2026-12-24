//! `AuthenticationService` and `AuthenticationSchemeProvider`

use crate::handler::IAuthenticationHandler;
use crate::{AuthenticateResult, AuthenticationOptions, AuthenticationProperties, AuthenticationScheme};
use parking_lot::Mutex;
use rustnet_aspnetcore_http::HttpContext;
use rustnet_extensions_options::IOptions;
use rustnet_system::{Exception, Result};
use std::fmt;
use std::sync::Arc;

/// `IAuthenticationSchemeProvider`: the schemes an application has.
pub struct AuthenticationSchemeProvider {
    options: Arc<dyn IOptions<AuthenticationOptions>>,
}

impl AuthenticationSchemeProvider {
    pub(crate) fn new(options: Arc<dyn IOptions<AuthenticationOptions>>) -> Self {
        Self { options }
    }

    /// `GetAllSchemesAsync()`
    pub fn get_all_schemes(&self) -> Result<Vec<Arc<AuthenticationScheme>>> {
        Ok(self.options.value()?.schemes().to_vec())
    }

    /// `GetSchemeAsync(name)`
    pub fn get_scheme(&self, name: &str) -> Result<Option<Arc<AuthenticationScheme>>> {
        Ok(self.options.value()?.schemes().iter().find(|scheme| scheme.name() == name).cloned())
    }

    /// `GetDefaultAuthenticateSchemeAsync()`: its name.
    pub fn get_default_authenticate_scheme(&self) -> Result<Option<String>> {
        Ok(self.options.value()?.authenticate_scheme().map(str::to_owned))
    }

    /// `GetDefaultChallengeSchemeAsync()`: its name.
    pub fn get_default_challenge_scheme(&self) -> Result<Option<String>> {
        Ok(self.options.value()?.challenge_scheme().map(str::to_owned))
    }

    /// `GetDefaultForbidSchemeAsync()`: its name.
    pub fn get_default_forbid_scheme(&self) -> Result<Option<String>> {
        Ok(self.options.value()?.forbid_scheme().map(str::to_owned))
    }
}

impl fmt::Debug for AuthenticationSchemeProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AuthenticationSchemeProvider")
    }
}

/// `IAuthenticationService`: runs the schemes' handlers. Use it through
/// [`AuthenticationHttpContextExtensions`](crate::AuthenticationHttpContextExtensions).
#[derive(Debug)]
pub struct AuthenticationService {
    schemes: Arc<AuthenticationSchemeProvider>,
}

/// The request's handlers, by scheme (`IAuthenticationHandlerProvider`).
#[derive(Default)]
struct RequestHandlers(Mutex<Vec<(String, Arc<dyn IAuthenticationHandler>)>>);

impl RequestHandlers {
    fn get(&self, scheme: &str) -> Option<Arc<dyn IAuthenticationHandler>> {
        self.0.lock().iter().find(|(name, _)| name == scheme).map(|(_, handler)| handler.clone())
    }
}

impl AuthenticationService {
    pub(crate) fn new(schemes: Arc<AuthenticationSchemeProvider>) -> Self {
        Self { schemes }
    }

    fn handler(&self, context: &HttpContext, name: &str) -> Result<Arc<dyn IAuthenticationHandler>> {
        let handlers = match context.features().get::<RequestHandlers>() {
            Some(handlers) => handlers,
            None => {
                context.features().set(RequestHandlers::default());
                context.features().get::<RequestHandlers>().unwrap_or_default()
            }
        };
        if let Some(handler) = handlers.get(name) {
            return Ok(handler);
        }
        let Some(scheme) = self.schemes.get_scheme(name)? else {
            let schemes = self.schemes.get_all_schemes()?;
            let names: Vec<&str> = schemes.iter().map(|scheme| scheme.name()).collect();
            return Err(Exception::invalid_operation(if names.is_empty() {
                format!(
                    "No authentication handlers are registered. Did you forget to call add_authentication().add_scheme(\"{name}\", ...)?"
                )
            } else {
                format!(
                    "No authentication handler is registered for the scheme '{name}'. The registered schemes are: {}.",
                    names.join(", ")
                )
            }));
        };
        let created = scheme.create_handler(context)?;
        let mut handlers = handlers.0.lock();
        // Another task may have been faster: all must share one handler.
        if let Some((_, existing)) = handlers.iter().find(|(scheme, _)| scheme == name) {
            return Ok(existing.clone());
        }
        handlers.push((name.to_owned(), created.clone()));
        Ok(created)
    }

    /// `AuthenticateAsync(context, scheme)`: `None` is the default scheme.
    pub async fn authenticate_async(&self, context: &HttpContext, scheme: Option<&str>) -> Result<AuthenticateResult> {
        let default = if scheme.is_none() { self.schemes.get_default_authenticate_scheme()? } else { None };
        let scheme = required(scheme, default.as_deref(), "DefaultAuthenticateScheme")?;
        self.handler(context, scheme)?.authenticate_async(context).await
    }

    /// `ChallengeAsync(context, scheme, properties)`: asks the user to sign
    /// in. `None` is the default scheme.
    pub async fn challenge_async(
        &self,
        context: &HttpContext,
        scheme: Option<&str>,
        properties: &AuthenticationProperties,
    ) -> Result<()> {
        let default = if scheme.is_none() { self.schemes.get_default_challenge_scheme()? } else { None };
        let scheme = required(scheme, default.as_deref(), "DefaultChallengeScheme")?;
        self.handler(context, scheme)?.challenge_async(context, properties).await
    }

    /// `ForbidAsync(context, scheme, properties)`: tells the user they lack
    /// permission. `None` is the default scheme.
    pub async fn forbid_async(
        &self,
        context: &HttpContext,
        scheme: Option<&str>,
        properties: &AuthenticationProperties,
    ) -> Result<()> {
        let default = if scheme.is_none() { self.schemes.get_default_forbid_scheme()? } else { None };
        let scheme = required(scheme, default.as_deref(), "DefaultForbidScheme")?;
        self.handler(context, scheme)?.forbid_async(context, properties).await
    }
}

fn required<'a>(scheme: Option<&'a str>, default: Option<&'a str>, option: &str) -> Result<&'a str> {
    scheme.or(default).ok_or_else(|| {
        Exception::invalid_operation(format!(
            "No authenticationScheme was specified, and there was no {option} found. The default schemes can be set \
             using either add_authentication_with_scheme(default_scheme) or add_authentication_with(|options| ...)."
        ))
    })
}
