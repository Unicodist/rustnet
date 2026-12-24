//! `AuthenticateResult` and `AuthenticationTicket`

use crate::AuthenticationProperties;
use rustnet_security_claims::ClaimsPrincipal;
use rustnet_system::Exception;
use std::sync::Arc;

/// `AuthenticationTicket`: a user, and the scheme that says so.
#[derive(Debug, Clone)]
pub struct AuthenticationTicket {
    principal: ClaimsPrincipal,
    properties: Arc<AuthenticationProperties>,
    authentication_scheme: Arc<str>,
}

impl AuthenticationTicket {
    /// `new AuthenticationTicket(principal, authenticationScheme)`
    pub fn new(principal: ClaimsPrincipal, authentication_scheme: &str) -> Self {
        Self::with_properties(principal, AuthenticationProperties::new(), authentication_scheme)
    }

    /// `new AuthenticationTicket(principal, properties, authenticationScheme)`
    pub fn with_properties(
        principal: ClaimsPrincipal,
        properties: AuthenticationProperties,
        authentication_scheme: &str,
    ) -> Self {
        Self { principal, properties: Arc::new(properties), authentication_scheme: authentication_scheme.into() }
    }

    /// `Principal`
    pub fn principal(&self) -> &ClaimsPrincipal {
        &self.principal
    }

    /// `Properties`
    pub fn properties(&self) -> &AuthenticationProperties {
        &self.properties
    }

    /// `AuthenticationScheme`
    pub fn authentication_scheme(&self) -> &str {
        &self.authentication_scheme
    }

    pub(crate) fn replace_principal(self, principal: ClaimsPrincipal) -> Self {
        Self { principal, ..self }
    }
}

/// `AuthenticateResult`: what a scheme found out about a request.
#[derive(Debug, Clone)]
pub struct AuthenticateResult {
    outcome: Outcome,
}

#[derive(Debug, Clone)]
enum Outcome {
    Success(AuthenticationTicket),
    Failure(Exception),
    None,
}

impl AuthenticateResult {
    /// `AuthenticateResult.Success(ticket)`: the request is from this user.
    pub fn success(ticket: AuthenticationTicket) -> Self {
        Self { outcome: Outcome::Success(ticket) }
    }

    /// `AuthenticateResult.NoResult()`: the request has nothing for this
    /// scheme.
    pub fn no_result() -> Self {
        Self { outcome: Outcome::None }
    }

    /// `AuthenticateResult.Fail(failure)`: the request's credentials are not
    /// valid. It goes on as an anonymous one.
    pub fn fail(failure: Exception) -> Self {
        Self { outcome: Outcome::Failure(failure) }
    }

    /// `AuthenticateResult.Fail(failureMessage)`
    pub fn fail_with_message(message: impl Into<String>) -> Self {
        Self::fail(Exception::custom("Microsoft.AspNetCore.Authentication.AuthenticationFailureException", message))
    }

    /// `Succeeded`
    pub fn succeeded(&self) -> bool {
        self.ticket().is_some()
    }

    /// `None`: whether there was nothing for the scheme.
    pub fn none(&self) -> bool {
        matches!(self.outcome, Outcome::None)
    }

    /// `Failure`
    pub fn failure(&self) -> Option<&Exception> {
        match &self.outcome {
            Outcome::Failure(failure) => Some(failure),
            _ => None,
        }
    }

    /// `Ticket`
    pub fn ticket(&self) -> Option<&AuthenticationTicket> {
        match &self.outcome {
            Outcome::Success(ticket) => Some(ticket),
            _ => None,
        }
    }

    /// `Principal`
    pub fn principal(&self) -> Option<&ClaimsPrincipal> {
        self.ticket().map(AuthenticationTicket::principal)
    }

    /// `Properties`
    pub fn properties(&self) -> Option<&AuthenticationProperties> {
        self.ticket().map(AuthenticationTicket::properties)
    }
}
