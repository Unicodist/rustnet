//! `IHost` and `HostingAbstractionsHostExtensions`.

use crate::{HostingFuture, IHostApplicationLifetime};
use rustnet_extensions_dependency_injection_abstractions::{IServiceProvider, ServiceProviderExt};
use rustnet_system::{Result, TimeSpan};
use rustnet_threading::{CancellationToken, CancellationTokenSource, Task};
use std::future::Future;
use std::sync::Arc;

/// `IHost`: a program abstraction. Owns the application's services and runs
/// its hosted services.
///
/// Dropping the host is its `Dispose`: it releases the service provider,
/// and with it every singleton, in reverse creation order.
///
/// Most programs call [`run`](HostingAbstractionsHostExtensions::run) or
/// [`run_async`](HostingAbstractionsHostExtensions::run_async), which start
/// the host, wait for a shutdown request (Ctrl+C, SIGTERM or
/// `IHostApplicationLifetime::stop_application`), stop it and drop it.
pub trait IHost: Send + Sync {
    /// `Services`: the application's configured services.
    fn services(&self) -> &dyn IServiceProvider;

    /// `StartAsync(cancellationToken)`: starts the hosted services. Canceling
    /// `cancellation_token` aborts the startup.
    fn start_async(&self, cancellation_token: CancellationToken) -> HostingFuture<'static>;

    /// `StopAsync(cancellationToken)`: attempts to gracefully stop the host.
    /// Canceling `cancellation_token` makes the shutdown no longer graceful.
    fn stop_async(&self, cancellation_token: CancellationToken) -> HostingFuture<'static>;
}

/// `HostingAbstractionsHostExtensions`: `Run`, `RunAsync`, `Start`,
/// `StopAsync(timeout)`, `WaitForShutdown` and `WaitForShutdownAsync`,
/// available on every [`IHost`].
///
/// The blocking methods (`start`, `run`, `wait_for_shutdown`) are the
/// equivalent of `.GetAwaiter().GetResult()`: use them from a synchronous
/// `fn main`, and the async ones from async code. Blocking the only thread of
/// a current-thread Tokio runtime deadlocks, as sync-over-async does in .NET.
pub trait HostingAbstractionsHostExtensions: IHost {
    /// `Start()`: starts the host synchronously.
    fn start(&self) -> Result<()> {
        Task::run(self.start_async(CancellationToken::none())).result()
    }

    /// `StopAsync(timeout)`: attempts to gracefully stop the host, aborting
    /// the graceful part of the shutdown after `timeout`.
    ///
    /// Fails with `ArgumentOutOfRangeException` for a negative timeout other
    /// than `Timeout::INFINITE_TIME_SPAN`.
    fn stop_async_with_timeout(&self, timeout: impl Into<TimeSpan>) -> HostingFuture<'static>
    where
        Self: Sized,
    {
        let source = match CancellationTokenSource::with_delay(timeout) {
            Ok(source) => source,
            Err(e) => return Box::pin(std::future::ready(Err(e))),
        };
        let stop = self.stop_async(source.token());
        Box::pin(async move {
            let result = stop.await;
            drop(source);
            result
        })
    }

    /// `WaitForShutdownAsync(token)`: completes once a shutdown is requested
    /// (`ApplicationStopping` fires, or `cancellation_token` is canceled,
    /// which requests one), after stopping the host.
    fn wait_for_shutdown_async(&self, cancellation_token: CancellationToken) -> HostingFuture<'_> {
        let stopping = wait_for_stopping(self, cancellation_token);
        Box::pin(async move {
            stopping?.await;
            // The token may have been triggered to unblock the wait. Don't pass
            // it on, which would turn the graceful shutdown into an abortive one;
            // the host applies its own ShutdownTimeout.
            self.stop_async(CancellationToken::none()).await
        })
    }

    /// `WaitForShutdown()`: blocks until a shutdown is requested, then stops
    /// the host.
    fn wait_for_shutdown(&self) -> Result<()> {
        let stopping = wait_for_stopping(self, CancellationToken::none())?;
        Task::run(async move {
            stopping.await;
            Ok(())
        })
        .result()?;
        Task::run(self.stop_async(CancellationToken::none())).result()
    }

    /// `RunAsync()`: starts the host, waits for a shutdown request, stops the
    /// host and drops it. Completes with the first startup failure, or with
    /// the failures of hosted services while stopping, including a
    /// `BackgroundService` whose failure stopped the host.
    fn run_async(self) -> HostingFuture<'static>
    where
        Self: Sized + 'static,
    {
        self.run_async_with_token(CancellationToken::none())
    }

    /// `RunAsync(token)`: like [`run_async`](Self::run_async); canceling
    /// `cancellation_token` aborts startup or, once started, requests a
    /// graceful shutdown.
    fn run_async_with_token(self, cancellation_token: CancellationToken) -> HostingFuture<'static>
    where
        Self: Sized + 'static,
    {
        Box::pin(async move {
            let result = async {
                self.start_async(cancellation_token.clone()).await?;
                self.wait_for_shutdown_async(cancellation_token).await
            }
            .await;
            // `finally { host.Dispose(); }`
            drop(self);
            result
        })
    }

    /// `Run()`: runs the host and blocks until it has shut down. See
    /// [`run_async`](Self::run_async).
    fn run(self) -> Result<()>
    where
        Self: Sized + 'static,
    {
        Task::run(self.run_async()).result()
    }
}

impl<H: IHost + ?Sized> HostingAbstractionsHostExtensions for H {}

/// Requests shutdown when `token` is canceled, and returns a future that
/// completes once `ApplicationStopping` fires.
fn wait_for_stopping<H: IHost + ?Sized>(
    host: &H,
    token: CancellationToken,
) -> Result<impl Future<Output = ()> + Send + 'static> {
    let lifetime = host.services().get_required_service::<dyn IHostApplicationLifetime>()?;
    let stopping = lifetime.application_stopping();
    let on_token: Arc<dyn IHostApplicationLifetime> = lifetime;
    Ok(async move {
        let _registration = token.register(move || on_token.stop_application());
        stopping.when_canceled().await;
    })
}
