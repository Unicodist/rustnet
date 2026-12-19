//! A worker service: the `dotnet new worker` template, in Rust.
//!
//! ```csharp
//! var builder = Host.CreateApplicationBuilder(args);
//! builder.Services.AddSingleton<IClock, SystemClock>();
//! builder.Services.AddHostedService<Worker>();
//! var host = builder.Build();
//! host.Run();
//! ```
//!
//! Run with `cargo run --example worker_service --features hosting`, then
//! press Ctrl+C for a graceful shutdown. Pass `-- --environment Development`
//! to turn on the service provider's build-time validation.

use rustnet::microsoft::extensions::dependency_injection::Injectable;
use rustnet::microsoft::extensions::hosting::*;
use rustnet::microsoft::extensions::logging::*;
use rustnet::microsoft::extensions::options::OptionsServiceCollectionExtensions;
use rustnet::prelude::*;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

trait IClock: Send + Sync {
    fn unix_seconds(&self) -> u64;
}

#[derive(Injectable)]
#[injectable(implements(dyn IClock))]
struct SystemClock;

impl IClock for SystemClock {
    fn unix_seconds(&self) -> u64 {
        SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
    }
}

/// `class Worker : BackgroundService`
#[derive(Injectable)]
struct Worker {
    logger: Logger<Worker>,
    clock: Arc<dyn IClock>,
    environment: Arc<dyn IHostEnvironment>,
    #[inject(default)]
    base: BackgroundServiceBase,
}

impl BackgroundService for Worker {
    fn base(&self) -> &BackgroundServiceBase {
        &self.base
    }

    /// `protected override async Task ExecuteAsync(CancellationToken stoppingToken)`
    async fn execute_async(self: Arc<Self>, stopping_token: CancellationToken) -> Result<()> {
        log_information!(self.logger, "Worker started in {Environment}.", self.environment.environment_name());
        let mut timer = PeriodicTimer::new(Duration::from_secs(1))?;
        // The token cancels the wait, so shutdown never waits for a tick.
        while timer.wait_for_next_tick_async_with_token(&stopping_token).await.unwrap_or(false) {
            log_information!(self.logger, "Worker running at: {Time}", self.clock.unix_seconds());
        }
        log_information!(self.logger, "Worker stopping.");
        Ok(())
    }
}

fn main() -> Result<()> {
    let mut builder = Host::create_application_builder_with_args(std::env::args().skip(1));
    builder
        .services
        .add_singleton::<dyn IClock, SystemClock>()
        .add_hosted_service::<Worker>()
        .configure::<HostOptions>(|options| options.shutdown_timeout = TimeSpan::from(Duration::from_secs(5)));
    let host = builder.build()?;

    // `lifetime.ApplicationStopped.Register(...)`: the registration lasts as
    // long as the returned guard.
    let lifetime = host.services().get_required_service::<dyn IHostApplicationLifetime>()?;
    let _stopped = lifetime.application_stopped().register(|| println!("info: Application stopped."));

    host.run()
}
