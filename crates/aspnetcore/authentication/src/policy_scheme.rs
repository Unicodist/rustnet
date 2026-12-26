//! `PolicySchemeHandler`

use crate::{
    AuthenticateResult, AuthenticationHandler, AuthenticationHandlerContext, AuthenticationProperties,
    AuthenticationSchemeOptions,
};
use rustnet_extensions_dependency_injection_abstractions::Injectable;
use rustnet_system::{Exception, Result};

/// `PolicySchemeOptions`: where a policy scheme forwards to.
pub type PolicySchemeOptions = AuthenticationSchemeOptions;

/// `PolicySchemeHandler`: the handler of
/// [`add_policy_scheme`](crate::AuthenticationBuilder::add_policy_scheme). It
/// can't do anything itself.
#[derive(Debug, Injectable)]
pub struct PolicySchemeHandler {}

type Context = AuthenticationHandlerContext<PolicySchemeOptions>;

fn not_forwarded(context: &Context) -> Exception {
    Exception::invalid_operation(format!(
        "The policy scheme '{}' doesn't say which scheme to forward this to. Set forward_default, or the forward \
         option for the operation.",
        context.scheme().name()
    ))
}

impl AuthenticationHandler for PolicySchemeHandler {
    type Options = PolicySchemeOptions;

    const AUTHENTICATES_BEFORE_CHALLENGE: bool = false;

    fn scheme_options(options: &PolicySchemeOptions) -> Option<&AuthenticationSchemeOptions> {
        Some(options)
    }

    async fn handle_authenticate_async(&self, context: &Context) -> Result<AuthenticateResult> {
        Err(not_forwarded(context))
    }

    async fn handle_challenge_async(&self, context: &Context, _properties: &AuthenticationProperties) -> Result<()> {
        Err(not_forwarded(context))
    }

    async fn handle_forbidden_async(&self, context: &Context, _properties: &AuthenticationProperties) -> Result<()> {
        Err(not_forwarded(context))
    }

    async fn handle_sign_in_async(
        &self,
        context: &Context,
        _user: rustnet_security_claims::ClaimsPrincipal,
        _properties: AuthenticationProperties,
    ) -> Result<()> {
        Err(not_forwarded(context))
    }

    async fn handle_sign_out_async(&self, context: &Context, _properties: &AuthenticationProperties) -> Result<()> {
        Err(not_forwarded(context))
    }
}
