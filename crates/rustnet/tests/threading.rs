//! The threading types are reachable under their .NET namespaces and through the prelude.

use rustnet::prelude::*;
use std::time::Duration;

#[test]
fn namespaces_resolve() {
    let t: rustnet::system::threading::tasks::Task<i32> = rustnet::system::threading::tasks::Task::from_result(1);
    assert!(t.is_completed());
    let _ = rustnet::system::threading::CancellationTokenSource::new();
    let _ = rustnet::system::threading::Timeout::INFINITE_TIME_SPAN;
    let _: Option<&dyn rustnet::system::IAsyncDisposable> = None;
}

#[test]
fn prelude_covers_implicit_usings() -> Result<()> {
    let cts = CancellationTokenSource::new();
    let token = cts.token();
    let semaphore = std::sync::Arc::new(SemaphoreSlim::new(1));
    let worker = Task::run({
        let semaphore = semaphore.clone();
        async move {
            semaphore.wait_async().await;
            let r = Task::delay_with_token(Timeout::INFINITE_TIME_SPAN, &token).await;
            semaphore.release()?;
            r
        }
    });
    std::thread::sleep(Duration::from_millis(10));
    cts.cancel();
    let err = worker.result().unwrap_err();
    assert!(err.is(&ExceptionKind::OperationCanceledException));
    assert_eq!(semaphore.current_count(), 1);
    let v: ValueTask<i32> = ValueTask::from_result(2);
    assert_eq!(v.result()?, 2);
    Ok(())
}

#[test]
fn channels_namespace() -> Result<()> {
    use rustnet::system::threading::channels::{BoundedChannelFullMode, BoundedChannelOptions, Channel};
    let options = BoundedChannelOptions::new(2)?.with_full_mode(BoundedChannelFullMode::DropOldest);
    let Channel { reader, writer } = Channel::create_bounded_with_options(options);
    for i in 0..3 {
        writer.try_write(i).ok();
    }
    writer.complete()?;
    let total = Task::run(async move {
        let mut sum = 0;
        while reader.wait_to_read_async().await? {
            while let Some(i) = reader.try_read() {
                sum += i;
            }
        }
        Ok(sum)
    });
    assert_eq!(total.result()?, 3);
    Ok(())
}
