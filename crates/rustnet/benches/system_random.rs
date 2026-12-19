//! `System.Random`: the unseeded Xoshiro256** generator, the seeded .NET
//! compatible one, and `Random.Shared`, with a plain Xoshiro step as the
//! floor.
//!
//! Run with `cargo bench -p rustnet --bench system_random`.

use criterion::{Criterion, criterion_group, criterion_main};
use rustnet::system::Random;
use std::hint::black_box;

fn random(c: &mut Criterion) {
    let mut g = c.benchmark_group("random");
    let mut unseeded = Random::new();
    let mut seeded = Random::with_seed(42);
    g.bench_function("Random::new next_max", |b| b.iter(|| unseeded.next_max(black_box(1000)).unwrap()));
    g.bench_function("Random::with_seed next_max", |b| b.iter(|| seeded.next_max(black_box(1000)).unwrap()));
    g.bench_function("Random::shared next_max", |b| b.iter(|| Random::shared().next_max(black_box(1000)).unwrap()));
    g.bench_function("Random::new next_double", |b| b.iter(|| unseeded.next_double()));
    g.bench_function("Random::new next_int64_max", |b| b.iter(|| unseeded.next_int64_max(black_box(1 << 40)).unwrap()));
    let mut buf = [0u8; 1024];
    g.bench_function("Random::new next_bytes 1 KiB", |b| b.iter(|| unseeded.next_bytes(black_box(&mut buf))));
    let mut deck: Vec<u32> = (0..52).collect();
    g.bench_function("Random::new shuffle 52", |b| b.iter(|| unseeded.shuffle(black_box(&mut deck))));
    g.bench_function("Random::new get_hex_string 32", |b| b.iter(|| unseeded.get_hex_string(32, true)));
    // The floor: one bare Xoshiro256** step.
    let mut s = [1u64, 2, 3, 4];
    g.bench_function("bare xoshiro256** step", |b| {
        b.iter(|| {
            let result = s[1].wrapping_mul(5).rotate_left(7).wrapping_mul(9);
            let t = s[1] << 17;
            s[2] ^= s[0];
            s[3] ^= s[1];
            s[1] ^= s[2];
            s[0] ^= s[3];
            s[2] ^= t;
            s[3] = s[3].rotate_left(45);
            black_box(result)
        })
    });
    g.finish();
}

criterion_group!(benches, random);
criterion_main!(benches);
