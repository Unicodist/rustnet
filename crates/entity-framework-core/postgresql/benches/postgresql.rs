//! What a context adds to PostgreSQL: the same work with it and with
//! `tokio-postgres`. Needs a server, see `tests/start-server.sh`.

use std::future::Future;

use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use rustnet_entity_framework_core::*;
use rustnet_entity_framework_core_postgresql::*;
use rustnet_system::{Decimal, decimal};
use tokio_postgres::NoTls;
use tokio_postgres::types::ToSql;

#[derive(Entity, Default)]
struct Product {
    product_id: i32,
    name: String,
    rating: Option<i32>,
    price: Decimal,
}

#[derive(DbContext)]
struct Db {
    context: DbContext,
    products: DbSet<Product>,
}

/// What `tokio-postgres` reads. It has no decimals of its own.
#[allow(dead_code)]
struct Row {
    product_id: i32,
    name: String,
    rating: Option<i32>,
    price: String,
}

const ROWS: i32 = 1000;

fn products() -> Vec<Product> {
    let product = |i| Product { name: format!("Product {i}"), rating: Some(i), price: decimal!(12.50), product_id: 0 };
    (0..ROWS).map(product).collect()
}

fn benches(c: &mut Criterion) {
    let Ok(server) = std::env::var("RUSTNET_TEST_POSTGRES") else {
        eprintln!("Skipped, because RUSTNET_TEST_POSTGRES isn't set.");
        return;
    };
    let mut settings: NpgsqlConnectionStringBuilder = server.parse().unwrap();
    settings.database = Some(format!("rustnet_bench_{}", std::process::id()));
    // Like the other client.
    settings.ssl_mode = SslMode::Disable;
    let options = |settings: &NpgsqlConnectionStringBuilder| -> DbContextOptions<Db> {
        DbContextOptionsBuilder::new().use_npgsql(settings.to_string()).options()
    };
    let plain = options(&settings);
    settings.max_auto_prepare = 20;
    settings.auto_prepare_min_usages = 2;
    let prepared = options(&settings);
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    let raw = runtime.block_on(async {
        let db = Db::new(plain.clone()).unwrap();
        db.database().ensure_created_async().await.unwrap();
        db.products.add_range(products()).unwrap();
        db.save_changes_async().await.unwrap();
        let mut config = tokio_postgres::Config::new();
        config.host(&settings.host).port(settings.port).dbname(settings.database.as_deref().unwrap());
        config.user(settings.username.as_deref().unwrap()).password(settings.password.as_deref().unwrap());
        let (client, connection) = config.connect(NoTls).await.unwrap();
        tokio::spawn(connection);
        client.batch_execute("ANALYZE").await.unwrap();
        client
    });
    let statement = |sql: &'static str| runtime.block_on(raw.prepare(sql)).unwrap();
    let insert =
        statement("INSERT INTO products (name, rating, price) VALUES ($1, $2, $3::text::numeric) RETURNING product_id");
    let select = statement("SELECT product_id, name, rating, price::text FROM products");
    let find = statement("SELECT product_id, name, rating, price::text FROM products WHERE product_id = $1");
    let read = |row: &tokio_postgres::Row| Row {
        product_id: row.get(0),
        name: row.get(1),
        rating: row.get(2),
        price: row.get(3),
    };

    let mut group = c.benchmark_group("postgresql");
    group.sample_size(20).measurement_time(std::time::Duration::from_secs(3));
    for (name, options) in [("context", &plain), ("context_auto_prepare", &prepared)] {
        let context = || Db::new(options.clone()).unwrap();
        group.bench_function(format!("read_1000/{name}"), |b| {
            b.to_async(&runtime)
                .iter(|| async { context().products.as_no_tracking().to_list_async().await.unwrap().len() });
        });
        group.bench_function(format!("read_1000_tracked/{name}"), |b| {
            b.to_async(&runtime).iter(|| async { context().products.to_list_async().await.unwrap().len() });
        });
        group.bench_function(format!("find/{name}"), |b| {
            b.to_async(&runtime).iter(|| async { context().products.find_async(500).await.unwrap().is_some() });
        });
    }
    group.bench_function("read_1000/tokio_postgres", |b| {
        b.to_async(&runtime).iter(|| async {
            let rows = raw.query(&select, &[]).await.unwrap();
            rows.iter().map(read).collect::<Vec<_>>().len()
        });
    });
    group.bench_function("find/tokio_postgres", |b| {
        b.to_async(&runtime).iter(|| async { read(&raw.query_one(&find, &[&500]).await.unwrap()).product_id });
    });
    group.bench_function("open/without_pool", |b| {
        settings.pooling = false;
        let text = settings.to_string();
        b.to_async(&runtime).iter(|| async { NpgsqlConnection::new(&text).unwrap().open_async().await.unwrap() });
    });
    // Last, because the rows that are rolled back stay in the table until it is
    // vacuumed, and slow down reading it.
    for (name, options) in [("context", &plain), ("context_auto_prepare", &prepared)] {
        let context = || Db::new(options.clone()).unwrap();
        group.bench_function(format!("insert_1000/{name}"), |b| {
            b.to_async(&runtime).iter_batched(
                products,
                |products| async {
                    let db = context();
                    let transaction = db.database().begin_transaction_async().await.unwrap();
                    db.products.add_range(products).unwrap();
                    db.save_changes_async().await.unwrap();
                    transaction.rollback_async().await.unwrap();
                },
                BatchSize::LargeInput,
            );
        });
    }
    group.bench_function("insert_1000/tokio_postgres_pipelined", |b| {
        b.to_async(&runtime).iter_batched(
            products,
            |products| {
                let (raw, insert) = (&raw, &insert);
                async move {
                    raw.batch_execute("BEGIN").await.unwrap();
                    let prices: Vec<_> = products.iter().map(|p| p.price.to_string()).collect();
                    let rows: Vec<[&(dyn ToSql + Sync); 3]> = products
                        .iter()
                        .zip(&prices)
                        .map(|(p, price)| [&p.name as _, &p.rating as _, price as _])
                        .collect();
                    let mut inserts = Vec::new();
                    for row in &rows {
                        inserts.push(Box::pin(raw.query_one(insert, row)));
                    }
                    // They are sent when they are polled first.
                    std::future::poll_fn(|cx| {
                        inserts.retain_mut(|insert| insert.as_mut().poll(cx).map(Result::unwrap).is_pending());
                        if inserts.is_empty() { std::task::Poll::Ready(()) } else { std::task::Poll::Pending }
                    })
                    .await;
                    raw.batch_execute("ROLLBACK").await.unwrap();
                }
            },
            BatchSize::LargeInput,
        );
    });
    group.finish();
    runtime.block_on(async {
        Db::new(plain.clone()).unwrap().database().ensure_deleted_async().await.unwrap();
    });
}

criterion_group!(all, benches);
criterion_main!(all);
