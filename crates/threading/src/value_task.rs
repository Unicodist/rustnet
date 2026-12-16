//! `ValueTask` and `ValueTask<TResult>`.

use crate::task::{Task, TaskStatus};
use rustnet_system::{Exception, Result};
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};

/// `System.Threading.Tasks.ValueTask<TResult>`; `ValueTask` is `ValueTask<()>`.
///
/// In .NET, `ValueTask` avoids allocating a `Task` when a method usually
/// completes synchronously. A rustnet [`Task`] that is already complete
/// ([`Task::from_result`]) never allocates either, so `ValueTask` is a thin
/// wrapper kept for API fidelity: return it from methods whose .NET
/// counterpart returns `ValueTask`, and await it the same way.
///
/// ```
/// use rustnet_threading::{Task, ValueTask};
/// use std::collections::HashMap;
///
/// fn get(cache: &HashMap<u32, String>, id: u32) -> ValueTask<String> {
///     match cache.get(&id) {
///         Some(hit) => ValueTask::from_result(hit.clone()),
///         None => ValueTask::from_task(Task::run(async move { Ok(format!("loaded {id}")) })),
///     }
/// }
///
/// let cache = HashMap::from([(1, "cached".to_string())]);
/// let hit = get(&cache, 1);
/// assert!(hit.is_completed_successfully());
/// assert_eq!(hit.as_task().result().unwrap(), "cached");
/// assert_eq!(get(&cache, 2).as_task().result().unwrap(), "loaded 2");
/// ```
#[must_use = "a ValueTask keeps running when dropped, but its result and exception are lost"]
pub struct ValueTask<T = ()>(Task<T>);

impl<T> ValueTask<T> {
    /// `new ValueTask<TResult>(result)` / `ValueTask.FromResult(result)`
    pub fn from_result(value: T) -> Self {
        Self(Task::from_result(value))
    }

    /// `new ValueTask<TResult>(task)`
    pub fn from_task(task: Task<T>) -> Self {
        Self(task)
    }

    /// `ValueTask.FromException(exception)`
    pub fn from_exception(exception: Exception) -> Self {
        Self(Task::from_exception(exception))
    }

    /// `ValueTask.FromCanceled(token)`
    pub fn from_canceled() -> Self {
        Self(Task::from_canceled())
    }

    /// `AsTask()`
    pub fn as_task(self) -> Task<T> {
        self.0
    }

    /// The status of the underlying operation.
    pub fn status(&self) -> TaskStatus {
        self.0.status()
    }

    /// `IsCompleted`
    pub fn is_completed(&self) -> bool {
        self.0.is_completed()
    }

    /// `IsCompletedSuccessfully`
    pub fn is_completed_successfully(&self) -> bool {
        self.0.is_completed_successfully()
    }

    /// `IsFaulted`
    pub fn is_faulted(&self) -> bool {
        self.0.is_faulted()
    }

    /// `IsCanceled`
    pub fn is_canceled(&self) -> bool {
        self.0.is_canceled()
    }

    /// The `Result` property: blocks until the operation completes. See
    /// [`Task::wait`] about blocking.
    pub fn result(self) -> Result<T> {
        self.0.result()
    }
}

impl ValueTask<()> {
    /// `ValueTask.CompletedTask`
    pub fn completed_task() -> Self {
        Self(Task::completed_task())
    }
}

impl<T> Future for ValueTask<T> {
    type Output = Result<T>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<T>> {
        Pin::new(&mut self.get_mut().0).poll(cx)
    }
}

impl<T> From<Task<T>> for ValueTask<T> {
    fn from(task: Task<T>) -> Self {
        Self(task)
    }
}

impl<T> From<ValueTask<T>> for Task<T> {
    fn from(value: ValueTask<T>) -> Self {
        value.0
    }
}

impl<T> fmt::Debug for ValueTask<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ValueTask").field("status", &self.status()).finish()
    }
}
