//! # rustnet-threading
//!
//! `System.Threading`, `System.Threading.Tasks` and
//! `System.Threading.Channels` for Rust: hot [`Task`]s
//! you can `.await` or block on, cooperative cancellation, async-aware
//! semaphores and timers.
//!
//! | .NET | rustnet |
//! |---|---|
//! | `Task`, `Task<TResult>`, `TaskStatus` | [`Task`], [`TaskStatus`] |
//! | `ValueTask`, `ValueTask<TResult>` | [`ValueTask`] |
//! | `TaskCompletionSource<TResult>` | [`TaskCompletionSource`] |
//! | `Task.Run`, `Task.Delay`, `Task.WhenAll`, `Task.WhenAny`, `Task.Yield` | [`Task::run`], [`Task::delay`], [`Task::when_all`], [`Task::when_any`], [`Task::yield_`] |
//! | `CancellationTokenSource`, `CancellationToken`, `CancellationTokenRegistration` | [`CancellationTokenSource`], [`CancellationToken`], [`CancellationTokenRegistration`] |
//! | `SemaphoreSlim` | [`SemaphoreSlim`] |
//! | `Timer`, `PeriodicTimer`, `Timeout` | [`Timer`], [`PeriodicTimer`], [`Timeout`] |
//! | `System.Threading.Channels`: `Channel`, `ChannelReader`, `ChannelWriter`, `BoundedChannelOptions` | [`Channel`], [`ChannelReader`], [`ChannelWriter`], [`BoundedChannelOptions`] |
//!
//! ```
//! use rustnet_threading::{CancellationTokenSource, Task};
//! use rustnet_system::Result;
//! use std::time::Duration;
//!
//! async fn download(id: u32) -> Result<String> {
//!     Task::delay(Duration::from_millis(1)).await?;
//!     Ok(format!("file{id}"))
//! }
//!
//! let cts = CancellationTokenSource::with_delay(Duration::from_secs(10))?;
//! let token = cts.token();
//! let files = Task::run(async move {
//!     let downloads = (1..=3).map(|id| Task::run_with_token(download(id), &token));
//!     Task::when_all(downloads).await
//! });
//! assert_eq!(files.result()?, ["file1", "file2", "file3"]);
//! # Ok::<(), rustnet_system::Exception>(())
//! ```
//!
//! ## Where tasks run
//!
//! .NET always has a thread pool. rustnet schedules tasks and timers on the
//! Tokio runtime you are already in (`#[tokio::main]`, `Runtime::block_on`),
//! and otherwise on a lazily started, process-wide multi-threaded Tokio
//! runtime. So rustnet tasks mix freely with Tokio code, and still work from
//! a plain `fn main`. A runtime of your own must have timers enabled
//! (`enable_time` or `enable_all`, as `#[tokio::main]` does).
//!
//! ## Exceptions
//!
//! Awaiting a task yields `rustnet_system::Result<T>`. An
//! `OperationCanceledException` (or `TaskCanceledException`) cancels the task,
//! any other exception faults it, and a panic in the body faults it too
//! instead of taking down a pool thread.
//!
//! ## Overloads
//!
//! .NET overloads that add a `CancellationToken` or timeout get a suffix:
//! `Task.Delay(d, token)` is [`Task::delay_with_token`],
//! `semaphore.WaitAsync(timeout)` is [`SemaphoreSlim::wait_async_with_timeout`].
//! Time spans accept either a [`TimeSpan`](rustnet_system::TimeSpan) or a
//! `std::time::Duration`.

#![warn(missing_docs)]

mod cancellation;
mod channels;
mod race;
mod runtime;
mod semaphore;
mod task;
mod timeout;
mod timer;
mod value_task;
mod waiters;

pub use cancellation::{CancellationToken, CancellationTokenRegistration, CancellationTokenSource, WhenCanceled};
pub use channels::{
    BoundedChannelFullMode, BoundedChannelOptions, Channel, ChannelReader, ChannelWriter, ReadAllAsync, ReadAsync,
    UnboundedChannelOptions, WaitToReadAsync, WaitToWriteAsync, WriteAsync,
};
pub use semaphore::{SemaphoreSlim, SemaphoreWaitAsync};
pub use task::{Task, TaskCompletionSource, TaskStatus, WhenAny, YieldAwaitable};
pub use timeout::Timeout;
pub use timer::{PeriodicTimer, Timer};
pub use value_task::ValueTask;
