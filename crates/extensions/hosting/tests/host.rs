//! Behaviour of the generic host, checked against .NET's `Host`.

use rustnet_extensions_hosting::*;
use rustnet_system::{Exception, ExceptionKind, Result, TimeSpan};
use rustnet_threading::{CancellationToken, CancellationTokenSource, Task, TaskStatus};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The events services record, in order.
#[derive(Default)]
struct Log(Mutex<Vec<String>>);

impl Log {
    fn push(&self, event: impl Into<String>) {
        self.0.lock().unwrap().push(event.into());
    }
    fn events(&self) -> Vec<String> {
        self.0.lock().unwrap().clone()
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

fn builder() -> (HostApplicationBuilder, Arc<Log>) {
    let log = Arc::new(Log::default());
    let mut builder = Host::create_empty_application_builder(HostApplicationBuilderSettings::default());
    builder
        .services
        .add_singleton_instance(log.clone())
        .add_singleton_factory::<dyn IHostLifetime, _>(|_| Ok(Arc::new(TestLifetime)));
    (builder, log)
}

fn ok() -> HostingFuture<'static> {
    Box::pin(async { Ok(()) })
}

fn ms(milliseconds: u64) -> Duration {
    Duration::from_millis(milliseconds)
}

macro_rules! recording_service {
    ($name:ident) => {
        #[derive(Injectable)]
        struct $name {
            log: Arc<Log>,
        }

        impl IHostedService for $name {
            fn start_async(self: Arc<Self>, _: CancellationToken) -> HostingFuture<'static> {
                self.log.push(concat!("start ", stringify!($name)));
                ok()
            }
            fn stop_async(self: Arc<Self>, _: CancellationToken) -> HostingFuture<'static> {
                self.log.push(concat!("stop ", stringify!($name)));
                ok()
            }
        }
    };
}

recording_service!(First);
recording_service!(Second);

#[derive(Injectable)]
struct Lifecycle {
    log: Arc<Log>,
}

impl IHostedService for Lifecycle {
    fn start_async(self: Arc<Self>, _: CancellationToken) -> HostingFuture<'static> {
        self.log.push("start Lifecycle");
        ok()
    }
    fn stop_async(self: Arc<Self>, _: CancellationToken) -> HostingFuture<'static> {
        self.log.push("stop Lifecycle");
        ok()
    }
    fn as_lifecycle_service(self: Arc<Self>) -> Option<Arc<dyn IHostedLifecycleService>> {
        Some(self)
    }
}

impl IHostedLifecycleService for Lifecycle {
    fn starting_async(self: Arc<Self>, _: CancellationToken) -> HostingFuture<'static> {
        self.log.push("starting Lifecycle");
        ok()
    }
    fn started_async(self: Arc<Self>, _: CancellationToken) -> HostingFuture<'static> {
        self.log.push("started Lifecycle");
        ok()
    }
    fn stopping_async(self: Arc<Self>, _: CancellationToken) -> HostingFuture<'static> {
        self.log.push("stopping Lifecycle");
        ok()
    }
    fn stopped_async(self: Arc<Self>, _: CancellationToken) -> HostingFuture<'static> {
        self.log.push("stopped Lifecycle");
        ok()
    }
}

fn record_lifetime_events(host: &Host, log: &Arc<Log>) -> Vec<CancellationTokenRegistrationGuard> {
    let lifetime = host.services().get_required_service::<dyn IHostApplicationLifetime>().unwrap();
    let mut registrations = Vec::new();
    for (token, name) in [
        (lifetime.application_started(), "ApplicationStarted"),
        (lifetime.application_stopping(), "ApplicationStopping"),
        (lifetime.application_stopped(), "ApplicationStopped"),
    ] {
        let log = log.clone();
        registrations.push(CancellationTokenRegistrationGuard(token.register(move || log.push(name))));
    }
    registrations
}

struct CancellationTokenRegistrationGuard(#[allow(dead_code)] rustnet_threading::CancellationTokenRegistration);

#[tokio::test(flavor = "multi_thread")]
async fn starts_in_order_and_stops_in_reverse() -> Result<()> {
    let (mut builder, log) = builder();
    builder.services.add_hosted_service::<First>().add_hosted_service::<Lifecycle>().add_hosted_service::<Second>();
    let host = builder.build()?;
    let _events = record_lifetime_events(&host, &log);

    host.start_async(CancellationToken::none()).await?;
    host.stop_async(CancellationToken::none()).await?;

    assert_eq!(
        log.events(),
        [
            "starting Lifecycle",
            "start First",
            "start Lifecycle",
            "start Second",
            "started Lifecycle",
            "ApplicationStarted",
            "ApplicationStopping",
            "stopping Lifecycle",
            "stop Second",
            "stop Lifecycle",
            "stop First",
            "stopped Lifecycle",
            "ApplicationStopped",
        ]
    );
    Ok(())
}

#[test]
fn add_hosted_service_registers_a_type_once() {
    let mut services = ServiceCollection::new();
    services.add_hosted_service::<First>().add_hosted_service::<First>().add_hosted_service::<Second>();
    assert_eq!(services.count(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn hosted_service_factory_can_share_a_singleton() -> Result<()> {
    let (mut builder, log) = builder();
    builder
        .services
        .add_singleton::<First, First>()
        .add_hosted_service_factory(|sp| sp.get_required_service::<First>());
    let host = builder.build()?;
    host.start_async(CancellationToken::none()).await?;
    host.stop_async(CancellationToken::none()).await?;
    assert_eq!(log.events(), ["start First", "stop First"]);
    Ok(())
}

#[test]
fn stopping_a_host_that_never_started_stops_no_services() -> Result<()> {
    let (mut builder, log) = builder();
    builder.services.add_hosted_service::<First>();
    let host = builder.build()?;
    Task::run(host.stop_async(CancellationToken::none())).result()?;
    assert!(log.events().is_empty());
    Ok(())
}

// --- Failures --------------------------------------------------------------

#[derive(Injectable)]
struct FailsToStart {
    log: Arc<Log>,
}

impl IHostedService for FailsToStart {
    fn start_async(self: Arc<Self>, _: CancellationToken) -> HostingFuture<'static> {
        self.log.push("start FailsToStart");
        Box::pin(async { Err(Exception::invalid_operation("start failed")) })
    }
    fn stop_async(self: Arc<Self>, _: CancellationToken) -> HostingFuture<'static> {
        self.log.push("stop FailsToStart");
        ok()
    }
}

#[derive(Injectable)]
struct FailsToStop;

impl IHostedService for FailsToStop {
    fn start_async(self: Arc<Self>, _: CancellationToken) -> HostingFuture<'static> {
        ok()
    }
    fn stop_async(self: Arc<Self>, _: CancellationToken) -> HostingFuture<'static> {
        Box::pin(async { Err(Exception::invalid_operation("stop failed")) })
    }
}

#[derive(Injectable)]
struct PanicsOnStart;

impl IHostedService for PanicsOnStart {
    fn start_async(self: Arc<Self>, _: CancellationToken) -> HostingFuture<'static> {
        panic!("boom");
    }
    fn stop_async(self: Arc<Self>, _: CancellationToken) -> HostingFuture<'static> {
        ok()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn sequential_start_stops_at_the_first_failure() -> Result<()> {
    let (mut builder, log) = builder();
    builder.services.add_hosted_service::<FailsToStart>().add_hosted_service::<First>();
    let host = builder.build()?;
    let _events = record_lifetime_events(&host, &log);

    let err = host.start_async(CancellationToken::none()).await.unwrap_err();
    assert_eq!(err.message(), "start failed");
    assert_eq!(log.events(), ["start FailsToStart"], "First must not start, ApplicationStarted must not fire");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn concurrent_start_reports_every_failure() -> Result<()> {
    let (mut builder, log) = builder();
    builder
        .services
        .add_hosted_service::<FailsToStart>()
        .add_hosted_service::<PanicsOnStart>()
        .add_hosted_service::<First>()
        .configure::<HostOptions>(|o| o.services_start_concurrently = true);
    let host = builder.build()?;

    let err = host.start_async(CancellationToken::none()).await.unwrap_err();
    assert_eq!(err.kind().full_name(), "System.AggregateException");
    assert!(err.message().starts_with("One or more hosted services failed to start. (start failed) ("), "{err}");
    assert_eq!(err.inner_exception().unwrap().message(), "start failed");
    let mut events = log.events();
    events.sort();
    assert_eq!(events, ["start FailsToStart", "start First"]);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_panic_while_starting_is_an_exception() -> Result<()> {
    let (mut builder, _log) = builder();
    builder.services.add_hosted_service::<PanicsOnStart>();
    let host = builder.build()?;
    let err = host.start_async(CancellationToken::none()).await.unwrap_err();
    assert!(err.message().contains("boom"), "{err}");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_stops_every_service_and_aggregates_failures() -> Result<()> {
    let (mut builder, log) = builder();
    builder
        .services
        .add_hosted_service::<First>()
        .add_hosted_service::<FailsToStop>()
        .add_hosted_service_factory(|_| Ok(Arc::new(FailsToStop)))
        .add_hosted_service::<Second>();
    let host = builder.build()?;
    host.start_async(CancellationToken::none()).await?;

    let err = host.stop_async(CancellationToken::none()).await.unwrap_err();
    assert_eq!(err.kind().full_name(), "System.AggregateException");
    assert_eq!(
        err.message(),
        "One or more hosted services failed to stop or one or more background services threw an exception. \
         (stop failed) (stop failed)"
    );
    assert_eq!(log.events(), ["start First", "start Second", "stop Second", "stop First"]);
    Ok(())
}

// --- Timeouts --------------------------------------------------------------

/// Waits for its token in both start and stop, recording whether it saw it canceled.
#[derive(Injectable)]
struct WaitsForToken {
    #[inject(default)]
    start_canceled: AtomicBool,
    #[inject(default)]
    stop_canceled: AtomicBool,
    #[inject(default)]
    block_start: AtomicBool,
}

impl IHostedService for WaitsForToken {
    fn start_async(self: Arc<Self>, token: CancellationToken) -> HostingFuture<'static> {
        Box::pin(async move {
            if self.block_start.load(Ordering::Acquire) {
                token.when_canceled().await;
                self.start_canceled.store(true, Ordering::Release);
                token.throw_if_cancellation_requested()?;
            }
            Ok(())
        })
    }
    fn stop_async(self: Arc<Self>, token: CancellationToken) -> HostingFuture<'static> {
        Box::pin(async move {
            token.when_canceled().await;
            self.stop_canceled.store(true, Ordering::Release);
            Ok(())
        })
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn shutdown_timeout_cancels_the_stop_token() -> Result<()> {
    let (mut builder, _log) = builder();
    builder
        .services
        .add_singleton::<WaitsForToken, WaitsForToken>()
        .add_hosted_service_factory(|sp| sp.get_required_service::<WaitsForToken>())
        .configure::<HostOptions>(|o| o.shutdown_timeout = TimeSpan::from(ms(50)));
    let host = builder.build()?;
    host.start_async(CancellationToken::none()).await?;

    let started = std::time::Instant::now();
    host.stop_async(CancellationToken::none()).await?;
    assert!(started.elapsed() >= ms(40));
    assert!(host.services().get_required_service::<WaitsForToken>()?.stop_canceled.load(Ordering::Acquire));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_with_timeout_extension() -> Result<()> {
    let (mut builder, _log) = builder();
    builder
        .services
        .add_singleton::<WaitsForToken, WaitsForToken>()
        .add_hosted_service_factory(|sp| sp.get_required_service::<WaitsForToken>());
    let host = builder.build()?;
    host.start_async(CancellationToken::none()).await?;
    host.stop_async_with_timeout(ms(20)).await?;
    assert!(host.services().get_required_service::<WaitsForToken>()?.stop_canceled.load(Ordering::Acquire));

    let err = host.stop_async_with_timeout(TimeSpan::from_ticks(-5)).await.unwrap_err();
    assert!(err.is(&ExceptionKind::ArgumentOutOfRangeException));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn startup_timeout_cancels_the_start_token() -> Result<()> {
    let (mut builder, _log) = builder();
    builder
        .services
        .add_singleton_factory::<WaitsForToken, _>(|_| {
            Ok(Arc::new(WaitsForToken {
                start_canceled: AtomicBool::new(false),
                stop_canceled: AtomicBool::new(false),
                block_start: AtomicBool::new(true),
            }))
        })
        .add_hosted_service_factory(|sp| sp.get_required_service::<WaitsForToken>())
        .configure::<HostOptions>(|o| o.startup_timeout = TimeSpan::from(ms(30)));
    let host = builder.build()?;
    let err = host.start_async(CancellationToken::none()).await.unwrap_err();
    assert!(err.is(&ExceptionKind::OperationCanceledException), "{err}");
    assert!(host.services().get_required_service::<WaitsForToken>()?.start_canceled.load(Ordering::Acquire));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn canceling_the_start_token_aborts_startup() -> Result<()> {
    let (mut builder, log) = builder();
    builder.services.add_hosted_service::<First>();
    let host = builder.build()?;
    let err = host.start_async(CancellationToken::new(true)).await.unwrap_err();
    assert!(err.is(&ExceptionKind::OperationCanceledException));
    assert!(log.events().is_empty());
    Ok(())
}

// --- BackgroundService -----------------------------------------------------

/// Counts ticks until stopped; fails if told to.
#[derive(Injectable)]
struct Ticker {
    #[inject(default)]
    ticks: AtomicUsize,
    #[inject(default)]
    saw_cancellation: AtomicBool,
    #[inject(default)]
    base: BackgroundServiceBase,
}

impl BackgroundService for Ticker {
    fn base(&self) -> &BackgroundServiceBase {
        &self.base
    }

    async fn execute_async(self: Arc<Self>, stopping_token: CancellationToken) -> Result<()> {
        loop {
            self.ticks.fetch_add(1, Ordering::Relaxed);
            if let Err(e) = Task::delay_with_token(ms(2), &stopping_token).await {
                self.saw_cancellation.store(true, Ordering::Release);
                return Err(e);
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn background_service_runs_until_the_host_stops() -> Result<()> {
    let (mut builder, _log) = builder();
    builder
        .services
        .add_singleton::<Ticker, Ticker>()
        .add_hosted_service_factory(|sp| sp.get_required_service::<Ticker>());
    let host = builder.build()?;
    let ticker = host.services().get_required_service::<Ticker>()?;
    assert!(ticker.base().execute_task().is_none());

    host.start_async(CancellationToken::none()).await?;
    while ticker.ticks.load(Ordering::Relaxed) < 3 {
        Task::delay(ms(1)).await?;
    }
    host.stop_async(CancellationToken::none()).await?;

    assert!(ticker.saw_cancellation.load(Ordering::Acquire));
    let execute_task = ticker.base().execute_task().unwrap();
    assert!(execute_task.wait_async(ms(1000)).await.unwrap_err().is(&ExceptionKind::OperationCanceledException));
    assert_eq!(ticker.base().execute_task().unwrap().status(), TaskStatus::Canceled);
    Ok(())
}

/// Blocks its thread before the first await, like a careless worker.
#[derive(Injectable)]
struct BlocksBeforeFirstAwait {
    #[inject(default)]
    base: BackgroundServiceBase,
}

impl BackgroundService for BlocksBeforeFirstAwait {
    fn base(&self) -> &BackgroundServiceBase {
        &self.base
    }

    async fn execute_async(self: Arc<Self>, stopping_token: CancellationToken) -> Result<()> {
        std::thread::sleep(ms(200));
        stopping_token.when_canceled().await;
        Ok(())
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn execute_async_does_not_block_startup() -> Result<()> {
    let (mut builder, _log) = builder();
    builder.services.add_hosted_service::<BlocksBeforeFirstAwait>();
    let host = builder.build()?;
    let started = std::time::Instant::now();
    host.start_async(CancellationToken::none()).await?;
    assert!(started.elapsed() < ms(150), "startup waited for ExecuteAsync: {:?}", started.elapsed());
    host.stop_async(CancellationToken::none()).await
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
        Task::delay(ms(5)).await?;
        Err(Exception::invalid_operation("worker crashed"))
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn failing_background_service_stops_the_host_and_fails_run() -> Result<()> {
    let (mut builder, log) = builder();
    builder.services.add_hosted_service::<Crashes>().add_hosted_service::<First>();
    let host = builder.build()?;
    let _events = record_lifetime_events(&host, &log);
    let lifetime = host.services().get_required_service::<dyn IHostApplicationLifetime>()?;

    let err = tokio::time::timeout(ms(5000), host.run_async()).await.expect("the host must stop").unwrap_err();
    assert_eq!(err.message(), "worker crashed");
    assert!(lifetime.application_stopped().is_cancellation_requested());
    assert!(log.events().contains(&"stop First".to_owned()));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn ignore_behavior_keeps_the_host_running() -> Result<()> {
    let (mut builder, _log) = builder();
    builder
        .services
        .add_singleton::<Crashes, Crashes>()
        .add_hosted_service_factory(|sp| sp.get_required_service::<Crashes>())
        .configure::<HostOptions>(|o| {
            o.background_service_exception_behavior = BackgroundServiceExceptionBehavior::Ignore
        });
    let host = builder.build()?;
    host.start_async(CancellationToken::none()).await?;
    let crashes = host.services().get_required_service::<Crashes>()?;
    let execute_task = crashes.base().execute_task().unwrap();
    assert_eq!(execute_task.wait_async(ms(5000)).await.unwrap_err().message(), "worker crashed");
    Task::delay(ms(20)).await?;

    let lifetime = host.services().get_required_service::<dyn IHostApplicationLifetime>()?;
    assert!(!lifetime.application_stopping().is_cancellation_requested());
    host.stop_async(CancellationToken::none()).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn dropping_the_host_cancels_background_services() -> Result<()> {
    let (mut builder, _log) = builder();
    builder
        .services
        .add_singleton::<Ticker, Ticker>()
        .add_hosted_service_factory(|sp| sp.get_required_service::<Ticker>());
    let host = builder.build()?;
    host.start_async(CancellationToken::none()).await?;
    let ticker = host.services().get_required_service::<Ticker>()?;
    drop(host);
    let execute_task = ticker.base().execute_task().unwrap();
    assert!(execute_task.wait_async(ms(5000)).await.unwrap_err().is(&ExceptionKind::OperationCanceledException));
    Ok(())
}

// --- Running -------------------------------------------------------------

#[derive(Injectable)]
struct StopsTheApplication {
    lifetime: Arc<dyn IHostApplicationLifetime>,
    #[inject(default)]
    base: BackgroundServiceBase,
}

impl BackgroundService for StopsTheApplication {
    fn base(&self) -> &BackgroundServiceBase {
        &self.base
    }

    async fn execute_async(self: Arc<Self>, _: CancellationToken) -> Result<()> {
        Task::delay(ms(5)).await?;
        self.lifetime.stop_application();
        Ok(())
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_application_ends_run_async() -> Result<()> {
    let (mut builder, log) = builder();
    builder.services.add_hosted_service::<StopsTheApplication>().add_hosted_service::<First>();
    tokio::time::timeout(ms(5000), builder.build()?.run_async()).await.expect("the host must stop")?;
    assert_eq!(log.events(), ["start First", "stop First"]);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn canceling_the_run_token_shuts_down_gracefully() -> Result<()> {
    let (mut builder, log) = builder();
    builder.services.add_hosted_service::<First>();
    let source = CancellationTokenSource::new();
    let host = builder.build()?;
    let started = host.services().get_required_service::<dyn IHostApplicationLifetime>()?.application_started();
    let run = Task::run(host.run_async_with_token(source.token()));
    // Canceling before the host has started would fail the start instead.
    started.when_canceled().await;
    source.cancel();
    run.wait_async(ms(5000)).await?;
    assert_eq!(log.events(), ["start First", "stop First"]);
    Ok(())
}

#[test]
fn run_blocks_a_plain_thread() -> Result<()> {
    let (mut builder, log) = builder();
    builder.services.add_hosted_service::<StopsTheApplication>().add_hosted_service::<First>();
    builder.build()?.run()?;
    assert_eq!(log.events(), ["start First", "stop First"]);
    Ok(())
}

#[test]
fn start_and_wait_for_shutdown_block() -> Result<()> {
    let (mut builder, log) = builder();
    builder.services.add_hosted_service::<First>();
    let host = builder.build()?;
    host.start()?;
    let lifetime = host.services().get_required_service::<dyn IHostApplicationLifetime>()?;
    let stopper = std::thread::spawn(move || {
        std::thread::sleep(ms(10));
        lifetime.stop_application();
    });
    host.wait_for_shutdown()?;
    stopper.join().unwrap();
    assert_eq!(log.events(), ["start First", "stop First"]);
    Ok(())
}

// --- Builders and environment ---------------------------------------------

#[test]
fn environment_and_options_are_registered() -> Result<()> {
    let mut builder = Host::create_empty_application_builder(HostApplicationBuilderSettings {
        environment_name: Some("Staging".into()),
        application_name: Some("orders".into()),
        ..Default::default()
    });
    builder
        .services
        .configure::<HostOptions>(|o| o.shutdown_timeout = TimeSpan::from(ms(1)))
        .configure::<HostOptions>(|o| o.shutdown_timeout += TimeSpan::from(ms(1)));
    let host = builder.build()?;

    let environment = host.services().get_required_service::<dyn IHostEnvironment>()?;
    assert!(environment.is_staging() && !environment.is_production() && environment.is_environment("staging"));
    assert_eq!(environment.application_name(), "orders");
    assert_eq!(
        host.services().get_required_service::<dyn IOptions<HostOptions>>()?.value()?.shutdown_timeout,
        TimeSpan::from(ms(2))
    );
    assert!(host.services().get_service::<dyn IHostLifetime>()?.is_some());
    Ok(())
}

#[test]
fn defaults() {
    let options = HostOptions::default();
    assert_eq!(options.shutdown_timeout, TimeSpan::from(Duration::from_secs(30)));
    assert_eq!(options.startup_timeout, rustnet_threading::Timeout::INFINITE_TIME_SPAN);
    assert!(!options.services_start_concurrently && !options.services_stop_concurrently);
    assert_eq!(options.background_service_exception_behavior, BackgroundServiceExceptionBehavior::StopHost);
    assert_eq!(Environments::DEVELOPMENT, "Development");
}

/// A captive dependency: a singleton holding a scoped service.
#[derive(Injectable)]
struct Scoped;

#[derive(Injectable)]
struct Captor {
    #[allow(dead_code)]
    scoped: Arc<Scoped>,
}

#[test]
fn development_validates_the_service_provider() {
    let build = |environment: &str| {
        let mut builder = Host::create_application_builder_with_settings(HostApplicationBuilderSettings {
            environment_name: Some(environment.into()),
            ..Default::default()
        });
        builder.services.add_scoped::<Scoped, Scoped>().add_singleton::<Captor, Captor>();
        builder.build()
    };
    let err = build("Development").unwrap_err();
    assert_eq!(err.kind().full_name(), "System.AggregateException");
    assert!(build("Production").is_ok());
}

#[test]
fn host_builder_runs_callbacks_and_builds_once() -> Result<()> {
    let mut builder = Host::create_default_builder_with_args(["--environment", "Development"]);
    builder
        .configure_services(|context, services| {
            assert!(context.hosting_environment.is_development());
            services.add_scoped::<Scoped, Scoped>().add_singleton::<Captor, Captor>();
        })
        .use_default_service_provider(|_, options| options.validate_scopes = false);
    builder.configure_host_options(|o| o.services_stop_concurrently = true);
    // Development turns validation on; the callback turned scope validation
    // off again, so the captive dependency is accepted.
    let host = builder.build()?;
    assert!(host.services().get_required_service::<dyn IOptions<HostOptions>>()?.value()?.services_stop_concurrently);

    let mut builder = HostBuilder::new();
    builder.use_environment("Staging").configure_host_options(|o| o.services_stop_concurrently = true);
    let host = builder.build()?;
    assert!(host.services().get_required_service::<dyn IOptions<HostOptions>>()?.value()?.services_stop_concurrently);
    assert!(host.services().get_required_service::<dyn IHostEnvironment>()?.is_staging());
    assert_eq!(builder.build().unwrap_err().message(), "Build can only be called once.");
    Ok(())
}
