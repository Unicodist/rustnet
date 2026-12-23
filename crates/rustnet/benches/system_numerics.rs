//! Compares `BigInteger` with the num-bigint crate, from the inline `u64`
//! case to tens of thousands of digits.
//!
//! Run with `cargo bench -p rustnet --bench system_numerics`.

use criterion::{BenchmarkId, Criterion, criterion_group, criterion_main};
use num_bigint::BigInt;
use rustnet::system::IParsable;
use rustnet::system::numerics::BigInteger;
use std::hint::black_box;

/// A number of `limbs` 64-bit digits as little-endian bytes.
fn bytes(limbs: usize, mut seed: u64) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(limbs * 8);
    for _ in 0..limbs {
        seed = seed.wrapping_mul(0x5851_F42D_4C95_7F2D).wrapping_add(0x1405_7B7E_F767_814F);
        bytes.extend((seed ^ (seed >> 29)).to_le_bytes());
    }
    // Positive, with the top limb in use.
    bytes[limbs * 8 - 1] = 0x55;
    bytes
}

macro_rules! compare {
    ($group:ident, $size:expr, $ours:expr, $theirs:expr) => {
        $group.bench_function(BenchmarkId::new("rustnet", $size), |b| b.iter(|| $ours));
        $group.bench_function(BenchmarkId::new("num-bigint", $size), |b| b.iter(|| $theirs));
    };
}

fn arithmetic(c: &mut Criterion) {
    for (name, sizes) in [("add", &[1usize, 16, 1024][..]), ("mul", &[1, 16, 128, 2048]), ("div", &[1, 16, 128, 2048])]
    {
        let mut g = c.benchmark_group(format!("biginteger_{name}"));
        for &size in sizes {
            let (a, b, wide) = (bytes(size, 1), bytes(size, 2), bytes(size * 2, 3));
            let (x, y, z) =
                (BigInteger::from_byte_array(&a), BigInteger::from_byte_array(&b), BigInteger::from_byte_array(&wide));
            let (p, q, r) = (
                BigInt::from_signed_bytes_le(&a),
                BigInt::from_signed_bytes_le(&b),
                BigInt::from_signed_bytes_le(&wide),
            );
            match name {
                "add" => {
                    compare!(g, size, black_box(&x) + black_box(&y), black_box(&p) + black_box(&q));
                }
                "mul" => {
                    compare!(g, size, black_box(&x) * black_box(&y), black_box(&p) * black_box(&q));
                }
                _ => {
                    compare!(g, size, black_box(&z) / black_box(&y), black_box(&r) / black_box(&q));
                }
            }
        }
    }
}

fn text(c: &mut Criterion) {
    let mut g = c.benchmark_group("biginteger_to_string");
    for size in [1, 16, 1024] {
        let a = bytes(size, 1);
        let (x, p) = (BigInteger::from_byte_array(&a), BigInt::from_signed_bytes_le(&a));
        compare!(g, size, black_box(&x).to_string(), black_box(&p).to_string());
    }
    g.finish();

    let mut g = c.benchmark_group("biginteger_parse");
    for size in [1, 16, 1024] {
        let s = BigInteger::from_byte_array(&bytes(size, 1)).to_string();
        compare!(g, size, BigInteger::parse(black_box(&s)).unwrap(), black_box(&s).parse::<BigInt>().unwrap());
    }
}

fn powers(c: &mut Criterion) {
    let mut g = c.benchmark_group("biginteger_mod_pow");
    let (a, e, mut m) = (bytes(16, 1), bytes(16, 2), bytes(16, 3));
    m[0] |= 1;
    let (x, y, z) = (BigInteger::from_byte_array(&a), BigInteger::from_byte_array(&e), BigInteger::from_byte_array(&m));
    let (p, q, r) =
        (BigInt::from_signed_bytes_le(&a), BigInt::from_signed_bytes_le(&e), BigInt::from_signed_bytes_le(&m));
    compare!(g, "1024 bits", black_box(&x).mod_pow(&y, &z).unwrap(), black_box(&p).modpow(&q, &r));
    g.finish();

    let mut g = c.benchmark_group("biginteger_factorial");
    compare!(
        g,
        "1000",
        (1..=black_box(1000u64)).fold(BigInteger::ONE, |product, i| product * i),
        (1..=black_box(1000u64)).fold(BigInt::from(1), |product, i| product * i)
    );
}

criterion_group!(benches, arithmetic, text, powers);
criterion_main!(benches);
