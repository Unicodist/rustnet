//! `System.Linq.AsyncEnumerable` through the umbrella crate's namespaces and prelude.

use rustnet::prelude::*;

#[tokio::test]
async fn prelude_has_async_linq() {
    let numbers = async_enumerable(async |mut y| {
        for i in 1..=5 {
            y.yield_return(i).await;
        }
    });
    let evens = numbers.where_(|n| n % 2 == 0).select(|n| n * n).to_list_async().await;
    assert_eq!(evens.as_read_only(), [4, 16]);

    // Sync LINQ and async LINQ side by side.
    let sync = [3, 1, 2].iter().copied().order().to_list();
    let r#async = sync.to_async_enumerable().order_descending().to_array_async().await;
    assert_eq!(r#async, [3, 2, 1]);
}

#[test]
fn namespaces() {
    use rustnet::system::linq::async_streams::{Select, Stream, Where};
    fn assert_stream<S: Stream>(_: &S) {}
    let q: Select<Where<_, _>, _> =
        rustnet::system::linq::AsyncEnumerable::range(0, 3).where_(|x| *x > 0).select(|x| x + 1);
    assert_stream(&q);
}

#[cfg(feature = "threading")]
#[tokio::test]
async fn with_cancellation_and_channels() {
    use rustnet::system::threading::channels::Channel;
    let cts = CancellationTokenSource::new();
    let (reader, writer) = Channel::create_bounded(4).unwrap().into_parts();
    tokio::spawn(async move {
        for i in 0..10 {
            writer.write_async(i).await.unwrap();
        }
    });
    let token = cts.token();
    let total = reader
        .read_all_async()
        .try_to_array_async()
        .await
        .unwrap()
        .to_async_enumerable()
        .with_cancellation(&token)
        .try_to_array_async()
        .await
        .unwrap()
        .into_iter()
        .sum::<i32>();
    assert_eq!(total, 45);
}
