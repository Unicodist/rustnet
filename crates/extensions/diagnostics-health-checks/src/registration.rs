//! `HealthCheckRegistration`.

use crate::publisher::MAX_TIME;
use crate::{HealthCheckContext, HealthCheckResult, HealthStatus, IHealthCheck};
use rustnet_extensions_dependency_injection_abstractions::{
    ActivatorUtilities, IServiceProvider, Injectable, ServiceProviderExt,
};
use rustnet_system::{Exception, Result, TimeSpan};
use rustnet_threading::CancellationToken;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

pub(crate) type CheckFuture = Pin<Box<dyn Future<Output = Result<HealthCheckResult>> + Send>>;
type Check = dyn Fn(&dyn IServiceProvider, HealthCheckContext, CancellationToken) -> Result<CheckFuture> + Send + Sync;

/// `HealthCheckRegistration`: a named check and how to run it. Add it with
/// [`HealthChecksBuilder::add`](crate::HealthChecksBuilder::add).
#[derive(Clone)]
pub struct HealthCheckRegistration {
    name: String,
    failure_status: HealthStatus,
    tags: Vec<String>,
    timeout: Option<TimeSpan>,
    delay: Option<TimeSpan>,
    period: Option<TimeSpan>,
    check: Arc<Check>,
}

impl HealthCheckRegistration {
    /// Runs a `T`: the registered service if there is one, else a new
    /// instance each time.
    pub fn new<T: IHealthCheck + Injectable>(name: impl Into<String>) -> Self {
        Self::with_factory(name, |services| match services.get_service::<T>()? {
            Some(check) => Ok(check),
            None => ActivatorUtilities::create_instance::<T>(services).map(Arc::new),
        })
    }

    /// `new HealthCheckRegistration(name, factory, ...)`: creates the check
    /// each time, from a service scope of its own.
    pub fn with_factory<T, F>(name: impl Into<String>, factory: F) -> Self
    where
        T: IHealthCheck,
        F: Fn(&dyn IServiceProvider) -> Result<Arc<T>> + Send + Sync + 'static,
    {
        Self::from_check(name, move |services, context, cancellation_token| {
            Ok(Box::pin(factory(services)?.check_health_async(context, cancellation_token)))
        })
    }

    /// `new HealthCheckRegistration(name, instance, ...)`
    pub fn with_instance<T: IHealthCheck>(name: impl Into<String>, instance: Arc<T>) -> Self {
        Self::with_factory(name, move |_| Ok(instance.clone()))
    }

    /// Runs a function that returns a result. It may block: it runs on a
    /// thread for that, which a check that times out leaves behind.
    pub fn with_function<F>(name: impl Into<String>, check: F) -> Self
    where
        F: Fn() -> HealthCheckResult + Send + Sync + 'static,
    {
        let check = Arc::new(check);
        Self::from_check(name, move |_, _, _| {
            let check = check.clone();
            Ok(Box::pin(async move {
                match tokio::task::spawn_blocking(move || check()).await {
                    Ok(result) => Ok(result),
                    Err(error) => match error.try_into_panic() {
                        Ok(panic) => std::panic::resume_unwind(panic),
                        Err(_) => Err(Exception::operation_canceled()),
                    },
                }
            }))
        })
    }

    /// Runs an `async` function.
    pub fn with_async_function<F, Fut>(name: impl Into<String>, check: F) -> Self
    where
        F: Fn(CancellationToken) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<HealthCheckResult>> + Send + 'static,
    {
        Self::from_check(name, move |_, _, cancellation_token| Ok(Box::pin(check(cancellation_token))))
    }

    fn from_check(
        name: impl Into<String>,
        check: impl Fn(&dyn IServiceProvider, HealthCheckContext, CancellationToken) -> Result<CheckFuture>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        Self {
            name: name.into(),
            failure_status: HealthStatus::Unhealthy,
            tags: Vec::new(),
            timeout: None,
            delay: None,
            period: None,
            check: Arc::new(check),
        }
    }

    /// `FailureStatus = status`: the status when the check fails with an
    /// error or times out. `Unhealthy` by default.
    pub fn with_failure_status(mut self, status: HealthStatus) -> Self {
        self.failure_status = status;
        self
    }

    /// `Tags`: for choosing checks, such as `ready`.
    pub fn with_tags<S: Into<String>>(mut self, tags: impl IntoIterator<Item = S>) -> Self {
        for tag in tags.into_iter().map(Into::into) {
            if !self.tags.contains(&tag) {
                self.tags.push(tag);
            }
        }
        self
    }

    /// `Timeout = timeout`: how long the check may take. No limit by
    /// default.
    pub fn with_timeout(mut self, timeout: impl Into<TimeSpan>) -> Self {
        self.timeout = Some(timeout.into());
        self
    }

    /// `Delay = delay`: when publishers first get this check, instead of
    /// their options' delay.
    pub fn with_delay(mut self, delay: impl Into<TimeSpan>) -> Self {
        self.delay = Some(delay.into());
        self
    }

    /// `Period = period`: how often publishers get this check, instead of
    /// their options' period. At least one second.
    pub fn with_period(mut self, period: impl Into<TimeSpan>) -> Self {
        self.period = Some(period.into());
        self
    }

    /// `Name`
    pub fn name(&self) -> &str {
        &self.name
    }

    /// `FailureStatus`
    pub fn failure_status(&self) -> HealthStatus {
        self.failure_status
    }

    /// `Tags`
    pub fn tags(&self) -> &[String] {
        &self.tags
    }

    /// Whether the check has this tag.
    pub fn has_tag(&self, tag: &str) -> bool {
        self.tags.iter().any(|t| t == tag)
    }

    /// `Timeout`
    pub fn timeout(&self) -> Option<TimeSpan> {
        self.timeout
    }

    /// `Delay`
    pub fn delay(&self) -> Option<TimeSpan> {
        self.delay
    }

    /// `Period`
    pub fn period(&self) -> Option<TimeSpan> {
        self.period
    }

    pub(crate) fn start(
        &self,
        services: &dyn IServiceProvider,
        context: HealthCheckContext,
        cancellation_token: CancellationToken,
    ) -> Result<CheckFuture> {
        (self.check)(services, context, cancellation_token)
    }

    /// The checks .NET makes when the properties are set.
    pub(crate) fn validate(&self) -> Result<()> {
        let invalid = |what: &str, rule: &str| {
            Err(Exception::argument(what, format!("The {what} of the health check '{}' must {rule}.", self.name)))
        };
        if self.timeout.is_some_and(|timeout| timeout <= TimeSpan::ZERO) {
            return invalid("timeout", "be greater than zero");
        }
        if self.delay.is_some_and(|delay| delay < TimeSpan::ZERO) {
            return invalid("delay", "not be negative");
        }
        if self.period.is_some_and(|period| period < TimeSpan::from_hms(0, 0, 1)) {
            return invalid("period", "be at least one second");
        }
        if [self.timeout, self.delay, self.period].into_iter().flatten().any(|time| time > MAX_TIME) {
            return invalid("timing", "be at most 49 days");
        }
        Ok(())
    }
}

impl fmt::Debug for HealthCheckRegistration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HealthCheckRegistration")
            .field("name", &self.name)
            .field("failure_status", &self.failure_status)
            .field("tags", &self.tags)
            .field("timeout", &self.timeout)
            .finish_non_exhaustive()
    }
}
