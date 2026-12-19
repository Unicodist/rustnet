//! Concurrent collections against the usual Rust choices: `Mutex<VecDeque>`
//! and crossbeam's `SegQueue` for queues, `RwLock<HashMap>` and `DashMap`
//! for dictionaries. Each benchmark runs a fixed amount of work split over
//! several threads.
//!
//! Run with `cargo bench -p rustnet --features concurrent --bench collections_concurrent`.

use criterion::{BenchmarkId, Criterion, criterion_group, criterion_main};
use crossbeam_queue::SegQueue;
use dashmap::DashMap;
use rustnet::system::collections::concurrent::{ConcurrentBag, ConcurrentDictionary, ConcurrentQueue};
use std::collections::{HashMap, VecDeque};
use std::hint::black_box;
use std::sync::{Mutex, RwLock};

const OPS: usize = 100_000;
const THREADS: [usize; 2] = [1, 4];

/// Each thread enqueues `OPS / threads` items, then dequeues as many.
fn run_threads(threads: usize, f: impl Fn(usize) + Sync) {
    std::thread::scope(|s| {
        for t in 0..threads {
            let f = &f;
            s.spawn(move || f(t));
        }
    });
}

fn queue_mpmc(c: &mut Criterion) {
    let mut g = c.benchmark_group("queue_enqueue_then_dequeue");
    for threads in THREADS {
        let per = OPS / threads;
        g.bench_with_input(BenchmarkId::new("ConcurrentQueue", threads), &threads, |b, &threads| {
            b.iter(|| {
                let q = ConcurrentQueue::new();
                run_threads(threads, |_| {
                    (0..per).for_each(|i| q.enqueue(i));
                    (0..per).for_each(|_| {
                        black_box(q.try_dequeue());
                    });
                });
            })
        });
        g.bench_with_input(BenchmarkId::new("crossbeam SegQueue", threads), &threads, |b, &threads| {
            b.iter(|| {
                let q = SegQueue::new();
                run_threads(threads, |_| {
                    (0..per).for_each(|i| q.push(i));
                    (0..per).for_each(|_| {
                        black_box(q.pop());
                    });
                });
            })
        });
        g.bench_with_input(BenchmarkId::new("Mutex<VecDeque>", threads), &threads, |b, &threads| {
            b.iter(|| {
                let q = Mutex::new(VecDeque::new());
                run_threads(threads, |_| {
                    (0..per).for_each(|i| q.lock().unwrap().push_back(i));
                    (0..per).for_each(|_| {
                        black_box(q.lock().unwrap().pop_front());
                    });
                });
            })
        });
    }
    g.finish();
}

fn bag_add_take(c: &mut Criterion) {
    let mut g = c.benchmark_group("bag_add_then_take");
    for threads in THREADS {
        let per = OPS / threads;
        g.bench_with_input(BenchmarkId::new("ConcurrentBag", threads), &threads, |b, &threads| {
            b.iter(|| {
                let bag = ConcurrentBag::new();
                run_threads(threads, |_| {
                    (0..per).for_each(|i| bag.add(i));
                    (0..per).for_each(|_| {
                        black_box(bag.try_take());
                    });
                });
            })
        });
        g.bench_with_input(BenchmarkId::new("Mutex<Vec>", threads), &threads, |b, &threads| {
            b.iter(|| {
                let v = Mutex::new(Vec::new());
                run_threads(threads, |_| {
                    (0..per).for_each(|i| v.lock().unwrap().push(i));
                    (0..per).for_each(|_| {
                        black_box(v.lock().unwrap().pop());
                    });
                });
            })
        });
    }
    g.finish();
}

/// 90% reads, 10% writes over a pre-filled key space.
fn dictionary_mixed(c: &mut Criterion) {
    const KEYS: u64 = 10_000;
    let mut g = c.benchmark_group("dictionary_90_read_10_write");
    for threads in THREADS {
        let per = OPS / threads;
        let key = |t: usize, i: usize| ((t * per + i) as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) % KEYS;
        g.bench_with_input(BenchmarkId::new("ConcurrentDictionary", threads), &threads, |b, &threads| {
            let d: ConcurrentDictionary<u64, u64> = (0..KEYS).map(|k| (k, k)).collect();
            b.iter(|| {
                run_threads(threads, |t| {
                    for i in 0..per {
                        let k = key(t, i);
                        if i % 10 == 0 {
                            d.set(k, i as u64);
                        } else {
                            black_box(d.try_get_value(&k));
                        }
                    }
                });
            })
        });
        g.bench_with_input(BenchmarkId::new("DashMap", threads), &threads, |b, &threads| {
            let d: DashMap<u64, u64> = (0..KEYS).map(|k| (k, k)).collect();
            b.iter(|| {
                run_threads(threads, |t| {
                    for i in 0..per {
                        let k = key(t, i);
                        if i % 10 == 0 {
                            d.insert(k, i as u64);
                        } else {
                            black_box(d.get(&k).map(|v| *v));
                        }
                    }
                });
            })
        });
        g.bench_with_input(BenchmarkId::new("RwLock<HashMap>", threads), &threads, |b, &threads| {
            let d: RwLock<HashMap<u64, u64>> = RwLock::new((0..KEYS).map(|k| (k, k)).collect());
            b.iter(|| {
                run_threads(threads, |t| {
                    for i in 0..per {
                        let k = key(t, i);
                        if i % 10 == 0 {
                            d.write().unwrap().insert(k, i as u64);
                        } else {
                            black_box(d.read().unwrap().get(&k).copied());
                        }
                    }
                });
            })
        });
    }
    g.finish();
}

criterion_group!(benches, queue_mpmc, bag_add_take, dictionary_mixed);
criterion_main!(benches);
