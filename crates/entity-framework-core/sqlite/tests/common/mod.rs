//! Databases that are deleted at the end of a test, and the log.

#![allow(dead_code)] // Not every test uses everything.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use rustnet_entity_framework_core::*;
use rustnet_entity_framework_core_in_memory::*;
use rustnet_entity_framework_core_postgresql::*;
use rustnet_entity_framework_core_sqlite::*;
use rustnet_extensions_logging::*;
use rustnet_system::{Guid, Result};

pub struct TempDatabase {
    directory: PathBuf,
}

impl TempDatabase {
    pub fn new() -> Self {
        let directory = std::env::temp_dir().join(format!("rustnet-sqlite-{}", Guid::new_guid()));
        std::fs::create_dir(&directory).unwrap();
        Self { directory }
    }

    pub fn path(&self) -> PathBuf {
        self.directory.join("test.db")
    }

    pub fn connection_string(&self) -> String {
        format!("Data Source={}", self.path().display())
    }

    pub fn options<T>(&self) -> DbContextOptions<T> {
        DbContextOptionsBuilder::new().use_sqlite(self.connection_string()).options()
    }

    /// A connection for looking at the database without a context.
    pub fn raw(&self) -> rusqlite::Connection {
        rusqlite::Connection::open(self.path()).unwrap()
    }

    pub fn count(&self, table: &str) -> i64 {
        self.raw().query_row(&format!("SELECT COUNT(*) FROM \"{table}\""), [], |row| row.get(0)).unwrap()
    }
}

impl Drop for TempDatabase {
    fn drop(&mut self) {
        // Windows keeps files that are still open; they are temporary anyway.
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

/// A log that keeps its lines, without `Microsoft.EntityFrameworkCore.` and
/// how long statements took.
#[derive(Clone, Default)]
pub struct Lines(Arc<Mutex<Vec<String>>>);

struct LinesLogger(Lines, String);

impl Lines {
    /// The lines of a category since the last call.
    pub fn take(&self, category: &str) -> Vec<String> {
        let lines = std::mem::take(&mut *self.0.lock().unwrap());
        lines.iter().filter_map(|l| l.strip_prefix(category)).map(|l| l.trim_start().to_owned()).collect()
    }

    /// The SQL that was executed since the last call.
    pub fn sql(&self) -> Vec<String> {
        let sql = |line: String| line.split_once('\n').map(|(_, sql)| sql.to_owned());
        self.take("Database.Command").into_iter().filter_map(sql).collect()
    }
}

impl ILogger for LinesLogger {
    fn log(&self, _: LogLevel, _: EventId, state: &dyn LogState, _: Option<&rustnet_system::Exception>) {
        let mut line = format!("{} {state}", self.1.trim_start_matches("Microsoft.EntityFrameworkCore."));
        if let (Some(start), Some(end)) = (line.find("DbCommand ("), line.find("ms)")) {
            line.replace_range(start + "DbCommand (".len()..end, "0");
        }
        self.0.0.lock().unwrap().push(line);
    }

    fn is_enabled(&self, _: LogLevel) -> bool {
        true
    }

    fn begin_scope(&self, _: Arc<dyn LogState + Send + Sync>) -> LoggerScope {
        LoggerScope::none()
    }
}

impl ILoggerFactory for Lines {
    fn create_logger(&self, category: &str) -> Arc<dyn ILogger> {
        Arc::new(LinesLogger(self.clone(), category.to_owned()))
    }

    fn add_provider(&self, _: Arc<dyn ILoggerProvider>) {}
}

/// An empty database with the tables of the context `C`.
pub struct Database<C: IDbContext> {
    pub options: DbContextOptions<C>,
    pub lines: Lines,
    pub kind: Kind,
}

pub enum Kind {
    Sqlite(#[allow(dead_code)] TempDatabase),
    InMemory,
    PostgreSql,
}

impl<C: IDbContext> Drop for Database<C> {
    fn drop(&mut self) {
        if let Kind::PostgreSql = self.kind {
            // The runtime of the test can't wait here.
            let db = self.context();
            let delete = std::thread::spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
                runtime.block_on(async { db.context().database().ensure_deleted_async().await.map(drop) })
            });
            let result = delete.join().unwrap();
            if !std::thread::panicking() {
                result.unwrap();
            }
        }
    }
}

impl<C: IDbContext> Database<C> {
    pub fn context(&self) -> C {
        C::from_options(self.options.clone()).unwrap()
    }

    pub fn is_in_memory(&self) -> bool {
        matches!(self.kind, Kind::InMemory)
    }

    /// Creates the tables, and logs the SQL.
    async fn create(options: &mut DbContextOptionsBuilder, kind: Kind) -> Result<Self> {
        let lines = Lines::default();
        let database = Self { options: options.use_logger_factory(Arc::new(lines.clone())).options(), lines, kind };
        database.context().context().database().ensure_created_async().await?;
        database.lines.sql();
        Ok(database)
    }
}

pub async fn sqlite<C: IDbContext>() -> Result<Database<C>> {
    let file = TempDatabase::new();
    Database::create(DbContextOptionsBuilder::new().use_sqlite(file.connection_string()), Kind::Sqlite(file)).await
}

/// `None` without a server.
pub fn postgresql() -> Option<String> {
    let mut settings: NpgsqlConnectionStringBuilder = std::env::var("RUSTNET_TEST_POSTGRES").ok()?.parse().unwrap();
    settings.database = Some(format!("rustnet_{}", Guid::new_guid().to_string().replace('-', "")));
    Some(settings.to_string())
}

/// One of each kind: SQLite, in memory, and PostgreSQL if there is a server.
pub async fn databases<C: IDbContext>() -> Result<Vec<Database<C>>> {
    let mut in_memory = DbContextOptionsBuilder::new();
    in_memory.use_in_memory_database_with("test", |o| o.database_root(&InMemoryDatabaseRoot::new()));
    let in_memory = Database { options: in_memory.options(), lines: Lines::default(), kind: Kind::InMemory };
    let mut databases = vec![sqlite().await?, in_memory];
    if let Some(connection_string) = postgresql() {
        let mut options = DbContextOptionsBuilder::new();
        databases.push(Database::create(options.use_npgsql(connection_string), Kind::PostgreSql).await?);
    }
    Ok(databases)
}
