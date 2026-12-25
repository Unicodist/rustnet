//! Runs a real application with real windows. It needs a display: on a Linux
//! server, run the tests with `xvfb-run -a`. Without one, it only checks that
//! the error says so.

use rustnet_desktop::*;
use rustnet_system::{Exception, Result};
use rustnet_threading::{CancellationToken, Task};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Serialize, Deserialize)]
struct Order {
    item_count: u32,
}

#[derive(Serialize)]
struct Answer {
    item_count: u32,
    same_scope: bool,
}

#[derive(Deserialize)]
struct Report {
    failures: Vec<String>,
    time: f64,
}

#[derive(Default)]
struct Scoped(AtomicU32);

/// Records that the host started and stopped it.
#[derive(Default)]
struct Service {
    started: AtomicBool,
    stopped: AtomicBool,
}

impl IHostedService for Service {
    fn start_async(self: Arc<Self>, _: CancellationToken) -> HostingFuture<'static> {
        self.started.store(true, Ordering::SeqCst);
        Box::pin(async { Ok(()) })
    }

    fn stop_async(self: Arc<Self>, _: CancellationToken) -> HostingFuture<'static> {
        self.stopped.store(true, Ordering::SeqCst);
        Box::pin(async { Ok(()) })
    }
}

fn main() {
    // `cargo test -- --list` and the like.
    if std::env::args().any(|argument| argument == "--list") {
        return;
    }
    let display = |name| std::env::var_os(name).is_some_and(|value| !value.is_empty());
    if cfg!(target_os = "linux") && !display("DISPLAY") && !display("WAYLAND_DISPLAY") {
        let error = DesktopApplication::create_builder().build().unwrap().run().unwrap_err();
        assert!(error.message().contains("can't open windows"), "{error}");
        println!("There is no display, so the windows are not tested.");
        return;
    }
    // A web view that hangs must not hold up the test run.
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(120));
        eprintln!("The window test took too long.");
        std::process::exit(1);
    });
    windows().unwrap();
    println!("window test passed");
}

fn windows() -> Result<()> {
    let data = tempfile::tempdir()?;
    let folder = data.path().to_owned();
    let service = Arc::new(Service::default());
    let mut builder = DesktopApplication::create_builder();
    let hosted = service.clone();
    builder.services.add_hosted_service_factory::<Service, _>(move |_| Ok(hosted.clone()));
    builder.services.add_scoped_factory::<Scoped, _>(|_| Ok(Arc::new(Scoped::default())));
    builder.services.configure::<DesktopOptions>(move |options| options.user_data_folder = Some(folder.clone()));
    builder.use_content(embedded_content!("tests/wwwroot": "index.html", "test.js", "data/a b.json"));
    let app = builder.build()?;

    app.handle("greet", |_event, name: String| async move { Ok(format!("Hello, {name}!")) })?;
    app.handle("add", |_event, (a, b): (i32, i32)| async move { Ok(a + b) })?;
    app.handle("nothing", |_event, ()| async { Ok(()) })?;
    app.handle("order", |event, order: Order| async move {
        event.get_required_service::<Scoped>()?.0.store(7, Ordering::SeqCst);
        let same_scope = event.get_required_service::<Scoped>()?.0.load(Ordering::SeqCst) == 7;
        Ok(Answer { item_count: order.item_count + 1, same_scope })
    })?;
    app.handle_bytes("reverse", |_event, mut bytes| async move {
        bytes.reverse();
        Ok(bytes)
    })?;
    app.handle("fail", |_event, ()| async { Err::<(), _>(Exception::invalid_operation("It failed.")) })?;
    app.handle("panic", |_event, ()| async {
        if true {
            panic!("on purpose");
        }
        Ok(())
    })?;
    app.handle("send-events", |event, ()| async move {
        #[derive(Serialize)]
        struct Tick {
            n: u32,
        }
        for n in 0..100 {
            event.window().send("tick", &Tick { n })?;
        }
        event.window().send("last", &serde_json::json!({ "__proto__x": 1, "text": "</script>\u{2028}'\"\\" }))
    })?;
    assert!(app.handle("add", |_event, ()| async { Ok(()) }).is_err());

    let report = Arc::new(Mutex::new(None));
    let window = app.create_window(BrowserWindowOptions { title: "Test".into(), ..Default::default() })?;
    let manager = app.services().get_required_service::<dyn IWindowManager>()?;
    let (reported, windows) = (report.clone(), manager.clone());
    app.handle("done", move |event, report: Report| {
        let (reported, windows) = (reported.clone(), windows.clone());
        async move {
            *reported.lock().unwrap() = Some(report);
            // Once this call has its answer.
            drop(Task::run(async move {
                let result = second_window(&*windows, event.window()).await;
                if let Err(exception) = &result {
                    eprintln!("{exception}");
                    std::process::exit(1);
                }
                result
            }));
            Ok(())
        }
    })?;

    let started = service.clone();
    let running = window.closed();
    app.run()?;

    assert!(started.started.load(Ordering::SeqCst) && service.stopped.load(Ordering::SeqCst));
    assert!(running.is_cancellation_requested());
    assert!(manager.get_all_windows().is_empty());
    assert!(manager.create_window(BrowserWindowOptions::default()).is_err());
    let report = report.lock().unwrap().take().expect("the page reports");
    assert!(report.failures.is_empty(), "{:#?}", report.failures);
    println!("a call takes {:.3} ms", report.time);
    Ok(())
}

/// Windows that open while the application runs, and what handles do.
async fn second_window(windows: &dyn IWindowManager, first: &BrowserWindow) -> Result<()> {
    let title: String = first.execute_javascript("document.title").await?;
    assert_eq!(title, "test");
    assert_eq!(first.execute_javascript::<Option<i32>>("throw new Error('x')").await?, None);

    let options = BrowserWindowOptions { show: false, url: "/data/a%20b.json".into(), ..Default::default() };
    let second = windows.create_window(options)?;
    assert_eq!(windows.get_all_windows().len(), 2);
    // Waits for the page.
    let path: String = second.execute_javascript("location.pathname").await?;
    assert_eq!(path, "/data/a%20b.json");
    assert!(second.load_url("https://example.com/").is_err());
    second.load_url("/index.html?second#x")?;
    assert_eq!(second.execute_javascript::<String>("location.search").await?, "?second");
    // The old page must not answer for the new one, and going to another place
    // in the page must not wait for a load.
    second.load_url("/data/a b.json")?;
    assert_eq!(second.execute_javascript::<String>("location.pathname").await?, "/data/a%20b.json");
    second.load_url("/data/a b.json#x")?;
    assert_eq!(second.execute_javascript::<i32>("1").await?, 1);
    // Pages can change their own URL, and then only the fragment changes.
    second.execute_javascript::<Option<i32>>("history.pushState(null, '', '/pushed'); null").await?;
    second.load_url("/pushed#/a[1]")?;
    assert_eq!(second.execute_javascript::<String>("location.pathname").await?, "/pushed");
    second.load_url("/data/a b.json")?;
    second.load_url("/index.html?second")?;
    second.load_url("/data/a b.json")?;
    assert_eq!(second.execute_javascript::<String>("location.pathname").await?, "/data/a%20b.json");
    second.reload();
    assert_eq!(second.execute_javascript::<i32>("2").await?, 2);
    let hurried = windows.create_window(BrowserWindowOptions { show: false, ..Default::default() })?;
    hurried.load_url("/data/a%20b.json")?;
    assert_eq!(hurried.execute_javascript::<String>("location.pathname").await?, "/data/a%20b.json");
    // A page that closes its window.
    drop(hurried.execute_javascript::<Option<i32>>("window.close()").await);
    hurried.closed().when_canceled().await;
    second.set_title("Second");
    second.set_size(300.0, 200.0)?;
    second.show();
    windows.broadcast("news", &1)?;
    second.close();
    second.closed().when_canceled().await;
    assert!(second.execute_javascript::<i32>("1").await.is_err());
    second.set_title("does nothing");
    assert_eq!(windows.get_all_windows(), vec![first.clone()]);
    // The last one: the application ends.
    first.close();
    Ok(())
}
