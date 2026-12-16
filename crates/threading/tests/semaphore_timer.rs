use rustnet_system::{ExceptionKind, IAsyncDisposable, IDisposable, TimeSpan, using_async};
use rustnet_threading::{
    CancellationToken, CancellationTokenSource, PeriodicTimer, SemaphoreSlim, Task, Timeout, Timer,
};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

#[test]
fn construction_and_release_rules() {
    let s = SemaphoreSlim::new(2);
    assert_eq!(s.current_count(), 2);
    assert_eq!(s.max_count(), usize::MAX);
    let e = SemaphoreSlim::with_max_count(3, 2).unwrap_err();
    assert_eq!(e.param_name(), Some("initialCount"));
    assert_eq!(SemaphoreSlim::with_max_count(0, 0).unwrap_err().param_name(), Some("maxCount"));

    let s = SemaphoreSlim::with_max_count(1, 2).unwrap();
    assert_eq!(s.release().unwrap(), 1);
    let full = s.release().unwrap_err();
    assert_eq!(full.kind(), &ExceptionKind::SemaphoreFullException);
    assert_eq!(s.current_count(), 2);
    assert_eq!(s.release_many(0).unwrap_err().param_name(), Some("releaseCount"));
    s.wait();
    s.wait();
    assert_eq!(s.current_count(), 0);
    assert_eq!(s.release_many(2).unwrap(), 0);
    assert!(s.release_many(1).is_err());
}

#[test]
fn timeouts_and_tokens() {
    let s = SemaphoreSlim::new(0);
    assert!(!s.wait_with_timeout(TimeSpan::ZERO).unwrap());
    let start = Instant::now();
    assert!(!s.wait_with_timeout(ms(20)).unwrap());
    assert!(start.elapsed() >= ms(20));
    assert!(s.wait_with_timeout(TimeSpan::from_ticks(-3)).is_err());
    assert_eq!(s.current_count(), 0, "timed-out waiters leave no trace");

    let e = s.wait_with_token(&CancellationToken::new(true)).unwrap_err();
    assert_eq!(e.kind(), &ExceptionKind::OperationCanceledException);
    let cts = CancellationTokenSource::with_delay(ms(10)).unwrap();
    assert!(s.wait_with_token(&cts.token()).is_err());
    assert!(!s.wait_with_timeout_and_token(ms(10), &CancellationToken::none()).unwrap());

    s.release().unwrap();
    // Cancellation is checked first, as in .NET.
    assert!(s.wait_with_timeout_and_token(Timeout::INFINITE_TIME_SPAN, &CancellationToken::new(true)).is_err());
    assert!(s.wait_with_timeout_and_token(Timeout::INFINITE_TIME_SPAN, &CancellationToken::none()).unwrap());
    assert_eq!(s.current_count(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn fifo_hand_off() {
    let s = Arc::new(SemaphoreSlim::new(0));
    let order = Arc::new(Mutex::new(Vec::new()));
    let mut tasks = Vec::new();
    for i in 0..5 {
        let (s, order) = (s.clone(), order.clone());
        tasks.push(Task::run(async move {
            s.wait_async().await;
            order.lock().unwrap().push(i);
            Ok(())
        }));
        // Make sure each waiter is queued before the next one.
        Task::delay(ms(5)).await.unwrap();
    }
    // A newcomer must not barge ahead of queued waiters.
    s.release().unwrap();
    assert!(!s.wait_async_with_timeout(TimeSpan::ZERO).await.unwrap());
    // Hand out one slot at a time so the recorded order is the grant order.
    for granted in 2..=5 {
        while order.lock().unwrap().len() < granted - 1 {
            Task::yield_().await;
        }
        s.release().unwrap();
    }
    Task::when_all(tasks).await.unwrap();
    assert_eq!(*order.lock().unwrap(), [0, 1, 2, 3, 4]);
    assert_eq!(s.current_count(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn limits_concurrency_under_contention() {
    let s = Arc::new(SemaphoreSlim::new(3));
    let inside = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let tasks = (0..200).map(|_| {
        let (s, inside, peak) = (s.clone(), inside.clone(), peak.clone());
        Task::run(async move {
            s.wait_async().await;
            let now = inside.fetch_add(1, Ordering::SeqCst) + 1;
            peak.fetch_max(now, Ordering::SeqCst);
            Task::yield_().await;
            inside.fetch_sub(1, Ordering::SeqCst);
            s.release()?;
            Ok(())
        })
    });
    Task::when_all(tasks).await.unwrap();
    assert!(peak.load(Ordering::SeqCst) <= 3);
    assert_eq!(s.current_count(), 3);
}

#[tokio::test]
async fn dropped_waiter_passes_its_slot_on() {
    let s = SemaphoreSlim::new(0);
    let waker = std::task::Waker::noop();
    let mut cx = std::task::Context::from_waker(waker);
    let mut first = Box::pin(s.wait_async());
    let mut second = Box::pin(s.wait_async());
    assert!(first.as_mut().poll(&mut cx).is_pending());
    assert!(second.as_mut().poll(&mut cx).is_pending());
    s.release().unwrap(); // handed to `first`
    drop(first); // ...which gives it to `second`
    assert!(second.as_mut().poll(&mut cx).is_ready());
    drop(second);
    // A queued waiter that is dropped simply leaves.
    let mut third = Box::pin(s.wait_async());
    assert!(third.as_mut().poll(&mut cx).is_pending());
    drop(third);
    s.release().unwrap();
    assert_eq!(s.current_count(), 1);
}

#[tokio::test]
async fn async_timeout_with_waiters() {
    let s = SemaphoreSlim::new(0);
    assert!(!s.wait_async_with_timeout(ms(10)).await.unwrap());
    let cts = CancellationTokenSource::with_delay(ms(10)).unwrap();
    let e = s.wait_async_with_token(&cts.token()).await.unwrap_err();
    assert_eq!(e.kind(), &ExceptionKind::OperationCanceledException);
    s.release().unwrap();
    s.wait_async_with_token(&CancellationToken::none()).await.unwrap();
    assert!(!s.wait_async_with_timeout_and_token(TimeSpan::ZERO, &CancellationToken::none()).await.unwrap());
}

#[test]
fn timer_fires_periodically_and_changes() {
    let ticks = Arc::new(AtomicUsize::new(0));
    let t = ticks.clone();
    let mut timer = Timer::new(
        move || {
            t.fetch_add(1, Ordering::SeqCst);
        },
        ms(1),
        ms(10),
    )
    .unwrap();
    std::thread::sleep(ms(80));
    let seen = ticks.load(Ordering::SeqCst);
    assert!(seen >= 3, "{seen}");
    // Stop it.
    assert!(timer.change(Timeout::INFINITE_TIME_SPAN, Timeout::INFINITE_TIME_SPAN).unwrap());
    std::thread::sleep(ms(20));
    let stopped = ticks.load(Ordering::SeqCst);
    std::thread::sleep(ms(40));
    assert_eq!(ticks.load(Ordering::SeqCst), stopped);
    timer.dispose();
    assert!(!timer.change(ms(1), ms(1)).unwrap());
    assert!(format!("{timer:?}").contains("disposed: true"));
}

#[test]
fn timer_argument_validation_and_drop() {
    let e = Timer::new(|| {}, TimeSpan::from_ticks(-5), TimeSpan::ZERO).unwrap_err();
    assert_eq!(e.param_name(), Some("dueTime"));
    let e = Timer::new(|| {}, TimeSpan::ZERO, TimeSpan::from_ticks(-5)).unwrap_err();
    assert_eq!(e.param_name(), Some("period"));

    let ticks = Arc::new(AtomicUsize::new(0));
    let t = ticks.clone();
    let timer = Timer::new(
        move || {
            t.fetch_add(1, Ordering::SeqCst);
        },
        ms(30),
        TimeSpan::ZERO,
    )
    .unwrap();
    drop(timer);
    std::thread::sleep(ms(60));
    assert_eq!(ticks.load(Ordering::SeqCst), 0, "dropping stops the timer");
}

#[tokio::test(flavor = "multi_thread")]
async fn timer_dispose_async_waits_for_callback() {
    let done = Arc::new(AtomicUsize::new(0));
    let d = done.clone();
    let mut timer = Timer::new(
        move || {
            std::thread::sleep(ms(30));
            d.fetch_add(1, Ordering::SeqCst);
        },
        TimeSpan::ZERO,
        TimeSpan::ZERO,
    )
    .unwrap();
    std::thread::sleep(ms(10)); // the callback is now running on the pool
    timer.dispose_async().await;
    assert_eq!(done.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn periodic_timer() {
    let mut timer = PeriodicTimer::new(ms(10)).unwrap();
    assert_eq!(timer.period(), TimeSpan::from(ms(10)));
    let start = Instant::now();
    assert!(timer.wait_for_next_tick_async().await);
    assert!(timer.wait_for_next_tick_async().await);
    assert!(start.elapsed() >= ms(18));

    // Missed ticks coalesce into one immediate tick.
    std::thread::sleep(ms(50));
    let start = Instant::now();
    assert!(timer.wait_for_next_tick_async().await);
    assert!(start.elapsed() < ms(5));

    timer.set_period(ms(5)).unwrap();
    assert!(timer.wait_for_next_tick_async().await);
    let cts = CancellationTokenSource::new();
    cts.cancel();
    assert!(timer.wait_for_next_tick_async_with_token(&cts.token()).await.is_err());
    timer.dispose();
    assert!(!timer.wait_for_next_tick_async().await);
    assert!(!timer.wait_for_next_tick_async_with_token(&CancellationToken::none()).await.unwrap());

    assert!(PeriodicTimer::new(TimeSpan::ZERO).is_err());
    assert!(PeriodicTimer::new(TimeSpan::from_ticks(9_999)).is_err());
    let mut infinite = PeriodicTimer::new(Timeout::INFINITE_TIME_SPAN).unwrap();
    let cts = CancellationTokenSource::with_delay(ms(10)).unwrap();
    let e = infinite.wait_for_next_tick_async_with_token(&cts.token()).await.unwrap_err();
    assert_eq!(e.kind(), &ExceptionKind::OperationCanceledException);
}

#[tokio::test]
async fn using_async_disposes_after_body() {
    struct Conn(Arc<Mutex<Vec<&'static str>>>);
    impl IAsyncDisposable for Conn {
        fn dispose_async(&mut self) -> rustnet_system::DisposeAsyncFuture<'_> {
            Box::pin(async move {
                Task::yield_().await;
                self.0.lock().unwrap().push("disposed");
            })
        }
    }
    let log = Arc::new(Mutex::new(Vec::new()));
    let n = using_async(Conn(log.clone()), async |c| {
        Task::delay(ms(1)).await.unwrap();
        c.0.lock().unwrap().push("used");
        42
    })
    .await;
    assert_eq!(n, 42);
    assert_eq!(*log.lock().unwrap(), ["used", "disposed"]);

    // `using_async` futures are Send, so they can run on the pool.
    let log2 = log.clone();
    Task::run(async move {
        using_async(Conn(log2), async |c| c.0.lock().unwrap().push("pool")).await;
        Ok(())
    })
    .await
    .unwrap();
}

use std::future::Future;

#[test]
fn timer_callbacks_never_overlap_across_change() {
    let active = Arc::new(AtomicUsize::new(0));
    let overlaps = Arc::new(AtomicUsize::new(0));
    let calls = Arc::new(AtomicUsize::new(0));
    let (a, o, c) = (active.clone(), overlaps.clone(), calls.clone());
    let timer = Timer::new(
        move || {
            if a.fetch_add(1, Ordering::SeqCst) > 0 {
                o.fetch_add(1, Ordering::SeqCst);
            }
            std::thread::sleep(ms(20));
            a.fetch_sub(1, Ordering::SeqCst);
            c.fetch_add(1, Ordering::SeqCst);
        },
        TimeSpan::ZERO,
        TimeSpan::ZERO,
    )
    .unwrap();
    std::thread::sleep(ms(5)); // first callback running
    timer.change(TimeSpan::ZERO, TimeSpan::ZERO).unwrap();
    std::thread::sleep(ms(80));
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_eq!(overlaps.load(Ordering::SeqCst), 0);
}

#[test]
fn stopping_a_timer_while_a_callback_runs_cancels_the_queued_one() {
    let calls = Arc::new(AtomicUsize::new(0));
    let c = calls.clone();
    let mut timer = Timer::new(
        move || {
            c.fetch_add(1, Ordering::SeqCst);
            std::thread::sleep(ms(30));
        },
        TimeSpan::ZERO,
        TimeSpan::ZERO,
    )
    .unwrap();
    std::thread::sleep(ms(5)); // first callback running
    timer.change(TimeSpan::ZERO, TimeSpan::ZERO).unwrap(); // queued behind it
    timer.change(Timeout::INFINITE_TIME_SPAN, TimeSpan::ZERO).unwrap(); // ...then stopped
    std::thread::sleep(ms(60));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    timer.dispose();
}

#[tokio::test(flavor = "multi_thread")]
async fn dispose_async_waits_for_callback_of_replaced_schedule() {
    let done = Arc::new(AtomicUsize::new(0));
    let d = done.clone();
    let mut timer = Timer::new(
        move || {
            std::thread::sleep(ms(30));
            d.fetch_add(1, Ordering::SeqCst);
        },
        TimeSpan::ZERO,
        TimeSpan::ZERO,
    )
    .unwrap();
    std::thread::sleep(ms(5));
    timer.change(TimeSpan::ZERO, TimeSpan::ZERO).unwrap();
    timer.dispose_async().await;
    assert_eq!(done.load(Ordering::SeqCst), 1);
}
