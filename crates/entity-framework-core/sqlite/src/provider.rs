//! What SQLite does differently from other SQL databases.

use std::io;
use std::path::Path;
use std::sync::Arc;

use rusqlite::ffi::SQLITE_CANTOPEN;
use rustnet_entity_framework_core::metadata::Property;
use rustnet_entity_framework_core::storage::DatabaseFuture;
use rustnet_entity_framework_core::{CoreOptions, DbType, DbValue};
use rustnet_entity_framework_core_relational::metadata::{RelationalModel, Table};
use rustnet_entity_framework_core_relational::storage::{
    BatchKind, DbBatch, DbCommand, DbConnection, IRelationalProvider, ISqlGenerationHelper,
};
use rustnet_extensions_logging_abstractions::log_warning;
use rustnet_system::{Exception, ExceptionKind, Result};
use rustnet_threading::CancellationToken;

use crate::connection::SqliteConnection;
use crate::connection_string::{SqliteCacheMode, SqliteConnectionStringBuilder, SqliteOpenMode};
use crate::exception::SqliteExceptionExtensions;
use crate::pool::{self, Database};

/// Where contexts get their connection from.
pub(crate) enum Source {
    /// Every context has its own.
    ConnectionString { settings: Arc<SqliteConnectionStringBuilder>, text: String },
    /// They share the one of the application.
    Connection(SqliteConnection),
    /// The connection string has a mistake, which creating a context reports.
    Invalid(Exception),
}

pub(crate) struct SqliteProvider {
    pub(crate) source: Source,
}

struct SqliteSqlGenerationHelper;

impl ISqlGenerationHelper for SqliteSqlGenerationHelper {
    fn delimit_table(&self, name: &str, _schema: Option<&str>) -> String {
        self.delimit_identifier(name)
    }

    fn are_identifiers_case_sensitive(&self) -> bool {
        false
    }

    /// Locks the database for writing at once. A transaction that reads first
    /// and writes later would fail if another one has written meanwhile.
    fn begin_transaction_statement(&self) -> &str {
        "BEGIN IMMEDIATE;"
    }
}

/// Whether SQLite hands out the values of a key.
fn is_autoincrement(table: &Table, property: &Property) -> bool {
    property.is_primary_key() && table.entity_type().key_properties().len() == 1 && is_generated_integer(property)
}

fn is_generated_integer(property: &Property) -> bool {
    property.value_generated().for_add() && property.db_type().is_integer()
}

impl IRelationalProvider for SqliteProvider {
    fn name(&self) -> &str {
        env!("CARGO_PKG_NAME")
    }

    fn sql_generation_helper(&self) -> &dyn ISqlGenerationHelper {
        &SqliteSqlGenerationHelper
    }

    fn create_connection(&self) -> Result<Arc<dyn DbConnection>> {
        match &self.source {
            Source::ConnectionString { settings, text } => {
                Ok(Arc::new(SqliteConnection::with_settings(settings.clone(), text)))
            }
            Source::Connection(connection) => Ok(Arc::new(connection.clone())),
            Source::Invalid(error) => Err(error.clone()),
        }
    }

    fn store_type(&self, property: &Property) -> String {
        match property.db_type() {
            DbType::Single | DbType::Double => "REAL",
            DbType::Binary => "BLOB",
            DbType::Boolean => "INTEGER",
            db_type if db_type.is_integer() => "INTEGER",
            _ => "TEXT",
        }
        .to_owned()
    }

    fn validate(&self, model: &RelationalModel, options: &CoreOptions) -> Result<()> {
        let logger =
            options.logger_factory().map(|f| f.create_logger("Microsoft.EntityFrameworkCore.Model.Validation"));
        for table in model.tables() {
            let entity_type = table.entity_type();
            if let (Some(logger), Some(schema)) = (&logger, entity_type.schema()) {
                log_warning!(
                    logger,
                    event_id = 30000,
                    "The entity type '{EntityType}' is configured to use schema '{Schema}', but SQLite does not \
                     support schemas. This configuration will be ignored by the SQLite provider.",
                    entity_type.name(),
                    schema
                );
            }
            let key = entity_type.key_properties();
            if let Some(property) = key.clone().find(|p| is_generated_integer(p)) {
                // Only a column that is declared like this is the row's id.
                if let Some(column_type) = property.column_type().filter(|t| !t.eq_ignore_ascii_case("INTEGER")) {
                    return Err(Exception::invalid_operation(format!(
                        "The key property '{}.{}' has the column type '{column_type}', but SQLite only generates \
                         values for the type 'INTEGER'. Remove the column type, or configure the property with \
                         'value_generated_never' and set its value.",
                        entity_type.name(),
                        property.name()
                    )));
                }
            }
            if key.len() > 1 && key.clone().any(is_generated_integer) {
                let names: Vec<_> = key.map(|p| format!("'{}'", p.name())).collect();
                return Err(Exception::invalid_operation(format!(
                    "The entity type '{}' has composite key '{{{}}}' which is configured to use generated values. \
                     SQLite does not support generated values on composite keys.",
                    entity_type.name(),
                    names.join(", ")
                )));
            }
        }
        Ok(())
    }

    fn is_primary_key_inline(&self) -> bool {
        true
    }

    fn identity_clause(&self, table: &Table, property: &Property) -> &str {
        if is_autoincrement(table, property) { " AUTOINCREMENT" } else { "" }
    }

    fn has_tables_command(&self) -> DbCommand {
        // Without SQLite's own, which stay when all others are dropped.
        DbCommand {
            columns: Arc::new([DbType::Boolean]),
            ..DbCommand::new(
                "SELECT COUNT(*) FROM \"sqlite_master\" WHERE \"type\" = 'table' AND \"rootpage\" IS NOT NULL \
                 AND \"name\" NOT LIKE 'sqlite\\_%' ESCAPE '\\';",
            )
        }
    }

    fn exists<'a>(
        &'a self,
        connection: &'a dyn DbConnection,
        _token: &'a CancellationToken,
    ) -> DatabaseFuture<'a, bool> {
        Box::pin(async move {
            let mut settings = self.settings()?;
            if connection.is_open() || settings.is_in_memory() {
                return Ok(true);
            }
            settings.mode = SqliteOpenMode::ReadOnly;
            settings.pooling = false;
            // Others would join a shared cache that is read-only.
            settings.cache = SqliteCacheMode::Private;
            settings.data_source = without_mode_and_cache(&settings.data_source);
            let probe = SqliteConnection::with_settings(Arc::new(settings), "");
            match probe.open_async().await {
                Ok(()) => {
                    // Its file must not be open when the caller deletes it.
                    probe.close_and_wait().await;
                    Ok(true)
                }
                Err(error) if error.sqlite_error_code() == Some(SQLITE_CANTOPEN) => {
                    // The file may have been deleted while connections to it
                    // are in the pool. They must not be used for a new one.
                    pool::clear(Some(Database::of(connection.data_source()))).await;
                    Ok(false)
                }
                Err(error) => Err(error),
            }
        })
    }

    /// Opening the connection has created the file.
    fn create<'a>(&'a self, _: &'a dyn DbConnection, _: &'a CancellationToken) -> DatabaseFuture<'a, ()> {
        Box::pin(async { Ok(()) })
    }

    fn initialize<'a>(
        &'a self,
        connection: &'a dyn DbConnection,
        token: &'a CancellationToken,
    ) -> DatabaseFuture<'a, ()> {
        Box::pin(async move {
            if self.settings()?.is_in_memory() {
                return Ok(());
            }
            // Readers and a writer don't wait for each other then.
            let command = DbCommand::new("PRAGMA journal_mode = 'wal';");
            run(connection, command, BatchKind::Update, token).await.map(drop)
        })
    }

    fn delete<'a>(&'a self, connection: &'a dyn DbConnection, token: &'a CancellationToken) -> DatabaseFuture<'a, ()> {
        Box::pin(async move {
            connection.open(token).await?;
            // Not a query of `pragma_database_list`, which would read the
            // schema and fail for a damaged file. The first row is `main`.
            let command = DbCommand {
                columns: Arc::new([DbType::Int64, DbType::String, DbType::String]),
                ..DbCommand::new("PRAGMA database_list;")
            };
            let rows = run(connection, command, BatchKind::Query, token).await;
            connection.close();
            let path = rows?.into_iter().next().and_then(|row| row.into_iter().nth(2));
            let path = match path {
                Some(DbValue::String(path)) => path,
                _ => String::new(),
            };
            // Windows can't delete a file that is open.
            connection.force_close();
            pool::clear(Some(Database::new(connection.data_source(), path.clone()))).await;
            if !path.is_empty() {
                return delete_file(&path);
            }
            // A database in memory is gone now, unless another connection
            // shares it. Those who keep this one open get a new one.
            connection.open(token).await?;
            let foreign_keys = self.settings()?.foreign_keys.unwrap_or(true);
            let result = drop_everything(connection, foreign_keys, token).await;
            connection.close();
            result
        })
    }
}

/// Empties a database in memory.
async fn drop_everything(connection: &dyn DbConnection, foreign_keys: bool, token: &CancellationToken) -> Result<()> {
    // Virtual tables first, because they drop the tables they consist of.
    let command = DbCommand {
        columns: Arc::new([DbType::String, DbType::String]),
        ..DbCommand::new(
            "SELECT \"type\", \"name\" FROM \"sqlite_master\" WHERE \"type\" IN ('table', 'view') \
             AND \"name\" NOT LIKE 'sqlite\\_%' ESCAPE '\\' ORDER BY \"rootpage\" <> 0;",
        )
    };
    let rows = run(connection, command, BatchKind::Query, token).await?;
    if rows.is_empty() {
        return Ok(());
    }
    let mut commands = vec![DbCommand::new("PRAGMA foreign_keys = 0;")];
    for row in rows {
        if let [DbValue::String(kind), DbValue::String(name)] = &row[..] {
            let name = SqliteSqlGenerationHelper.delimit_identifier(name);
            commands.push(DbCommand::new(format!("DROP {kind} IF EXISTS {name};")));
        }
    }
    if foreign_keys {
        commands.push(DbCommand::new("PRAGMA foreign_keys = 1;"));
    }
    let timeout = connection.default_timeout();
    let batch = DbBatch { commands, kind: BatchKind::Update, transaction: None, timeout };
    let error = connection.execute(Arc::new(batch), token).await.error;
    error.map_or(Ok(()), |error| {
        // The next operation opens it with foreign keys as they should be.
        connection.force_close();
        Err(error)
    })
}

/// A `file:` URI without the parameters that the flags for opening replace.
fn without_mode_and_cache(data_source: &str) -> String {
    let is_uri = data_source.get(..5).is_some_and(|s| s.eq_ignore_ascii_case("file:"));
    let Some((path, query)) = data_source.split_once('?').filter(|_| is_uri) else {
        return data_source.to_owned();
    };
    let query = query.split('#').next().unwrap_or_default();
    let kept: Vec<_> = query.split('&').filter(|p| !p.starts_with("mode=") && !p.starts_with("cache=")).collect();
    if kept.is_empty() { path.to_owned() } else { format!("{path}?{}", kept.join("&")) }
}

impl SqliteProvider {
    fn settings(&self) -> Result<SqliteConnectionStringBuilder> {
        match &self.source {
            Source::ConnectionString { settings, .. } => Ok((**settings).clone()),
            Source::Connection(connection) => Ok(connection.settings().clone()),
            Source::Invalid(error) => Err(error.clone()),
        }
    }
}

async fn run(
    connection: &dyn DbConnection,
    command: DbCommand,
    kind: BatchKind,
    token: &CancellationToken,
) -> Result<Vec<Vec<DbValue>>> {
    let timeout = connection.default_timeout();
    let batch = Arc::new(DbBatch { commands: vec![command], kind, transaction: None, timeout });
    let mut result = connection.execute(batch, token).await;
    match result.error {
        Some(error) => Err(error),
        None => Ok(result.results.pop().unwrap_or_default().rows),
    }
}

/// Deletes a database and the files that belong to it, which would damage a
/// new database with the same name.
fn delete_file(path: &str) -> Result<()> {
    for suffix in ["", "-journal", "-wal", "-shm"] {
        match std::fs::remove_file(Path::new(&format!("{path}{suffix}"))) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                return Err(Exception::of_kind(
                    ExceptionKind::IOException,
                    format!("The database file '{path}{suffix}' can't be deleted: {error}"),
                ));
            }
            _ => {}
        }
    }
    Ok(())
}
