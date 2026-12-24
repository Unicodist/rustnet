//! Transactions, savepoints, cancellation and locks.

mod common;

use std::future::Future;
use std::sync::Arc;
use std::task::Poll;
use std::time::{Duration, Instant};

use common::{Lines, TempDatabase};
use rustnet_entity_framework_core::*;
use rustnet_entity_framework_core_sqlite::*;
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

async fn create() -> Result<(TempDatabase, Db)> {
    let database = TempDatabase::new();
    let db = Db::new(database.options())?;
    db.database().ensure_created_async().await?;
    Ok((database, db))
}

#[tokio::test]
async fn commit_and_roll_back() -> Result<()> {
    let (database, db) = create().await?;
    assert!(db.database().current_transaction().is_none());
    let transaction = db.database().begin_transaction_async().await?;
    assert_ne!(transaction.transaction_id(), Guid::default());
    assert_eq!(db.database().current_transaction().unwrap().transaction_id(), transaction.transaction_id());
    assert_eq!(
        db.database().begin_transaction_async().await.unwrap_err().message(),
        "The connection is already in a transaction and cannot participate in another transaction."
    );
    db.blogs.add(blog("a"))?;
    db.save_changes_async().await?;
    assert_eq!(database.count("blogs"), 0, "not visible to others yet");
    assert_eq!(db.blogs.to_list_async().await?.len(), 1);
    transaction.commit_async().await?;
    assert_eq!(database.count("blogs"), 1);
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
    assert_eq!(database.count("blogs"), 1);
    // As in .NET, the context still has the entity, whose key is free again.
    db.change_tracker().clear();

    let transaction = db.database().begin_transaction_async().await?;
    db.blogs.add(blog("c"))?;
    db.save_changes_async().await?;
    drop(transaction);
    assert!(db.database().current_transaction().is_none());
    // The next operation comes after the roll back.
    let db = Db::new(database.options())?;
    db.blogs.add(blog("d"))?;
    db.save_changes_async().await?;
    assert_eq!(database.count("blogs"), 2);

    let _transaction = db.database().begin_transaction_async().await?;
    db.database().commit_transaction_async().await?;
    assert_eq!(
        db.database().rollback_transaction_async().await.unwrap_err().message(),
        "The connection does not have any active transactions."
    );
    Ok(())
}

#[tokio::test]
async fn a_context_that_is_dropped_first_rolls_back() -> Result<()> {
    let (database, db) = create().await?;
    let transaction = db.database().begin_transaction_async().await?;
    db.blogs.add(blog("a"))?;
    db.save_changes_async().await?;
    drop(db);
    drop(transaction);
    let db = Db::new(database.options())?;
    db.blogs.add_range([blog("b"), blog("c")])?;
    db.save_changes_async().await?;
    assert_eq!(database.count("blogs"), 2);
    Ok(())
}

#[tokio::test]
async fn savepoints() -> Result<()> {
    let (database, db) = create().await?;
    let transaction = db.database().begin_transaction_async().await?;
    assert!(transaction.supports_savepoints());
    db.blogs.add(blog("a"))?;
    db.save_changes_async().await?;
    transaction.create_savepoint_async("before \"b\"").await?;
    db.blogs.add(blog("b"))?;
    db.save_changes_async().await?;
    transaction.rollback_to_savepoint_async("before \"b\"").await?;
    transaction.release_savepoint_async("before \"b\"").await?;
    assert!(transaction.release_savepoint_async("other").await.is_err());
    transaction.commit_async().await?;
    assert_eq!(database.count("blogs"), 1);
    Ok(())
}

#[tokio::test]
async fn a_failed_save_leaves_the_transaction_as_it_was() -> Result<()> {
    let (database, _) = create().await?;
    let lines = Lines::default();
    let options = DbContextOptionsBuilder::new()
        .use_sqlite(database.connection_string())
        .use_logger_factory(Arc::new(lines.clone()))
        .options();
    let db = Db::new(options)?;
    let transaction = db.database().begin_transaction_async().await?;
    db.blogs.add(Blog { blog_id: 1, url: "a".into() })?;
    db.save_changes_async().await?;
    db.change_tracker().clear();

    db.blogs.add(blog("b"))?;
    db.blogs.add(Blog { blog_id: 1, url: "c".into() })?;
    lines.take("");
    let error = db.save_changes_async().await.unwrap_err();
    assert!(error.is(&ExceptionKind::DbUpdateException));
    let log = lines.take("Database.Command");
    assert!(log[0].starts_with("Executed DbCommand (0ms) [Parameters=[@p0='?' (Size = 1)], CommandType='Text'"));
    assert!(log[1].starts_with(
        "Failed executing DbCommand [Parameters=[@p0='?' (DbType = Int32), @p1='?' (Size = 1)], CommandType='Text'"
    ));

    // Repeating the save after fixing the mistake works.
    let failed = db.failed_entries(&error);
    failed[0].downcast::<Blog>().unwrap().entity().write().blog_id = 7;
    assert_eq!(db.save_changes_async().await?, 2);
    transaction.commit_async().await?;
    assert_eq!(database.count("blogs"), 3);
    Ok(())
}

#[tokio::test]
async fn a_save_that_is_not_accepted_can_be_repeated_after_a_roll_back() -> Result<()> {
    let (database, db) = create().await?;
    let entity = db.blogs.add(blog("a"))?.entity();
    let transaction = db.database().begin_transaction_async().await?;
    db.save_changes_async_accepting(false).await?;
    transaction.rollback_async().await?;
    assert_eq!(database.count("blogs"), 0);
    db.save_changes_async().await?;
    assert_eq!(database.count("blogs"), 1);
    let id = entity.read().blog_id;
    assert!(Db::new(database.options())?.blogs.find_async(id).await?.is_some());
    Ok(())
}

#[tokio::test]
async fn the_database_can_end_a_transaction() -> Result<()> {
    let (database, db) = create().await?;
    database
        .raw()
        .execute_batch(
            "CREATE TRIGGER stop BEFORE INSERT ON blogs WHEN NEW.url = 'stop' BEGIN SELECT RAISE(ROLLBACK, 'no'); END",
        )
        .unwrap();
    let transaction = db.database().begin_transaction_async().await?;
    db.blogs.add(blog("a"))?;
    db.save_changes_async().await?;
    let stop = db.blogs.add(blog("stop"))?;
    let error = db.save_changes_async().await.unwrap_err();
    assert_eq!(error.inner_exception().unwrap().message(), "SQLite Error 19: 'no'.");
    // What follows must not be written on its own.
    stop.set_state(EntityState::Detached)?;
    db.blogs.add(blog("b"))?;
    assert!(db.save_changes_async().await.is_err());
    assert!(transaction.commit_async().await.is_err());
    // Rolling back is what an error handler does, and the context goes on.
    transaction.rollback_async().await?;
    assert!(transaction.rollback_async().await.is_err(), "only once");
    assert!(db.database().current_transaction().is_none());
    db.change_tracker().clear();
    db.blogs.add(blog("c"))?;
    db.save_changes_async().await?;
    assert_eq!(database.count("blogs"), 1);
    db.database().begin_transaction_async().await?.commit_async().await?;
    Ok(())
}

#[tokio::test]
async fn writers_wait_for_each_other() -> Result<()> {
    let (database, first) = create().await?;
    let transaction = first.database().begin_transaction_async().await?;
    let second = Db::new(database.options())?;
    // Reading doesn't wait.
    assert_eq!(second.blogs.to_list_async().await?.len(), 0);
    second.blogs.add(blog("a"))?;
    let save = second.save_changes_async();
    tokio::pin!(save);
    // The test has one thread, which the waiting connection doesn't block.
    tokio::time::timeout(Duration::from_millis(50), &mut save).await.unwrap_err();
    transaction.commit_async().await?;
    assert_eq!(save.await?, 1);
    Ok(())
}

#[tokio::test]
async fn waiting_ends_with_the_timeout() -> Result<()> {
    let (database, first) = create().await?;
    let _transaction = first.database().begin_transaction_async().await?;
    let options = DbContextOptionsBuilder::new()
        .use_sqlite_with(database.connection_string(), |o| o.command_timeout(1))
        .options();
    let second = Db::new(options)?;
    second.blogs.add(blog("a"))?;
    let start = Instant::now();
    let error = second.save_changes_async().await.unwrap_err();
    assert!(start.elapsed() >= Duration::from_millis(990));
    assert_eq!(error.inner_exception().unwrap().message(), "SQLite Error 5: 'database is locked'.");
    Ok(())
}

#[tokio::test]
async fn waiting_can_be_canceled() -> Result<()> {
    let (database, first) = create().await?;
    let transaction = first.database().begin_transaction_async().await?;
    let second = Db::new(database.options())?;
    second.blogs.add(blog("a"))?;
    let source = CancellationTokenSource::new();
    source.cancel_after(Duration::from_millis(30))?;
    let start = Instant::now();
    let error = second.save_changes_async_with_token(&source.token()).await.unwrap_err();
    assert!(error.is(&ExceptionKind::OperationCanceledException), "{error}");
    assert!(start.elapsed() < Duration::from_secs(10));

    // The same by dropping the future.
    let dropped = tokio::time::timeout(Duration::from_millis(30), second.save_changes_async()).await;
    assert!(dropped.is_err());
    transaction.commit_async().await?;
    second.blogs.add(blog("b"))?;
    assert_eq!(second.save_changes_async().await?, 2);
    assert_eq!(database.count("blogs"), 2);
    Ok(())
}

#[tokio::test]
async fn a_query_that_is_dropped_stops() -> Result<()> {
    let (database, _) = create().await?;
    // A view whose rows take forever to compute.
    database
        .raw()
        .execute_batch(
            "DROP TABLE blogs;
             CREATE VIEW blogs AS WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n)
             SELECT COUNT(*) AS blog_id, '' AS url FROM n;",
        )
        .unwrap();
    let connection = SqliteConnection::new(&database.connection_string())?;
    connection.open_async().await?;
    let db = Db::new(DbContextOptionsBuilder::new().use_sqlite_connection(&connection).options())?;
    let dropped = tokio::time::timeout(Duration::from_millis(50), db.blogs.to_list_async()).await;
    assert!(dropped.is_err());
    let source = CancellationTokenSource::new();
    source.cancel_after(Duration::from_millis(50))?;
    let error = db.blogs.to_list_async_with_token(&source.token()).await.unwrap_err();
    assert!(error.is(&ExceptionKind::OperationCanceledException));
    // The connection still works.
    db.database().begin_transaction_async().await?.commit_async().await?;
    Ok(())
}

/// Drops a save after every possible number of polls. The database must have
/// all of its rows or none, and the context must go on working.
#[tokio::test]
async fn a_save_that_is_dropped_is_written_entirely_or_not_at_all() -> Result<()> {
    for in_transaction in [false, true] {
        let (database, _) = create().await?;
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
                    std::thread::sleep(Duration::from_micros(20));
                }
                is_ready
            };
            if let Some(transaction) = transaction {
                // What was done before the save is still there.
                transaction.commit_async().await?;
            }
            db.change_tracker().clear();
            db.blogs.add(blog("after"))?;
            db.save_changes_async().await?;
            let count = database.count("blogs");
            // It can be complete although nobody waited for the answer.
            assert!(count == expected + 51 || (!saved && count == expected + 1), "{count}, {expected}, {saved}");
            expected = count;
        }
    }
    Ok(())
}

/// The commit was sent, but nobody has waited for the answer.
#[tokio::test]
async fn a_context_goes_on_after_a_commit_that_was_dropped() -> Result<()> {
    let (database, db) = create().await?;
    let transaction = db.database().begin_transaction_async().await?;
    db.blogs.add(blog("a"))?;
    db.save_changes_async().await?;
    {
        let mut commit = std::pin::pin!(transaction.commit_async());
        std::future::poll_fn(|cx| Poll::Ready(commit.as_mut().poll(cx).is_ready())).await;
        while database.count("blogs") == 0 {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    // It must not say that the changes were rolled back.
    let error = transaction.rollback_async().await.unwrap_err();
    assert_eq!(error.message(), "This transaction has completed; it is no longer usable.");
    assert!(db.database().current_transaction().is_none());
    db.blogs.add(blog("b"))?;
    db.save_changes_async().await?;
    assert_eq!(database.count("blogs"), 2);

    // Deleting the database doesn't mind either.
    let transaction = db.database().begin_transaction_async().await?;
    db.blogs.add(blog("c"))?;
    db.save_changes_async().await?;
    {
        let mut commit = std::pin::pin!(transaction.commit_async());
        std::future::poll_fn(|cx| Poll::Ready(commit.as_mut().poll(cx).is_ready())).await;
        while database.count("blogs") == 2 {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    assert!(db.database().ensure_deleted_async().await?);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn many_contexts_at_once() -> Result<()> {
    let (database, _) = create().await?;
    let tasks: Vec<_> = (0..8)
        .map(|_| {
            let options = database.options::<Db>();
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
    assert_eq!(database.count("blogs"), 160);
    Ok(())
}
