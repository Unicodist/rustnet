//! The log macros against a recording logger.

use rustnet_extensions_logging_abstractions::*;
use rustnet_system::{Exception, Guid};
use std::cell::Cell;
use std::fmt;
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, PartialEq)]
struct Entry {
    level: LogLevel,
    event: (i32, Option<&'static str>),
    message: String,
    properties: Vec<(String, String)>,
    exception: Option<String>,
}

#[derive(Default)]
struct Recorder {
    min: Option<LogLevel>,
    entries: Mutex<Vec<Entry>>,
    scopes: LoggerExternalScopeProvider,
}

impl Recorder {
    fn at(min: LogLevel) -> Self {
        Self { min: Some(min), ..Default::default() }
    }
    fn take(&self) -> Vec<Entry> {
        std::mem::take(&mut self.entries.lock().unwrap())
    }
    fn scopes(&self) -> Vec<String> {
        let mut out = Vec::new();
        self.scopes.for_each_scope(&mut |s| out.push(s.to_string()));
        out
    }
}

impl ILogger for Recorder {
    fn log(&self, level: LogLevel, event_id: EventId, state: &dyn LogState, exception: Option<&Exception>) {
        self.entries.lock().unwrap().push(Entry {
            level,
            event: (event_id.id(), event_id.name()),
            message: state.to_string(),
            properties: state.properties().map(|(n, v)| (n.to_owned(), format!("{v:?}"))).collect(),
            exception: exception.map(|e| e.to_string()),
        });
    }
    fn is_enabled(&self, level: LogLevel) -> bool {
        level >= self.min.unwrap_or(LogLevel::Trace)
    }
    fn begin_scope(&self, state: ScopeState) -> LoggerScope {
        self.scopes.push(state)
    }
}

#[test]
fn positional_holes_typed_values_and_original_format() {
    let r = Recorder::default();
    log_information!(r, "Order {OrderId} for {Customer} totals {Total:F2}", 42u64, "Ann", 9.5);
    let e = &r.take()[0];
    assert_eq!(e.level, LogLevel::Information);
    assert_eq!(e.message, "Order 42 for Ann totals 9.50");
    assert_eq!(
        e.properties,
        [
            ("OrderId".to_owned(), "42".to_owned()),
            ("Customer".to_owned(), "\"Ann\"".to_owned()),
            ("Total".to_owned(), "9.5".to_owned()),
            (ORIGINAL_FORMAT.to_owned(), "\"Order {OrderId} for {Customer} totals {Total:F2}\"".to_owned()),
        ]
    );
}

#[test]
fn every_level_macro_and_log_with_runtime_level() {
    let r = Recorder::default();
    log_trace!(r, "t");
    log_debug!(r, "d");
    log_information!(r, "i");
    log_warning!(r, "w");
    log_error!(r, "e");
    log_critical!(r, "c");
    log!(r, LogLevel::Warning, "runtime {X}", 1);
    log!(r, LogLevel::None, "never");
    let levels: Vec<_> = r.take().into_iter().map(|e| e.level).collect();
    use LogLevel::*;
    assert_eq!(levels, [Trace, Debug, Information, Warning, Error, Critical, Warning]);
}

#[test]
fn disabled_levels_do_not_evaluate_arguments() {
    let r = Recorder::at(LogLevel::Warning);
    let calls = Cell::new(0);
    let expensive = || {
        calls.set(calls.get() + 1);
        5
    };
    log_debug!(r, "value {V}", expensive());
    assert_eq!(calls.get(), 0);
    log_warning!(r, "value {V}", expensive());
    assert_eq!(calls.get(), 1);
    assert_eq!(r.take().len(), 1);
}

#[test]
fn event_ids_and_exceptions() {
    const PLACED: EventId = EventId::new(1001, "OrderPlaced");
    let r = Recorder::default();
    let error = Exception::invalid_operation("boom");
    log_error!(r, event_id = PLACED, exception = &error, "Failed {Id}", 3);
    log_error!(r, exception = error.clone(), event_id = 7, "Failed");
    let none: Option<&Exception> = None;
    log_error!(r, exception = none, "No exception");
    let entries = r.take();
    assert_eq!(entries[0].event, (1001, Some("OrderPlaced")));
    assert_eq!(entries[0].exception.as_deref(), Some("System.InvalidOperationException: boom"));
    assert_eq!(entries[1].event, (7, None));
    assert!(entries[1].exception.is_some());
    assert_eq!(entries[2].exception, None);
}

struct OnlyDisplay;
impl fmt::Display for OnlyDisplay {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("shown")
    }
}

#[derive(Debug)]
struct OnlyDebug {
    #[allow(dead_code)]
    x: i32,
}

#[test]
fn values_fall_back_to_display_then_debug() {
    let r = Recorder::default();
    let items = vec![1, 2, 3];
    let missing: Option<i32> = None;
    let g = Guid::EMPTY;
    log_information!(
        r,
        "{A} {B} {C} {D} {E} {F} {G:N}",
        OnlyDisplay,
        OnlyDebug { x: 1 },
        items,
        missing,
        true,
        String::from("owned"),
        g
    );
    assert_eq!(
        r.take()[0].message,
        "shown OnlyDebug { x: 1 } 1, 2, 3 (null) True owned 00000000000000000000000000000000"
    );
}

#[test]
fn implicit_capture_alignment_and_escapes() {
    let r = Recorder::default();
    let order_id = 5;
    let name = "Bo";
    log_information!(r, "{{id}} {order_id,4}|{name,-4}|");
    let e = &r.take()[0];
    assert_eq!(e.message, "{id}    5|Bo  |");
    assert_eq!(e.properties[0].0, "order_id");
    // With no holes and no arguments the template is written verbatim, as in .NET.
    log_information!(r, "{{verbatim}}");
    assert_eq!(r.take()[0].message, "{{verbatim}}");
}

#[test]
fn works_through_every_logger_shape() {
    let r = Arc::new(Recorder::default());
    let as_dyn: Arc<dyn ILogger> = r.clone();
    let as_ref: &dyn ILogger = &*r;
    let typed: Logger<Recorder> = Logger::from_logger(as_dyn.clone());
    let boxed: Box<dyn ILogger> = Box::new(NullLogger);
    log_information!(as_dyn, "a");
    log_information!(as_ref, "b");
    log_information!(typed, "c");
    log_information!(&typed, "d");
    log_information!(boxed, "never");
    struct Holder {
        logger: Logger<Holder>,
    }
    let h = Holder { logger: Logger::from_logger(as_dyn) };
    log_information!(h.logger, "e");
    assert_eq!(r.take().iter().map(|e| e.message.as_str()).collect::<Vec<_>>(), ["a", "b", "c", "d", "e"]);
}

#[test]
fn scopes_from_macro_and_method() {
    let r = Recorder::default();
    {
        let _outer = begin_scope!(r, "Request {Id}", 9);
        let _inner = r.begin_scope_message("User {Name}", &[LogValue::Str("ann")]);
        assert_eq!(r.scopes(), ["Request 9", "User ann"]);
    }
    assert!(r.scopes().is_empty());
}

#[test]
fn runtime_template_methods() {
    let r = Recorder::default();
    r.log_information("Order {Id} at {Price:C}", &[LogValue::I32(4), LogValue::F64(2.5)]);
    r.log_warning_exception(&Exception::new("x"), "plain {{braces}}", &[]);
    let e = r.take();
    assert_eq!(e[0].message, "Order 4 at ¤2.50");
    assert_eq!(e[1].message, "plain {{braces}}");
    assert_eq!(e[1].properties, [(ORIGINAL_FORMAT.to_owned(), "\"plain {{braces}}\"".to_owned())]);
}

#[logger_message(event_id = 20, event_name = "Shipped", level = LogLevel::Information, message = "Shipped {OrderId} to {City}")]
fn shipped(logger: &dyn ILogger, city: &str, order_id: u64);

#[logger_message(event_id = 21, message = "Failed {OrderId}")]
fn failed(logger: &Logger<Recorder>, level: LogLevel, error: &Exception, order_id: u64);

#[test]
fn logger_message_functions() {
    let r = Arc::new(Recorder::default());
    shipped(&*r, "Oslo", 3);
    failed(&Logger::from_logger(r.clone()), LogLevel::Error, &Exception::new("x"), 4);
    let e = r.take();
    assert_eq!(e[0].message, "Shipped 3 to Oslo");
    assert_eq!(e[0].event, (20, Some("Shipped")));
    assert_eq!(e[1].level, LogLevel::Error);
    assert_eq!(e[1].event, (21, None));
    assert!(e[1].exception.is_some());
}

#[test]
fn scopes_flow_through_futures() {
    use std::future::Future;
    use std::pin::pin;
    use std::task::{Context, Poll, Waker};
    let r = Arc::new(Recorder::default());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (r2, seen2) = (r.clone(), seen.clone());
    let fut = async move {
        *seen2.lock().unwrap() = r2.scopes();
    }
    .with_logger_scope(r.clone(), Arc::new(LogProperties::new().with("Job", 1)));
    let mut fut = pin!(fut);
    assert_eq!(fut.as_mut().poll(&mut Context::from_waker(Waker::noop())), Poll::Ready(()));
    assert_eq!(*seen.lock().unwrap(), ["Job:1"]);
    assert!(r.scopes().is_empty());
}
