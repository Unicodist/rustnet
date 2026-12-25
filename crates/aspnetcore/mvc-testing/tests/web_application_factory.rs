//! `WebApplicationFactory`. What it does was compared with ASP.NET Core 10.

use rustnet_aspnetcore::*;
use rustnet_aspnetcore_mvc_testing::handlers::{CookieContainerHandler, RedirectHandler};
use rustnet_aspnetcore_mvc_testing::*;
use rustnet_net_http::{CookieContainer, DelegatingHandler, HttpMethod, HttpRequestMessage, StringContent};
use rustnet_system::{Exception, ExceptionKind, Result};
use rustnet_uri::Uri;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

trait IGreeter: Send + Sync {
    fn greet(&self) -> String;
}

struct Greeter(&'static str);

impl IGreeter for Greeter {
    fn greet(&self) -> String {
        self.0.to_owned()
    }
}

/// The application's `main`, up to `run`.
fn application() -> Result<WebApplication> {
    let mut builder = WebApplication::create_builder_with_args(std::env::args().skip(1));
    builder.logging().clear_providers();
    let early = builder.configuration.get("Shop:Name").unwrap_or_else(|| "none".into());
    builder.services.add_singleton_factory::<dyn IGreeter, _>(|_| Ok(Arc::new(Greeter("app"))));
    let app = builder.build()?;
    app.map_get("/", || "Hello World!");
    app.map_get("/environment", |environment: Arc<dyn IHostEnvironment>| async move {
        environment.environment_name().to_owned()
    });
    app.map_get("/early", move || {
        let early = early.clone();
        async move { early }
    });
    app.map_get("/greeting", |greeter: Arc<dyn IGreeter>| async move { greeter.greet() });
    app.map_get("/setting/{key}", |context: HttpContext, FromRoute(key): FromRoute<String>| async move {
        let configuration = context.request_services().get_required_service::<dyn IConfiguration>()?;
        Ok::<_, Exception>(configuration.get(&key).unwrap_or_else(|| "none".into()))
    });
    Ok(app)
}

fn main_() -> Result<()> {
    application()?.run()
}

async fn get(factory: &WebApplicationFactory, path: &str) -> String {
    factory.create_client().unwrap().get_string_async(path).await.unwrap()
}

#[tokio::test]
async fn starts_a_main_function() {
    let factory = WebApplicationFactory::new(main_);
    assert_eq!(get(&factory, "/").await, "Hello World!");
    assert_eq!(get(&factory, "/environment").await, "Development");
    let client = factory.create_client().unwrap();
    assert_eq!(client.base_address().unwrap().to_string(), "http://localhost/");
    assert_eq!(client.timeout().total_seconds(), 100.0);
    assert_eq!(factory.server().unwrap().base_address().to_string(), "http://localhost/");
    factory.dispose_async().await.unwrap();
}

#[tokio::test]
async fn starts_every_kind_of_entry_point() {
    #[tokio::main]
    async fn tokio_main() -> Result<()> {
        application()?.run_async().await
    }
    async fn asynchronous() -> std::result::Result<(), Box<dyn std::error::Error>> {
        tokio::task::yield_now().await;
        application()?.run_async().await?;
        Ok(())
    }
    fn nothing() {
        main_().unwrap();
    }
    fn exit_code() -> ExitCode {
        main_().map_or(ExitCode::FAILURE, |()| ExitCode::SUCCESS)
    }
    async fn built() -> Result<WebApplication> {
        application()
    }
    let factories = [
        WebApplicationFactory::new(tokio_main),
        WebApplicationFactory::new(asynchronous),
        WebApplicationFactory::new(nothing),
        WebApplicationFactory::new(exit_code),
        WebApplicationFactory::new(application),
        WebApplicationFactory::new(built),
        WebApplicationFactory::new(|| application().unwrap()),
    ];
    for factory in factories {
        assert_eq!(get(&factory, "/").await, "Hello World!");
        factory.dispose_async().await.unwrap();
    }
}

#[tokio::test]
async fn changes_the_application() {
    let factory = WebApplicationFactory::new(main_).with_web_host_builder(|builder| {
        builder
            .use_environment("Staging")
            .use_setting("Shop:Name", "books = good")
            .configure_app_configuration(|configuration| {
                configuration.add_in_memory_collection([("Late", "yes")]);
            })
            .configure_test_services(|services| {
                services.add_singleton_factory::<dyn IGreeter, _>(|_| Ok(Arc::new(Greeter("test"))));
            })
            .configure_logging(|logging| {
                logging.clear_providers();
            })
    });
    assert_eq!(get(&factory, "/environment").await, "Staging");
    // There from the start, as a command line argument.
    assert_eq!(get(&factory, "/early").await, "books = good");
    assert_eq!(get(&factory, "/setting/Late").await, "yes");
    assert_eq!(get(&factory, "/greeting").await, "test");
    assert_eq!(factory.services().unwrap().get_required_service::<dyn IGreeter>().unwrap().greet(), "test");

    // A factory made from it adds to that, for an application of its own.
    let derived = factory.with_web_host_builder(|builder| {
        builder.use_setting("Shop:Name", "music").configure_services(|services| {
            services.add_singleton_factory::<dyn IGreeter, _>(|_| Ok(Arc::new(Greeter("derived"))));
        })
    });
    assert_eq!(get(&derived, "/early").await, "music");
    assert_eq!(get(&derived, "/setting/Late").await, "yes");
    assert_eq!(get(&derived, "/greeting").await, "derived");
    assert_eq!(get(&factory, "/greeting").await, "test");
}

#[tokio::test]
async fn sets_the_content_root() {
    let directory = std::env::temp_dir().join(format!("rustnet-mvc-testing-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(directory.join("appsettings.json"), r#"{ "Shop": { "Name": "from file" } }"#).unwrap();
    let root = directory.clone();
    let factory =
        WebApplicationFactory::new(main_).with_web_host_builder(move |builder| builder.use_content_root(root));
    assert_eq!(get(&factory, "/early").await, "from file");
    drop(factory);
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn reports_why_an_application_does_not_start() {
    let error = |factory: WebApplicationFactory| factory.create_client().unwrap_err();

    let failure = error(WebApplicationFactory::new(|| Err::<(), _>(Exception::argument("port", "Bad port."))));
    assert!(failure.is(&ExceptionKind::ArgumentException), "{failure:?}");
    assert_eq!(error(WebApplicationFactory::new(|| Err::<(), _>("no database"))).message(), "no database");
    let failure = error(WebApplicationFactory::new(|| -> () { panic!("bang {}", 1) }));
    assert_eq!(failure.message(), "The entry point panicked: bang 1");
    let failure = error(WebApplicationFactory::new(|| ()));
    assert!(failure.message().contains("without ever building"), "{failure:?}");
    let failure = error(WebApplicationFactory::new(|| application().map(drop)));
    assert!(failure.message().contains("without running"), "{failure:?}");
    let failure = error(WebApplicationFactory::new(main_).with_web_host_builder(|builder| {
        builder.configure_application(|_| Err(Exception::invalid_operation("Not today.")))
    }));
    assert_eq!(failure.message(), "Not today.");
}

#[test]
fn a_failed_start_is_tried_again() {
    static STARTS: AtomicUsize = AtomicUsize::new(0);
    let factory = WebApplicationFactory::new(|| {
        if STARTS.fetch_add(1, Ordering::SeqCst) == 0 {
            return Err(Exception::new("Not yet."));
        }
        main_()
    });
    assert_eq!(factory.start_server().unwrap_err().message(), "Not yet.");
    factory.start_server().unwrap();
    factory.start_server().unwrap();
    assert_eq!(STARTS.load(Ordering::SeqCst), 2);
}

fn redirects() -> Result<()> {
    let mut builder = WebApplication::create_builder();
    builder.logging().clear_providers();
    let app = builder.build()?;
    app.map_methods("/redirect/{status}", ["GET", "POST", "PUT"], |context: HttpContext| async move {
        let status = context.request().route_value("status").unwrap_or_default().parse().unwrap_or(500);
        context.response().set_status_code(status)?;
        context.response().headers().set("Location", "../echo?q=1#part")?;
        context.response().headers().append("Set-Cookie", "seen=1; path=/")
    });
    app.map_get(
        "/loop/{n}",
        |FromRoute(n): FromRoute<u32>| async move { Results::redirect(format!("/loop/{}", n + 1)) },
    );
    app.map("/echo", |context: HttpContext| async move {
        let request = context.request();
        let header = |name: &str| request.headers().get_values(name).join("|");
        let body = request.read_body_as_string_async().await?;
        Ok::<_, Exception>(format!(
            "{} {} cookie=[{}] auth=[{}] x=[{}] length=[{}] body=[{body}]",
            request.method(),
            request.query_string(),
            header("Cookie"),
            header("Authorization"),
            header("X-Test"),
            header("Content-Length"),
        ))
    });
    app.map_get("/count", |context: HttpContext| async move {
        let count: u32 = context
            .request()
            .headers()
            .get("Cookie")
            .and_then(|cookie| cookie.strip_prefix("count=")?.parse().ok())
            .unwrap_or(0);
        context.response().headers().append("Set-Cookie", &format!("count={}; path=/", count + 1))?;
        Ok::<_, Exception>(count.to_string())
    });
    app.run()
}

#[tokio::test]
async fn clients_follow_redirects() {
    let factory = WebApplicationFactory::new(redirects);
    for (status, method, expected) in [
        (301, "POST", "GET ?q=1 cookie=[seen=1] auth=[] x=[1] length=[] body=[]"),
        (302, "PUT", "GET ?q=1 cookie=[seen=1] auth=[] x=[1] length=[] body=[]"),
        (303, "POST", "GET ?q=1 cookie=[seen=1] auth=[] x=[1] length=[] body=[]"),
        (307, "POST", "POST ?q=1 cookie=[seen=1] auth=[] x=[1] length=[4] body=[body]"),
        (308, "PUT", "PUT ?q=1 cookie=[seen=1] auth=[] x=[1] length=[4] body=[body]"),
    ] {
        let client = factory.create_client().unwrap();
        let mut request =
            HttpRequestMessage::with_uri(HttpMethod::new(method).unwrap(), format!("/redirect/{status}")).unwrap();
        request.headers.add("X-Test", "1").unwrap();
        request.headers.add("Authorization", "Bearer secret").unwrap();
        request.content = Some(StringContent::new("body").into());
        let mut response = client.send_async(request).await.unwrap();
        assert_eq!(response.content.read_as_string_async().await.unwrap(), expected, "{status}");
        let last = response.request_message.unwrap();
        assert!(last.request_uri.unwrap().to_string().starts_with("http://localhost/echo?q=1"));
    }

    // Others are not redirects.
    for status in [300, 304] {
        let response = factory.create_client().unwrap().get_async(format!("/redirect/{status}")).await.unwrap();
        assert_eq!(response.status_code.value(), status);
    }

    // The last response, once there were enough.
    let response = factory.create_client().unwrap().get_async("/loop/0").await.unwrap();
    assert_eq!(response.status_code.value(), 302);
    assert_eq!(response.headers.location().unwrap().to_string(), "/loop/8");

    let options = WebApplicationFactoryClientOptions { allow_auto_redirect: false, ..Default::default() };
    let response = factory.create_client_with_options(&options).unwrap().get_async("/loop/0").await.unwrap();
    assert_eq!(response.headers.location().unwrap().to_string(), "/loop/1");
}

#[tokio::test]
async fn clients_keep_cookies() {
    let mut factory = WebApplicationFactory::new(redirects);
    let (first, second) = (factory.create_client().unwrap(), factory.create_client().unwrap());
    for expected in ["0", "1", "2"] {
        assert_eq!(first.get_string_async("/count").await.unwrap(), expected);
    }
    assert_eq!(second.get_string_async("/count").await.unwrap(), "0");

    factory.client_options.handle_cookies = false;
    let without = factory.create_client().unwrap();
    for _ in 0..2 {
        assert_eq!(without.get_string_async("/count").await.unwrap(), "0");
    }

    // A container of the test's own, with a cookie next to one in the request.
    let container = Arc::new(CookieContainer::new());
    container.set_cookies(&Uri::new("http://localhost/").unwrap(), "count=41").unwrap();
    let handlers: [Arc<dyn DelegatingHandler>; 2] =
        [Arc::new(RedirectHandler::new()), Arc::new(CookieContainerHandler::with_container(container.clone()))];
    let client = factory.create_default_client(handlers).unwrap();
    assert_eq!(client.get_string_async("/count").await.unwrap(), "41");
    assert_eq!(container.get_cookie_header(&Uri::new("http://localhost/").unwrap()).unwrap(), "count=42");
}

#[tokio::test]
async fn clients_have_the_base_address_of_the_options() {
    let factory = WebApplicationFactory::new(|| {
        let app = application()?;
        app.map_get("/url", |context: HttpContext| async move {
            format!("{}://{}", context.request().scheme(), context.request().host())
        });
        app.run()
    });
    let options = WebApplicationFactoryClientOptions {
        base_address: Uri::new("https://shop.example/").unwrap(),
        ..Default::default()
    };
    let client = factory.create_client_with_options(&options).unwrap();
    assert_eq!(client.get_string_async("/url").await.unwrap(), "https://shop.example");
}

#[tokio::test]
async fn runs_on_kestrel() {
    let factory = WebApplicationFactory::new(main_).use_kestrel();
    factory.start_server_async().await.unwrap();
    let address = factory.base_address().unwrap();
    assert!(address.to_string().starts_with("http://127.0.0.1:"), "{address}");
    assert_eq!(get(&factory, "/").await, "Hello World!");
    // A real port, which any client reaches.
    let endpoint = format!("127.0.0.1:{}", address.port().unwrap());
    assert!(tokio::net::TcpStream::connect(&endpoint).await.is_ok());
    assert_eq!(factory.server().unwrap_err().kind(), &ExceptionKind::NotSupportedException);
    factory.dispose_async().await.unwrap();
    assert!(tokio::net::TcpStream::connect(&endpoint).await.is_err());
}

/// Like `IClassFixture<WebApplicationFactory<Program>>`.
static SHARED: LazyLock<WebApplicationFactory> = LazyLock::new(|| WebApplicationFactory::new(main_));

#[test]
fn is_shared_between_runtimes() {
    // Each like a `#[tokio::test]`, whose runtime ends with it.
    let tests: Vec<_> = (0..8)
        .map(|_| {
            std::thread::spawn(|| {
                let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
                assert_eq!(runtime.block_on(get(&SHARED, "/")), "Hello World!");
            })
        })
        .collect();
    tests.into_iter().for_each(|test| test.join().unwrap());
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    assert_eq!(runtime.block_on(get(&SHARED, "/")), "Hello World!");
}

#[test]
fn dropping_a_factory_ends_the_entry_point() {
    static ENDED: AtomicBool = AtomicBool::new(false);
    struct Slow;
    impl Drop for Slow {
        fn drop(&mut self) {
            std::thread::sleep(Duration::from_millis(30));
            RELEASED.store(true, Ordering::SeqCst);
        }
    }
    static RELEASED: AtomicBool = AtomicBool::new(false);
    let factory = WebApplicationFactory::new(|| {
        let mut builder = WebApplication::create_builder();
        builder.logging().clear_providers();
        builder.services.add_singleton_factory::<Slow, _>(|_| Ok(Arc::new(Slow)));
        let result = builder.build()?.run();
        ENDED.store(true, Ordering::SeqCst);
        result
    });
    factory.services().unwrap().get_required_service::<Slow>().unwrap();
    assert!(!ENDED.load(Ordering::SeqCst));
    drop(factory);
    assert!(ENDED.load(Ordering::SeqCst) && RELEASED.load(Ordering::SeqCst));

    // One that never started has nothing to end.
    drop(WebApplicationFactory::new(main_));
}

#[tokio::test]
async fn disposing_reports_how_the_entry_point_ended() {
    let factory = WebApplicationFactory::new(|| {
        main_()?;
        Err::<(), _>(Exception::new("Could not save."))
    });
    factory.start_server_async().await.unwrap();
    assert_eq!(factory.dispose_async().await.unwrap_err().message(), "Could not save.");
}

#[tokio::test]
async fn an_application_that_stops_itself() {
    let factory = WebApplicationFactory::new(main_);
    let client = factory.create_client().unwrap();
    factory.services().unwrap().get_required_service::<dyn IHostApplicationLifetime>().unwrap().stop_application();
    let stopped = async {
        while client.get_async("/").await.is_ok() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(20), stopped).await.unwrap();
    factory.dispose_async().await.unwrap();
}

#[test]
fn stops_an_application_whose_entry_point_waits_for_something_else() {
    static STOPPED: AtomicBool = AtomicBool::new(false);
    let factory = WebApplicationFactory::new(async || {
        let app = application()?;
        app.start_async().await?;
        let lifetime = app.lifetime().clone();
        let registration = lifetime.application_stopped().register(|| STOPPED.store(true, Ordering::SeqCst));
        std::future::pending::<()>().await; // such as Ctrl+C
        drop(registration);
        app.stop_async().await
    });
    factory.start_server().unwrap();
    let started = std::time::Instant::now();
    drop(factory);
    assert!(STOPPED.load(Ordering::SeqCst));
    assert!(started.elapsed() < Duration::from_secs(20));
}

#[tokio::test]
async fn arguments_of_the_application_do_not_hide_the_settings() {
    for args in [vec!["--verbose"], vec!["--Shop:Name", "app"], vec!["run", "/x"]] {
        let factory = WebApplicationFactory::new(move || {
            let mut builder = WebApplication::create_builder_with_args(args.clone());
            builder.logging().clear_providers();
            let app = builder.build()?;
            let environment = app.environment().environment_name().to_owned();
            app.map_get("/", move || {
                let environment = environment.clone();
                async move { environment }
            });
            app.run()
        });
        assert_eq!(get(&factory, "/").await, "Development");
    }
}

/// Runs itself in another process, which Ctrl+C must end.
#[cfg(unix)]
#[test]
fn ctrl_c_ends_the_test_runner() {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};

    const VARIABLE: &str = "RUSTNET_TEST_CTRL_C";
    if let Ok(server) = std::env::var(VARIABLE) {
        let factory = WebApplicationFactory::new(main_);
        let factory = if server == "kestrel" { factory.use_kestrel() } else { factory };
        factory.start_server().unwrap();
        println!("\nready");
        std::thread::sleep(Duration::from_secs(60));
        return;
    }
    for server in ["test", "kestrel"] {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "ctrl_c_ends_the_test_runner", "--nocapture"])
            .env(VARIABLE, server)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        assert!(lines.any(|line| line.unwrap() == "ready"));
        assert!(Command::new("kill").args(["-INT", &child.id().to_string()]).status().unwrap().success());
        let started = std::time::Instant::now();
        while child.try_wait().unwrap().is_none() {
            if started.elapsed() > Duration::from_secs(20) {
                child.kill().unwrap();
                panic!("Ctrl+C didn't end the process ({server})");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
