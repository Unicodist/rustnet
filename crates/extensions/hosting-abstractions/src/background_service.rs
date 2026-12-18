//! `BackgroundService`.

use crate::{HostingFuture, IHostedService};
use rustnet_system::{Exception, ExceptionKind, Result};
use rustnet_threading::{CancellationToken, CancellationTokenSource, Task};
use std::fmt;
use std::future::{Future, poll_fn};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::pin::{Pin, pin};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::task::{Context, Poll};

/// `BackgroundService`: a hosted service that runs one long-running
/// operation, [`execute_async`](Self::execute_async), from the moment the
/// host starts it until the host stops it.
///
/// In C# a worker derives from the `BackgroundService` base class. In Rust,
/// a worker embeds the base class's state, a [`BackgroundServiceBase`], and
/// implements this trait; the [`IHostedService`] implementation comes with it:
///
/// ```
/// use rustnet_extensions_dependency_injection_abstractions::*;
/// use rustnet_extensions_hosting_abstractions::*;
/// use rustnet_threading::{CancellationToken, PeriodicTimer};
/// use std::sync::Arc;
/// use std::sync::atomic::{AtomicU32, Ordering};
/// use std::time::Duration;
///
/// #[derive(Injectable)]
/// struct Heartbeat {
///     #[inject(default)]
///     beats: AtomicU32,
///     #[inject(default)]
///     base: BackgroundServiceBase,
/// }
///
/// impl BackgroundService for Heartbeat {
///     fn base(&self) -> &BackgroundServiceBase {
///         &self.base
///     }
///
///     async fn execute_async(self: Arc<Self>, stopping_token: CancellationToken) -> rustnet_system::Result<()> {
///         let mut timer = PeriodicTimer::new(Duration::from_millis(10))?;
///         while timer.wait_for_next_tick_async_with_token(&stopping_token).await? {
///             self.beats.fetch_add(1, Ordering::Relaxed);
///         }
///         Ok(())
///     }
/// }
///
/// let mut services = ServiceCollection::new();
/// services.add_hosted_service::<Heartbeat>();
/// ```
///
/// ## Behaviour (.NET 10)
///
/// - `StartAsync` runs **all** of `execute_async` on the thread pool, as
///   .NET 10 does, so a worker that blocks before its first `.await` cannot
///   hold up the host's startup. `StartAsync` itself completes immediately.
/// - `stopping_token` is canceled when the host stops the service (and if
///   the start token is canceled). Return promptly once it is, typically by
///   passing it to every await, which then yields `OperationCanceledException`.
/// - `StopAsync` cancels `stopping_token` and waits for `execute_async` to
///   finish, or until the stop token is canceled (the host's shutdown
///   timeout). It never fails: the outcome of `execute_async` is reported by
///   [`BackgroundServiceBase::execute_task`], which the host watches.
/// - If `execute_async` fails (or panics) while the host is running, the
///   host reacts according to `HostOptions::background_service_exception_behavior`:
///   by default it stops the application, and `run` returns the exception.
pub trait BackgroundService: Send + Sync + 'static {
    /// The embedded base-class state. Return the [`BackgroundServiceBase`]
    /// field of `self`.
    fn base(&self) -> &BackgroundServiceBase;

    /// `ExecuteAsync(stoppingToken)`: the long-running operation. Write it as
    /// an `async fn`. The returned future runs on the thread pool, so it must
    /// be `Send`.
    fn execute_async(
        self: Arc<Self>,
        stopping_token: CancellationToken,
    ) -> impl Future<Output = Result<()>> + Send + 'static;
}

impl<T: BackgroundService> IHostedService for T {
    /// `BackgroundService.StartAsync`: starts `execute_async` on the thread
    /// pool and completes immediately.
    fn start_async(self: Arc<Self>, cancellation_token: CancellationToken) -> HostingFuture<'static> {
        Box::pin(async move {
            let service = self.clone();
            self.base().start(&cancellation_token, move |stopping_token| service.execute_async(stopping_token));
            Ok(())
        })
    }

    /// `BackgroundService.StopAsync`: cancels the stopping token and waits
    /// for `execute_async` to finish or `cancellation_token` to be canceled.
    fn stop_async(self: Arc<Self>, cancellation_token: CancellationToken) -> HostingFuture<'static> {
        self.base().stop(cancellation_token)
    }

    fn as_background_service(&self) -> Option<&BackgroundServiceBase> {
        Some(self.base())
    }
}

/// Polls a future, turning a panic into an exception.
struct CatchUnwind<F> {
    future: F,
}

impl<F: Future<Output = Result<()>> + Unpin> Future for CatchUnwind<F> {
    type Output = Result<()>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<()>> {
        // After a panic this returns `Ready` and is never polled again.
        catch_unwind(AssertUnwindSafe(|| Pin::new(&mut self.future).poll(cx))).unwrap_or_else(|payload| {
            let message = payload
                .downcast_ref::<&str>()
                .copied()
                .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
                .unwrap_or("Box<dyn Any>");
            Poll::Ready(Err(Exception::new(format!("The task panicked: {message}"))))
        })
    }
}

/// One run of `execute_async`, shared by the service, the host's monitor and
/// every task returned by `execute_task`.
struct Execution {
    stopping: CancellationTokenSource,
    /// Canceled once `outcome` is set: a completion signal with many waiters.
    done: CancellationTokenSource,
    outcome: OnceLock<Result<()>>,
}

impl Execution {
    fn task(self: &Arc<Self>) -> Task<()> {
        if let Some(outcome) = self.outcome.get() {
            return match outcome {
                Ok(()) => Task::completed_task(),
                Err(e) if e.is(&ExceptionKind::OperationCanceledException) => Task::from_canceled(),
                Err(e) => Task::from_exception(e.clone()),
            };
        }
        let execution = self.clone();
        Task::run(async move {
            execution.done.token().when_canceled().await;
            execution.outcome.get().cloned().expect("the outcome is set before completion is signaled")
        })
    }
}

/// The state of the `BackgroundService` base class: the running
/// `ExecuteTask` and its stopping token. Embed one in each
/// [`BackgroundService`] (with `#[inject(default)]` when deriving
/// `Injectable`) and return it from [`BackgroundService::base`].
#[derive(Default)]
pub struct BackgroundServiceBase {
    execution: Mutex<Option<Arc<Execution>>>,
}

impl BackgroundServiceBase {
    /// A base for a service that has not started.
    pub fn new() -> Self {
        Self::default()
    }

    fn execution(&self) -> MutexGuard<'_, Option<Arc<Execution>>> {
        self.execution.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `ExecuteTask`: a task that completes when `execute_async` does, with
    /// its outcome, or `None` before the service has started. Each call
    /// returns a new task observing the same run.
    ///
    /// The task is canceled if `execute_async` returned an
    /// `OperationCanceledException`, and faulted if it returned another
    /// exception or panicked.
    pub fn execute_task(&self) -> Option<Task<()>> {
        self.execution().as_ref().map(Execution::task)
    }

    /// `Dispose()`: cancels the stopping token, so a running `execute_async`
    /// winds down. The host calls it when it is dropped.
    pub fn dispose(&self) {
        let execution = self.execution().clone();
        if let Some(execution) = execution {
            execution.stopping.cancel();
        }
    }

    fn start<F, Fut>(&self, cancellation_token: &CancellationToken, execute: F)
    where
        F: FnOnce(CancellationToken) -> Fut + Send + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        let stopping = CancellationTokenSource::create_linked_token_source([cancellation_token]);
        let stopping_token = stopping.token();
        let execution: Arc<Execution> =
            Arc::new(Execution { stopping, done: CancellationTokenSource::new(), outcome: OnceLock::new() });
        *self.execution() = Some(execution.clone());

        // `Task.Run(() => ExecuteAsync(stoppingToken), stoppingToken)`: the
        // whole body, including any code before its first await, runs on the
        // pool, and a panic becomes a failure. Recording the outcome in the
        // same task saves a thread hop per stop.
        drop(Task::run(async move {
            let outcome = if stopping_token.is_cancellation_requested() {
                Err(Exception::task_canceled())
            } else {
                CatchUnwind { future: pin!(async move { execute(stopping_token).await }) }.await
            };
            let _ = execution.outcome.set(outcome);
            execution.done.cancel();
            Ok(())
        }));
    }

    fn stop(&self, cancellation_token: CancellationToken) -> HostingFuture<'static> {
        let execution = self.execution().clone();
        Box::pin(async move {
            // Stop called without start.
            let Some(execution) = execution else { return Ok(()) };
            execution.stopping.cancel();
            // Wait until the task completes or the stop token triggers, and
            // swallow the outcome (`ConfigureAwaitOptions.SuppressThrowing`).
            let mut done = pin!(execution.done.token().when_canceled());
            let mut stop = pin!(cancellation_token.when_canceled());
            poll_fn(|cx| {
                if done.as_mut().poll(cx).is_ready() || stop.as_mut().poll(cx).is_ready() {
                    Poll::Ready(())
                } else {
                    Poll::Pending
                }
            })
            .await;
            Ok(())
        })
    }
}

impl Drop for BackgroundServiceBase {
    fn drop(&mut self) {
        self.dispose();
    }
}

impl fmt::Debug for BackgroundServiceBase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let execution = self.execution().clone();
        f.debug_struct("BackgroundServiceBase")
            .field("started", &execution.is_some())
            .field("completed", &execution.is_some_and(|e| e.outcome.get().is_some()))
            .finish()
    }
}
