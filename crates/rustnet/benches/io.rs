//! Compares rustnet's `System.IO` types with the std equivalents.
//!
//! Run with `cargo bench -p rustnet --bench io`.

use criterion::{BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
use rustnet::system::io::{
    BinaryReader, BinaryWriter, File, FileStream, MemoryStream, Path, Stream, StreamReader, StreamWriter, TextReader,
    TextWriter,
};
use std::hint::black_box;
use std::io::{BufRead, BufReader, BufWriter, Cursor, Read, Write};

struct TempFile(String);

impl TempFile {
    fn with_lines(lines: usize) -> TempFile {
        let path = Path::combine(&Path::get_temp_path(), &format!("rustnet-bench-{}", Path::get_random_file_name()));
        let text: String = (0..lines).map(|i| format!("line number {i} with some padding text\n")).collect();
        std::fs::write(&path, text).unwrap();
        TempFile(path)
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn read_all_text(c: &mut Criterion) {
    let file = TempFile::with_lines(100_000);
    let len = std::fs::metadata(&file.0).unwrap().len();
    let mut g = c.benchmark_group("read_all_text");
    g.throughput(Throughput::Bytes(len));
    g.bench_function("rustnet::File::read_all_text", |b| b.iter(|| File::read_all_text(black_box(&file.0)).unwrap()));
    g.bench_function("std::fs::read_to_string", |b| b.iter(|| std::fs::read_to_string(black_box(&file.0)).unwrap()));
    g.finish();
}

fn read_lines(c: &mut Criterion) {
    let file = TempFile::with_lines(100_000);
    let mut g = c.benchmark_group("read_lines");
    g.bench_function("rustnet::StreamReader::read_line_into", |b| {
        b.iter(|| {
            let mut reader = StreamReader::from_path(&file.0).unwrap();
            let mut line = String::new();
            let mut total = 0;
            while reader.read_line_into(&mut line).unwrap() {
                total += line.len();
                line.clear();
            }
            total
        })
    });
    g.bench_function("std::BufReader::read_line", |b| {
        b.iter(|| {
            let mut reader = BufReader::new(std::fs::File::open(&file.0).unwrap());
            let mut line = String::new();
            let mut total = 0;
            while reader.read_line(&mut line).unwrap() > 0 {
                total += line.trim_end_matches(['\n', '\r']).len();
                line.clear();
            }
            total
        })
    });
    g.bench_function("rustnet::File::read_lines", |b| {
        b.iter(|| File::read_lines(&file.0).unwrap().map(|l| l.unwrap().len()).sum::<usize>())
    });
    g.bench_function("std::BufRead::lines", |b| {
        b.iter(|| {
            BufReader::new(std::fs::File::open(&file.0).unwrap()).lines().map(|l| l.unwrap().len()).sum::<usize>()
        })
    });
    g.finish();
}

fn write_text(c: &mut Criterion) {
    let path = Path::combine(&Path::get_temp_path(), &format!("rustnet-bench-{}", Path::get_random_file_name()));
    let mut g = c.benchmark_group("write_lines_100k");
    g.bench_function("rustnet::StreamWriter", |b| {
        b.iter(|| {
            let mut w = StreamWriter::from_path(&path).unwrap();
            for i in 0..100_000 {
                w.write_str("line ").unwrap();
                w.write(i).unwrap();
                w.write_line_empty().unwrap();
            }
            w.flush().unwrap();
        })
    });
    g.bench_function("std::BufWriter", |b| {
        b.iter(|| {
            let mut w = BufWriter::with_capacity(4096, std::fs::File::create(&path).unwrap());
            for i in 0..100_000 {
                w.write_all(b"line ").unwrap();
                write!(w, "{i}").unwrap();
                w.write_all(b"\n").unwrap();
            }
            w.flush().unwrap();
        })
    });
    g.finish();
    let _ = std::fs::remove_file(&path);
}

fn file_stream_small_reads(c: &mut Criterion) {
    let file = TempFile::with_lines(20_000);
    let mut g = c.benchmark_group("small_reads_16b");
    g.bench_function("rustnet::FileStream", |b| {
        b.iter(|| {
            let mut fs = FileStream::with_access(
                &file.0,
                rustnet::system::io::FileMode::Open,
                rustnet::system::io::FileAccess::Read,
            )
            .unwrap();
            let mut buf = [0u8; 16];
            let mut n = 0;
            while let Ok(k @ 1..) = fs.read(&mut buf) {
                n += k;
            }
            n
        })
    });
    g.bench_function("std::BufReader<File>", |b| {
        b.iter(|| {
            let mut r = BufReader::with_capacity(4096, std::fs::File::open(&file.0).unwrap());
            let mut buf = [0u8; 16];
            let mut n = 0;
            while let Ok(k @ 1..) = r.read(&mut buf) {
                n += k;
            }
            n
        })
    });
    g.finish();
}

fn memory_stream(c: &mut Criterion) {
    let mut g = c.benchmark_group("memory_stream_write_read");
    for n in [1_000usize, 100_000] {
        g.bench_with_input(BenchmarkId::new("rustnet::MemoryStream", n), &n, |b, &n| {
            b.iter(|| {
                let mut ms = MemoryStream::new();
                for i in 0..n {
                    ms.write_all(&(i as u32).to_le_bytes()).unwrap();
                }
                ms.set_position(0).unwrap();
                let mut buf = [0u8; 4];
                let mut sum = 0u64;
                while ms.read(&mut buf).unwrap() == 4 {
                    sum += u64::from(u32::from_le_bytes(buf));
                }
                sum
            })
        });
        g.bench_with_input(BenchmarkId::new("std::Cursor<Vec>", n), &n, |b, &n| {
            b.iter(|| {
                let mut ms = Cursor::new(Vec::new());
                for i in 0..n {
                    ms.write_all(&(i as u32).to_le_bytes()).unwrap();
                }
                ms.set_position(0);
                let mut buf = [0u8; 4];
                let mut sum = 0u64;
                while ms.read(&mut buf).unwrap() == 4 {
                    sum += u64::from(u32::from_le_bytes(buf));
                }
                sum
            })
        });
    }
    g.finish();
}

fn binary_round_trip(c: &mut Criterion) {
    let mut g = c.benchmark_group("binary_writer_reader_10k");
    g.bench_function("rustnet::BinaryWriter/Reader", |b| {
        b.iter(|| {
            let mut w = BinaryWriter::new(MemoryStream::new());
            for i in 0..10_000i32 {
                w.write(i).unwrap();
                w.write(f64::from(i)).unwrap();
            }
            let mut ms = w.into_inner().unwrap();
            ms.set_position(0).unwrap();
            let mut r = BinaryReader::new(ms);
            let mut sum = 0f64;
            for _ in 0..10_000 {
                sum += f64::from(r.read_int32().unwrap()) + r.read_double().unwrap();
            }
            sum
        })
    });
    g.bench_function("std::Cursor + to_le_bytes", |b| {
        b.iter(|| {
            let mut w = Cursor::new(Vec::new());
            for i in 0..10_000i32 {
                w.write_all(&i.to_le_bytes()).unwrap();
                w.write_all(&f64::from(i).to_le_bytes()).unwrap();
            }
            w.set_position(0);
            let mut sum = 0f64;
            let (mut a, mut d) = ([0u8; 4], [0u8; 8]);
            for _ in 0..10_000 {
                w.read_exact(&mut a).unwrap();
                w.read_exact(&mut d).unwrap();
                sum += f64::from(i32::from_le_bytes(a)) + f64::from_le_bytes(d);
            }
            sum
        })
    });
    g.finish();
}

fn path_ops(c: &mut Criterion) {
    let mut g = c.benchmark_group("path");
    let base = "/var/log/app";
    g.bench_function("rustnet::Path::combine + get_extension", |b| {
        b.iter(|| {
            let p = Path::combine(black_box(base), black_box("today.2026.log"));
            Path::get_extension(&p).len() + Path::get_file_name(&p).len()
        })
    });
    g.bench_function("std::Path::join + extension", |b| {
        b.iter(|| {
            let p = std::path::Path::new(black_box(base)).join(black_box("today.2026.log"));
            p.extension().map_or(0, |e| e.len() + 1) + p.file_name().map_or(0, |n| n.len())
        })
    });
    g.finish();
}

criterion_group!(
    benches,
    read_all_text,
    read_lines,
    write_text,
    file_stream_small_reads,
    memory_stream,
    binary_round_trip,
    path_ops
);
criterion_main!(benches);
