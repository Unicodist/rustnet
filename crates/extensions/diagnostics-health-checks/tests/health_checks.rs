use rustnet_extensions_dependency_injection::*;
use rustnet_extensions_diagnostics_health_checks::*;
use rustnet_extensions_hosting::{Host, HostApplicationBuilder, HostApplicationBuilderSettings, HostingFuture, IHost};
use rustnet_extensions_options::OptionsServiceCollectionExtensions;
use rustnet_system::{Exception, ExceptionKind, Result, TimeSpan};
use rustnet_threading::{CancellationToken, CancellationTokenSource};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{Notify, mpsc};
use tokio::time::timeout;

fn provider(configure: impl FnOnce(HealthChecksBuilder<'_>)) -> ServiceProvider {
    let mut services = ServiceCollection::new();
    configure(services.add_health_checks());
    services.build_service_provider().unwrap()
}

async fn check(configure: impl FnOnce(HealthChecksBuilder<'_>)) -> HealthReport {
    let provider = provider(configure);
    provider.get_required_service::<dyn HealthCheckService>().unwrap().check_health_async().await.unwrap()
}

#[tokio::test]
async fn the_report_has_the_worst_status_and_keeps_the_order() {
    let report = check(|checks| {
        checks
            .add_check("z", HealthCheckResult::healthy)
            .add_async_check("a", |_| async { Ok(HealthCheckResult::degraded().with_description("slow")) })
            .add(HealthCheckRegistration::with_function("m", HealthCheckResult::healthy).with_tags(["x", "y", "x"]));
    })
    .await;
    assert_eq!(report.status(), HealthStatus::Degraded);
    assert_eq!(report.entries().iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), ["z", "a", "m"]);
    assert_eq!(report.get("A").unwrap().description.as_deref(), Some("slow"));
    assert_eq!(report.get("m").unwrap().tags, ["x", "y"]);
    assert_eq!(check(|_| {}).await.status(), HealthStatus::Healthy);
}

#[tokio::test]
async fn errors_and_panics_are_failures() {
    let report = check(|checks| {
        checks
            .add_async_check("error", |_| async { Err(Exception::io("disk gone")) })
            .add(
                HealthCheckRegistration::with_async_function("soft", |_| async { Err(Exception::io("minor")) })
                    .with_failure_status(HealthStatus::Degraded),
            )
            .add_check("panic", || panic!("bug"))
            .add_check("fine", HealthCheckResult::healthy);
    })
    .await;
    let entry = report.get("error").unwrap();
    assert_eq!((entry.status, entry.description.as_deref()), (HealthStatus::Unhealthy, Some("disk gone")));
    assert!(entry.exception.as_ref().unwrap().is(&ExceptionKind::IOException));
    assert_eq!(report.get("soft").unwrap().status, HealthStatus::Degraded);
    let panic = report.get("panic").unwrap();
    assert_eq!(panic.status, HealthStatus::Unhealthy);
    assert!(panic.description.as_ref().unwrap().contains("bug"), "{panic:?}");
    assert_eq!(report.get("fine").unwrap().status, HealthStatus::Healthy);
}

#[tokio::test]
async fn timeouts_stop_checks_even_if_they_ignore_the_token() {
    let registration = |name: &str| {
        HealthCheckRegistration::with_async_function(name, |token| async move {
            token.when_canceled().await;
            Ok(HealthCheckResult::degraded())
        })
        .with_timeout(Duration::from_millis(20))
    };
    let started = Instant::now();
    let report = check(|checks| {
        checks.add(registration("polite")).add(
            HealthCheckRegistration::with_async_function("stuck", |_| std::future::pending())
                .with_timeout(Duration::from_millis(20)),
        );
    })
    .await;
    let blocked = check(|checks| {
        let wait = || {
            std::thread::sleep(Duration::from_secs(1));
            HealthCheckResult::healthy()
        };
        checks.add(HealthCheckRegistration::with_function("wait", wait).with_timeout(Duration::from_millis(20)));
    })
    .await;
    assert_eq!(blocked.status(), HealthStatus::Unhealthy);
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(report.get("polite").unwrap().status, HealthStatus::Degraded, "it answered in time");
    let stuck = report.get("stuck").unwrap();
    assert_eq!(stuck.status, HealthStatus::Unhealthy);
    assert_eq!(stuck.description.as_deref(), Some("A timeout occurred while running check."));
}

#[tokio::test]
async fn canceling_the_caller_cancels_the_checks() {
    let provider = provider(|checks| {
        checks.add_async_check("stuck", |_| std::future::pending());
    });
    let service = provider.get_required_service::<dyn HealthCheckService>().unwrap();
    let source = CancellationTokenSource::new();
    let run = service.check_health_async_with(None, source.token());
    source.cancel();
    let error = timeout(Duration::from_secs(5), run).await.unwrap().unwrap_err();
    assert!(error.is(&ExceptionKind::OperationCanceledException), "{error}");
}

#[tokio::test]
async fn checks_run_together() {
    let (first, second) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    let meet = |mine: Arc<Notify>, other: Arc<Notify>| {
        move |_| {
            let (mine, other) = (mine.clone(), other.clone());
            async move {
                mine.notify_one();
                other.notified().await;
                Ok(HealthCheckResult::healthy())
            }
        }
    };
    let run = check(|checks| {
        checks.add_async_check("a", meet(first.clone(), second.clone())).add_async_check("b", meet(second, first));
    });
    assert_eq!(timeout(Duration::from_secs(5), run).await.unwrap().status(), HealthStatus::Healthy);
}

#[derive(Default)]
struct Session {
    log: Arc<Mutex<Vec<&'static str>>>,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.log.lock().unwrap().push("disposed");
    }
}

#[derive(Injectable)]
struct Database {
    session: Arc<Session>,
}

impl IHealthCheck for Database {
    async fn check_health_async(
        self: Arc<Self>,
        context: HealthCheckContext,
        _: CancellationToken,
    ) -> Result<HealthCheckResult> {
        tokio::time::sleep(Duration::from_millis(5)).await;
        self.session.log.lock().unwrap().push("checked");
        Ok(HealthCheckResult::new(context.registration.failure_status()).with_data("rows", 3))
    }
}

#[tokio::test]
async fn each_check_has_a_scope_that_outlives_it() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let mut services = ServiceCollection::new();
    let shared = log.clone();
    services.add_scoped_factory::<Session, _>(move |_| Ok(Arc::new(Session { log: shared.clone() })));
    services.add_health_checks().add_check_typed::<Database>("db");
    // Validates scopes, as in Development.
    let provider = services.build_service_provider_with_options(ServiceProviderOptions::STRICT).unwrap();
    let service = provider.get_required_service::<dyn HealthCheckService>().unwrap();
    let report = service.check_health_async().await.unwrap();
    assert_eq!(report.get("db").unwrap().data["rows"], 3);
    assert_eq!(*log.lock().unwrap(), ["checked", "disposed"]);
}

#[test]
fn mistakes_are_reported() {
    let fails = |configure: fn(HealthChecksBuilder<'_>)| {
        provider(configure).get_required_service::<dyn HealthCheckService>().err().unwrap().message()
    };
    let message = fails(|checks| {
        checks
            .add_check("Db", HealthCheckResult::healthy)
            .add_check("db", HealthCheckResult::healthy)
            .add_check("ok", HealthCheckResult::healthy);
    });
    assert!(message.starts_with("Duplicate health checks were registered with the name(s): Db"), "{message}");
    let message = fails(|checks| {
        let check = HealthCheckRegistration::with_function("fast", HealthCheckResult::healthy);
        checks.add(check.with_period(Duration::from_millis(10)));
    });
    assert!(message.contains("'fast' must be at least one second"), "{message}");
    let message = fails(|checks| {
        let check = HealthCheckRegistration::with_function("slow", HealthCheckResult::healthy);
        checks.add(check.with_timeout(TimeSpan::MAX_VALUE));
    });
    assert!(message.contains("'slow' must be at most 49 days"), "{message}");
}

#[test]
fn reports_serialize_without_exceptions() {
    let entry = HealthReportEntry {
        status: HealthStatus::Unhealthy,
        description: None,
        duration: TimeSpan::from_hms(0, 0, 1),
        exception: Some(Exception::new("secret")),
        data: [("n".to_owned(), 1.into())].into(),
        tags: vec!["ready".into()],
    };
    let report = HealthReport::new(vec![("db".into(), entry)], TimeSpan::from_hms(0, 0, 2));
    assert_eq!(
        serde_json::to_string(&report).unwrap(),
        r#"{"status":"Unhealthy","totalDuration":"00:00:02","entries":{"db":{"status":"Unhealthy","description":null,"duration":"00:00:01","data":{"n":1},"tags":["ready"]}}}"#
    );
}

struct Channel(mpsc::UnboundedSender<Vec<String>>);

impl IHealthCheckPublisher for Channel {
    fn publish_async(self: Arc<Self>, report: Arc<HealthReport>, _: CancellationToken) -> HostingFuture<'static> {
        let names = report.entries().iter().map(|(name, _)| name.clone()).collect();
        let _ = self.0.send(names);
        // One failure doesn't end the reports.
        Box::pin(async { Err(Exception::new("unreachable")) })
    }
}

fn host(configure: impl FnOnce(&mut ServiceCollection)) -> Result<Host> {
    let settings = HostApplicationBuilderSettings { disable_defaults: true, ..Default::default() };
    let mut builder = HostApplicationBuilder::with_settings(settings);
    configure(&mut builder.services);
    builder.build()
}

#[tokio::test(flavor = "multi_thread")]
async fn publishers_get_reports_by_timing() {
    let (sender, mut reports) = mpsc::unbounded_channel();
    let runs = Arc::new(AtomicU32::new(0));
    let host = host(|services| {
        let runs = runs.clone();
        services
            .add_health_checks()
            .add_check("often", move || {
                runs.fetch_add(1, Ordering::Relaxed);
                HealthCheckResult::healthy()
            })
            .add(
                HealthCheckRegistration::with_function("excluded", HealthCheckResult::healthy)
                    .with_delay(Duration::from_millis(100)),
            )
            .add(
                HealthCheckRegistration::with_function("late", HealthCheckResult::healthy)
                    .with_delay(Duration::from_millis(300))
                    .with_period(Duration::from_secs(3600)),
            );
        services.configure::<HealthCheckPublisherOptions>(|options| {
            options.delay = TimeSpan::ZERO;
            options.period = TimeSpan::from_hms(0, 0, 1);
            options.predicate = Some(Arc::new(|check| check.name() != "excluded"));
        });
        services.add_singleton_instance::<dyn IHealthCheckPublisher>(Arc::new(Channel(sender)));
    })
    .unwrap();
    host.start_async(CancellationToken::none()).await.unwrap();
    for expected in ["often", "late", "often"] {
        let names = timeout(Duration::from_secs(10), reports.recv()).await.unwrap().unwrap();
        assert_eq!(names, [expected]);
    }
    assert_eq!(runs.load(Ordering::Relaxed), 2);
    host.stop_async(CancellationToken::none()).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_panic_does_not_end_the_reports() {
    struct Panics(AtomicU32);
    impl HealthCheckService for Panics {
        fn check_health_async_with(
            &self,
            _: Option<&HealthCheckPredicate>,
            _: CancellationToken,
        ) -> HealthReportFuture {
            assert!(self.0.fetch_add(1, Ordering::Relaxed) > 0, "the first time");
            Box::pin(async { Ok(HealthReport::new(Vec::new(), TimeSpan::ZERO)) })
        }
    }
    let (sender, mut reports) = mpsc::unbounded_channel();
    let host = host(|services| {
        services.add_singleton_instance::<dyn HealthCheckService>(Arc::new(Panics(AtomicU32::new(0))));
        services.add_health_checks().add_check("a", HealthCheckResult::healthy);
        services.configure::<HealthCheckPublisherOptions>(|options| {
            options.delay = TimeSpan::ZERO;
            options.period = TimeSpan::from_hms(0, 0, 1);
        });
        services.add_singleton_instance::<dyn IHealthCheckPublisher>(Arc::new(Channel(sender)));
    })
    .unwrap();
    host.start_async(CancellationToken::none()).await.unwrap();
    assert!(timeout(Duration::from_secs(10), reports.recv()).await.unwrap().is_some());
    host.stop_async(CancellationToken::none()).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn the_host_does_not_start_with_mistakes() {
    let duplicate = host(|services| {
        services
            .add_health_checks()
            .add_check("a", HealthCheckResult::healthy)
            .add_check("A", HealthCheckResult::healthy);
    })
    .unwrap();
    assert!(duplicate.start_async(CancellationToken::none()).await.is_err());
    let options = host(|services| {
        services.add_health_checks();
        services.configure::<HealthCheckPublisherOptions>(|options| options.period = TimeSpan::ZERO);
    })
    .unwrap();
    let error = options.start_async(CancellationToken::none()).await.unwrap_err();
    assert!(error.message().contains("at least one second"), "{error}");
    let options = host(|services| {
        services.add_health_checks();
        services.add_health_checks();
        services.configure::<HealthCheckPublisherOptions>(|options| options.timeout = TimeSpan::MAX_VALUE);
    })
    .unwrap();
    let error = options.start_async(CancellationToken::none()).await.unwrap_err();
    assert_eq!(error.message().matches("over 49 days").count(), 1, "{error}");
}

struct AlwaysHealthy;

impl HealthCheckService for AlwaysHealthy {
    fn check_health_async_with(&self, _: Option<&HealthCheckPredicate>, _: CancellationToken) -> HealthReportFuture {
        Box::pin(async { Ok(HealthReport::new(Vec::new(), TimeSpan::ZERO)) })
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_application_can_bring_its_own_service() {
    let host = host(|services| {
        services.add_singleton_instance::<dyn HealthCheckService>(Arc::new(AlwaysHealthy));
        services.add_health_checks().add_check("ignored", HealthCheckResult::unhealthy);
    })
    .unwrap();
    host.start_async(CancellationToken::none()).await.unwrap();
    let service = host.services().get_required_service::<dyn HealthCheckService>().unwrap();
    assert_eq!(service.check_health_async().await.unwrap().status(), HealthStatus::Healthy);
    host.stop_async(CancellationToken::none()).await.unwrap();
}
