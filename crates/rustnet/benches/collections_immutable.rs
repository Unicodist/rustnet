//! Immutable collections: persistent updates against copying a std
//! collection, which is what "immutable" costs without structural sharing.
//!
//! Run with `cargo bench -p rustnet --features immutable --bench collections_immutable`.

use criterion::{BenchmarkId, Criterion, criterion_group, criterion_main};
use rustnet::system::collections::immutable::{ImmutableDictionary, ImmutableList};
use std::collections::HashMap;
use std::hint::black_box;

const SIZES: [usize; 2] = [1_000, 100_000];

fn list_update_keep_old(c: &mut Criterion) {
    let mut g = c.benchmark_group("list_set_item_keeping_original");
    for n in SIZES {
        let list: ImmutableList<u64> = (0..n as u64).collect();
        let vec: Vec<u64> = (0..n as u64).collect();
        g.bench_with_input(BenchmarkId::new("ImmutableList::set_item", n), &n, |b, &n| {
            b.iter(|| list.set_item(black_box(n / 2), 0).unwrap())
        });
        g.bench_with_input(BenchmarkId::new("Vec clone + set", n), &n, |b, &n| {
            b.iter(|| {
                let mut v = vec.clone();
                v[black_box(n / 2)] = 0;
                v
            })
        });
    }
    g.finish();
}

fn dictionary_set_item_keep_old(c: &mut Criterion) {
    let mut g = c.benchmark_group("dictionary_set_item_keeping_original");
    for n in SIZES {
        let dict: ImmutableDictionary<u64, u64> = (0..n as u64).map(|i| (i, i)).collect();
        let map: HashMap<u64, u64> = (0..n as u64).map(|i| (i, i)).collect();
        g.bench_with_input(BenchmarkId::new("ImmutableDictionary::set_item", n), &n, |b, &n| {
            b.iter(|| dict.set_item(black_box(n as u64 / 2), 0))
        });
        g.bench_with_input(BenchmarkId::new("HashMap clone + insert", n), &n, |b, &n| {
            b.iter(|| {
                let mut m = map.clone();
                m.insert(black_box(n as u64 / 2), 0);
                m
            })
        });
    }
    g.finish();
}

fn list_iterate(c: &mut Criterion) {
    let mut g = c.benchmark_group("list_iterate_sum");
    for n in SIZES {
        let list: ImmutableList<u64> = (0..n as u64).collect();
        let vec: Vec<u64> = (0..n as u64).collect();
        g.bench_with_input(BenchmarkId::new("ImmutableList", n), &list, |b, l| b.iter(|| l.iter().sum::<u64>()));
        g.bench_with_input(BenchmarkId::new("Vec", n), &vec, |b, v| b.iter(|| v.iter().sum::<u64>()));
    }
    g.finish();
}

criterion_group!(benches, list_update_keep_old, dictionary_set_item_keep_old, list_iterate);
criterion_main!(benches);
