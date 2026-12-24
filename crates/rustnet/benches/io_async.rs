//! Compares rustnet's asynchronous `System.IO` members with `tokio::fs`.
//!
//! Run with `cargo bench -p rustnet --bench io_async --features threading`.

use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use rustnet::system::io::{
    AsyncTextReader, AsyncTextWriter, File, FileMode, FileStream, MemoryStream, Path, Stream, StreamReader,
    StreamWriter,
};
use std::hint::black_box;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};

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

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread().worker_threads(2).build().unwrap()
}

fn read_all_text(c: &mut Criterion) {
    let rt = runtime();
    for lines in [10, 100_000] {
        let file = TempFile::with_lines(lines);
        let mut g = c.benchmark_group(format!("read_all_text_async_{lines}_lines"));
        g.throughput(Throughput::Bytes(std::fs::metadata(&file.0).unwrap().len()));
        g.bench_function("rustnet::File::read_all_text_async", |b| {
            b.to_async(&rt).iter(|| async { File::read_all_text_async(black_box(&file.0)).await.unwrap() })
        });
        g.bench_function("tokio::fs::read_to_string", |b| {
            b.to_async(&rt).iter(|| async { tokio::fs::read_to_string(black_box(&file.0)).await.unwrap() })
        });
        g.finish();
    }
}

fn read_lines(c: &mut Criterion) {
    let rt = runtime();
    let file = TempFile::with_lines(100_000);
    let mut g = c.benchmark_group("read_lines_async");
    g.bench_function("rustnet::File::read_lines_async", |b| {
        b.to_async(&rt).iter(|| async {
            let mut lines = File::read_lines_async(&file.0).unwrap();
            let mut total = 0;
            while let Some(line) = lines.next_line_async().await.unwrap() {
                total += line.len();
            }
            total
        })
    });
    g.bench_function("rustnet::StreamReader::read_line_async", |b| {
        b.to_async(&rt).iter(|| async {
            let mut reader = StreamReader::from_path(&file.0).unwrap();
            let mut total = 0;
            while let Some(line) = reader.read_line_async().await.unwrap() {
                total += line.len();
            }
            total
        })
    });
    for capacity in [4096, 64 * 1024] {
        g.bench_function(format!("tokio::BufReader::next_line, {capacity} byte buffer"), |b| {
            b.to_async(&rt).iter(|| async {
                let open = tokio::fs::File::open(&file.0).await.unwrap();
                let mut lines = tokio::io::BufReader::with_capacity(capacity, open).lines();
                let mut total = 0;
                while let Some(line) = lines.next_line().await.unwrap() {
                    total += line.len();
                }
                total
            })
        });
    }
    g.finish();
}

fn write_lines(c: &mut Criterion) {
    let rt = runtime();
    let file = TempFile::with_lines(0);
    let mut g = c.benchmark_group("write_lines_async_100k");
    g.bench_function("rustnet::StreamWriter", |b| {
        b.to_async(&rt).iter(|| async {
            let mut w = StreamWriter::from_path(&file.0).unwrap();
            for i in 0..100_000 {
                w.write_line_async(i).await.unwrap();
            }
            w.flush_async().await.unwrap();
        })
    });
    g.bench_function("tokio::BufWriter", |b| {
        b.to_async(&rt).iter(|| async {
            let created = tokio::fs::File::create(&file.0).await.unwrap();
            let mut w = tokio::io::BufWriter::with_capacity(4096, created);
            for i in 0..100_000 {
                w.write_all(format!("{i}\n").as_bytes()).await.unwrap();
            }
            w.flush().await.unwrap();
        })
    });
    g.finish();
}

fn streams(c: &mut Criterion) {
    let rt = runtime();
    let file = TempFile::with_lines(100_000);
    let mut g = c.benchmark_group("read_stream_64k");
    g.throughput(Throughput::Bytes(std::fs::metadata(&file.0).unwrap().len()));
    g.bench_function("rustnet::FileStream::read_async", |b| {
        b.to_async(&rt).iter(|| async {
            let mut stream = FileStream::new(&file.0, FileMode::Open).unwrap();
            let (mut buffer, mut total) = (vec![0; 65536], 0);
            while let Ok(n @ 1..) = stream.read_async(&mut buffer).await {
                total += n;
            }
            total
        })
    });
    g.bench_function("tokio::fs::File::read", |b| {
        b.to_async(&rt).iter(|| async {
            let mut stream = tokio::fs::File::open(&file.0).await.unwrap();
            let (mut buffer, mut total) = (vec![0; 65536], 0);
            while let Ok(n @ 1..) = stream.read(&mut buffer).await {
                total += n;
            }
            total
        })
    });
    g.finish();

    // A buffered read finishes at once and allocates nothing.
    let mut g = c.benchmark_group("memory_stream_100k_reads_of_4");
    let bytes = vec![1u8; 400_000];
    g.bench_function("read_async", |b| {
        b.to_async(&rt).iter(|| async {
            let mut stream = MemoryStream::from(&bytes[..]);
            let mut buffer = [0; 4];
            while stream.read_async(black_box(&mut buffer)).await.unwrap() > 0 {}
        })
    });
    g.bench_function("read", |b| {
        b.iter(|| {
            let mut stream = MemoryStream::from(&bytes[..]);
            let mut buffer = [0; 4];
            while std::io::Read::read(&mut stream, black_box(&mut buffer)).unwrap() > 0 {}
        })
    });
    g.finish();
}

criterion_group!(benches, read_all_text, read_lines, write_lines, streams);
criterion_main!(benches);
