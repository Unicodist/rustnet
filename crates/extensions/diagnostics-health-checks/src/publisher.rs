//! `IHealthCheckPublisher` and the hosted service that calls it.

use crate::{HealthCheckPredicate, HealthCheckService, HealthCheckServiceOptions, HealthReport};
use rustnet_extensions_dependency_injection_abstractions::Injectable;
use rustnet_extensions_hosting_abstractions::{BackgroundService, BackgroundServiceBase, HostingFuture};
use rustnet_extensions_logging_abstractions::{ILogger, ILoggerFactory, NullLogger, log_debug, log_error};
use rustnet_extensions_options::IOptions;
use rustnet_system::{Exception, ExceptionKind, Result, TimeSpan};
use rustnet_threading::{CancellationToken, CancellationTokenSource, PeriodicTimer, Task};
use std::fmt;
use std::sync::Arc;
use std::time::Instant;

/// `IHealthCheckPublisher`: receives a report of the checks at intervals,
/// to push it to a monitoring system. Register it as a service, and the host
/// calls it as [`HealthCheckPublisherOptions`] says:
///
/// ```
/// use rustnet_extensions_dependency_injection::*;
/// use rustnet_extensions_diagnostics_health_checks::*;
/// use rustnet_extensions_hosting_abstractions::HostingFuture;
/// use rustnet_threading::CancellationToken;
/// use std::sync::Arc;
///
/// #[derive(Injectable)]
/// struct ConsolePublisher {}
///
/// impl IHealthCheckPublisher for ConsolePublisher {
///     fn publish_async(self: Arc<Self>, report: Arc<HealthReport>, _: CancellationToken) -> HostingFuture<'static> {
///         Box::pin(async move {
///             println!("{}", report.status());
///             Ok(())
///         })
///     }
/// }
/// implements!(ConsolePublisher: dyn IHealthCheckPublisher);
///
/// let mut services = ServiceCollection::new();
/// services.add_health_checks();
/// services.add_singleton::<dyn IHealthCheckPublisher, ConsolePublisher>();
/// ```
pub trait IHealthCheckPublisher: Send + Sync + 'static {
    /// `PublishAsync(report, cancellationToken)`
    fn publish_async(
        self: Arc<Self>,
        report: Arc<HealthReport>,
        cancellation_token: CancellationToken,
    ) -> HostingFuture<'static>;

    /// The publisher's name in logs: its type.
    fn name(&self) -> &'static str {
        std::any::type_name::<Self>()
    }
}

/// The longest time that timers take: `uint.MaxValue - 1` milliseconds, which
/// is over 49 days.
pub(crate) const MAX_TIME: TimeSpan = TimeSpan::from_ticks((u32::MAX as i64 - 1) * TimeSpan::TICKS_PER_MILLISECOND);

/// `HealthCheckPublisherOptions`: when publishers get their reports.
#[derive(Clone)]
pub struct HealthCheckPublisherOptions {
    /// `Delay`: from the application's start to the first report; 5 seconds.
    pub delay: TimeSpan,
    /// `Period`: from one report to the next; 30 seconds, and at least one.
    pub period: TimeSpan,
    /// `Timeout`: how long the checks and publishers may take; 30 seconds.
    pub timeout: TimeSpan,
    /// `Predicate`: chooses the checks. All of them by default.
    pub predicate: Option<HealthCheckPredicate>,
}

impl HealthCheckPublisherOptions {
    pub(crate) fn is_valid(&self) -> bool {
        self.delay >= TimeSpan::ZERO
            && self.period >= TimeSpan::from_hms(0, 0, 1)
            && self.timeout > TimeSpan::ZERO
            && [self.delay, self.period, self.timeout].iter().all(|time| *time <= MAX_TIME)
    }
}

impl Default for HealthCheckPublisherOptions {
    fn default() -> Self {
        Self {
            delay: TimeSpan::from_hms(0, 0, 5),
            period: TimeSpan::from_hms(0, 0, 30),
            timeout: TimeSpan::from_hms(0, 0, 30),
            predicate: None,
        }
    }
}

impl fmt::Debug for HealthCheckPublisherOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HealthCheckPublisherOptions")
            .field("delay", &self.delay)
            .field("period", &self.period)
            .field("timeout", &self.timeout)
            .finish_non_exhaustive()
    }
}

/// `HealthCheckPublisherHostedService`
#[derive(Injectable)]
pub(crate) struct HealthCheckPublisherHostedService {
    // Resolved when the host starts, so that mistakes in the checks are
    // reported then.
    service: Arc<dyn HealthCheckService>,
    checks: Arc<dyn IOptions<HealthCheckServiceOptions>>,
    options: Arc<dyn IOptions<HealthCheckPublisherOptions>>,
    publishers: Vec<Arc<dyn IHealthCheckPublisher>>,
    loggers: Option<Arc<dyn ILoggerFactory>>,
    #[inject(default)]
    base: BackgroundServiceBase,
}

impl BackgroundService for HealthCheckPublisherHostedService {
    fn base(&self) -> &BackgroundServiceBase {
        &self.base
    }

    async fn execute_async(self: Arc<Self>, stopping_token: CancellationToken) -> Result<()> {
        if self.publishers.is_empty() {
            return Ok(());
        }
        let options = self.options.value()?;
        // Checks with the same timing share a report.
        let mut timings = Vec::new();
        for check in &self.checks.value()?.registrations {
            check.validate()?; // a HealthCheckService of the application may not have
            if options.predicate.as_ref().is_some_and(|predicate| !predicate(check)) {
                continue; // a report without checks would say "healthy"
            }
            let timing = (check.delay().unwrap_or(options.delay), check.period().unwrap_or(options.period));
            if !timings.contains(&timing) {
                timings.push(timing);
            }
        }
        let logger = match &self.loggers {
            Some(loggers) => {
                loggers.create_logger("Microsoft.Extensions.Diagnostics.HealthChecks.HealthCheckPublisherHostedService")
            }
            None => NullLogger::instance(),
        };
        let schedules: Vec<_> = timings
            .into_iter()
            .map(|(delay, period)| {
                let schedule = Schedule {
                    service: self.service.clone(),
                    publishers: self.publishers.clone(),
                    options: options.clone(),
                    logger: logger.clone(),
                    delay,
                    period,
                };
                Task::run(schedule.run(stopping_token.clone()))
            })
            .collect();
        for schedule in schedules {
            schedule.await?;
        }
        Ok(())
    }
}

/// The reports of the checks that share a delay and period.
struct Schedule {
    service: Arc<dyn HealthCheckService>,
    publishers: Vec<Arc<dyn IHealthCheckPublisher>>,
    options: Arc<HealthCheckPublisherOptions>,
    logger: Arc<dyn ILogger>,
    delay: TimeSpan,
    period: TimeSpan,
}

impl Schedule {
    async fn run(self, stopping_token: CancellationToken) -> Result<()> {
        if Task::delay_with_token(self.delay, &stopping_token).await.is_err() {
            return Ok(()); // stopping
        }
        let mut timer = PeriodicTimer::new(self.period)?;
        loop {
            self.publish(&stopping_token).await;
            if !matches!(timer.wait_for_next_tick_async_with_token(&stopping_token).await, Ok(true)) {
                return Ok(());
            }
        }
    }

    /// `RunAsync`: one report to every publisher. Failures are logged.
    async fn publish(&self, stopping_token: &CancellationToken) {
        log_debug!(self.logger, event_id = 100, "Running health check publishers");
        let started = Instant::now();
        let source = CancellationTokenSource::create_linked_token_source([stopping_token]);
        if source.cancel_after(self.options.timeout).is_err() {
            return; // validated when the application started
        }
        let token = source.token();
        let (options, delay, period) = (self.options.clone(), self.delay, self.period);
        let predicate: HealthCheckPredicate = Arc::new(move |check| {
            check.delay().unwrap_or(options.delay) == delay
                && check.period().unwrap_or(options.period) == period
                && options.predicate.as_ref().is_none_or(|predicate| predicate(check))
        });
        let (service, checks_token) = (self.service.clone(), token.clone());
        // On a task of its own, where a panic is an error too.
        let checks = async move { service.check_health_async_with(Some(&predicate), checks_token).await };
        let report = match Task::run(checks).await {
            Ok(report) => Arc::new(report),
            Err(error) => {
                if !stopping_token.is_cancellation_requested() {
                    log_error!(
                        self.logger,
                        exception = &error,
                        event_id = 104,
                        "Running the health checks for the publishers failed after {ElapsedMilliseconds}ms",
                        started.elapsed().as_secs_f64() * 1000.0
                    );
                }
                return;
            }
        };
        let runs: Vec<_> = self
            .publishers
            .iter()
            .map(|publisher| {
                (publisher.name(), Task::run(run_publisher(publisher.clone(), report.clone(), token.clone())))
            })
            .collect();
        for (name, run) in runs {
            log_debug!(self.logger, event_id = 102, "Running health check publisher '{HealthCheckPublisher}'", name);
            let result = run.await;
            let elapsed = started.elapsed().as_secs_f64() * 1000.0;
            match result {
                Ok(()) => log_debug!(
                    self.logger,
                    event_id = 103,
                    "Health check '{HealthCheckPublisher}' completed after {ElapsedMilliseconds}ms",
                    name,
                    elapsed
                ),
                Err(_) if stopping_token.is_cancellation_requested() => {}
                Err(error) if error.is(&ExceptionKind::OperationCanceledException) => log_error!(
                    self.logger,
                    event_id = 105,
                    "Health check {HealthCheckPublisher} was canceled after {ElapsedMilliseconds}ms",
                    name,
                    elapsed
                ),
                Err(error) => log_error!(
                    self.logger,
                    exception = &error,
                    event_id = 104,
                    "Health check {HealthCheckPublisher} threw an unhandled exception after {ElapsedMilliseconds}ms",
                    name,
                    elapsed
                ),
            }
        }
        log_debug!(
            self.logger,
            event_id = 101,
            "Health check publisher processing completed after {ElapsedMilliseconds}ms",
            started.elapsed().as_secs_f64() * 1000.0
        );
    }
}

async fn run_publisher(
    publisher: Arc<dyn IHealthCheckPublisher>,
    report: Arc<HealthReport>,
    token: CancellationToken,
) -> Result<()> {
    let publish = publisher.publish_async(report, token.clone());
    tokio::select! {
        biased;
        result = publish => result,
        _ = token.when_canceled() => Err(Exception::operation_canceled()),
    }
}
