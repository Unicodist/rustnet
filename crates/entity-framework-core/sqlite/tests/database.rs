//! Creating and deleting databases, connections and the pool.

mod common;

use common::TempDatabase;
use rustnet_entity_framework_core::*;
use rustnet_entity_framework_core_sqlite::*;
use rustnet_extensions_dependency_injection::*;
use rustnet_system::{ExceptionKind, Guid, Result};

#[derive(Debug, Entity, Default)]
struct Blog {
    blog_id: i32,
    #[max_length(200)]
    url: String,
    rating: Option<f64>,
}

#[derive(Debug, Entity, Default)]
#[table("lines", schema = "sales")]
struct OrderLine {
    note: Option<String>,
    #[key]
    order_id: i64,
    #[key]
    line: i32,
}

#[derive(Debug, Entity, Default)]
struct Tag {
    id: Guid,
    #[column(type_name = "varchar(20)")]
    name: String,
}

#[derive(DbContext)]
struct Db {
    context: DbContext,
    blogs: DbSet<Blog>,
    #[allow(dead_code)]
    order_lines: DbSet<OrderLine>,
    #[allow(dead_code)]
    tags: DbSet<Tag>,
}

fn memory() -> DbContextOptions<Db> {
    DbContextOptionsBuilder::new().use_sqlite("Data Source=:memory:").options()
}

#[tokio::test]
async fn create_script() -> Result<()> {
    let db = Db::new(memory())?;
    assert_eq!(
        db.database().generate_create_script()?,
        r#"CREATE TABLE "blogs" (
    "blog_id" INTEGER NOT NULL CONSTRAINT "PK_blogs" PRIMARY KEY AUTOINCREMENT,
    "url" TEXT NOT NULL,
    "rating" REAL NULL
);

CREATE TABLE "lines" (
    "order_id" INTEGER NOT NULL,
    "line" INTEGER NOT NULL,
    "note" TEXT NULL,
    CONSTRAINT "PK_lines" PRIMARY KEY ("order_id", "line")
);

CREATE TABLE "tags" (
    "id" TEXT NOT NULL CONSTRAINT "PK_tags" PRIMARY KEY,
    "name" varchar(20) NOT NULL
);

"#
    );
    assert!(db.database().is_relational());
    assert_eq!(db.database().get_connection_string()?, "Data Source=:memory:");
    Ok(())
}

#[tokio::test]
async fn files_are_created_and_deleted() -> Result<()> {
    let database = TempDatabase::new();
    let db = Db::new(database.options())?;
    let facade = db.database();
    assert!(!facade.can_connect_async().await?);
    assert!(!facade.ensure_deleted_async().await?);
    assert!(!database.path().exists());

    assert!(facade.ensure_created_async().await?);
    assert!(!facade.ensure_created_async().await?);
    assert!(facade.can_connect_async().await?);
    let mode: String = database.raw().query_row("PRAGMA journal_mode", [], |row| row.get(0)).unwrap();
    assert_eq!(mode, "wal");
    db.blogs.add(Blog::default())?;
    db.save_changes_async().await?;

    assert!(facade.ensure_deleted_async().await?);
    assert_eq!(std::fs::read_dir(database.path().parent().unwrap()).unwrap().count(), 0);
    // The pool doesn't bring the old database back.
    assert!(facade.ensure_created_async().await?);
    assert!(db.blogs.to_list_async().await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn a_file_that_was_deleted_by_hand_is_created_again() -> Result<()> {
    let database = TempDatabase::new();
    Db::new(database.options())?.database().ensure_created_async().await?;
    if cfg!(windows) {
        return Ok(()); // the pool keeps the file open there
    }
    std::fs::remove_file(database.path()).unwrap();
    assert!(Db::new(database.options())?.database().ensure_created_async().await?);
    assert_eq!(database.count("blogs"), 0);
    Ok(())
}

#[tokio::test]
async fn tables_are_created_in_an_empty_database_only() -> Result<()> {
    let database = TempDatabase::new();
    std::fs::write(database.path(), []).unwrap();
    assert!(Db::new(database.options())?.database().ensure_created_async().await?);

    let database = TempDatabase::new();
    database.raw().execute_batch("CREATE TABLE other (x)").unwrap();
    assert!(!Db::new(database.options())?.database().ensure_created_async().await?);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn only_one_of_many_creates_the_tables() -> Result<()> {
    // Several times, because turning on write-ahead logging can fail without
    // waiting when two do it at the same moment.
    for _ in 0..30 {
        let database = TempDatabase::new();
        let tasks: Vec<_> = (0..8)
            .map(|_| {
                let options = database.options();
                tokio::spawn(async move { Db::new(options)?.database().ensure_created_async().await })
            })
            .collect();
        for task in tasks {
            task.await.unwrap()?;
        }
        assert_eq!(database.count("blogs"), 0);
    }
    Ok(())
}

#[tokio::test]
async fn a_connection_to_a_deleted_file_is_not_used_again() -> Result<()> {
    if cfg!(windows) {
        return Ok(()); // a file that is open can't be deleted there
    }
    let database = TempDatabase::new();
    let first = Db::new(database.options())?;
    first.database().ensure_created_async().await?;
    first.database().open_connection_async().await?;
    first.blogs.add(Blog::default())?;
    first.save_changes_async().await?;

    let second = Db::new(database.options())?;
    assert!(second.database().ensure_deleted_async().await?);
    assert!(second.database().ensure_created_async().await?);
    drop(first);
    let third = Db::new(database.options())?;
    assert_eq!(third.blogs.to_list_async().await?.len(), 0);
    third.blogs.add(Blog::default())?;
    third.save_changes_async().await?;
    assert_eq!(database.count("blogs"), 1);
    Ok(())
}

#[tokio::test]
async fn a_file_can_be_deleted_while_the_context_keeps_it_open() -> Result<()> {
    for options in ["", ";Pooling=False", ";Mode=ReadWrite"] {
        let database = TempDatabase::new();
        std::fs::write(database.path(), []).unwrap();
        let text = database.connection_string() + options;
        let db = Db::new(DbContextOptionsBuilder::new().use_sqlite(text).options())?;
        db.database().open_connection_async().await?;
        assert!(db.database().ensure_created_async().await?);
        assert!(db.database().ensure_deleted_async().await?);
        assert_eq!(std::fs::read_dir(database.path().parent().unwrap()).unwrap().count(), 0, "{options}");
        assert!(!db.database().can_connect_async().await?);
        if options.contains("ReadWrite") {
            continue; // it doesn't create files
        }
        assert!(db.database().ensure_created_async().await?);
        let mode: String = database.raw().query_row("PRAGMA journal_mode", [], |row| row.get(0)).unwrap();
        assert_eq!(mode, "wal");
        db.blogs.add(Blog::default())?;
        db.save_changes_async().await?;
        db.database().close_connection()?;
        assert_eq!(database.count("blogs"), 1);
    }
    Ok(())
}

#[tokio::test]
async fn a_damaged_file_can_be_deleted() -> Result<()> {
    let database = TempDatabase::new();
    std::fs::write(database.path(), [0xA5; 4096]).unwrap();
    let db = Db::new(database.options())?;
    let error = db.database().ensure_created_async().await.unwrap_err();
    assert_eq!(error.sqlite_error_code(), Some(26));
    assert!(db.database().ensure_deleted_async().await?);
    assert!(db.database().ensure_created_async().await?);
    Ok(())
}

#[tokio::test]
async fn a_data_source_that_needs_quotes_in_the_connection_string() -> Result<()> {
    let mut builder = SqliteConnectionStringBuilder::new();
    builder.data_source = format!("={}", Guid::new_guid());
    let options = DbContextOptionsBuilder::new().use_sqlite(builder.to_string()).options();
    let db = Db::new(options)?;
    assert!(db.database().ensure_created_async().await?);
    let exists = std::path::Path::new(&builder.data_source).exists();
    assert!(db.database().ensure_deleted_async().await?);
    assert!(exists && !std::path::Path::new(&builder.data_source).exists());
    // The pool was cleared too.
    assert!(db.database().ensure_created_async().await?);
    assert!(db.database().ensure_deleted_async().await?);
    Ok(())
}

#[derive(DbContext)]
struct BrokenDb {
    context: DbContext,
    #[allow(dead_code)]
    blogs: DbSet<Blog>,
    #[allow(dead_code)]
    tags: DbSet<Tag>,
}

impl BrokenDb {
    fn on_model_creating(model: &mut ModelBuilder) -> Result<()> {
        model.entity::<Tag>().property(|t| t.name).has_column_type("not a type)");
        Ok(())
    }
}

#[tokio::test]
async fn all_tables_are_created_or_none() -> Result<()> {
    let database = TempDatabase::new();
    let broken = BrokenDb::new(database.options())?;
    assert!(broken.database().ensure_created_async().await.is_err());
    let transaction = broken.database().begin_transaction_async().await?;
    assert!(broken.database().ensure_created_async().await.is_err());
    transaction.commit_async().await?;
    let db = Db::new(database.options())?;
    let transaction = db.database().begin_transaction_async().await?;
    assert!(db.database().ensure_created_async().await?, "there are no tables yet");
    transaction.commit_async().await?;
    assert_eq!(database.count("blogs"), 0);
    Ok(())
}

#[tokio::test]
async fn deleting_a_shared_database_in_memory() -> Result<()> {
    for _ in 0..50 {
        let text = format!("Data Source={};Mode=Memory;Cache=Shared", Guid::new_guid());
        let db = Db::new(DbContextOptionsBuilder::new().use_sqlite(text).options())?;
        db.database().open_connection_async().await?;
        assert!(db.database().ensure_created_async().await?);
        assert!(db.database().ensure_deleted_async().await?);
        assert!(db.database().ensure_created_async().await?, "the old tables are gone");
    }
    Ok(())
}

#[tokio::test]
async fn a_shared_connection_stays_open_until_the_last_context_is_done() -> Result<()> {
    let connection = SqliteConnection::new("Data Source=:memory:")?;
    let options: DbContextOptions<Db> = DbContextOptionsBuilder::new().use_sqlite_connection(&connection).options();
    let (a, b) = (Db::new(options.clone())?, Db::new(options)?);
    let transaction = a.database().begin_transaction_async().await?;
    b.database().open_connection_async().await?;
    transaction.commit_async().await?;
    assert!(connection.is_open());
    assert!(b.database().ensure_created_async().await?);
    assert_eq!(a.blogs.to_list_async().await?.len(), 0);

    // Closed by the application, then opened again by the next operation.
    connection.close();
    assert!(!connection.is_open());
    assert!(b.database().ensure_created_async().await?);
    assert!(connection.is_open(), "`b` still wants it open");
    b.database().close_connection()?;
    assert!(!connection.is_open());

    // What the application opens, only the application closes.
    a.database().open_connection_async().await?;
    connection.open_async().await?;
    a.database().close_connection()?;
    assert!(connection.is_open());
    connection.close();
    assert!(!connection.is_open());
    Ok(())
}

#[tokio::test]
async fn a_database_in_memory_lives_as_long_as_its_connection() -> Result<()> {
    let db = Db::new(memory())?;
    db.database().ensure_created_async().await?;
    let error = db.blogs.to_list_async().await.unwrap_err();
    assert_eq!(error.message(), "SQLite Error 1: 'no such table: blogs'.");
    assert_eq!(error.sqlite_error_code(), Some(1));

    db.database().open_connection_async().await?;
    db.database().ensure_created_async().await?;
    db.blogs.add(Blog::default())?;
    db.save_changes_async().await?;
    assert!(!db.database().ensure_created_async().await?);
    assert!(Db::new(memory())?.blogs.to_list_async().await.is_err(), "another database");

    // Deleting it leaves an empty one, and the connection open.
    assert!(db.database().ensure_deleted_async().await?);
    assert!(db.database().ensure_created_async().await?);
    assert!(Db::new(memory())?.blogs.to_list_async().await.is_err());
    db.database().close_connection()?;
    db.database().close_connection()?; // too often does nothing
    assert!(db.blogs.to_list_async().await.is_err());
    Ok(())
}

#[tokio::test]
async fn contexts_share_a_connection() -> Result<()> {
    let connection = SqliteConnection::new("Data Source=:memory:")?;
    connection.open_async().await?;
    let options: DbContextOptions<Db> = DbContextOptionsBuilder::new().use_sqlite_connection(&connection).options();
    Db::new(options.clone())?.database().ensure_created_async().await?;
    let db = Db::new(options.clone())?;
    db.blogs.add(Blog::default())?;
    db.save_changes_async().await?;
    drop(db);
    assert!(connection.is_open());
    assert_eq!(Db::new(options.clone())?.blogs.to_list_async().await?.len(), 1);

    let (a, b) = (Db::new(options.clone())?, Db::new(options)?);
    let transaction = a.database().begin_transaction_async().await?;
    let error = b.database().begin_transaction_async().await.unwrap_err();
    assert_eq!(error.message(), "SqliteConnection does not support nested transactions.");
    // The failure didn't end the transaction of the other one.
    a.blogs.add(Blog::default())?;
    a.save_changes_async().await?;
    transaction.commit_async().await?;
    assert_eq!(b.blogs.to_list_async().await?.len(), 2);
    connection.close();
    assert!(!connection.is_open());
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_shared_cache_shares_a_database_in_memory() -> Result<()> {
    let text = format!("Data Source={}?#%;Mode=Memory;Cache=Shared", Guid::new_guid());
    let keep_alive = SqliteConnection::new(&text)?;
    keep_alive.open_async().await?;
    let options: DbContextOptions<Db> = DbContextOptionsBuilder::new().use_sqlite(text).options();
    Db::new(options.clone())?.database().ensure_created_async().await?;
    let tasks: Vec<_> = (0..8)
        .map(|_| {
            let options = options.clone();
            tokio::spawn(async move {
                for _ in 0..5 {
                    let db = Db::new(options.clone())?;
                    db.blogs.add_range([Blog::default(), Blog::default()])?;
                    db.save_changes_async().await?;
                }
                Ok::<_, rustnet_system::Exception>(())
            })
        })
        .collect();
    for task in tasks {
        task.await.unwrap()?;
    }
    assert_eq!(Db::new(options)?.blogs.to_list_async().await?.len(), 80);
    Ok(())
}

#[tokio::test]
async fn open_modes() -> Result<()> {
    let database = TempDatabase::new();
    let options = |mode: &str| -> DbContextOptions<Db> {
        DbContextOptionsBuilder::new().use_sqlite(database.connection_string() + ";Mode=" + mode).options()
    };
    let error = Db::new(options("ReadWrite"))?.database().ensure_created_async().await.unwrap_err();
    assert!(error.message().starts_with("SQLite Error 14: 'unable to open database file"));
    assert_eq!(error.sqlite_error_code(), Some(14));
    Db::new(options("ReadWriteCreate"))?.database().ensure_created_async().await?;

    let db = Db::new(options("ReadOnly"))?;
    assert!(!db.database().ensure_created_async().await?);
    assert_eq!(db.blogs.to_list_async().await?.len(), 0);
    db.blogs.add(Blog::default())?;
    let error = db.save_changes_async().await.unwrap_err();
    assert_eq!(error.inner_exception().unwrap().sqlite_error_code(), Some(8));
    Ok(())
}

#[tokio::test]
async fn mistakes_in_the_connection_string_are_errors_of_new() -> Result<()> {
    let options = DbContextOptionsBuilder::new().use_sqlite("blogs.db").options();
    let error = Db::new(options).err().unwrap();
    assert!(error.is(&ExceptionKind::ArgumentException));
    Ok(())
}

#[tokio::test]
async fn services() -> Result<()> {
    let database = TempDatabase::new();
    let mut services = ServiceCollection::new();
    services.add_sqlite::<Db>(database.connection_string());
    let provider = services.build_service_provider()?;
    let scope = provider.create_scope();
    let db = scope.service_provider().get_required_service::<Db>()?;
    assert!(db.database().ensure_created_async().await?);
    assert_eq!(db.database().provider_name(), "rustnet-entity-framework-core-sqlite");
    Ok(())
}

#[derive(Entity)]
struct SameColumns {
    id: i32,
    name: String,
    #[column("NAME")]
    other: String,
}

#[derive(DbContext)]
struct SameColumnsContext {
    context: DbContext,
    #[allow(dead_code)]
    rows: DbSet<SameColumns>,
}

#[derive(DbContext)]
struct SameTablesContext {
    context: DbContext,
    #[allow(dead_code)]
    blogs: DbSet<Blog>,
    #[allow(dead_code)]
    tags: DbSet<Tag>,
}

impl SameTablesContext {
    fn on_model_creating(model: &mut ModelBuilder) -> Result<()> {
        model.entity::<Tag>().to_table_with_schema("Blogs", "other");
        Ok(())
    }
}

#[derive(DbContext)]
struct GeneratedKeysContext {
    context: DbContext,
    #[allow(dead_code)]
    lines: DbSet<OrderLine>,
}

impl GeneratedKeysContext {
    fn on_model_creating(model: &mut ModelBuilder) -> Result<()> {
        model.entity::<OrderLine>().property(|l| l.line).value_generated_on_add();
        Ok(())
    }
}

#[test]
fn models_that_sqlite_cannot_store() {
    fn error<T: IDbContext>() -> String {
        let options = DbContextOptionsBuilder::new().use_sqlite("Data Source=:memory:").options();
        T::from_options(options).err().unwrap().message().to_owned()
    }
    assert!(
        error::<SameColumnsContext>()
            .starts_with("'SameColumns.name' and 'SameColumns.other' are both mapped to column 'NAME' in 'rows'")
    );
    assert!(error::<SameTablesContext>().starts_with(
        "The table 'Blogs' cannot be used for entity type 'Tag' since it is being used for entity type 'Blog'"
    ));
    assert!(error::<GeneratedKeysContext>().starts_with(
        "The entity type 'OrderLine' has composite key '{'order_id', 'line'}' which is configured to use generated"
    ));
}

#[derive(Debug, Entity, Default)]
#[table("blogs")]
struct BlogWithNote {
    #[key]
    blog_id: i32,
    note: String,
}

#[derive(DbContext)]
struct NewerDb {
    context: DbContext,
    blogs: DbSet<BlogWithNote>,
}

#[tokio::test]
async fn a_missing_column_is_an_error() -> Result<()> {
    let database = TempDatabase::new();
    let db = Db::new(database.options())?;
    db.database().ensure_created_async().await?;
    db.blogs.add(Blog::default())?;
    db.save_changes_async().await?;
    let error = NewerDb::new(database.options())?.blogs.to_list_async().await.unwrap_err();
    assert!(error.message().contains("no such column: "), "{error}");
    Ok(())
}

#[tokio::test]
async fn a_context_does_not_write_in_the_transaction_of_another() -> Result<()> {
    let connection = SqliteConnection::new("Data Source=:memory:")?;
    connection.open_async().await?;
    let options: DbContextOptions<Db> = DbContextOptionsBuilder::new().use_sqlite_connection(&connection).options();
    let (a, b) = (Db::new(options.clone())?, Db::new(options)?);
    a.database().ensure_created_async().await?;
    let transaction = a.database().begin_transaction_async().await?;
    assert!(b.blogs.to_list_async().await.is_err());
    assert!(b.database().ensure_created_async().await.is_err());
    assert!(b.database().ensure_deleted_async().await.is_err());
    b.blogs.add(Blog::default())?;
    let error = b.save_changes_async().await.unwrap_err();
    let message = "Execute requires the command to have a transaction object";
    assert!(error.inner_exception().unwrap().message().starts_with(message), "{error}");
    transaction.rollback_async().await?;
    assert_eq!(b.save_changes_async().await?, 1);
    assert_eq!(a.blogs.to_list_async().await?.len(), 1);
    Ok(())
}

#[tokio::test]
async fn uris() -> Result<()> {
    for query in ["", "?mode=rwc", "?cache=private&mode=rwc"] {
        let database = TempDatabase::new();
        // `file:///C:/...` on Windows.
        let path = database.path().display().to_string().replace('\\', "/");
        let text = format!("Data Source=file:///{}{query}", path.trim_start_matches('/'));
        let db = Db::new(DbContextOptionsBuilder::new().use_sqlite(text).options())?;
        assert!(!db.database().can_connect_async().await?);
        assert!(db.database().ensure_created_async().await?, "{query}");
        assert!(db.database().can_connect_async().await?);
        assert_eq!(database.count("blogs"), 0);
        assert!(db.database().ensure_deleted_async().await?);
        assert!(!database.path().exists());
    }
    Ok(())
}

#[tokio::test]
async fn the_pool_knows_a_file_by_all_its_names() -> Result<()> {
    let database = TempDatabase::new();
    let name = |path: &str| {
        let path = database.path().parent().unwrap().join(path);
        let text = format!("Data Source={}", path.display());
        DbContextOptionsBuilder::new().use_sqlite(text).options::<Db>()
    };
    std::fs::create_dir(database.path().parent().unwrap().join("x")).unwrap();
    let first = Db::new(name("test.db"))?;
    first.database().ensure_created_async().await?;
    first.blogs.add(Blog::default())?;
    first.save_changes_async().await?;

    let second = Db::new(name("x/../test.db"))?;
    assert!(second.database().ensure_deleted_async().await?);
    assert!(second.database().ensure_created_async().await?);
    assert_eq!(first.blogs.to_list_async().await?.len(), 0);
    first.change_tracker().clear();
    first.blogs.add(Blog::default())?;
    first.save_changes_async().await?;
    assert_eq!(database.count("blogs"), 1);

    // Also when the file was deleted by hand.
    SqliteConnection::clear_pool_async(&SqliteConnection::new(second.database().get_connection_string()?.as_str())?)
        .await;
    first.blogs.to_list_async().await?;
    if !cfg!(windows) {
        std::fs::remove_file(database.path()).unwrap();
        assert!(second.database().ensure_created_async().await?);
        assert_eq!(first.blogs.to_list_async().await?.len(), 0);
    }
    Ok(())
}

#[derive(Entity, Default)]
struct Account {
    #[column(type_name = "bigint")]
    id: i64,
}

#[derive(DbContext)]
struct AccountDb {
    context: DbContext,
    #[allow(dead_code)]
    accounts: DbSet<Account>,
}

#[test]
fn a_generated_key_needs_the_type_integer() {
    let options = DbContextOptionsBuilder::new().use_sqlite("Data Source=:memory:").options();
    let error = AccountDb::new(options).map(drop).unwrap_err();
    assert!(error.message().contains("Account.id' has the column type 'bigint'"), "{error}");
}

#[tokio::test]
async fn deleting_a_database_in_memory_that_others_keep_alive() -> Result<()> {
    let text = format!("Data Source={};Mode=Memory;Cache=Shared", Guid::new_guid());
    let keep_alive = SqliteConnection::new(&text)?;
    keep_alive.open_async().await?;
    let options: DbContextOptions<Db> = DbContextOptionsBuilder::new().use_sqlite(text).options();
    let db = Db::new(options.clone())?;
    for _ in 0..3 {
        assert!(db.database().ensure_created_async().await?);
        let other = Db::new(options.clone())?;
        other.blogs.add(Blog::default())?;
        other.save_changes_async().await?;
        assert_eq!(db.blogs.to_list_async().await?.len(), 1);
        assert!(db.database().ensure_deleted_async().await?);
        assert!(db.blogs.to_list_async().await.is_err());
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn looking_for_a_database_does_not_make_it_read_only() -> Result<()> {
    let database = TempDatabase::new();
    let text = database.connection_string() + ";Cache=Shared;Pooling=False";
    let options: DbContextOptions<Db> = DbContextOptionsBuilder::new().use_sqlite(text).options();
    let db = Db::new(options.clone())?;
    db.database().ensure_created_async().await?;
    let probes = tokio::spawn(async move {
        let db = Db::new(options)?;
        loop {
            assert!(db.database().can_connect_async().await?);
        }
        #[allow(unreachable_code)]
        Ok::<(), rustnet_system::Exception>(())
    });
    for _ in 0..100 {
        db.blogs.add(Blog::default())?;
        db.save_changes_async().await?;
    }
    assert!(!probes.is_finished());
    probes.abort();
    Ok(())
}

#[tokio::test]
async fn a_new_database_gets_write_ahead_logging_also_if_it_is_open() -> Result<()> {
    let database = TempDatabase::new();
    let db = Db::new(database.options())?;
    db.database().open_connection_async().await?;
    assert!(db.database().ensure_created_async().await?);
    let mode: String = database.raw().query_row("PRAGMA journal_mode", [], |row| row.get(0)).unwrap();
    assert_eq!(mode, "wal");
    Ok(())
}

#[tokio::test]
async fn deleting_a_database_rolls_its_transaction_back() -> Result<()> {
    let database = TempDatabase::new();
    let db = Db::new(database.options())?;
    db.database().ensure_created_async().await?;
    let transaction = db.database().begin_transaction_async().await?;
    assert!(db.database().ensure_deleted_async().await?);
    assert!(!database.path().exists());
    assert!(db.database().ensure_created_async().await?);
    assert!(transaction.commit_async().await.is_err());
    Ok(())
}

#[tokio::test]
async fn tables_that_refer_to_each_other_are_dropped_together() -> Result<()> {
    let name = Guid::new_guid();
    let raw = rusqlite::Connection::open(format!("file:{name}?mode=memory&cache=shared")).unwrap();
    raw.execute_batch(
        "PRAGMA foreign_keys = 1;
         CREATE TABLE a (id INTEGER PRIMARY KEY, b REFERENCES b (id) DEFERRABLE INITIALLY DEFERRED);
         CREATE TABLE b (id INTEGER PRIMARY KEY, a REFERENCES a (id));
         CREATE VIEW v AS SELECT * FROM a;
         BEGIN; INSERT INTO a VALUES (1, 1); INSERT INTO b VALUES (1, 1); COMMIT;
         CREATE TABLE \"q\"\"\" (x);
         CREATE TABLE post (id INTEGER PRIMARY KEY);
         CREATE TABLE tag (id INTEGER PRIMARY KEY);
         CREATE TABLE post_tag (
             post NOT NULL REFERENCES post (id) ON DELETE CASCADE,
             tag NOT NULL REFERENCES tag (id) ON DELETE SET NULL
         );
         INSERT INTO post VALUES (1); INSERT INTO tag VALUES (1); INSERT INTO post_tag VALUES (1, 1);",
    )
    .unwrap();
    let text = format!("Data Source={name};Mode=Memory;Cache=Shared");
    let options = |timeout: u32| {
        DbContextOptionsBuilder::new().use_sqlite_with(text.as_str(), |o| o.command_timeout(timeout)).options::<Db>()
    };
    let count = || raw.query_row("SELECT COUNT(*) FROM sqlite_master", [], |r| r.get::<_, i64>(0)).unwrap();

    // While another connection writes, none can be dropped.
    raw.execute_batch("BEGIN; INSERT INTO b VALUES (2, 1);").unwrap();
    let db = Db::new(options(1))?;
    assert!(db.database().ensure_deleted_async().await.is_err());
    assert_eq!(count(), 7);
    raw.execute_batch("COMMIT").unwrap();

    assert!(db.database().ensure_deleted_async().await?);
    assert_eq!(count(), 0);
    Ok(())
}

#[tokio::test]
async fn creating_tables_waits_as_long_as_the_context_wants() -> Result<()> {
    let database = TempDatabase::new();
    let raw = database.raw();
    raw.execute_batch("BEGIN IMMEDIATE").unwrap();
    let options = DbContextOptionsBuilder::new()
        .use_sqlite_with(database.connection_string(), |o| o.command_timeout(1))
        .options();
    let start = std::time::Instant::now();
    let error = Db::new(options)?.database().ensure_created_async().await.unwrap_err();
    assert_eq!(error.sqlite_error_code(), Some(5));
    assert!(start.elapsed().as_secs() < 20, "the default is 30 seconds");
    Ok(())
}
