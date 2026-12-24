//! `AuthorizationOptions` and `IAuthorizationPolicyProvider`

use crate::{AuthorizationFuture, AuthorizationPolicy, AuthorizationPolicyBuilder};
use rustnet_extensions_options::IOptions;
use rustnet_system::Result;
use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

/// `AuthorizationOptions`: the application's policies.
#[derive(Debug)]
pub struct AuthorizationOptions {
    /// `InvokeHandlersAfterFailure`: whether handlers still run after one
    /// called `fail`. True by default.
    pub invoke_handlers_after_failure: bool,
    default_policy: Result<AuthorizationPolicy>,
    fallback_policy: Option<Result<AuthorizationPolicy>>,
    /// Names ignore case.
    policies: HashMap<String, Result<AuthorizationPolicy>>,
}

impl Default for AuthorizationOptions {
    fn default() -> Self {
        Self {
            invoke_handlers_after_failure: true,
            default_policy: AuthorizationPolicyBuilder::new().require_authenticated_user().build(),
            fallback_policy: None,
            policies: HashMap::new(),
        }
    }
}

impl AuthorizationOptions {
    /// `AddPolicy(name, policy => ...)`: replaces a policy of the same name.
    pub fn add_policy(
        &mut self,
        name: &str,
        configure: impl FnOnce(AuthorizationPolicyBuilder) -> AuthorizationPolicyBuilder,
    ) -> &mut Self {
        let policy = configure(AuthorizationPolicyBuilder::new()).build();
        self.policies.insert(name.to_lowercase(), policy);
        self
    }

    /// `GetPolicy(name)`. Fails if there was a mistake in the policy.
    pub fn get_policy(&self, name: &str) -> Result<Option<AuthorizationPolicy>> {
        self.policies.get(&name.to_lowercase()).cloned().transpose()
    }

    /// `DefaultPolicy`: what a plain `require_authorization()` requires. An
    /// authenticated user by default.
    pub fn default_policy(&self) -> Result<AuthorizationPolicy> {
        self.default_policy.clone()
    }

    /// `DefaultPolicy = policy`
    pub fn set_default_policy(
        &mut self,
        configure: impl FnOnce(AuthorizationPolicyBuilder) -> AuthorizationPolicyBuilder,
    ) -> &mut Self {
        self.default_policy = configure(AuthorizationPolicyBuilder::new()).build();
        self
    }

    /// `FallbackPolicy`: what requests must satisfy when their endpoint says
    /// nothing about authorization, or when there is no endpoint. None by
    /// default.
    pub fn fallback_policy(&self) -> Result<Option<AuthorizationPolicy>> {
        self.fallback_policy.clone().transpose()
    }

    /// `FallbackPolicy = policy`:
    /// `options.set_fallback_policy(|policy| policy.require_authenticated_user())`
    /// makes the whole application private, except for endpoints with
    /// `allow_anonymous`.
    pub fn set_fallback_policy(
        &mut self,
        configure: impl FnOnce(AuthorizationPolicyBuilder) -> AuthorizationPolicyBuilder,
    ) -> &mut Self {
        self.fallback_policy = Some(configure(AuthorizationPolicyBuilder::new()).build());
        self
    }

    /// The first mistake in a policy.
    pub(crate) fn check(&self) -> Result<()> {
        let policies = self.policies.values().chain([&self.default_policy]).chain(&self.fallback_policy);
        policies.into_iter().try_for_each(|policy| policy.as_ref().map(drop).map_err(Clone::clone))
    }
}

/// `IAuthorizationPolicyProvider`: finds policies by name. Register your own
/// to make them up as they are asked for, such as `MinimumAge21`.
pub trait IAuthorizationPolicyProvider: Send + Sync {
    /// `GetPolicyAsync(policyName)`
    fn get_policy_async<'a>(&'a self, name: &'a str) -> AuthorizationFuture<'a, Option<AuthorizationPolicy>>;

    /// `GetDefaultPolicyAsync()`
    fn get_default_policy_async(&self) -> AuthorizationFuture<'_, AuthorizationPolicy>;

    /// `GetFallbackPolicyAsync()`
    fn get_fallback_policy_async(&self) -> AuthorizationFuture<'_, Option<AuthorizationPolicy>>;

    /// `AllowsCachingPolicies`: whether an endpoint can keep its policy after
    /// its first request, because the answers never change.
    fn allows_caching_policies(&self) -> bool {
        false
    }
}

/// `DefaultAuthorizationPolicyProvider`: the policies in
/// [`AuthorizationOptions`].
pub struct DefaultAuthorizationPolicyProvider {
    options: Arc<dyn IOptions<AuthorizationOptions>>,
}

impl DefaultAuthorizationPolicyProvider {
    /// `new DefaultAuthorizationPolicyProvider(options)`
    pub fn new(options: Arc<dyn IOptions<AuthorizationOptions>>) -> Self {
        Self { options }
    }

    fn read<'a, T: Send + 'a>(
        &self,
        read: impl FnOnce(&AuthorizationOptions) -> Result<T>,
    ) -> AuthorizationFuture<'a, T> {
        Box::pin(std::future::ready(self.options.value().and_then(|options| read(&options))))
    }
}

impl IAuthorizationPolicyProvider for DefaultAuthorizationPolicyProvider {
    fn get_policy_async<'a>(&'a self, name: &'a str) -> AuthorizationFuture<'a, Option<AuthorizationPolicy>> {
        self.read(|options| options.get_policy(name))
    }

    fn get_default_policy_async(&self) -> AuthorizationFuture<'_, AuthorizationPolicy> {
        self.read(AuthorizationOptions::default_policy)
    }

    fn get_fallback_policy_async(&self) -> AuthorizationFuture<'_, Option<AuthorizationPolicy>> {
        self.read(AuthorizationOptions::fallback_policy)
    }

    fn allows_caching_policies(&self) -> bool {
        true
    }
}

impl fmt::Debug for DefaultAuthorizationPolicyProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DefaultAuthorizationPolicyProvider")
    }
}
