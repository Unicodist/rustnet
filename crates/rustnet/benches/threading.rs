//! Compares rustnet's `System.Threading` types with their closest Tokio
//! equivalents. Each pair should be in the same ballpark.
//!
//! Run with `cargo bench -p rustnet --features threading --bench threading`.

use criterion::{BenchmarkId, Criterion, criterion_group, criterion_main};
use rustnet::system::threading::tasks::{Task, TaskCompletionSource};
use rustnet::system::threading::{CancellationTokenSource, SemaphoreSlim};
use std::hint::black_box;
use tokio::runtime::Runtime;

fn runtime() -> Runtime {
    tokio::runtime::Builder::new_multi_thread().worker_threads(4).enable_all().build().unwrap()
}

fn spawn_and_await(c: &mut Criterion) {
    let rt = runtime();
    let mut g = c.benchmark_group("spawn_and_await");
    g.bench_function("rustnet::Task::run", |b| {
        b.iter(|| rt.block_on(async { Task::run(async { Ok(black_box(1)) }).await.unwrap() }))
    });
    g.bench_function("tokio::spawn", |b| {
        b.iter(|| rt.block_on(async { tokio::spawn(async { black_box(1) }).await.unwrap() }))
    });
    g.finish();
}

fn join_many(c: &mut Criterion) {
    let rt = runtime();
    let mut g = c.benchmark_group("join_many");
    for n in [10usize, 1_000] {
        g.bench_with_input(BenchmarkId::new("rustnet::Task::when_all", n), &n, |b, &n| {
            b.iter(|| {
                rt.block_on(async {
                    Task::when_all((0..n).map(|i| Task::run(async move { Ok(black_box(i)) }))).await.unwrap()
                })
            })
        });
        g.bench_with_input(BenchmarkId::new("tokio::JoinHandle loop", n), &n, |b, &n| {
            b.iter(|| {
                rt.block_on(async {
                    let handles: Vec<_> = (0..n).map(|i| tokio::spawn(async move { black_box(i) })).collect();
                    let mut out = Vec::with_capacity(n);
                    for h in handles {
                        out.push(h.await.unwrap());
                    }
                    out
                })
            })
        });
    }
    g.finish();
}

fn completion_source(c: &mut Criterion) {
    let rt = runtime();
    let mut g = c.benchmark_group("completion_source");
    g.bench_function("rustnet::TaskCompletionSource", |b| {
        b.iter(|| {
            rt.block_on(async {
                let tcs = TaskCompletionSource::new();
                let task = tcs.task();
                tcs.set_result(black_box(1)).unwrap();
                task.await.unwrap()
            })
        })
    });
    g.bench_function("tokio::sync::oneshot", |b| {
        b.iter(|| {
            rt.block_on(async {
                let (tx, rx) = tokio::sync::oneshot::channel();
                tx.send(black_box(1)).unwrap();
                rx.await.unwrap()
            })
        })
    });
    g.finish();
}

fn semaphore_uncontended(c: &mut Criterion) {
    let rt = runtime();
    let mut g = c.benchmark_group("semaphore_uncontended");
    let ours = SemaphoreSlim::new(1);
    let theirs = tokio::sync::Semaphore::new(1);
    g.bench_function("rustnet::SemaphoreSlim", |b| {
        b.iter(|| {
            rt.block_on(async {
                for _ in 0..100 {
                    ours.wait_async().await;
                    ours.release().unwrap();
                }
            })
        })
    });
    g.bench_function("tokio::sync::Semaphore", |b| {
        b.iter(|| {
            rt.block_on(async {
                for _ in 0..100 {
                    drop(theirs.acquire().await.unwrap());
                }
            })
        })
    });
    g.finish();
}

fn semaphore_contended(c: &mut Criterion) {
    let rt = runtime();
    let mut g = c.benchmark_group("semaphore_contended_8_tasks_x_100");
    g.bench_function("rustnet::SemaphoreSlim", |b| {
        b.iter(|| {
            rt.block_on(async {
                let s = std::sync::Arc::new(SemaphoreSlim::new(2));
                let tasks: Vec<_> = (0..8)
                    .map(|_| {
                        let s = s.clone();
                        tokio::spawn(async move {
                            for _ in 0..100 {
                                s.wait_async().await;
                                s.release().unwrap();
                            }
                        })
                    })
                    .collect();
                for t in tasks {
                    t.await.unwrap();
                }
            })
        })
    });
    g.bench_function("tokio::sync::Semaphore", |b| {
        b.iter(|| {
            rt.block_on(async {
                let s = std::sync::Arc::new(tokio::sync::Semaphore::new(2));
                let tasks: Vec<_> = (0..8)
                    .map(|_| {
                        let s = s.clone();
                        tokio::spawn(async move {
                            for _ in 0..100 {
                                drop(s.acquire().await.unwrap());
                            }
                        })
                    })
                    .collect();
                for t in tasks {
                    t.await.unwrap();
                }
            })
        })
    });
    g.finish();
}

fn cancellation(c: &mut Criterion) {
    let mut g = c.benchmark_group("cancellation_register_100_then_cancel");
    g.bench_function("rustnet::CancellationTokenSource", |b| {
        b.iter(|| {
            let cts = CancellationTokenSource::new();
            let token = cts.token();
            let regs: Vec<_> = (0..100).map(|_| token.register(|| {})).collect();
            cts.cancel();
            regs
        })
    });
    g.bench_function("tokio_util::CancellationToken", |b| {
        let rt = runtime();
        b.iter(|| {
            rt.block_on(async {
                let token = tokio_util::sync::CancellationToken::new();
                let waits: Vec<_> = (0..100).map(|_| Box::pin(token.clone().cancelled_owned())).collect();
                token.cancel();
                for w in waits {
                    w.await;
                }
            })
        })
    });
    g.bench_function("rustnet::is_cancellation_requested", |b| {
        let token = CancellationTokenSource::new().token();
        b.iter(|| black_box(&token).is_cancellation_requested())
    });
    g.finish();
}

fn channels(c: &mut Criterion) {
    use rustnet::system::threading::channels::Channel;
    const N: usize = 10_000;
    let rt = runtime();
    // Producer and consumer both run on pool workers.
    let mut g = c.benchmark_group("channel_spsc_10k");
    g.bench_function("rustnet::Channel bounded(64)", |b| {
        b.iter(|| {
            rt.block_on(async {
                tokio::spawn(async {
                    let (reader, writer) = Channel::create_bounded(64).unwrap().into_parts();
                    let producer = tokio::spawn(async move {
                        for i in 0..N {
                            writer.write_async(i).await.unwrap();
                        }
                    });
                    let mut sum = 0;
                    while let Ok(i) = reader.read_async().await {
                        sum += i;
                    }
                    producer.await.unwrap();
                    black_box(sum)
                })
                .await
                .unwrap()
            })
        })
    });
    g.bench_function("tokio::sync::mpsc::channel(64)", |b| {
        b.iter(|| {
            rt.block_on(async {
                tokio::spawn(async {
                    let (tx, mut rx) = tokio::sync::mpsc::channel(64);
                    let producer = tokio::spawn(async move {
                        for i in 0..N {
                            tx.send(i).await.unwrap();
                        }
                    });
                    let mut sum = 0;
                    while let Some(i) = rx.recv().await {
                        sum += i;
                    }
                    producer.await.unwrap();
                    black_box(sum)
                })
                .await
                .unwrap()
            })
        })
    });
    g.bench_function("rustnet::Channel unbounded", |b| {
        b.iter(|| {
            rt.block_on(async {
                tokio::spawn(async {
                    let (reader, writer) = Channel::create_unbounded().into_parts();
                    let producer = tokio::spawn(async move {
                        for i in 0..N {
                            writer.try_write(i).unwrap();
                        }
                    });
                    let mut sum = 0;
                    while let Ok(i) = reader.read_async().await {
                        sum += i;
                    }
                    producer.await.unwrap();
                    black_box(sum)
                })
                .await
                .unwrap()
            })
        })
    });
    g.bench_function("tokio::sync::mpsc::unbounded_channel", |b| {
        b.iter(|| {
            rt.block_on(async {
                tokio::spawn(async {
                    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
                    let producer = tokio::spawn(async move {
                        for i in 0..N {
                            tx.send(i).unwrap();
                        }
                    });
                    let mut sum = 0;
                    while let Some(i) = rx.recv().await {
                        sum += i;
                    }
                    producer.await.unwrap();
                    black_box(sum)
                })
                .await
                .unwrap()
            })
        })
    });
    g.finish();
}

criterion_group!(
    benches,
    spawn_and_await,
    channels,
    join_many,
    completion_source,
    semaphore_uncontended,
    semaphore_contended,
    cancellation
);
criterion_main!(benches);
