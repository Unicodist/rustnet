//! `CancellationTokenSource`, `CancellationToken` and `CancellationTokenRegistration`.

use crate::runtime;
use crate::timeout::to_timeout;
use crate::waiters::{Key, WaiterList};
use rustnet_system::{Exception, IDisposable, Result, TimeSpan};
use std::fmt;
use std::future::Future;
use std::hash::{Hash, Hasher};
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::pin::Pin;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, Weak};
use std::task::{Context, Poll, Waker};
use std::thread::{self, ThreadId};
use tokio::task::JoinHandle;

const NOT_CANCELED: u8 = 0;
const NOTIFYING: u8 = 1;
const NOTIFY_COMPLETE: u8 = 2;

type Callback = Box<dyn FnOnce() + Send>;

enum Entry {
    Callback(Callback),
    Waker(Waker),
}

#[derive(Default)]
struct Registrations {
    list: WaiterList<Entry>,
    /// The callback `cancel` is running right now, and on which thread.
    executing: Option<(Key, ThreadId)>,
    /// Threads blocked in `unregister` until `executing` changes.
    disposers_waiting: usize,
}

#[derive(Default)]
struct SourceState {
    timer: Option<JoinHandle<()>>,
    /// Bumped on every `cancel_after`, so a superseded timer that already
    /// fired cannot cancel.
    timer_generation: u64,
    linked: Vec<CancellationTokenRegistration>,
}

struct Inner {
    state: AtomicU8,
    registrations: Mutex<Registrations>,
    callback_finished: Condvar,
    source: Mutex<SourceState>,
    id: u64,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // Callbacks run outside the lock, so a poisoned lock only means another
    // thread panicked between two consistent states.
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Inner {
    fn new(state: u8) -> Self {
        static NEXT_ID: AtomicU64 = AtomicU64::new(1);
        Self {
            state: AtomicU8::new(state),
            registrations: Mutex::default(),
            callback_finished: Condvar::new(),
            source: Mutex::default(),
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
        }
    }

    fn is_canceled(&self) -> bool {
        self.state.load(Ordering::Acquire) != NOT_CANCELED
    }

    /// `Cancel()`: runs the registered callbacks newest first, on this thread.
    /// A panicking callback does not stop the others; the first panic is
    /// resumed once all have run.
    fn cancel(&self) {
        if self.try_begin_cancel() {
            self.notify();
        }
    }

    /// Moves to NOTIFYING; `true` for the one caller that should run the callbacks.
    fn try_begin_cancel(&self) -> bool {
        self.state.compare_exchange(NOT_CANCELED, NOTIFYING, Ordering::AcqRel, Ordering::Acquire).is_ok()
    }

    fn notify(&self) {
        let timer = lock(&self.source).timer.take();
        if let Some(timer) = timer {
            timer.abort();
        }
        let thread = thread::current().id();
        let mut first_panic = None;
        loop {
            let entry = {
                let mut regs = lock(&self.registrations);
                if regs.executing.take().is_some() && regs.disposers_waiting > 0 {
                    self.callback_finished.notify_all();
                }
                match regs.list.pop_back_with_key() {
                    Some((key, entry)) => {
                        if matches!(entry, Entry::Callback(_)) {
                            regs.executing = Some((key, thread));
                        }
                        entry
                    }
                    None => break,
                }
            };
            match entry {
                Entry::Waker(waker) => waker.wake(),
                Entry::Callback(callback) => {
                    if let Err(panic) = catch_unwind(AssertUnwindSafe(callback)) {
                        first_panic.get_or_insert(panic);
                    }
                }
            }
        }
        self.state.store(NOTIFY_COMPLETE, Ordering::Release);
        if let Some(panic) = first_panic {
            resume_unwind(panic);
        }
    }

    /// Adds a callback, or runs it now if cancellation was already requested.
    fn register(self: &Arc<Self>, callback: Callback) -> CancellationTokenRegistration {
        let mut regs = lock(&self.registrations);
        if self.is_canceled() {
            drop(regs);
            callback();
            return CancellationTokenRegistration::default();
        }
        let key = regs.list.push_back(Entry::Callback(callback));
        CancellationTokenRegistration { registration: Some((self.clone(), key)) }
    }

    /// Removes a registration. With `wait`, also blocks until the callback
    /// finishes if another thread is running it right now.
    fn unregister(&self, key: Key, wait: bool) -> bool {
        let mut regs = lock(&self.registrations);
        if regs.list.remove(key).is_some() {
            return true;
        }
        if wait {
            let me = thread::current().id();
            while matches!(regs.executing, Some((k, t)) if k == key && t != me) {
                regs.disposers_waiting += 1;
                regs = self.callback_finished.wait(regs).unwrap_or_else(|e| e.into_inner());
                regs.disposers_waiting -= 1;
            }
        }
        false
    }
}

/// `System.Threading.CancellationTokenSource`: signals a [`CancellationToken`]
/// that it should be canceled.
///
/// Cloning is cheap and yields a handle to the same source, like copying a
/// .NET reference.
///
/// ```
/// use rustnet_threading::{CancellationTokenSource, Task};
/// use rustnet_system::ExceptionKind;
///
/// let cts = CancellationTokenSource::new();
/// let token = cts.token();
/// let worker: Task = Task::run(async move {
///     loop {
///         token.throw_if_cancellation_requested()?;
///         Task::yield_().await;
///     }
/// });
/// cts.cancel();
/// let err = worker.result().unwrap_err();
/// assert!(err.is(&ExceptionKind::OperationCanceledException));
/// ```
#[derive(Clone)]
pub struct CancellationTokenSource {
    inner: Arc<Inner>,
}

impl CancellationTokenSource {
    /// `new CancellationTokenSource()`
    pub fn new() -> Self {
        Self { inner: Arc::new(Inner::new(NOT_CANCELED)) }
    }

    /// `new CancellationTokenSource(delay)`: cancels itself after `delay`.
    ///
    /// Fails with `ArgumentOutOfRangeException` unless `delay` is
    /// [`Timeout::INFINITE_TIME_SPAN`](crate::Timeout::INFINITE_TIME_SPAN), zero, or positive and at
    /// most `uint.MaxValue - 1` milliseconds.
    pub fn with_delay(delay: impl Into<TimeSpan>) -> Result<Self> {
        let source = Self::new();
        source.cancel_after(delay)?;
        Ok(source)
    }

    /// `CancellationTokenSource.CreateLinkedTokenSource(tokens)`: a source
    /// that is canceled when any of `tokens` is, or when it is canceled itself.
    pub fn create_linked_token_source<'a>(tokens: impl IntoIterator<Item = &'a CancellationToken>) -> Self {
        let source = Self::new();
        let mut links = Vec::new();
        for token in tokens {
            let Some(parent) = &token.inner else { continue };
            let child = Arc::downgrade(&source.inner);
            let registration = parent.register(Box::new(move || {
                if let Some(child) = Weak::upgrade(&child) {
                    child.cancel();
                }
            }));
            if source.inner.is_canceled() {
                break;
            }
            links.push(registration);
        }
        lock(&source.inner.source).linked = links;
        source
    }

    /// The `Token` property.
    pub fn token(&self) -> CancellationToken {
        CancellationToken { inner: Some(self.inner.clone()) }
    }

    /// `IsCancellationRequested`
    pub fn is_cancellation_requested(&self) -> bool {
        self.inner.is_canceled()
    }

    /// `Cancel()`: requests cancellation and runs the registered callbacks
    /// synchronously on this thread, most recently registered first. Calling
    /// it again does nothing.
    ///
    /// If a callback panics, the remaining callbacks still run and the first
    /// panic is resumed afterwards (.NET throws an `AggregateException`).
    pub fn cancel(&self) {
        self.inner.cancel();
    }

    /// `CancelAfter(delay)`: schedules [`cancel`](Self::cancel) after
    /// `delay`, replacing any earlier schedule. [`Timeout::INFINITE_TIME_SPAN`](crate::Timeout::INFINITE_TIME_SPAN)
    /// removes the schedule. Does nothing once cancellation was requested.
    ///
    /// The timer runs on the current Tokio runtime, or on rustnet's thread pool.
    pub fn cancel_after(&self, delay: impl Into<TimeSpan>) -> Result<()> {
        let delay = to_timeout(delay.into(), "delay")?;
        if self.inner.is_canceled() {
            return Ok(());
        }
        let mut source = lock(&self.inner.source);
        source.timer_generation += 1;
        if let Some(old) = source.timer.take() {
            old.abort();
        }
        match delay {
            None => {}
            Some(d) if d.is_zero() => {
                drop(source);
                self.inner.cancel();
            }
            Some(d) => {
                let generation = source.timer_generation;
                let weak = Arc::downgrade(&self.inner);
                source.timer = Some(runtime::spawn(async move {
                    tokio::time::sleep(d).await;
                    if let Some(inner) = weak.upgrade() {
                        // Check the schedule and start canceling under one lock, so a
                        // concurrent `cancel_after` or `try_reset` either wins or sees us.
                        let won = {
                            let source = lock(&inner.source);
                            source.timer_generation == generation && inner.try_begin_cancel()
                        };
                        if won {
                            inner.notify();
                        }
                    }
                }));
            }
        }
        Ok(())
    }

    /// `TryReset()`: if cancellation has not been requested, stops any
    /// pending [`cancel_after`](Self::cancel_after) timer, removes every
    /// registered callback so the source can be reused for an unrelated
    /// operation, and returns `true`. Returns `false` once canceled.
    pub fn try_reset(&self) -> bool {
        let mut source = lock(&self.inner.source);
        if self.inner.is_canceled() {
            return false;
        }
        source.timer_generation += 1;
        if let Some(timer) = source.timer.take() {
            timer.abort();
        }
        drop(source);
        // Futures waiting on the token stay registered: they wait for the next
        // cancellation. Callbacks are dropped outside the lock.
        let mut removed = Vec::new();
        lock(&self.inner.registrations).list.retain(|entry| match entry {
            Entry::Waker(_) => true,
            Entry::Callback(callback) => {
                removed.push(std::mem::replace(callback, Box::new(|| {})));
                false
            }
        });
        drop(removed);
        true
    }
}

impl Default for CancellationTokenSource {
    fn default() -> Self {
        Self::new()
    }
}

impl IDisposable for CancellationTokenSource {
    /// `Dispose()`: stops the `cancel_after` timer and unlinks from the
    /// parents of a linked source. The token keeps working, so code holding
    /// it is never left with a dangling reference.
    fn dispose(&mut self) {
        let (timer, linked) = {
            let mut source = lock(&self.inner.source);
            source.timer_generation += 1;
            (source.timer.take(), std::mem::take(&mut source.linked))
        };
        if let Some(timer) = timer {
            timer.abort();
        }
        drop(linked);
    }
}

impl fmt::Debug for CancellationTokenSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CancellationTokenSource")
            .field("is_cancellation_requested", &self.is_cancellation_requested())
            .finish()
    }
}

/// `System.Threading.CancellationToken`: observes whether cancellation was
/// requested.
///
/// The default token is [`CancellationToken::none`], which is never
/// canceled. Tokens compare equal when they come from the same source.
#[derive(Clone, Default)]
pub struct CancellationToken {
    inner: Option<Arc<Inner>>,
}

impl CancellationToken {
    /// `CancellationToken.None`: a token that is never canceled.
    pub const fn none() -> Self {
        Self { inner: None }
    }

    /// `new CancellationToken(canceled)`: a token that is either canceled
    /// already or never will be.
    pub fn new(canceled: bool) -> Self {
        static CANCELED: OnceLock<Arc<Inner>> = OnceLock::new();
        if canceled {
            Self { inner: Some(CANCELED.get_or_init(|| Arc::new(Inner::new(NOTIFY_COMPLETE))).clone()) }
        } else {
            Self::none()
        }
    }

    /// `IsCancellationRequested`
    #[inline]
    pub fn is_cancellation_requested(&self) -> bool {
        self.inner.as_ref().is_some_and(|i| i.is_canceled())
    }

    /// `CanBeCanceled`
    pub fn can_be_canceled(&self) -> bool {
        self.inner.is_some()
    }

    /// `ThrowIfCancellationRequested()`: `OperationCanceledException` once
    /// cancellation was requested.
    #[inline]
    pub fn throw_if_cancellation_requested(&self) -> Result<()> {
        if self.is_cancellation_requested() { Err(Exception::operation_canceled()) } else { Ok(()) }
    }

    /// `Register(callback)`: runs `callback` when cancellation is requested,
    /// on the thread that calls [`CancellationTokenSource::cancel`]. If
    /// cancellation was already requested, runs it now, on this thread.
    ///
    /// Dropping (or disposing) the returned registration unregisters the
    /// callback, like `using var reg = token.Register(...)`.
    pub fn register(&self, callback: impl FnOnce() + Send + 'static) -> CancellationTokenRegistration {
        match &self.inner {
            Some(inner) => inner.register(Box::new(callback)),
            None => CancellationTokenRegistration::default(),
        }
    }

    /// A future that completes when cancellation is requested (never, for
    /// [`none`](Self::none)). Await it in a `select` to stop work promptly.
    pub fn when_canceled(&self) -> WhenCanceled {
        WhenCanceled { inner: self.inner.clone(), key: None }
    }
}

impl PartialEq for CancellationToken {
    fn eq(&self, other: &Self) -> bool {
        match (&self.inner, &other.inner) {
            (None, None) => true,
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}

impl Eq for CancellationToken {}

impl Hash for CancellationToken {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.inner.as_ref().map_or(0, |i| i.id).hash(state);
    }
}

impl fmt::Debug for CancellationToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CancellationToken")
            .field("can_be_canceled", &self.can_be_canceled())
            .field("is_cancellation_requested", &self.is_cancellation_requested())
            .finish()
    }
}

/// `System.Threading.CancellationTokenRegistration`: a callback registered
/// with [`CancellationToken::register`]. Dropping it unregisters the callback
/// and, if the callback is running on another thread, waits for it to finish.
#[must_use = "dropping the registration unregisters the callback right away"]
#[derive(Default)]
pub struct CancellationTokenRegistration {
    registration: Option<(Arc<Inner>, Key)>,
}

impl CancellationTokenRegistration {
    /// `Unregister()`: removes the callback without waiting for it. Returns
    /// `true` if it was removed before it ran.
    pub fn unregister(mut self) -> bool {
        self.registration.take().is_some_and(|(inner, key)| inner.unregister(key, false))
    }

    /// The `Token` property: the token the callback is registered with.
    pub fn token(&self) -> CancellationToken {
        CancellationToken { inner: self.registration.as_ref().map(|(inner, _)| inner.clone()) }
    }
}

impl IDisposable for CancellationTokenRegistration {
    /// `Dispose()`: removes the callback; if it is running on another thread
    /// right now, waits for it to finish.
    fn dispose(&mut self) {
        if let Some((inner, key)) = self.registration.take() {
            inner.unregister(key, true);
        }
    }
}

impl Drop for CancellationTokenRegistration {
    fn drop(&mut self) {
        self.dispose();
    }
}

impl fmt::Debug for CancellationTokenRegistration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CancellationTokenRegistration").field("token", &self.token()).finish()
    }
}

/// The future returned by [`CancellationToken::when_canceled`].
#[must_use = "futures do nothing unless awaited"]
pub struct WhenCanceled {
    inner: Option<Arc<Inner>>,
    key: Option<Key>,
}

impl WhenCanceled {
    pub(crate) fn is_canceled(&self) -> bool {
        self.inner.as_ref().is_some_and(|i| i.is_canceled())
    }
}

impl Future for WhenCanceled {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let this = self.get_mut();
        let Some(inner) = &this.inner else { return Poll::Pending };
        if inner.is_canceled() {
            return Poll::Ready(());
        }
        let mut regs = lock(&inner.registrations);
        if inner.is_canceled() {
            return Poll::Ready(());
        }
        if let Some(Entry::Waker(waker)) = this.key.and_then(|k| regs.list.get_mut(k)) {
            waker.clone_from(cx.waker());
        } else {
            this.key = Some(regs.list.push_back(Entry::Waker(cx.waker().clone())));
        }
        Poll::Pending
    }
}

impl Drop for WhenCanceled {
    fn drop(&mut self) {
        if let (Some(inner), Some(key)) = (&self.inner, self.key) {
            lock(&inner.registrations).list.remove(key);
        }
    }
}

impl fmt::Debug for WhenCanceled {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WhenCanceled").field("is_canceled", &self.is_canceled()).finish()
    }
}
