//! `AuthorizationMiddleware` and `PolicyEvaluator`

use crate::{
    AllowAnonymousAttribute, AuthorizationOptions, AuthorizationPolicy, AuthorizationService, AuthorizeAttribute,
    IAuthorizationPolicyProvider,
};
use rustnet_aspnetcore_authentication::{AuthenticationHttpContextExtensions, AuthenticationProperties};
use rustnet_aspnetcore_http::{AuthorizationInvoked, Endpoint, HttpContext, RequestDelegate};
use rustnet_extensions_dependency_injection_abstractions::{IServiceProvider, ServiceProviderExt};
use rustnet_extensions_options::IOptions;
use rustnet_security_claims::{ClaimsIdentity, ClaimsPrincipal};
use rustnet_system::{Exception, Result};
use std::sync::Arc;

pub(crate) struct AuthorizationMiddleware {
    next: RequestDelegate,
    policies: Arc<dyn IAuthorizationPolicyProvider>,
}

/// What [`Endpoint::authorization_cache`] holds. The provider says whose
/// answer it is, in case applications share an endpoint.
struct CachedPolicy {
    provider: Arc<dyn IAuthorizationPolicyProvider>,
    policy: Option<AuthorizationPolicy>,
}

impl AuthorizationMiddleware {
    pub fn new(next: RequestDelegate, services: &dyn IServiceProvider) -> Result<Self> {
        let policies = services.get_service::<dyn IAuthorizationPolicyProvider>()?.ok_or_else(|| {
            Exception::invalid_operation(
                "Unable to find the required services. Please add all the required services by calling \
                 'services.add_authorization()'.",
            )
        })?;
        // Reports mistakes when the application starts.
        services.get_required_service::<dyn IOptions<AuthorizationOptions>>()?.value()?.check()?;
        Ok(Self { next, policies })
    }

    pub async fn invoke(self: Arc<Self>, context: HttpContext) -> Result<()> {
        let endpoint = context.get_endpoint();
        if let Some(endpoint) = &endpoint {
            context.features().set(AuthorizationInvoked(endpoint.clone()));
        }
        let policy = match &endpoint {
            Some(endpoint) => self.endpoint_policy(endpoint).await?,
            None => self.policies.get_fallback_policy_async().await?,
        };
        let Some(policy) = policy else { return self.next.invoke(context).await };

        let authenticated = authenticate(&context, &policy).await?;
        // The user is known even where everyone may enter.
        if endpoint.is_some_and(|endpoint| endpoint.metadata().get_metadata::<AllowAnonymousAttribute>().is_some()) {
            return self.next.invoke(context).await;
        }

        let service = context.request_services().get_required_service::<AuthorizationService>()?;
        let resource = Arc::new(context.clone());
        if service.authorize_policy_async(&context.user(), Some(resource), &policy).await?.succeeded() {
            return self.next.invoke(context).await;
        }
        refuse(&context, &policy, authenticated).await
    }

    async fn endpoint_policy(&self, endpoint: &Arc<Endpoint>) -> Result<Option<AuthorizationPolicy>> {
        let cache = endpoint.authorization_cache();
        let cached = cache.get().and_then(|cached| cached.downcast_ref::<CachedPolicy>());
        if let Some(cached) = cached.filter(|cached| Arc::ptr_eq(&cached.provider, &self.policies)) {
            return Ok(cached.policy.clone());
        }
        let metadata = endpoint.metadata();
        let data: Vec<AuthorizeAttribute> = metadata.get_ordered_metadata().cloned().collect();
        // The types `AuthorizationPolicyBuilder::build` announces.
        let mut policies: Vec<AuthorizationPolicy> = metadata.get_ordered_metadata().cloned().collect();
        policies.extend(metadata.get_ordered_metadata::<Arc<AuthorizationPolicy>>().map(|policy| (**policy).clone()));
        for policy in metadata.get_ordered_metadata::<Result<AuthorizationPolicy>>() {
            // One with a mistake: the endpoint must not run.
            policies.push(policy.clone()?);
        }
        let policy = AuthorizationPolicy::combine_async(&*self.policies, &data, &policies).await?;
        if self.policies.allows_caching_policies() {
            let _ = cache.set(Arc::new(CachedPolicy { provider: self.policies.clone(), policy: policy.clone() }));
        }
        Ok(policy)
    }
}

/// `PolicyEvaluator.AuthenticateAsync`: with the policy's own schemes, the
/// user is who those say, and nobody if none does. Whether the user has
/// signed in.
async fn authenticate(context: &HttpContext, policy: &AuthorizationPolicy) -> Result<bool> {
    if policy.authentication_schemes().is_empty() {
        return Ok(context.user().is_authenticated());
    }
    let mut user: Option<ClaimsPrincipal> = None;
    for scheme in policy.authentication_schemes() {
        let result = context.authenticate_async_with_scheme(scheme).await?;
        let Some(principal) = result.principal() else { continue };
        user = Some(match user {
            None => principal.clone(),
            Some(earlier) => merge(principal, &earlier),
        });
    }
    let authenticated = user.is_some();
    context.set_user(user.unwrap_or_else(|| ClaimsPrincipal::new(ClaimsIdentity::default())));
    Ok(authenticated)
}

/// `SecurityHelper.MergeUserPrincipal`: the latest identities first.
fn merge(latest: &ClaimsPrincipal, earlier: &ClaimsPrincipal) -> ClaimsPrincipal {
    let mut merged = latest.clone();
    let worth_keeping = |identity: &&ClaimsIdentity| identity.is_authenticated() || identity.claims().next().is_some();
    merged.add_identities(earlier.identities().iter().filter(worth_keeping).cloned());
    merged
}

/// `AuthorizationMiddlewareResultHandler`: 403 for a known user, 401 for an
/// anonymous one, as the authentication schemes see fit.
async fn refuse(context: &HttpContext, policy: &AuthorizationPolicy, authenticated: bool) -> Result<()> {
    let properties = AuthenticationProperties::new();
    let schemes = policy.authentication_schemes();
    let default = [None];
    let schemes: Vec<Option<&str>> = if schemes.is_empty() {
        default.to_vec()
    } else {
        schemes.iter().map(|scheme| Some(scheme.as_str())).collect()
    };
    for scheme in schemes {
        if authenticated {
            context.forbid_async_with(scheme, &properties).await?;
        } else {
            context.challenge_async_with(scheme, &properties).await?;
        }
    }
    Ok(())
}
