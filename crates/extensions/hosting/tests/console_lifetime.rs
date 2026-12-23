//! The default console lifetime. A separate test binary, because the signal
//! handlers it installs are process-wide.

use rustnet_extensions_hosting::*;
use rustnet_system::Result;

#[tokio::test(flavor = "multi_thread")]
async fn console_lifetime_is_the_default_and_stops_cleanly() -> Result<()> {
    let host = Host::create_empty_application_builder(Default::default()).build()?;
    host.start_async(Default::default()).await?;
    host.stop_async(Default::default()).await?;
    Ok(())
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn sigterm_requests_a_graceful_shutdown() -> Result<()> {
    let host = Host::create_empty_application_builder(Default::default()).build()?;
    let lifetime = host.services().get_required_service::<dyn IHostApplicationLifetime>()?;
    let run = tokio::spawn(host.run_async());
    // `run_async` returns from start once the handlers are registered; wait for it.
    lifetime.application_started().when_canceled().await;

    let status = std::process::Command::new("kill")
        .args(["-TERM", &std::process::id().to_string()])
        .status()
        .expect("kill is available on unix");
    assert!(status.success());

    tokio::time::timeout(std::time::Duration::from_secs(10), run)
        .await
        .expect("SIGTERM must stop the host")
        .unwrap()?;
    assert!(lifetime.application_stopped().is_cancellation_requested());
    Ok(())
}

/// Listening for signals needs Tokio's I/O driver on Unix. Without it the host
/// must fail to start, not hang.
#[cfg(unix)]
#[test]
fn starting_without_the_io_driver_is_an_error() {
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_time().build().unwrap();
    let error = runtime.block_on(async {
        let host = Host::create_empty_application_builder(Default::default()).build().unwrap();
        let start = host.start_async(Default::default());
        tokio::time::timeout(std::time::Duration::from_secs(10), start).await.expect("must not hang").unwrap_err()
    });
    assert!(error.message().contains("with the I/O driver enabled"), "{}", error.message());
}

/// What happens to the process's signals once hosts have stopped. Each
/// scenario runs in a child process (this test binary again), because the
/// expected outcome is that the signal kills it.
#[cfg(unix)]
mod after_the_host {
    use super::*;
    use std::os::unix::process::ExitStatusExt;
    use std::process::{Command, ExitStatus};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::Duration;
    use tokio::signal::unix::{SignalKind, signal};

    const SCENARIO: &str = "RUSTNET_CONSOLE_LIFETIME_SCENARIO";
    const SIGINT: i32 = 2;
    const SIGQUIT: i32 = 3;
    const SIGTERM: i32 = 15;
    const WAIT: Duration = Duration::from_secs(10);

    fn run_child(scenario: &str) -> ExitStatus {
        Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "after_the_host::child", "--ignored", "--test-threads=1"])
            .env(SCENARIO, scenario)
            .status()
            .unwrap()
    }

    fn raise(signal: i32) {
        let status =
            Command::new("kill").args([format!("-{signal}"), std::process::id().to_string()]).status().unwrap();
        assert!(status.success());
    }

    /// Raises a signal that should kill this process.
    async fn die_by(signal: i32) -> ! {
        raise(signal);
        tokio::time::sleep(WAIT).await;
        panic!("signal {signal} was ignored");
    }

    async fn started_host() -> Result<Host> {
        let host = Host::create_empty_application_builder(Default::default()).build()?;
        host.start_async(Default::default()).await?;
        Ok(host)
    }

    async fn stop(host: Host) -> Result<()> {
        host.stop_async(Default::default()).await
    }

    static CLEANED_UP: AtomicBool = AtomicBool::new(false);
    static RECEIVED: AtomicUsize = AtomicUsize::new(0);

    struct RaisesOnDrop;

    impl Drop for RaisesOnDrop {
        fn drop(&mut self) {
            raise(SIGTERM);
            std::thread::sleep(Duration::from_millis(100));
            CLEANED_UP.store(true, Ordering::Relaxed);
        }
    }

    extern "C" fn on_sigterm(_: i32) {
        RECEIVED.fetch_add(1, Ordering::Relaxed);
    }

    static CHAINED: AtomicUsize = AtomicUsize::new(0);

    /// Calls the handler it was installed over.
    extern "C" fn chaining(signal: i32, info: *mut libc::siginfo_t, context: *mut libc::c_void) {
        RECEIVED.fetch_add(1, Ordering::Relaxed);
        // SAFETY: a handler that was installed with SA_SIGINFO.
        let previous: extern "C" fn(i32, *mut libc::siginfo_t, *mut libc::c_void) =
            unsafe { std::mem::transmute(CHAINED.load(Ordering::Relaxed)) };
        previous(signal, info, context);
    }

    /// The handler can run on any thread, a moment after `kill` has returned.
    async fn wait_for_received(count: usize) {
        for _ in 0..1000 {
            if RECEIVED.load(Ordering::Relaxed) >= count {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(RECEIVED.load(Ordering::Relaxed), count);
    }

    /// Sets the SIGTERM handler the plain way, and returns the one before.
    fn set_handler(handler: libc::sighandler_t) -> libc::sighandler_t {
        // SAFETY: `on_sigterm` only uses an atomic; any other handler here is
        // one that was installed before, with SA_SIGINFO.
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = handler;
            action.sa_flags = libc::SA_SIGINFO;
            let mut old: libc::sigaction = std::mem::zeroed();
            assert_eq!(libc::sigaction(SIGTERM, &action, &mut old), 0);
            old.sa_sigaction
        }
    }

    async fn wait_for_shutdown_request(host: &Host) -> Result<()> {
        let lifetime = host.services().get_required_service::<dyn IHostApplicationLifetime>()?;
        tokio::time::timeout(WAIT, lifetime.application_stopping().when_canceled())
            .await
            .expect("the signal must request a shutdown");
        Ok(())
    }

    /// Not a test of its own: the body of the child processes.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "run by the other tests in a child process"]
    async fn child() -> Result<()> {
        let Ok(scenario) = std::env::var(SCENARIO) else { return Ok(()) };
        match scenario.as_str() {
            "stopped" => {
                stop(started_host().await?).await?;
                die_by(SIGTERM).await
            }
            "stopped-sigint" => {
                stop(started_host().await?).await?;
                die_by(SIGINT).await
            }
            "stopped-sigquit" => {
                stop(started_host().await?).await?;
                die_by(SIGQUIT).await
            }
            "dropped" => {
                drop(started_host().await?);
                die_by(SIGTERM).await
            }
            "restarted" => {
                for _ in 0..3 {
                    let host = started_host().await?;
                    raise(SIGTERM);
                    wait_for_shutdown_request(&host).await?;
                    stop(host).await?;
                }
                die_by(SIGTERM).await
            }
            "two-hosts" => {
                let (first, second) = (started_host().await?, started_host().await?);
                stop(first).await?;
                raise(SIGTERM);
                wait_for_shutdown_request(&second).await?;
                stop(second).await?;
                die_by(SIGTERM).await
            }
            // The application's own handlers, installed before or while the
            // host runs, see the signal with the host and keep working after it.
            "own-handler-before" | "own-handler-during" => {
                let early = (scenario == "own-handler-before").then(|| signal(SignalKind::terminate()).unwrap());
                let host = started_host().await?;
                let mut own = early.unwrap_or_else(|| signal(SignalKind::terminate()).unwrap());
                raise(SIGTERM);
                wait_for_shutdown_request(&host).await?;
                tokio::time::timeout(WAIT, own.recv()).await.expect("the application's handler must run");
                stop(host).await?;
                raise(SIGTERM);
                tokio::time::timeout(WAIT, own.recv()).await.expect("the application's handler must still run");

                let host = started_host().await?;
                raise(SIGTERM);
                wait_for_shutdown_request(&host).await?;
                stop(host).await
            }
            // A second signal while the host's singletons clean up.
            "cleaning-up" => {
                let mut builder = Host::create_empty_application_builder(Default::default());
                builder.services.add_singleton_instance(std::sync::Arc::new(RaisesOnDrop));
                let host = builder.build()?;
                host.services().get_required_service::<RaisesOnDrop>()?;
                host.start_async(Default::default()).await?;
                stop(host).await?;
                assert!(CLEANED_UP.load(Ordering::Relaxed));
                die_by(SIGTERM).await
            }
            // References that outlive the host do not keep its handlers.
            "leaked-services" => {
                let host = started_host().await?;
                let (_scope, _lifetime) =
                    (host.services().create_scope(), host.services().get_required_service::<dyn IHostLifetime>()?);
                stop(host).await?;
                die_by(SIGTERM).await
            }
            // The application resets the signal while the host runs.
            "reset" => {
                for _ in 0..20 {
                    let host = started_host().await?;
                    raise(SIGTERM);
                    wait_for_shutdown_request(&host).await?;
                    set_handler(libc::SIG_DFL);
                    stop(host).await?;
                }
                die_by(SIGTERM).await
            }
            // A handler that calls the host's was suspended when that host
            // stopped, and is back when the next one starts.
            "suspended" => {
                let first = started_host().await?;
                CHAINED.store(set_handler(chaining as extern "C" fn(_, _, _) as libc::sighandler_t), Ordering::Relaxed);
                set_handler(CHAINED.load(Ordering::Relaxed));
                stop(first).await?;
                set_handler(chaining as extern "C" fn(_, _, _) as libc::sighandler_t);
                for received in 1..=20 {
                    let host = started_host().await?;
                    raise(SIGTERM);
                    wait_for_shutdown_request(&host).await?;
                    wait_for_received(received).await;
                    stop(host).await?;
                }
                Ok(())
            }
            // Something else handles the signal while the host stops, and
            // then puts the handler of the stopped host back.
            "restored-late" => {
                let host = started_host().await?;
                let saved = set_handler(on_sigterm as extern "C" fn(i32) as libc::sighandler_t);
                stop(host).await?;
                raise(SIGTERM);
                wait_for_received(1).await;
                set_handler(saved);
                die_by(SIGTERM).await
            }
            // A handler installed over the first host's does not call it.
            "not-chaining" => {
                let first = started_host().await?;
                set_handler(on_sigterm as extern "C" fn(i32) as libc::sighandler_t);
                stop(first).await?;
                for received in 1..=20 {
                    let host = started_host().await?;
                    raise(SIGTERM);
                    wait_for_shutdown_request(&host).await?;
                    wait_for_received(received).await;
                    stop(host).await?;
                }
                Ok(())
            }
            other => panic!("unknown scenario {other}"),
        }
    }

    #[test]
    fn signals_kill_the_process_again() {
        assert_eq!(run_child("stopped").signal(), Some(SIGTERM));
        assert_eq!(run_child("stopped-sigint").signal(), Some(SIGINT));
        assert_eq!(run_child("stopped-sigquit").signal(), Some(SIGQUIT));
    }

    #[test]
    fn dropping_a_running_host_restores_the_signals() {
        assert_eq!(run_child("dropped").signal(), Some(SIGTERM));
    }

    #[test]
    fn a_later_host_handles_signals_again() {
        assert_eq!(run_child("restarted").signal(), Some(SIGTERM));
    }

    #[test]
    fn stopping_one_host_leaves_the_other_listening() {
        assert_eq!(run_child("two-hosts").signal(), Some(SIGTERM));
    }

    #[test]
    fn the_applications_own_handlers_keep_working() {
        assert!(run_child("own-handler-before").success());
        assert!(run_child("own-handler-during").success());
    }

    #[test]
    fn a_second_signal_does_not_interrupt_the_clean_up() {
        assert_eq!(run_child("cleaning-up").signal(), Some(SIGTERM));
    }

    #[test]
    fn a_handler_put_back_after_the_host_does_not_swallow_the_signal() {
        assert_eq!(run_child("restored-late").signal(), Some(SIGTERM));
    }

    #[test]
    fn a_later_host_does_not_rely_on_other_handlers() {
        assert!(run_child("not-chaining").success());
    }

    #[test]
    fn references_to_the_services_do_not_keep_the_handlers() {
        assert_eq!(run_child("leaked-services").signal(), Some(SIGTERM));
    }

    #[test]
    fn the_application_can_reset_the_signals_for_every_host() {
        assert_eq!(run_child("reset").signal(), Some(SIGTERM));
    }

    #[test]
    fn handlers_that_call_each_other_do_not_loop() {
        assert!(run_child("suspended").success());
    }
}
