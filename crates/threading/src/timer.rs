//! `System.Threading.Timer` and `System.Threading.PeriodicTimer`.

use crate::cancellation::CancellationToken;
use crate::race::Race;
use crate::runtime;
use crate::timeout::to_timeout;
use rustnet_system::{DisposeAsyncFuture, Exception, IAsyncDisposable, IDisposable, Result, TimeSpan};
use std::fmt;
use std::future::pending;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::task::JoinHandle;
use tokio::time::{Instant, Interval, MissedTickBehavior};

type Callback = Arc<dyn Fn() + Send + Sync>;

fn interval(period: Duration, behavior: MissedTickBehavior) -> Interval {
    let handle = runtime::handle();
    let _guard = handle.enter();
    let mut interval = tokio::time::interval_at(Instant::now() + period, period);
    interval.set_missed_tick_behavior(behavior);
    interval
}

struct TimerState {
    task: Option<JoinHandle<()>>,
    disposed: bool,
}

/// `System.Threading.Timer`: calls a callback on the thread pool after a
/// due time, then optionally every period.
///
/// Callbacks of one timer never overlap: if a callback outlasts the period,
/// the next one starts as soon as it returns. A callback that panics stops
/// the timer. Dropping the timer stops it.
///
/// ```
/// use rustnet_threading::{Task, Timer, Timeout};
/// use std::sync::Arc;
/// use std::sync::atomic::{AtomicU32, Ordering};
/// use std::time::Duration;
///
/// let ticks = Arc::new(AtomicU32::new(0));
/// let counter = ticks.clone();
/// let timer = Timer::new(
///     move || { counter.fetch_add(1, Ordering::Relaxed); },
///     Duration::from_millis(1),
///     Timeout::INFINITE_TIME_SPAN, // fire once
/// )?;
/// Task::delay(Duration::from_millis(50)).result()?;
/// assert_eq!(ticks.load(Ordering::Relaxed), 1);
/// # drop(timer);
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
pub struct Timer {
    /// Called with `running` held, so callbacks never overlap, even across `change`.
    callback: Callback,
    running: Arc<tokio::sync::Mutex<()>>,
    /// Bumped by every `change` and by disposal; a schedule only fires while current.
    generation: Arc<AtomicU64>,
    state: Mutex<TimerState>,
}

impl Timer {
    /// `new Timer(callback, state, dueTime, period)`: calls `callback` after
    /// `due_time`, then every `period`.
    ///
    /// A `due_time` of [`Timeout::INFINITE_TIME_SPAN`](crate::Timeout::INFINITE_TIME_SPAN)
    /// creates a stopped timer (start it with [`change`](Self::change)); a
    /// `period` of zero or `INFINITE_TIME_SPAN` fires only once. Other
    /// negative values, or values over `uint.MaxValue - 1` milliseconds, fail
    /// with `ArgumentOutOfRangeException`.
    pub fn new(
        callback: impl Fn() + Send + Sync + 'static,
        due_time: impl Into<TimeSpan>,
        period: impl Into<TimeSpan>,
    ) -> Result<Self> {
        let timer = Self {
            callback: Arc::new(callback),
            running: Arc::default(),
            generation: Arc::default(),
            state: Mutex::new(TimerState { task: None, disposed: false }),
        };
        timer.change(due_time, period)?;
        Ok(timer)
    }

    fn state(&self) -> MutexGuard<'_, TimerState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `Change(dueTime, period)`: reschedules the timer, with the same rules
    /// as [`new`](Self::new). Returns `Ok(false)` if the timer was disposed.
    pub fn change(&self, due_time: impl Into<TimeSpan>, period: impl Into<TimeSpan>) -> Result<bool> {
        let due = to_timeout(due_time.into(), "dueTime")?;
        let period = to_timeout(period.into(), "period")?.filter(|p| !p.is_zero());
        let mut state = self.state();
        if state.disposed {
            return Ok(false);
        }
        if let Some(old) = state.task.take() {
            old.abort();
        }
        let generation = self.generation.fetch_add(1, Ordering::AcqRel) + 1;
        if let Some(due) = due {
            let (callback, running, current) = (self.callback.clone(), self.running.clone(), self.generation.clone());
            // Waits (abortably) for a running callback, then fires unless the
            // schedule was replaced or the timer disposed meanwhile.
            let fire = move || {
                let (callback, running, current) = (callback.clone(), running.clone(), current.clone());
                async move {
                    let _running = running.lock().await;
                    if current.load(Ordering::Acquire) != generation {
                        return false;
                    }
                    callback();
                    true
                }
            };
            state.task = Some(runtime::spawn(async move {
                tokio::time::sleep(due).await;
                if !fire().await {
                    return;
                }
                if let Some(period) = period {
                    let mut ticks = interval(period, MissedTickBehavior::Delay);
                    loop {
                        ticks.tick().await;
                        if !fire().await {
                            return;
                        }
                    }
                }
            }));
        }
        Ok(true)
    }

    fn stop(&self) -> Option<JoinHandle<()>> {
        let mut state = self.state();
        state.disposed = true;
        self.generation.fetch_add(1, Ordering::AcqRel);
        let task = state.task.take();
        if let Some(task) = &task {
            task.abort();
        }
        task
    }
}

impl IDisposable for Timer {
    /// `Dispose()`: stops the timer. A callback already running finishes.
    fn dispose(&mut self) {
        self.stop();
    }
}

impl IAsyncDisposable for Timer {
    /// `DisposeAsync()`: stops the timer and waits for a running callback to finish.
    fn dispose_async(&mut self) -> DisposeAsyncFuture<'_> {
        let task = self.stop();
        let running = self.running.clone();
        Box::pin(async move {
            if let Some(task) = task {
                let _ = task.await;
            }
            // A callback from an earlier schedule may still be running.
            drop(running.lock().await);
        })
    }
}

impl Drop for Timer {
    fn drop(&mut self) {
        self.stop();
    }
}

impl fmt::Debug for Timer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = self.state();
        f.debug_struct("Timer")
            .field("scheduled", &state.task.as_ref().is_some_and(|t| !t.is_finished()))
            .field("disposed", &state.disposed)
            .finish()
    }
}

/// `System.Threading.PeriodicTimer`: a timer you await in a loop.
///
/// Ticks that pass while nobody is waiting are coalesced into one: the next
/// [`wait_for_next_tick_async`](Self::wait_for_next_tick_async) completes
/// immediately, then the timer resumes its period.
///
/// ```
/// use rustnet_threading::{PeriodicTimer, Task};
/// use std::time::Duration;
///
/// Task::run(async {
///     let mut timer = PeriodicTimer::new(Duration::from_millis(5))?;
///     let mut ticks = 0;
///     while timer.wait_for_next_tick_async().await {
///         ticks += 1;
///         if ticks == 3 {
///             break;
///         }
///     }
///     assert_eq!(ticks, 3);
///     Ok(())
/// })
/// .result()?;
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
pub struct PeriodicTimer {
    interval: Option<Interval>,
    period: TimeSpan,
    disposed: bool,
}

impl PeriodicTimer {
    /// `new PeriodicTimer(period)`: fails with `ArgumentOutOfRangeException`
    /// unless `period` is at least 1 millisecond and at most
    /// `uint.MaxValue - 1` milliseconds, or [`Timeout::INFINITE_TIME_SPAN`](crate::Timeout::INFINITE_TIME_SPAN)
    /// (never ticks).
    pub fn new(period: impl Into<TimeSpan>) -> Result<Self> {
        let period = period.into();
        let interval = Self::validate(period)?.map(|p| interval(p, MissedTickBehavior::Skip));
        Ok(Self { interval, period, disposed: false })
    }

    fn validate(period: TimeSpan) -> Result<Option<Duration>> {
        let duration = to_timeout(period, "period")?;
        if duration.is_some_and(|d| d < Duration::from_millis(1)) {
            return Err(Exception::argument_out_of_range(
                "period",
                "The value needs to translate in milliseconds to -1 (signifying an infinite timeout), or a positive \
                 integer less than or equal to the maximum allowed timer duration.",
            ));
        }
        Ok(duration)
    }

    /// The `Period` property.
    pub fn period(&self) -> TimeSpan {
        self.period
    }

    /// Sets the `Period` property: the next tick is one new period from now.
    pub fn set_period(&mut self, period: impl Into<TimeSpan>) -> Result<()> {
        let period = period.into();
        let duration = Self::validate(period)?;
        self.period = period;
        if !self.disposed {
            self.interval = duration.map(|p| interval(p, MissedTickBehavior::Skip));
        }
        Ok(())
    }

    /// `WaitForNextTickAsync()`: completes with `true` at the next tick, or
    /// `false` once the timer is disposed.
    pub async fn wait_for_next_tick_async(&mut self) -> bool {
        if self.disposed {
            return false;
        }
        match &mut self.interval {
            Some(interval) => {
                interval.tick().await;
                true
            }
            None => pending().await,
        }
    }

    /// `WaitForNextTickAsync(cancellationToken)`: like
    /// [`wait_for_next_tick_async`](Self::wait_for_next_tick_async), but fails
    /// with `OperationCanceledException` if `token` is canceled first.
    pub async fn wait_for_next_tick_async_with_token(&mut self, token: &CancellationToken) -> Result<bool> {
        token.throw_if_cancellation_requested()?;
        Race::new(self.wait_for_next_tick_async(), None, token).await.map(|tick| tick.unwrap_or(false))
    }
}

impl IDisposable for PeriodicTimer {
    /// `Dispose()`: stops the timer; later waits return `false`.
    fn dispose(&mut self) {
        self.disposed = true;
        self.interval = None;
    }
}

impl fmt::Debug for PeriodicTimer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PeriodicTimer").field("period", &self.period).field("disposed", &self.disposed).finish()
    }
}
