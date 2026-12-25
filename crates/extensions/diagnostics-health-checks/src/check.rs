//! `IHealthCheck` and what it returns.

use crate::HealthCheckRegistration;
use rustnet_system::{Exception, Result};
use rustnet_threading::CancellationToken;
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::fmt;
use std::future::Future;
use std::sync::Arc;

/// `HealthStatus`, from worst to best.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub enum HealthStatus {
    /// `Unhealthy`
    Unhealthy = 0,
    /// `Degraded`: it works, but not well.
    Degraded = 1,
    /// `Healthy`
    Healthy = 2,
}

impl fmt::Display for HealthStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(match self {
            Self::Unhealthy => "Unhealthy",
            Self::Degraded => "Degraded",
            Self::Healthy => "Healthy",
        })
    }
}

/// `HealthCheckResult`: what a check found out.
#[derive(Debug, Clone)]
pub struct HealthCheckResult {
    /// `Status`
    pub status: HealthStatus,
    /// `Description`
    pub description: Option<String>,
    /// `Exception`: what went wrong, if anything did.
    pub exception: Option<Exception>,
    /// `Data`: more about the state, for people and tools.
    pub data: BTreeMap<String, Value>,
}

impl HealthCheckResult {
    /// `new HealthCheckResult(status)`
    pub fn new(status: HealthStatus) -> Self {
        Self { status, description: None, exception: None, data: BTreeMap::new() }
    }

    /// `HealthCheckResult.Healthy()`
    pub fn healthy() -> Self {
        Self::new(HealthStatus::Healthy)
    }

    /// `HealthCheckResult.Degraded()`
    pub fn degraded() -> Self {
        Self::new(HealthStatus::Degraded)
    }

    /// `HealthCheckResult.Unhealthy()`. A check should prefer the status
    /// its registration asks for:
    /// `HealthCheckResult::new(context.registration.failure_status())`.
    pub fn unhealthy() -> Self {
        Self::new(HealthStatus::Unhealthy)
    }

    /// Sets the description.
    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }

    /// Sets the exception.
    pub fn with_exception(mut self, exception: Exception) -> Self {
        self.exception = Some(exception);
        self
    }

    /// Adds an entry to the data.
    pub fn with_data(mut self, key: impl Into<String>, value: impl Into<Value>) -> Self {
        self.data.insert(key.into(), value.into());
        self
    }
}

/// `HealthCheckContext`: says which registration a check runs for.
#[derive(Debug, Clone)]
pub struct HealthCheckContext {
    /// `Registration`
    pub registration: Arc<HealthCheckRegistration>,
}

/// `IHealthCheck`: a check with its dependencies injected. Register it with
/// [`HealthChecksBuilder::add_check_typed`](crate::HealthChecksBuilder::add_check_typed).
pub trait IHealthCheck: Send + Sync + 'static {
    /// `CheckHealthAsync(context, cancellationToken)`: runs the check. An
    /// error counts as the registration's failure status.
    fn check_health_async(
        self: Arc<Self>,
        context: HealthCheckContext,
        cancellation_token: CancellationToken,
    ) -> impl Future<Output = Result<HealthCheckResult>> + Send + 'static;
}
