//! The bridge installed both ways with no other provider: neither
//! `is_enabled` nor `log` may recurse (each test binary owns the global
//! `log` logger, so this lives in its own file).

use rustnet_extensions_logging::*;
use rustnet_extensions_logging_log::{LogCrateLoggerExtensions, install};
use std::sync::Arc;

#[test]
fn enabled_checks_and_entries_do_not_loop() {
    let factory =
        LoggerFactory::create(|logging| logging.add_log_crate().add_filter("quiet", LogLevel::Error)).unwrap();
    install(Arc::new(factory.clone()), log::LevelFilter::Trace).unwrap();

    let logger = factory.create_logger("app");
    // Only the bridge is registered, and asking it whether `log` is enabled
    // would ask rustnet again: the answer inside the crossing is "no".
    assert!(!logger.is_enabled(LogLevel::Information));
    log_information!(logger, "hi {N}", 1);
    log_critical!(factory.create_logger("quiet"), "filtered");
    assert!(!log::log_enabled!(target: "app", log::Level::Info));
    log::info!(target: "app", "from log");
}
