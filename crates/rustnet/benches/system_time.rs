//! Time zone lookups, local-time conversions and date formatting. The std
//! columns are the closest equivalents (`SystemTime::now`, `write!` of the
//! same fields), so they show the cost of the .NET semantics on top.
//!
//! Run with `cargo bench -p rustnet --bench system_time`.

use criterion::{Criterion, criterion_group, criterion_main};
use rustnet::prelude::*;
use std::fmt::Write;
use std::hint::black_box;

fn utc(y: i32, m: u32, d: u32, h: u32) -> DateTime {
    DateTime::new_hms(y, m, d, h, 0, 0).unwrap().specify_kind(DateTimeKind::Utc)
}

fn now(c: &mut Criterion) {
    let mut g = c.benchmark_group("now");
    g.bench_function("DateTime::utc_now", |b| b.iter(|| black_box(DateTime::utc_now())));
    g.bench_function("DateTime::now", |b| b.iter(|| black_box(DateTime::now())));
    g.bench_function("DateTimeOffset::now", |b| b.iter(|| black_box(DateTimeOffset::now())));
    g.bench_function("std SystemTime::now", |b| b.iter(|| black_box(std::time::SystemTime::now())));
    g.finish();
}

fn zone_queries(c: &mut Criterion) {
    let zone = TimeZoneInfo::try_find_system_time_zone_by_id("America/New_York").unwrap_or_else(TimeZoneInfo::local);
    let instants: Vec<DateTime> = (0..64).map(|i| utc(1990 + i % 60, 1 + (i as u32 % 12), 15, 12)).collect();
    let locals: Vec<DateTime> = instants.iter().map(|t| t.specify_kind(DateTimeKind::Unspecified)).collect();
    let mut g = c.benchmark_group("time_zone");
    g.bench_function("get_utc_offset(utc) x64", |b| {
        b.iter(|| {
            for &t in &instants {
                black_box(zone.get_utc_offset(black_box(t)));
            }
        })
    });
    g.bench_function("get_utc_offset(local) x64", |b| {
        b.iter(|| {
            for &t in &locals {
                black_box(zone.get_utc_offset(black_box(t)));
            }
        })
    });
    g.bench_function("convert_time_from_utc x64", |b| {
        b.iter(|| {
            for &t in &instants {
                black_box(TimeZoneInfo::convert_time_from_utc(black_box(t), &zone).unwrap());
            }
        })
    });
    g.bench_function("to_local_time x64", |b| {
        b.iter(|| {
            for &t in &instants {
                black_box(black_box(t).to_local_time());
            }
        })
    });
    g.bench_function("find_system_time_zone_by_id (cached)", |b| {
        b.iter(|| black_box(TimeZoneInfo::find_system_time_zone_by_id(black_box("UTC")).unwrap()))
    });
    g.finish();
}

fn format(c: &mut Criterion) {
    let dto = DateTimeOffset::new_ymd_hms_ms(2026, 3, 7, 14, 5, 9, 42, TimeSpan::from_hms(2, 0, 0)).unwrap();
    let dt = dto.date_time();
    let mut buf = String::with_capacity(64);
    let mut g = c.benchmark_group("date_format");
    g.bench_function("rustnet o", |b| {
        b.iter(|| {
            buf.clear();
            black_box(dto).format_to(&mut buf, "o", None).unwrap();
            black_box(&buf);
        })
    });
    g.bench_function("std write! (same fields)", |b| {
        b.iter(|| {
            buf.clear();
            let d = black_box(dt);
            write!(
                buf,
                "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:07}+02:00",
                d.year(),
                d.month(),
                d.day(),
                d.hour(),
                d.minute(),
                d.second(),
                d.ticks() % 10_000_000
            )
            .unwrap();
            black_box(&buf);
        })
    });
    g.bench_function("rustnet custom", |b| {
        b.iter(|| {
            buf.clear();
            black_box(dt).format_to(&mut buf, "dddd, dd MMMM yyyy h:mm tt", None).unwrap();
            black_box(&buf);
        })
    });
    g.bench_function("rustnet R", |b| {
        b.iter(|| {
            buf.clear();
            black_box(dto).format_to(&mut buf, "R", None).unwrap();
            black_box(&buf);
        })
    });
    g.finish();
}

criterion_group!(benches, now, zone_queries, format);
criterion_main!(benches);
