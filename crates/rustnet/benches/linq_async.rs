//! Compares rustnet's async LINQ with `futures::StreamExt`, the de-facto
//! Rust equivalent. Each pair should be in the same ballpark.
//!
//! Run with `cargo bench -p rustnet --bench linq_async`.

use criterion::{Criterion, criterion_group, criterion_main};
use futures_util::StreamExt;
use rustnet::prelude::*;
use std::hint::black_box;
use tokio::runtime::Runtime;

const N: i32 = 10_000;

fn runtime() -> Runtime {
    tokio::runtime::Builder::new_current_thread().build().unwrap()
}

fn pipeline(c: &mut Criterion) {
    let rt = runtime();
    let mut g = c.benchmark_group("where_select_sum");
    g.bench_function("rustnet", |b| {
        b.iter(|| {
            rt.block_on(async {
                AsyncEnumerable::range(0, N as usize)
                    .where_(|x| x % 3 == 0)
                    .select(|x| i64::from(x) * 2)
                    .sum_async()
                    .await
            })
        })
    });
    g.bench_function("futures::StreamExt", |b| {
        b.iter(|| {
            rt.block_on(async {
                futures_util::stream::iter(0..N)
                    .filter(|x| std::future::ready(x % 3 == 0))
                    .map(|x| i64::from(x) * 2)
                    .fold(0i64, |a, x| std::future::ready(a + x))
                    .await
            })
        })
    });
    g.finish();
}

fn async_iterator(c: &mut Criterion) {
    let rt = runtime();
    let mut g = c.benchmark_group("async_iterator_10k");
    g.bench_function("rustnet::async_enumerable", |b| {
        b.iter(|| {
            rt.block_on(async {
                async_enumerable(async |mut y| {
                    for i in 0..N {
                        y.yield_return(black_box(i)).await;
                    }
                })
                .count_async()
                .await
            })
        })
    });
    g.bench_function("async_stream::stream!", |b| {
        b.iter(|| {
            rt.block_on(async {
                let s = async_stream::stream! {
                    for i in 0..N {
                        yield black_box(i);
                    }
                };
                s.count().await
            })
        })
    });
    g.bench_function("futures::stream::unfold", |b| {
        b.iter(|| {
            rt.block_on(async {
                futures_util::stream::unfold(0, |i| async move { (i < N).then(|| (black_box(i), i + 1)) }).count().await
            })
        })
    });
    g.finish();
}

fn select_await(c: &mut Criterion) {
    let rt = runtime();
    let mut g = c.benchmark_group("select_await_10k");
    g.bench_function("rustnet::select_await", |b| {
        b.iter(|| {
            rt.block_on(async {
                AsyncEnumerable::range(0, N as usize).select_await(|x| async move { black_box(x) }).count_async().await
            })
        })
    });
    g.bench_function("futures::StreamExt::then", |b| {
        b.iter(|| {
            rt.block_on(async { futures_util::stream::iter(0..N).then(|x| async move { black_box(x) }).count().await })
        })
    });
    g.finish();
}

fn order_by(c: &mut Criterion) {
    let rt = runtime();
    let data: Vec<i32> = (0..N).map(|i| (i * 7919) % N).collect();
    let mut g = c.benchmark_group("order_by_10k");
    g.bench_function("rustnet::order_by", |b| {
        b.iter(|| {
            rt.block_on(async { data.iter().copied().to_async_enumerable().order_by(|x| *x).to_array_async().await })
        })
    });
    g.bench_function("collect + sort_by_key", |b| {
        b.iter(|| {
            rt.block_on(async {
                let mut v: Vec<i32> = futures_util::stream::iter(data.iter().copied()).collect().await;
                v.sort_by_key(|x| *x);
                v
            })
        })
    });
    g.finish();
}

criterion_group!(benches, pipeline, async_iterator, select_await, order_by);
criterion_main!(benches);
