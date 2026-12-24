//! Change tracking: what `save_changes_async` costs besides the database.

use criterion::{BatchSize, Criterion, Throughput, criterion_group, criterion_main};
use rustnet_entity_framework_core::*;
use rustnet_entity_framework_core_in_memory::*;

#[derive(Entity, Default, Clone)]
struct Customer {
    id: i32,
    name: String,
    email: String,
    city: Option<String>,
    credit: f64,
    visits: i64,
    active: bool,
}

#[derive(DbContext)]
struct ShopContext {
    context: DbContext,
    customers: DbSet<Customer>,
}

const COUNT: usize = 1000;

fn context(root: &InMemoryDatabaseRoot) -> ShopContext {
    let mut options = DbContextOptionsBuilder::new();
    options.use_in_memory_database_with("bench", |o| o.database_root(root));
    ShopContext::new(options.options()).unwrap()
}

fn customers() -> Vec<Customer> {
    (0..COUNT)
        .map(|i| Customer {
            name: format!("Customer number {i}"),
            email: format!("customer{i}@example.com"),
            city: Some("Kathmandu".into()),
            active: true,
            ..Default::default()
        })
        .collect()
}

fn benches(c: &mut Criterion) {
    let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
    let mut group = c.benchmark_group("change_tracking");
    group.throughput(Throughput::Elements(COUNT as u64));

    group.bench_function("add_and_save", |b| {
        b.iter_batched(
            || (context(&InMemoryDatabaseRoot::new()), customers()),
            |(db, customers)| {
                db.customers.add_range(customers).unwrap();
                runtime.block_on(db.save_changes_async()).unwrap();
                db
            },
            BatchSize::LargeInput,
        )
    });

    let root = InMemoryDatabaseRoot::new();
    let db = context(&root);
    db.customers.add_range(customers()).unwrap();
    runtime.block_on(db.save_changes_async()).unwrap();

    group.bench_function("to_list", |b| {
        b.iter_batched(
            || context(&root),
            |db| (runtime.block_on(db.customers.to_list_async()).unwrap(), db),
            BatchSize::LargeInput,
        )
    });
    group.bench_function("detect_changes_unchanged", |b| b.iter(|| db.change_tracker().has_changes().unwrap()));

    group.throughput(Throughput::Elements(1));
    group.bench_function("find_tracked", |b| b.iter(|| runtime.block_on(db.customers.find_async(500)).unwrap()));
    group.bench_function("create_context", |b| b.iter(|| context(&root)));
    group.finish();
}

criterion_group!(change_tracking, benches);
criterion_main!(change_tracking);
