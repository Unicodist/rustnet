//! `AuthorizationService`

use crate::{
    AuthorizationHandlerContext, AuthorizationOptions, AuthorizationPolicy, AuthorizationRequirement,
    IAuthorizationHandler, IAuthorizationPolicyProvider,
};
use rustnet_extensions_dependency_injection_abstractions::{IServiceProvider, ServiceProviderExt};
use rustnet_extensions_logging_abstractions::{ILogger, ILoggerFactory, NullLogger, log_debug, log_information};
use rustnet_extensions_options::IOptions;
use rustnet_security_claims::ClaimsPrincipal;
use rustnet_system::{Exception, Result};
use std::any::Any;
use std::fmt;
use std::sync::Arc;

/// `AuthorizationResult`: whether the user may.
#[derive(Debug, Clone)]
#[must_use = "a refusal must not be ignored"]
pub struct AuthorizationResult {
    failure: Option<AuthorizationFailure>,
}

impl AuthorizationResult {
    /// `Succeeded`
    pub fn succeeded(&self) -> bool {
        self.failure.is_none()
    }

    /// `Failure`: why not.
    pub fn failure(&self) -> Option<&AuthorizationFailure> {
        self.failure.as_ref()
    }
}

/// `AuthorizationFailure`: why a user may not.
#[derive(Debug, Clone)]
pub struct AuthorizationFailure {
    /// `FailCalled`: a handler refused.
    pub fail_called: bool,
    /// `FailedRequirements`: those that weren't met.
    pub failed_requirements: Vec<AuthorizationRequirement>,
    /// `FailureReasons`: what handlers passed to `fail_with_reason`.
    pub failure_reasons: Vec<String>,
}

impl fmt::Display for AuthorizationFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.fail_called {
            write!(f, "Fail() was explicitly called. {}", self.failure_reasons.join(" "))
        } else {
            f.write_str("These requirements were not met:")?;
            self.failed_requirements.iter().try_for_each(|requirement| write!(f, "\n{requirement:?}"))
        }
    }
}

/// `IAuthorizationService`: checks what a user may do from code, when that
/// depends on more than the endpoint. Inject it as `Arc<AuthorizationService>`.
///
/// ```
/// use rustnet_aspnetcore_authorization::AuthorizationService;
/// use rustnet_aspnetcore_authentication::AuthenticationResultsExtensions;
/// use rustnet_aspnetcore_http::{ClaimsPrincipal, HttpResult, Results};
/// use std::sync::Arc;
///
/// struct Document { author: String }
///
/// async fn edit(user: ClaimsPrincipal, authorization: Arc<AuthorizationService>) -> rustnet_system::Result<HttpResult> {
///     let document = Arc::new(Document { author: "Ada".into() });
///     // A handler for the policy's requirement finds it with `context.resource::<Document>()`.
///     if !authorization.authorize_resource_async(&user, document, "EditDocument").await?.succeeded() {
///         return Ok(Results::forbid());
///     }
///     Ok(Results::no_content())
/// }
/// ```
pub struct AuthorizationService {
    options: Arc<AuthorizationOptions>,
    policies: Arc<dyn IAuthorizationPolicyProvider>,
    handlers: Vec<Arc<dyn IAuthorizationHandler>>,
    logger: Arc<dyn ILogger>,
}

impl AuthorizationService {
    pub(crate) fn from_services(services: &dyn IServiceProvider) -> Result<Self> {
        Ok(Self {
            options: services.get_required_service::<dyn IOptions<AuthorizationOptions>>()?.value()?,
            policies: services.get_required_service()?,
            handlers: services.get_services()?,
            logger: match services.get_service::<dyn ILoggerFactory>()? {
                Some(loggers) => {
                    loggers.create_logger("Microsoft.AspNetCore.Authorization.DefaultAuthorizationService")
                }
                None => NullLogger::instance(),
            },
        })
    }

    /// `AuthorizeAsync(user, policyName)`
    pub async fn authorize_async(&self, user: &ClaimsPrincipal, policy_name: &str) -> Result<AuthorizationResult> {
        self.authorize_named(user, None, policy_name).await
    }

    /// `AuthorizeAsync(user, resource, policyName)`: `resource` is what the
    /// user wants to use.
    pub async fn authorize_resource_async<T: Send + Sync + 'static>(
        &self,
        user: &ClaimsPrincipal,
        resource: Arc<T>,
        policy_name: &str,
    ) -> Result<AuthorizationResult> {
        self.authorize_named(user, Some(resource), policy_name).await
    }

    async fn authorize_named(
        &self,
        user: &ClaimsPrincipal,
        resource: Option<Arc<dyn Any + Send + Sync>>,
        policy_name: &str,
    ) -> Result<AuthorizationResult> {
        let policy = self
            .policies
            .get_policy_async(policy_name)
            .await?
            .ok_or_else(|| Exception::invalid_operation(format!("No policy found: {policy_name}.")))?;
        self.authorize_policy_async(user, resource, &policy).await
    }

    /// `AuthorizeAsync(user, resource, policy)`
    pub async fn authorize_policy_async(
        &self,
        user: &ClaimsPrincipal,
        resource: Option<Arc<dyn Any + Send + Sync>>,
        policy: &AuthorizationPolicy,
    ) -> Result<AuthorizationResult> {
        self.authorize_requirements_async(user, resource, policy.requirements().to_vec()).await
    }

    /// `AuthorizeAsync(user, resource, requirements)`: refuses when there are
    /// no requirements.
    pub async fn authorize_requirements_async(
        &self,
        user: &ClaimsPrincipal,
        resource: Option<Arc<dyn Any + Send + Sync>>,
        requirements: Vec<AuthorizationRequirement>,
    ) -> Result<AuthorizationResult> {
        let context = AuthorizationHandlerContext::new(requirements, user.clone(), resource);
        self.run_handlers(&context).await?;
        if context.has_succeeded() {
            log_debug!(self.logger, event_id = 1, "Authorization was successful.");
            return Ok(AuthorizationResult { failure: None });
        }
        let failure = AuthorizationFailure {
            fail_called: context.has_failed(),
            failed_requirements: context.pending_requirements(),
            failure_reasons: context.take_reasons(),
        };
        log_information!(self.logger, event_id = 2, "Authorization failed. {Reason}", failure.to_string());
        Ok(AuthorizationResult { failure: Some(failure) })
    }

    async fn run_handlers(&self, context: &AuthorizationHandlerContext) -> Result<()> {
        let stop = || !self.options.invoke_handlers_after_failure && context.has_failed();
        for (index, requirement) in context.requirements().iter().enumerate() {
            if requirement.as_requirement().check_async(context).await? {
                context.succeed_at(index);
            }
            if stop() {
                return Ok(());
            }
        }
        for handler in &self.handlers {
            handler.handle_async(context).await?;
            if stop() {
                return Ok(());
            }
        }
        Ok(())
    }
}

impl fmt::Debug for AuthorizationService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AuthorizationService").field("handlers", &self.handlers.len()).finish_non_exhaustive()
    }
}
