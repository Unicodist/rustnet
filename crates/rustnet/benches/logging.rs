//! rustnet logging against `tracing` and `log`.
//!
//! - `disabled`: a debug call when the minimum level is Information. This
//!   is the cost every filtered-out log statement pays.
//! - `enabled`: a structured call with two properties, formatted into a
//!   reused buffer by a minimal sink (no I/O), so the columns compare the
//!   pipelines rather than the output.
//!
//! Run with `cargo bench -p rustnet --bench logging`.

use criterion::{Criterion, criterion_group, criterion_main};
use rustnet::microsoft::extensions::logging::*;
use rustnet::system::Exception;
use std::cell::RefCell;
use std::fmt::Write;
use std::hint::black_box;
use std::sync::Arc;

thread_local! {
    static BUFFER: RefCell<String> = RefCell::new(String::with_capacity(256));
}

/// Formats each entry into a thread-local buffer.
struct SinkProvider;
struct SinkLogger;

impl ILoggerProvider for SinkProvider {
    fn create_logger(&self, _: &str) -> Arc<dyn ILogger> {
        Arc::new(SinkLogger)
    }
}

impl ILogger for SinkLogger {
    fn log(&self, _: LogLevel, _: EventId, state: &dyn LogState, _: Option<&Exception>) {
        BUFFER.with(|b| {
            let mut b = b.borrow_mut();
            b.clear();
            write!(b, "{state}").unwrap();
            black_box(&*b);
        });
    }
    fn is_enabled(&self, _: LogLevel) -> bool {
        true
    }
    fn begin_scope(&self, _: ScopeState) -> LoggerScope {
        LoggerScope::none()
    }
}

/// The `tracing` equivalent of [`SinkLogger`]: formats the message and fields.
struct TracingSink;

struct Fields<'a>(&'a mut String);
impl tracing::field::Visit for Fields<'_> {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            write!(self.0, "{value:?}").unwrap();
        } else {
            write!(self.0, " {}={value:?}", field.name()).unwrap();
        }
    }
    fn record_u64(&mut self, field: &tracing::field::Field, value: u64) {
        write!(self.0, " {}={value}", field.name()).unwrap();
    }
    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        write!(self.0, " {}={value}", field.name()).unwrap();
    }
}

impl tracing::Subscriber for TracingSink {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        *metadata.level() <= tracing::Level::INFO
    }
    fn max_level_hint(&self) -> Option<tracing::level_filters::LevelFilter> {
        Some(tracing::level_filters::LevelFilter::INFO)
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        BUFFER.with(|b| {
            let mut b = b.borrow_mut();
            b.clear();
            event.record(&mut Fields(&mut b));
            black_box(&*b);
        });
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

/// The `log` equivalent.
struct LogSink;
impl log::Log for LogSink {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.level() <= log::Level::Info
    }
    fn log(&self, record: &log::Record<'_>) {
        BUFFER.with(|b| {
            let mut b = b.borrow_mut();
            b.clear();
            write!(b, "{}", record.args()).unwrap();
            black_box(&*b);
        });
    }
    fn flush(&self) {}
}

fn factory() -> LoggerFactory {
    LoggerFactory::create(|logging| logging.add_provider_instance(Arc::new(SinkProvider))).unwrap()
}

fn benches(c: &mut Criterion) {
    let factory = factory();
    let logger: Logger<SinkProvider> = factory.create_logger_of::<SinkProvider>();
    log::set_logger(&LogSink).unwrap();
    log::set_max_level(log::LevelFilter::Info);
    let dispatch = tracing::Dispatch::new(TracingSink);

    let mut g = c.benchmark_group("disabled");
    g.bench_function("rustnet log_debug!", |b| {
        b.iter(|| log_debug!(logger, "Order {OrderId} for {Customer}", black_box(42u64), black_box("ann")))
    });
    tracing::dispatcher::with_default(&dispatch, || {
        g.bench_function("tracing debug!", |b| {
            b.iter(|| tracing::debug!(order_id = black_box(42u64), customer = black_box("ann"), "Order placed"))
        });
    });
    g.bench_function("log debug!", |b| b.iter(|| log::debug!("Order {} for {}", black_box(42u64), black_box("ann"))));
    g.finish();

    let mut g = c.benchmark_group("enabled");
    g.bench_function("rustnet log_information!", |b| {
        b.iter(|| log_information!(logger, "Order {OrderId} for {Customer}", black_box(42u64), black_box("ann")))
    });
    g.bench_function("rustnet log_information (runtime template)", |b| {
        b.iter(|| {
            logger.log_information(
                "Order {OrderId} for {Customer}",
                &[LogValue::U64(black_box(42)), LogValue::Str(black_box("ann"))],
            )
        })
    });
    tracing::dispatcher::with_default(&dispatch, || {
        g.bench_function("tracing info!", |b| {
            b.iter(|| tracing::info!(order_id = black_box(42u64), customer = black_box("ann"), "Order placed"))
        });
    });
    g.bench_function("log info!", |b| b.iter(|| log::info!("Order {} for {}", black_box(42u64), black_box("ann"))));
    g.finish();
}

criterion_group!(logging, benches);
criterion_main!(logging);
