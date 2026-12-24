//! A database file that is deleted at the end of a test, and the log.

#![allow(dead_code)] // Not every test uses everything.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use rustnet_entity_framework_core::*;
use rustnet_entity_framework_core_sqlite::*;
use rustnet_extensions_logging::*;
use rustnet_system::Guid;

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
