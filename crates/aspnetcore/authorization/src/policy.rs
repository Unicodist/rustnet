//! `AuthorizationPolicy` and `AuthorizationPolicyBuilder`

use crate::{
    AssertionRequirement, AuthorizationHandlerContext, AuthorizationRequirement, ClaimsAuthorizationRequirement,
    DenyAnonymousAuthorizationRequirement, IAuthorizationPolicyProvider, IAuthorizationRequirement,
    NameAuthorizationRequirement, RolesAuthorizationRequirement,
};
use rustnet_aspnetcore_http::{AuthorizeAttribute, add_authorization_policy_type};
use rustnet_system::{Exception, Result};
use std::sync::Arc;

/// `AuthorizationPolicy`: requirements that must all be met, and the
/// authentication schemes that say who the user is. Cheap to clone.
#[derive(Debug, Clone)]
pub struct AuthorizationPolicy {
    inner: Arc<Inner>,
}

#[derive(Debug)]
struct Inner {
    requirements: Vec<AuthorizationRequirement>,
    authentication_schemes: Vec<String>,
}

impl AuthorizationPolicy {
    /// `Requirements`: at least one.
    pub fn requirements(&self) -> &[AuthorizationRequirement] {
        &self.inner.requirements
    }

    /// `AuthenticationSchemes`: if there are any, the user is who these say
    /// it is, not the default scheme.
    pub fn authentication_schemes(&self) -> &[String] {
        &self.inner.authentication_schemes
    }

    /// `CombineAsync(policyProvider, authorizeData, policies)`: the one policy
    /// that all of these amount to, or the fallback policy when there are
    /// none.
    pub async fn combine_async(
        provider: &dyn IAuthorizationPolicyProvider,
        authorize_data: impl IntoIterator<Item = &AuthorizeAttribute>,
        policies: impl IntoIterator<Item = &AuthorizationPolicy>,
    ) -> Result<Option<AuthorizationPolicy>> {
        // Not held across the awaits, so the iterators needn't be Send.
        let data: Vec<AuthorizeAttribute> = authorize_data.into_iter().cloned().collect();
        let policies: Vec<AuthorizationPolicy> = policies.into_iter().cloned().collect();
        if data.is_empty() && policies.is_empty() {
            return provider.get_fallback_policy_async().await;
        }
        let mut builder = AuthorizationPolicyBuilder::new();
        for data in data {
            let mut use_default = true;
            if let Some(name) = data.policy.as_deref().filter(|name| !name.trim().is_empty()) {
                let policy = provider.get_policy_async(name).await?.ok_or_else(|| {
                    Exception::invalid_operation(format!("The AuthorizationPolicy named: '{name}' was not found."))
                })?;
                builder = builder.combine(&policy);
                use_default = false;
            }
            if let Some(roles) = data.roles.as_deref().filter(|roles| !roles.is_empty()) {
                // Only commas: fails, rather than requiring nothing.
                builder = builder.require_role(split(roles));
                use_default = false;
            }
            if let Some(schemes) = &data.authentication_schemes {
                builder = builder.add_authentication_schemes(split(schemes));
            }
            if use_default {
                builder = builder.combine(&provider.get_default_policy_async().await?);
            }
        }
        policies.iter().fold(builder, AuthorizationPolicyBuilder::combine).build().map(Some)
    }
}

fn split(list: &str) -> impl Iterator<Item = &str> + '_ {
    list.split(',').map(str::trim).filter(|item| !item.is_empty())
}

/// `AuthorizationPolicyBuilder`: puts a policy together. Everything that is
/// added must be met.
///
/// ```
/// use rustnet_aspnetcore_authorization::AuthorizationPolicyBuilder;
///
/// let policy = AuthorizationPolicyBuilder::new()
///     .require_authenticated_user()
///     .require_role(["clerk", "admin"]) // one of them
///     .require_claim_values("country", ["NP", "IN"]) // one of them
///     .require_assertion(|context| context.user().claims().count() < 100)
///     .build()?;
/// assert_eq!(policy.requirements().len(), 4);
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
#[derive(Debug, Default)]
pub struct AuthorizationPolicyBuilder {
    requirements: Vec<AuthorizationRequirement>,
    authentication_schemes: Vec<String>,
    error: Option<Exception>,
}

fn strings<S: Into<String>>(values: impl IntoIterator<Item = S>) -> Vec<String> {
    values.into_iter().map(Into::into).collect()
}

impl AuthorizationPolicyBuilder {
    /// `new AuthorizationPolicyBuilder()`
    pub fn new() -> Self {
        Self::default()
    }

    /// `AddAuthenticationSchemes(schemes)`: finds out who the user is with
    /// these schemes instead of the default one.
    pub fn add_authentication_schemes<S: Into<String>>(mut self, schemes: impl IntoIterator<Item = S>) -> Self {
        for scheme in strings(schemes) {
            if !self.authentication_schemes.contains(&scheme) {
                self.authentication_schemes.push(scheme);
            }
        }
        self
    }

    /// `AddRequirements(requirement)`
    pub fn add_requirement<R: IAuthorizationRequirement>(mut self, requirement: R) -> Self {
        self.requirements.push(AuthorizationRequirement::new(requirement));
        self
    }

    /// `RequireAuthenticatedUser()`: the user must have signed in.
    pub fn require_authenticated_user(self) -> Self {
        self.add_requirement(DenyAnonymousAuthorizationRequirement)
    }

    /// `RequireRole(roles)`: the user must have one of `roles`. Call it twice
    /// to require two. Case matters.
    pub fn require_role<S: Into<String>>(mut self, roles: impl IntoIterator<Item = S>) -> Self {
        let allowed_roles = strings(roles);
        if allowed_roles.is_empty() {
            self.error.get_or_insert_with(|| Exception::argument("roles", "At least one role must be specified."));
        }
        self.add_requirement(RolesAuthorizationRequirement { allowed_roles })
    }

    /// `RequireClaim(claimType)`: the user must have such a claim, with any
    /// value.
    pub fn require_claim(self, claim_type: impl Into<String>) -> Self {
        self.add_requirement(ClaimsAuthorizationRequirement {
            claim_type: claim_type.into(),
            allowed_values: Vec::new(),
        })
    }

    /// `RequireClaim(claimType, allowedValues)`: with one of these values.
    /// Case matters.
    pub fn require_claim_values<S: Into<String>>(
        mut self,
        claim_type: impl Into<String>,
        allowed_values: impl IntoIterator<Item = S>,
    ) -> Self {
        let allowed_values = strings(allowed_values);
        if allowed_values.is_empty() {
            // Would otherwise allow every value.
            self.error.get_or_insert_with(|| {
                Exception::argument("allowedValues", "At least one value must be specified; or use require_claim.")
            });
        }
        self.add_requirement(ClaimsAuthorizationRequirement { claim_type: claim_type.into(), allowed_values })
    }

    /// `RequireUserName(userName)`
    pub fn require_user_name(self, user_name: impl Into<String>) -> Self {
        self.add_requirement(NameAuthorizationRequirement { required_name: user_name.into() })
    }

    /// `RequireAssertion(handler)`: `handler` must return true. It also runs
    /// for anonymous users, unless something else refuses them.
    pub fn require_assertion(
        self,
        handler: impl Fn(&AuthorizationHandlerContext) -> bool + Send + Sync + 'static,
    ) -> Self {
        self.add_requirement(AssertionRequirement::new(handler))
    }

    /// `Combine(policy)`: also requires everything `policy` does.
    pub fn combine(mut self, policy: &AuthorizationPolicy) -> Self {
        self.requirements.extend(policy.requirements().iter().cloned());
        self.add_authentication_schemes(policy.authentication_schemes())
    }

    /// `Build()`: fails without requirements, since such a policy would
    /// refuse nobody.
    pub fn build(self) -> Result<AuthorizationPolicy> {
        // Endpoints with the result as metadata, unwrapped or not, never run
        // without authorization.
        add_authorization_policy_type::<AuthorizationPolicy>();
        add_authorization_policy_type::<Arc<AuthorizationPolicy>>();
        add_authorization_policy_type::<Result<AuthorizationPolicy>>();
        if let Some(error) = self.error {
            return Err(error);
        }
        let Self { requirements, authentication_schemes, .. } = self;
        if requirements.is_empty() {
            return Err(Exception::invalid_operation(
                "At least one requirement must be specified for authorization policies. Use \
                 require_authenticated_user() to require authentication.",
            ));
        }
        Ok(AuthorizationPolicy { inner: Arc::new(Inner { requirements, authentication_schemes }) })
    }
}
