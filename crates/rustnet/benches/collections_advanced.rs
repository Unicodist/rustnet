//! Phase 8 collections against their closest std equivalents.
//!
//! Run with `cargo bench -p rustnet --bench collections_advanced`.

use criterion::{BenchmarkId, Criterion, criterion_group, criterion_main};
use rustnet::prelude::*;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap, VecDeque};
use std::hint::black_box;

const SIZES: [usize; 2] = [1_000, 100_000];

fn keys(n: usize) -> Vec<u64> {
    (0..n as u64).map(|i| i.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 20).collect()
}

fn priority_queue(c: &mut Criterion) {
    let mut g = c.benchmark_group("priority_queue_enqueue_dequeue_all");
    for n in SIZES {
        let data = keys(n);
        g.bench_with_input(BenchmarkId::new("rustnet::PriorityQueue", n), &data, |b, data| {
            b.iter(|| {
                let mut q = PriorityQueue::with_capacity(data.len());
                for &p in data {
                    q.enqueue(p, p);
                }
                let mut sum = 0u64;
                while let Some((e, _)) = q.try_dequeue() {
                    sum = sum.wrapping_add(e);
                }
                sum
            })
        });
        g.bench_with_input(BenchmarkId::new("std::BinaryHeap<Reverse>", n), &data, |b, data| {
            b.iter(|| {
                let mut q = BinaryHeap::with_capacity(data.len());
                for &p in data {
                    q.push(Reverse((p, p)));
                }
                let mut sum = 0u64;
                while let Some(Reverse((_, e))) = q.pop() {
                    sum = sum.wrapping_add(e);
                }
                sum
            })
        });
    }
    g.finish();
}

fn linked_list(c: &mut Criterion) {
    let mut g = c.benchmark_group("linked_list_add_iterate_remove");
    for n in SIZES {
        g.bench_with_input(BenchmarkId::new("rustnet::LinkedList", n), &n, |b, &n| {
            b.iter(|| {
                let mut l = LinkedList::new();
                for i in 0..n as u64 {
                    if i % 2 == 0 {
                        l.add_last(black_box(i))
                    } else {
                        l.add_first(black_box(i))
                    };
                }
                let s: u64 = l.iter().sum();
                while l.remove_first().is_ok() {}
                s
            })
        });
        g.bench_with_input(BenchmarkId::new("std::LinkedList", n), &n, |b, &n| {
            b.iter(|| {
                let mut l = std::collections::LinkedList::new();
                for i in 0..n as u64 {
                    if i % 2 == 0 {
                        l.push_back(black_box(i))
                    } else {
                        l.push_front(black_box(i))
                    };
                }
                let s: u64 = l.iter().sum();
                while l.pop_front().is_some() {}
                s
            })
        });
        g.bench_with_input(BenchmarkId::new("std::VecDeque", n), &n, |b, &n| {
            b.iter(|| {
                let mut l = VecDeque::new();
                for i in 0..n as u64 {
                    if i % 2 == 0 {
                        l.push_back(black_box(i))
                    } else {
                        l.push_front(black_box(i))
                    };
                }
                let s: u64 = l.iter().sum();
                while l.pop_front().is_some() {}
                s
            })
        });
    }
    g.finish();
}

fn sorted_list_lookup(c: &mut Criterion) {
    let mut g = c.benchmark_group("sorted_lookup");
    for n in SIZES {
        let data = keys(n);
        let list: SortedList<u64, u64> = data.iter().map(|&k| (k, k)).collect();
        let tree: BTreeMap<u64, u64> = data.iter().map(|&k| (k, k)).collect();
        let dict: SortedDictionary<u64, u64> = data.iter().map(|&k| (k, k)).collect();
        g.bench_with_input(BenchmarkId::new("rustnet::SortedList", n), &data, |b, data| {
            b.iter(|| data.iter().filter_map(|k| list.try_get_value(black_box(k))).sum::<u64>())
        });
        g.bench_with_input(BenchmarkId::new("rustnet::SortedDictionary", n), &data, |b, data| {
            b.iter(|| data.iter().filter_map(|k| dict.try_get_value(black_box(k))).sum::<u64>())
        });
        g.bench_with_input(BenchmarkId::new("std::BTreeMap", n), &data, |b, data| {
            b.iter(|| data.iter().filter_map(|k| tree.get(black_box(k))).sum::<u64>())
        });
    }
    g.finish();
}

criterion_group!(benches, priority_queue, linked_list, sorted_list_lookup);
criterion_main!(benches);
