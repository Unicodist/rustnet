//! `ApplicationLifetime`, the host's `IHostApplicationLifetime`.

use crate::host::panic_exception;
use rustnet_extensions_dependency_injection::{IServiceProvider, ServiceProviderExt};
use rustnet_extensions_hosting_abstractions::IHostApplicationLifetime;
use rustnet_extensions_logging::{ILogger, ILoggerFactory, NullLogger, log_error};
use rustnet_system::{Exception, Result};
use rustnet_threading::{CancellationToken, CancellationTokenSource};
use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

const CATEGORY: &str = "Microsoft.Extensions.Hosting.Internal.ApplicationLifetime";

/// `LoggerEventIds` of the host.
pub(crate) mod event_ids {
    pub(crate) const STARTING: i32 = 1;
    pub(crate) const STARTED: i32 = 2;
    pub(crate) const STOPPING: i32 = 3;
    pub(crate) const STOPPED: i32 = 4;
    pub(crate) const STOPPED_WITH_EXCEPTION: i32 = 5;
    pub(crate) const APPLICATION_STARTUP_EXCEPTION: i32 = 6;
    pub(crate) const APPLICATION_STOPPING_EXCEPTION: i32 = 7;
    pub(crate) const APPLICATION_STOPPED_EXCEPTION: i32 = 8;
    pub(crate) const BACKGROUND_SERVICE_FAULTED: i32 = 9;
    pub(crate) const BACKGROUND_SERVICE_STOPPING_HOST: i32 = 10;
    pub(crate) const HOSTED_SERVICE_STARTUP_FAULTED: i32 = 11;
}

/// The logger for `category`, or a null logger when logging is not registered.
pub(crate) fn logger(services: &dyn IServiceProvider, category: &str) -> Result<Arc<dyn ILogger>> {
    Ok(match services.get_service::<dyn ILoggerFactory>()? {
        Some(factory) => factory.create_logger(category),
        None => NullLogger::instance(),
    })
}

/// `ApplicationLifetime`: the host's [`IHostApplicationLifetime`]. The host
/// registers one per host and fires its events; resolve it as
/// `dyn IHostApplicationLifetime`.
pub struct ApplicationLifetime {
    logger: Arc<dyn ILogger>,
    started: CancellationTokenSource,
    stopping: CancellationTokenSource,
    stopped: CancellationTokenSource,
}

impl ApplicationLifetime {
    /// `new ApplicationLifetime(logger)`: a lifetime whose events have not
    /// fired. Errors from event callbacks are logged to `logger`.
    pub fn new(logger: Arc<dyn ILogger>) -> Self {
        Self {
            logger,
            started: CancellationTokenSource::new(),
            stopping: CancellationTokenSource::new(),
            stopped: CancellationTokenSource::new(),
        }
    }

    /// `NotifyStarted()`: fires `ApplicationStarted`.
    pub fn notify_started(&self) {
        if let Some(exception) = fire(&self.started) {
            log_error!(
                self.logger,
                exception = &exception,
                event_id = event_ids::APPLICATION_STARTUP_EXCEPTION,
                "An error occurred starting the application"
            );
        }
    }

    /// `NotifyStopped()`: fires `ApplicationStopped`.
    pub fn notify_stopped(&self) {
        if let Some(exception) = fire(&self.stopped) {
            log_error!(
                self.logger,
                exception = &exception,
                event_id = event_ids::APPLICATION_STOPPED_EXCEPTION,
                "An error occurred stopping the application"
            );
        }
    }

    /// Resolves the logger and creates the lifetime; the host registers it this way.
    pub(crate) fn from_services(services: &dyn IServiceProvider) -> Result<Self> {
        Ok(Self::new(logger(services, CATEGORY)?))
    }
}

/// Cancels `source`, running its callbacks. A panicking callback does not
/// take the host down: like .NET, which logs a callback's exception, the
/// remaining callbacks still run and the panic is returned for logging.
fn fire(source: &CancellationTokenSource) -> Option<Exception> {
    if source.is_cancellation_requested() {
        return None;
    }
    catch_unwind(AssertUnwindSafe(|| source.cancel())).err().map(panic_exception)
}

impl Default for ApplicationLifetime {
    /// A lifetime that does not log.
    fn default() -> Self {
        Self::new(NullLogger::instance())
    }
}

impl IHostApplicationLifetime for ApplicationLifetime {
    fn application_started(&self) -> CancellationToken {
        self.started.token()
    }

    fn application_stopping(&self) -> CancellationToken {
        self.stopping.token()
    }

    fn application_stopped(&self) -> CancellationToken {
        self.stopped.token()
    }

    fn stop_application(&self) {
        if let Some(exception) = fire(&self.stopping) {
            log_error!(
                self.logger,
                exception = &exception,
                event_id = event_ids::APPLICATION_STOPPING_EXCEPTION,
                "An error occurred stopping the application"
            );
        }
    }
}

impl fmt::Debug for ApplicationLifetime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ApplicationLifetime")
            .field("started", &self.started.is_cancellation_requested())
            .field("stopping", &self.stopping.is_cancellation_requested())
            .field("stopped", &self.stopped.is_cancellation_requested())
            .finish()
    }
}
