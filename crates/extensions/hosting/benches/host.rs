//! The host's own overhead: building a host, and a full start/stop cycle
//! with plain hosted services and with background services.
//!
//! Run with `cargo bench -p rustnet-extensions-hosting`.

use criterion::{Criterion, criterion_group, criterion_main};
use rustnet_extensions_hosting::*;
use rustnet_system::Result;
use rustnet_threading::CancellationToken;
use std::hint::black_box;
use std::sync::Arc;

struct NoopLifetime;

impl IHostLifetime for NoopLifetime {
    fn wait_for_start_async(self: Arc<Self>, _: CancellationToken) -> HostingFuture<'static> {
        Box::pin(async { Ok(()) })
    }
    fn stop_async(self: Arc<Self>, _: CancellationToken) -> HostingFuture<'static> {
        Box::pin(async { Ok(()) })
    }
}

#[derive(Injectable)]
struct Noop;

impl IHostedService for Noop {
    fn start_async(self: Arc<Self>, _: CancellationToken) -> HostingFuture<'static> {
        Box::pin(async { Ok(()) })
    }
    fn stop_async(self: Arc<Self>, _: CancellationToken) -> HostingFuture<'static> {
        Box::pin(async { Ok(()) })
    }
}

#[derive(Injectable)]
struct Worker {
    #[inject(default)]
    base: BackgroundServiceBase,
}

impl BackgroundService for Worker {
    fn base(&self) -> &BackgroundServiceBase {
        &self.base
    }
    async fn execute_async(self: Arc<Self>, stopping_token: CancellationToken) -> Result<()> {
        stopping_token.when_canceled().await;
        Ok(())
    }
}

fn build(hosted: usize, background: bool) -> Host {
    let mut builder = Host::create_empty_application_builder(Default::default());
    builder.services.add_singleton_factory::<dyn IHostLifetime, _>(|_| Ok(Arc::new(NoopLifetime)));
    for _ in 0..hosted {
        if background {
            builder
                .services
                .add_hosted_service_factory(|_| Ok(Arc::new(Worker { base: BackgroundServiceBase::new() })));
        } else {
            builder.services.add_hosted_service_factory(|_| Ok(Arc::new(Noop)));
        }
    }
    builder.build().unwrap()
}

fn benches(c: &mut Criterion) {
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();

    c.bench_function("build empty host", |b| b.iter(|| black_box(build(0, false))));

    for (name, background) in [("start+stop 10 hosted services", false), ("start+stop 10 background services", true)] {
        c.bench_function(name, |b| {
            b.to_async(&runtime).iter(|| async move {
                let host = build(10, background);
                host.start_async(CancellationToken::none()).await.unwrap();
                host.stop_async(CancellationToken::none()).await.unwrap();
            })
        });
    }
}

criterion_group!(host, benches);
criterion_main!(host);
