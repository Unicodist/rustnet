use rustnet_linq_async::prelude::*;
use rustnet_system::ExceptionKind;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

/// An async source that sleeps before every element, so every operator is
/// exercised across real `Pending` polls.
fn slow(items: Vec<i32>) -> impl IAsyncEnumerable<Item = i32> {
    async_enumerable(async move |mut y| {
        for x in items {
            tokio::time::sleep(Duration::from_micros(50)).await;
            y.yield_return(x).await;
        }
    })
}

fn is_send<T: Send>(_: &T) {}

#[tokio::test]
async fn filtering_and_projection() {
    let v = slow(vec![1, 2, 3, 4, 5, 6]).where_(|x| x % 2 == 0).select(|x| x * 10).to_array_async().await;
    assert_eq!(v, [20, 40, 60]);

    let v = slow(vec![5, 6, 7]).where_with_index(|_, i| i != 1).to_array_async().await;
    assert_eq!(v, [5, 7]);

    let v = slow(vec![5, 6]).select_with_index(|x, i| (i, x)).to_array_async().await;
    assert_eq!(v, [(0, 5), (1, 6)]);

    let v = slow(vec![1, 2, 3])
        .select_await(|x| async move {
            tokio::time::sleep(Duration::from_micros(10)).await;
            x + 1
        })
        .to_array_async()
        .await;
    assert_eq!(v, [2, 3, 4]);

    let v = slow(vec![1, 2, 3, 4])
        .where_await(|x| {
            let keep = *x > 2;
            async move {
                tokio::task::yield_now().await;
                keep
            }
        })
        .to_array_async()
        .await;
    assert_eq!(v, [3, 4]);

    let v = slow(vec![1, 2, 3]).select_many(|x| slow(vec![x; x as usize])).to_array_async().await;
    assert_eq!(v, [1, 2, 2, 3, 3, 3]);

    let v = slow(vec![0, 1, 2]).select_many_iter(|x| 0..x).to_array_async().await;
    assert_eq!(v, [0, 0, 1]);

    let v = slow(vec![1, -2, 3]).of_type(|x| u32::try_from(x).ok()).to_array_async().await;
    assert_eq!(v, [1u32, 3]);
}

#[tokio::test]
async fn partitioning() {
    let v = || slow((1..=6).collect());
    assert_eq!(v().take(2).to_array_async().await, [1, 2]);
    assert_eq!(v().take(0).to_array_async().await, Vec::<i32>::new());
    assert_eq!(v().skip(4).to_array_async().await, [5, 6]);
    assert_eq!(v().skip(10).to_array_async().await, Vec::<i32>::new());
    assert_eq!(v().take_while(|x| *x < 3).to_array_async().await, [1, 2]);
    assert_eq!(v().skip_while(|x| *x < 5).to_array_async().await, [5, 6]);
    assert_eq!(v().take_while_await(|x| std::future::ready(*x < 3)).to_array_async().await, [1, 2]);
    assert_eq!(v().skip_while_await(|x| std::future::ready(*x < 5)).to_array_async().await, [5, 6]);
    assert_eq!(v().take_last(2).to_array_async().await, [5, 6]);
    assert_eq!(v().skip_last(4).to_array_async().await, [1, 2]);
    assert_eq!(v().chunk(4).to_array_async().await, [vec![1, 2, 3, 4], vec![5, 6]]);
    assert_eq!(v().reverse().to_array_async().await, [6, 5, 4, 3, 2, 1]);
}

#[test]
#[should_panic(expected = "size must be greater than zero")]
fn chunk_of_zero_panics() {
    let _ = AsyncEnumerable::range(0, 3).chunk(0);
}

#[tokio::test]
async fn take_does_not_pull_more_than_needed() {
    let pulled = Arc::new(AtomicUsize::new(0));
    let p = Arc::clone(&pulled);
    let source = async_enumerable(async move |mut y| {
        for i in 0..i32::MAX {
            p.fetch_add(1, Ordering::SeqCst);
            y.yield_return(i).await;
        }
    });
    assert_eq!(source.take(3).to_array_async().await, [0, 1, 2]);
    assert_eq!(pulled.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn concatenation_and_zip() {
    let v = slow(vec![1, 2]).concat(slow(vec![3])).append(4).prepend(0).to_array_async().await;
    assert_eq!(v, [0, 1, 2, 3, 4]);
    let v = slow(vec![1, 2, 3]).zip(slow(vec![10, 20])).to_array_async().await;
    assert_eq!(v, [(1, 10), (2, 20)]);
    assert_eq!(AsyncEnumerable::empty::<i32>().default_if_empty().to_array_async().await, [0]);
    assert_eq!(slow(vec![]).default_if_empty_with(7).to_array_async().await, [7]);
    assert_eq!(slow(vec![1]).default_if_empty_with(7).to_array_async().await, [1]);
}

#[tokio::test]
async fn set_operators() {
    assert_eq!(slow(vec![1, 2, 1, 3, 2]).distinct().to_array_async().await, [1, 2, 3]);
    assert_eq!(slow(vec![1, 2, 11, 3]).distinct_by(|x| x % 10).to_array_async().await, [1, 2, 3]);
    assert_eq!(slow(vec![1, 2]).union(slow(vec![2, 3])).to_array_async().await, [1, 2, 3]);
    assert_eq!(slow(vec![1, 2, 2, 3, 4]).intersect(slow(vec![4, 2, 9])).to_array_async().await, [2, 4]);
    assert_eq!(slow(vec![1, 2, 2, 3, 4]).except(slow(vec![4, 9])).to_array_async().await, [1, 2, 3]);
}

#[tokio::test]
async fn ordering() {
    let people =
        || vec![("Ada", 36), ("Alan", 41), ("Grace", 36), ("Barbara", 41), ("Edsger", 72)].to_async_enumerable();
    let v = people().order_by(|p| p.1).then_by_descending(|p| p.0).select(|p| p.0).to_array_async().await;
    assert_eq!(v, ["Grace", "Ada", "Barbara", "Alan", "Edsger"]);
    let v = people().order_by_descending(|p| p.1).select(|p| p.0).to_array_async().await;
    assert_eq!(v, ["Edsger", "Alan", "Barbara", "Ada", "Grace"], "stable");
    assert_eq!(slow(vec![3, 1, 2]).order().to_array_async().await, [1, 2, 3]);
    assert_eq!(slow(vec![3, 1, 2]).order_descending().to_array_async().await, [3, 2, 1]);
    let v = slow(vec![3, 1, 2]).order_by_comparer(|a: &i32, b: &i32| b.cmp(a)).then_by(|x| *x).to_array_async().await;
    assert_eq!(v, [3, 2, 1]);
}

#[tokio::test]
async fn then_by_after_partial_enumeration_keeps_full_order() {
    let mut ordered = vec![(2, 'b'), (1, 'z'), (2, 'a'), (1, 'y')].to_async_enumerable().order_by(|p| p.0);
    assert_eq!(ordered.next_async().await, Some((1, 'z')));
    let rest = ordered.then_by(|p| p.1).to_array_async().await;
    assert_eq!(rest, [(1, 'y'), (2, 'a'), (2, 'b')]);
}

#[tokio::test]
async fn grouping_and_joins() {
    let groups = slow(vec![1, 2, 3, 4, 5]).group_by(|x| x % 2).select(|g| (*g.key(), g.count())).to_array_async().await;
    assert_eq!(groups, [(1, 3), (0, 2)]);

    let lookup = slow(vec![1, 2, 3]).to_lookup_async(|x| x % 2).await;
    assert_eq!(lookup.get(&1), [1, 3]);

    let owners = vec![(1, "Ada"), (2, "Alan"), (3, "Grace")].to_async_enumerable();
    let pets = vec![(1, "Rex"), (1, "Tom"), (3, "Kit")].to_async_enumerable();
    let v = owners.join(pets, |o| o.0, |p| p.0, |o, p| format!("{}:{}", o.1, p.1)).to_array_async().await;
    assert_eq!(v, ["Ada:Rex", "Ada:Tom", "Grace:Kit"]);

    let owners = vec![(1, "Ada"), (2, "Alan")].to_async_enumerable();
    let pets = vec![(1, "Rex"), (1, "Tom")].to_async_enumerable();
    let v = owners.group_join(pets, |o| o.0, |p| p.0, |o, ps| (o.1, ps.len())).to_array_async().await;
    assert_eq!(v, [("Ada", 2), ("Alan", 0)]);
}

#[tokio::test]
async fn element_operators() {
    let s = || slow(vec![1, 2, 3, 4]);
    let e = || slow(vec![]);
    assert_eq!(s().first_async().await.unwrap(), 1);
    assert_eq!(e().first_async().await.unwrap_err().message(), "Sequence contains no elements");
    assert_eq!(s().first_where_async(|x| *x > 2).await.unwrap(), 3);
    assert_eq!(s().first_where_async(|x| *x > 9).await.unwrap_err().message(), "Sequence contains no matching element");
    assert_eq!(e().first_or_default_async().await, 0);
    assert_eq!(s().first_or_default_where_async(|x| *x > 9).await, 0);
    assert_eq!(s().last_async().await.unwrap(), 4);
    assert!(e().last_async().await.is_err());
    assert_eq!(s().last_where_async(|x| x % 2 == 1).await.unwrap(), 3);
    assert_eq!(e().last_or_default_async().await, 0);
    assert_eq!(s().last_or_default_where_async(|x| *x > 9).await, 0);
    assert_eq!(slow(vec![7]).single_async().await.unwrap(), 7);
    assert_eq!(s().single_async().await.unwrap_err().message(), "Sequence contains more than one element");
    assert_eq!(s().single_where_async(|x| *x == 2).await.unwrap(), 2);
    let err = s().single_where_async(|x| x % 2 == 0).await.unwrap_err();
    assert_eq!(err.message(), "Sequence contains more than one matching element");
    assert_eq!(e().single_or_default_async().await.unwrap(), 0);
    assert!(s().single_or_default_async().await.is_err());
    assert_eq!(s().element_at_async(2).await.unwrap(), 3);
    let err = s().element_at_async(9).await.unwrap_err();
    assert!(matches!(err.kind(), ExceptionKind::ArgumentOutOfRangeException));
    assert_eq!(s().element_at_or_default_async(9).await, 0);
}

#[tokio::test]
async fn quantifiers_and_aggregates() {
    let s = || slow(vec![3, 1, 4, 1, 5]);
    assert!(s().has_any_async().await);
    assert!(!slow(vec![]).has_any_async().await);
    assert!(s().any_async(|x| *x == 4).await);
    assert!(s().all_async(|x| *x > 0).await);
    assert!(!s().all_async(|x| *x > 1).await);
    assert!(s().contains_async(&5).await);
    assert!(s().sequence_equal_async(slow(vec![3, 1, 4, 1, 5])).await);
    assert!(!s().sequence_equal_async(slow(vec![3, 1, 4])).await);
    assert_eq!(s().count_async().await, 5);
    assert_eq!(s().count_where_async(|x| *x == 1).await, 2);
    assert_eq!(s().sum_async().await, 14);
    assert_eq!(s().sum_by_async(f64::from).await, 14.0);
    assert_eq!(s().min_async().await.unwrap(), 1);
    assert_eq!(s().max_async().await.unwrap(), 5);
    assert!(slow(vec![]).min_async().await.is_err());
    let words = || vec!["bb", "a", "cc", "d"].to_async_enumerable();
    assert_eq!(words().min_by_async(|w| w.len()).await.unwrap(), "a", "first minimum");
    assert_eq!(words().max_by_async(|w| w.len()).await.unwrap(), "bb", "first maximum");
    assert_eq!(s().average_async().await.unwrap(), 2.8);
    assert!(slow(vec![]).average_async().await.is_err());
    let price = |x: i32| rustnet_system::Decimal::from(x) / 4;
    assert_eq!(s().average_by_async(price).await.unwrap(), rustnet_system::decimal!(0.7));
    assert!(s().average_by_async(|_| rustnet_system::Decimal::MAX_VALUE).await.is_err(), "the sum overflows");
    assert_eq!(s().aggregate_async(|a, b| a * b).await.unwrap(), 60);
    assert_eq!(s().aggregate_with_seed_async(String::new(), |acc, x| acc + &x.to_string()).await, "31415");
    let total = s().aggregate_await_async(0, |acc, x| async move { acc + x }).await;
    assert_eq!(total, 14);
}

#[tokio::test]
async fn actions_and_conversions() {
    let mut seen = Vec::new();
    slow(vec![1, 2]).for_each_async(|x| seen.push(x)).await;
    assert_eq!(seen, [1, 2]);

    let sum = Arc::new(AtomicUsize::new(0));
    let s2 = Arc::clone(&sum);
    slow(vec![1, 2, 3])
        .for_each_await_async(move |x| {
            let s = Arc::clone(&s2);
            async move {
                s.fetch_add(x as usize, Ordering::SeqCst);
            }
        })
        .await;
    assert_eq!(sum.load(Ordering::SeqCst), 6);

    assert_eq!(slow(vec![1, 2]).to_list_async().await.as_read_only(), [1, 2]);
    assert_eq!(slow(vec![1, 1, 2]).to_hash_set_async().await.count(), 2);
    let d = slow(vec![1, 2]).to_dictionary_async(|x| *x, |x| x * 10).await.unwrap();
    assert_eq!(*d.get(&2).unwrap(), 20);
    let err = slow(vec![1, 1]).to_dictionary_async(|x| *x, |x| x).await.unwrap_err();
    assert!(matches!(err.kind(), ExceptionKind::ArgumentException));
}

#[tokio::test]
async fn sources() {
    assert_eq!(AsyncEnumerable::range(5, 3).to_array_async().await, [5, 6, 7]);
    assert!(AsyncEnumerable::try_range(i32::MAX, 2).is_err());
    assert_eq!(AsyncEnumerable::repeat("x", 2).to_array_async().await, ["x", "x"]);
    assert_eq!(AsyncEnumerable::empty::<u8>().count_async().await, 0);
    let created = AsyncEnumerable::create(async |mut y| y.yield_return(1).await);
    assert_eq!(created.to_array_async().await, [1]);
    let mut it = AsyncEnumerable::range(0, 2);
    assert_eq!(it.next_async().await, Some(0));
    assert_eq!(it.next_async().await, Some(1));
    assert_eq!(it.next_async().await, None);
}

#[tokio::test]
async fn fallible_iterators() {
    let ok = try_async_enumerable(async |mut y| {
        y.yield_return(1).await;
        y.yield_return(2).await;
        Ok(())
    });
    assert_eq!(ok.try_to_list_async().await.unwrap().as_read_only(), [1, 2]);

    let mut seen = Vec::new();
    let failing = AsyncEnumerable::try_create(async |mut y| {
        y.yield_return(1).await;
        Err(rustnet_system::Exception::invalid_operation("boom"))
    });
    let err = failing.try_for_each_async(|x| seen.push(x)).await.unwrap_err();
    assert_eq!(err.message(), "boom");
    assert_eq!(seen, [1]);

    let failing =
        AsyncEnumerable::try_create(async |_y: Yielder<i32>| Err(rustnet_system::Exception::invalid_operation("boom")));
    let items: Vec<_> = failing.to_array_async().await;
    assert_eq!(items.len(), 1, "the error is the last element and the stream then ends");
}

#[tokio::test]
async fn async_iterator_is_lazy_and_fused() {
    let started = Arc::new(AtomicUsize::new(0));
    let s2 = Arc::clone(&started);
    let mut it = Box::pin(async_enumerable(async move |mut y| {
        s2.fetch_add(1, Ordering::SeqCst);
        y.yield_return(1).await;
    }));
    tokio::task::yield_now().await;
    assert_eq!(started.load(Ordering::SeqCst), 0, "the body does not run until polled");
    assert_eq!(it.next_async().await, Some(1));
    assert_eq!(it.next_async().await, None);
    assert_eq!(it.next_async().await, None, "fused after completion");
}

#[tokio::test]
async fn nested_async_iterators() {
    let outer = async_enumerable(async |mut y| {
        let mut inner = Box::pin(async_enumerable(async |mut y2| {
            for i in 0..3 {
                tokio::task::yield_now().await;
                y2.yield_return(i).await;
            }
        }));
        while let Some(i) = inner.next_async().await {
            y.yield_return(i * 10).await;
        }
        let inner_sum = slow(vec![1, 2]).sum_async().await;
        y.yield_return(inner_sum).await;
    });
    assert_eq!(outer.to_array_async().await, [0, 10, 20, 3]);
}

#[tokio::test]
#[should_panic(expected = "outside the body")]
async fn yielding_outside_the_body_panics() {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let it = async_enumerable(async move |y: Yielder<i32>| {
        let _ = tx.send(y);
    });
    let _ = it.to_array_async().await;
    let mut y = rx.await.unwrap();
    y.yield_return(1).await;
}

#[tokio::test]
#[should_panic(expected = "outside the body")]
async fn yielder_moved_into_another_iterator_panics() {
    let (tx, rx) = std::sync::mpsc::channel::<Yielder<i32>>();
    let a = async_enumerable(async move |y: Yielder<i32>| {
        tx.send(y).unwrap();
    });
    let _ = a.to_array_async().await;
    let mut stolen = rx.recv().unwrap();
    let b = async_enumerable(async move |mut y: Yielder<i32>| {
        stolen.yield_return(1).await; // polled while `b` is current: rejected
        y.yield_return(2).await;
    });
    let _ = b.to_array_async().await;
}

#[tokio::test]
async fn queries_are_send_and_run_on_spawned_tasks() {
    let query = slow(vec![1, 2, 3])
        .where_(|x| *x > 1)
        .select_await(|x| async move { x * 2 })
        .order_by_descending(|x| *x)
        .union(slow(vec![0]))
        .join(slow(vec![4, 6]), |x| *x, |y| *y, |x, _| *x)
        .to_list_async();
    is_send(&query);
    let list = tokio::spawn(query).await.unwrap();
    assert_eq!(list.as_read_only(), [6, 4]);
}

#[test]
fn size_hints() {
    use rustnet_linq_async::Stream;
    assert_eq!(AsyncEnumerable::range(0, 10).size_hint(), (10, Some(10)));
    assert_eq!(AsyncEnumerable::range(0, 10).take(3).size_hint(), (3, Some(3)));
    assert_eq!(AsyncEnumerable::range(0, 10).skip(3).size_hint(), (7, Some(7)));
    assert_eq!(AsyncEnumerable::range(0, 10).select(|x| x).size_hint(), (10, Some(10)));
    assert_eq!(AsyncEnumerable::range(0, 10).where_(|_| true).size_hint(), (0, Some(10)));
    assert_eq!(AsyncEnumerable::range(0, 2).concat(AsyncEnumerable::range(0, 3)).size_hint(), (5, Some(5)));
    assert_eq!(AsyncEnumerable::range(0, 2).zip(AsyncEnumerable::range(0, 3)).size_hint(), (2, Some(2)));
    assert_eq!(AsyncEnumerable::empty::<i32>().default_if_empty().size_hint(), (1, Some(1)));
}

#[cfg(feature = "threading")]
mod cancellation {
    use super::*;
    use rustnet_threading::{CancellationToken, CancellationTokenSource, Channel};

    #[tokio::test]
    async fn with_cancellation_ends_with_operation_canceled() {
        let cts = CancellationTokenSource::new();
        let token = cts.token();
        let mut seen = Vec::new();
        let infinite = async_enumerable(async |mut y| {
            for i in 0..i32::MAX {
                if i == 3 {
                    cts.cancel();
                }
                y.yield_return(i).await;
            }
        });
        let err = infinite.with_cancellation(&token).try_for_each_async(|x| seen.push(x)).await.unwrap_err();
        assert!(matches!(err.kind(), ExceptionKind::OperationCanceledException));
        // Element 3 was already produced when the token was canceled; the next
        // request sees the cancellation.
        assert_eq!(seen, [0, 1, 2, 3]);
    }

    #[tokio::test]
    async fn cancellation_wakes_a_waiting_consumer() {
        let cts = CancellationTokenSource::new();
        let never = async_enumerable(async |mut y: Yielder<i32>| {
            std::future::pending::<()>().await;
            y.yield_return(0).await;
        });
        let token = cts.token();
        let consumer = tokio::spawn(async move { never.with_cancellation(&token).try_to_list_async().await });
        tokio::time::sleep(Duration::from_millis(5)).await;
        cts.cancel();
        let result = tokio::time::timeout(Duration::from_secs(5), consumer).await.unwrap().unwrap();
        assert!(matches!(result.unwrap_err().kind(), ExceptionKind::OperationCanceledException));
    }

    #[tokio::test]
    async fn uncancelable_token_passes_everything_through() {
        let token = CancellationToken::new(false);
        let v = slow(vec![1, 2]).with_cancellation(&token).try_to_array_async().await.unwrap();
        assert_eq!(v, [1, 2]);
    }

    #[tokio::test]
    async fn channel_reader_is_an_async_enumerable() {
        let (reader, writer) = Channel::<i32>::create_unbounded().into_parts();
        tokio::spawn(async move {
            for i in 0..5 {
                writer.write_async(i).await.unwrap();
            }
        });
        let evens = reader.read_all_async().of_type(|r| r.ok()).where_(|x| x % 2 == 0).to_array_async().await;
        assert_eq!(evens, [0, 2, 4]);
    }
}

/// A source that panics if polled after it ended, like `futures::stream::unfold`.
struct StrictEmpty(bool);
impl rustnet_linq_async::Stream for StrictEmpty {
    type Item = i32;
    fn poll_next(mut self: std::pin::Pin<&mut Self>, _: &mut std::task::Context<'_>) -> std::task::Poll<Option<i32>> {
        assert!(!self.0, "polled after it returned None");
        self.0 = true;
        std::task::Poll::Ready(None)
    }
}

#[tokio::test]
async fn default_if_empty_does_not_poll_an_ended_source() {
    assert_eq!(StrictEmpty(false).default_if_empty().to_array_async().await, [0]);
}

#[tokio::test]
async fn huge_chunk_size_allocates_by_content() {
    assert_eq!(AsyncEnumerable::range(0, 3).chunk(usize::MAX).to_array_async().await, [vec![0, 1, 2]]);
    assert_eq!(slow(vec![1, 2]).chunk(1 << 40).to_array_async().await, [vec![1, 2]]);
}
