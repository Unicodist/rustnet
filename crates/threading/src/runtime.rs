//! The thread pool tasks and timers run on.
//!
//! .NET always has a thread pool. rustnet uses the Tokio runtime the caller
//! is already running on (`#[tokio::main]`, a `Runtime::block_on`), and
//! otherwise a lazily started, process-wide multi-threaded Tokio runtime, so
//! `Task::run` and `Task::delay` work from plain synchronous code too.

use std::future::Future;
use std::sync::{Arc, OnceLock};
use std::task::{Context, Poll, Wake, Waker};
use std::thread::{self, Thread};
use std::time::{Duration, Instant};
use tokio::runtime::{Builder, Handle, Runtime};
use tokio::task::JoinHandle;

static POOL: OnceLock<Runtime> = OnceLock::new();

fn pool() -> &'static Runtime {
    POOL.get_or_init(|| {
        Builder::new_multi_thread()
            .enable_all()
            .thread_name("rustnet-threadpool")
            .build()
            .expect("failed to start the rustnet thread pool")
    })
}

/// The runtime handle to schedule work and timers on: the caller's Tokio
/// runtime if there is one, else the process-wide pool.
pub(crate) fn handle() -> Handle {
    Handle::try_current().unwrap_or_else(|_| pool().handle().clone())
}

/// Spawns `future` on the current Tokio runtime, or on the process-wide pool.
pub(crate) fn spawn<F>(future: F) -> JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    match Handle::try_current() {
        Ok(handle) => handle.spawn(future),
        Err(_) => pool().spawn(future),
    }
}

/// Runs `f` on the blocking pool of the current runtime, or of the process-wide pool.
pub(crate) fn spawn_blocking<F, R>(f: F) -> JoinHandle<R>
where
    F: FnOnce() -> R + Send + 'static,
    R: Send + 'static,
{
    match Handle::try_current() {
        Ok(handle) => handle.spawn_blocking(f),
        Err(_) => pool().spawn_blocking(f),
    }
}

/// Creates a Tokio `Sleep` registered with the current runtime or the pool,
/// so it can be awaited from any executor.
pub(crate) fn sleep(duration: Duration) -> tokio::time::Sleep {
    let handle = handle();
    let _guard = handle.enter();
    tokio::time::sleep(duration)
}

struct ThreadWaker(Thread);

impl Wake for ThreadWaker {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
    fn wake_by_ref(self: &Arc<Self>) {
        self.0.unpark();
    }
}

thread_local! {
    static THREAD_WAKER: Waker = Waker::from(Arc::new(ThreadWaker(thread::current())));
}

/// Blocks the current thread until `future` completes or `timeout` elapses.
/// Returns `None` on timeout; the future is left as it is and can be polled again.
///
/// On a worker of a multi-threaded Tokio runtime, the worker hands its queued
/// tasks to another thread first (`block_in_place`), so a task spawned just
/// before blocking still runs. Tokio's cooperative budget is lifted while
/// blocking, so a caller that used up its budget cannot spin forever.
pub(crate) fn block_on_timeout<F: Future + Unpin>(future: &mut F, timeout: Option<Duration>) -> Option<F::Output> {
    // Only a task running on a multi-threaded runtime's worker owns a queue
    // that others cannot reach. `try_id` rules out `block_on` threads, where
    // the entered handle may belong to a different runtime than the caller's.
    let on_worker = tokio::task::try_id().is_some()
        && Handle::try_current().is_ok_and(|h| h.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread);
    if on_worker { tokio::task::block_in_place(|| park_until(future, timeout)) } else { park_until(future, timeout) }
}

fn park_until<F: Future + Unpin>(future: &mut F, timeout: Option<Duration>) -> Option<F::Output> {
    let mut future = tokio::task::unconstrained(future);
    let deadline = timeout.map(|t| Instant::now().checked_add(t));
    THREAD_WAKER.with(|waker| {
        let mut cx = Context::from_waker(waker);
        loop {
            if let Poll::Ready(output) = std::pin::Pin::new(&mut future).poll(&mut cx) {
                return Some(output);
            }
            match deadline {
                // A timeout too large to represent never elapses.
                None | Some(None) => thread::park(),
                Some(Some(deadline)) => {
                    let now = Instant::now();
                    if now >= deadline {
                        return None;
                    }
                    thread::park_timeout(deadline - now);
                }
            }
        }
    })
}

/// Blocks the current thread until `future` completes.
pub(crate) fn block_on<F: Future>(future: F) -> F::Output {
    let mut future = std::pin::pin!(future);
    block_on_timeout(&mut future, None).expect("no timeout")
}
