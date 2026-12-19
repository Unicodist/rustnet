//! The host wired to configuration, options and logging, as .NET's
//! `HostApplicationBuilder` does it.

use rustnet_extensions_hosting::logging::{
    EventId, ILoggerProvider, LogState, LoggerScope, ScopeState, log_information,
};
use rustnet_extensions_hosting::*;
use rustnet_system::{Exception, ExceptionKind, Result, TimeSpan};
use rustnet_threading::CancellationToken;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// A content root with the given files, removed when dropped.
struct ContentRoot(PathBuf);

impl ContentRoot {
    fn new(files: &[(&str, &str)]) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "rustnet-hosting-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).unwrap();
        for (name, content) in files {
            std::fs::write(path.join(name), content).unwrap();
        }
        Self(path)
    }
}

impl Drop for ContentRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn settings(root: &ContentRoot, environment: &str, args: &[&str]) -> HostApplicationBuilderSettings {
    HostApplicationBuilderSettings {
        args: args.iter().map(|a| (*a).to_owned()).collect(),
        environment_name: Some(environment.to_owned()),
        content_root_path: Some(root.0.clone()),
        ..Default::default()
    }
}

/// A host lifetime that does nothing, so tests don't install signal handlers.
struct TestLifetime;

impl IHostLifetime for TestLifetime {
    fn wait_for_start_async(self: Arc<Self>, _: CancellationToken) -> HostingFuture<'static> {
        Box::pin(async { Ok(()) })
    }
    fn stop_async(self: Arc<Self>, _: CancellationToken) -> HostingFuture<'static> {
        Box::pin(async { Ok(()) })
    }
}

fn use_test_lifetime(services: &mut ServiceCollection) {
    services.add_singleton_factory::<dyn IHostLifetime, _>(|_| Ok(Arc::new(TestLifetime)));
}

/// One entry a [`Capture`] logger recorded.
#[derive(Clone, Debug)]
struct Entry {
    category: String,
    level: LogLevel,
    event_id: i32,
    message: String,
    exception: Option<String>,
}

/// A logging provider that records every entry.
#[derive(Default)]
struct Capture(Arc<Mutex<Vec<Entry>>>);

impl Capture {
    fn entries(&self) -> Vec<Entry> {
        self.0.lock().unwrap().clone()
    }
    fn messages(&self, category: &str) -> Vec<String> {
        self.entries().into_iter().filter(|e| e.category == category).map(|e| e.message).collect()
    }
}

struct CaptureLogger {
    category: String,
    entries: Arc<Mutex<Vec<Entry>>>,
}

impl ILogger for CaptureLogger {
    fn log(&self, level: LogLevel, event_id: EventId, state: &dyn LogState, exception: Option<&Exception>) {
        self.entries.lock().unwrap().push(Entry {
            category: self.category.clone(),
            level,
            event_id: event_id.id(),
            message: state.to_string(),
            exception: exception.map(|e| e.message().to_owned()),
        });
    }
    fn is_enabled(&self, level: LogLevel) -> bool {
        level != LogLevel::None
    }
    fn begin_scope(&self, _: ScopeState) -> LoggerScope {
        LoggerScope::none()
    }
}

impl ILoggerProvider for Capture {
    fn create_logger(&self, category_name: &str) -> Arc<dyn ILogger> {
        Arc::new(CaptureLogger { category: category_name.to_owned(), entries: self.0.clone() })
    }
}

fn capture(builder: &mut HostApplicationBuilder) -> Arc<Capture> {
    let capture = Arc::new(Capture::default());
    builder.logging().clear_providers().add_provider_instance(capture.clone());
    capture
}

#[test]
fn appsettings_environment_file_and_command_line_are_layered() -> Result<()> {
    let root = ContentRoot::new(&[
        ("appsettings.json", r#"{ "Greeting": "base", "Name": "base", "Port": "1", "shutdownTimeoutSeconds": 7 }"#),
        ("appsettings.Staging.json", r#"{ "Greeting": "staging", "Port": "2" }"#),
    ]);
    let builder = Host::create_application_builder_with_settings(settings(
        &root,
        "Staging",
        &["--Port=3", "--hostBuilder:reloadConfigOnChange=false"],
    ));
    assert_eq!(builder.environment.content_root_path, root.0);
    assert!(builder.environment.is_staging());
    let host = builder.build()?;

    let configuration = host.services().get_required_service::<dyn IConfiguration>()?;
    assert_eq!(configuration.get("Name").as_deref(), Some("base"));
    assert_eq!(configuration.get("Greeting").as_deref(), Some("staging"));
    assert_eq!(configuration.get("Port").as_deref(), Some("3"));

    let options = host.services().get_required_service::<dyn IOptions<HostOptions>>()?.value()?;
    assert_eq!(options.shutdown_timeout, TimeSpan::from(Duration::from_secs(7)));
    Ok(())
}

#[test]
fn environment_comes_from_the_command_line() -> Result<()> {
    let root = ContentRoot::new(&[]);
    let mut settings = settings(&root, "unused", &["--environment", "Development", "--applicationName", "MyApp"]);
    settings.environment_name = None;
    let builder = Host::create_application_builder_with_settings(settings);
    assert!(builder.environment.is_development());
    assert_eq!(builder.environment.application_name, "MyApp");
    let configuration = builder.configuration.clone();
    let host = builder.build()?;
    let environment = host.services().get_required_service::<dyn IHostEnvironment>()?;
    assert_eq!(environment.environment_name(), "Development");
    assert_eq!(configuration.get("environment").as_deref(), Some("Development"));
    Ok(())
}

#[test]
fn a_malformed_appsettings_file_fails_the_build() {
    let root = ContentRoot::new(&[("appsettings.json", "{ \"Broken\": ")]);
    let builder = Host::create_application_builder_with_settings(settings(&root, "Production", &[]));
    assert!(builder.build().is_err());
}

#[derive(Clone, Default)]
struct Limits {
    max: i32,
}

#[derive(Injectable)]
struct NeverStarted {
    started: Arc<AtomicUsize>,
}

impl IHostedService for NeverStarted {
    fn start_async(self: Arc<Self>, _: CancellationToken) -> HostingFuture<'static> {
        self.started.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Ok(()) })
    }
    fn stop_async(self: Arc<Self>, _: CancellationToken) -> HostingFuture<'static> {
        Box::pin(async { Ok(()) })
    }
}

#[test]
fn options_validated_on_start_fail_start_before_any_service_starts() -> Result<()> {
    let started = Arc::new(AtomicUsize::new(0));
    let mut builder = Host::create_empty_application_builder(HostApplicationBuilderSettings::default());
    use_test_lifetime(&mut builder.services);
    builder.services.add_singleton_instance(started.clone()).add_hosted_service::<NeverStarted>();
    builder
        .services
        .add_options::<Limits>()
        .validate_with_message(|l| l.max > 0, "Max must be positive.")
        .validate_on_start();
    let host = builder.build()?;
    let error = host.start().unwrap_err();
    assert!(error.message().contains("Max must be positive."), "{}", error.message());
    assert_eq!(started.load(Ordering::SeqCst), 0);
    Ok(())
}

#[test]
fn replacing_the_application_lifetime_is_rejected() {
    let mut builder = Host::create_empty_application_builder(HostApplicationBuilderSettings::default());
    builder
        .services
        .add_singleton_factory::<dyn IHostApplicationLifetime, _>(|_| Ok(Arc::new(ApplicationLifetime::default())));
    let error = builder.build().unwrap_err();
    assert_eq!(*error.kind(), ExceptionKind::ArgumentException);
    assert!(error.message().contains("Replacing IHostApplicationLifetime is not supported."));
}

#[derive(Injectable)]
struct Crashes {
    #[inject(default)]
    base: BackgroundServiceBase,
}

impl BackgroundService for Crashes {
    fn base(&self) -> &BackgroundServiceBase {
        &self.base
    }
    async fn execute_async(self: Arc<Self>, _: CancellationToken) -> Result<()> {
        Err(Exception::invalid_operation("worker crashed"))
    }
}

#[test]
fn the_host_logs_a_failed_background_service() -> Result<()> {
    let mut builder = Host::create_empty_application_builder(HostApplicationBuilderSettings::default());
    use_test_lifetime(&mut builder.services);
    let capture = capture(&mut builder);
    builder.services.add_hosted_service::<Crashes>();
    let error = builder.build()?.run().unwrap_err();
    assert_eq!(error.message(), "worker crashed");

    let host_entries: Vec<Entry> =
        capture.entries().into_iter().filter(|e| e.category == "Microsoft.Extensions.Hosting.Internal.Host").collect();
    let failed = host_entries.iter().find(|e| e.event_id == 9).expect("BackgroundServiceFaulted");
    assert_eq!(failed.level, LogLevel::Error);
    assert_eq!(failed.message, "BackgroundService failed");
    assert_eq!(failed.exception.as_deref(), Some("worker crashed"));
    let stopping = host_entries.iter().find(|e| e.event_id == 10).expect("BackgroundServiceStoppingHost");
    assert_eq!(stopping.level, LogLevel::Critical);
    assert!(stopping.message.contains("BackgroundServiceExceptionBehavior"), "{}", stopping.message);
    let shutdown = host_entries.iter().find(|e| e.event_id == 5).expect("StoppedWithException");
    assert_eq!(shutdown.level, LogLevel::Error);
    Ok(())
}

const LIFETIME: &str = "Microsoft.Hosting.Lifetime";

#[tokio::test(flavor = "multi_thread")]
async fn the_console_lifetime_logs_status_messages() -> Result<()> {
    let root = ContentRoot::new(&[]);
    let mut builder = Host::create_application_builder_with_settings(settings(
        &root,
        "Staging",
        &["--hostBuilder:reloadConfigOnChange=false"],
    ));
    let capture = capture(&mut builder);
    let host = builder.build()?;
    host.start_async(CancellationToken::none()).await?;
    host.stop_async(CancellationToken::none()).await?;
    assert_eq!(
        capture.messages(LIFETIME),
        [
            "Application started. Press Ctrl+C to shut down.".to_owned(),
            "Hosting environment: Staging".to_owned(),
            format!("Content root path: {}", root.0.display()),
            "Application is shutting down...".to_owned(),
        ]
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn logging_levels_come_from_appsettings() -> Result<()> {
    let root = ContentRoot::new(&[(
        "appsettings.json",
        r#"{ "Logging": { "LogLevel": { "Default": "Information", "Microsoft.Hosting.Lifetime": "Warning" } } }"#,
    )]);
    let mut builder = Host::create_application_builder_with_settings(settings(
        &root,
        "Production",
        &["--hostBuilder:reloadConfigOnChange=false"],
    ));
    let capture = capture(&mut builder);
    let host = builder.build()?;
    host.start_async(CancellationToken::none()).await?;
    host.stop_async(CancellationToken::none()).await?;
    assert!(capture.messages(LIFETIME).is_empty());
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn suppressed_status_messages_are_not_logged() -> Result<()> {
    let root = ContentRoot::new(&[]);
    let mut builder = Host::create_application_builder_with_settings(settings(
        &root,
        "Production",
        &["--hostBuilder:reloadConfigOnChange=false"],
    ));
    let capture = capture(&mut builder);
    builder.services.configure::<ConsoleLifetimeOptions>(|o| o.suppress_status_messages = true);
    let host = builder.build()?;
    host.start_async(CancellationToken::none()).await?;
    host.stop_async(CancellationToken::none()).await?;
    assert!(capture.messages(LIFETIME).is_empty());
    Ok(())
}

#[test]
fn host_builder_callbacks_see_the_environment_and_configuration() -> Result<()> {
    let capture = Arc::new(Capture::default());
    let provider = capture.clone();
    let mut host_builder = HostBuilder::new();
    host_builder
        .use_environment("Staging")
        .configure_app_configuration(|context, config| {
            let name = context.hosting_environment.environment_name.clone();
            config.add_in_memory_collection([("Greeting", format!("hello {name}"))]);
        })
        .configure_logging(move |context, logging| {
            assert_eq!(context.configuration.get("Greeting").as_deref(), Some("hello Staging"));
            logging.add_provider_instance(provider);
        })
        .configure_services(|context, services| {
            assert!(context.hosting_environment.is_staging());
            use_test_lifetime(services);
        });
    let host = host_builder.build()?;
    let configuration = host.services().get_required_service::<dyn IConfiguration>()?;
    assert_eq!(configuration.get("Greeting").as_deref(), Some("hello Staging"));
    let factory = host.services().get_required_service::<dyn ILoggerFactory>()?;
    log_information!(factory.create_logger("Test"), "from the host builder");
    assert_eq!(capture.messages("Test"), ["from the host builder"]);
    Ok(())
}

#[test]
fn an_application_can_replace_the_hosting_environment() -> Result<()> {
    let mut builder = Host::create_empty_application_builder(HostApplicationBuilderSettings::default());
    use_test_lifetime(&mut builder.services);
    // Registered before the application's services, so `try_add` sees it.
    builder.services.try_add_singleton_instance::<dyn IHostEnvironment>(Arc::new(HostingEnvironment::default()));
    builder.environment.application_name = "Changed".into();
    let custom = HostingEnvironment { environment_name: "Custom".into(), ..HostingEnvironment::default() };
    let host = builder.build()?;
    assert_eq!(host.services().get_required_service::<dyn IHostEnvironment>()?.application_name(), "Changed");

    let mut builder = Host::create_empty_application_builder(HostApplicationBuilderSettings::default());
    use_test_lifetime(&mut builder.services);
    builder.services.add_singleton_instance::<dyn IHostEnvironment>(Arc::new(custom));
    let host = builder.build()?;
    assert_eq!(host.services().get_required_service::<dyn IHostEnvironment>()?.environment_name(), "Custom");
    Ok(())
}

#[test]
fn host_option_timeouts_are_checked_when_the_host_is_built() -> Result<()> {
    let mut builder = Host::create_empty_application_builder(HostApplicationBuilderSettings::default());
    use_test_lifetime(&mut builder.services);
    builder
        .services
        .configure::<HostOptions>(|o| o.shutdown_timeout = TimeSpan::from_ticks(-TimeSpan::TICKS_PER_SECOND));
    let error = builder.build().unwrap_err();
    assert_eq!(*error.kind(), ExceptionKind::ArgumentOutOfRangeException);

    // Longer than a timer can wait: no timeout, as good as infinite.
    let mut builder = Host::create_empty_application_builder(HostApplicationBuilderSettings::default());
    use_test_lifetime(&mut builder.services);
    builder.services.configure::<HostOptions>(|o| {
        o.startup_timeout = TimeSpan::MAX_VALUE;
        o.shutdown_timeout = TimeSpan::MAX_VALUE;
    });
    let host = builder.build()?;
    host.start()?;
    rustnet_threading::Task::run(host.stop_async(CancellationToken::none())).result()?;
    Ok(())
}
