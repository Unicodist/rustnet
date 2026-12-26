//! `as_async_enumerable`, on SQLite and in memory, and on PostgreSQL if
//! `RUSTNET_TEST_POSTGRES` is a connection string without a database.

mod common;

use std::time::{Duration, Instant};

use common::{Database, Kind};
use rustnet_entity_framework_core::*;
use rustnet_entity_framework_core_postgresql::*;
use rustnet_entity_framework_core_sqlite::*;
use rustnet_linq_async::IAsyncEnumerable;
use rustnet_system::{Exception, ExceptionKind, Result};
use rustnet_threading::CancellationTokenSource;

#[derive(Debug, Entity, Default, Clone, PartialEq)]
struct Row {
    row_id: i32,
    text: String,
    number: Option<i32>,
    items: Collection<Item>,
}

#[derive(Debug, Entity, Default, Clone, PartialEq)]
struct Item {
    item_id: i32,
    row_id: i32,
    row: Reference<Row>,
}

#[derive(DbContext)]
struct Db {
    context: DbContext,
    rows: DbSet<Row>,
    items: DbSet<Item>,
}

const COUNT: i32 = 1000;

async fn fill(db: &Db) -> Result<()> {
    for i in 1..=COUNT {
        db.rows.add(Row { text: format!("row {i}"), number: (i % 3 != 0).then_some(i), ..Default::default() })?;
    }
    db.save_changes_async().await?;
    db.items.add_range((0..10).map(|i| Item { row_id: 1 + i % 3, ..Default::default() }))?;
    db.save_changes_async().await?;
    db.change_tracker().clear();
    Ok(())
}

async fn databases() -> Result<Vec<(Database<Db>, Db)>> {
    let mut all = Vec::new();
    for database in common::databases::<Db>().await? {
        let db = database.context();
        fill(&db).await?;
        database.lines.sql();
        all.push((database, db));
    }
    Ok(all)
}

async fn sql_databases() -> Result<Vec<(Database<Db>, Db)>> {
    let mut all = databases().await?;
    all.retain(|(database, _)| !database.is_in_memory());
    Ok(all)
}

/// SQL for the numbers from 1 to `count`.
fn numbers(database: &Database<Db>, count: i64) -> String {
    match database.kind {
        Kind::PostgreSql => format!("SELECT generate_series(1, {count}::bigint) AS value"),
        _ => format!(
            "WITH RECURSIVE n(value) AS (SELECT 1 UNION ALL SELECT value + 1 FROM n WHERE value < {count}) \
             SELECT value FROM n"
        ),
    }
}

#[tokio::test]
async fn reads_all_rows() -> Result<()> {
    for (database, db) in databases().await? {
        let mut rows = db.rows.as_no_tracking().order_by(|r| r.row_id).as_async_enumerable();
        assert!(database.lines.sql().is_empty(), "the query starts with the first element");
        let mut next = 1;
        while let Some(row) = rows.next_async().await {
            let row = row?;
            assert_eq!(
                (row.row_id, &row.text, row.number),
                (next, &format!("row {next}"), (next % 3 != 0).then_some(next))
            );
            next += 1;
        }
        assert_eq!(next, COUNT + 1);
        assert!(rows.next_async().await.is_none());
        assert_eq!(db.rows.count_async().await?, COUNT as usize);

        // Tracked ones.
        let mut count = 0;
        db.rows
            .where_(|r| r.number.eq(None))
            .for_each_async(|row| {
                row.write().text = "changed".into();
                count += 1;
            })
            .await?;
        assert_eq!(count, 333);
        assert_eq!(db.save_changes_async().await?, 333);
        assert_eq!(db.rows.where_(|r| r.text.eq("changed")).count_async().await?, 333);

        // Values, tuples, and no rows.
        let mut sum = 0;
        let pairs = db.rows.join(&db.items, |r| r.row_id, |i| i.row_id, |r, i| (r.row_id, i.item_id));
        pairs.for_each_async(|(row, _)| sum += row).await?;
        assert_eq!(sum, (0..10).map(|i| 1 + i % 3).sum::<i32>());
        db.rows.where_(|r| r.row_id.lt(0)).for_each_async(|_| panic!()).await?;

        // The operators of LINQ.
        let some = db.rows.select(|r| r.row_id).order_by(|id| id).as_async_enumerable();
        let some = some.select(|id| id.unwrap()).where_(|id| id % 2 == 0).take(3).to_list_async().await;
        assert_eq!(some.iter().copied().collect::<Vec<_>>(), [2, 4, 6]);

        // With related entities.
        let rows = db.rows.as_no_tracking().include(|r| r.items).order_by(|r| r.row_id).take(4);
        let mut counts = Vec::new();
        rows.for_each_async(|r| counts.push(r.items.iter().count())).await?;
        assert_eq!(counts, [4, 3, 3, 0]);
    }
    Ok(())
}

#[tokio::test]
async fn the_context_is_busy_meanwhile() -> Result<()> {
    for (_, db) in databases().await? {
        let mut rows = db.rows.as_async_enumerable();
        rows.next_async().await.unwrap()?;
        let error = db.save_changes_async().await.unwrap_err();
        assert!(error.message().contains("A second operation was started"), "{error}");
        db.rows.count_async().await.unwrap_err();
        // The first one goes on, and is over when it is dropped.
        rows.next_async().await.unwrap()?;
        drop(rows);
        assert_eq!(db.rows.count_async().await?, COUNT as usize);
        // The stream keeps the context alive.
        let mut rows = db.rows.select(|r| r.row_id).as_async_enumerable();
        drop(db);
        let mut count = 0;
        while let Some(row) = rows.next_async().await {
            row?;
            count += 1;
        }
        assert_eq!(count, COUNT);
    }
    Ok(())
}

/// Only a few of many rows are read, and the connection can be used again at
/// once.
#[tokio::test]
async fn stops_when_dropped() -> Result<()> {
    for (database, db) in sql_databases().await? {
        let numbers = numbers(&database, 300_000_000);
        let start = Instant::now();
        for _ in 0..20 {
            let mut values = db.database().sql_query_raw::<i64>(&numbers, ()).as_async_enumerable();
            for expected in 1..=300 {
                assert_eq!(values.next_async().await.unwrap()?, expected);
            }
            drop(values);
            assert_eq!(db.rows.count_async().await?, COUNT as usize);
        }
        // Dropped while it waits, before the first element.
        let mut values = db.database().sql_query_raw::<i64>(&numbers, ()).as_async_enumerable();
        let _ = tokio::time::timeout(Duration::ZERO, values.next_async()).await;
        drop(values);
        assert_eq!(db.rows.count_async().await?, COUNT as usize);
        assert!(start.elapsed() < Duration::from_secs(30), "{:?}", start.elapsed());
    }
    Ok(())
}

#[tokio::test]
async fn in_a_transaction() -> Result<()> {
    for (database, db) in sql_databases().await? {
        let transaction = db.database().begin_transaction_async().await?;
        db.rows.where_(|r| r.row_id.gt(900)).execute_delete_async().await?;
        // A stream that is dropped leaves the transaction as it is.
        for _ in 0..5 {
            let mut rows = db.rows.select(|r| r.row_id).order_by(|r| r).as_async_enumerable();
            assert_eq!(rows.next_async().await.unwrap()?, 1);
        }
        assert_eq!(db.rows.count_async().await?, 900);
        let mut rows = db.rows.select(|r| r.row_id).as_async_enumerable();
        rows.next_async().await.unwrap()?;
        let error = db.rows.execute_delete_async().await.unwrap_err();
        assert!(error.message().contains("second operation"), "{error}");
        drop(rows);
        transaction.commit_async().await?;
        assert_eq!(database.context().rows.count_async().await?, 900);
    }
    Ok(())
}

#[tokio::test]
async fn a_transaction_does_not_end_meanwhile() -> Result<()> {
    for (database, db) in sql_databases().await? {
        let transaction = db.database().begin_transaction_async().await?;
        db.rows.where_(|r| r.row_id.gt(900)).execute_delete_async().await?;
        let mut rows = db.rows.select(|r| r.row_id).as_async_enumerable();
        rows.next_async().await.unwrap()?;
        let error = transaction.commit_async().await.unwrap_err();
        assert!(error.message().contains("A second operation was started"), "{error}");
        drop(rows);
        // Nobody can commit it any more.
        assert_eq!(database.context().rows.count_async().await?, COUNT as usize);
    }
    Ok(())
}

#[tokio::test]
async fn cancellation() -> Result<()> {
    for (database, db) in sql_databases().await? {
        let source = CancellationTokenSource::new();
        let numbers = db.database().sql_query_raw::<i64>(&numbers(&database, 300_000_000), ());
        let mut values = numbers.with_cancellation(&source.token()).as_async_enumerable();
        values.next_async().await.unwrap()?;
        source.cancel();
        let mut count = 1;
        let error = loop {
            match values.next_async().await.unwrap() {
                Ok(_) => count += 1,
                Err(error) => break error,
            }
        };
        assert!(error.is(&ExceptionKind::OperationCanceledException), "{error:?}");
        assert!(count < 10_000, "{count}");
        assert!(values.next_async().await.is_none());
        drop(values);
        assert_eq!(db.rows.count_async().await?, COUNT as usize);
        // Canceled before the start.
        let mut values = numbers.with_cancellation(&source.token()).as_async_enumerable();
        let error = values.next_async().await.unwrap().unwrap_err();
        assert!(error.is(&ExceptionKind::OperationCanceledException), "{error:?}");
        assert!(values.next_async().await.is_none());
    }
    Ok(())
}

#[tokio::test]
async fn errors_after_some_rows() -> Result<()> {
    for (database, db) in sql_databases().await? {
        let sql = match database.kind {
            Kind::PostgreSql => "SELECT 100 / (500 - row_id) AS value FROM rows ORDER BY row_id",
            _ => "SELECT CASE WHEN row_id = 500 THEN abs(-9223372036854775807 - 1) ELSE 1 END AS value FROM rows",
        };
        for _ in 0..3 {
            let mut values = db.database().sql_query_raw::<i32>(sql, ()).as_async_enumerable();
            let mut count = 0;
            let error = loop {
                match values.next_async().await.unwrap() {
                    Ok(_) => count += 1,
                    Err(error) => break error,
                }
            };
            assert!(error.is(&ExceptionKind::DbException), "{error:?}");
            assert_eq!(count, 499);
            assert!(values.next_async().await.is_none());
            let failed = database.lines.take("Database.Command");
            assert!(failed.last().unwrap().starts_with("Failed executing DbCommand"), "{failed:?}");
            assert_eq!(db.rows.count_async().await?, COUNT as usize);
        }
        // At the start.
        let mut values = db.database().sql_query_raw::<i32>("SELECT a FROM missing", ()).as_async_enumerable();
        assert!(values.next_async().await.unwrap().is_err());
        assert!(values.next_async().await.is_none());
        // And from the conversion.
        let sql = "SELECT CASE WHEN row_id = 500 THEN NULL ELSE row_id END AS value FROM rows";
        let mut values = db.database().sql_query_raw::<i32>(sql, ()).as_async_enumerable();
        let mut error: Option<Exception> = None;
        while let Some(value) = values.next_async().await {
            error = value.err();
        }
        assert!(error.is_some());
        drop(values);
        assert_eq!(db.rows.count_async().await?, COUNT as usize);
    }
    Ok(())
}

/// The time between two elements belongs to the application, and doesn't count.
#[tokio::test]
async fn timeouts() -> Result<()> {
    for (database, _) in sql_databases().await? {
        let mut options = DbContextOptionsBuilder::new();
        match &database.kind {
            Kind::Sqlite(file) => options.use_sqlite_with(file.connection_string(), |o| o.command_timeout(1)),
            _ => {
                // The one of the context has no password.
                let settings = std::env::var("RUSTNET_TEST_POSTGRES").unwrap();
                let mut settings: NpgsqlConnectionStringBuilder = settings.parse()?;
                let used = database.context().database().get_connection_string()?;
                settings.database = used.parse::<NpgsqlConnectionStringBuilder>()?.database;
                options.use_npgsql_with(settings.to_string(), |o| o.command_timeout(1))
            }
        };
        let db = Db::from_options(options.options())?;
        let mut values = db.database().sql_query_raw::<i64>(&numbers(&database, 5_000), ()).as_async_enumerable();
        values.next_async().await.unwrap()?;
        tokio::time::sleep(Duration::from_millis(1500)).await;
        let mut count = 1;
        while let Some(value) = values.next_async().await {
            value?;
            count += 1;
        }
        assert_eq!(count, 5_000);
        if let Kind::PostgreSql = database.kind {
            let sleep = "SELECT 1::bigint AS value UNION ALL SELECT 2 FROM pg_sleep(20)";
            let mut values = db.database().sql_query_raw::<i64>(sleep, ()).as_async_enumerable();
            let start = Instant::now();
            let error = loop {
                match values.next_async().await.unwrap() {
                    Ok(value) => assert_eq!(value, 1),
                    Err(error) => break error,
                }
            };
            assert!(start.elapsed() < Duration::from_secs(10), "{error}");
            drop(values);
            assert_eq!(db.rows.count_async().await?, COUNT as usize);
        }
    }
    Ok(())
}

/// Many streams at once, each with a connection.
#[tokio::test(flavor = "multi_thread")]
async fn streams_of_several_contexts() -> Result<()> {
    for (database, _db) in databases().await? {
        let mut tasks = Vec::new();
        for task in 0..12 {
            let db = database.context();
            tasks.push(tokio::spawn(async move {
                for i in 0..10 {
                    let mut rows = db.rows.select(|r| r.row_id).order_by(|r| r).as_async_enumerable();
                    let wanted = if (task + i) % 3 == 0 { COUNT } else { 1 + task * 37 % 700 };
                    for expected in 1..=wanted {
                        assert_eq!(rows.next_async().await.unwrap()?, expected);
                    }
                    if wanted == COUNT {
                        assert!(rows.next_async().await.is_none());
                    }
                }
                Ok::<_, Exception>(())
            }));
        }
        for task in tasks {
            task.await.unwrap()?;
        }
    }
    Ok(())
}
