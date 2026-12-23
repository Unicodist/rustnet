//! `IHostApplicationLifetime` and `IHostLifetime`.

use crate::HostingFuture;
use rustnet_threading::CancellationToken;
use std::sync::Arc;

/// `IHostApplicationLifetime`: lets services observe the application's
/// lifetime events and request a graceful shutdown.
///
/// Inject it as `Arc<dyn IHostApplicationLifetime>`:
///
/// ```
/// use rustnet_extensions_hosting_abstractions::IHostApplicationLifetime;
/// use std::sync::Arc;
///
/// fn on_fatal_error(lifetime: &Arc<dyn IHostApplicationLifetime>) {
///     // Start a graceful shutdown; `run` returns once every service stopped.
///     lifetime.stop_application();
/// }
///
/// fn watch(lifetime: &Arc<dyn IHostApplicationLifetime>) {
///     // Callbacks run when the event fires (or now, if it already has).
///     let _registration = lifetime.application_stopping().register(|| println!("draining requests"));
/// }
/// ```
pub trait IHostApplicationLifetime: Send + Sync {
    /// `ApplicationStarted`: canceled when the host has fully started.
    fn application_started(&self) -> CancellationToken;

    /// `ApplicationStopping`: canceled when the host is starting a graceful
    /// shutdown. Shutdown waits for the callbacks registered on it.
    fn application_stopping(&self) -> CancellationToken;

    /// `ApplicationStopped`: canceled when the host has completed a graceful
    /// shutdown. Shutdown waits for the callbacks registered on it.
    fn application_stopped(&self) -> CancellationToken;

    /// `StopApplication()`: requests termination of the current application.
    fn stop_application(&self);
}

/// `IHostLifetime`: controls when the host starts and when it stops, for
/// example in response to Ctrl+C or a service manager's stop request.
///
/// The host resolves one `dyn IHostLifetime`; register your own singleton to
/// replace the default console lifetime.
pub trait IHostLifetime: Send + Sync + 'static {
    /// `WaitForStartAsync(cancellationToken)`: called at the start of the
    /// host's `StartAsync`, which continues once this completes. Use it to
    /// delay startup until signaled by an external event, and to register
    /// for shutdown signals.
    fn wait_for_start_async(self: Arc<Self>, cancellation_token: CancellationToken) -> HostingFuture<'static>;

    /// `StopAsync(cancellationToken)`: called at the end of the host's
    /// `StopAsync`, once every hosted service has stopped.
    fn stop_async(self: Arc<Self>, cancellation_token: CancellationToken) -> HostingFuture<'static>;

    /// `Dispose()`, for lifetimes that are `IDisposable` in .NET: called when
    /// the host is dropped, after its services were released. Give back what
    /// must not outlast the host here rather than in `Drop`, which waits for
    /// the last reference to the lifetime. Does nothing by default.
    fn dispose(&self) {}
}
