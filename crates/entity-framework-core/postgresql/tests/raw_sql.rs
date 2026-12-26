//! What SQL of the application needs from the driver. What it has in common
//! with SQLite is tested in `sqlite/tests/raw_sql.rs`.

mod common;

use common::TempDatabase;
use rustnet_entity_framework_core::*;
use rustnet_entity_framework_core_postgresql::*;
use rustnet_system::{DateTime, DateTimeKind, Result};

#[derive(Entity, Default, Debug, Clone, PartialEq)]
struct Note {
    id: i32,
    text: String,
    created: Option<DateTime>,
}

#[derive(DbContext)]
struct Db {
    context: DbContext,
    notes: DbSet<Note>,
}

async fn context(database: &TempDatabase, settings: &str) -> Result<Db> {
    let connection_string = format!("{};{settings}", database.connection_string());
    let db = Db::new(DbContextOptionsBuilder::new().use_npgsql(connection_string).options())?;
    db.database().ensure_created_async().await?;
    Ok(db)
}

#[tokio::test]
async fn prepared_statements() -> Result<()> {
    let Some(database) = TempDatabase::create().await else { return Ok(()) };
    let db = context(&database, "Max Auto Prepare=10;Auto Prepare Min Usages=2;Maximum Pool Size=1").await?;
    db.notes.add_range(["a", "b"].map(|text| Note { text: text.into(), ..Default::default() }))?;
    db.save_changes_async().await?;
    for run in 0..8 {
        let text = if run % 2 == 0 { "a" } else { "b" };
        let notes = db.notes.from_sql(sql!("SELECT text, created, id FROM notes WHERE text = {text}")).as_no_tracking();
        let expected = Note { id: 1 + run % 2, text: text.into(), created: None };
        assert_eq!(notes.to_array_async().await?, std::slice::from_ref(&expected), "{run}");
        let mut notes = notes.as_async_enumerable();
        assert_eq!(notes.next_async().await.unwrap()?, expected);
        drop(notes);
        // Two statements whose answers come together.
        let script = sql!("UPDATE notes SET text = text; SELECT id, 0 AS more, text, created FROM notes ORDER BY id");
        assert_eq!(db.notes.from_sql(script).as_no_tracking().to_array_async().await?.len(), 2, "{run}");
        assert_eq!(
            db.database().sql_query::<i32>(sql!("SELECT id FROM notes ORDER BY id")).to_array_async().await?,
            [1, 2]
        );
    }
    // Another connection changes the table.
    database
        .execute("ALTER TABLE notes ADD COLUMN extra int; ALTER TABLE notes ALTER COLUMN text TYPE varchar(9)")
        .await;
    for _ in 0..3 {
        let notes = db.notes.from_sql(sql!("SELECT text, created, id FROM notes WHERE text = {\"a\"}"));
        assert_eq!(notes.to_array_async().await?.len(), 1);
    }
    Ok(())
}

/// A script does everything or nothing, also if the driver finds the mistake.
#[tokio::test]
async fn scripts_that_the_driver_refuses() -> Result<()> {
    let Some(database) = TempDatabase::create().await else { return Ok(()) };
    let db = context(&database, "Maximum Pool Size=1").await?;
    let local = DateTime::new(2024, 1, 2)?;
    let utc = local.specify_kind(DateTimeKind::Utc);
    let insert = |created: DateTime| {
        sql!(
            "INSERT INTO notes (text) VALUES ('first');
             INSERT INTO notes (text, created) VALUES ('second', {created});
             INSERT INTO notes (text) VALUES ('third')"
        )
    };
    let count = || async { db.notes.count_async().await };
    for _ in 0..2 {
        let error = db.database().execute_sql_async(insert(local)).await.unwrap_err();
        assert!(error.message().contains("only UTC is supported"), "{error}");
        assert_eq!(count().await?, 0);
        let missing = "INSERT INTO notes (text) VALUES ('first'); SELECT 1 AS other, 2 AS another";
        let error = db.database().sql_query_raw::<i32>(missing, ()).to_list_async().await.unwrap_err();
        assert!(error.message().contains("was not present"), "{error}");
        assert_eq!(count().await?, 0);
    }
    assert_eq!(db.database().execute_sql_async(insert(utc)).await?, 3);
    // A transaction goes on: the driver has sent nothing wrong.
    let transaction = db.database().begin_transaction_async().await?;
    db.database().execute_sql_async(insert(local)).await.unwrap_err();
    assert_eq!(count().await?, 4);
    transaction.rollback_async().await?;
    assert_eq!(count().await?, 3);
    Ok(())
}

/// A query that starts again returns no row twice.
#[tokio::test]
async fn rows_come_once() -> Result<()> {
    let Some(database) = TempDatabase::create().await else { return Ok(()) };
    let db = context(&database, "Max Auto Prepare=10;Auto Prepare Min Usages=1;Maximum Pool Size=1").await?;
    // The error that a prepared statement also causes if its table has changed.
    database
        .execute(
            "CREATE FUNCTION fail() RETURNS int LANGUAGE plpgsql VOLATILE AS
             $$ BEGIN RAISE EXCEPTION 'no' USING ERRCODE = '0A000'; END $$",
        )
        .await;
    let sql = "SELECT CASE WHEN n = 50 THEN fail() ELSE n END AS value FROM generate_series(1, 60) n";
    for _ in 0..3 {
        let mut values = db.database().sql_query_raw::<i32>(sql, ()).as_async_enumerable();
        let mut seen = Vec::new();
        while let Some(value) = values.next_async().await {
            match value {
                Ok(value) => seen.push(value),
                Err(error) => assert_eq!(error.sql_state(), Some(PostgresErrorCodes::FEATURE_NOT_SUPPORTED)),
            }
        }
        assert_eq!(seen, (1..50).collect::<Vec<_>>());
    }
    Ok(())
}
