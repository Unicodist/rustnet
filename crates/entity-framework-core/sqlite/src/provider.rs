//! What SQLite does differently from other SQL databases.

use std::io;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use rusqlite::ffi::SQLITE_CANTOPEN;
use rustnet_entity_framework_core::metadata::{EntityType, Property};
use rustnet_entity_framework_core::query::{BinaryOperator, Method};
use rustnet_entity_framework_core::storage::DatabaseFuture;
use rustnet_entity_framework_core::{CoreOptions, DbType, DbValue};
use rustnet_entity_framework_core_relational::SqlExpression;
use rustnet_entity_framework_core_relational::metadata::RelationalModel;
use rustnet_entity_framework_core_relational::migrations::{
    DatabaseColumn, DatabaseModel, MigrationOperation, MigrationScript, MigrationsLock, TableName,
};
use rustnet_entity_framework_core_relational::storage::{
    BatchKind, DbBatch, DbCommand, DbConnection, IRelationalProvider, ISqlGenerationHelper, MethodArgument,
    TransactionId,
};
use rustnet_extensions_logging_abstractions::log_warning;
use rustnet_system::{Exception, ExceptionKind, Result};
use rustnet_threading::CancellationToken;

use crate::connection::SqliteConnection;
use crate::connection_string::{SqliteCacheMode, SqliteConnectionStringBuilder, SqliteOpenMode};
use crate::exception::SqliteExceptionExtensions;
use crate::migrations_sql;
use crate::pool::{self, Database};
use crate::query::{translate_binary, translate_method};
use crate::value::append_literal;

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

    fn append_literal(&self, sql: &mut String, value: &DbValue) -> Result<()> {
        append_literal(sql, value)
    }

    /// Locks the database for writing at once. A transaction that reads first
    /// and writes later would fail if another one has written meanwhile.
    fn begin_transaction_statement(&self) -> &str {
        "BEGIN IMMEDIATE;"
    }
}

fn is_generated_integer(property: &Property) -> bool {
    property.value_generated().for_add() && property.db_type().is_integer() && !property.has_default_value()
}

/// Whether a column of this type stores texts that are numbers as numbers: the
/// rules of <https://www.sqlite.org/datatype3.html#determination_of_column_affinity>.
fn is_numeric(column_type: &str) -> bool {
    let name = column_type.to_ascii_uppercase();
    name.contains("INT") || !["CHAR", "CLOB", "TEXT", "BLOB"].iter().any(|n| name.contains(n))
}

impl Source {
    pub(crate) fn from_connection_string(text: String) -> Self {
        match text.parse() {
            Ok(settings) => Self::ConnectionString { settings: Arc::new(settings), text },
            Err(error) => Self::Invalid(error),
        }
    }
}

impl IRelationalProvider for SqliteProvider {
    fn name(&self) -> &str {
        env!("CARGO_PKG_NAME")
    }

    fn with_connection_string(&self, connection_string: &str) -> Result<Arc<dyn IRelationalProvider>> {
        Ok(Arc::new(Self { source: Source::from_connection_string(connection_string.to_owned()) }))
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

    fn type_name(&self, db_type: DbType) -> &'static str {
        match db_type {
            DbType::Single | DbType::Double => "REAL",
            DbType::Binary => "BLOB",
            DbType::Boolean => "INTEGER",
            db_type if db_type.is_integer() => "INTEGER",
            _ => "TEXT",
        }
    }

    fn translate_method(&self, method: Method, arguments: &[MethodArgument<'_>]) -> Option<SqlExpression> {
        translate_method(method, arguments)
    }

    fn translate_binary(
        &self,
        operator: BinaryOperator,
        db_type: DbType,
        left: &SqlExpression,
        right: &SqlExpression,
    ) -> Option<SqlExpression> {
        translate_binary(operator, db_type, left, right)
    }

    /// SQLite converts a parameter to the type of the column that it is compared
    /// with, but not if the other side is computed. `CAST` brings that back.
    fn translate_comparand(&self, value: &SqlExpression, db_type: DbType, column_type: &str) -> Option<SqlExpression> {
        match db_type {
            // Stored as text, all digits count.
            DbType::Decimal if !is_numeric(column_type) => None,
            DbType::Decimal => Some(value.clone().cast("NUMERIC")),
            _ => self.translate_store_type(value, db_type, column_type),
        }
    }

    fn translate_store_type(&self, value: &SqlExpression, db_type: DbType, _: &str) -> Option<SqlExpression> {
        let type_name = match db_type {
            DbType::Boolean => "INTEGER",
            _ if db_type.is_integer() => "INTEGER",
            DbType::Single | DbType::Double => "REAL",
            DbType::Decimal | DbType::String => "TEXT",
            _ => return None,
        };
        Some(value.clone().cast(type_name))
    }

    fn is_undefined_null(&self) -> bool {
        true
    }

    /// `SqliteSqlTranslatingExpressionVisitor.RestrictedBinaryExpressions`:
    /// the texts of these don't sort like the values, and a large `u64` is
    /// stored as a negative number.
    fn is_ordered(&self, db_type: DbType) -> bool {
        !matches!(db_type, DbType::Decimal | DbType::DateTimeOffset | DbType::TimeSpan | DbType::UInt64)
    }

    /// `SQLITE_MAX_VARIABLE_NUMBER`
    fn max_parameters(&self) -> usize {
        32766
    }

    fn no_limit(&self) -> Option<&'static str> {
        Some("-1")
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
            // Nothing is added to a view.
            if entity_type.is_view() {
                continue;
            }
            let key = entity_type.key_properties();
            if let Some(property) = key.clone().find(|p| is_generated_integer(p)).filter(|_| key.len() == 1) {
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
            // Those of owned types are numbered by owner.
            if key.len() > 1 && !entity_type.is_owned() && key.clone().any(is_generated_integer) {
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

    fn is_identity(&self, entity_type: &EntityType, property: &Property) -> bool {
        let is_only_key = property.is_primary_key() && entity_type.key_properties().len() == 1;
        // The others get a number too, so migrations are the same as for other
        // databases.
        (is_only_key && is_generated_integer(property)) || self.is_numbered_by_owner(entity_type, property)
    }

    /// Only the single column of a key can be the row's id.
    fn is_numbered_by_owner(&self, entity_type: &EntityType, property: &Property) -> bool {
        entity_type.is_owned()
            && property.is_primary_key()
            && entity_type.key_properties().len() > 1
            && is_generated_integer(property)
    }

    fn identity_clause(&self, _: &DatabaseColumn) -> &'static str {
        " AUTOINCREMENT"
    }

    fn generate_migration(
        &self,
        operations: &[MigrationOperation],
        model: &mut DatabaseModel,
    ) -> Result<MigrationScript> {
        migrations_sql::generate(self, operations, model, self.settings()?.foreign_keys.unwrap_or(true))
    }

    fn migrations_lock(&self) -> MigrationsLock {
        migrations_sql::migrations_lock()
    }

    fn table_exists_command(&self, table: &TableName) -> DbCommand {
        DbCommand {
            parameters: vec![DbValue::String(table.name.clone())],
            columns: Arc::new([DbType::Boolean]),
            ..DbCommand::new(
                "SELECT EXISTS (SELECT 1 FROM \"sqlite_master\" WHERE \"type\" = 'table' AND \"name\" = @p0);",
            )
        }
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
        _timeout: Duration,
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
    fn create<'a>(
        &'a self,
        _: &'a dyn DbConnection,
        _: Duration,
        _: &'a CancellationToken,
    ) -> DatabaseFuture<'a, bool> {
        Box::pin(async { Ok(true) })
    }

    fn initialize<'a>(
        &'a self,
        connection: &'a dyn DbConnection,
        timeout: Duration,
        token: &'a CancellationToken,
    ) -> DatabaseFuture<'a, ()> {
        Box::pin(async move {
            if self.settings()?.is_in_memory() {
                return Ok(());
            }
            // Readers and a writer don't wait for each other then.
            let command = DbCommand::new("PRAGMA journal_mode = 'wal';");
            run(connection, command, BatchKind::Update, timeout, token).await.map(drop)
        })
    }

    fn delete<'a>(
        &'a self,
        connection: &'a dyn DbConnection,
        timeout: Duration,
        token: &'a CancellationToken,
    ) -> DatabaseFuture<'a, ()> {
        Box::pin(async move {
            // Not a query of `pragma_database_list`, which would read the
            // schema and fail for a damaged file. The first row is `main`.
            let command = DbCommand {
                columns: Arc::new([DbType::Int64, DbType::String, DbType::String]),
                ..DbCommand::new("PRAGMA database_list;")
            };
            let rows = {
                let _opened = Opened::open(connection, token).await?;
                run(connection, command, BatchKind::Query, timeout, token).await?
            };
            let path = match rows.into_iter().next().and_then(|row| row.into_iter().nth(2)) {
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
            let _opened = Opened::open(connection, token).await?;
            drop_everything(connection, self.settings()?.foreign_keys.unwrap_or(true), timeout, token).await
        })
    }
}

/// Takes back one `open` when it is dropped.
struct Opened<'a>(&'a dyn DbConnection);

impl<'a> Opened<'a> {
    async fn open(connection: &'a dyn DbConnection, token: &CancellationToken) -> Result<Self> {
        connection.open(token).await?;
        Ok(Self(connection))
    }
}

impl Drop for Opened<'_> {
    fn drop(&mut self) {
        self.0.close();
    }
}

/// When it is dropped, rolls a transaction back if it hasn't ended, and turns
/// foreign keys on again.
struct Restore<'a> {
    connection: &'a dyn DbConnection,
    transaction: TransactionId,
    foreign_keys: bool,
}

impl Drop for Restore<'_> {
    fn drop(&mut self) {
        let post = |text: &str, kind, transaction| {
            let commands = vec![DbCommand::new(text)];
            self.connection.post(DbBatch { commands, kind, transaction, timeout: Duration::ZERO });
        };
        post("ROLLBACK;", BatchKind::Rollback, Some(self.transaction));
        if self.foreign_keys {
            post("PRAGMA foreign_keys = 1;", BatchKind::Update, None);
        }
    }
}

/// Empties a database in memory.
async fn drop_everything(
    connection: &dyn DbConnection,
    foreign_keys: bool,
    timeout: Duration,
    token: &CancellationToken,
) -> Result<()> {
    // Virtual tables first, because they drop the tables they consist of.
    let command = DbCommand {
        columns: Arc::new([DbType::String, DbType::String]),
        ..DbCommand::new(
            "SELECT \"type\", \"name\" FROM \"sqlite_master\" WHERE \"type\" IN ('table', 'view') \
             AND \"name\" NOT LIKE 'sqlite\\_%' ESCAPE '\\' ORDER BY \"rootpage\" <> 0;",
        )
    };
    let rows = run(connection, command, BatchKind::Query, timeout, token).await?;
    if rows.is_empty() {
        return Ok(());
    }
    // With foreign keys, a table would be emptied first, which can refer to
    // one that is gone. They can't be turned off in a transaction.
    let mut commands = vec![DbCommand::new("PRAGMA foreign_keys = 0;"), DbCommand::new("BEGIN IMMEDIATE;")];
    for row in rows {
        if let [DbValue::String(kind), DbValue::String(name)] = &row[..] {
            let name = SqliteSqlGenerationHelper.delimit_identifier(name);
            commands.push(DbCommand::new(format!("DROP {kind} IF EXISTS {name};")));
        }
    }
    commands.push(DbCommand::new("COMMIT;"));
    let id = TransactionId::next();
    let _restore = Restore { connection, transaction: id, foreign_keys };
    let batch = DbBatch { commands, kind: BatchKind::BeginTransaction, transaction: Some(id), timeout };
    connection.execute(Arc::new(batch), token).await.error.map_or(Ok(()), Err)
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
    timeout: Duration,
    token: &CancellationToken,
) -> Result<Vec<Vec<DbValue>>> {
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
