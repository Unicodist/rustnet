//! Named and typed clients, pipelines, lifetimes and logging, with an
//! in-memory primary handler (and one local server for the real one).

use rustnet_extensions_configuration::*;
use rustnet_extensions_dependency_injection::*;
use rustnet_extensions_http::*;
use rustnet_extensions_logging::*;
use rustnet_net_http::*;
use rustnet_system::{Exception, ExceptionKind, Result, TimeSpan};
use rustnet_threading::{CancellationToken, CancellationTokenSource, Timeout};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

/// Answers `{uri}|{X-Trace}`; `/fail` and `/hang` do what they say.
struct Echo;

impl HttpMessageHandler for Echo {
    fn send_async(&self, request: HttpRequestMessage, _: CancellationToken) -> HttpFuture<'_> {
        Box::pin(async move {
            let uri = request.request_uri.as_ref().unwrap().to_string();
            if uri.ends_with("/fail") {
                return Err(Exception::invalid_operation("no route"));
            }
            if uri.ends_with("/hang") {
                std::future::pending::<()>().await;
            }
            let trace = request.headers.try_get_values("X-Trace").unwrap_or_default().join(",");
            let mut response = HttpResponseMessage::with_status(HttpStatusCode::ACCEPTED);
            response.headers.add("X-Secret", "s3cr3t")?;
            response.content = StringContent::new(format!("{uri}|{trace}")).into();
            response.request_message = Some(request);
            Ok(response)
        })
    }
}

/// Adds its name to `X-Trace`.
struct Trace(&'static str);

impl DelegatingHandler for Trace {
    fn send_async<'a>(
        &'a self,
        mut request: HttpRequestMessage,
        token: CancellationToken,
        inner: &'a dyn HttpMessageHandler,
    ) -> HttpFuture<'a> {
        Box::pin(async move {
            request.headers.add("X-Trace", self.0)?;
            inner.send_async(request, token).await
        })
    }
}

/// All clients of these tests answer in memory.
fn services() -> ServiceCollection {
    let mut services = ServiceCollection::new();
    services.configure_http_client_defaults(|http| {
        http.configure_primary_http_message_handler_factory(|_| Ok(Echo))
            .configure_http_client(|client| client.set_base_address(Some("http://test/".parse()?)))
    });
    services
}

fn build(services: &ServiceCollection) -> (ServiceProvider, Arc<dyn IHttpClientFactory>) {
    let provider = services.build_service_provider_with_options(ServiceProviderOptions::STRICT).unwrap();
    let factory = provider.get_required_service::<dyn IHttpClientFactory>().unwrap();
    (provider, factory)
}

fn same_pipeline(a: &HttpClient, b: &HttpClient) -> bool {
    Arc::ptr_eq(a.handler(), b.handler())
}

#[tokio::test]
async fn named_clients_have_their_own_configuration_and_pipeline() -> Result<()> {
    let mut services = services();
    services
        .add_http_client_named_with("a", |client| client.default_request_headers().add("X-Trace", "header"))
        .add_http_message_handler_factory(|_| Ok(Trace("one")))
        .add_http_message_handler_factory(|_| Ok(Trace("two")));
    let (_provider, factory) = build(&services);

    let a = factory.create_client("a")?;
    assert_eq!(a.get_string_async("x").await?, "http://test/x|header,one,two");
    let other = factory.create_client("other")?;
    assert_eq!(other.get_string_async("x").await?, "http://test/x|");
    assert!(same_pipeline(&a, &factory.create_client("a")?));
    assert!(!same_pipeline(&a, &other));
    assert!(same_pipeline(&factory.create_default_client()?, &factory.create_client("")?));
    Ok(())
}

#[tokio::test]
async fn defaults_run_first_wherever_they_are_registered() -> Result<()> {
    let mut services = services();
    services
        .add_http_client_named_with("a", |client| client.set_timeout(TimeSpan::from_hms(0, 0, 5)))
        .add_http_message_handler_factory(|_| Ok(Trace("named")));
    services.configure_http_client_defaults(|http| {
        http.configure_http_client(|client| client.set_timeout(TimeSpan::from_hms(0, 0, 9)))
            .add_http_message_handler_factory(|_| Ok(Trace("default")))
    });
    let (_provider, factory) = build(&services);
    let a = factory.create_client("a")?;
    assert_eq!(a.timeout(), TimeSpan::from_hms(0, 0, 5));
    assert_eq!(a.get_string_async("x").await?, "http://test/x|default,named");
    assert_eq!(factory.create_client("b")?.timeout(), TimeSpan::from_hms(0, 0, 9));
    Ok(())
}

trait ICatalog: Send + Sync {
    fn http(&self) -> &HttpClient;
}

#[derive(Injectable)]
#[injectable(implements(dyn ICatalog))]
struct Catalog {
    http: Arc<HttpClient>,
    inner: Arc<UsesDefaultClient>,
}

impl ICatalog for Catalog {
    fn http(&self) -> &HttpClient {
        &self.http
    }
}

/// Not a typed client: its `HttpClient` comes from the container.
#[derive(Injectable)]
struct UsesDefaultClient {
    http: Arc<HttpClient>,
}

#[derive(Injectable)]
struct NoClient;

#[tokio::test]
async fn typed_clients_get_the_client_of_their_name() -> Result<()> {
    let mut services = services();
    services.add_transient::<UsesDefaultClient, UsesDefaultClient>();
    services.add_http_client_typed_with::<Catalog>(|client| client.set_base_address(Some("http://catalog/".parse()?)));
    services
        .add_http_client_typed_as::<dyn ICatalog, Catalog>()
        .configure_http_client(|client| client.set_base_address(Some("http://interface/".parse()?)));
    services.add_http_client_typed_named::<NoClient>("none");
    let (provider, factory) = build(&services);

    let catalog = provider.get_required_service::<Catalog>()?;
    assert_eq!(catalog.http.get_string_async("x").await?, "http://catalog/x|");
    assert_eq!(catalog.inner.http.get_string_async("x").await?, "http://test/x|");
    assert!(same_pipeline(&catalog.http, &factory.create_client("Catalog")?));
    let catalog = provider.get_required_service::<dyn ICatalog>()?;
    assert_eq!(catalog.http().get_string_async("x").await?, "http://interface/x|");
    assert!(same_pipeline(catalog.http(), &factory.create_client("ICatalog")?));

    let error = provider.get_required_service::<NoClient>().err().unwrap();
    assert!(error.message().contains("A suitable constructor for type"), "{error}");
    Ok(())
}

mod other {
    use super::*;
    #[derive(Injectable)]
    pub struct Catalog {
        pub http: Arc<HttpClient>,
    }
}

#[test]
fn typed_clients_with_the_same_name_are_reported() -> Result<()> {
    let mut clash = services();
    clash.add_transient::<UsesDefaultClient, UsesDefaultClient>();
    clash.add_http_client_typed::<Catalog>();
    clash.add_http_client_typed::<other::Catalog>();
    let (provider, factory) = build(&clash);
    let error = factory.create_client("Catalog").err().unwrap();
    assert_eq!(error.kind(), &ExceptionKind::InvalidOperationException);
    assert!(error.message().contains("already has a registered client with the name 'Catalog'"), "{error}");
    assert!(provider.get_required_service::<other::Catalog>().is_err());

    let mut named = services();
    named.add_transient::<UsesDefaultClient, UsesDefaultClient>();
    named.add_http_client_typed::<Catalog>();
    named.add_http_client_typed::<Catalog>();
    named.add_http_client_typed_named::<other::Catalog>("Catalog");
    let (provider, _) = build(&named);
    provider.get_required_service::<Catalog>()?;
    assert!(provider.get_required_service::<other::Catalog>()?.http.base_address().is_some());
    Ok(())
}

#[test]
fn keyed_clients_follow_their_lifetime() -> Result<()> {
    let mut services = services();
    services.add_http_client_named("a").add_as_keyed_with_lifetime(ServiceLifetime::Transient).add_as_keyed();
    services.add_http_client_named("b").add_as_keyed().remove_as_keyed();
    let (provider, factory) = build(&services);
    let scope = provider.create_scope();
    let a = scope.get_required_keyed_service::<HttpClient>("a")?;
    assert!(Arc::ptr_eq(&a, &scope.get_required_keyed_service::<HttpClient>("a")?));
    assert!(!Arc::ptr_eq(&a, &provider.create_scope().get_required_keyed_service::<HttpClient>("a")?));
    assert!(same_pipeline(&a, &factory.create_client("a")?));
    assert!(Arc::ptr_eq(a.handler(), &scope.get_required_keyed_service::<dyn HttpMessageHandler>("a")?));
    assert!(scope.get_keyed_service::<HttpClient>("b")?.is_none());
    Ok(())
}

/// A scoped service, and a handler that needs it.
#[derive(Default)]
struct Session;

struct SessionHandler {
    session: Arc<Session>,
}

impl Injectable for SessionHandler {
    fn create(services: &dyn IServiceProvider) -> Result<Self> {
        let session = services.get_required_service::<Session>()?;
        assert!(Arc::ptr_eq(&session, &services.get_required_service::<Session>()?), "one scope per pipeline");
        Ok(SessionHandler { session })
    }
}

impl DelegatingHandler for SessionHandler {
    fn send_async<'a>(
        &'a self,
        request: HttpRequestMessage,
        token: CancellationToken,
        inner: &'a dyn HttpMessageHandler,
    ) -> HttpFuture<'a> {
        let _ = &self.session;
        inner.send_async(request, token)
    }
}

#[tokio::test]
async fn handlers_and_clients_are_configured_with_scoped_services() -> Result<()> {
    let sessions: Arc<Mutex<Vec<Weak<Session>>>> = Arc::default();
    let mut services = services();
    let created = sessions.clone();
    services.add_scoped_factory::<Session, _>(move |_| {
        let session = Arc::new(Session);
        created.lock().unwrap().push(Arc::downgrade(&session));
        Ok(session)
    });
    services.add_transient::<SessionHandler, SessionHandler>();
    services.add_http_client_named("a").add_http_message_handler::<SessionHandler>();
    services.add_http_client_named("b").configure_http_client_with_services(|_, _: &Arc<Session>| Ok(()));
    let (provider, factory) = build(&services);

    let client = factory.create_client("a")?;
    client.get_string_async("x").await?;
    factory.create_client("a")?;
    assert_eq!(sessions.lock().unwrap().len(), 1);
    assert!(sessions.lock().unwrap()[0].upgrade().is_some(), "the handler keeps its session");
    factory.create_client("b")?;
    factory.create_client("b")?;
    assert_eq!(sessions.lock().unwrap().len(), 3);

    // Nothing keeps the container alive: not the scopes, nor the timers.
    drop((client, factory, provider));
    assert!(sessions.lock().unwrap().iter().all(|session| session.upgrade().is_none()));
    Ok(())
}

#[test]
fn failures_are_reported_and_retried() -> Result<()> {
    let attempts = Arc::new(AtomicU32::new(0));
    let mut services = services();
    let count = attempts.clone();
    services.add_http_client_named("flaky").add_http_message_handler_factory(move |_| {
        match count.fetch_add(1, Ordering::Relaxed) {
            0 => Err(Exception::invalid_operation("not yet")),
            _ => Ok(Trace("ok")),
        }
    });
    services.add_http_client_named("short").set_handler_lifetime(Duration::from_millis(999));
    services.add_http_client_named("forever").set_handler_lifetime(Timeout::INFINITE_TIME_SPAN);
    services.add_http_client_named("years").set_handler_lifetime(Duration::from_secs(86_400 * 1000));
    services.add_http_client_named("self").add_http_message_handler_factory(|services| {
        services.get_required_service::<dyn IHttpClientFactory>()?.create_client("self")?;
        Ok(Trace("never"))
    });
    let (_provider, factory) = build(&services);
    assert_eq!(factory.create_client("flaky").err().unwrap().message(), "not yet");
    factory.create_client("flaky")?;
    let error = factory.create_client("short").err().unwrap();
    assert!(error.message().starts_with("The handler lifetime must be at least 1 second."), "{error}");
    factory.create_client("forever")?;
    factory.create_client("years")?;
    let error = factory.create_client("self").err().unwrap();
    assert!(error.message().contains("circular dependency"), "{error}");
    Ok(())
}

#[test]
fn threads_share_one_pipeline() {
    let built = Arc::new(AtomicU32::new(0));
    let mut services = services();
    let count = built.clone();
    services.add_http_client_named("a").add_http_message_handler_factory(move |_| {
        count.fetch_add(1, Ordering::Relaxed);
        std::thread::sleep(Duration::from_millis(20));
        Ok(Trace("a"))
    });
    let (_provider, factory) = build(&services);
    std::thread::scope(|threads| {
        for _ in 0..8 {
            threads.spawn(|| factory.create_client("a").unwrap());
        }
    });
    assert_eq!(built.load(Ordering::Relaxed), 1);
}

struct Dropped(Arc<AtomicU32>);

impl Drop for Dropped {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

impl HttpMessageHandler for Dropped {
    fn send_async(&self, request: HttpRequestMessage, token: CancellationToken) -> HttpFuture<'_> {
        Box::pin(Echo.send_async(request, token))
    }
}

#[tokio::test]
async fn handlers_are_replaced_after_their_lifetime() -> Result<()> {
    let dropped = Arc::new(AtomicU32::new(0));
    let lines = Lines::default();
    let mut services = services();
    let count = dropped.clone();
    add_recorder(&mut services, &lines, LogLevel::Debug);
    services
        .add_http_client_named("a")
        .set_handler_lifetime(Duration::from_secs(1))
        .configure_primary_http_message_handler_factory(move |_| Ok(Dropped(count.clone())));
    let (_provider, factory) = build(&services);
    let old = factory.create_client("a")?;
    tokio::time::sleep(Duration::from_millis(1300)).await;
    assert_eq!(
        lines.take(),
        [
            "Microsoft.Extensions.Http.DefaultHttpClientFactory|Debug|103|HttpMessageHandler expired after 1000ms for client 'a'|"
        ]
    );
    let new = factory.create_client("a")?;
    assert!(!same_pipeline(&old, &new));
    // The old one still works, and goes with its last client.
    old.get_async("x").await?;
    assert_eq!(dropped.load(Ordering::SeqCst), 0);
    drop(old);
    assert_eq!(dropped.load(Ordering::SeqCst), 1);
    // An expired handler that nobody asks for again is released by a timer.
    drop(new);
    assert_eq!(dropped.load(Ordering::SeqCst), 1);
    tokio::time::sleep(Duration::from_millis(1300)).await;
    assert_eq!(dropped.load(Ordering::SeqCst), 2);
    Ok(())
}

#[test]
fn handlers_expire_without_a_running_runtime() -> Result<()> {
    let mut services = services();
    services.add_http_client_named("a").set_handler_lifetime(Duration::from_secs(1));
    let (_provider, factory) = build(&services);
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let old = runtime.block_on(async { factory.create_client("a") })?;
    drop(runtime); // and the timer with it
    std::thread::sleep(Duration::from_millis(1100));
    assert!(!same_pipeline(&old, &factory.create_client("a")?));
    Ok(())
}

#[test]
fn sockets_handler_settings_add_up() -> Result<()> {
    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let config = ConfigurationBuilder::new()
        .add_in_memory_collection([
            ("H:MaxConnectionsPerServer", "7"),
            ("H:AutomaticDecompression", "gzip, Brotli"),
            ("H:ConnectTimeout", "00:00:03"),
            ("H:UseCookies", "False"),
            ("H:KeepAlivePingDelay", "ignored"),
            ("Bad:UseProxy", "maybe"),
        ])
        .build()?;
    let mut services = ServiceCollection::new();
    services.configure_http_client_defaults(|http| {
        http.use_sockets_http_handler(|handler| {
            handler.set_use_proxy(false);
            Ok(())
        })
    });
    let record = |seen: &Arc<Mutex<Vec<String>>>| {
        let seen = seen.clone();
        move |handler: &mut SocketsHttpHandler| {
            seen.lock().unwrap().push(format!(
                "{} {} {:?} {} {} {}",
                handler.use_proxy(),
                handler.max_connections_per_server(),
                handler.automatic_decompression() == DecompressionMethods::GZIP | DecompressionMethods::BROTLI,
                handler.connect_timeout(),
                handler.use_cookies(),
                handler.pooled_connection_lifetime()
            ));
            Ok(())
        }
    };
    services
        .add_http_client_named("config")
        .use_sockets_http_handler_from(config.get_section("H"))
        .use_sockets_http_handler(record(&seen));
    // Another kind of primary handler is replaced, with its settings.
    services
        .add_http_client_named("replaced")
        .configure_primary_http_message_handler_factory(|_| Ok(Echo))
        .use_sockets_http_handler(record(&seen));
    services
        .add_http_client_named("own")
        .configure_primary_http_message_handler_factory(|_| {
            let mut handler = SocketsHttpHandler::new();
            handler.set_max_connections_per_server(3)?;
            Ok(handler)
        })
        .use_sockets_http_handler(record(&seen));
    services.add_http_client_named("bad").use_sockets_http_handler_from(config.get_section("Bad"));
    let (_provider, factory) = build(&services);
    for name in ["config", "replaced", "own"] {
        factory.create_client(name)?;
    }
    let infinite = Timeout::INFINITE_TIME_SPAN;
    let max = usize::MAX;
    assert_eq!(
        *seen.lock().unwrap(),
        [
            "false 7 true 00:00:03 false 00:02:00".to_owned(),
            format!("true {max} false {infinite} true {infinite}"),
            format!("true 3 false {infinite} true {infinite}"),
        ]
    );
    let error = factory.create_client("bad").err().unwrap();
    assert!(error.message().contains("'UseProxy' is invalid"), "{error}");
    Ok(())
}

#[test]
fn a_sockets_handler_service_keeps_its_settings() -> Result<()> {
    fn handler() -> Result<Arc<SocketsHttpHandler>> {
        let mut handler = SocketsHttpHandler::new();
        handler.set_use_cookies(false);
        Ok(Arc::new(handler))
    }
    let client = |services: &mut ServiceCollection| {
        services
            .add_http_client_named("a")
            .configure_primary_http_message_handler::<SocketsHttpHandler>()
            .use_sockets_http_handler(|handler| {
                assert!(!handler.use_cookies());
                Ok(())
            });
    };
    let mut transient = ServiceCollection::new();
    transient.add_transient_factory::<SocketsHttpHandler, _>(|_| handler());
    client(&mut transient);
    build(&transient).1.create_client("a")?;

    let mut shared = ServiceCollection::new();
    shared.add_singleton_factory::<SocketsHttpHandler, _>(|_| handler());
    client(&mut shared);
    shared.add_http_client_named("as-is").configure_primary_http_message_handler::<SocketsHttpHandler>();
    let (_provider, factory) = build(&shared);
    let error = factory.create_client("a").err().unwrap();
    assert!(error.message().contains("is a SocketsHttpHandler service that is shared"), "{error}");
    factory.create_client("as-is")?;
    Ok(())
}

#[tokio::test]
async fn additional_handlers_and_filters_edit_the_pipeline() -> Result<()> {
    struct Around(&'static str);
    impl IHttpMessageHandlerBuilderFilter for Around {
        fn configure(
            &self,
            builder: &mut HttpMessageHandlerBuilder<'_>,
            next: &dyn Fn(&mut HttpMessageHandlerBuilder<'_>) -> Result<()>,
        ) -> Result<()> {
            next(builder)?;
            builder.additional_handlers.insert(0, Arc::new(Trace(self.0)));
            Ok(())
        }
    }
    let mut services = services();
    services
        .add_singleton_instance::<dyn IHttpMessageHandlerBuilderFilter>(Arc::new(Around("outer")))
        .add_singleton_instance::<dyn IHttpMessageHandlerBuilderFilter>(Arc::new(Around("inner")));
    services
        .add_http_client_named("a")
        .add_http_message_handler_factory(|_| Ok(Trace("removed")))
        .add_http_message_handler_factory(|_| Ok(Trace("kept")))
        .configure_additional_http_message_handlers(|handlers, _| {
            handlers.remove(0);
            Ok(())
        });
    let (_provider, factory) = build(&services);
    let text = factory.create_client("a")?.get_string_async("x").await?;
    assert_eq!(text, "http://test/x|outer,inner,kept");
    Ok(())
}

// ------------------------------------------------------------------ logging

#[derive(Clone, Default)]
struct Lines(Arc<Mutex<Vec<String>>>);

impl Lines {
    fn push(&self, line: String) {
        self.0.lock().unwrap().push(line);
    }
    /// The lines so far, with elapsed times as `_`.
    fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.0.lock().unwrap())
            .into_iter()
            .map(|line| match line.split_once(" after ") {
                Some((before, after)) if !line.contains("expired") => {
                    format!(
                        "{before} after _{}",
                        after.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.' || c == 'E' || c == '-')
                    )
                }
                _ => line,
            })
            .collect()
    }
}

/// Records `category|level|event|message|scopes`.
struct Recorder(Lines, Arc<LoggerExternalScopeProvider>);

struct RecorderLogger {
    category: String,
    lines: Lines,
    scopes: Arc<LoggerExternalScopeProvider>,
}

impl ILoggerProvider for Recorder {
    fn create_logger(&self, category: &str) -> Arc<dyn ILogger> {
        Arc::new(RecorderLogger { category: category.into(), lines: self.0.clone(), scopes: self.1.clone() })
    }
}

impl ILogger for RecorderLogger {
    fn log(&self, level: LogLevel, event: EventId, state: &dyn LogState, exception: Option<&Exception>) {
        let mut scopes = String::new();
        self.scopes.for_each_scope(&mut |scope| scopes.push_str(&scope.to_string()));
        let exception = exception.map(|e| format!(" [{:?}]", e.kind())).unwrap_or_default();
        self.lines.push(format!("{}|{level}|{}|{state}{exception}|{scopes}", self.category, event.id()));
    }
    fn is_enabled(&self, _: LogLevel) -> bool {
        true
    }
    fn begin_scope(&self, state: ScopeState) -> LoggerScope {
        // The factory begins the scope once per provider.
        self.scopes.push(state)
    }
}

fn add_recorder(services: &mut ServiceCollection, lines: &Lines, level: LogLevel) {
    services.add_logging(|logging| logging.set_minimum_level(level));
    services.add_singleton_instance::<dyn ILoggerProvider>(Arc::new(Recorder(lines.clone(), Arc::default())));
}

#[tokio::test]
async fn requests_are_logged_like_dotnet() -> Result<()> {
    let lines = Lines::default();
    let mut services = services();
    add_recorder(&mut services, &lines, LogLevel::Information);
    let (_provider, factory) = build(&services);

    factory.create_client("a")?.get_async("x?token=1").await?;
    let scope = "HTTP GET http://test/x?*";
    assert_eq!(
        lines.take(),
        [
            format!(
                "System.Net.Http.HttpClient.a.LogicalHandler|Information|100|Start processing HTTP request GET http://test/x?*|{scope}"
            ),
            format!(
                "System.Net.Http.HttpClient.a.ClientHandler|Information|100|Sending HTTP request GET http://test/x?*|{scope}"
            ),
            format!(
                "System.Net.Http.HttpClient.a.ClientHandler|Information|101|Received HTTP response headers after _ms - 202|{scope}"
            ),
            format!(
                "System.Net.Http.HttpClient.a.LogicalHandler|Information|101|End processing HTTP request after _ms - 202|{scope}"
            ),
        ]
    );

    let mut client = factory.create_default_client()?;
    assert!(client.get_async("fail").await.is_err());
    let failed = lines.take();
    assert_eq!(
        failed[2..],
        [
            "System.Net.Http.HttpClient.Default.ClientHandler|Information|104|HTTP request failed after _ms [InvalidOperationException]|HTTP GET http://test/fail",
            "System.Net.Http.HttpClient.Default.LogicalHandler|Information|104|HTTP request failed after _ms [InvalidOperationException]|HTTP GET http://test/fail",
        ]
    );

    // Timeouts and cancellation reach the log too.
    client.set_timeout(Duration::from_millis(30))?;
    let error = client.get_async("hang").await.err().unwrap();
    assert_eq!(error.kind(), &ExceptionKind::TaskCanceledException);
    let canceled = [
        "System.Net.Http.HttpClient.Default.ClientHandler|Information|104|HTTP request failed after _ms [TaskCanceledException]|HTTP GET http://test/hang",
        "System.Net.Http.HttpClient.Default.LogicalHandler|Information|104|HTTP request failed after _ms [TaskCanceledException]|HTTP GET http://test/hang",
    ];
    let mut logged = lines.take().split_off(2);
    logged.sort();
    assert_eq!(logged, canceled);
    let source = CancellationTokenSource::new();
    source.cancel_after(Duration::from_millis(10))?;
    assert!(client.get_with_token_async("hang", &source.token()).await.is_err());
    let mut logged = lines.take().split_off(2);
    logged.sort();
    assert_eq!(logged, canceled);
    Ok(())
}

#[tokio::test]
async fn header_values_are_redacted() -> Result<()> {
    let lines = Lines::default();
    let mut services = services();
    add_recorder(&mut services, &lines, LogLevel::Trace);
    services.add_http_client_named("some").redact_logged_headers(["x-secret"]);
    let (_provider, factory) = build(&services);
    let mut headers = Vec::new();
    for name in ["all", "some"] {
        let mut request = HttpRequestMessage::with_uri(HttpMethod::POST, "x")?;
        request.headers.add("X-Trace", "t")?;
        request.headers.add("X-Secret", "hush")?;
        request.content = Some(StringContent::new("body").into());
        factory.create_client(name)?.send_async(request).await?;
        headers.push(lines.take().into_iter().filter(|line| line.contains("ClientHandler|Trace")).collect::<Vec<_>>());
    }
    assert!(headers[0][0].contains("|102|Request Headers:\nx-trace: *\nx-secret: *\nContent-Type: *\n"), "{headers:?}");
    assert!(headers[0][1].contains("|103|Response Headers:\nx-secret: *\nContent-Type: *\n"), "{headers:?}");
    assert!(
        headers[1][0].contains("x-trace: t\nx-secret: *\nContent-Type: text/plain; charset=utf-8\n"),
        "{headers:?}"
    );
    assert!(headers[1][1].contains("x-secret: *\nContent-Type: text/plain; charset=utf-8\n"), "{headers:?}");
    Ok(())
}

#[derive(Clone)]
struct Custom(&'static str, Lines);

impl IHttpClientLogger for Custom {
    fn log_request_start(&self, request: &HttpRequestMessage) -> HttpClientLoggerContext {
        let trace = request.headers.try_get_values("X-Trace").unwrap_or_default().join(",");
        self.1.push(format!("{} start [{trace}]", self.0));
        Some(Box::new(trace))
    }
    fn log_request_stop(&self, context: HttpClientLoggerContext, response: &HttpResponseMessage, _: TimeSpan) {
        let trace = context.unwrap().downcast::<String>().unwrap();
        self.1.push(format!("{} stop [{trace}] {}", self.0, response.status_code.value()));
    }
    fn log_request_failed(&self, _: HttpClientLoggerContext, exception: &Exception, _: TimeSpan) {
        self.1.push(format!("{} failed {}", self.0, exception.message()));
    }
}

#[tokio::test]
async fn custom_loggers_replace_the_default_ones() -> Result<()> {
    let (lines, default_lines) = (Lines::default(), Lines::default());
    let mut services = services();
    add_recorder(&mut services, &default_lines, LogLevel::Trace);
    let (removed, outer) = (Custom("removed", lines.clone()), Custom("outer", lines.clone()));
    services.add_singleton_instance(Arc::new(Custom("inner", lines.clone())));
    services
        .add_http_client_named("a")
        .add_logger_factory(false, move |_| Ok(removed.clone()))
        .remove_all_loggers()
        .add_logger::<Custom>()
        .add_logger_factory(true, move |_| Ok(outer.clone()))
        .add_http_message_handler_factory(|_| Ok(Trace("t")));
    services.add_http_client_named("b").remove_all_loggers().add_default_logger();
    let (_provider, factory) = build(&services);
    let client = factory.create_client("a")?;
    client.get_async("x").await?;
    assert_eq!(lines.take(), ["outer start []", "inner start [t]", "inner stop [t] 202", "outer stop [] 202"]);
    assert!(client.get_async("fail").await.is_err());
    assert_eq!(lines.take()[2..], ["inner failed no route", "outer failed no route"]);
    assert!(default_lines.take().is_empty());
    factory.create_client("b")?.get_async("x").await?;
    assert!(!default_lines.take().is_empty());
    Ok(())
}

/// A logger provider that sends its entries with a client of the factory.
#[tokio::test]
async fn logger_providers_may_use_the_factory() -> Result<()> {
    struct Shipping(Arc<dyn IHttpClientFactory>);
    impl ILoggerProvider for Shipping {
        fn create_logger(&self, _: &str) -> Arc<dyn ILogger> {
            let _ = &self.0;
            NullLogger::instance()
        }
    }
    let mut services = services();
    services.add_singleton_factory::<dyn ILoggerProvider, _>(|services| {
        Ok(Arc::new(Shipping(services.get_required_service()?)))
    });
    let (provider, factory) = build(&services);
    provider.get_required_service::<dyn ILoggerFactory>()?;
    factory.create_client("a")?.get_async("x").await?;
    Ok(())
}

#[tokio::test]
async fn the_default_pipeline_sends_over_the_network() -> Result<()> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let connections = Arc::new(AtomicU32::new(0));
    let count = connections.clone();
    tokio::spawn(async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            count.fetch_add(1, Ordering::Relaxed);
            tokio::spawn(async move {
                let mut buffer = [0; 4096];
                while stream.read(&mut buffer).await.is_ok_and(|n| n > 0) {
                    stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nhi").await.unwrap();
                }
            });
        }
    });
    let mut services = ServiceCollection::new();
    services.add_http_client_named("net").use_sockets_http_handler(|handler| {
        handler.set_use_proxy(false);
        Ok(())
    });
    let (_provider, factory) = build(&services);
    for _ in 0..3 {
        let client = factory.create_client("net")?;
        assert_eq!(client.get_string_async(format!("http://{address}/").as_str()).await?, "hi");
    }
    assert_eq!(connections.load(Ordering::Relaxed), 1, "clients share the pool");
    Ok(())
}
