//! rustnet entries reach the installed `log` logger with key-values.

use log::kv::{Key, Value, VisitSource};
use rustnet_extensions_logging::*;
use rustnet_extensions_logging_log::LogCrateLoggerExtensions;
use std::sync::Mutex;

static RECORDS: Mutex<Vec<String>> = Mutex::new(Vec::new());

struct Capture;

struct Kvs(Vec<String>);
impl<'kvs> VisitSource<'kvs> for Kvs {
    fn visit_pair(&mut self, key: Key<'kvs>, value: Value<'kvs>) -> Result<(), log::kv::Error> {
        self.0.push(format!("{key}={value}"));
        Ok(())
    }
}

impl log::Log for Capture {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.level() <= log::Level::Info
    }
    fn log(&self, record: &log::Record<'_>) {
        let mut kvs = Kvs(Vec::new());
        record.key_values().visit(&mut kvs).unwrap();
        RECORDS.lock().unwrap().push(format!(
            "{}|{}|{}|{}",
            record.target(),
            record.level(),
            record.args(),
            kvs.0.join(",")
        ));
    }
    fn flush(&self) {}
}

#[test]
fn entries_become_log_records() {
    log::set_logger(&Capture).unwrap();
    log::set_max_level(log::LevelFilter::Trace);
    let factory = LoggerFactory::create(|logging| logging.add_log_crate().set_minimum_level(LogLevel::Trace)).unwrap();
    let logger = factory.create_logger("app::orders");
    assert!(!logger.is_enabled(LogLevel::Debug), "the log logger's own filter applies");
    log_debug!(logger, "dropped");
    log_critical!(
        logger,
        exception = rustnet_system::Exception::new("boom"),
        "Order {Id} for {Who} ({Big}, {Ok})",
        7,
        "ann",
        u128::MAX,
        true
    );
    assert_eq!(
        *RECORDS.lock().unwrap(),
        [format!(
            "app::orders|ERROR|Order 7 for ann ({}, True): System.Exception: boom|Id=7,Who=ann,Big={},Ok=true",
            u128::MAX,
            u128::MAX
        )]
    );
}
