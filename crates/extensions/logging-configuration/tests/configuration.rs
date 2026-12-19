//! Logging settings read from configuration, as `appsettings.json` would
//! give them, and reloads.

use rustnet_extensions_configuration::*;
use rustnet_extensions_dependency_injection::*;
use rustnet_extensions_logging::*;
use rustnet_extensions_logging_configuration::*;
use rustnet_extensions_logging_console::*;
use rustnet_extensions_logging_debug::{DebugLoggerExtensions, DebugLoggerProvider};
use rustnet_extensions_options::{IOptionsMonitor, OptionsServiceCollectionExtensions};
use rustnet_system::Result;
use std::sync::Arc;

fn config(pairs: &[(&str, &str)]) -> Result<Arc<ConfigurationRoot>> {
    ConfigurationBuilder::new().add_in_memory_collection(pairs.iter().copied()).build()
}

/// A provider that reports nothing, so only the filter decides `is_enabled`.
struct Probe;
impl ILoggerProvider for Probe {
    fn create_logger(&self, _: &str) -> Arc<dyn ILogger> {
        struct L;
        impl ILogger for L {
            fn log(&self, _: LogLevel, _: EventId, _: &dyn LogState, _: Option<&rustnet_system::Exception>) {}
            fn is_enabled(&self, _: LogLevel) -> bool {
                true
            }
            fn begin_scope(&self, _: ScopeState) -> LoggerScope {
                LoggerScope::none()
            }
        }
        Arc::new(L)
    }
    fn alias(&self) -> Option<&'static str> {
        Some("Probe")
    }
}

fn filter_options(configuration: Arc<ConfigurationRoot>) -> Result<Arc<LoggerFilterOptions>> {
    let mut services = ServiceCollection::new();
    services.add_logging(|logging| logging.add_configuration(configuration.get_section("Logging")));
    let provider = services.build_service_provider()?;
    provider.get_required_service::<dyn IOptionsMonitor<LoggerFilterOptions>>()?.current_value()
}

fn rule(r: &LoggerFilterRule) -> (Option<&str>, Option<&str>, Option<LogLevel>) {
    (r.provider_name(), r.category_name(), r.log_level())
}

#[test]
fn rules_from_the_log_level_sections() -> Result<()> {
    let options = filter_options(config(&[
        ("Logging:LogLevel:Default", "Warning"),
        ("Logging:LogLevel:App.Db", "debug"),
        ("Logging:LogLevel:Noisy", ""),
        ("Logging:Console:LogLevel:Default", "4"),
        ("Logging:Console:FormatterName", "json"),
        ("Logging:CaptureScopes", "false"),
    ])?)?;
    assert_eq!(options.min_level, LogLevel::Information, "add_logging's default stays");
    assert!(!options.capture_scopes);
    let rules: Vec<_> = options.rules.iter().map(rule).collect();
    assert_eq!(
        rules,
        [
            (Some("Console"), None, Some(LogLevel::Error)),
            (None, Some("App.Db"), Some(LogLevel::Debug)),
            (None, None, Some(LogLevel::Warning)),
        ]
    );
    Ok(())
}

#[test]
fn unsupported_levels_fail_like_dotnet() -> Result<()> {
    let error = filter_options(config(&[("Logging:LogLevel:Default", "Loud")])?).unwrap_err();
    assert!(error.to_string().contains("Configuration value 'Loud' is not supported."), "{error}");
    Ok(())
}

#[test]
fn levels_follow_configuration_reloads() -> Result<()> {
    let root = config(&[("Logging:LogLevel:Default", "Warning"), ("Logging:Probe:LogLevel:Chatty", "Trace")])?;
    let mut services = ServiceCollection::new();
    services.add_logging(|logging| {
        logging.add_configuration(root.get_section("Logging")).add_provider_instance(Arc::new(Probe))
    });
    let provider = services.build_service_provider()?;
    let factory = provider.get_required_service::<dyn ILoggerFactory>()?;
    let app = factory.create_logger("App");
    assert!(!app.is_enabled(LogLevel::Information));
    assert!(factory.create_logger("Chatty.Thing").is_enabled(LogLevel::Trace), "provider rule by alias");

    root.set("Logging:LogLevel:Default", Some("Debug"))?;
    root.reload()?;
    assert!(app.is_enabled(LogLevel::Debug), "existing loggers pick up the reload");
    Ok(())
}

#[test]
fn console_options_bind_from_the_console_section_and_reload() -> Result<()> {
    let root = config(&[
        ("Logging:Console:FormatterName", "json"),
        ("Logging:Console:LogToStandardErrorThreshold", "Warning"),
        ("Logging:Console:QueueFullMode", "dropwrite"),
        ("Logging:Console:FormatterOptions:IncludeScopes", "true"),
        ("Logging:Console:FormatterOptions:TimestampFormat", "HH:mm:ss "),
        ("Logging:Console:FormatterOptions:SingleLine", "true"),
        ("Logging:Console:FormatterOptions:JsonWriterOptions:Indented", "true"),
    ])?;
    let mut services = ServiceCollection::new();
    services.add_logging(|logging| {
        logging.add_configuration(root.get_section("Logging")).add_console_with(|o| o.max_queue_length = 10)
    });
    let provider = services.build_service_provider()?;
    let console = provider.get_required_service::<dyn IOptionsMonitor<ConsoleLoggerOptions>>()?;
    let options = console.current_value()?;
    assert_eq!(options.formatter_name.as_deref(), Some("json"));
    assert_eq!(options.log_to_standard_error_threshold, LogLevel::Warning);
    assert_eq!(options.queue_full_mode, ConsoleLoggerQueueFullMode::DropWrite);
    assert_eq!(options.max_queue_length, 10, "code configuration runs after binding");

    let simple =
        provider.get_required_service::<dyn IOptionsMonitor<SimpleConsoleFormatterOptions>>()?.current_value()?;
    assert!(simple.include_scopes && simple.single_line);
    assert_eq!(simple.timestamp_format.as_deref(), Some("HH:mm:ss "));
    let json = provider.get_required_service::<dyn IOptionsMonitor<JsonConsoleFormatterOptions>>()?;
    assert!(json.current_value()?.json_writer_options.indented);

    root.set("Logging:Console:FormatterName", Some("systemd"))?;
    root.set("Logging:Console:FormatterOptions:JsonWriterOptions:Indented", Some("false"))?;
    root.reload()?;
    assert_eq!(console.current_value()?.formatter_name.as_deref(), Some("systemd"));
    assert!(!json.current_value()?.json_writer_options.indented);
    Ok(())
}

#[test]
fn provider_configuration_merges_every_logging_configuration() -> Result<()> {
    let first = config(&[("Logging:Debug:A", "1"), ("Logging:Debug:B", "1")])?;
    let second = config(&[("Logging:Debug:B", "2")])?;
    let mut services = ServiceCollection::new();
    services.add_logging(|logging| {
        logging
            .add_configuration(first.get_section("Logging"))
            .add_configuration(second.get_section("Logging"))
            .add_debug()
    });
    let provider = services.build_service_provider()?;
    let debug = LoggerProviderConfiguration::<DebugLoggerProvider>::from_service_provider(&provider)?;
    assert_eq!(debug.configuration().get("A").as_deref(), Some("1"));
    assert_eq!(debug.configuration().get("B").as_deref(), Some("2"), "later configurations win");
    Ok(())
}

#[test]
fn console_without_configuration_keeps_defaults() -> Result<()> {
    let mut services = ServiceCollection::new();
    services.add_logging(|logging| logging.add_console());
    let provider = services.build_service_provider()?;
    let options = provider.get_required_service::<dyn IOptionsMonitor<ConsoleLoggerOptions>>()?.current_value()?;
    assert_eq!(options.formatter_name, None);
    assert_eq!(options.max_queue_length, 2500);
    Ok(())
}

#[test]
fn log_levels_bind_from_names_and_numbers() -> Result<()> {
    use rustnet_extensions_configuration_binder::ConfigurationBinder;
    let root = config(&[("A", "critical"), ("B", "1"), ("C", "7"), ("D", "Loud")])?;
    assert_eq!(root.get_value::<LogLevel>("A")?, Some(LogLevel::Critical));
    assert_eq!(root.get_value::<LogLevel>("B")?, Some(LogLevel::Debug));
    assert!(root.get_value::<LogLevel>("C").is_err());
    assert!(root.get_value::<LogLevel>("D").is_err());
    Ok(())
}

#[test]
fn a_factory_from_create_follows_reloads_after_its_container_is_gone() -> Result<()> {
    let root = config(&[("Logging:LogLevel:Default", "Warning"), ("Logging:Console:FormatterName", "json")])?;
    let section = root.get_section("Logging");
    let factory =
        LoggerFactory::create(|logging| logging.add_configuration(section).add_provider_instance(Arc::new(Probe)))?;
    let app = factory.create_logger("App");
    assert!(!app.is_enabled(LogLevel::Debug));
    root.set("Logging:LogLevel:Default", Some("Debug"))?;
    root.reload()?;
    assert!(app.is_enabled(LogLevel::Debug));
    Ok(())
}

#[test]
fn console_options_follow_reloads_after_the_container_is_gone() -> Result<()> {
    let root = config(&[("Logging:Console:FormatterName", "json")])?;
    let mut services = ServiceCollection::new();
    services.add_logging(|logging| logging.add_configuration(root.get_section("Logging")));
    services.add_options::<ConsoleLoggerOptions>();
    LoggerProviderOptions::register_provider_options::<ConsoleLoggerOptions, ConsoleLoggerProvider>(&mut services);
    let source = {
        let provider = services.build_service_provider()?;
        OptionsSource::monitor(provider.get_required_service::<dyn IOptionsMonitor<ConsoleLoggerOptions>>()?)?
    };
    assert_eq!(source.get().formatter_name.as_deref(), Some("json"));
    root.set("Logging:Console:FormatterName", Some("systemd"))?;
    root.reload()?;
    assert_eq!(source.get().formatter_name.as_deref(), Some("systemd"));
    Ok(())
}
