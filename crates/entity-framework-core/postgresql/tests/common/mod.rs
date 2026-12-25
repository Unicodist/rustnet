//! A database that is deleted at the end of a test, and the log.
//!
//! The tests need a PostgreSQL server: set `RUSTNET_TEST_POSTGRES` to a
//! connection string without a database, for a user that may create databases,
//! such as `Host=localhost;Username=postgres;Password=postgres`. Without it,
//! they do nothing.

#![allow(dead_code)] // Not every test uses everything.

use std::sync::{Arc, Mutex};

use rustnet_entity_framework_core::*;
use rustnet_entity_framework_core_postgresql::*;
use rustnet_extensions_logging::*;
use rustnet_system::Guid;
use tokio_postgres::{Client, NoTls};

pub fn server() -> Option<NpgsqlConnectionStringBuilder> {
    match std::env::var("RUSTNET_TEST_POSTGRES") {
        Ok(text) => Some(text.parse().expect("RUSTNET_TEST_POSTGRES is a connection string")),
        Err(_) => {
            eprintln!("Skipped, because RUSTNET_TEST_POSTGRES isn't set.");
            None
        }
    }
}

/// Connects without the crate that is tested.
pub async fn connect(server: &NpgsqlConnectionStringBuilder, database: &str) -> Client {
    let mut config = tokio_postgres::Config::new();
    config.host(&server.host).port(server.port).dbname(database);
    config.user(server.username.as_deref().unwrap()).password(server.password.as_deref().unwrap_or_default());
    let (client, connection) = config.connect(NoTls).await.unwrap();
    tokio::spawn(connection);
    client
}

pub struct TempDatabase {
    pub server: NpgsqlConnectionStringBuilder,
    pub name: String,
}

impl TempDatabase {
    /// A name for a database that doesn't exist yet. `None` without a server.
    pub fn new() -> Option<Self> {
        Some(Self { server: server()?, name: format!("rustnet_{}", Guid::new_guid().to_string().replace('-', "")) })
    }

    /// An empty database that sorts texts by their code points, like Rust.
    pub async fn create() -> Option<Self> {
        let database = Self::new()?;
        let sql = format!(
            "CREATE DATABASE \"{}\" TEMPLATE template0 ENCODING 'UTF8' LC_COLLATE 'C' LC_CTYPE 'C.UTF-8'",
            database.name
        );
        connect(&database.server, "postgres").await.batch_execute(&sql).await.unwrap();
        Some(database)
    }

    pub fn settings(&self) -> NpgsqlConnectionStringBuilder {
        let mut settings = self.server.clone();
        settings.database = Some(self.name.clone());
        settings
    }

    pub fn connection_string(&self) -> String {
        self.settings().to_string()
    }

    pub fn options<T>(&self) -> DbContextOptions<T> {
        DbContextOptionsBuilder::new().use_npgsql(self.connection_string()).options()
    }

    /// A connection for looking at the database without a context.
    pub async fn raw(&self) -> Client {
        connect(&self.server, &self.name).await
    }

    pub async fn execute(&self, sql: &str) {
        self.raw().await.batch_execute(sql).await.unwrap();
    }

    pub async fn count(&self, table: &str) -> i64 {
        self.raw().await.query_one(&format!("SELECT COUNT(*) FROM \"{table}\""), &[]).await.unwrap().get(0)
    }
}

impl Drop for TempDatabase {
    fn drop(&mut self) {
        let (server, name) = (self.server.clone(), self.name.clone());
        // The runtime of the test can't wait here.
        let delete = move || {
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            runtime.block_on(async {
                let sql = [
                    format!("SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname = '{name}'"),
                    format!("DROP DATABASE IF EXISTS \"{name}\""),
                ];
                let client = connect(&server, "postgres").await;
                for sql in sql {
                    let _ = client.batch_execute(&sql).await;
                }
            });
        };
        let _ = std::thread::spawn(delete).join();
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
