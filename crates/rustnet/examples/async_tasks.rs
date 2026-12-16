//! `Task`, `CancellationToken`, `SemaphoreSlim` and `PeriodicTimer`, the way
//! they are used in C#.
//!
//! Run with `cargo run --example async_tasks --features threading`.

use rustnet::prelude::*;
use std::sync::Arc;
use std::time::Duration;

async fn download(url: String, gate: Arc<SemaphoreSlim>, token: CancellationToken) -> Result<usize> {
    gate.wait_async_with_token(&token).await?;
    // Simulated I/O that honors cancellation.
    let result = Task::delay_with_token(Duration::from_millis(20), &token).await.map(|()| url.len());
    gate.release()?;
    result
}

async fn main_async() -> Result<()> {
    let cts = CancellationTokenSource::with_delay(Duration::from_secs(5))?;
    let gate = Arc::new(SemaphoreSlim::new(2)); // at most two downloads at once

    let urls = ["https://a.example", "https://bb.example", "https://ccc.example"];
    let downloads = urls.iter().map(|u| Task::run(download(u.to_string(), gate.clone(), cts.token())));
    let sizes = Task::when_all(downloads).await?;
    println!("Downloaded {} bytes", sizes.iter().sum::<usize>());

    let mut heartbeat = PeriodicTimer::new(Duration::from_millis(10))?;
    for beat in 1..=3 {
        heartbeat.wait_for_next_tick_async().await;
        println!("Heartbeat {beat}");
    }

    match Task::delay(Timeout::INFINITE_TIME_SPAN).wait_async(Duration::from_millis(10)).await {
        Err(e) if e.is(&ExceptionKind::TimeoutException) => println!("Timed out as expected: {e}"),
        other => panic!("unexpected {other:?}"),
    }
    Ok(())
}

// Like `static async Task Main()`: run the async entry point on the pool.
fn main() -> Result<()> {
    Task::run(main_async()).result()
}
