//! Resolution cost compared with constructing the same objects by hand.
//!
//! Run with `cargo bench -p rustnet-extensions-dependency-injection`.

use criterion::{Criterion, criterion_group, criterion_main};
use rustnet_extensions_dependency_injection::*;
use std::hint::black_box;
use std::sync::Arc;

trait IRepository: Send + Sync {
    fn id(&self) -> u32;
}

#[derive(Injectable)]
#[injectable(implements(dyn IRepository))]
struct Repository;
impl IRepository for Repository {
    fn id(&self) -> u32 {
        7
    }
}

#[allow(dead_code)] // fields exist to be injected
#[derive(Injectable)]
struct Service {
    repo: Arc<dyn IRepository>,
}

#[allow(dead_code)]
#[derive(Injectable)]
struct Controller {
    service: Arc<Service>,
    repo: Arc<dyn IRepository>,
}

fn provider(lifetime: ServiceLifetime) -> ServiceProvider {
    let mut s = ServiceCollection::new();
    s.add_singleton::<dyn IRepository, Repository>()
        .add(ServiceDescriptor::describe::<Service, Service>(lifetime))
        .add_transient::<Controller, Controller>();
    s.build_service_provider().unwrap()
}

fn resolve(c: &mut Criterion) {
    let mut g = c.benchmark_group("resolve");

    let sp = provider(ServiceLifetime::Singleton);
    g.bench_function("singleton", |b| b.iter(|| sp.get_required_service::<dyn IRepository>().unwrap()));
    g.bench_function("transient with 2 deps (singleton service)", |b| {
        b.iter(|| sp.get_required_service::<Controller>().unwrap())
    });

    let sp = provider(ServiceLifetime::Scoped);
    let scope = sp.create_scope();
    g.bench_function("scoped (cached in scope)", |b| b.iter(|| scope.get_required_service::<Service>().unwrap()));
    g.bench_function("create scope + resolve scoped graph", |b| {
        b.iter(|| {
            let scope = sp.create_scope();
            black_box(scope.get_required_service::<Controller>().unwrap());
        })
    });

    let sp = provider(ServiceLifetime::Transient);
    g.bench_function("transient graph of 3", |b| b.iter(|| sp.get_required_service::<Controller>().unwrap()));

    let repo: Arc<dyn IRepository> = Arc::new(Repository);
    g.bench_function("by hand: graph of 3", |b| {
        b.iter(|| {
            let service = Arc::new(Service { repo: repo.clone() });
            Arc::new(Controller { service, repo: repo.clone() })
        })
    });
    g.finish();
    black_box(Arc::new(Repository).id());
}

criterion_group!(benches, resolve);
criterion_main!(benches);
