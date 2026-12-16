use rustnet_system::{Exception, ExceptionKind, Result};
use rustnet_threading::{
    BoundedChannelFullMode, BoundedChannelOptions, CancellationToken, CancellationTokenSource, Channel, ChannelReader,
    Task, TaskStatus, UnboundedChannelOptions,
};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

fn cx() -> Context<'static> {
    Context::from_waker(Waker::noop())
}

fn poll<F: Future + Unpin>(f: &mut F) -> Poll<F::Output> {
    Pin::new(f).poll(&mut cx())
}

async fn collect<T>(reader: &ChannelReader<T>) -> Result<Vec<T>> {
    let mut stream = reader.read_all_async();
    let mut items = Vec::new();
    while let Some(item) = std::future::poll_fn(|cx| Pin::new(&mut stream).poll_next(cx)).await {
        items.push(item?);
    }
    Ok(items)
}

use futures_core::Stream;

#[test]
fn unbounded_basics() {
    let ch = Channel::create_unbounded();
    assert!(ch.reader.can_count() && ch.reader.can_peek());
    assert_eq!(ch.reader.try_read(), None);
    for i in 0..5 {
        ch.writer.try_write(i).unwrap();
    }
    assert_eq!(ch.reader.count(), 5);
    assert_eq!(ch.reader.try_peek(), Some(0));
    assert_eq!(ch.reader.try_read(), Some(0));
    ch.writer.complete().unwrap();
    assert_eq!(ch.writer.complete().unwrap_err().kind(), &ExceptionKind::ChannelClosedException);
    assert!(!ch.writer.try_complete());
    assert_eq!(ch.writer.try_write(9), Err(9));
    // Completed channels still drain.
    let mut rest = Vec::new();
    while let Some(i) = ch.reader.try_read() {
        rest.push(i);
    }
    assert_eq!(rest, [1, 2, 3, 4]);
    let e = Task::run({
        let reader = ch.reader.clone();
        async move { reader.read_async().await }
    })
    .result()
    .unwrap_err();
    assert_eq!(e.kind(), &ExceptionKind::ChannelClosedException);
    assert_eq!(e.message(), "The channel has been closed.");
    let _ = Channel::<u8>::create_unbounded_with_options(UnboundedChannelOptions::default());
}

#[test]
fn bounded_validation() {
    assert_eq!(Channel::<u8>::create_bounded(0).unwrap_err().param_name(), Some("capacity"));
    let mut o = BoundedChannelOptions::new(3).unwrap();
    assert_eq!(o.capacity(), 3);
    assert!(o.set_capacity(0).is_err());
    assert!(BoundedChannelOptions::new(0).is_err());
    o.set_capacity(5).unwrap();
    assert_eq!(o.full_mode, BoundedChannelFullMode::Wait);
}

#[test]
fn bounded_wait_mode_blocks_and_hands_off_in_order() {
    let ch = Channel::create_bounded(2).unwrap();
    ch.writer.try_write(1).unwrap();
    ch.writer.try_write(2).unwrap();
    assert_eq!(ch.writer.try_write(3), Err(3));
    let mut w3 = ch.writer.write_async(3);
    let mut w4 = ch.writer.write_async(4);
    assert!(poll(&mut w3).is_pending());
    assert!(poll(&mut w4).is_pending());
    // try_write cannot barge ahead of queued writers.
    assert_eq!(ch.writer.try_write(99), Err(99));
    let mut wait_write = ch.writer.wait_to_write_async();
    assert!(poll(&mut wait_write).is_pending());

    assert_eq!(ch.reader.try_read(), Some(1));
    assert!(matches!(poll(&mut w3), Poll::Ready(Ok(()))));
    assert!(poll(&mut w4).is_pending());
    assert_eq!(ch.reader.try_read(), Some(2));
    assert!(matches!(poll(&mut w4), Poll::Ready(Ok(()))));
    assert_eq!(ch.reader.try_read(), Some(3));
    assert!(matches!(poll(&mut wait_write), Poll::Ready(Ok(true))));
    assert_eq!(ch.reader.try_read(), Some(4));
    assert_eq!(ch.reader.try_read(), None);
}

#[test]
fn dropped_writer_withdraws_its_item() {
    let ch = Channel::create_bounded(1).unwrap();
    ch.writer.try_write("a").unwrap();
    let mut w = ch.writer.write_async("b");
    assert!(poll(&mut w).is_pending());
    drop(w);
    assert_eq!(ch.reader.try_read(), Some("a"));
    assert_eq!(ch.reader.try_read(), None);
}

#[test]
fn completion_fails_blocked_writers() {
    let ch = Channel::create_bounded(1).unwrap();
    ch.writer.try_write(1).unwrap();
    let mut w = ch.writer.write_async(2);
    assert!(poll(&mut w).is_pending());
    ch.writer.complete_with_exception(Exception::format("boom")).unwrap();
    match poll(&mut w) {
        Poll::Ready(Err(e)) => {
            assert_eq!(e.kind(), &ExceptionKind::ChannelClosedException);
            assert_eq!(e.inner_exception().unwrap().message(), "boom");
        }
        other => panic!("{other:?}"),
    }
    drop(w);
    let mut wait = ch.writer.wait_to_write_async();
    assert!(matches!(poll(&mut wait), Poll::Ready(Err(_))));
}

#[test]
fn drop_modes() {
    let dropped = Arc::new(Mutex::new(Vec::new()));
    let make = |mode| {
        let d = dropped.clone();
        Channel::create_bounded_with_item_dropped(
            BoundedChannelOptions::new(2).unwrap().with_full_mode(mode),
            move |item: i32| d.lock().unwrap().push(item),
        )
    };
    let drain = |ch: &Channel<i32>| {
        let mut v = Vec::new();
        while let Some(i) = ch.reader.try_read() {
            v.push(i);
        }
        v
    };
    for (mode, kept, lost) in [
        (BoundedChannelFullMode::DropNewest, vec![1, 3], vec![2]),
        (BoundedChannelFullMode::DropOldest, vec![2, 3], vec![1]),
        (BoundedChannelFullMode::DropWrite, vec![1, 2], vec![3]),
    ] {
        dropped.lock().unwrap().clear();
        let ch = make(mode);
        for i in 1..=3 {
            ch.writer.try_write(i).unwrap();
        }
        assert_eq!(drain(&ch), kept, "{mode:?}");
        assert_eq!(*dropped.lock().unwrap(), lost, "{mode:?}");
        // Drop modes always have room to write.
        let mut wait = ch.writer.wait_to_write_async();
        assert!(matches!(poll(&mut wait), Poll::Ready(Ok(true))));
    }
    // No callback is fine too.
    let ch = Channel::create_bounded_with_options(
        BoundedChannelOptions::new(1).unwrap().with_full_mode(BoundedChannelFullMode::DropOldest),
    );
    ch.writer.try_write(1).unwrap();
    ch.writer.try_write(2).unwrap();
    assert_eq!(ch.reader.try_read(), Some(2));
}

#[test]
fn readers_wake_and_pass_on_wakeups() {
    let ch = Channel::create_unbounded();
    let mut r1 = ch.reader.read_async();
    let mut r2 = ch.reader.read_async();
    assert!(poll(&mut r1).is_pending());
    assert!(poll(&mut r2).is_pending());
    ch.writer.try_write(10).unwrap(); // wakes r1
    drop(r1); // r1 leaves without reading: r2 must be able to read
    assert!(matches!(poll(&mut r2), Poll::Ready(Ok(10))));
}

#[test]
fn wait_to_read_semantics() {
    let ch = Channel::create_unbounded();
    let mut w = ch.reader.wait_to_read_async();
    assert!(poll(&mut w).is_pending());
    ch.writer.try_write(1).unwrap();
    assert!(matches!(poll(&mut w), Poll::Ready(Ok(true))));
    assert_eq!(ch.reader.try_read(), Some(1));
    ch.writer.complete().unwrap();
    let mut w = ch.reader.wait_to_read_async();
    assert!(matches!(poll(&mut w), Poll::Ready(Ok(false))));

    let ch = Channel::<u8>::create_unbounded();
    ch.writer.complete_with_exception(Exception::timeout()).unwrap();
    let mut w = ch.reader.wait_to_read_async();
    match poll(&mut w) {
        Poll::Ready(Err(e)) => assert_eq!(e.kind(), &ExceptionKind::TimeoutException),
        other => panic!("{other:?}"),
    }
}

#[test]
fn completion_task() {
    let ch = Channel::create_unbounded();
    let mut completion = ch.reader.completion();
    assert!(!completion.is_completed());
    ch.writer.try_write(1).unwrap();
    ch.writer.complete().unwrap();
    assert!(!completion.is_completed(), "not drained yet");
    assert!(!completion.wait_with_timeout(Duration::from_millis(5)).unwrap());
    assert_eq!(ch.reader.try_read(), Some(1));
    assert_eq!(completion.status(), TaskStatus::RanToCompletion);
    completion.result().unwrap();

    let ch = Channel::<u8>::create_unbounded();
    ch.writer.complete_with_exception(Exception::format("bad")).unwrap();
    let c = ch.reader.completion();
    assert!(c.is_faulted());
    assert_eq!(c.result().unwrap_err().message(), "bad");

    let ch = Channel::<u8>::create_unbounded();
    ch.writer.complete_with_exception(Exception::operation_canceled()).unwrap();
    assert!(ch.reader.completion().is_canceled());
    // A cancellation error reaches readers as is.
    let e = Task::run({
        let r = ch.reader.clone();
        async move { r.read_async().await }
    })
    .result()
    .unwrap_err();
    assert_eq!(e.kind(), &ExceptionKind::OperationCanceledException);
}

#[test]
fn tokens() {
    let ch = Channel::<u8>::create_bounded(1).unwrap();
    let cts = CancellationTokenSource::with_delay(Duration::from_millis(10)).unwrap();
    let (reader, writer) = (ch.reader.clone(), ch.writer.clone());
    let token = cts.token();
    let r = Task::run(async move {
        let e = reader.read_async_with_token(&token).await.unwrap_err();
        assert_eq!(e.kind(), &ExceptionKind::OperationCanceledException);
        assert!(reader.wait_to_read_async_with_token(&token).await.is_err());
        writer.write_async_with_token(1, &CancellationToken::none()).await?;
        let e = writer.write_async_with_token(2, &token).await.unwrap_err();
        assert_eq!(e.kind(), &ExceptionKind::OperationCanceledException);
        assert!(writer.wait_to_write_async_with_token(&token).await.is_err());
        assert_eq!(reader.read_async_with_token(&CancellationToken::none()).await?, 1);
        assert!(writer.wait_to_write_async_with_token(&CancellationToken::none()).await?);
        Ok(())
    });
    r.result().unwrap();
    assert_eq!(ch.reader.try_read(), None, "the canceled write did not happen");
}

#[test]
fn read_all_async_streams_until_completion() {
    let ch = Channel::create_bounded(4).unwrap();
    let writer = ch.writer.clone();
    let producer = Task::run(async move {
        for i in 0..1000 {
            writer.write_async(i).await?;
        }
        writer.complete()
    });
    let reader = ch.reader.clone();
    let items = Task::run(async move { collect(&reader).await }).result().unwrap();
    producer.result().unwrap();
    assert_eq!(items, (0..1000).collect::<Vec<_>>());

    let ch = Channel::create_unbounded();
    ch.writer.try_write(1).unwrap();
    ch.writer.complete_with_exception(Exception::format("x")).unwrap();
    let reader = ch.reader.clone();
    let e = Task::run(async move { collect(&reader).await }).result().unwrap_err();
    assert_eq!(e.kind(), &ExceptionKind::FormatException);
}

#[test]
fn dropping_all_writers_completes_the_channel() {
    let Channel { reader, writer } = Channel::create_unbounded();
    let w2 = writer.clone();
    w2.try_write(5).unwrap();
    drop(writer);
    assert!(reader.completion().wait_with_timeout(Duration::ZERO).is_ok());
    drop(w2);
    let items = Task::run(async move { collect(&reader).await }).result().unwrap();
    assert_eq!(items, [5]);
}

#[test]
fn dropping_all_readers_stops_writers_but_complete_still_works() {
    let (reader, writer) = Channel::create_bounded(1).unwrap().into_parts();
    let completion = reader.completion();
    writer.try_write(1).unwrap();
    let mut blocked = writer.write_async(2);
    assert!(poll(&mut blocked).is_pending());
    drop(reader);
    match poll(&mut blocked) {
        Poll::Ready(Err(e)) => assert_eq!(e.kind(), &ExceptionKind::ChannelClosedException),
        other => panic!("{other:?}"),
    }
    drop(blocked);
    assert_eq!(writer.try_write(3), Err(3));
    let mut wait = writer.wait_to_write_async();
    assert!(matches!(poll(&mut wait), Poll::Ready(Ok(false))));
    drop(wait);
    // The producer's usual `complete()?` does not fail because the consumer left.
    writer.complete().unwrap();
    // Queued items were discarded, so Completion can finish.
    assert!(completion.wait_async(Duration::from_secs(5)).result().is_ok());
}

#[test]
fn blocked_writer_cannot_slip_in_after_completion() {
    let ch = Channel::create_bounded(1).unwrap();
    ch.writer.try_write(1).unwrap();
    let mut w = ch.writer.write_async(2);
    assert!(poll(&mut w).is_pending());
    ch.writer.complete().unwrap();
    // The reader drains before the writer polls again.
    assert_eq!(ch.reader.try_read(), Some(1));
    assert_eq!(ch.reader.try_read(), None);
    assert!(matches!(poll(&mut w), Poll::Ready(Err(_))));
    assert!(ch.reader.completion().is_completed_successfully());
}

#[test]
fn rejected_items_are_dropped_outside_the_lock() {
    // An item whose Drop uses the channel would deadlock if dropped under its lock.
    struct Job(ChannelReader<Job>);
    impl Drop for Job {
        fn drop(&mut self) {
            let _ = self.0.count();
        }
    }
    let ch = Channel::create_bounded(1).unwrap();
    ch.writer.try_write(Job(ch.reader.clone())).ok().unwrap();
    let mut w = ch.writer.write_async(Job(ch.reader.clone()));
    assert!(poll(&mut w).is_pending());
    ch.writer.complete().unwrap();
    assert!(matches!(poll(&mut w), Poll::Ready(Err(_))));
    drop(w);
    let mut late = ch.writer.write_async(Job(ch.reader.clone()));
    assert!(matches!(poll(&mut late), Poll::Ready(Err(_))));
    drop(late);
    drop(ch.reader.try_read());
}

#[test]
fn an_idle_read_all_stream_does_not_swallow_wakeups() {
    let ch = Channel::create_unbounded();
    let mut stream = ch.reader.read_all_async();
    assert!(Pin::new(&mut stream).poll_next(&mut cx()).is_pending());
    // The stream's owner is now busy elsewhere; another reader waits.
    let mut r = ch.reader.read_async();
    assert!(poll(&mut r).is_pending());
    let woken = Arc::new(std::sync::atomic::AtomicBool::new(false));
    struct Flag(Arc<std::sync::atomic::AtomicBool>);
    impl std::task::Wake for Flag {
        fn wake(self: Arc<Self>) {
            self.0.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }
    let waker = Waker::from(Arc::new(Flag(woken.clone())));
    assert!(Pin::new(&mut r).poll(&mut Context::from_waker(&waker)).is_pending());
    ch.writer.try_write(7).unwrap();
    assert!(woken.load(std::sync::atomic::Ordering::SeqCst), "the waiting reader was woken");
    assert!(matches!(poll(&mut r), Poll::Ready(Ok(7))));
}

#[test]
fn canceled_write_with_token_is_withdrawn() {
    let ch = Channel::create_bounded(1).unwrap();
    ch.writer.try_write(1).unwrap();
    let cts = CancellationTokenSource::new();
    let writer = ch.writer.clone();
    let token = cts.token();
    let t = Task::run(async move { writer.write_async_with_token(2, &token).await });
    std::thread::sleep(Duration::from_millis(20));
    cts.cancel();
    let e = t.result().unwrap_err();
    assert_eq!(e.kind(), &ExceptionKind::OperationCanceledException);
    assert_eq!(ch.reader.try_read(), Some(1));
    assert_eq!(ch.reader.try_read(), None, "the canceled item was not written");
}

#[test]
fn many_producers_many_consumers() {
    let ch = Channel::create_bounded(8).unwrap();
    let producers: Vec<_> = (0..8)
        .map(|p| {
            let w = ch.writer.clone();
            Task::run(async move {
                for i in 0..1000 {
                    w.write_async(p * 1000 + i).await?;
                }
                Ok(())
            })
        })
        .collect();
    let consumers: Vec<_> = (0..4)
        .map(|_| {
            let r = ch.reader.clone();
            Task::run(async move {
                let mut got = Vec::new();
                while let Ok(i) = r.read_async().await {
                    got.push(i);
                }
                Ok(got)
            })
        })
        .collect();
    Task::when_all(producers).result().unwrap();
    ch.writer.complete().unwrap();
    let mut all: Vec<i32> = Task::when_all(consumers).result().unwrap().into_iter().flatten().collect();
    all.sort_unstable();
    assert_eq!(all, (0..8000).collect::<Vec<_>>());
}

#[test]
fn debug_formats() {
    let ch = Channel::<u8>::create_unbounded();
    let s = format!("{ch:?}");
    assert!(s.contains("count: 0") && s.contains("completed: false"), "{s}");
}
