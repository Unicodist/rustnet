//! `CorsMiddleware`

use crate::service::is_preflight;
use crate::{CorsConstants, CorsOptions, CorsPolicy, ICorsPolicyProvider, ICorsService};
use rustnet_aspnetcore_http::{
    CorsInvoked, CorsMetadata, CorsPolicyMetadata, HttpContext, RequestDelegate, StatusCodes,
};
use rustnet_extensions_dependency_injection_abstractions::{IServiceProvider, ServiceProviderExt};
use rustnet_extensions_logging_abstractions::{ILogger, log_information, log_warning};
use rustnet_extensions_options::IOptions;
use rustnet_system::{Exception, Result};
use std::sync::Arc;

/// The policy `use_cors` was called with.
pub(crate) enum MiddlewarePolicy {
    Default,
    Named(String),
    InPlace(Arc<CorsPolicy>),
}

pub(crate) struct CorsMiddleware {
    next: RequestDelegate,
    policy: MiddlewarePolicy,
    service: Arc<dyn ICorsService>,
    logger: Arc<dyn ILogger>,
}

impl CorsMiddleware {
    pub fn new(next: RequestDelegate, policy: MiddlewarePolicy, services: &dyn IServiceProvider) -> Result<Self> {
        let service = services.get_service::<dyn ICorsService>()?.ok_or_else(|| {
            Exception::invalid_operation(
                "Unable to find the required services. Please add all the required services by calling \
                 'services.add_cors()'.",
            )
        })?;
        // Reports mistakes when the application starts.
        services.get_required_service::<dyn IOptions<CorsOptions>>()?.value()?.check()?;
        let logger = crate::extensions::logger(services, "Microsoft.AspNetCore.Cors.Infrastructure.CorsMiddleware")?;
        Ok(Self { next, policy, service, logger })
    }

    pub async fn invoke(self: Arc<Self>, context: HttpContext) -> Result<()> {
        let endpoint = context.get_endpoint();
        if endpoint.is_some() {
            context.features().set(CorsInvoked);
        }
        if !context.request().headers().contains_key(CorsConstants::ORIGIN) {
            return self.next.invoke(context).await;
        }

        let metadata = endpoint.as_ref().and_then(|endpoint| endpoint.metadata().cors());
        let policy = match metadata {
            Some(CorsMetadata::Disable) => None,
            Some(CorsMetadata::Policy(CorsPolicyMetadata(policy))) => policy.clone()?.downcast::<CorsPolicy>().ok(),
            Some(CorsMetadata::Enable(enable)) if enable.policy_name.is_some() => {
                self.find(&context, enable.policy_name.as_deref()).await?
            }
            Some(CorsMetadata::Enable(_)) | None => match &self.policy {
                MiddlewarePolicy::Default => self.find(&context, None).await?,
                MiddlewarePolicy::Named(name) => self.find(&context, Some(name)).await?,
                MiddlewarePolicy::InPlace(policy) => Some(policy.clone()),
            },
        };
        let Some(policy) = policy else {
            if metadata.is_some() && is_preflight(&context) {
                // Routing brought it to the endpoint for the method it asks
                // about, which must not run. No headers: refused.
                return context.response().set_status_code(StatusCodes::STATUS_204_NO_CONTENT);
            }
            return self.next.invoke(context).await;
        };

        let result = self.service.evaluate_policy(&context, &policy);
        let response = context.response();
        if result.is_preflight_request {
            self.service.apply_result(&result, &response)?;
            return response.set_status_code(StatusCodes::STATUS_204_NO_CONTENT);
        }
        // As late as possible, so that an error handler doesn't clear them.
        let (middleware, starting) = (self.clone(), response.clone());
        response.on_starting(move || async move {
            if let Err(error) = middleware.service.apply_result(&result, &starting) {
                log_warning!(
                    middleware.logger,
                    exception = &error,
                    event_id = 9,
                    "Failed to apply CORS Response headers."
                );
            }
            Ok(())
        })?;
        self.next.invoke(context).await
    }

    async fn find(&self, context: &HttpContext, name: Option<&str>) -> Result<Option<Arc<CorsPolicy>>> {
        let provider = context.request_services().get_required_service::<dyn ICorsPolicyProvider>()?;
        let policy = provider.get_policy_async(context, name).await?;
        if policy.is_none() {
            match name {
                Some(name) => log_information!(
                    self.logger,
                    event_id = 10,
                    "No CORS policy found for the specified request. The policy '{PolicyName}' does not exist.",
                    name
                ),
                None => {
                    log_information!(self.logger, event_id = 10, "No CORS policy found for the specified request.")
                }
            }
        }
        Ok(policy)
    }
}
