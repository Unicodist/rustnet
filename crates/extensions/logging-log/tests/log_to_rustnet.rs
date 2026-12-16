//! `log` records reach rustnet providers; a round trip does not loop.

use rustnet_extensions_logging::*;
use rustnet_extensions_logging_log::{LogCrateLoggerExtensions, install};
use rustnet_system::Exception;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Recorder(Mutex<Vec<String>>);

struct RecorderProvider(Arc<Recorder>);
struct RecorderLogger(Arc<Recorder>, String);

impl ILoggerProvider for RecorderProvider {
    fn create_logger(&self, category: &str) -> Arc<dyn ILogger> {
        Arc::new(RecorderLogger(self.0.clone(), category.into()))
    }
}

impl ILogger for RecorderLogger {
    fn log(&self, level: LogLevel, _: EventId, state: &dyn LogState, _: Option<&Exception>) {
        let props: Vec<String> = state.properties().map(|(k, v)| format!("{k}={v}")).collect();
        self.0.0.lock().unwrap().push(format!("{}|{level}|{state}|{}", self.1, props.join(",")));
    }
    fn is_enabled(&self, _: LogLevel) -> bool {
        true
    }
    fn begin_scope(&self, _: ScopeState) -> LoggerScope {
        LoggerScope::none()
    }
}

#[test]
fn log_records_reach_rustnet_without_looping() {
    let recorder = Arc::new(Recorder::default());
    let r = recorder.clone();
    let factory = LoggerFactory::create(move |logging| {
        logging
            .add_provider_instance(Arc::new(RecorderProvider(r.clone())))
            .add_log_crate()
            .set_minimum_level(LogLevel::Debug)
            .add_filter("quiet", LogLevel::Error)
    })
    .unwrap();
    install(Arc::new(factory.clone()), log::LevelFilter::Trace).unwrap();

    log::info!(target: "my_crate::db", attempt = 2; "connected in {} ms", 12);
    log::trace!(target: "my_crate", "below the minimum");
    log::warn!(target: "quiet::thing", "filtered");
    assert!(!log::log_enabled!(target: "quiet", log::Level::Warn));

    // rustnet -> log -> (bridge refuses to send it back) : recorded once.
    log_warning!(factory.create_logger("app"), "from rustnet {N}", 1);

    assert_eq!(
        *recorder.0.lock().unwrap(),
        [
            "my_crate::db|Information|connected in 12 ms|attempt=2",
            "app|Warning|from rustnet 1|N=1,{OriginalFormat}=from rustnet {N}"
        ]
    );
}
