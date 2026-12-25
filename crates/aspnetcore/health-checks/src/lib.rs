//! # rustnet-aspnetcore-health-checks
//!
//! `Microsoft.AspNetCore.Diagnostics.HealthChecks` for Rust: shows the
//! results of the application's health checks to load balancers, container
//! orchestrators and people. `rustnet-aspnetcore` makes it available on
//! `WebApplication`.
//!
//! ```
//! use rustnet_aspnetcore_health_checks::*;
//! use rustnet_aspnetcore_routing::IEndpointRouteBuilder;
//! use rustnet_extensions_dependency_injection_abstractions::ServiceCollection;
//!
//! fn add_services(services: &mut ServiceCollection) {
//!     services.add_health_checks().add_check("self", HealthCheckResult::healthy);
//! }
//!
//! fn configure(app: &impl IEndpointRouteBuilder) {
//!     app.map_health_checks("/healthz");
//!     let ready = HealthCheckOptions::default().with_predicate(|check| check.has_tag("ready"));
//!     app.map_health_checks_with("/healthz/ready", ready);
//! }
//! ```
//!
//! | .NET | rustnet |
//! |---|---|
//! | `app.MapHealthChecks(pattern, options)` | [`HealthCheckEndpointRouteBuilderExtensions`] |
//! | `app.UseHealthChecks(path, options)` | [`HealthCheckApplicationBuilderExtensions`] |
//! | `HealthCheckOptions` | [`HealthCheckOptions`] |
//!
//! The response is the overall status as text, with status 200, or 503 when
//! it is `Unhealthy`, and headers that keep it from being cached.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub use rustnet_extensions_diagnostics_health_checks::*;

use rustnet_aspnetcore_http::{HttpContext, HttpTask, IApplicationBuilder, StatusCodes};
use rustnet_aspnetcore_routing::{EndpointConventionBuilderExtensions, IEndpointRouteBuilder, RouteHandlerBuilder};
use rustnet_extensions_dependency_injection_abstractions::ServiceProviderExt;
use rustnet_system::{Exception, Result};
use std::fmt;
use std::future::Future;
use std::sync::Arc;

/// `Func<HttpContext, HealthReport, Task>`
pub type HealthCheckResponseWriter = Arc<dyn Fn(HttpContext, HealthReport) -> HttpTask + Send + Sync>;

/// `HealthCheckOptions.ResultStatusCodes`: the status code for each status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResultStatusCodes {
    /// 200 by default.
    pub healthy: u16,
    /// 200 by default.
    pub degraded: u16,
    /// 503 by default.
    pub unhealthy: u16,
}

impl Default for ResultStatusCodes {
    fn default() -> Self {
        Self {
            healthy: StatusCodes::STATUS_200_OK,
            degraded: StatusCodes::STATUS_200_OK,
            unhealthy: StatusCodes::STATUS_503_SERVICE_UNAVAILABLE,
        }
    }
}

/// `HealthCheckOptions`: which checks an endpoint runs and how it answers.
///
/// ```
/// use rustnet_aspnetcore_health_checks::*;
///
/// // The whole report as JSON.
/// let details = HealthCheckOptions::default()
///     .with_response_writer(|context, report| async move { context.response().write_as_json_async(&report).await });
/// // Whether the process answers at all: no checks.
/// let live = HealthCheckOptions::default().with_predicate(|_| false);
/// ```
#[derive(Clone, Default)]
pub struct HealthCheckOptions {
    /// `Predicate`: chooses the checks to run. All of them by default.
    pub predicate: Option<HealthCheckPredicate>,
    /// `ResultStatusCodes`
    pub result_status_codes: ResultStatusCodes,
    /// `ResponseWriter`: writes the body. The status as text by default.
    pub response_writer: Option<HealthCheckResponseWriter>,
    /// `AllowCachingResponses`: don't send headers that prevent caching.
    pub allow_caching_responses: bool,
}

impl HealthCheckOptions {
    /// `Predicate = check => ...`
    pub fn with_predicate(
        mut self,
        predicate: impl Fn(&HealthCheckRegistration) -> bool + Send + Sync + 'static,
    ) -> Self {
        self.predicate = Some(Arc::new(predicate));
        self
    }

    /// `ResponseWriter = async (context, report) => ...`
    pub fn with_response_writer<F, Fut>(mut self, writer: F) -> Self
    where
        F: Fn(HttpContext, HealthReport) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        self.response_writer = Some(Arc::new(move |context, report| Box::pin(writer(context, report))));
        self
    }
}

impl fmt::Debug for HealthCheckOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HealthCheckOptions")
            .field("result_status_codes", &self.result_status_codes)
            .field("allow_caching_responses", &self.allow_caching_responses)
            .finish_non_exhaustive()
    }
}

/// `HealthCheckEndpointRouteBuilderExtensions`
pub trait HealthCheckEndpointRouteBuilderExtensions: IEndpointRouteBuilder {
    /// `MapHealthChecks(pattern)`: an endpoint that runs every check.
    fn map_health_checks(&self, pattern: &str) -> RouteHandlerBuilder {
        self.map_health_checks_with(pattern, HealthCheckOptions::default())
    }

    /// `MapHealthChecks(pattern, options)`
    fn map_health_checks_with(&self, pattern: &str, options: HealthCheckOptions) -> RouteHandlerBuilder {
        let options = Arc::new(options);
        let builder = self.map(pattern, move |context: HttpContext| respond(context, options.clone()));
        builder.with_display_name("Health checks");
        builder
    }
}

impl<T: IEndpointRouteBuilder + ?Sized> HealthCheckEndpointRouteBuilderExtensions for T {}

/// `HealthCheckApplicationBuilderExtensions`
pub trait HealthCheckApplicationBuilderExtensions: IApplicationBuilder {
    /// `UseHealthChecks(path)`: middleware that answers requests for exactly
    /// `path`. Prefer
    /// [`map_health_checks`](HealthCheckEndpointRouteBuilderExtensions::map_health_checks),
    /// which works with authorization and other endpoint metadata.
    fn use_health_checks(&self, path: &str) -> &Self {
        self.use_health_checks_with(path, HealthCheckOptions::default())
    }

    /// `UseHealthChecks(path, options)`
    fn use_health_checks_with(&self, path: &str, options: HealthCheckOptions) -> &Self {
        let options = Arc::new(options);
        let path = format!("/{}", path.trim_matches('/'));
        self.map_when(
            move |context| {
                let rest = context.request().path().starts_with_segments(path.trim_end_matches('/'));
                rest.is_some_and(|rest| matches!(rest.value(), "" | "/"))
            },
            |branch| {
                branch.run_terminal(move |context| respond(context, options.clone()));
            },
        )
    }
}

impl<T: IApplicationBuilder + ?Sized> HealthCheckApplicationBuilderExtensions for T {}

/// `HealthCheckMiddleware.InvokeAsync`
async fn respond(context: HttpContext, options: Arc<HealthCheckOptions>) -> Result<()> {
    let service = context.request_services().get_service::<dyn HealthCheckService>()?.ok_or_else(|| {
        Exception::invalid_operation(
            "Unable to find the required services. Please add all the required services by calling \
             'services.add_health_checks()' in the application startup code.",
        )
    })?;
    let report = service.check_health_async_with(options.predicate.as_ref(), context.request_aborted()).await?;
    let codes = &options.result_status_codes;
    let response = context.response();
    response.set_status_code(match report.status() {
        HealthStatus::Healthy => codes.healthy,
        HealthStatus::Degraded => codes.degraded,
        HealthStatus::Unhealthy => codes.unhealthy,
    })?;
    if !options.allow_caching_responses {
        let headers = response.headers();
        headers.set("Cache-Control", "no-store, no-cache")?;
        headers.set("Pragma", "no-cache")?;
        headers.set("Expires", "Thu, 01 Jan 1970 00:00:00 GMT")?;
    }
    match &options.response_writer {
        Some(writer) => writer(context, report).await,
        None => {
            response.set_content_type("text/plain")?;
            response.write_async(report.status().to_string()).await
        }
    }
}
