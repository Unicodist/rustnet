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
