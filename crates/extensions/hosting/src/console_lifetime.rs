//! `ConsoleLifetime`: shut down on Ctrl+C, SIGTERM and SIGQUIT.

use crate::ConsoleLifetimeOptions;
use crate::application_lifetime::logger;
use crate::signals::{Receiver, Registration};
use rustnet_extensions_dependency_injection::{
    Dependency, DependencyKind, IServiceProvider, Injectable, ServiceProviderExt, implements,
};
use rustnet_extensions_hosting_abstractions::{
    HostingFuture, IHostApplicationLifetime, IHostEnvironment, IHostLifetime,
};
use rustnet_extensions_logging::{ILogger, ILoggerFactory, log_information};
use rustnet_extensions_options::IOptions;
use rustnet_system::{Exception, Result};
use rustnet_threading::{CancellationToken, CancellationTokenRegistration, CancellationTokenSource, Task};
use std::fmt;
use std::future::{Future, poll_fn};
use std::pin::pin;
use std::sync::{Arc, Mutex};
use std::task::Poll;

/// `ConsoleLifetime`: the default [`IHostLifetime`]. Requests a graceful
/// shutdown (`IHostApplicationLifetime::stop_application`) when the process
/// receives Ctrl+C (SIGINT), SIGTERM or SIGQUIT, or on Windows Ctrl+C,
/// Ctrl+Break or a system shutdown.
///
/// As in .NET, the handlers stay registered while the host shuts down, so a
/// second Ctrl+C does not kill the process halfway through a graceful
/// shutdown. They are removed when the host is dropped (`Dispose` in .NET),
/// which `run` does before it returns; from then on the signals do what they
/// did before the host started, which by default is to terminate the process.
/// A host that was only stopped still handles them, so drop it if the process
/// goes on. Handlers that the application installs itself (such as
/// `tokio::signal::ctrl_c`) receive the signals too and are left in place.
///
/// Replace this lifetime by registering another `dyn IHostLifetime`
/// singleton.
///
/// Unless [`ConsoleLifetimeOptions::suppress_status_messages`] is set, it
/// logs "Application started. Press Ctrl+C to shut down.", the environment
/// and the content root once the host has started, and "Application is
/// shutting down..." when it stops, in the `Microsoft.Hosting.Lifetime`
/// category.
///
/// The signal listener runs on the current Tokio runtime (or rustnet's
/// thread pool), which needs its I/O driver enabled (`enable_all`, as
/// `#[tokio::main]` does).
pub struct ConsoleLifetime {
    application_lifetime: Arc<dyn IHostApplicationLifetime>,
    environment: Arc<dyn IHostEnvironment>,
    options: ConsoleLifetimeOptions,
    logger: Arc<dyn ILogger>,
    listener: Mutex<Option<Listener>>,
    status_registrations: Mutex<Vec<CancellationTokenRegistration>>,
}

implements!(ConsoleLifetime: dyn IHostLifetime);

/// The registered signal handlers and the task they notify. Dropping it ends
/// the task, then removes the handlers.
struct Listener {
    stop: CancellationTokenSource,
    _registration: Registration,
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

const LIFETIME_CATEGORY: &str = "Microsoft.Hosting.Lifetime";

impl Injectable for ConsoleLifetime {
    /// `ConsoleLifetime(options, environment, applicationLifetime, hostOptions, loggerFactory)`
    fn create(services: &dyn IServiceProvider) -> Result<Self> {
        let options = match services.get_service::<dyn IOptions<ConsoleLifetimeOptions>>()? {
            Some(options) => (*options.value()?).clone(),
            None => ConsoleLifetimeOptions::default(),
        };
        Ok(Self::new(
            services.get_required_service::<dyn IHostApplicationLifetime>()?,
            services.get_required_service::<dyn IHostEnvironment>()?,
            options,
            logger(services, LIFETIME_CATEGORY)?,
        ))
    }

    fn dependencies() -> Vec<Dependency> {
        vec![
            Dependency::of::<dyn IHostApplicationLifetime>(DependencyKind::Required, None),
            Dependency::of::<dyn IHostEnvironment>(DependencyKind::Required, None),
            Dependency::of::<dyn IOptions<ConsoleLifetimeOptions>>(DependencyKind::Optional, None),
            Dependency::of::<dyn ILoggerFactory>(DependencyKind::Optional, None),
        ]
    }
}

impl ConsoleLifetime {
    /// `new ConsoleLifetime(options, environment, applicationLifetime, loggerFactory)`
    pub fn new(
        application_lifetime: Arc<dyn IHostApplicationLifetime>,
        environment: Arc<dyn IHostEnvironment>,
        options: ConsoleLifetimeOptions,
        logger: Arc<dyn ILogger>,
    ) -> Self {
        Self {
            application_lifetime,
            environment,
            options,
            logger,
            listener: Mutex::new(None),
            status_registrations: Mutex::new(Vec::new()),
        }
    }

    fn register_status_messages(&self) {
        let (logger, environment) = (self.logger.clone(), self.environment.clone());
        let started = self.application_lifetime.application_started().register(move || {
            log_information!(logger, "Application started. Press Ctrl+C to shut down.");
            log_information!(logger, "Hosting environment: {EnvName}", environment.environment_name());
            log_information!(
                logger,
                "Content root path: {ContentRoot}",
                environment.content_root_path().display().to_string()
            );
        });
        let logger = self.logger.clone();
        let stopping = self.application_lifetime.application_stopping().register(move || {
            log_information!(logger, "Application is shutting down...");
        });
        self.status_registrations.lock().unwrap_or_else(|e| e.into_inner()).extend([started, stopping]);
    }
}

impl IHostLifetime for ConsoleLifetime {
    /// Registers the signal handlers, and completes once they are in place,
    /// so no signal after startup is missed.
    fn wait_for_start_async(self: Arc<Self>, _cancellation_token: CancellationToken) -> HostingFuture<'static> {
        Box::pin(async move {
            if !self.options.suppress_status_messages {
                self.register_status_messages();
            }
            let registration = Registration::new().map_err(registration_failed)?;
            let source = registration.source().map_err(registration_failed)?;
            // On a task, because it must run on the Tokio runtime, and to turn
            // Tokio's panic about a disabled I/O driver into an error.
            let signals = Task::run(async move { Ok(source.listen()?) }).await.map_err(registration_failed)?;
            let stop = CancellationTokenSource::new();
            let requests = request_shutdowns(signals, self.application_lifetime.clone(), stop.token());
            let listener = Listener { stop, _registration: registration };
            let previous = self.listener.lock().unwrap_or_else(|e| e.into_inner()).replace(listener);
            drop(previous);
            drop(Task::run(requests));
            Ok(())
        })
    }

    /// Nothing to do: the signal handlers stay until the host is dropped,
    /// so another signal does not interrupt the clean-up that follows.
    fn stop_async(self: Arc<Self>, _cancellation_token: CancellationToken) -> HostingFuture<'static> {
        Box::pin(std::future::ready(Ok(())))
    }

    /// Removes the signal handlers and the status messages.
    fn dispose(&self) {
        let listener = self.listener.lock().unwrap_or_else(|e| e.into_inner()).take();
        let messages = std::mem::take(&mut *self.status_registrations.lock().unwrap_or_else(|e| e.into_inner()));
        drop((listener, messages)); // after releasing the locks
    }
}

impl Drop for ConsoleLifetime {
    fn drop(&mut self) {
        self.dispose();
    }
}

impl fmt::Debug for ConsoleLifetime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ConsoleLifetime")
    }
}

fn registration_failed(error: impl Into<Exception>) -> Exception {
    let error = error.into();
    Exception::invalid_operation(format!(
        "ConsoleLifetime could not register its shutdown signal handlers: {} Run the host on a Tokio runtime with the \
         I/O driver enabled, or register another IHostLifetime.",
        error.message()
    ))
    .with_inner(error)
}

/// Requests a shutdown for every signal until `stop` is canceled.
async fn request_shutdowns(
    mut signals: Receiver,
    lifetime: Arc<dyn IHostApplicationLifetime>,
    stop: CancellationToken,
) -> Result<()> {
    let mut stopped = pin!(stop.when_canceled());
    poll_fn(|cx| {
        if stopped.as_mut().poll(cx).is_ready() {
            return Poll::Ready(());
        }
        // Drain every pending signal; each call re-registers the waker.
        while signals.poll_signal(cx) {
            lifetime.stop_application();
        }
        Poll::Pending
    })
    .await;
    Ok(())
}
