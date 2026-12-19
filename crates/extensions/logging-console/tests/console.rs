//! Console output, byte for byte against .NET's formats.

use rustnet_extensions_logging::*;
use rustnet_extensions_logging_console::*;
use rustnet_system::Exception;
use std::io::Write;
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
struct Buffer(Arc<Mutex<Vec<u8>>>);

impl Write for Buffer {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Buffer {
    fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap().replace("\r\n", "\n")
    }
}

/// Runs `body` against a factory with one console provider, then drops
/// everything (flushing the queue) and returns (stdout, stderr).
fn run(
    options: ConsoleLoggerOptions,
    formatter: Arc<dyn ConsoleFormatter>,
    body: impl FnOnce(&LoggerFactory),
) -> (String, String) {
    let (out, err) = (Buffer::default(), Buffer::default());
    {
        let provider = ConsoleLoggerProvider::with_output(
            OptionsSource::fixed(options),
            vec![formatter],
            Box::new(out.clone()),
            Box::new(err.clone()),
        );
        let factory = LoggerFactory::new();
        factory.add_provider(Arc::new(provider));
        body(&factory);
    }
    (out.text(), err.text())
}

fn simple(options: SimpleConsoleFormatterOptions) -> Arc<dyn ConsoleFormatter> {
    Arc::new(SimpleConsoleFormatter::new(OptionsSource::fixed(SimpleConsoleFormatterOptions {
        color_behavior: LoggerColorBehavior::Disabled,
        ..options
    })))
}

#[test]
fn simple_multi_line_with_scopes_and_exception() {
    let (out, _) = run(
        ConsoleLoggerOptions::default(),
        simple(SimpleConsoleFormatterOptions { include_scopes: true, ..Default::default() }),
        |factory| {
            let logger = factory.create_logger("MyApp.Program");
            log_information!(logger, event_id = 10, "Request received\nsecond line");
            let _scope = begin_scope!(logger, "Order {Id}", 5);
            let _inner = begin_scope!(logger, "Step {N}", 2);
            log_error!(logger, exception = Exception::new("boom"), "Failed");
        },
    );
    assert_eq!(
        out,
        "info: MyApp.Program[10]\n      Request received\n      second line\n\
         fail: MyApp.Program[0]\n      => Order 5 => Step 2\n      Failed\n      System.Exception: boom\n"
    );
}

#[test]
fn simple_single_line() {
    let (out, _) = run(
        ConsoleLoggerOptions::default(),
        simple(SimpleConsoleFormatterOptions { single_line: true, include_scopes: true, ..Default::default() }),
        |factory| {
            let logger = factory.create_logger("Cat");
            let _scope = begin_scope!(logger, "S");
            log_warning!(logger, "a\nb");
        },
    );
    assert_eq!(out, "warn: Cat[0] => S a b\n");
}

#[test]
fn simple_colors_when_enabled() {
    let formatter: Arc<dyn ConsoleFormatter> =
        Arc::new(SimpleConsoleFormatter::new(OptionsSource::fixed(SimpleConsoleFormatterOptions {
            color_behavior: LoggerColorBehavior::Enabled,
            ..Default::default()
        })));
    let (out, _) = run(ConsoleLoggerOptions::default(), formatter, |factory| {
        let logger = factory.create_logger("C");
        log_information!(logger, "i");
        log_critical!(logger, "c");
    });
    assert_eq!(
        out,
        "\x1b[32minfo\x1b[39m\x1b[22m: C[0]\n      i\n\x1b[41m\x1b[1m\x1b[37mcrit\x1b[39m\x1b[22m\x1b[49m: C[0]\n      c\n"
    );
}

#[test]
fn systemd_format() {
    let formatter: Arc<dyn ConsoleFormatter> =
        Arc::new(SystemdConsoleFormatter::new(OptionsSource::fixed(ConsoleFormatterOptions {
            include_scopes: true,
            ..Default::default()
        })));
    let options = ConsoleLoggerOptions { formatter_name: Some("systemd".into()), ..Default::default() };
    let (out, _) = run(options, formatter, |factory| {
        let logger = factory.create_logger("App");
        log_information!(logger, event_id = 3, "Started\nnow");
        let _s = begin_scope!(logger, "Job {Id}", 1);
        log_error!(logger, exception = Exception::new("x"), "Bad");
    });
    assert_eq!(out, "<6>App[3] Started now\n<3>App[0] => Job 1 Bad System.Exception: x\n");
}

#[test]
fn json_format() {
    let formatter: Arc<dyn ConsoleFormatter> =
        Arc::new(JsonConsoleFormatter::new(OptionsSource::fixed(JsonConsoleFormatterOptions {
            include_scopes: true,
            ..Default::default()
        })));
    let options = ConsoleLoggerOptions { formatter_name: Some("JSON".into()), ..Default::default() };
    let (out, _) = run(options, formatter, |factory| {
        let logger = factory.create_logger("App");
        let _s = begin_scope!(logger, "Req {Id}", 7);
        log_warning!(logger, event_id = 2, "User {Name} is {Age} ({Ok}) {Missing}", "ann", 30, true, None::<i32>);
    });
    assert_eq!(
        out,
        "{\"EventId\":2,\"LogLevel\":\"Warning\",\"Category\":\"App\",\"Message\":\"User ann is 30 (True) (null)\",\
         \"State\":{\"Message\":\"User ann is 30 (True) (null)\",\"Name\":\"ann\",\"Age\":30,\"Ok\":true,\"Missing\":null,\
         \"{OriginalFormat}\":\"User {Name} is {Age} ({Ok}) {Missing}\"},\
         \"Scopes\":[{\"Message\":\"Req 7\",\"Id\":7,\"{OriginalFormat}\":\"Req {Id}\"}]}\n"
    );
}

#[test]
fn stderr_threshold() {
    let options = ConsoleLoggerOptions { log_to_standard_error_threshold: LogLevel::Warning, ..Default::default() };
    let (out, err) = run(options, simple(Default::default()), |factory| {
        let logger = factory.create_logger("C");
        log_information!(logger, "to stdout");
        log_warning!(logger, "to stderr");
    });
    assert_eq!(out, "info: C[0]\n      to stdout\n");
    assert_eq!(err, "warn: C[0]\n      to stderr\n");
}

#[test]
fn queue_keeps_order_under_load() {
    let (out, _) = run(
        ConsoleLoggerOptions { max_queue_length: 4, ..Default::default() },
        simple(SimpleConsoleFormatterOptions { single_line: true, ..Default::default() }),
        |factory| {
            let logger = factory.create_logger("C");
            for i in 0..500 {
                log_information!(logger, "{I}", i);
            }
        },
    );
    let lines: Vec<_> = out.lines().collect();
    assert_eq!(lines.len(), 500);
    assert_eq!(lines[499], "info: C[0] 499");
}

#[test]
fn nothing_is_lost_when_the_provider_is_dropped_while_others_log() {
    for _ in 0..20 {
        let out = Buffer::default();
        let provider = ConsoleLoggerProvider::with_output(
            OptionsSource::fixed(ConsoleLoggerOptions { max_queue_length: 8, ..Default::default() }),
            vec![simple(SimpleConsoleFormatterOptions { single_line: true, ..Default::default() })],
            Box::new(out.clone()),
            Box::new(Buffer::default()),
        );
        let barrier = Arc::new(std::sync::Barrier::new(5));
        let workers: Vec<_> = (0..4)
            .map(|t| {
                let logger = provider.create_logger("C");
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    barrier.wait();
                    for i in 0..200 {
                        log_information!(logger, "{T}-{I}", t, i);
                    }
                })
            })
            .collect();
        barrier.wait();
        drop(provider);
        for worker in workers {
            worker.join().unwrap();
        }
        assert_eq!(out.text().lines().count(), 800);
    }
}

#[test]
fn drop_write_reports_dropped_messages() {
    // A writer that blocks until released, so the tiny queue overflows.
    struct Gate(Arc<(Mutex<bool>, std::sync::Condvar)>, Buffer);
    impl Write for Gate {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            let (lock, cv) = &*self.0;
            let _open = cv.wait_while(lock.lock().unwrap(), |open| !*open).unwrap();
            self.1.write(buf)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let gate = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
    let (out, err) = (Buffer::default(), Buffer::default());
    {
        let provider = ConsoleLoggerProvider::with_output(
            OptionsSource::fixed(ConsoleLoggerOptions {
                max_queue_length: 1,
                queue_full_mode: ConsoleLoggerQueueFullMode::DropWrite,
                ..Default::default()
            }),
            vec![simple(SimpleConsoleFormatterOptions { single_line: true, ..Default::default() })],
            Box::new(Gate(gate.clone(), out.clone())),
            Box::new(err.clone()),
        );
        let logger = provider.create_logger("C");
        for i in 0..50 {
            log_information!(logger, "{I}", i);
        }
        *gate.0.lock().unwrap() = true;
        gate.1.notify_all();
    }
    let written = out.text().lines().count();
    assert!(written < 50, "some messages were dropped");
    // One warning per batch that follows drops, so add them all up.
    let dropped: usize = err.text().lines().map(|line| line.split(' ').next().unwrap().parse::<usize>().unwrap()).sum();
    assert_eq!(written + dropped, 50, "{}", err.text());
    assert!(err.text().contains("message(s) dropped because of queue size limit"));
}

#[test]
fn formatter_selection_by_name_in_di() -> rustnet_system::Result<()> {
    use rustnet_extensions_dependency_injection::*;
    let mut services = ServiceCollection::new();
    services.add_logging(|logging| {
        logging.add_json_console(|o| o.json_writer_options.indented = false).add_console().add_console()
    });
    let provider = services.build_service_provider_with_options(ServiceProviderOptions::STRICT)?;
    let factory = provider.get_required_service::<LoggerFactory>()?;
    assert_eq!(factory.providers().len(), 1, "add_console is idempotent");
    assert_eq!(services.iter().filter(|d| d.service_type() == ServiceType::of::<dyn ConsoleFormatter>()).count(), 3);
    Ok(())
}
