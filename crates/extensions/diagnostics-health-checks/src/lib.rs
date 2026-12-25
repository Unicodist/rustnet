//! # rustnet-extensions-diagnostics-health-checks
//!
//! `Microsoft.Extensions.Diagnostics.HealthChecks` for Rust: checks that say
//! whether an application and what it depends on work. Web applications
//! expose them with `app.map_health_checks("/healthz")`; any host can push
//! them to a monitoring system with an [`IHealthCheckPublisher`].
//!
//! ```
//! use rustnet_extensions_dependency_injection::*;
//! use rustnet_extensions_diagnostics_health_checks::*;
//! use rustnet_threading::CancellationToken;
//! use std::sync::Arc;
//! use std::time::Duration;
//!
//! #[derive(Injectable)]
//! struct DiskSpace {}
//!
//! impl IHealthCheck for DiskSpace {
//!     async fn check_health_async(
//!         self: Arc<Self>,
//!         _context: HealthCheckContext,
//!         _cancellation_token: CancellationToken,
//!     ) -> rustnet_system::Result<HealthCheckResult> {
//!         Ok(HealthCheckResult::degraded().with_description("Low").with_data("free_mb", 512))
//!     }
//! }
//!
//! # tokio::runtime::Builder::new_multi_thread().build().unwrap().block_on(async {
//! let mut services = ServiceCollection::new();
//! services
//!     .add_health_checks()
//!     .add_check("self", HealthCheckResult::healthy)
//!     .add(
//!         HealthCheckRegistration::new::<DiskSpace>("disk")
//!             .with_tags(["ready"])
//!             .with_timeout(Duration::from_secs(5)),
//!     );
//!
//! let provider = services.build_service_provider()?;
//! let report = provider.get_required_service::<dyn HealthCheckService>()?.check_health_async().await?;
//! assert_eq!(report.status(), HealthStatus::Degraded); // the worst of all
//! assert_eq!(report.get("disk").unwrap().data["free_mb"], 512);
//! # Ok::<(), rustnet_system::Exception>(()) }).unwrap();
//! ```
//!
//! | .NET | rustnet |
//! |---|---|
//! | `services.AddHealthChecks()`, `IHealthChecksBuilder` | [`HealthCheckServiceCollectionExtensions`], [`HealthChecksBuilder`] |
//! | `IHealthCheck`, `HealthCheckContext`, `HealthCheckResult`, `HealthStatus` | [`IHealthCheck`], [`HealthCheckContext`], [`HealthCheckResult`], [`HealthStatus`] |
//! | `HealthCheckRegistration` | [`HealthCheckRegistration`] |
//! | `HealthCheckService`, `HealthReport`, `HealthReportEntry` | [`HealthCheckService`], [`HealthReport`], [`HealthReportEntry`] |
//! | `IHealthCheckPublisher`, `HealthCheckPublisherOptions` | [`IHealthCheckPublisher`], [`HealthCheckPublisherOptions`] |
//!
//! ## Differences from .NET
//!
//! - A check that doesn't finish within its timeout is stopped, even if it
//!   ignores its cancellation token.
//! - A publisher's next run waits for the previous one to end.
//! - A [`HealthReport`] serializes to JSON without the exceptions, which may
//!   hold details that are nobody's business. A failed check's description is
//!   its exception's message, though, as in .NET.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod builder;
mod check;
mod publisher;
mod registration;
mod report;
mod service;

pub use builder::{HealthCheckServiceCollectionExtensions, HealthChecksBuilder};
pub use check::{HealthCheckContext, HealthCheckResult, HealthStatus, IHealthCheck};
pub use publisher::{HealthCheckPublisherOptions, IHealthCheckPublisher};
pub use registration::HealthCheckRegistration;
pub use report::{HealthReport, HealthReportEntry};
/// A value of a check's [`data`](HealthCheckResult::data).
pub use serde_json::Value;
pub use service::{HealthCheckPredicate, HealthCheckService, HealthCheckServiceOptions, HealthReportFuture};
