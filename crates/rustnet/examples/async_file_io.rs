//! Asynchronous file I/O, the way it is written in C#.
//!
//! Run with `cargo run --example async_file_io --features threading`.

use rustnet::prelude::*;
use std::time::Duration;

async fn main_async() -> Result<()> {
    let mut dir = Directory::create_temp_subdirectory(Some("rustnet-example-"))?;
    let log = Path::combine(dir.full_name(), "app.log");
    let copy = Path::combine(dir.full_name(), "copy.log");
    let cts = CancellationTokenSource::with_delay(Duration::from_secs(10))?;

    // await using var writer = File.CreateText(log);
    using_async(File::create_text(&log)?, async |writer| {
        for i in 1..=1000 {
            let level = if i % 100 == 0 { "ERROR" } else { "INFO" };
            write_line_async!(writer, "{level} request {i}").await?;
        }
        writer.flush_async_with_token(&cts.token()).await
    })
    .await?;

    // await foreach (var line in File.ReadLinesAsync(log, token))
    let mut errors = File::read_lines_async_with_token(&log, &cts.token())?;
    let mut count = 0;
    while let Some(line) = errors.next_line_async().await? {
        count += usize::from(line.starts_with("ERROR"));
    }
    println!("{count} errors");

    let mut source = File::open_read(&log)?;
    let mut target = File::create(&copy)?;
    let bytes = source.copy_to_async_with_token(&mut target, &cts.token()).await?;
    target.dispose_async().await;
    println!("Copied {bytes} bytes");

    let texts = Task::when_all([File::read_all_text_async(&log), File::read_all_text_async(&copy)]).await?;
    println!("The copy is identical: {}", texts[0] == texts[1]);

    match File::read_all_text_async(&Path::combine(dir.full_name(), "missing.txt")).await {
        Err(e) if e.is(&ExceptionKind::FileNotFoundException) => println!("Caught {}", e.kind().name()),
        other => panic!("unexpected {other:?}"),
    }
    dir.delete_recursive()
}

// Like `static async Task Main()`: run the async entry point on the pool.
fn main() -> Result<()> {
    Task::run(main_async()).result()
}
