//! Async LINQ: an async iterator, query operators, a channel as a source,
//! and cancellation.
//!
//! Run with `cargo run -p rustnet --features threading --example async_linq`.

use rustnet::prelude::*;
use rustnet::system::threading::channels::Channel;
use std::time::Duration;

#[derive(Debug, Clone)]
struct Order {
    id: u32,
    customer: &'static str,
    total: f64,
}

/// `async IAsyncEnumerable<Order> FetchOrdersAsync()`: pages arrive over time.
fn fetch_orders() -> impl IAsyncEnumerable<Item = Order> {
    async_enumerable(async |mut y| {
        let customers = ["Ada", "Alan", "Grace"];
        for page in 0..3u32 {
            tokio::time::sleep(Duration::from_millis(5)).await; // a network round trip
            for i in 0..4 {
                let id = page * 4 + i;
                y.yield_return(Order { id, customer: customers[id as usize % 3], total: f64::from(id) * 12.5 }).await;
            }
        }
    })
}

#[tokio::main]
async fn main() -> Result<()> {
    // Query operators compose lazily; nothing runs until a terminal `_async` call.
    let big_spenders = fetch_orders()
        .where_(|o| o.total >= 50.0)
        .group_by(|o| o.customer)
        .select(|g| (*g.key(), g.iter().map(|o| o.total).sum::<f64>()))
        .order_by_descending(|(_, total)| (*total * 100.0) as i64)
        .to_list_async()
        .await;
    for (customer, total) in &big_spenders {
        println!("{customer}: {total:.2}");
    }

    let first = fetch_orders().first_where_async(|o| o.customer == "Grace").await?;
    println!("Grace's first order: #{}", first.id);

    // Channels are async sequences too.
    let (reader, writer) = Channel::create_bounded(8)?.into_parts();
    tokio::spawn(async move {
        let mut orders = std::pin::pin!(fetch_orders());
        while let Some(order) = orders.next_async().await {
            if writer.write_async(order).await.is_err() {
                break;
            }
        }
    });

    // Stop after 8 ms: the sequence ends with OperationCanceledException.
    let cts = CancellationTokenSource::with_delay(Duration::from_millis(8))?;
    let token = cts.token();
    let processed = reader
        .read_all_async()
        .select(|r| r.map(|o: Order| o.id))
        .with_cancellation(&token)
        .select(|r| r.and_then(|inner| inner))
        .try_to_list_async()
        .await;
    match processed {
        Ok(ids) => println!("processed all {} orders", ids.count()),
        Err(e) => println!("stopped early: {}", e.message()),
    }
    Ok(())
}
