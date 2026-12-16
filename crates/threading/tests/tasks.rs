use rustnet_system::{Exception, ExceptionKind, Result, TimeSpan};
use rustnet_threading::{
    CancellationToken, CancellationTokenSource, Task, TaskCompletionSource, TaskStatus, Timeout, ValueTask,
};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

#[test]
fn completed_tasks() {
    let mut t = Task::from_result(5);
    assert_eq!(t.status(), TaskStatus::RanToCompletion);
    assert!(t.is_completed() && t.is_completed_successfully());
    assert!(t.exception().is_none());
    assert_eq!(t.result().unwrap(), 5);

    let mut f: Task<i32> = Task::from_exception(Exception::format("bad"));
    assert!(f.is_faulted());
    assert_eq!(f.exception().unwrap().kind(), &ExceptionKind::FormatException);
    assert_eq!(f.wait().unwrap_err().kind(), &ExceptionKind::FormatException);
    assert_eq!(f.result().unwrap_err().message(), "bad");

    let c: Task<i32> = Task::from_canceled();
    assert!(c.is_canceled());
    assert_eq!(c.result().unwrap_err().kind(), &ExceptionKind::TaskCanceledException);

    assert!(Task::completed_task().is_completed_successfully());
    let from: Task<()> = Exception::timeout().into();
    assert!(from.is_faulted());
}

#[test]
fn run_from_sync_code_uses_pool() {
    let t = Task::run(async { Ok(std::thread::current().name().map(str::to_owned)) });
    assert_eq!(t.result().unwrap().as_deref(), Some("rustnet-threadpool"));
}

#[tokio::test(flavor = "multi_thread")]
async fn run_inside_tokio_uses_current_runtime() {
    let t = Task::run(async { Ok(tokio::runtime::Handle::current().id()) });
    assert_eq!(t.await.unwrap(), tokio::runtime::Handle::current().id());
}

#[tokio::test]
async fn run_on_current_thread_runtime() {
    let t = Task::run(async {
        Task::delay(ms(1)).await?;
        Ok(7)
    });
    assert_eq!(t.await.unwrap(), 7);
}

#[test]
fn statuses_follow_lifecycle() {
    let tcs = TaskCompletionSource::<()>::new();
    let gate = tcs.task();
    let started = Arc::new(AtomicUsize::new(0));
    let s = started.clone();
    let mut t = Task::run(async move {
        s.store(1, Ordering::SeqCst);
        gate.await?;
        Ok(1)
    });
    let begin = Instant::now();
    while started.load(Ordering::SeqCst) == 0 {
        assert!(begin.elapsed() < Duration::from_secs(10));
        std::thread::sleep(ms(1));
    }
    assert_eq!(t.status(), TaskStatus::Running);
    assert!(!t.is_completed());
    assert!(t.exception().is_none());
    assert!(!t.wait_with_timeout(ms(5)).unwrap());
    tcs.set_result(()).unwrap();
    assert!(t.wait_with_timeout(Timeout::INFINITE_TIME_SPAN).unwrap());
    assert_eq!(t.status(), TaskStatus::RanToCompletion);
    assert_eq!(t.result().unwrap(), 1);
}

#[test]
fn exceptions_fault_and_cancellations_cancel() {
    let faulted = Task::<()>::run(async { Err(Exception::invalid_operation("nope")) });
    let canceled = Task::<()>::run(async { Err(Exception::operation_canceled()) });
    let mut both = [faulted, canceled];
    let e = Task::wait_all(&mut both).unwrap_err();
    assert_eq!(e.kind(), &ExceptionKind::InvalidOperationException);
    let [faulted, canceled] = both;
    assert_eq!(faulted.status(), TaskStatus::Faulted);
    assert_eq!(canceled.status(), TaskStatus::Canceled);
    // Awaiting a task canceled by an OperationCanceledException rethrows that exception.
    assert_eq!(canceled.result().unwrap_err().kind(), &ExceptionKind::OperationCanceledException);
}

#[test]
fn panics_fault_the_task() {
    let mut t = Task::<()>::run(async { panic!("kaboom") });
    let e = t.wait().unwrap_err();
    assert!(e.message().contains("kaboom"), "{e}");
    assert!(t.is_faulted());
    let b = Task::<()>::run_blocking(|| panic!("{}", String::from("owned")));
    assert!(b.result().unwrap_err().message().contains("owned"));
}

#[test]
fn run_blocking_runs_off_the_async_workers() {
    let t = Task::run_blocking(|| {
        std::thread::sleep(ms(5));
        Ok(std::thread::current().name().map(str::to_owned))
    });
    assert_eq!(t.result().unwrap().as_deref(), Some("rustnet-threadpool"));
}

#[test]
fn run_with_token_skips_canceled_work() {
    let ran = Arc::new(AtomicUsize::new(0));
    let r = ran.clone();
    let t = Task::run_with_token(
        async move {
            r.fetch_add(1, Ordering::SeqCst);
            Ok(())
        },
        &CancellationToken::new(true),
    );
    assert!(t.is_canceled());
    std::thread::sleep(ms(10));
    assert_eq!(ran.load(Ordering::SeqCst), 0);

    let cts = CancellationTokenSource::new();
    let ok = Task::run_with_token(async { Ok(3) }, &cts.token());
    assert_eq!(ok.result().unwrap(), 3);
}

#[test]
fn delay() {
    let start = Instant::now();
    Task::delay(ms(30)).result().unwrap();
    assert!(start.elapsed() >= ms(30));

    let mut t = Task::delay(ms(10));
    assert_eq!(t.status(), TaskStatus::WaitingForActivation);
    t.wait().unwrap();
    assert_eq!(t.status(), TaskStatus::RanToCompletion);

    assert!(Task::delay(Duration::ZERO).is_completed_successfully());
    assert!(Task::delay(TimeSpan::ZERO).is_completed_successfully());
    let bad = Task::delay(TimeSpan::from_ticks(-2));
    assert!(bad.is_faulted());
    assert_eq!(bad.result().unwrap_err().param_name(), Some("delay"));
}

#[test]
fn delay_with_token() {
    let cts = CancellationTokenSource::new();
    let mut t = Task::delay_with_token(Timeout::INFINITE_TIME_SPAN, &cts.token());
    assert!(!t.wait_with_timeout(ms(10)).unwrap());
    cts.cancel();
    assert!(t.is_canceled(), "status reflects cancellation before polling");
    assert_eq!(t.result().unwrap_err().kind(), &ExceptionKind::TaskCanceledException);
    assert!(Task::delay_with_token(ms(5), &CancellationToken::new(true)).is_canceled());
}

#[test]
fn when_all_collects_in_order() {
    let tasks = (0..50u64).map(|i| {
        Task::run(async move {
            Task::delay(ms(50 - i)).await?;
            Ok(i)
        })
    });
    let all = Task::when_all(tasks);
    assert_eq!(all.result().unwrap(), (0..50).collect::<Vec<_>>());
    assert_eq!(Task::<u8>::when_all([]).result().unwrap(), Vec::<u8>::new());
}

#[test]
fn when_all_waits_for_everything_and_reports_first_fault() {
    let finished = Arc::new(AtomicUsize::new(0));
    let f = finished.clone();
    let slow = Task::run(async move {
        Task::delay(ms(40)).await?;
        f.fetch_add(1, Ordering::SeqCst);
        Ok(1)
    });
    let canceled = Task::from_canceled();
    let fault1 = Task::from_exception(Exception::format("first"));
    let fault2 = Task::from_exception(Exception::timeout());
    let mut all = Task::when_all([slow, canceled, fault1, fault2]);
    let e = all.wait().unwrap_err();
    assert_eq!(finished.load(Ordering::SeqCst), 1, "WhenAll waits for every task");
    assert_eq!(e.message(), "first");
    assert_eq!(all.status(), TaskStatus::Faulted);

    let only_canceled = Task::when_all([Task::from_result(1), Task::from_canceled()]);
    assert_eq!(only_canceled.status(), TaskStatus::Canceled);
    assert_eq!(only_canceled.result().unwrap_err().kind(), &ExceptionKind::TaskCanceledException);
}

#[test]
fn when_any_returns_first_index() {
    let mut tasks = vec![
        Task::run(async {
            Task::delay(Duration::from_secs(30)).await?;
            Ok("slow")
        }),
        Task::run(async {
            Task::delay(ms(5)).await?;
            Ok("fast")
        }),
    ];
    let i = Task::wait_any(&mut tasks).unwrap();
    assert_eq!(i, 1);
    assert!(tasks[1].is_completed());
    assert_eq!(tasks.swap_remove(1).result().unwrap(), "fast");
    assert!(!tasks[0].is_completed());

    let e = Task::<()>::wait_any(&mut []).unwrap_err();
    assert_eq!(e.kind(), &ExceptionKind::ArgumentException);
}

#[test]
fn wait_async_timeout_and_token() {
    let never = || Task::delay(Timeout::INFINITE_TIME_SPAN);
    let e = never().wait_async(ms(10)).result().unwrap_err();
    assert_eq!(e.kind(), &ExceptionKind::TimeoutException);
    assert_eq!(e.message(), "The operation has timed out.");

    let cts = CancellationTokenSource::with_delay(ms(10)).unwrap();
    let e = never().wait_async_with_token(&cts.token()).result().unwrap_err();
    assert_eq!(e.kind(), &ExceptionKind::TaskCanceledException);

    let fast = Task::run(async {
        Task::delay(ms(1)).await?;
        Ok(9)
    });
    assert_eq!(
        fast.wait_async_with_timeout_and_token(Duration::from_secs(10), &cts.token()).result().unwrap_err().kind(),
        &ExceptionKind::TaskCanceledException,
        "token already canceled"
    );

    let fast = Task::run(async { Ok(9) });
    assert_eq!(fast.wait_async(Duration::from_secs(10)).result().unwrap(), 9);
    assert!(never().wait_async(TimeSpan::ZERO).is_faulted());
    assert!(Task::from_result(1).wait_async(TimeSpan::ZERO).is_completed_successfully());
    assert_eq!(never().wait_async(TimeSpan::from_ticks(-7)).result().unwrap_err().param_name(), Some("timeout"));
}

#[test]
fn continue_with_runs_after_completion() {
    let t = Task::<i32>::run(async { Err(Exception::format("x")) });
    let c = t.continue_with(|mut antecedent| {
        let faulted = antecedent.is_faulted();
        let message = antecedent.exception().map(Exception::message);
        Ok((faulted, message))
    });
    assert_eq!(c.result().unwrap(), (true, Some("x".to_owned())));

    let t = Task::run(async { Ok(20) });
    let c = t.continue_with(|t| Ok(t.result()? + 1));
    assert_eq!(c.result().unwrap(), 21);
}

#[test]
fn continuation_runs_without_being_awaited() {
    let ran = Arc::new(AtomicUsize::new(0));
    let r = ran.clone();
    drop(Task::delay(ms(1)).continue_with(move |_| {
        r.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }));
    let start = Instant::now();
    while ran.load(Ordering::SeqCst) == 0 {
        assert!(start.elapsed() < Duration::from_secs(5));
        std::thread::sleep(ms(1));
    }
}

#[test]
fn task_completion_source() {
    let tcs = TaskCompletionSource::new();
    assert_eq!(tcs.status(), TaskStatus::WaitingForActivation);
    let t = tcs.task();
    let other = tcs.clone();
    std::thread::spawn(move || {
        std::thread::sleep(ms(5));
        other.set_result("done").unwrap();
    });
    assert_eq!(t.result().unwrap(), "done");
    assert!(!tcs.try_set_result("again"));
    let e = tcs.set_exception(Exception::timeout()).unwrap_err();
    assert_eq!(e.kind(), &ExceptionKind::InvalidOperationException);
    assert!(tcs.set_canceled().is_err());

    let tcs = TaskCompletionSource::<u8>::new();
    tcs.set_canceled().unwrap();
    assert!(tcs.task().is_canceled());
    let tcs = TaskCompletionSource::<u8>::new();
    assert!(tcs.try_set_exception(Exception::format("f")));
    assert!(tcs.task().is_faulted());
}

#[test]
#[should_panic(expected = "single owner")]
fn task_completion_source_task_is_single_owner() {
    let tcs = TaskCompletionSource::<u8>::new();
    let _a = tcs.task();
    let _b = tcs.clone().task();
}

#[test]
fn value_task() {
    let v = ValueTask::from_result(3);
    assert!(v.is_completed_successfully());
    assert_eq!(v.result().unwrap(), 3);
    let v: ValueTask<i32> = Task::run(async { Ok(4) }).into();
    let t: Task<i32> = v.into();
    assert_eq!(t.result().unwrap(), 4);
    assert!(ValueTask::<()>::from_canceled().is_canceled());
    assert!(ValueTask::<()>::from_exception(Exception::timeout()).is_faulted());
    assert!(ValueTask::completed_task().is_completed());
}

#[tokio::test]
async fn awaiting_value_task_and_yield() {
    let v = ValueTask::from_task(Task::run(async {
        Task::yield_().await;
        Ok("y")
    }));
    assert_eq!(v.await.unwrap(), "y");
}

#[test]
#[should_panic(expected = "already taken")]
fn result_can_be_taken_once() {
    let mut t = Task::from_result(1);
    let waker = std::task::Waker::noop();
    let mut cx = std::task::Context::from_waker(waker);
    let _ = std::pin::Pin::new(&mut t).poll(&mut cx);
    let _ = std::pin::Pin::new(&mut t).poll(&mut cx);
}

#[test]
fn many_concurrent_tasks() -> Result<()> {
    let counter = Arc::new(AtomicUsize::new(0));
    let tasks = (0..10_000).map(|_| {
        let counter = counter.clone();
        Task::run(async move {
            Task::yield_().await;
            Ok(counter.fetch_add(1, Ordering::Relaxed))
        })
    });
    let results = Task::when_all(tasks).result()?;
    assert_eq!(results.len(), 10_000);
    assert_eq!(counter.load(Ordering::Relaxed), 10_000);
    Ok(())
}

#[test]
fn debug_formats() {
    assert_eq!(format!("{:?}", Task::from_result(1)), "Task { status: RanToCompletion }");
    assert!(format!("{:?}", TaskCompletionSource::<u8>::new()).contains("WaitingForActivation"));
}

use std::future::Future;

#[test]
fn blocking_on_a_task_from_inside_a_pool_task_does_not_hang() {
    let outer = Task::run(async {
        let inner = Task::run(async { Ok(1) });
        // Sync-over-async on a pool worker: the freshly spawned task must still run.
        let v = inner.result()?;
        let mut more = Task::run(async { Ok(2) });
        more.wait()?;
        Ok(v + more.result()?)
    });
    assert_eq!(outer.wait_async(Duration::from_secs(10)).result().unwrap(), 3);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn blocking_after_exhausting_the_coop_budget_returns() {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    for i in 0..1000 {
        tx.send(i).unwrap();
    }
    for _ in 0..1000 {
        rx.recv().await.unwrap();
    }
    let done = Task::run(async { Ok(5) });
    std::thread::sleep(ms(10));
    assert_eq!(done.result().unwrap(), 5);
}
