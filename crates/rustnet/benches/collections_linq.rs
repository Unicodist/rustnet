//! Compares rustnet's .NET-style APIs with the hand-written std equivalent.
//! The wrappers are meant to be zero-cost: each pair should be within noise.
//!
//! Run with `cargo bench -p rustnet`.

use criterion::{BenchmarkId, Criterion, criterion_group, criterion_main};
use rustnet::prelude::*;
use std::hint::black_box;

const SIZES: [usize; 2] = [1_000, 100_000];

fn list_add(c: &mut Criterion) {
    let mut g = c.benchmark_group("list_add");
    for n in SIZES {
        g.bench_with_input(BenchmarkId::new("rustnet::List", n), &n, |b, &n| {
            b.iter(|| {
                let mut l = List::with_capacity(n);
                for i in 0..n {
                    l.add(black_box(i));
                }
                l
            })
        });
        g.bench_with_input(BenchmarkId::new("std::Vec", n), &n, |b, &n| {
            b.iter(|| {
                let mut v = Vec::with_capacity(n);
                for i in 0..n {
                    v.push(black_box(i));
                }
                v
            })
        });
    }
    g.finish();
}

fn dictionary_lookup(c: &mut Criterion) {
    let mut g = c.benchmark_group("dictionary_lookup");
    for n in SIZES {
        let d: Dictionary<u64, u64> = (0..n as u64).map(|i| (i, i)).collect();
        let h: std::collections::HashMap<u64, u64> = (0..n as u64).map(|i| (i, i)).collect();
        g.bench_with_input(BenchmarkId::new("rustnet::Dictionary", n), &n, |b, &n| {
            b.iter(|| (0..n as u64).filter_map(|k| d.try_get_value(&black_box(k))).sum::<u64>())
        });
        g.bench_with_input(BenchmarkId::new("std::HashMap", n), &n, |b, &n| {
            b.iter(|| (0..n as u64).filter_map(|k| h.get(&black_box(k))).sum::<u64>())
        });
    }
    g.finish();
}

fn linq_pipeline(c: &mut Criterion) {
    let mut g = c.benchmark_group("where_select_to_list");
    for n in SIZES {
        let data: Vec<i64> = (0..n as i64).collect();
        g.bench_with_input(BenchmarkId::new("linq", n), &data, |b, data| {
            b.iter(|| black_box(data).iter().where_(|x| *x % 3 == 0).select(|x| x * 2).to_list())
        });
        g.bench_with_input(BenchmarkId::new("std filter/map/collect", n), &data, |b, data| {
            b.iter(|| black_box(data).iter().filter(|x| *x % 3 == 0).map(|x| x * 2).collect::<Vec<_>>())
        });
        g.bench_with_input(BenchmarkId::new("manual loop", n), &data, |b, data| {
            b.iter(|| {
                let mut out = Vec::new();
                for x in black_box(data) {
                    if x % 3 == 0 {
                        out.push(x * 2);
                    }
                }
                out
            })
        });
    }
    g.finish();
}

fn linq_order_by(c: &mut Criterion) {
    let mut g = c.benchmark_group("order_by_then_by");
    for n in SIZES {
        let data: Vec<(u32, u32)> = (0..n as u32).map(|i| (i.wrapping_mul(2_654_435_761) % 1000, i % 7)).collect();
        g.bench_with_input(BenchmarkId::new("linq", n), &data, |b, data| {
            b.iter(|| data.iter().order_by(|p| p.0).then_by(|p| p.1).to_array())
        });
        g.bench_with_input(BenchmarkId::new("std sort_by", n), &data, |b, data| {
            b.iter(|| {
                let mut v: Vec<_> = data.iter().collect();
                v.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
                v
            })
        });
    }
    g.finish();
}

fn linq_group_by(c: &mut Criterion) {
    let mut g = c.benchmark_group("group_by");
    for n in SIZES {
        let data: Vec<u32> = (0..n as u32).collect();
        g.bench_with_input(BenchmarkId::new("linq", n), &data, |b, data| {
            b.iter(|| data.iter().group_by(|x| *x % 100).count())
        });
        g.bench_with_input(BenchmarkId::new("std HashMap<_, Vec>", n), &data, |b, data| {
            b.iter(|| {
                let mut m: std::collections::HashMap<u32, Vec<&u32>> = std::collections::HashMap::new();
                for x in data {
                    m.entry(x % 100).or_default().push(x);
                }
                m.len()
            })
        });
    }
    g.finish();
}

criterion_group!(benches, list_add, dictionary_lookup, linq_pipeline, linq_order_by, linq_group_by);
criterion_main!(benches);
