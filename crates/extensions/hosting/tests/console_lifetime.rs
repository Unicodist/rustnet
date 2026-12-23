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
                let host = started_host().await?;
                host.stop_async(Default::default()).await?;
                die_by(SIGTERM).await
            }
            "stopped-sigint" => {
                let host = started_host().await?;
                host.stop_async(Default::default()).await?;
                die_by(SIGINT).await
            }
            "stopped-sigquit" => {
                let host = started_host().await?;
                host.stop_async(Default::default()).await?;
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
                    host.stop_async(Default::default()).await?;
                }
                die_by(SIGTERM).await
            }
            "two-hosts" => {
                let (first, second) = (started_host().await?, started_host().await?);
                first.stop_async(Default::default()).await?;
                raise(SIGTERM);
                wait_for_shutdown_request(&second).await?;
                second.stop_async(Default::default()).await?;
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
                host.stop_async(Default::default()).await?;
                raise(SIGTERM);
                tokio::time::timeout(WAIT, own.recv()).await.expect("the application's handler must still run");

                let host = started_host().await?;
                raise(SIGTERM);
                wait_for_shutdown_request(&host).await?;
                host.stop_async(Default::default()).await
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
}
