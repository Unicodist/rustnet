//! What a context adds to SQLite: the same work with and without it, on a
//! database in memory.

use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use rustnet_entity_framework_core::*;
use rustnet_entity_framework_core_sqlite::*;

#[derive(Entity, Default)]
struct Blog {
    blog_id: i32,
    url: String,
    rating: Option<i32>,
}

#[derive(DbContext)]
struct Db {
    context: DbContext,
    blogs: DbSet<Blog>,
}

const ROWS: usize = 1000;

fn blogs() -> Vec<Blog> {
    (0..ROWS).map(|i| Blog { url: format!("https://{i}.example"), rating: Some(i as i32), blog_id: 0 }).collect()
}

fn benches(c: &mut Criterion) {
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap();
    let connection = SqliteConnection::new("Data Source=:memory:").unwrap();
    let options: DbContextOptions<Db> = DbContextOptionsBuilder::new().use_sqlite_connection(&connection).options();
    let context = || Db::new(options.clone()).unwrap();
    let schema = runtime.block_on(async {
        connection.open_async().await.unwrap();
        let db = context();
        db.database().ensure_created_async().await.unwrap();
        db.blogs.add_range(blogs()).unwrap();
        db.save_changes_async().await.unwrap();
        db.database().generate_create_script().unwrap()
    });
    let raw = rusqlite::Connection::open_in_memory().unwrap();
    raw.execute_batch(&schema).unwrap();
    let insert = "INSERT INTO blogs (url, rating) VALUES (?, ?) RETURNING blog_id";
    let insert_all = |blogs: &[Blog]| {
        raw.execute_batch("BEGIN").unwrap();
        for blog in blogs {
            let mut statement = raw.prepare_cached(insert).unwrap();
            statement.query_row((&blog.url, blog.rating), |row| row.get::<_, i32>(0)).unwrap();
        }
    };
    insert_all(&blogs());
    raw.execute_batch("COMMIT").unwrap();

    let mut group = c.benchmark_group("sqlite");
    group.sample_size(20);
    // Rolled back, so that the table keeps its size.
    group.bench_function("insert_1000/context", |b| {
        b.to_async(&runtime).iter_batched(
            blogs,
            |blogs| async {
                let db = context();
                let transaction = db.database().begin_transaction_async().await.unwrap();
                db.blogs.add_range(blogs).unwrap();
                db.save_changes_async().await.unwrap();
                transaction.rollback_async().await.unwrap();
            },
            BatchSize::LargeInput,
        );
    });
    group.bench_function("insert_1000/rusqlite", |b| {
        b.iter_batched(
            blogs,
            |blogs| {
                insert_all(&blogs);
                raw.execute_batch("ROLLBACK").unwrap();
            },
            BatchSize::LargeInput,
        );
    });
    group.bench_function("read_1000/context", |b| {
        b.to_async(&runtime).iter(|| async { context().blogs.to_list_async().await.unwrap().len() });
    });
    group.bench_function("read_1000/context_no_tracking", |b| {
        b.to_async(&runtime).iter(|| async { context().blogs.as_no_tracking().to_list_async().await.unwrap().len() });
    });
    group.bench_function("filter_and_sort/context", |b| {
        b.to_async(&runtime).iter(|| async {
            let db = context();
            let query = db.blogs.as_no_tracking().where_(|b| b.rating.gt(500).and(b.url.contains("9")));
            query.order_by_descending(|b| b.rating).take(10).to_list_async().await.unwrap().len()
        });
    });
    group.bench_function("filter_and_sort/rusqlite", |b| {
        b.iter(|| {
            let sql = "SELECT blog_id, url, rating FROM blogs WHERE rating > ? AND instr(url, ?) > 0 ORDER BY rating DESC \
                       LIMIT ?";
            let mut statement = raw.prepare_cached(sql).unwrap();
            let rows = statement
                .query_map((500, "9", 10), |row| {
                    Ok(Blog { blog_id: row.get(0)?, url: row.get(1)?, rating: row.get(2)? })
                })
                .unwrap();
            rows.collect::<Result<Vec<_>, _>>().unwrap().len()
        });
    });
    group.bench_function("read_1000/rusqlite", |b| {
        b.iter(|| {
            let mut statement = raw.prepare_cached("SELECT blog_id, url, rating FROM blogs").unwrap();
            let rows = statement
                .query_map([], |row| Ok(Blog { blog_id: row.get(0)?, url: row.get(1)?, rating: row.get(2)? }))
                .unwrap();
            rows.collect::<Result<Vec<_>, _>>().unwrap().len()
        });
    });
    group.bench_function("find/context", |b| {
        b.to_async(&runtime).iter(|| async { context().blogs.find_async(500).await.unwrap().is_some() });
    });
    group.bench_function("find/rusqlite", |b| {
        b.iter(|| {
            let mut statement = raw.prepare_cached("SELECT blog_id, url, rating FROM blogs WHERE blog_id = ?").unwrap();
            statement.query_row([500], |row| row.get::<_, String>(1)).unwrap().len()
        });
    });
    group.finish();
}

criterion_group!(all, benches);
criterion_main!(all);
