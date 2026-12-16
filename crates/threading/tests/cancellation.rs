use rustnet_system::{ExceptionKind, IDisposable, TimeSpan};
use rustnet_threading::{CancellationToken, CancellationTokenSource, Task, Timeout};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Barrier, Mutex};
use std::time::{Duration, Instant};

#[test]
fn none_and_preset_tokens() {
    let none = CancellationToken::none();
    assert!(!none.can_be_canceled());
    assert!(!none.is_cancellation_requested());
    assert_eq!(none, CancellationToken::default());
    assert_eq!(CancellationToken::new(false), none);
    let canceled = CancellationToken::new(true);
    assert!(canceled.can_be_canceled());
    assert!(canceled.is_cancellation_requested());
    let e = canceled.throw_if_cancellation_requested().unwrap_err();
    assert_eq!(e.kind(), &ExceptionKind::OperationCanceledException);
    assert_eq!(e.message(), "The operation was canceled.");
    // Registering on a canceled token runs the callback inline.
    let ran = Arc::new(AtomicUsize::new(0));
    let r = ran.clone();
    let _reg = canceled.register(move || {
        r.fetch_add(1, Ordering::SeqCst);
    });
    assert_eq!(ran.load(Ordering::SeqCst), 1);
    // Registering on None never runs it.
    let r = ran.clone();
    let _reg = none.register(move || {
        r.fetch_add(1, Ordering::SeqCst);
    });
    assert_eq!(ran.load(Ordering::SeqCst), 1);
}

#[test]
fn callbacks_run_once_newest_first() {
    let cts = CancellationTokenSource::new();
    let token = cts.token();
    assert_eq!(token, cts.token());
    assert_ne!(token, CancellationTokenSource::new().token());
    let order = Arc::new(Mutex::new(Vec::new()));
    let regs: Vec<_> = (0..3)
        .map(|i| {
            let order = order.clone();
            token.register(move || order.lock().unwrap().push(i))
        })
        .collect();
    cts.cancel();
    cts.cancel();
    assert!(token.is_cancellation_requested());
    assert!(cts.is_cancellation_requested());
    assert_eq!(*order.lock().unwrap(), [2, 1, 0]);
    // Already ran, so unregistering reports false.
    assert!(regs.into_iter().all(|r| !r.unregister()));
}

#[test]
fn dropping_registration_unregisters() {
    let cts = CancellationTokenSource::new();
    let ran = Arc::new(AtomicUsize::new(0));
    let r = ran.clone();
    let reg = cts.token().register(move || {
        r.fetch_add(1, Ordering::SeqCst);
    });
    assert_eq!(reg.token(), cts.token());
    drop(reg);
    let r = ran.clone();
    let reg2 = cts.token().register(move || {
        r.fetch_add(10, Ordering::SeqCst);
    });
    assert!(reg2.unregister());
    cts.cancel();
    assert_eq!(ran.load(Ordering::SeqCst), 0);
}

#[test]
fn panicking_callback_does_not_stop_others() {
    let cts = CancellationTokenSource::new();
    let ran = Arc::new(AtomicUsize::new(0));
    let r = ran.clone();
    let _a = cts.token().register(move || {
        r.fetch_add(1, Ordering::SeqCst);
    });
    let _b = cts.token().register(|| panic!("boom"));
    let r = ran.clone();
    let _c = cts.token().register(move || {
        r.fetch_add(1, Ordering::SeqCst);
    });
    let cancel = cts.clone();
    let result = std::panic::catch_unwind(move || cancel.cancel());
    assert!(result.is_err());
    assert_eq!(ran.load(Ordering::SeqCst), 2);
    assert!(cts.is_cancellation_requested());
}

#[test]
fn dispose_waits_for_running_callback_on_other_thread() {
    let cts = CancellationTokenSource::new();
    let started = Arc::new(Barrier::new(2));
    let finished = Arc::new(AtomicUsize::new(0));
    let (s, f) = (started.clone(), finished.clone());
    let mut reg = cts.token().register(move || {
        s.wait();
        std::thread::sleep(Duration::from_millis(50));
        f.store(1, Ordering::SeqCst);
    });
    let canceler = std::thread::spawn(move || cts.cancel());
    started.wait();
    reg.dispose(); // must block until the callback finishes
    assert_eq!(finished.load(Ordering::SeqCst), 1);
    canceler.join().unwrap();
}

#[test]
fn callback_may_drop_its_own_registration() {
    let cts = CancellationTokenSource::new();
    let slot: Arc<Mutex<Option<rustnet_threading::CancellationTokenRegistration>>> = Arc::default();
    let s = slot.clone();
    let reg = cts.token().register(move || {
        // Disposing from inside the callback must not deadlock.
        drop(s.lock().unwrap().take());
    });
    *slot.lock().unwrap() = Some(reg);
    cts.cancel();
    assert!(slot.lock().unwrap().is_none());
}

#[test]
fn linked_sources() {
    let a = CancellationTokenSource::new();
    let b = CancellationTokenSource::new();
    let linked = CancellationTokenSource::create_linked_token_source([&a.token(), &b.token()]);
    assert!(!linked.is_cancellation_requested());
    b.cancel();
    assert!(linked.is_cancellation_requested());
    assert!(!a.is_cancellation_requested());

    // Canceling the linked source does not cancel the parents.
    let p = CancellationTokenSource::new();
    let child = CancellationTokenSource::create_linked_token_source([&p.token(), &CancellationToken::none()]);
    child.cancel();
    assert!(!p.is_cancellation_requested());

    // Linking to an already canceled token cancels at once.
    let pre = CancellationTokenSource::create_linked_token_source([&CancellationToken::new(true)]);
    assert!(pre.is_cancellation_requested());
}

#[test]
fn dropped_linked_source_unregisters_from_parent() {
    let parent = CancellationTokenSource::new();
    for _ in 0..1000 {
        let child = CancellationTokenSource::create_linked_token_source([&parent.token()]);
        drop(child);
    }
    // Nothing left to run; cancel stays cheap and correct.
    parent.cancel();
    // A disposed linked source no longer follows its parent.
    let parent = CancellationTokenSource::new();
    let mut child = CancellationTokenSource::create_linked_token_source([&parent.token()]);
    child.dispose();
    parent.cancel();
    assert!(!child.is_cancellation_requested());
}

#[test]
fn cancel_after_and_with_delay() {
    let cts = CancellationTokenSource::with_delay(Duration::from_millis(20)).unwrap();
    let start = Instant::now();
    Task::run({
        let token = cts.token();
        async move {
            token.when_canceled().await;
            Ok(())
        }
    })
    .result()
    .unwrap();
    assert!(start.elapsed() >= Duration::from_millis(15));

    // Rescheduling replaces the earlier timer; infinite removes it.
    let cts = CancellationTokenSource::new();
    cts.cancel_after(Duration::from_millis(10)).unwrap();
    cts.cancel_after(Timeout::INFINITE_TIME_SPAN).unwrap();
    std::thread::sleep(Duration::from_millis(40));
    assert!(!cts.is_cancellation_requested());

    cts.cancel_after(TimeSpan::ZERO).unwrap();
    assert!(cts.is_cancellation_requested());

    let e = CancellationTokenSource::new().cancel_after(TimeSpan::from_ticks(-5)).unwrap_err();
    assert_eq!(e.kind(), &ExceptionKind::ArgumentOutOfRangeException);
    assert_eq!(e.param_name(), Some("delay"));
}

#[test]
fn try_reset() {
    let cts = CancellationTokenSource::new();
    let ran = Arc::new(AtomicUsize::new(0));
    let r = ran.clone();
    let _reg = cts.token().register(move || {
        r.fetch_add(1, Ordering::SeqCst);
    });
    cts.cancel_after(Duration::from_millis(10)).unwrap();
    assert!(cts.try_reset());
    std::thread::sleep(Duration::from_millis(40));
    assert!(!cts.is_cancellation_requested(), "timer stopped");
    cts.cancel();
    assert_eq!(ran.load(Ordering::SeqCst), 0, "callbacks removed");
    assert!(!cts.try_reset());
}

#[test]
fn when_canceled_survives_try_reset() {
    let cts = CancellationTokenSource::new();
    let token = cts.token();
    let waiter = Task::run(async move {
        token.when_canceled().await;
        Ok(())
    });
    std::thread::sleep(Duration::from_millis(10));
    assert!(cts.try_reset());
    cts.cancel();
    assert!(waiter.wait_async(Duration::from_secs(5)).result().is_ok());
}

#[test]
fn concurrent_register_and_cancel() {
    for _ in 0..200 {
        let cts = CancellationTokenSource::new();
        let ran = Arc::new(AtomicUsize::new(0));
        let threads: Vec<_> = (0..4)
            .map(|_| {
                let token = cts.token();
                let ran = ran.clone();
                std::thread::spawn(move || {
                    let mut regs = Vec::new();
                    for _ in 0..25 {
                        let ran = ran.clone();
                        regs.push(token.register(move || {
                            ran.fetch_add(1, Ordering::SeqCst);
                        }));
                    }
                    regs
                })
            })
            .collect();
        cts.cancel();
        let regs: Vec<_> = threads.into_iter().flat_map(|t| t.join().unwrap()).collect();
        // Every callback ran exactly once, before or after cancel started.
        assert_eq!(ran.load(Ordering::SeqCst), 100);
        drop(regs);
    }
}

#[test]
// Hashing uses the source's identity, which never changes.
#[allow(clippy::mutable_key_type)]
fn tokens_are_hashable_by_source() {
    use std::collections::HashSet;
    let cts = CancellationTokenSource::new();
    let set: HashSet<_> = [cts.token(), cts.token(), CancellationToken::none()].into_iter().collect();
    assert_eq!(set.len(), 2);
    assert!(format!("{:?}", cts.token()).contains("can_be_canceled: true"));
}
