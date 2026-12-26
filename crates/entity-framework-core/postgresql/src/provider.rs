//! What PostgreSQL does differently from other SQL databases.

use std::sync::Arc;
use std::time::Duration;

use rustnet_entity_framework_core::metadata::{EntityType, Property, ValueGenerated};
use rustnet_entity_framework_core::query::{BinaryOperator, Method};
use rustnet_entity_framework_core::storage::{Aggregate, DatabaseFuture};
use rustnet_entity_framework_core::{CoreOptions, DbType, DbValue};
use rustnet_entity_framework_core_relational::SqlExpression;
use rustnet_entity_framework_core_relational::metadata::RelationalModel;
use rustnet_entity_framework_core_relational::migrations::{
    DatabaseColumn, DatabaseModel, MigrationOperation, MigrationScript, MigrationsLock, TableName,
};
use rustnet_entity_framework_core_relational::storage::{
    BatchKind, DbBatch, DbCommand, DbConnection, IRelationalProvider, ISqlGenerationHelper, MethodArgument,
};
use rustnet_system::{Exception, Result};
use rustnet_threading::CancellationToken;

use crate::connection::NpgsqlConnection;
use crate::connection_string::NpgsqlConnectionStringBuilder;
use crate::migrations_sql;
use crate::pool::Pool;
use crate::session::BEGIN;
use crate::value::append_literal;
use crate::{PostgresErrorCodes, PostgresExceptionExtensions, query};

/// Whether a column of a type can have any text.
fn is_text(column_type: &str) -> bool {
    let name = column_type.split('(').next().unwrap_or_default().trim().to_ascii_lowercase();
    matches!(name.as_str(), "text" | "varchar" | "character varying" | "char" | "character" | "bpchar" | "citext")
}

/// Where contexts get their connection from.
pub(crate) enum Source {
    /// Every context has its own. The settings are resolved.
    Settings(Arc<NpgsqlConnectionStringBuilder>),
    /// They share the one of the application.
    Connection(NpgsqlConnection),
    /// The connection string has a mistake, which creating a context reports.
    Invalid(Exception),
}

pub(crate) struct NpgsqlProvider {
    pub(crate) source: Source,
    /// The database to connect to for creating and deleting others.
    pub(crate) admin_database: String,
    pub(crate) reverse_null_ordering: bool,
}

struct NpgsqlSqlGenerationHelper;

impl ISqlGenerationHelper for NpgsqlSqlGenerationHelper {
    fn append_parameter(&self, sql: &mut String, index: usize) {
        use std::fmt::Write;
        let _ = write!(sql, "${}", index + 1);
    }

    fn append_literal(&self, sql: &mut String, value: &DbValue) -> Result<()> {
        append_literal(sql, value)
    }

    fn begin_transaction_statement(&self) -> &str {
        BEGIN
    }
}

/// `UseXminAsConcurrencyToken`: whether a property is the version that every
/// row of PostgreSQL has, the transaction that wrote it.
fn is_xmin(property: &Property) -> bool {
    property.db_type() == DbType::UInt32
        && property.is_concurrency_token()
        && property.value_generated().for_update()
        && property.column_type().is_none_or(|t| t.eq_ignore_ascii_case("xid"))
}

fn is_generated_integer(property: &Property) -> bool {
    // One that also changes with updates needs a trigger.
    property.value_generated() == ValueGenerated::OnAdd
        && property.db_type().is_integer()
        && !property.has_default_value()
}

/// The type of a column that counts by itself.
pub(crate) fn is_serial(column_type: &str) -> bool {
    let name = column_type.trim().to_ascii_lowercase();
    matches!(name.as_str(), "serial" | "bigserial" | "smallserial" | "serial2" | "serial4" | "serial8")
}

/// Whether PostgreSQL can generate the values of a column of this type.
fn can_be_identity(column_type: &str) -> bool {
    let name = column_type.trim().to_ascii_lowercase();
    is_serial(&name) || matches!(name.as_str(), "smallint" | "integer" | "bigint" | "int" | "int2" | "int4" | "int8")
}

impl Source {
    pub(crate) fn from_connection_string(text: &str) -> Self {
        let settings = text.parse::<NpgsqlConnectionStringBuilder>();
        match settings.and_then(NpgsqlConnectionStringBuilder::resolve) {
            Ok(settings) => Self::Settings(Arc::new(settings)),
            Err(error) => Self::Invalid(error),
        }
    }
}

impl IRelationalProvider for NpgsqlProvider {
    fn name(&self) -> &str {
        env!("CARGO_PKG_NAME")
    }

    fn with_connection_string(&self, connection_string: &str) -> Result<Arc<dyn IRelationalProvider>> {
        Ok(Arc::new(Self {
            source: Source::from_connection_string(connection_string),
            admin_database: self.admin_database.clone(),
            reverse_null_ordering: self.reverse_null_ordering,
        }))
    }

    fn sql_generation_helper(&self) -> &dyn ISqlGenerationHelper {
        &NpgsqlSqlGenerationHelper
    }

    fn create_connection(&self) -> Result<Arc<dyn DbConnection>> {
        match &self.source {
            Source::Settings(settings) => Ok(Arc::new(NpgsqlConnection::with_settings(settings.clone()))),
            Source::Connection(connection) => Ok(Arc::new(connection.clone())),
            Source::Invalid(error) => Err(error.clone()),
        }
    }

    fn store_type(&self, column: &DatabaseColumn) -> String {
        let name = self.type_name(column.db_type);
        match (column.db_type, column.precision, column.scale, column.max_length) {
            (DbType::UInt64, ..) => "numeric(20,0)".to_owned(),
            (DbType::Decimal, Some(precision), Some(scale), _) => format!("numeric({precision},{scale})"),
            (DbType::Decimal, Some(precision), None, _) => format!("numeric({precision})"),
            (DbType::String, .., Some(length)) => format!("character varying({length})"),
            (DbType::TimeSpan, Some(precision), ..) => format!("interval({precision})"),
            (DbType::DateTime | DbType::DateTimeOffset | DbType::Time, Some(precision), ..) => {
                // `timestamp(3) with time zone`
                let (first, rest) = name.split_once(' ').unwrap_or((name, ""));
                format!("{first}({precision}) {rest}")
            }
            _ => name.to_owned(),
        }
    }

    fn column_name<'a>(&self, entity_type: &EntityType, property: &'a Property) -> &'a str {
        // Views have no system columns.
        if is_xmin(property) && !entity_type.is_view() { "xmin" } else { property.column_name() }
    }

    fn is_column_nullable(&self, property: &Property) -> bool {
        property.is_nullable() && !is_generated_integer(property)
    }

    fn is_system_column(&self, property: &Property) -> bool {
        is_xmin(property)
    }

    fn max_identifier_length(&self) -> Option<usize> {
        Some(63)
    }

    fn type_name(&self, db_type: DbType) -> &'static str {
        match db_type {
            DbType::Boolean => "boolean",
            DbType::SByte | DbType::Byte | DbType::Int16 => "smallint",
            DbType::UInt16 | DbType::Int32 => "integer",
            DbType::UInt32 | DbType::Int64 => "bigint",
            DbType::UInt64 | DbType::Decimal => "numeric",
            DbType::Single => "real",
            DbType::Double => "double precision",
            DbType::Binary => "bytea",
            DbType::Guid => "uuid",
            DbType::DateTime | DbType::DateTimeOffset => "timestamp with time zone",
            DbType::Date => "date",
            DbType::Time => "time without time zone",
            DbType::TimeSpan => "interval",
            _ => "text",
        }
    }

    fn translate_method(&self, method: Method, arguments: &[MethodArgument<'_>]) -> Option<SqlExpression> {
        query::translate_method(method, arguments)
    }

    fn translate_binary(
        &self,
        operator: BinaryOperator,
        db_type: DbType,
        left: &SqlExpression,
        right: &SqlExpression,
    ) -> Option<SqlExpression> {
        query::translate_binary(operator, db_type, self.type_name(db_type), left, right)
    }

    fn translate_aggregate(
        &self,
        aggregate: Aggregate,
        db_type: DbType,
        value: &SqlExpression,
    ) -> Option<SqlExpression> {
        query::translate_aggregate(aggregate, db_type, value)
    }

    fn translate_cast(&self, operand: &SqlExpression, from: DbType, to: DbType) -> Option<SqlExpression> {
        query::translate_cast(operand, from, to, self.type_name(to))
    }

    fn translate_in(
        &self,
        operand: &SqlExpression,
        _db_type: DbType,
        values: &[DbValue],
        is_in: bool,
    ) -> Option<SqlExpression> {
        query::translate_in(operand, values, is_in)
    }

    fn cast_aggregate(
        &self,
        sql: SqlExpression,
        aggregate: Aggregate,
        source: Option<DbType>,
        result: DbType,
    ) -> SqlExpression {
        // `COUNT` returns `bigint`, `SUM` a type that is larger than that of the
        // values, and `AVG` of `real` is `double precision`.
        let is_other_type = match aggregate {
            Aggregate::Count => result != DbType::Int64,
            Aggregate::Sum => result.is_integer(),
            Aggregate::Average => source == Some(DbType::Single),
            _ => false,
        };
        if is_other_type { sql.cast(self.type_name(result)) } else { sql }
    }

    fn translate_store_type(&self, value: &SqlExpression, db_type: DbType, column_type: &str) -> Option<SqlExpression> {
        // PostgreSQL would use the time zone of the session.
        let is_local = db_type == DbType::DateTime && query::is_without_time_zone(column_type);
        is_local.then(|| query::switch_time_zone(value, Some(column_type)))
    }

    fn translate_assignment(
        &self,
        value: &SqlExpression,
        db_type: DbType,
        source_type: Option<&str>,
        column_type: Option<&str>,
    ) -> Option<SqlExpression> {
        // The server would convert between the types with and without time zone
        // in the time zone of the session.
        let is_local = |t: Option<&str>| t.is_some_and(query::is_without_time_zone);
        let is_converted = db_type == DbType::DateTime && is_local(source_type) != is_local(column_type);
        is_converted.then(|| query::switch_time_zone(value, source_type))
    }

    fn constant_type_name(&self, db_type: DbType, column_type: &str) -> Option<String> {
        // `serial` is only a type for columns, and `char` is `char(1)`.
        let name = column_type.trim().to_ascii_lowercase();
        let is_fixed = name.starts_with("char") && !name.starts_with("character varying");
        if db_type.is_integer() || is_fixed || name.starts_with("bpchar") {
            return None;
        }
        // Without the length, as in `timestamp(3) without time zone`.
        Some(match (name.find('('), name.find(')')) {
            (Some(start), Some(end)) if start < end => format!("{}{}", &name[..start], &name[end + 1..]),
            _ => column_type.to_owned(),
        })
    }

    fn null_ordering(&self, is_descending: bool) -> Option<&'static str> {
        self.reverse_null_ordering.then_some(if is_descending { "NULLS LAST" } else { "NULLS FIRST" })
    }

    /// The protocol counts them with 16 bits.
    fn max_parameters(&self) -> usize {
        65535
    }

    fn validate(&self, model: &RelationalModel, _options: &CoreOptions) -> Result<()> {
        for table in model.tables() {
            let entity_type = table.entity_type();
            // Nothing is added to a view.
            if entity_type.is_view() {
                continue;
            }
            for property in entity_type.properties().iter().filter(|p| is_generated_integer(p)) {
                let column_type = property
                    .column_type()
                    .map_or_else(|| self.store_type(&DatabaseColumn::from_property(property)), str::to_owned);
                if !can_be_identity(&column_type) {
                    return Err(Exception::invalid_operation(format!(
                        "The property '{}.{}' has generated values, but PostgreSQL only generates values for the \
                         types 'smallint', 'integer' and 'bigint', and not for '{column_type}'. Change the type, or \
                         configure the property with 'value_generated_never' and set its value.",
                        entity_type.name(),
                        property.name()
                    )));
                }
            }
        }
        Ok(())
    }

    fn is_identity(&self, _: &EntityType, property: &Property) -> bool {
        is_generated_integer(property)
    }

    fn identity_clause(&self, column: &DatabaseColumn) -> &'static str {
        if column.column_type.as_deref().is_some_and(is_serial) { "" } else { " GENERATED BY DEFAULT AS IDENTITY" }
    }

    fn default_for_rows(&self, column: &DatabaseColumn) -> Option<DbValue> {
        let column_type = column.column_type.clone().unwrap_or_else(|| self.store_type(column));
        match column.db_type {
            // An empty text isn't valid as `jsonb`, or for an enum.
            DbType::String if !is_text(&column_type) => None,
            db_type => Some(db_type.default_value()),
        }
    }

    fn generate_migration(
        &self,
        operations: &[MigrationOperation],
        model: &mut DatabaseModel,
    ) -> Result<MigrationScript> {
        migrations_sql::generate(self, operations, model)
    }

    fn migrations_lock(&self) -> MigrationsLock {
        migrations_sql::migrations_lock()
    }

    fn table_exists_command(&self, table: &TableName) -> DbCommand {
        // Found in the schemas of `search_path`, like the table itself.
        let name = NpgsqlSqlGenerationHelper.delimit_table(&table.name, table.schema.as_deref());
        DbCommand {
            parameters: vec![DbValue::String(name)],
            columns: Arc::new([DbType::Boolean]),
            ..DbCommand::new("SELECT to_regclass($1) IS NOT NULL;")
        }
    }

    fn create_schema_statement(&self, name: &str) -> Option<String> {
        if name == "public" {
            return None;
        }
        let schema = NpgsqlSqlGenerationHelper.delimit_identifier(name);
        // `IF NOT EXISTS` needs the right to create schemas also if there is
        // one.
        let mut literal = String::new();
        append_literal(&mut literal, &DbValue::String(name.to_owned())).ok()?;
        if name.contains('$') {
            return Some(format!("CREATE SCHEMA IF NOT EXISTS {schema};"));
        }
        Some(format!(
            "DO $EF$\nBEGIN\n    IF NOT EXISTS(SELECT 1 FROM pg_namespace WHERE nspname = {literal}) THEN\n        \
             CREATE SCHEMA {schema};\n    END IF;\nEND $EF$;"
        ))
    }

    fn lock_command(&self) -> Option<DbCommand> {
        // Any number that others don't use: "rustnet" in ASCII.
        Some(DbCommand::new("SELECT pg_advisory_xact_lock(32217247051376756);"))
    }

    /// `NpgsqlDatabaseCreator.CreateHasTablesCommand()`
    fn has_tables_command(&self) -> DbCommand {
        DbCommand {
            columns: Arc::new([DbType::Boolean]),
            ..DbCommand::new(
                "SELECT EXISTS (\n    SELECT 1 FROM pg_class AS cls\n    JOIN pg_namespace AS ns ON ns.oid = \
                 cls.relnamespace\n    WHERE cls.relkind IN ('r', 'v', 'm', 'f', 'p')\n    AND ns.nspname NOT IN \
                 ('pg_catalog', 'information_schema')\n    AND NOT EXISTS (\n        SELECT 1 FROM pg_depend\n        \
                 WHERE classid = 'pg_catalog.pg_class'::regclass AND objid = cls.oid AND deptype IN ('e', 'x')));",
            )
        }
    }

    fn exists<'a>(
        &'a self,
        connection: &'a dyn DbConnection,
        timeout: Duration,
        token: &'a CancellationToken,
    ) -> DatabaseFuture<'a, bool> {
        Box::pin(async move {
            // In a transaction, the database can't be gone.
            if connection.is_open() {
                return Ok(true);
            }
            let mut is_retry = false;
            loop {
                let result = async {
                    connection.open(token).await?;
                    let _opened = Opened(connection);
                    // The connection can come from the pool, and be lost
                    // without knowing it.
                    run(connection, DbCommand::new("SELECT 1;"), timeout, token).await
                };
                return match result.await {
                    Ok(_) => Ok(true),
                    Err(error) if error.sql_state() == Some(PostgresErrorCodes::INVALID_CATALOG_NAME) => Ok(false),
                    // Lost, not refused: a new connection tells more. The
                    // server may have said that it closes it (57P01).
                    Err(error)
                        if !is_retry
                            && error.is_transient()
                            && error.sql_state().is_none_or(|state| state.starts_with("57P")) =>
                    {
                        is_retry = true;
                        continue;
                    }
                    Err(error) => Err(error),
                };
            }
        })
    }

    fn create<'a>(
        &'a self,
        connection: &'a dyn DbConnection,
        timeout: Duration,
        token: &'a CancellationToken,
    ) -> DatabaseFuture<'a, bool> {
        Box::pin(async move {
            let name = NpgsqlSqlGenerationHelper.delimit_identifier(connection.database());
            let admin = self.admin_connection()?;
            admin.open(token).await?;
            let _opened = Opened(&admin);
            let command = DbCommand::new(format!("CREATE DATABASE {name};"));
            let is_new = match run(&admin, command, timeout, token).await {
                Err(error)
                    if matches!(
                        error.sql_state(),
                        Some(PostgresErrorCodes::DUPLICATE_DATABASE | PostgresErrorCodes::UNIQUE_VIOLATION)
                    ) =>
                {
                    false
                }
                result => result.map(|_| true)?,
            };
            Pool::clear(self.settings()?);
            Ok(is_new)
        })
    }

    fn delete<'a>(
        &'a self,
        connection: &'a dyn DbConnection,
        timeout: Duration,
        token: &'a CancellationToken,
    ) -> DatabaseFuture<'a, ()> {
        Box::pin(async move {
            let admin = self.admin_connection()?;
            admin.open(token).await?;
            let _opened = Opened(&admin);
            connection.force_close();
            Pool::clear(self.settings()?);
            let version = DbCommand {
                columns: Arc::new([DbType::Int32]),
                ..DbCommand::new("SELECT current_setting('server_version_num')::integer;")
            };
            let rows = run(&admin, version, timeout, token).await?;
            let name = NpgsqlSqlGenerationHelper.delimit_identifier(connection.database());
            // Others can still be connected to it.
            let can_force = matches!(rows.first().map(Vec::as_slice), Some([DbValue::Int32(130_000..)]));
            if !can_force {
                let command = DbCommand {
                    parameters: vec![DbValue::String(connection.database().to_owned())],
                    ..DbCommand::new("SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname = $1;")
                };
                run(&admin, command, timeout, token).await?;
            }
            let force = if can_force { " WITH (FORCE)" } else { "" };
            run(&admin, DbCommand::new(format!("DROP DATABASE {name}{force};")), timeout, token).await.map(drop)
        })
    }
}

impl NpgsqlProvider {
    fn settings(&self) -> Result<&NpgsqlConnectionStringBuilder> {
        match &self.source {
            Source::Settings(settings) => Ok(settings),
            Source::Connection(connection) => Ok(connection.settings()),
            Source::Invalid(error) => Err(error.clone()),
        }
    }

    /// A connection to the database that always exists.
    fn admin_connection(&self) -> Result<NpgsqlConnection> {
        let mut settings = self.settings()?.clone();
        settings.database = Some(self.admin_database.clone());
        settings.pooling = false;
        Ok(NpgsqlConnection::with_settings(Arc::new(settings)))
    }
}

/// Takes back one `open` when it is dropped.
struct Opened<'a>(&'a dyn DbConnection);

impl Drop for Opened<'_> {
    fn drop(&mut self) {
        self.0.close();
    }
}

async fn run(
    connection: &dyn DbConnection,
    command: DbCommand,
    timeout: Duration,
    token: &CancellationToken,
) -> Result<Vec<Vec<DbValue>>> {
    let batch = DbBatch { commands: vec![command], kind: BatchKind::Update, transaction: None, timeout };
    let mut result = connection.execute(Arc::new(batch), token).await;
    match result.error {
        Some(error) => Err(error),
        None => Ok(result.results.pop().unwrap_or_default().rows),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::check_time;

    #[test]
    fn defaults_for_rows() {
        let provider = NpgsqlProvider {
            source: Source::from_connection_string("Host=localhost"),
            admin_database: "postgres".into(),
            reverse_null_ordering: false,
        };
        let default = |db_type, column_type: Option<&str>| {
            let mut column = DatabaseColumn::new("c", db_type, false);
            column.column_type = column_type.map(Into::into);
            provider.default_for_rows(&column)
        };
        let text = Some(DbValue::String(String::new()));
        for column_type in [None, Some("citext"), Some("VARCHAR(10)")] {
            assert_eq!(default(DbType::String, column_type), text);
        }
        for column_type in ["jsonb", "mood", "uuid"] {
            assert_eq!(default(DbType::String, Some(column_type)), None);
        }
        assert_eq!(default(DbType::Int32, None), Some(DbValue::Int32(0)));
        // Works for columns with and without time zone.
        let default = default(DbType::DateTime, None).unwrap();
        assert!(["timestamptz", "timestamp"].iter().all(|column_type| check_time(column_type, &default).is_ok()));
    }
}
