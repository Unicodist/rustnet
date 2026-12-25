//! `HealthCheckService` and `DefaultHealthCheckService`.

use crate::registration::HealthCheckRegistration;
use crate::{HealthCheckContext, HealthCheckResult, HealthReport, HealthReportEntry, HealthStatus};
use rustnet_extensions_dependency_injection_abstractions::{
    IServiceProvider, IServiceScopeFactory, ServiceProviderExt,
};
use rustnet_extensions_logging_abstractions::{
    ILogger, ILoggerFactory, LogLevel, NullLogger, log_debug, log_error, log_warning,
};
use rustnet_extensions_options::IOptions;
use rustnet_system::{Exception, ExceptionKind, Result};
use rustnet_threading::{CancellationToken, CancellationTokenSource, Task};
use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Instant;

/// `Func<HealthCheckRegistration, bool>`: chooses the checks to run.
pub type HealthCheckPredicate = Arc<dyn Fn(&HealthCheckRegistration) -> bool + Send + Sync>;

/// The `Task<HealthReport>` of a [`HealthCheckService`].
pub type HealthReportFuture = Pin<Box<dyn Future<Output = Result<HealthReport>> + Send>>;

/// `HealthCheckService`: runs the registered checks. Inject it as
/// `Arc<dyn HealthCheckService>`.
pub trait HealthCheckService: Send + Sync {
    /// `CheckHealthAsync(predicate, cancellationToken)`: runs the checks
    /// that satisfy `predicate`, or all of them, at the same time. A check
    /// that fails is part of the report; this only fails when it is canceled.
    fn check_health_async_with(
        &self,
        predicate: Option<&HealthCheckPredicate>,
        cancellation_token: CancellationToken,
    ) -> HealthReportFuture;

    /// `CheckHealthAsync()`: runs every check.
    fn check_health_async(&self) -> HealthReportFuture {
        self.check_health_async_with(None, CancellationToken::none())
    }
}

/// `HealthCheckServiceOptions`
#[derive(Debug, Clone, Default)]
pub struct HealthCheckServiceOptions {
    /// `Registrations`: the checks, in the order they were added.
    pub registrations: Vec<Arc<HealthCheckRegistration>>,
}

/// Names of checks ignore case.
pub(crate) fn fold(name: &str) -> String {
    name.to_uppercase()
}

pub(crate) struct DefaultHealthCheckService {
    scopes: Arc<dyn IServiceScopeFactory>,
    options: Arc<HealthCheckServiceOptions>,
    logger: Arc<dyn ILogger>,
}

impl DefaultHealthCheckService {
    pub fn from_services(services: &dyn IServiceProvider) -> Result<Self> {
        let options = services.get_required_service::<dyn IOptions<HealthCheckServiceOptions>>()?.value()?;
        validate(&options.registrations)?;
        let logger = match services.get_service::<dyn ILoggerFactory>()? {
            Some(loggers) => {
                loggers.create_logger("Microsoft.Extensions.Diagnostics.HealthChecks.DefaultHealthCheckService")
            }
            None => NullLogger::instance(),
        };
        Ok(Self { scopes: services.get_required_service()?, options, logger })
    }
}

/// `ValidateRegistrations`
fn validate(registrations: &[Arc<HealthCheckRegistration>]) -> Result<()> {
    let mut names = BTreeMap::<String, (&str, usize)>::new();
    for registration in registrations {
        registration.validate()?;
        names.entry(fold(registration.name())).or_insert((registration.name(), 0)).1 += 1;
    }
    let duplicates: Vec<&str> = names.values().filter(|(_, count)| *count > 1).map(|(name, _)| *name).collect();
    if duplicates.is_empty() {
        return Ok(());
    }
    Err(Exception::argument(
        "registrations",
        format!("Duplicate health checks were registered with the name(s): {}", duplicates.join(", ")),
    ))
}

impl HealthCheckService for DefaultHealthCheckService {
    fn check_health_async_with(
        &self,
        predicate: Option<&HealthCheckPredicate>,
        cancellation_token: CancellationToken,
    ) -> HealthReportFuture {
        let chosen = self.options.registrations.iter().filter(|check| predicate.is_none_or(|p| p(check)));
        let runs: Vec<Run> = chosen
            .map(|registration| Run {
                registration: registration.clone(),
                scopes: self.scopes.clone(),
                logger: self.logger.clone(),
                cancellation_token: cancellation_token.clone(),
            })
            .collect();
        let logger = self.logger.clone();
        Box::pin(async move {
            log_debug!(logger, event_id = 100, "Running health checks");
            let started = Instant::now();
            // Each on a task of its own, so that one that blocks doesn't
            // hold up the others.
            let runs: Vec<_> = runs.into_iter().map(|run| (run.registration.clone(), Task::run(run.run()))).collect();
            let mut entries = Vec::with_capacity(runs.len());
            for (registration, run) in runs {
                entries.push((registration.name().to_owned(), run.await?));
            }
            let report = HealthReport::new(entries, started.elapsed().into());
            log_debug!(
                logger,
                event_id = 101,
                "Health check processing with combined status {HealthStatus} completed after {ElapsedMilliseconds}ms",
                report.status().to_string(),
                report.total_duration().total_milliseconds()
            );
            Ok(report)
        })
    }
}

/// One check that is about to run.
struct Run {
    registration: Arc<HealthCheckRegistration>,
    scopes: Arc<dyn IServiceScopeFactory>,
    logger: Arc<dyn ILogger>,
    cancellation_token: CancellationToken,
}

impl Run {
    /// `RunCheckAsync`. Fails only when the caller cancels.
    async fn run(self) -> Result<HealthReportEntry> {
        self.cancellation_token.throw_if_cancellation_requested()?;
        let name = self.registration.name();
        log_debug!(self.logger, event_id = 102, "Running health check {HealthCheckName}", name);
        let started = Instant::now();
        let check = Self::check(self.registration.clone(), self.scopes.clone(), self.cancellation_token.clone());
        // Another task, whose panic becomes an error here.
        let result = Task::run(check).await;
        let duration = started.elapsed().into();
        let result = match result {
            Ok(result) => {
                self.log_end(&result, started);
                result
            }
            Err(_) if self.cancellation_token.is_cancellation_requested() => {
                return Err(Exception::operation_canceled());
            }
            Err(exception) => {
                log_error!(
                    self.logger,
                    exception = &exception,
                    event_id = 104,
                    "Health check {HealthCheckName} threw an unhandled exception after {ElapsedMilliseconds}ms",
                    name,
                    started.elapsed().as_secs_f64() * 1000.0
                );
                let description = if exception.is(&ExceptionKind::OperationCanceledException) {
                    "A timeout occurred while running check.".to_owned()
                } else {
                    exception.message()
                };
                HealthCheckResult::new(self.registration.failure_status())
                    .with_description(description)
                    .with_exception(exception)
            }
        };
        let HealthCheckResult { status, description, exception, data } = result;
        let tags = self.registration.tags().to_vec();
        Ok(HealthReportEntry { status, description, duration, exception, data, tags })
    }

    async fn check(
        registration: Arc<HealthCheckRegistration>,
        scopes: Arc<dyn IServiceScopeFactory>,
        cancellation_token: CancellationToken,
    ) -> Result<HealthCheckResult> {
        let source = CancellationTokenSource::create_linked_token_source([&cancellation_token]);
        if let Some(timeout) = registration.timeout() {
            source.cancel_after(timeout)?;
        }
        let token = source.token();
        // Kept until the check is over, with the services it uses.
        let scope = scopes.create_scope()?;
        let context = HealthCheckContext { registration: registration.clone() };
        let check = registration.start(scope.service_provider(), context, token.clone())?;
        tokio::select! {
            biased; // a check that notices the timeout may still answer
            result = check => result,
            _ = token.when_canceled() => Err(Exception::operation_canceled()),
        }
    }

    fn log_end(&self, result: &HealthCheckResult, started: Instant) {
        let name = self.registration.name();
        let elapsed = started.elapsed().as_secs_f64() * 1000.0;
        let description = result.description.as_deref().unwrap_or_default();
        macro_rules! end {
            ($log:ident, $status:literal $(, $exception:expr)?) => {
                $log!(
                    self.logger,
                    $(exception = $exception,)?
                    event_id = 103,
                    "Health check {HealthCheckName} with status {HealthStatus} completed after {ElapsedMilliseconds}ms with message '{HealthCheckDescription}'",
                    name,
                    $status,
                    elapsed,
                    description
                )
            };
        }
        match (result.status, &result.exception) {
            (HealthStatus::Healthy, _) => end!(log_debug, "Healthy"),
            (HealthStatus::Degraded, Some(exception)) => end!(log_warning, "Degraded", exception),
            (HealthStatus::Degraded, None) => end!(log_warning, "Degraded"),
            (HealthStatus::Unhealthy, Some(exception)) => end!(log_error, "Unhealthy", exception),
            (HealthStatus::Unhealthy, None) => end!(log_error, "Unhealthy"),
        }
        if !result.data.is_empty() && self.logger.is_enabled(LogLevel::Debug) {
            let data = serde_json::to_string(&result.data).unwrap_or_default();
            log_debug!(self.logger, event_id = 105, "Health check data for {HealthCheckName}: {Data}", name, data);
        }
    }
}
