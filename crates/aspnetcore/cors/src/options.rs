//! `CorsOptions` and `ICorsPolicyProvider`

use crate::{CorsPolicy, CorsPolicyBuilder};
use rustnet_aspnetcore_http::HttpContext;
use rustnet_extensions_options::IOptions;
use rustnet_system::Result;
use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

/// `CorsOptions`: the application's CORS policies.
#[derive(Debug, Clone)]
pub struct CorsOptions {
    /// `DefaultPolicyName`: the policy that applies where none is named.
    pub default_policy_name: String,
    policies: HashMap<String, Result<Arc<CorsPolicy>>>,
}

impl Default for CorsOptions {
    fn default() -> Self {
        Self { default_policy_name: "__DefaultCorsPolicy".into(), policies: HashMap::new() }
    }
}

impl CorsOptions {
    /// `AddDefaultPolicy(policy => ...)`: the policy that applies where none
    /// is named.
    pub fn add_default_policy(&mut self, configure: impl FnOnce(CorsPolicyBuilder) -> CorsPolicyBuilder) -> &mut Self {
        self.add_policy(self.default_policy_name.clone(), configure)
    }

    /// `AddPolicy(name, policy => ...)`: replaces a policy of the same name.
    /// Case matters. For a policy you already have, use
    /// `|_| CorsPolicyBuilder::from_policy(&policy)`.
    pub fn add_policy(
        &mut self,
        name: impl Into<String>,
        configure: impl FnOnce(CorsPolicyBuilder) -> CorsPolicyBuilder,
    ) -> &mut Self {
        self.policies.insert(name.into(), configure(CorsPolicyBuilder::new()).build().map(Arc::new));
        self
    }

    /// `GetPolicy(name)`. Fails if there was a mistake in the policy.
    pub fn get_policy(&self, name: &str) -> Result<Option<Arc<CorsPolicy>>> {
        self.policies.get(name).cloned().transpose()
    }

    /// The first mistake in a policy.
    pub(crate) fn check(&self) -> Result<()> {
        self.policies.values().try_for_each(|policy| policy.as_ref().map(drop).map_err(Clone::clone))
    }
}

/// The `Task` an [`ICorsPolicyProvider`] returns.
pub type CorsPolicyFuture<'a> = Pin<Box<dyn Future<Output = Result<Option<Arc<CorsPolicy>>>> + Send + 'a>>;

/// `ICorsPolicyProvider`: finds the policy for a request. Register your own,
/// which may be scoped, to read policies from a database, for example.
pub trait ICorsPolicyProvider: Send + Sync {
    /// `GetPolicyAsync(context, policyName)`: the default policy if there is
    /// no name. Without a policy, other origins are refused.
    fn get_policy_async<'a>(&'a self, context: &'a HttpContext, policy_name: Option<&'a str>) -> CorsPolicyFuture<'a>;

    /// Whether the policies depend on nothing but their name. Then this also
    /// provides the policies for requests without an `Origin`, whose
    /// responses must tell caches that they depend on it.
    fn allows_caching_policies(&self) -> bool {
        false
    }
}

/// `DefaultCorsPolicyProvider`: the policies in [`CorsOptions`].
pub struct DefaultCorsPolicyProvider {
    options: Arc<dyn IOptions<CorsOptions>>,
}

impl DefaultCorsPolicyProvider {
    /// `new DefaultCorsPolicyProvider(options)`
    pub fn new(options: Arc<dyn IOptions<CorsOptions>>) -> Self {
        Self { options }
    }
}

impl ICorsPolicyProvider for DefaultCorsPolicyProvider {
    fn get_policy_async<'a>(&'a self, _: &'a HttpContext, policy_name: Option<&'a str>) -> CorsPolicyFuture<'a> {
        let policy = self
            .options
            .value()
            .and_then(|options| options.get_policy(policy_name.unwrap_or(&options.default_policy_name)));
        Box::pin(std::future::ready(policy))
    }

    fn allows_caching_policies(&self) -> bool {
        true
    }
}

impl fmt::Debug for DefaultCorsPolicyProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DefaultCorsPolicyProvider")
    }
}
