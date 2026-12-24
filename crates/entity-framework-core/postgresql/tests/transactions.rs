//! Transactions, savepoints, cancellation and locks.

mod common;

use std::future::Future;
use std::sync::Arc;
use std::task::Poll;
use std::time::{Duration, Instant};

use common::{Lines, TempDatabase};
use rustnet_entity_framework_core::*;
use rustnet_entity_framework_core_postgresql::*;
use rustnet_system::{ExceptionKind, Guid, Result};
use rustnet_threading::CancellationTokenSource;

#[derive(Debug, Entity, Default)]
struct Blog {
    blog_id: i32,
    url: String,
}

#[derive(DbContext)]
struct Db {
    context: DbContext,
    blogs: DbSet<Blog>,
}

fn blog(url: &str) -> Blog {
    Blog { url: url.into(), ..Default::default() }
}

async fn create() -> Result<Option<(TempDatabase, Db)>> {
    let Some(database) = TempDatabase::new() else { return Ok(None) };
    let db = Db::new(database.options())?;
    db.database().ensure_created_async().await?;
    Ok(Some((database, db)))
}

#[tokio::test]
async fn commit_and_roll_back() -> Result<()> {
    let Some((database, db)) = create().await? else { return Ok(()) };
    let transaction = db.database().begin_transaction_async().await?;
    assert_ne!(transaction.transaction_id(), Guid::default());
    assert!(db.database().begin_transaction_async().await.is_err());
    db.blogs.add(blog("a"))?;
    db.save_changes_async().await?;
    assert_eq!(database.count("blogs").await, 0, "not visible to others yet");
    assert_eq!(db.blogs.to_list_async().await?.len(), 1);
    transaction.commit_async().await?;
    assert_eq!(database.count("blogs").await, 1);
    assert!(db.database().current_transaction().is_none());
    assert_eq!(
        transaction.commit_async().await.unwrap_err().message(),
        "This transaction has completed; it is no longer usable."
    );
    assert!(transaction.rollback_async().await.is_err());

    let transaction = db.database().begin_transaction_async().await?;
    db.blogs.add(blog("b"))?;
    db.save_changes_async().await?;
    transaction.rollback_async().await?;
    assert_eq!(database.count("blogs").await, 1);
    db.change_tracker().clear();

    // The connection goes back to the pool, which rolls back.
    let transaction = db.database().begin_transaction_async().await?;
    db.blogs.add(blog("c"))?;
    db.save_changes_async().await?;
    drop(transaction);
    let db = Db::new(database.options())?;
    db.blogs.add(blog("d"))?;
    db.save_changes_async().await?;
    assert_eq!(database.count("blogs").await, 2);

    // Transactions without statements, which the server never sees.
    for commit in [true, false] {
        let transaction = db.database().begin_transaction_async().await?;
        if commit {
            transaction.commit_async().await?
        } else {
            transaction.rollback_async().await?
        }
        assert_eq!(db.blogs.count_async().await?, 2);
    }
    drop(db.database().begin_transaction_async().await?);
    assert_eq!(db.blogs.count_async().await?, 2);
    Ok(())
}

#[tokio::test]
async fn a_context_that_is_dropped_first_rolls_back() -> Result<()> {
    let Some((database, db)) = create().await? else { return Ok(()) };
    let transaction = db.database().begin_transaction_async().await?;
    db.blogs.add(blog("a"))?;
    db.save_changes_async().await?;
    drop(db);
    drop(transaction);
    let db = Db::new(database.options())?;
    db.blogs.add_range([blog("b"), blog("c")])?;
    db.save_changes_async().await?;
    assert_eq!(database.count("blogs").await, 2);
    Ok(())
}

#[tokio::test]
async fn savepoints() -> Result<()> {
    let Some((database, db)) = create().await? else { return Ok(()) };
    let transaction = db.database().begin_transaction_async().await?;
    transaction.create_savepoint_async("first").await?;
    db.blogs.add(blog("a"))?;
    db.save_changes_async().await?;
    transaction.create_savepoint_async("before \"b\"").await?;
    db.blogs.add(blog("b"))?;
    db.save_changes_async().await?;
    transaction.rollback_to_savepoint_async("before \"b\"").await?;
    transaction.release_savepoint_async("before \"b\"").await?;
    transaction.commit_async().await?;
    assert_eq!(database.count("blogs").await, 1);
    Ok(())
}

#[tokio::test]
async fn a_failed_save_leaves_the_transaction_as_it_was() -> Result<()> {
    let Some((database, _)) = create().await? else { return Ok(()) };
    let lines = Lines::default();
    let options = DbContextOptionsBuilder::new()
        .use_npgsql(database.connection_string())
        .use_logger_factory(Arc::new(lines.clone()))
        .options();
    let db = Db::new(options)?;
    let transaction = db.database().begin_transaction_async().await?;
    db.blogs.add(Blog { blog_id: 5, url: "a".into() })?;
    db.save_changes_async().await?;
    db.change_tracker().clear();

    db.blogs.add(blog("b"))?;
    db.blogs.add(Blog { blog_id: 5, url: "c".into() })?;
    lines.take("");
    let error = db.save_changes_async().await.unwrap_err();
    assert!(error.is(&ExceptionKind::DbUpdateException));
    let log = lines.take("Database.Command");
    assert!(log[0].starts_with("Executed DbCommand (0ms) [Parameters=[$1='?' (Size = 1)], CommandType='Text'"));
    assert!(log[1].starts_with("Failed executing DbCommand [Parameters=["), "{log:?}");

    // Repeating the save after fixing the mistake works.
    let failed = db.failed_entries(&error);
    failed[0].downcast::<Blog>().unwrap().entity().write().blog_id = 7;
    assert_eq!(db.save_changes_async().await?, 2);
    transaction.commit_async().await?;
    assert_eq!(database.count("blogs").await, 3);
    Ok(())
}

/// PostgreSQL answers `COMMIT` with `ROLLBACK` then, and no error.
#[tokio::test]
async fn a_failed_transaction_can_not_be_committed() -> Result<()> {
    let Some((database, db)) = create().await? else { return Ok(()) };
    let transaction = db.database().begin_transaction_async().await?;
    db.blogs.add(blog("a"))?;
    db.save_changes_async().await?;
    let error = db.blogs.where_(|b| (b.blog_id / 0).eq(1)).load_async().await.unwrap_err();
    assert_eq!(error.sql_state(), Some(PostgresErrorCodes::DIVISION_BY_ZERO));
    let error = db.blogs.load_async().await.unwrap_err();
    assert_eq!(error.sql_state(), Some(PostgresErrorCodes::IN_FAILED_SQL_TRANSACTION));
    let error = transaction.commit_async().await.unwrap_err();
    assert!(error.message().contains("It has been rolled back."), "{error}");
    assert_eq!(database.count("blogs").await, 0);
    transaction.rollback_async().await.ok();
    db.change_tracker().clear();
    db.blogs.add(blog("b"))?;
    db.save_changes_async().await?;
    assert_eq!(database.count("blogs").await, 1);
    Ok(())
}

/// The server checks a deferred constraint at the end of the transaction, also
/// of one that it starts itself for a single statement.
#[tokio::test]
async fn deferred_constraints() -> Result<()> {
    let Some((database, db)) = create().await? else { return Ok(()) };
    database.execute("ALTER TABLE blogs ADD CONSTRAINT u UNIQUE (url) DEFERRABLE INITIALLY DEFERRED").await;
    db.blogs.add(blog("a"))?;
    db.save_changes_async().await?;
    for others in [0, 2] {
        db.change_tracker().clear();
        db.blogs.add(blog("a"))?;
        db.blogs.add_range((0..others).map(|i| blog(&i.to_string())))?;
        let error = db.save_changes_async().await.unwrap_err();
        let state = error.sql_state().or_else(|| error.inner_exception()?.sql_state());
        assert_eq!(state, Some(PostgresErrorCodes::UNIQUE_VIOLATION), "{error:?}");
        assert_eq!(database.count("blogs").await, 1);
        assert_eq!(db.blogs.count_async().await?, 1);
    }
    Ok(())
}

async fn lock(database: &TempDatabase) -> tokio_postgres::Client {
    let client = database.raw().await;
    client.batch_execute("BEGIN; LOCK TABLE blogs").await.unwrap();
    client
}

#[tokio::test]
async fn waiting_ends_with_the_timeout() -> Result<()> {
    let Some((database, _)) = create().await? else { return Ok(()) };
    let lock = lock(&database).await;
    let options = DbContextOptionsBuilder::new()
        .use_npgsql_with(database.connection_string(), |o| o.command_timeout(1))
        .options();
    let db = Db::new(options)?;
    db.blogs.add(blog("a"))?;
    let start = Instant::now();
    let error = db.save_changes_async().await.unwrap_err();
    assert!(start.elapsed() >= Duration::from_millis(990) && start.elapsed() < Duration::from_secs(5));
    let inner = error.inner_exception().unwrap();
    assert_eq!(inner.message(), "Exception while reading from stream");
    assert!(inner.is_transient());
    assert!(inner.inner_exception().unwrap().is(&ExceptionKind::TimeoutException));
    // The server has stopped it, so the lock is free for others later.
    lock.batch_execute("COMMIT").await.unwrap();
    assert_eq!(db.save_changes_async().await?, 1);
    assert_eq!(database.count("blogs").await, 1);
    Ok(())
}

#[tokio::test]
async fn waiting_can_be_canceled() -> Result<()> {
    let Some((database, db)) = create().await? else { return Ok(()) };
    let lock = lock(&database).await;
    db.blogs.add(blog("a"))?;
    let source = CancellationTokenSource::new();
    source.cancel_after(Duration::from_millis(50))?;
    let start = Instant::now();
    let error = db.save_changes_async_with_token(&source.token()).await.unwrap_err();
    assert!(error.is(&ExceptionKind::OperationCanceledException), "{error}");
    assert!(start.elapsed() < Duration::from_secs(1));

    // The same by dropping the future.
    let dropped = tokio::time::timeout(Duration::from_millis(50), db.save_changes_async()).await;
    assert!(dropped.is_err());
    // Otherwise it could get the lock before the server stops it.
    tokio::time::sleep(Duration::from_millis(500)).await;
    lock.batch_execute("COMMIT").await.unwrap();
    db.blogs.add(blog("b"))?;
    assert_eq!(db.save_changes_async().await?, 2);
    assert_eq!(database.count("blogs").await, 2);
    Ok(())
}

#[tokio::test]
async fn a_query_that_is_dropped_stops_on_the_server() -> Result<()> {
    let Some((database, _)) = create().await? else { return Ok(()) };
    database.execute("DROP TABLE blogs; CREATE VIEW blogs AS SELECT 1 AS blog_id, pg_sleep(60)::text AS url").await;
    let connection = NpgsqlConnection::new(&database.connection_string())?;
    connection.open_async().await?;
    let db = Db::new(DbContextOptionsBuilder::new().use_npgsql_connection(&connection).options())?;
    let start = Instant::now();
    assert!(tokio::time::timeout(Duration::from_millis(50), db.blogs.to_list_async()).await.is_err());
    db.database().begin_transaction_async().await?.commit_async().await?;
    let source = CancellationTokenSource::new();
    source.cancel_after(Duration::from_millis(50))?;
    let error = db.blogs.to_list_async_with_token(&source.token()).await.unwrap_err();
    assert!(error.is(&ExceptionKind::OperationCanceledException));
    // The same connection still works.
    assert!(connection.is_open());
    assert!(db.database().can_connect_async().await?);
    assert!(start.elapsed() < Duration::from_secs(10));
    let sleeping = "SELECT COUNT(*) FROM pg_stat_activity WHERE state = 'active' AND query LIKE '%FROM \"blogs\"%' \
                    AND pid <> pg_backend_pid() AND datname = current_database()";
    let count: i64 = database.raw().await.query_one(sleeping, &[]).await.unwrap().get(0);
    assert_eq!(count, 0);
    Ok(())
}

/// Drops a save after every possible number of polls. The database must have
/// all of its rows or none, and the context must go on working.
#[tokio::test]
async fn a_save_that_is_dropped_is_written_entirely_or_not_at_all() -> Result<()> {
    for in_transaction in [false, true] {
        let Some((database, _)) = create().await? else { return Ok(()) };
        let mut expected = 0;
        for polls in 0..60 {
            let db = Db::new(database.options())?;
            let transaction = match in_transaction {
                true => Some(db.database().begin_transaction_async().await?),
                false => None,
            };
            db.blogs.add_range((0..50).map(|i| blog(&i.to_string())))?;
            let saved = {
                let mut save = std::pin::pin!(db.save_changes_async());
                let mut is_ready = false;
                for _ in 0..polls {
                    is_ready = std::future::poll_fn(|cx| Poll::Ready(save.as_mut().poll(cx).is_ready())).await;
                    if is_ready {
                        break;
                    }
                    tokio::time::sleep(Duration::from_micros(20)).await;
                }
                is_ready
            };
            if let Some(transaction) = transaction {
                transaction.commit_async().await?;
            }
            db.change_tracker().clear();
            db.blogs.add(blog("after"))?;
            db.save_changes_async().await?;
            let count = db.blogs.count_async().await?;
            assert!(count == expected + 51 || (!saved && count == expected + 1), "{count}, {expected}, {saved}");
            expected = count;
        }
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn many_contexts_at_once() -> Result<()> {
    let Some((database, _)) = create().await? else { return Ok(()) };
    let mut settings = database.settings();
    settings.max_pool_size = 3;
    let options: DbContextOptions<Db> = DbContextOptionsBuilder::new().use_npgsql(settings.to_string()).options();
    let tasks: Vec<_> = (0..8)
        .map(|_| {
            let options = options.clone();
            tokio::spawn(async move {
                for _ in 0..10 {
                    let db = Db::new(options.clone())?;
                    db.blogs.add_range([blog("a"), blog("b")])?;
                    db.save_changes_async().await?;
                    db.blogs.to_list_async().await?;
                }
                Ok::<_, rustnet_system::Exception>(())
            })
        })
        .collect();
    for task in tasks {
        task.await.unwrap()?;
    }
    assert_eq!(database.count("blogs").await, 160);
    let sessions =
        "SELECT COUNT(*) FROM pg_stat_activity WHERE datname = current_database() AND pid <> pg_backend_pid()";
    let sessions: i64 = database.raw().await.query_one(sessions, &[]).await.unwrap().get(0);
    assert!(sessions <= 3 + 1, "{sessions}"); // and that of `count`
    Ok(())
}
