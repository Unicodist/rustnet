//! `System.Threading.SemaphoreSlim`.

use crate::cancellation::CancellationToken;
use crate::race::Race;
use crate::runtime;
use crate::timeout::to_timeout;
use crate::waiters::{Key, WaiterList, WakeList};
use rustnet_system::{Exception, Result, TimeSpan};
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::task::{Context, Poll, Waker};

/// `System.Threading.SemaphoreSlim`: limits how many callers use a resource
/// at once, with async and blocking waits.
///
/// Waiters are served first-come, first-served: a released slot goes to the
/// longest waiting caller, never to one that arrives later. Acquiring an
/// available slot is a single atomic operation.
///
/// ```
/// use rustnet_threading::{SemaphoreSlim, Task};
/// use std::sync::Arc;
///
/// let gate = Arc::new(SemaphoreSlim::new(2));
/// let downloads: Vec<_> = (0..5)
///     .map(|i| {
///         let gate = gate.clone();
///         Task::run(async move {
///             gate.wait_async().await;
///             let result = i * 10; // at most two of these run at a time
///             gate.release()?;
///             Ok(result)
///         })
///     })
///     .collect();
/// assert_eq!(Task::when_all(downloads).result().unwrap(), [0, 10, 20, 30, 40]);
/// ```
pub struct SemaphoreSlim {
    /// Free slots. While anyone is queued this stays 0: releases hand slots
    /// straight to waiters, so newcomers cannot barge ahead of them.
    permits: AtomicUsize,
    max_count: usize,
    waiters: Mutex<WaiterList<Waker>>,
}

impl SemaphoreSlim {
    /// `new SemaphoreSlim(initialCount)`: no maximum (`usize::MAX`).
    pub const fn new(initial_count: usize) -> Self {
        Self { permits: AtomicUsize::new(initial_count), max_count: usize::MAX, waiters: Mutex::new(WaiterList::new()) }
    }

    /// `new SemaphoreSlim(initialCount, maxCount)`: fails with
    /// `ArgumentOutOfRangeException` if `max_count` is 0 or less than
    /// `initial_count`.
    pub fn with_max_count(initial_count: usize, max_count: usize) -> Result<Self> {
        if max_count == 0 {
            return Err(Exception::argument_out_of_range(
                "maxCount",
                "The maximumCount argument must be a positive number. If a maximum is not required, use the constructor without a maxCount parameter.",
            ));
        }
        if initial_count > max_count {
            return Err(Exception::argument_out_of_range(
                "initialCount",
                "The initialCount argument must be non-negative and less than or equal to the maximumCount.",
            ));
        }
        Ok(Self { max_count, ..Self::new(initial_count) })
    }

    /// `CurrentCount`: how many callers can enter without waiting.
    pub fn current_count(&self) -> usize {
        self.permits.load(Ordering::Acquire)
    }

    /// The maximum count given at construction.
    pub fn max_count(&self) -> usize {
        self.max_count
    }

    fn lock(&self) -> MutexGuard<'_, WaiterList<Waker>> {
        self.waiters.lock().unwrap_or_else(|e| e.into_inner())
    }

    #[inline]
    fn try_acquire(&self) -> bool {
        let mut current = self.permits.load(Ordering::Acquire);
        while current > 0 {
            match self.permits.compare_exchange_weak(current, current - 1, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => return true,
                Err(actual) => current = actual,
            }
        }
        false
    }

    /// `WaitAsync()`: waits until the caller can enter.
    pub fn wait_async(&self) -> SemaphoreWaitAsync<'_> {
        SemaphoreWaitAsync { semaphore: self, key: None }
    }

    /// `WaitAsync(cancellationToken)`: fails with
    /// `OperationCanceledException` if `token` is canceled first.
    pub async fn wait_async_with_token(&self, token: &CancellationToken) -> Result<()> {
        token.throw_if_cancellation_requested()?;
        if self.try_acquire() {
            return Ok(());
        }
        Race::new(self.wait_async(), None, token).await.map(|_| ())
    }

    /// `WaitAsync(timeout)`: `Ok(true)` once entered, `Ok(false)` if
    /// `timeout` elapses first. [`Timeout::INFINITE_TIME_SPAN`](crate::Timeout::INFINITE_TIME_SPAN)
    /// waits forever; zero only tries.
    pub async fn wait_async_with_timeout(&self, timeout: impl Into<TimeSpan>) -> Result<bool> {
        self.wait_async_with_timeout_and_token(timeout, &CancellationToken::none()).await
    }

    /// `WaitAsync(timeout, cancellationToken)`
    pub async fn wait_async_with_timeout_and_token(
        &self,
        timeout: impl Into<TimeSpan>,
        token: &CancellationToken,
    ) -> Result<bool> {
        let timeout = to_timeout(timeout.into(), "timeout")?;
        token.throw_if_cancellation_requested()?;
        if self.try_acquire() {
            return Ok(true);
        }
        if timeout.is_some_and(|t| t.is_zero()) {
            return Ok(false);
        }
        Race::new(self.wait_async(), timeout, token).await.map(|entered| entered.is_some())
    }

    /// `Wait()`: blocks the calling thread until it can enter.
    pub fn wait(&self) {
        if !self.try_acquire() {
            runtime::block_on(self.wait_async());
        }
    }

    /// `Wait(cancellationToken)`
    pub fn wait_with_token(&self, token: &CancellationToken) -> Result<()> {
        runtime::block_on(self.wait_async_with_token(token))
    }

    /// `Wait(timeout)`: blocks until entered (`Ok(true)`) or `timeout`
    /// elapses (`Ok(false)`).
    pub fn wait_with_timeout(&self, timeout: impl Into<TimeSpan>) -> Result<bool> {
        let timeout = to_timeout(timeout.into(), "timeout")?;
        if self.try_acquire() {
            return Ok(true);
        }
        let mut wait = self.wait_async();
        Ok(runtime::block_on_timeout(&mut wait, timeout).is_some())
    }

    /// `Wait(timeout, cancellationToken)`
    pub fn wait_with_timeout_and_token(&self, timeout: impl Into<TimeSpan>, token: &CancellationToken) -> Result<bool> {
        runtime::block_on(self.wait_async_with_timeout_and_token(timeout, token))
    }

    /// `Release()`: lets one caller in. Returns the previous count.
    pub fn release(&self) -> Result<usize> {
        self.release_many(1)
    }

    /// `Release(releaseCount)`: lets `release_count` callers in. Returns
    /// the previous count. Fails with `ArgumentOutOfRangeException` if
    /// `release_count` is 0, and with `SemaphoreFullException` if the count
    /// would exceed [`max_count`](Self::max_count).
    pub fn release_many(&self, release_count: usize) -> Result<usize> {
        if release_count == 0 {
            return Err(Exception::argument_out_of_range(
                "releaseCount",
                "The releaseCount argument must be greater than zero.",
            ));
        }
        let waiters = self.lock();
        let previous = self.permits.load(Ordering::Acquire);
        if self.max_count - previous < release_count {
            return Err(Exception::semaphore_full());
        }
        self.hand_out(waiters, release_count);
        Ok(previous)
    }

    /// Gives `count` slots to the oldest waiters and keeps the rest free.
    /// Wakes the waiters after unlocking.
    fn hand_out<'a>(&'a self, mut waiters: MutexGuard<'a, WaiterList<Waker>>, mut count: usize) {
        let mut wake = WakeList::new();
        while count > 0 {
            match waiters.pop_front() {
                Some(waker) => wake.push(waker),
                None => break,
            }
            count -= 1;
            if wake.is_full() {
                drop(waiters);
                wake.wake_all();
                waiters = self.lock();
            }
        }
        if count > 0 {
            self.permits.fetch_add(count, Ordering::AcqRel);
        }
        drop(waiters);
        wake.wake_all();
    }
}

impl fmt::Debug for SemaphoreSlim {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SemaphoreSlim")
            .field("current_count", &self.current_count())
            .field("max_count", &self.max_count)
            .finish()
    }
}

/// The future returned by [`SemaphoreSlim::wait_async`]. Dropping it before
/// it completes gives up its place in the queue (or passes on a slot it was
/// just handed).
#[must_use = "futures do nothing unless awaited"]
pub struct SemaphoreWaitAsync<'a> {
    semaphore: &'a SemaphoreSlim,
    key: Option<Key>,
}

impl Future for SemaphoreWaitAsync<'_> {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let this = self.get_mut();
        let semaphore = this.semaphore;
        match this.key {
            None => {
                if semaphore.try_acquire() {
                    return Poll::Ready(());
                }
                let mut waiters = semaphore.lock();
                // A release may have freed a slot before we took the lock.
                if semaphore.try_acquire() {
                    return Poll::Ready(());
                }
                this.key = Some(waiters.push_back(cx.waker().clone()));
                Poll::Pending
            }
            Some(key) => {
                let mut waiters = semaphore.lock();
                match waiters.get_mut(key) {
                    Some(waker) => {
                        waker.clone_from(cx.waker());
                        Poll::Pending
                    }
                    // Removed from the queue only by a release that handed us a slot.
                    None => {
                        this.key = None;
                        Poll::Ready(())
                    }
                }
            }
        }
    }
}

impl Drop for SemaphoreWaitAsync<'_> {
    fn drop(&mut self) {
        if let Some(key) = self.key {
            let mut waiters = self.semaphore.lock();
            if waiters.remove(key).is_none() {
                // We were handed a slot but are going away: pass it on.
                self.semaphore.hand_out(waiters, 1);
            }
        }
    }
}

impl fmt::Debug for SemaphoreWaitAsync<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SemaphoreWaitAsync").field("queued", &self.key.is_some()).finish()
    }
}
