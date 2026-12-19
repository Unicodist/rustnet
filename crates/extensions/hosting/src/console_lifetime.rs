//! `ConsoleLifetime`: shut down on Ctrl+C, SIGTERM and SIGQUIT.

use crate::ConsoleLifetimeOptions;
use crate::application_lifetime::logger;
use rustnet_extensions_dependency_injection::{
    Dependency, DependencyKind, IServiceProvider, Injectable, ServiceProviderExt, implements,
};
use rustnet_extensions_hosting_abstractions::{
    HostingFuture, IHostApplicationLifetime, IHostEnvironment, IHostLifetime,
};
use rustnet_extensions_logging::{ILogger, ILoggerFactory, log_information};
use rustnet_extensions_options::IOptions;
use rustnet_system::{Exception, Result};
use rustnet_threading::{
    CancellationToken, CancellationTokenRegistration, CancellationTokenSource, Task, TaskCompletionSource,
};
use std::fmt;
use std::future::{Future, poll_fn};
use std::pin::pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};

/// `ConsoleLifetime`: the default [`IHostLifetime`]. Requests a graceful
/// shutdown (`IHostApplicationLifetime::stop_application`) when the process
/// receives Ctrl+C (SIGINT), SIGTERM or SIGQUIT, or on Windows Ctrl+C,
/// Ctrl+Break or a system shutdown.
///
/// As in .NET, the handlers stay registered while the host shuts down, so a
/// second Ctrl+C does not kill the process halfway through a graceful
/// shutdown. Unlike .NET, the operating system handler cannot be removed
/// again (a Tokio limitation): once a host has run, those signals no longer
/// terminate the process by default. Replace this lifetime by registering
/// another `dyn IHostLifetime` singleton.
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
    listener: Mutex<Option<CancellationTokenSource>>,
    status_registrations: Mutex<Vec<CancellationTokenRegistration>>,
}

implements!(ConsoleLifetime: dyn IHostLifetime);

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

    fn stop_listening(&self) {
        let listener = self.listener.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(listener) = listener {
            listener.cancel();
        }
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
            let stop = CancellationTokenSource::new();
            let stop_token = stop.token();
            let previous = self.listener.lock().unwrap_or_else(|e| e.into_inner()).replace(stop);
            if let Some(previous) = previous {
                previous.cancel();
            }
            let registered = TaskCompletionSource::new();
            let ready = registered.task();
            let lifetime = self.application_lifetime.clone();
            drop(Task::run(async move {
                listen(lifetime, stop_token, registered).await;
                Ok(())
            }));
            ready.await
        })
    }

    fn stop_async(self: Arc<Self>, _cancellation_token: CancellationToken) -> HostingFuture<'static> {
        self.stop_listening();
        Box::pin(std::future::ready(Ok(())))
    }
}

impl Drop for ConsoleLifetime {
    /// `Dispose()`: unregisters the signal handlers and status messages.
    fn drop(&mut self) {
        self.stop_listening();
        self.status_registrations.get_mut().unwrap_or_else(|e| e.into_inner()).clear();
    }
}

impl fmt::Debug for ConsoleLifetime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ConsoleLifetime")
    }
}

fn registration_failed(error: std::io::Error) -> Exception {
    Exception::invalid_operation(format!(
        "ConsoleLifetime could not register its shutdown signal handlers: {error}. Run the host on a Tokio runtime \
         with the I/O driver enabled, or register another IHostLifetime."
    ))
    .with_inner(Exception::from(error))
}

/// Calls `on_signal` for every signal until `stop` is canceled.
async fn pump(stop: CancellationToken, on_signal: impl Fn(), mut poll_signals: impl FnMut(&mut Context<'_>) -> bool) {
    let mut stopped = pin!(stop.when_canceled());
    poll_fn(|cx| {
        if stopped.as_mut().poll(cx).is_ready() {
            return Poll::Ready(());
        }
        // Drain every pending signal; each call re-registers the waker.
        while poll_signals(cx) {
            on_signal();
        }
        Poll::Pending
    })
    .await;
}

#[cfg(unix)]
async fn listen(lifetime: Arc<dyn IHostApplicationLifetime>, stop: CancellationToken, ready: TaskCompletionSource<()>) {
    use tokio::signal::unix::{SignalKind, signal};

    let signals = (|| {
        Ok::<_, std::io::Error>([
            signal(SignalKind::interrupt())?,
            signal(SignalKind::terminate())?,
            signal(SignalKind::quit())?,
        ])
    })();
    let mut signals = match signals {
        Ok(signals) => signals,
        Err(e) => {
            let _ = ready.try_set_exception(registration_failed(e));
            return;
        }
    };
    let _ = ready.try_set_result(());
    pump(
        stop,
        || lifetime.stop_application(),
        |cx| signals.iter_mut().any(|s| matches!(s.poll_recv(cx), Poll::Ready(Some(())))),
    )
    .await;
}

#[cfg(windows)]
async fn listen(lifetime: Arc<dyn IHostApplicationLifetime>, stop: CancellationToken, ready: TaskCompletionSource<()>) {
    use tokio::signal::windows::{ctrl_break, ctrl_c, ctrl_shutdown};

    let signals = (|| Ok::<_, std::io::Error>((ctrl_c()?, ctrl_break()?, ctrl_shutdown()?)))();
    let (mut c, mut brk, mut shutdown) = match signals {
        Ok(signals) => signals,
        Err(e) => {
            let _ = ready.try_set_exception(registration_failed(e));
            return;
        }
    };
    let _ = ready.try_set_result(());
    pump(
        stop,
        || lifetime.stop_application(),
        |cx| {
            matches!(c.poll_recv(cx), Poll::Ready(Some(())))
                || matches!(brk.poll_recv(cx), Poll::Ready(Some(())))
                || matches!(shutdown.poll_recv(cx), Poll::Ready(Some(())))
        },
    )
    .await;
}

/// No console signals on this platform: nothing to listen for.
#[cfg(not(any(unix, windows)))]
async fn listen(lifetime: Arc<dyn IHostApplicationLifetime>, stop: CancellationToken, ready: TaskCompletionSource<()>) {
    let _ = (lifetime, stop);
    let _ = ready.try_set_result(());
}
