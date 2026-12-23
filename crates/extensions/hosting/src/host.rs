//! `Host`: the generic host.

use crate::application_lifetime::{event_ids, logger};
use crate::{ApplicationLifetime, BackgroundServiceExceptionBehavior, HostOptions};
use rustnet_extensions_dependency_injection::{IServiceProvider, ServiceProvider, ServiceProviderExt};
use rustnet_extensions_hosting_abstractions::{
    HostingFuture, IHost, IHostApplicationLifetime, IHostLifetime, IHostedLifecycleService, IHostedService,
};
use rustnet_extensions_logging::{ILogger, log_critical, log_debug, log_error};
use rustnet_extensions_options::{IOptions, IStartupValidator};
use rustnet_system::{Exception, ExceptionKind, IDisposable, Result, TimeSpan};
use rustnet_threading::{CancellationToken, CancellationTokenSource, Task, Timeout};
use std::any::Any;
use std::fmt;
use std::future::{Future, poll_fn};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::{Context, Poll};

/// The generic host: an [`IHost`] built by
/// [`HostApplicationBuilder`](crate::HostApplicationBuilder) (or the older
/// [`HostBuilder`](crate::HostBuilder)), and the `Host` static class's
/// factory methods (`Host.CreateApplicationBuilder()`).
///
/// ```no_run
/// use rustnet_extensions_hosting::*;
///
/// fn main() -> rustnet_system::Result<()> {
///     let mut builder = Host::create_application_builder_with_args(std::env::args().skip(1));
///     // builder.services.add_hosted_service::<Worker>();
///     let host = builder.build()?;
///     host.run()
/// }
/// ```
///
/// ## Startup
///
/// `start_async` waits for the [`IHostLifetime`] (the console lifetime
/// registers Ctrl+C handlers), then, for each `dyn IHostedService` in
/// registration order: `starting_async` on lifecycle services, `start_async`
/// on every service, `started_async` on lifecycle services. Then
/// `ApplicationStarted` fires. Services start one after another unless
/// `HostOptions::services_start_concurrently` is set, and a failure stops the
/// sequence. The start token is canceled by the caller's token, by
/// `StopApplication` and by `HostOptions::startup_timeout`.
///
/// ## Shutdown
///
/// `stop_async` fires `ApplicationStopping`, then stops the services in
/// reverse order (`stopping_async`, `stop_async`, `stopped_async`), fires
/// `ApplicationStopped` and stops the `IHostLifetime`. Every service is
/// stopped even if some fail. The stop token is canceled after
/// `HostOptions::shutdown_timeout` (30 seconds by default).
///
/// ## Failures
///
/// A single failure is returned as is; several are combined in a
/// `System.AggregateException` whose inner exception is the first one. As in
/// .NET 11, a `BackgroundService` that fails while the host runs (with the
/// default `BackgroundServiceExceptionBehavior::StopHost`) stops the host and
/// makes `stop_async`, `run_async` and `run` fail with its exception.
///
/// Dropping the host is its `Dispose`: background services are told to stop
/// (their stopping token is canceled) and the service provider is released.
pub struct Host {
    inner: Arc<HostInner>,
}

const HOST_CATEGORY: &str = "Microsoft.Extensions.Hosting.Internal.Host";

struct HostInner {
    state: Mutex<HostState>,
    logger: Arc<dyn ILogger>,
    application_lifetime: Arc<ApplicationLifetime>,
    options: Arc<HostOptions>,
    /// `StartupTimeout` and `ShutdownTimeout`, checked when the host is
    /// built so that stopping can't fail on them. `None` = no timeout.
    startup_timeout: Option<TimeSpan>,
    shutdown_timeout: Option<TimeSpan>,
    background_exceptions: Arc<Mutex<Vec<Exception>>>,
    /// `_stopCalled`: set when the host stops or is dropped, both of which
    /// cancel background services, so their cancellation is not a failure.
    stop_called: Arc<AtomicBool>,
    // Singletons are released after everything above lets go of them.
    services: ServiceProvider,
    // Last: a second Ctrl+C must not kill the process while the singletons
    // clean up, and `ConsoleLifetime` handles it until it is disposed.
    host_lifetime: DisposeOnDrop,
}

/// Disposes the lifetime with the host, even if something still holds a
/// reference to it or to the service provider.
struct DisposeOnDrop(Arc<dyn IHostLifetime>);

impl Drop for DisposeOnDrop {
    fn drop(&mut self) {
        self.0.dispose();
    }
}

#[derive(Default)]
struct HostState {
    /// Resolved on the first start, like .NET's `_hostedServices ??= ...`.
    hosted: Option<HostedServices>,
    /// The `TryExecuteBackgroundServiceAsync` monitors.
    background_monitors: Vec<Task<()>>,
}

/// The hosted services, and the lifecycle services among them.
#[derive(Clone)]
struct HostedServices {
    services: Arc<[Arc<dyn IHostedService>]>,
    lifecycle: Arc<[Arc<dyn IHostedLifecycleService>]>,
}

/// The longest timer `CancelAfter` accepts (`uint.MaxValue - 1` ms, about
/// 49.7 days).
const MAX_TIMER_TICKS: i64 = 4_294_967_294 * TimeSpan::TICKS_PER_MILLISECOND;

/// A [`HostOptions`] timeout as a timer: `None` for
/// `Timeout.InfiniteTimeSpan` and for timeouts longer than a timer can wait
/// (which never fire in practice), `ArgumentOutOfRangeException` for a
/// negative one.
fn timer_duration(timeout: TimeSpan, name: &str) -> Result<Option<TimeSpan>> {
    if timeout == Timeout::INFINITE_TIME_SPAN || timeout.ticks() > MAX_TIMER_TICKS {
        Ok(None)
    } else if timeout.ticks() < 0 {
        Err(Exception::argument_out_of_range(
            name,
            format!("HostOptions.{name} must be non-negative or Timeout.InfiniteTimeSpan."),
        ))
    } else {
        Ok(Some(timeout))
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

impl Host {
    /// The host for `services`, which hold the registrations
    /// [`HostApplicationBuilder`](crate::HostApplicationBuilder) adds.
    pub(crate) fn new(services: ServiceProvider) -> Result<Self> {
        let application_lifetime = services.get_required_service::<ApplicationLifetime>()?;
        // The host fires the lifetime's events, so it must be the one services see.
        let registered = services.get_required_service::<dyn IHostApplicationLifetime>()?;
        if !std::ptr::addr_eq(Arc::as_ptr(&registered), Arc::as_ptr(&application_lifetime)) {
            return Err(Exception::argument(
                "applicationLifetime",
                "Replacing IHostApplicationLifetime is not supported.",
            ));
        }
        let host_lifetime = services.get_required_service::<dyn IHostLifetime>()?;
        let options = services.get_required_service::<dyn IOptions<HostOptions>>()?.value()?;
        let startup_timeout = timer_duration(options.startup_timeout, "StartupTimeout")?;
        let shutdown_timeout = timer_duration(options.shutdown_timeout, "ShutdownTimeout")?;
        let logger = logger(&services, HOST_CATEGORY)?;
        Ok(Self {
            inner: Arc::new(HostInner {
                state: Mutex::new(HostState::default()),
                logger,
                host_lifetime: DisposeOnDrop(host_lifetime),
                application_lifetime,
                options,
                startup_timeout,
                shutdown_timeout,
                background_exceptions: Arc::default(),
                stop_called: Arc::default(),
                services,
            }),
        })
    }

    /// `Services`: the application's service provider.
    pub fn services(&self) -> &ServiceProvider {
        &self.inner.services
    }
}

impl IHost for Host {
    fn services(&self) -> &dyn IServiceProvider {
        &self.inner.services
    }

    fn start_async(&self, cancellation_token: CancellationToken) -> HostingFuture<'static> {
        Box::pin(self.inner.clone().start(cancellation_token))
    }

    fn stop_async(&self, cancellation_token: CancellationToken) -> HostingFuture<'static> {
        Box::pin(self.inner.clone().stop(cancellation_token))
    }
}

impl HostInner {
    async fn start(self: Arc<Self>, cancellation_token: CancellationToken) -> Result<()> {
        log_debug!(self.logger, event_id = event_ids::STARTING, "Hosting starting");
        let mut source = CancellationTokenSource::create_linked_token_source([
            &cancellation_token,
            &self.application_lifetime.application_stopping(),
        ]);
        if let Some(timeout) = self.startup_timeout {
            source.cancel_after(timeout)?;
        }
        let result = self.start_services(source.token()).await;
        // `using var cts`: the startup timeout must not fire after startup,
        // which would cancel the stopping tokens linked to the start token.
        source.dispose();
        if let Err(exception) = result {
            log_error!(
                self.logger,
                exception = &exception,
                event_id = event_ids::HOSTED_SERVICE_STARTUP_FAULTED,
                "Hosting failed to start"
            );
            return Err(exception);
        }
        self.application_lifetime.notify_started();
        log_debug!(self.logger, event_id = event_ids::STARTED, "Hosting started");
        Ok(())
    }

    async fn start_services(&self, token: CancellationToken) -> Result<()> {
        self.host_lifetime.0.clone().wait_for_start_async(token.clone()).await?;
        token.throw_if_cancellation_requested()?;

        // Options registered with `validate_on_start` fail startup before
        // any hosted service starts.
        if let Some(validator) = self.services.get_service::<dyn IStartupValidator>()? {
            validator.validate()?;
        }

        let HostedServices { services, lifecycle } = self.hosted_services()?;
        let concurrent = self.options.services_start_concurrently;
        let abort_on_first_exception = !concurrent;
        let mut exceptions = Vec::new();
        let proceed = |exceptions: &Vec<Exception>| exceptions.is_empty() || !abort_on_first_exception;

        if !lifecycle.is_empty() {
            for_each_service(&lifecycle, &token, concurrent, abort_on_first_exception, &mut exceptions, |s, t| {
                s.starting_async(t)
            })
            .await;
        }

        if proceed(&exceptions) {
            let started =
                for_each_service(&services, &token, concurrent, abort_on_first_exception, &mut exceptions, |s, t| {
                    s.start_async(t)
                })
                .await;
            // `if (service is BackgroundService bs) _ = TryExecuteBackgroundServiceAsync(bs);`
            let monitors: Vec<Task<()>> = services
                .iter()
                .zip(started)
                .filter(|(_, started)| *started)
                .filter_map(|(service, _)| service.as_background_service()?.execute_task())
                .map(|execute_task| self.monitor_background_service(execute_task))
                .collect();
            lock(&self.state).background_monitors.extend(monitors);
        }

        if !lifecycle.is_empty() && proceed(&exceptions) {
            for_each_service(&lifecycle, &token, concurrent, abort_on_first_exception, &mut exceptions, |s, t| {
                s.started_async(t)
            })
            .await;
        }

        match aggregate("One or more hosted services failed to start.", exceptions) {
            Some(exception) => Err(exception),
            None => Ok(()),
        }
    }

    /// The hosted services, resolved on the first start.
    fn hosted_services(&self) -> Result<HostedServices> {
        if let Some(hosted) = &lock(&self.state).hosted {
            return Ok(hosted.clone());
        }
        // Resolving runs constructors, which must not run under the lock.
        let services: Arc<[Arc<dyn IHostedService>]> = self.services.get_services::<dyn IHostedService>()?.into();
        let lifecycle = services.iter().filter_map(|s| s.clone().as_lifecycle_service()).collect();
        // Hosted services are singletons, so a concurrent first start that
        // won the race resolved the same instances.
        Ok(lock(&self.state).hosted.get_or_insert(HostedServices { services, lifecycle }).clone())
    }

    /// `TryExecuteBackgroundServiceAsync`: watches a background service's
    /// `ExecuteTask` and reacts to its failure.
    ///
    /// Holds only what it needs, never the host itself, so dropping the host
    /// (which cancels the service) is not held up by a running service.
    fn monitor_background_service(&self, execute_task: Task<()>) -> Task<()> {
        let lifetime = self.application_lifetime.clone();
        let logger = self.logger.clone();
        let behavior = self.options.background_service_exception_behavior;
        let exceptions = self.background_exceptions.clone();
        let stop_called = self.stop_called.clone();
        Task::run(async move {
            let Err(exception) = execute_task.await else { return Ok(()) };
            // When the host stops (or is dropped) it cancels background
            // services; that is not an error condition.
            if exception.is(&ExceptionKind::OperationCanceledException) && stop_called.load(Ordering::Acquire) {
                return Ok(());
            }
            log_error!(
                logger,
                exception = &exception,
                event_id = event_ids::BACKGROUND_SERVICE_FAULTED,
                "BackgroundService failed"
            );
            if behavior == BackgroundServiceExceptionBehavior::StopHost {
                log_critical!(
                    logger,
                    exception = &exception,
                    event_id = event_ids::BACKGROUND_SERVICE_STOPPING_HOST,
                    "The HostOptions.BackgroundServiceExceptionBehavior is configured to StopHost. A BackgroundService has thrown an unhandled exception, and the IHost instance is stopping. To avoid this behavior, configure this to Ignore; however the BackgroundService will not be restarted."
                );
                lock(&exceptions).push(exception);
                lifetime.stop_application();
            }
            Ok(())
        })
    }

    async fn stop(self: Arc<Self>, cancellation_token: CancellationToken) -> Result<()> {
        log_debug!(self.logger, event_id = event_ids::STOPPING, "Hosting stopping");
        let mut source = CancellationTokenSource::create_linked_token_source([&cancellation_token]);
        if let Some(timeout) = self.shutdown_timeout {
            source.cancel_after(timeout)?;
        }
        let token = source.token();
        let mut exceptions = Vec::new();
        self.stop_called.store(true, Ordering::Release);

        // Trigger IHostApplicationLifetime.ApplicationStopping.
        self.application_lifetime.stop_application();

        let hosted = lock(&self.state).hosted.clone();
        // Stop only what was started, in reverse order.
        if let Some(HostedServices { services, lifecycle }) = hosted {
            let concurrent = self.options.services_stop_concurrently;
            let reversed: Vec<_> = services.iter().rev().cloned().collect();
            let reversed_lifecycle: Vec<_> = lifecycle.iter().rev().cloned().collect();
            if !reversed_lifecycle.is_empty() {
                for_each_service(&reversed_lifecycle, &token, concurrent, false, &mut exceptions, |s, t| {
                    s.stopping_async(t)
                })
                .await;
            }
            for_each_service(&reversed, &token, concurrent, false, &mut exceptions, |s, t| s.stop_async(t)).await;
            if !reversed_lifecycle.is_empty() {
                for_each_service(&reversed_lifecycle, &token, concurrent, false, &mut exceptions, |s, t| {
                    s.stopped_async(t)
                })
                .await;
            }
        }

        // Fire IHostApplicationLifetime.ApplicationStopped.
        self.application_lifetime.notify_stopped();

        // Let the monitors record failures of services that just finished;
        // the shutdown timeout bounds the wait.
        let monitors = std::mem::take(&mut lock(&self.state).background_monitors);
        for monitor in monitors {
            let _ = monitor.wait_async_with_token(&token).await;
        }

        if let Err(exception) = self.host_lifetime.0.clone().stop_async(token).await {
            exceptions.push(exception);
        }
        source.dispose();

        exceptions.append(&mut lock(&self.background_exceptions));
        match aggregate(
            "One or more hosted services failed to stop or one or more background services threw an exception.",
            exceptions,
        ) {
            Some(exception) => {
                log_error!(
                    self.logger,
                    exception = &exception,
                    event_id = event_ids::STOPPED_WITH_EXCEPTION,
                    "Hosting shutdown exception"
                );
                Err(exception)
            }
            None => {
                log_debug!(self.logger, event_id = event_ids::STOPPED, "Hosting stopped");
                Ok(())
            }
        }
    }
}

impl Drop for HostInner {
    /// `Host.Dispose()`: background services stop executing. The service
    /// provider (and every singleton) is released right after.
    fn drop(&mut self) {
        self.stop_called.store(true, Ordering::Release);
        let state = self.state.get_mut().unwrap_or_else(|e| e.into_inner());
        for service in state.hosted.iter().flat_map(|h| h.services.iter()) {
            if let Some(background) = service.as_background_service() {
                background.dispose();
            }
        }
    }
}

impl fmt::Debug for Host {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Host")
            .field("services", &self.inner.services)
            .field("application_lifetime", &self.inner.application_lifetime)
            .field("options", &self.inner.options)
            .finish()
    }
}

/// `ForeachService`: runs `operation` on each service, one after another or
/// concurrently, adding failures to `exceptions`. Returns which services
/// succeeded.
///
/// Operations run inline on the caller's task (no thread hop per service),
/// and a panic in one is caught and reported as its exception instead of
/// unwinding through the host.
async fn for_each_service<S: ?Sized + Send + Sync + 'static>(
    services: &[Arc<S>],
    token: &CancellationToken,
    concurrent: bool,
    abort_on_first_exception: bool,
    exceptions: &mut Vec<Exception>,
    operation: fn(Arc<S>, CancellationToken) -> HostingFuture<'static>,
) -> Vec<bool> {
    let mut succeeded = Vec::with_capacity(services.len());
    if concurrent {
        // `Task.WhenAll`: start every operation, then wait for all of them.
        let mut pending: Vec<Option<HostingFuture<'static>>> =
            services.iter().map(|s| Some(invoke(operation, s.clone(), token.clone()))).collect();
        let mut results: Vec<Option<Result<()>>> = services.iter().map(|_| None).collect();
        poll_fn(|cx| {
            let mut done = true;
            for (future, result) in pending.iter_mut().zip(results.iter_mut()) {
                if let Some(f) = future {
                    match f.as_mut().poll(cx) {
                        Poll::Ready(outcome) => {
                            *result = Some(outcome);
                            *future = None;
                        }
                        Poll::Pending => done = false,
                    }
                }
            }
            if done { Poll::Ready(()) } else { Poll::Pending }
        })
        .await;
        for result in results {
            succeeded.push(record(result.expect("every operation completed"), exceptions));
        }
    } else {
        for service in services {
            let ok = record(invoke(operation, service.clone(), token.clone()).await, exceptions);
            succeeded.push(ok);
            if !ok && abort_on_first_exception {
                break;
            }
        }
    }
    succeeded.resize(services.len(), false);
    succeeded
}

/// Calls `operation`, turning a panic (while creating or polling the
/// future) into an exception.
fn invoke<S: ?Sized>(
    operation: fn(Arc<S>, CancellationToken) -> HostingFuture<'static>,
    service: Arc<S>,
    token: CancellationToken,
) -> HostingFuture<'static> {
    match catch_unwind(AssertUnwindSafe(|| operation(service, token))) {
        Ok(future) => Box::pin(CatchUnwind(future)),
        Err(payload) => Box::pin(std::future::ready(Err(panic_exception(payload)))),
    }
}

struct CatchUnwind(HostingFuture<'static>);

impl Future for CatchUnwind {
    type Output = Result<()>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<()>> {
        // Once this returns `Ready` the inner future is never polled again,
        // so a future left inconsistent by its panic is never observed.
        catch_unwind(AssertUnwindSafe(|| self.0.as_mut().poll(cx)))
            .unwrap_or_else(|payload| Poll::Ready(Err(panic_exception(payload))))
    }
}

pub(crate) fn panic_exception(payload: Box<dyn Any + Send>) -> Exception {
    let message = payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("Box<dyn Any>");
    Exception::new(format!("A hosted service panicked: {message}"))
}

fn record(result: Result<()>, exceptions: &mut Vec<Exception>) -> bool {
    match result {
        Ok(()) => true,
        Err(exception) => {
            exceptions.push(exception);
            false
        }
    }
}

/// One exception as is; several as a `System.AggregateException` whose
/// message lists them all, like .NET's, and whose inner exception is the first.
fn aggregate(message: &str, mut exceptions: Vec<Exception>) -> Option<Exception> {
    match exceptions.len() {
        0 => None,
        1 => exceptions.pop(),
        _ => {
            let details: Vec<String> = exceptions.iter().map(|e| format!("({})", e.message())).collect();
            Some(
                Exception::custom("System.AggregateException", format!("{message} {}", details.join(" ")))
                    .with_inner(exceptions.swap_remove(0)),
            )
        }
    }
}
