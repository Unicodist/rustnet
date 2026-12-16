//! `Task`, `Task<TResult>`, `TaskStatus` and `TaskCompletionSource<TResult>`.

use crate::cancellation::{CancellationToken, WhenCanceled};
use crate::runtime;
use crate::timeout::to_timeout;
use atomic_waker::AtomicWaker;
use pin_project_lite::pin_project;
use rustnet_system::{Exception, ExceptionKind, Result, TimeSpan};
use std::any::Any;
use std::cell::UnsafeCell;
use std::fmt;
use std::future::Future;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::task::{Context, Poll, Waker, ready};
use tokio::task::JoinHandle;
use tokio::time::Sleep;

/// `System.Threading.Tasks.TaskStatus`: the lifecycle stage of a [`Task`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum TaskStatus {
    /// `Created`: initialized but not yet scheduled. rustnet tasks are
    /// always started, so this is never reported.
    Created = 0,
    /// `WaitingForActivation`: waiting for something else to complete it
    /// (a timer, other tasks, a [`TaskCompletionSource`]).
    WaitingForActivation = 1,
    /// `WaitingToRun`: scheduled on the thread pool but not started yet.
    WaitingToRun = 2,
    /// `Running`: executing.
    Running = 3,
    /// `WaitingForChildrenToComplete`: not used by rustnet.
    WaitingForChildrenToComplete = 4,
    /// `RanToCompletion`: completed successfully.
    RanToCompletion = 5,
    /// `Canceled`: completed by cancellation.
    Canceled = 6,
    /// `Faulted`: completed with an exception.
    Faulted = 7,
}

impl TaskStatus {
    fn from_u8(value: u8) -> Self {
        match value {
            0 => Self::Created,
            1 => Self::WaitingForActivation,
            2 => Self::WaitingToRun,
            3 => Self::Running,
            4 => Self::WaitingForChildrenToComplete,
            5 => Self::RanToCompletion,
            6 => Self::Canceled,
            _ => Self::Faulted,
        }
    }

    /// Whether this is one of the three final states.
    pub fn is_completed(self) -> bool {
        matches!(self, Self::RanToCompletion | Self::Canceled | Self::Faulted)
    }

    /// The final status for the outcome of an async body: an
    /// `OperationCanceledException` (or a derived kind) cancels the task, any
    /// other exception faults it.
    fn of<T>(result: &Result<T>) -> Self {
        match result {
            Ok(_) => Self::RanToCompletion,
            Err(e) if e.is(&ExceptionKind::OperationCanceledException) => Self::Canceled,
            Err(_) => Self::Faulted,
        }
    }
}

fn panic_to_exception(payload: Box<dyn Any + Send>) -> Exception {
    let message = payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("Box<dyn Any>");
    Exception::new(format!("The task panicked: {message}"))
}

fn already_completed() -> Exception {
    Exception::invalid_operation(
        "An attempt was made to transition a task to a final state when it had already completed.",
    )
}

// ---------------------------------------------------------------------------
// Promise: the shared completion cell behind `TaskCompletionSource`.
// ---------------------------------------------------------------------------

const PENDING: u8 = 0;
const COMPLETING: u8 = 1;
const COMPLETE: u8 = 2;

pub(crate) struct Promise<T> {
    state: AtomicU8,
    status: AtomicU8,
    result: UnsafeCell<Option<Result<T>>>,
    waker: AtomicWaker,
    task_taken: AtomicBool,
}

// SAFETY: `result` is written exactly once, by the thread that wins the
// PENDING -> COMPLETING transition, before `state` is published as COMPLETE
// with `Release`. It is read only by the single `Task` that owns the
// consuming side, after observing COMPLETE with `Acquire`. So the cell is
// never accessed concurrently, and `T` only moves between threads (`Send`).
unsafe impl<T: Send> Send for Promise<T> {}
// SAFETY: see above; shared references never touch `result` concurrently.
unsafe impl<T: Send> Sync for Promise<T> {}

impl<T> Promise<T> {
    fn new() -> Self {
        Self {
            state: AtomicU8::new(PENDING),
            status: AtomicU8::new(TaskStatus::WaitingForActivation as u8),
            result: UnsafeCell::new(None),
            waker: AtomicWaker::new(),
            task_taken: AtomicBool::new(false),
        }
    }

    fn try_complete(&self, result: Result<T>, status: TaskStatus) -> bool {
        if self.state.compare_exchange(PENDING, COMPLETING, Ordering::AcqRel, Ordering::Acquire).is_err() {
            return false;
        }
        // SAFETY: winning the CAS makes this thread the only writer, and no
        // reader looks at the cell before `state` becomes COMPLETE.
        unsafe { *self.result.get() = Some(result) };
        self.status.store(status as u8, Ordering::Release);
        self.state.store(COMPLETE, Ordering::Release);
        self.waker.wake();
        true
    }

    /// The final status once complete; until then, the initial one. Derived
    /// from `state` so it never runs ahead of `poll_ready`.
    fn status(&self) -> TaskStatus {
        if self.is_complete() {
            TaskStatus::from_u8(self.status.load(Ordering::Acquire))
        } else {
            TaskStatus::WaitingForActivation
        }
    }

    fn is_complete(&self) -> bool {
        self.state.load(Ordering::Acquire) == COMPLETE
    }

    fn poll_ready(&self, cx: &mut Context<'_>) -> Poll<()> {
        if self.is_complete() {
            return Poll::Ready(());
        }
        self.waker.register(cx.waker());
        if self.is_complete() { Poll::Ready(()) } else { Poll::Pending }
    }

    /// Moves the result out.
    ///
    /// # Safety
    ///
    /// Only the single consuming `Task` may call this, once, after
    /// [`is_complete`](Self::is_complete) returned `true`.
    unsafe fn take(&self) -> Result<T> {
        // SAFETY: guaranteed by the caller; see the `Send`/`Sync` impls.
        unsafe { (*self.result.get()).take().expect("promise result taken once") }
    }
}

/// The status of work spawned by `Task::run`, shared with the pool thread
/// running it. The result itself travels through Tokio's `JoinHandle`.
struct SpawnState {
    status: AtomicU8,
}

impl SpawnState {
    fn new() -> Arc<Self> {
        Arc::new(Self { status: AtomicU8::new(TaskStatus::WaitingToRun as u8) })
    }

    fn set(&self, status: TaskStatus) {
        self.status.store(status as u8, Ordering::Release);
    }

    fn get(&self) -> TaskStatus {
        TaskStatus::from_u8(self.status.load(Ordering::Acquire))
    }
}

/// Records the status of a finished body, turning a panic into an exception.
fn finish<T>(state: &SpawnState, outcome: std::thread::Result<Result<T>>) -> Result<T> {
    let result = outcome.unwrap_or_else(|panic| Err(panic_to_exception(panic)));
    state.set(TaskStatus::of(&result));
    result
}

pin_project! {
    /// Drives the body of `Task::run`, catching panics.
    struct RunFuture<F> {
        #[pin]
        future: F,
        state: Arc<SpawnState>,
        started: bool,
    }
}

impl<F, T> Future for RunFuture<F>
where
    F: Future<Output = Result<T>>,
{
    type Output = Result<T>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<T>> {
        let this = self.project();
        if !*this.started {
            *this.started = true;
            this.state.set(TaskStatus::Running);
        }
        let future = this.future;
        let outcome = match catch_unwind(AssertUnwindSafe(|| future.poll(cx))) {
            Ok(Poll::Pending) => return Poll::Pending,
            Ok(Poll::Ready(result)) => Ok(result),
            Err(panic) => Err(panic),
        };
        Poll::Ready(finish(this.state, outcome))
    }
}

// ---------------------------------------------------------------------------
// Composite task sources: delays, WhenAll, WaitAsync.
// ---------------------------------------------------------------------------

/// The state machine behind a task that is completed by polling, not by a producer.
///
/// `status` must agree with `poll_ready`: once it reports a final status,
/// `poll_ready` returns `Ready` without registering the waker.
pub(crate) trait TaskSource<T>: Send {
    fn poll_ready(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()>;
    fn status(&self) -> TaskStatus;
    /// Called once, after `poll_ready` returned `Ready`.
    fn take_result(self: Pin<&mut Self>) -> (TaskStatus, Result<T>);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Completed,
    Canceled,
    TimedOut,
}

pin_project! {
    struct DelaySource {
        #[pin]
        sleep: Option<Sleep>,
        cancel: Option<WhenCanceled>,
        outcome: Option<Outcome>,
    }
}

impl TaskSource<()> for DelaySource {
    fn poll_ready(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let this = self.project();
        if this.outcome.is_some() {
            return Poll::Ready(());
        }
        if let Some(cancel) = this.cancel {
            if Pin::new(cancel).poll(cx).is_ready() {
                *this.outcome = Some(Outcome::Canceled);
                return Poll::Ready(());
            }
        }
        if let Some(sleep) = this.sleep.as_pin_mut() {
            if sleep.poll(cx).is_ready() {
                *this.outcome = Some(Outcome::Completed);
                return Poll::Ready(());
            }
        }
        Poll::Pending
    }

    fn status(&self) -> TaskStatus {
        match self.outcome {
            Some(Outcome::Completed) => TaskStatus::RanToCompletion,
            Some(_) => TaskStatus::Canceled,
            None if self.cancel.as_ref().is_some_and(WhenCanceled::is_canceled) => TaskStatus::Canceled,
            None if self.sleep.as_ref().is_some_and(Sleep::is_elapsed) => TaskStatus::RanToCompletion,
            None => TaskStatus::WaitingForActivation,
        }
    }

    fn take_result(self: Pin<&mut Self>) -> (TaskStatus, Result<()>) {
        match self.outcome {
            Some(Outcome::Completed) => (TaskStatus::RanToCompletion, Ok(())),
            _ => (TaskStatus::Canceled, Err(Exception::task_canceled())),
        }
    }
}

struct WhenAllSource<T> {
    tasks: Vec<Task<T>>,
    next: usize,
}

impl<T: Send> TaskSource<Vec<T>> for WhenAllSource<T> {
    fn poll_ready(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let this = self.get_mut();
        // Every task must finish, so wait on them in order: each wake-up
        // only re-polls the first unfinished one, which keeps this O(n) overall.
        while let Some(task) = this.tasks.get_mut(this.next) {
            ready!(task.poll_ready(cx));
            this.next += 1;
        }
        Poll::Ready(())
    }

    fn status(&self) -> TaskStatus {
        let mut status = TaskStatus::RanToCompletion;
        for task in &self.tasks {
            match task.status() {
                TaskStatus::Faulted => status = TaskStatus::Faulted,
                TaskStatus::Canceled if status != TaskStatus::Faulted => status = TaskStatus::Canceled,
                s if !s.is_completed() => return TaskStatus::WaitingForActivation,
                _ => {}
            }
        }
        status
    }

    fn take_result(self: Pin<&mut Self>) -> (TaskStatus, Result<Vec<T>>) {
        let this = self.get_mut();
        let mut values = Vec::with_capacity(this.tasks.len());
        let mut fault = None;
        let mut canceled = false;
        for task in this.tasks.drain(..) {
            let (status, result) = task.into_done();
            match result {
                Ok(v) => values.push(v),
                Err(_) if status == TaskStatus::Canceled => canceled = true,
                Err(e) => {
                    fault.get_or_insert(e);
                }
            }
        }
        match fault {
            Some(e) => (TaskStatus::Faulted, Err(e)),
            None if canceled => (TaskStatus::Canceled, Err(Exception::task_canceled())),
            None => (TaskStatus::RanToCompletion, Ok(values)),
        }
    }
}

pin_project! {
    struct WaitAsyncSource<T> {
        task: Task<T>,
        #[pin]
        sleep: Option<Sleep>,
        cancel: Option<WhenCanceled>,
        outcome: Option<Outcome>,
    }
}

impl<T: Send> TaskSource<T> for WaitAsyncSource<T> {
    fn poll_ready(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let this = self.project();
        if this.outcome.is_some() {
            return Poll::Ready(());
        }
        if this.task.poll_ready(cx).is_ready() {
            *this.outcome = Some(Outcome::Completed);
        } else if this.cancel.as_mut().is_some_and(|c| Pin::new(c).poll(cx).is_ready()) {
            *this.outcome = Some(Outcome::Canceled);
        } else if this.sleep.as_pin_mut().is_some_and(|s| s.poll(cx).is_ready()) {
            *this.outcome = Some(Outcome::TimedOut);
        } else {
            return Poll::Pending;
        }
        Poll::Ready(())
    }

    fn status(&self) -> TaskStatus {
        match self.outcome {
            Some(Outcome::Completed) => self.task.status(),
            Some(Outcome::Canceled) => TaskStatus::Canceled,
            Some(Outcome::TimedOut) => TaskStatus::Faulted,
            None => {
                let inner = self.task.status();
                if inner.is_completed() {
                    inner
                } else if self.cancel.as_ref().is_some_and(WhenCanceled::is_canceled) {
                    TaskStatus::Canceled
                } else if self.sleep.as_ref().is_some_and(Sleep::is_elapsed) {
                    TaskStatus::Faulted
                } else {
                    TaskStatus::WaitingForActivation
                }
            }
        }
    }

    fn take_result(self: Pin<&mut Self>) -> (TaskStatus, Result<T>) {
        let this = self.project();
        match this.outcome {
            Some(Outcome::Completed) => this.task.take_done(),
            Some(Outcome::Canceled) => (TaskStatus::Canceled, Err(Exception::task_canceled())),
            _ => (TaskStatus::Faulted, Err(Exception::timeout())),
        }
    }
}

// ---------------------------------------------------------------------------
// Task
// ---------------------------------------------------------------------------

enum Repr<T> {
    /// Completed; `result` is `None` once it has been moved out.
    Done {
        status: TaskStatus,
        result: Option<Result<T>>,
    },
    Promise(Arc<Promise<T>>),
    /// Work on the thread pool (`Task::run`, `Task::run_blocking`).
    Spawned(JoinHandle<Result<T>>, Arc<SpawnState>),
    Source(Pin<Box<dyn TaskSource<T>>>),
}

/// `System.Threading.Tasks.Task<TResult>`; `Task` (no result) is `Task<()>`.
///
/// A task is *hot*: the work behind it is already running (on the current
/// Tokio runtime, or rustnet's thread pool) whether or not anyone awaits it.
/// `.await` it from async code, or block on it with [`result`](Self::result)
/// / [`wait`](Self::wait) from synchronous code.
///
/// Like an `async` method in C#, a task either produces a value or "throws":
/// awaiting yields `Result<T>`, and an exception whose kind is (or derives
/// from) `OperationCanceledException` makes the task [`Canceled`](TaskStatus::Canceled)
/// instead of [`Faulted`](TaskStatus::Faulted). A panic in the task body
/// faults the task rather than tearing down the thread pool.
///
/// A `Task` has a single owner: awaiting it moves the result out.
///
/// ```
/// use rustnet_threading::Task;
///
/// async fn fetch_price(sku: &str) -> rustnet_system::Result<u32> {
///     Task::delay(std::time::Duration::from_millis(1)).await?;
///     Ok(sku.len() as u32 * 100)
/// }
///
/// let total = Task::run(async {
///     let prices = Task::when_all([
///         Task::run(fetch_price("apple")),
///         Task::run(fetch_price("kiwi")),
///     ])
///     .await?;
///     Ok(prices.iter().sum::<u32>())
/// });
/// assert_eq!(total.result().unwrap(), 900);
/// ```
#[must_use = "a task keeps running when dropped, but its result and exception are lost"]
pub struct Task<T = ()> {
    repr: Repr<T>,
}

impl<T> Task<T> {
    fn done(status: TaskStatus, result: Result<T>) -> Self {
        Self { repr: Repr::Done { status, result: Some(result) } }
    }

    pub(crate) fn from_source(source: impl TaskSource<T> + 'static) -> Self {
        Self { repr: Repr::Source(Box::pin(source)) }
    }

    /// `Task.FromResult(value)`: a task that has already completed with `value`.
    pub fn from_result(value: T) -> Self {
        Self::done(TaskStatus::RanToCompletion, Ok(value))
    }

    /// `Task.FromException(exception)`: a faulted task.
    pub fn from_exception(exception: Exception) -> Self {
        Self::done(TaskStatus::Faulted, Err(exception))
    }

    /// `Task.FromCanceled(token)`: a canceled task; awaiting it yields a
    /// `TaskCanceledException`.
    pub fn from_canceled() -> Self {
        Self::done(TaskStatus::Canceled, Err(Exception::task_canceled()))
    }

    /// The `Status` property.
    pub fn status(&self) -> TaskStatus {
        match &self.repr {
            Repr::Done { status, .. } => *status,
            Repr::Promise(p) => p.status(),
            // The body records its final status just before the JoinHandle
            // completes; report it only once polling would see it too.
            Repr::Spawned(handle, state) => match state.get() {
                s if s.is_completed() && !handle.is_finished() => TaskStatus::Running,
                s => s,
            },
            Repr::Source(s) => s.status(),
        }
    }

    /// `IsCompleted`: whether the task reached a final state (successfully,
    /// faulted or canceled).
    pub fn is_completed(&self) -> bool {
        self.status().is_completed()
    }

    /// `IsCompletedSuccessfully`
    pub fn is_completed_successfully(&self) -> bool {
        self.status() == TaskStatus::RanToCompletion
    }

    /// `IsFaulted`
    pub fn is_faulted(&self) -> bool {
        self.status() == TaskStatus::Faulted
    }

    /// `IsCanceled`
    pub fn is_canceled(&self) -> bool {
        self.status() == TaskStatus::Canceled
    }

    /// Polls for completion without taking the result. Once ready, the
    /// result is stored inline and the producer side is released.
    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        let (status, result) = match &mut self.repr {
            Repr::Done { .. } => return Poll::Ready(()),
            Repr::Promise(p) => {
                ready!(p.poll_ready(cx));
                // SAFETY: this task is the promise's only consumer and it is complete.
                (p.status(), unsafe { p.take() })
            }
            Repr::Spawned(handle, state) => {
                let result = ready!(Pin::new(handle).poll(cx)).unwrap_or_else(|join_error| {
                    if join_error.is_panic() {
                        // Panics in the body are caught; this one came from dropping it.
                        state.set(TaskStatus::Faulted);
                        Err(panic_to_exception(join_error.into_panic()))
                    } else {
                        // The pool dropped the work unfinished: its runtime shut down.
                        state.set(TaskStatus::Canceled);
                        Err(Exception::task_canceled())
                    }
                });
                (state.get(), result)
            }
            Repr::Source(s) => {
                ready!(s.as_mut().poll_ready(cx));
                s.as_mut().take_result()
            }
        };
        self.repr = Repr::Done { status, result: Some(result) };
        Poll::Ready(())
    }

    /// Stores the result inline if the task has completed, without
    /// registering for a wake-up.
    fn try_complete_now(&mut self) -> bool {
        if !self.is_completed() {
            return false;
        }
        // A final status guarantees readiness without touching the waker.
        // `unconstrained` keeps Tokio's cooperative budget from reporting a
        // spurious `Pending` for a finished `JoinHandle`.
        let mut cx = Context::from_waker(Waker::noop());
        let mut completion = std::pin::pin!(tokio::task::unconstrained(Completion(self)));
        completion.as_mut().poll(&mut cx).is_ready()
    }

    /// Takes the result of a task that has been polled to completion.
    fn take_done(&mut self) -> (TaskStatus, Result<T>) {
        match &mut self.repr {
            Repr::Done { status, result } => (*status, result.take().expect(RESULT_TAKEN)),
            _ => unreachable!("take_done on an unfinished task"),
        }
    }

    fn into_done(mut self) -> (TaskStatus, Result<T>) {
        self.take_done()
    }

    /// The `Exception` property: the exception of a faulted or canceled
    /// task, `None` while it runs or after it succeeded. Never blocks.
    pub fn exception(&mut self) -> Option<&Exception> {
        self.try_complete_now();
        match &self.repr {
            Repr::Done { result: Some(Err(e)), .. } => Some(e),
            _ => None,
        }
    }

    /// `Wait()`: blocks the calling thread until the task completes, then
    /// returns its exception, if any. The result stays in the task; take it
    /// with `.await` or [`result`](Self::result).
    ///
    /// Like sync-over-async in .NET, blocking a thread the task itself needs
    /// (for example, the only thread of a current-thread Tokio runtime)
    /// deadlocks. Prefer `.await` in async code.
    pub fn wait(&mut self) -> Result<()> {
        runtime::block_on(Completion(self));
        self.completed_exception()
    }

    /// `Wait(timeout)`: blocks until the task completes or `timeout`
    /// elapses. Returns `Ok(false)` on timeout, `Ok(true)` if the task
    /// succeeded, and the task's exception if it faulted or was canceled.
    pub fn wait_with_timeout(&mut self, timeout: impl Into<TimeSpan>) -> Result<bool> {
        let timeout = to_timeout(timeout.into(), "timeout")?;
        if runtime::block_on_timeout(&mut Completion(self), timeout).is_none() {
            return Ok(false);
        }
        self.completed_exception().map(|()| true)
    }

    fn completed_exception(&self) -> Result<()> {
        match &self.repr {
            Repr::Done { result: Some(Err(e)), .. } => Err(e.clone()),
            Repr::Done { result: None, .. } => panic!("{RESULT_TAKEN}"),
            _ => Ok(()),
        }
    }

    /// The `Result` property: blocks until the task completes and returns
    /// its value or exception. See [`wait`](Self::wait) about blocking.
    pub fn result(self) -> Result<T> {
        runtime::block_on(self)
    }

    /// `Task.WaitAll(tasks)`: blocks until every task completes. Returns the
    /// first exception (in slice order) of a faulted or canceled task.
    pub fn wait_all(tasks: &mut [Task<T>]) -> Result<()> {
        for task in tasks.iter_mut() {
            runtime::block_on(Completion(task));
        }
        tasks.iter().try_for_each(Task::completed_exception)
    }

    /// `Task.WaitAny(tasks)`: blocks until any task completes and returns its
    /// index. Fails with `ArgumentException` if `tasks` is empty.
    pub fn wait_any(tasks: &mut [Task<T>]) -> Result<usize> {
        runtime::block_on(Task::when_any(tasks))
    }

    /// `Task.WhenAny(tasks)`: completes when any of the tasks completes, with
    /// the index of that task. The tasks stay in the slice, so the finished
    /// one can still be awaited for its result:
    ///
    /// ```
    /// use rustnet_threading::Task;
    /// use std::time::Duration;
    ///
    /// # Task::run(async {
    /// let mut tasks = vec![
    ///     Task::run(async { Task::delay(Duration::from_secs(30)).await?; Ok("slow") }),
    ///     Task::run(async { Ok("fast") }),
    /// ];
    /// let first = Task::when_any(&mut tasks).await?;
    /// assert_eq!(tasks.swap_remove(first).await?, "fast");
    /// # Ok(()) }).result().unwrap();
    /// ```
    ///
    /// Fails with `ArgumentException` if `tasks` is empty.
    pub fn when_any(tasks: &mut [Task<T>]) -> WhenAny<'_, T> {
        WhenAny { tasks }
    }
}

impl<T: Send + 'static> Task<T> {
    /// `Task.Run(async () => ...)`: starts `future` on the thread pool (the
    /// current Tokio runtime, or rustnet's own) and returns a task for its
    /// result.
    pub fn run<F>(future: F) -> Self
    where
        F: Future<Output = Result<T>> + Send + 'static,
    {
        let state = SpawnState::new();
        let handle = runtime::spawn(RunFuture { future, state: state.clone(), started: false });
        Self { repr: Repr::Spawned(handle, state) }
    }

    /// `Task.Run(func, cancellationToken)`: like [`run`](Self::run), but if
    /// `token` is canceled before the work starts, the task is canceled
    /// without running it. Pass the token into the body to stop it later.
    pub fn run_with_token<F>(future: F, token: &CancellationToken) -> Self
    where
        F: Future<Output = Result<T>> + Send + 'static,
    {
        if token.is_cancellation_requested() {
            return Self::from_canceled();
        }
        let token = token.clone();
        Self::run(async move {
            if token.is_cancellation_requested() {
                return Err(Exception::task_canceled());
            }
            future.await
        })
    }

    /// `Task.Factory.StartNew(func, TaskCreationOptions.LongRunning)`: runs
    /// blocking or CPU-heavy synchronous code on a dedicated pool thread, so
    /// it does not hold up async tasks.
    pub fn run_blocking<F>(func: F) -> Self
    where
        F: FnOnce() -> Result<T> + Send + 'static,
    {
        let state = SpawnState::new();
        let body_state = state.clone();
        let handle = runtime::spawn_blocking(move || {
            body_state.set(TaskStatus::Running);
            finish(&body_state, catch_unwind(AssertUnwindSafe(func)))
        });
        Self { repr: Repr::Spawned(handle, state) }
    }

    /// `Task.WhenAll(tasks)`: completes when every task has completed, with
    /// their results in order.
    ///
    /// As with `await Task.WhenAll` in C#, if any task faulted the result is
    /// the first such exception (in input order); otherwise, if any was
    /// canceled, a `TaskCanceledException`. It always waits for all tasks.
    pub fn when_all(tasks: impl IntoIterator<Item = Task<T>>) -> Task<Vec<T>> {
        let tasks: Vec<_> = tasks.into_iter().collect();
        if tasks.is_empty() {
            return Task::from_result(Vec::new());
        }
        Task::from_source(WhenAllSource { tasks, next: 0 })
    }

    /// `WaitAsync(timeout)`: a task that completes like this one, or faults
    /// with `TimeoutException` if `timeout` elapses first. The original work
    /// keeps running. An invalid `timeout` faults the returned task with
    /// `ArgumentOutOfRangeException`.
    pub fn wait_async(self, timeout: impl Into<TimeSpan>) -> Task<T> {
        self.wait_async_with_timeout_and_token(timeout, &CancellationToken::none())
    }

    /// `WaitAsync(cancellationToken)`: a task that completes like this one, or
    /// is canceled when `token` is.
    pub fn wait_async_with_token(self, token: &CancellationToken) -> Task<T> {
        self.wait_async_with_timeout_and_token(crate::Timeout::INFINITE_TIME_SPAN, token)
    }

    /// `WaitAsync(timeout, cancellationToken)`
    pub fn wait_async_with_timeout_and_token(self, timeout: impl Into<TimeSpan>, token: &CancellationToken) -> Task<T> {
        let timeout = match to_timeout(timeout.into(), "timeout") {
            Ok(t) => t,
            Err(e) => return Task::from_exception(e),
        };
        if self.is_completed() || (timeout.is_none() && !token.can_be_canceled()) {
            return self;
        }
        if token.is_cancellation_requested() {
            return Task::from_canceled();
        }
        if timeout.is_some_and(|t| t.is_zero()) {
            return Task::from_exception(Exception::timeout());
        }
        Task::from_source(WaitAsyncSource {
            task: self,
            sleep: timeout.map(runtime::sleep),
            cancel: token.can_be_canceled().then(|| token.when_canceled()),
            outcome: None,
        })
    }

    /// `ContinueWith(continuation)`: runs `continuation` on the thread pool
    /// once this task completes (successfully or not), passing it the
    /// completed task. Read the outcome with `status`, `exception`, or
    /// [`result`](Self::result), which does not block on a completed task.
    pub fn continue_with<U, F>(self, continuation: F) -> Task<U>
    where
        U: Send + 'static,
        F: FnOnce(Task<T>) -> Result<U> + Send + 'static,
    {
        let mut antecedent = self;
        Task::run(async move {
            Completion(&mut antecedent).await;
            continuation(antecedent)
        })
    }
}

impl Task<()> {
    /// `Task.CompletedTask`
    pub fn completed_task() -> Self {
        Self::from_result(())
    }

    /// `Task.Delay(delay)`: a task that completes after `delay`.
    ///
    /// `delay` may be a [`TimeSpan`] or a `std::time::Duration`.
    /// [`Timeout::INFINITE_TIME_SPAN`](crate::Timeout::INFINITE_TIME_SPAN)
    /// never completes. Anything else outside `0..=uint.MaxValue - 1`
    /// milliseconds faults the task with `ArgumentOutOfRangeException`.
    pub fn delay(delay: impl Into<TimeSpan>) -> Self {
        Self::delay_with_token(delay, &CancellationToken::none())
    }

    /// `Task.Delay(delay, cancellationToken)`: like [`delay`](Self::delay),
    /// but canceled (`TaskCanceledException`) as soon as `token` is.
    pub fn delay_with_token(delay: impl Into<TimeSpan>, token: &CancellationToken) -> Self {
        let delay = match to_timeout(delay.into(), "delay") {
            Ok(d) => d,
            Err(e) => return Self::from_exception(e),
        };
        if token.is_cancellation_requested() {
            return Self::from_canceled();
        }
        if delay.is_some_and(|d| d.is_zero()) {
            return Self::completed_task();
        }
        Self::from_source(DelaySource {
            sleep: delay.map(runtime::sleep),
            cancel: token.can_be_canceled().then(|| token.when_canceled()),
            outcome: None,
        })
    }

    /// `Task.Yield()`: yields to the scheduler once, letting other tasks run.
    pub fn yield_() -> YieldAwaitable {
        YieldAwaitable { yielded: false }
    }
}

const RESULT_TAKEN: &str = "the task's result was already taken: a Task can be awaited once";

// `Task` never pins its result: it only moves it out. So it is `Unpin`
// whatever `T` is, and can be polled through `&mut`.
impl<T> Unpin for Task<T> {}

impl<T> Future for Task<T> {
    type Output = Result<T>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<T>> {
        let this = self.get_mut();
        ready!(this.poll_ready(cx));
        Poll::Ready(this.take_done().1)
    }
}

impl<T> From<Exception> for Task<T> {
    /// Same as [`Task::from_exception`].
    fn from(exception: Exception) -> Self {
        Self::from_exception(exception)
    }
}

impl<T> fmt::Debug for Task<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Task").field("status", &self.status()).finish()
    }
}

/// Waits for a task to complete without taking its result.
struct Completion<'a, T>(&'a mut Task<T>);

impl<T> Future for Completion<'_, T> {
    type Output = ();
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        self.get_mut().0.poll_ready(cx)
    }
}

/// The future returned by [`Task::when_any`].
#[must_use = "futures do nothing unless awaited"]
pub struct WhenAny<'a, T> {
    tasks: &'a mut [Task<T>],
}

impl<T> Future for WhenAny<'_, T> {
    type Output = Result<usize>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<usize>> {
        let this = self.get_mut();
        if this.tasks.is_empty() {
            return Poll::Ready(Err(Exception::argument("tasks", "The tasks argument contains no tasks.")));
        }
        for (index, task) in this.tasks.iter_mut().enumerate() {
            if task.poll_ready(cx).is_ready() {
                return Poll::Ready(Ok(index));
            }
        }
        Poll::Pending
    }
}

impl<T> fmt::Debug for WhenAny<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WhenAny").field("tasks", &self.tasks).finish()
    }
}

/// The future returned by [`Task::yield_`].
#[derive(Debug)]
#[must_use = "futures do nothing unless awaited"]
pub struct YieldAwaitable {
    yielded: bool,
}

impl Future for YieldAwaitable {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        if self.yielded {
            return Poll::Ready(());
        }
        self.yielded = true;
        cx.waker().wake_by_ref();
        Poll::Pending
    }
}

// ---------------------------------------------------------------------------
// TaskCompletionSource
// ---------------------------------------------------------------------------

/// `System.Threading.Tasks.TaskCompletionSource<TResult>`: a task completed
/// by hand, to bridge callbacks and events into async code.
///
/// Cloning yields another handle to the same source.
///
/// ```
/// use rustnet_threading::TaskCompletionSource;
///
/// let tcs = TaskCompletionSource::new();
/// let task = tcs.task();
/// std::thread::spawn(move || tcs.set_result(42).unwrap());
/// assert_eq!(task.result().unwrap(), 42);
/// ```
pub struct TaskCompletionSource<T> {
    promise: Arc<Promise<T>>,
}

impl<T> TaskCompletionSource<T> {
    /// `new TaskCompletionSource<TResult>()`
    pub fn new() -> Self {
        Self { promise: Arc::new(Promise::new()) }
    }

    /// The `Task` property.
    ///
    /// # Panics
    ///
    /// A [`Task`] has a single owner, so this may be called only once per
    /// source (across clones). Later calls panic.
    pub fn task(&self) -> Task<T> {
        assert!(
            !self.promise.task_taken.swap(true, Ordering::AcqRel),
            "TaskCompletionSource::task was already called: a Task has a single owner"
        );
        Task { repr: Repr::Promise(self.promise.clone()) }
    }

    /// `SetResult(result)`: fails with `InvalidOperationException` if the
    /// task already completed.
    pub fn set_result(&self, result: T) -> Result<()> {
        if self.try_set_result(result) { Ok(()) } else { Err(already_completed()) }
    }

    /// `TrySetResult(result)`
    pub fn try_set_result(&self, result: T) -> bool {
        self.promise.try_complete(Ok(result), TaskStatus::RanToCompletion)
    }

    /// `SetException(exception)`: fails with `InvalidOperationException` if
    /// the task already completed.
    pub fn set_exception(&self, exception: Exception) -> Result<()> {
        if self.try_set_exception(exception) { Ok(()) } else { Err(already_completed()) }
    }

    /// `TrySetException(exception)`: faults the task.
    pub fn try_set_exception(&self, exception: Exception) -> bool {
        self.promise.try_complete(Err(exception), TaskStatus::Faulted)
    }

    /// `SetCanceled()`: fails with `InvalidOperationException` if the task
    /// already completed.
    pub fn set_canceled(&self) -> Result<()> {
        if self.try_set_canceled() { Ok(()) } else { Err(already_completed()) }
    }

    /// `TrySetCanceled()`: cancels the task; awaiting it yields a
    /// `TaskCanceledException`.
    pub fn try_set_canceled(&self) -> bool {
        self.promise.try_complete(Err(Exception::task_canceled()), TaskStatus::Canceled)
    }

    /// The status of the source's task.
    pub fn status(&self) -> TaskStatus {
        self.promise.status()
    }
}

impl<T> Clone for TaskCompletionSource<T> {
    fn clone(&self) -> Self {
        Self { promise: self.promise.clone() }
    }
}

impl<T> Default for TaskCompletionSource<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> fmt::Debug for TaskCompletionSource<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TaskCompletionSource").field("status", &self.status()).finish()
    }
}
