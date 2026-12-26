//! `Microsoft.EntityFrameworkCore.Design` for SQL databases: what the commands
//! of `rustnet ef` do inside the application.

mod code_generator;

use std::sync::Arc;

use rustnet_entity_framework_core::metadata::Property;
use rustnet_extensions_logging_abstractions::{
    EventId, ILogger, ILoggerFactory, ILoggerProvider, LogLevel, LogState, LoggerScope, NullLoggerFactory, ScopeState,
};
use rustnet_system::{DateTime, Exception, Result};
use rustnet_threading::CancellationToken;
use serde_json::{Map, Value, json};

use crate::connection::RelationalConnection;
use crate::database::RelationalDatabase;
use crate::metadata::{RelationalModel, Table};
use crate::migrations::{
    DatabaseModel, INITIAL_DATABASE, MigrationDifferences, MigrationOperation, MigrationsModelDiffer, Migrator,
    TableName, contains, name, split_id,
};
use crate::storage::IRelationalProvider;

use code_generator::{MigrationsCodeGenerator, snake_case, struct_name};

type Arguments = Map<String, Value>;

/// The format of the time in an id.
const TIMESTAMP_FORMAT: &str = "yyyyMMddHHmmss";

/// Runs a command.
pub(crate) async fn execute(
    database: &RelationalDatabase,
    command: &str,
    arguments: &Arguments,
    token: &CancellationToken,
) -> Result<Value> {
    let database = &with_console(database, text(arguments, "connection"))?;
    let migrator = Migrator::new(database)?;
    match command {
        "migrations add" => add_migration(database, &migrator, arguments),
        "migrations list" => list_migrations(&migrator, arguments, token).await,
        "migrations remove" => remove_migration(&migrator, arguments, token).await,
        "migrations has-pending-model-changes" => {
            Ok(json!({ "hasPendingModelChanges": migrator.has_pending_model_changes()? }))
        }
        "database update" => {
            migrator.migrate(text(arguments, "migration"), token).await?;
            Ok(json!({}))
        }
        "database drop" => {
            let exists = database.exists(token).await?;
            let is_dry_run = arguments.get("dryRun") == Some(&Value::Bool(true));
            let is_deleted = !is_dry_run && database.ensure_deleted(token).await?;
            let db = &database.connection.db;
            Ok(json!({
                "database": db.database(),
                "dataSource": db.data_source(),
                "exists": exists,
                "isDeleted": is_deleted,
            }))
        }
        "dbcontext info" => {
            let db = &database.connection.db;
            Ok(json!({
                "providerName": database.connection.provider.name(),
                "databaseName": db.database(),
                "dataSource": db.data_source(),
                "options": options(database),
            }))
        }
        "dbcontext script" => Ok(json!({ "script": database.model.create_script(&*database.connection.provider)? })),
        _ => Err(Exception::not_supported(format!("The application doesn't know the command '{command}'."))),
    }
}

fn text<'a>(arguments: &'a Arguments, name: &str) -> Option<&'a str> {
    arguments.get(name).and_then(Value::as_str)
}

/// `IDbContextOptions.BuildOptionsFragment()`
fn options(database: &RelationalDatabase) -> String {
    let options = &database.options;
    let mut fragments = Vec::new();
    if let Some(timeout) = options.command_timeout {
        fragments.push(format!("CommandTimeout={}", timeout.as_secs()));
    }
    if let Some(size) = options.max_batch_size {
        fragments.push(format!("MaxBatchSize={size}"));
    }
    if let Some(table) = &options.migrations_history_table {
        let schema = table.schema.as_ref().map(|schema| format!("{schema}.")).unwrap_or_default();
        fragments.push(format!("MigrationsHistoryTable={schema}{}", table.name));
    }
    if database.connection.sensitive {
        fragments.push("SensitiveDataLoggingEnabled".to_owned());
    }
    if fragments.is_empty() { "None".to_owned() } else { fragments.join(" ") }
}

/// The same database, whose messages about migrations the user of the command
/// sees too. With `connection`, another one of the same kind.
fn with_console(database: &RelationalDatabase, connection: Option<&str>) -> Result<RelationalDatabase> {
    let logger_factory: Arc<dyn ILoggerFactory> =
        Arc::new(ConsoleLoggerFactory { application: database.logger_factory.clone() });
    let provider = match connection {
        Some(connection) => database.connection.provider.with_connection_string(connection)?,
        None => database.connection.provider.clone(),
    };
    let db = match connection {
        Some(_) => provider.create_connection()?,
        // A database in memory only lives in this one.
        None => database.connection.db.clone(),
    };
    let connection = RelationalConnection::new(
        provider,
        db,
        database.options.command_timeout,
        Some(&logger_factory),
        database.connection.sensitive,
    );
    Ok(RelationalDatabase {
        model: database.model.clone(),
        connection: Arc::new(connection),
        options: database.options.clone(),
        logger_factory: Some(logger_factory),
    })
}

/// `OperationLoggerProvider`: prints what happens to migrations.
struct ConsoleLoggerFactory {
    application: Option<Arc<dyn ILoggerFactory>>,
}

struct ConsoleLogger {
    application: Arc<dyn ILogger>,
}

impl ILoggerFactory for ConsoleLoggerFactory {
    fn create_logger(&self, category_name: &str) -> Arc<dyn ILogger> {
        let application = match &self.application {
            Some(factory) => factory.create_logger(category_name),
            None => NullLoggerFactory.create_logger(category_name),
        };
        if category_name == "Microsoft.EntityFrameworkCore.Migrations" {
            Arc::new(ConsoleLogger { application })
        } else {
            application
        }
    }

    fn add_provider(&self, provider: Arc<dyn ILoggerProvider>) {
        if let Some(application) = &self.application {
            application.add_provider(provider);
        }
    }
}

impl ILogger for ConsoleLogger {
    fn log(&self, log_level: LogLevel, event_id: EventId, state: &dyn LogState, exception: Option<&Exception>) {
        if log_level >= LogLevel::Information {
            eprintln!("{state}");
        }
        if self.application.is_enabled(log_level) {
            self.application.log(log_level, event_id, state, exception);
        }
    }

    fn is_enabled(&self, log_level: LogLevel) -> bool {
        log_level >= LogLevel::Information || self.application.is_enabled(log_level)
    }

    fn begin_scope(&self, state: ScopeState) -> LoggerScope {
        self.application.begin_scope(state)
    }
}

/// `MigrationsScaffolder.ScaffoldMigration(...)`
fn add_migration(database: &RelationalDatabase, migrator: &Migrator<'_>, arguments: &Arguments) -> Result<Value> {
    let migration = text(arguments, "name").unwrap_or_default().trim();
    // DesignStrings.CircularBaseClassDependency
    if migration.eq_ignore_ascii_case("migration") {
        return Err(Exception::invalid_operation("You cannot add a migration with the name 'Migration'."));
    }
    // Rust only allows other letters in the names of structs, not of files.
    let is_allowed = |c: char| c.is_ascii_alphanumeric() || matches!(c, ' ' | '_' | '-' | '.');
    let struct_name = struct_name(migration).filter(|_| migration.chars().all(is_allowed));
    let struct_name = struct_name.ok_or_else(|| {
        Exception::invalid_operation(format!(
            "'{migration}' can't be the name of a migration. Use letters from A to Z and digits, as in 'AddBlogRating'."
        ))
    })?;
    let ids = migrator.ids();
    let is_used = |id: &String| name(id).eq_ignore_ascii_case(migration) || is_struct_name(name(id), &struct_name);
    if ids.iter().any(is_used) {
        // DesignStrings.DuplicateMigrationName
        return Err(Exception::invalid_operation(format!("The name '{migration}' is used by an existing migration.")));
    }
    let id = format!("{}_{migration}", next_timestamp(DateTime::utc_now(), ids.last())?);
    if let Some(last) = ids.last().filter(|last| **last >= id) {
        return Err(Exception::invalid_operation(format!(
            "A new migration has to come after '{last}', the last one, but ids are in alphabetical order. Give that \
             one an id that starts with a time, such as '20270131120000_{}'.",
            name(last)
        )));
    }

    let provider = &*database.connection.provider;
    let source = migrator.all_applied()?;
    let differences = MigrationsModelDiffer::new(provider).get_differences(&source, &database.model)?;
    // The code calls the application's rustnet, whatever its name there is.
    let root = text(arguments, "root").unwrap_or("rustnet");
    let code = MigrationsCodeGenerator::generate(root, &id, &struct_name, &differences)?;
    // What the database can't do is better known now.
    let mut model = source.clone();
    let mut warnings = missing_information(&source, &differences.up);
    warnings.extend(incomplete_values(&database.model, provider, &differences.up));
    for operations in [&differences.up, &differences.down] {
        if let Err(error) = provider.generate_migration(operations, &mut model) {
            warnings.push(format!("The database can't do all of this: {}", error.message()));
            break;
        }
    }
    Ok(json!({
        "id": id,
        "structName": struct_name,
        "fileName": format!("m{}_{}.rs", split_id(&id).0, snake_case(&struct_name)),
        "code": code,
        "renames": renames(&differences),
        "isDestructive": is_destructive(&source, &differences.up),
        "isEmpty": differences.up.is_empty(),
        "warnings": warnings,
        "migrations": ids,
    }))
}

fn is_struct_name(migration: &str, name: &str) -> bool {
    struct_name(migration).is_some_and(|other| other.eq_ignore_ascii_case(name))
}

/// `MigrationsIdGenerator.GenerateId(name)`: the time of a migration, which must
/// come after the `last` one.
fn next_timestamp(now: DateTime, last: Option<&String>) -> Result<String> {
    let now = now.to_string_format(TIMESTAMP_FORMAT)?;
    match last.map(|last| split_id(last).0) {
        Some(last) if *now <= *last => {
            DateTime::parse_exact(last, TIMESTAMP_FORMAT)?.add_seconds(1.0)?.to_string_format(TIMESTAMP_FORMAT)
        }
        _ => Ok(now),
    }
}

/// What was taken for the same table or column with another name, in words.
fn renames(differences: &MigrationDifferences) -> Vec<String> {
    let renames = differences.up.iter().filter_map(|operation| match operation {
        MigrationOperation::RenameTable { table, new_name } => {
            Some(format!("the table '{}' to '{}'", table.name, new_name.name))
        }
        MigrationOperation::RenameColumn { table, name, new_name } => {
            Some(format!("the column '{name}' of the table '{}' to '{new_name}'", table.name))
        }
        _ => None,
    });
    renames.collect()
}

/// What the model doesn't say, so only the user can write it: other expressions
/// for the computed columns that use a column which is dropped, and values for
/// rows.
fn missing_information(source: &DatabaseModel, operations: &[MigrationOperation]) -> Vec<String> {
    let mut model = source.clone();
    let mut warnings = Vec::new();
    for operation in operations {
        let had_nulls = |table: &TableName, name: &str| {
            model.find_table(table).and_then(|t| t.find_column(name)).is_none_or(|old| old.is_nullable)
        };
        let needs_default = match operation {
            MigrationOperation::AddColumn { table, column } | MigrationOperation::AlterColumn { table, column } => {
                let has_value = column.is_identity
                    || column.default_value.is_some()
                    || column.default_value_sql.is_some()
                    || column.computed_column_sql.is_some();
                (!column.is_nullable && !has_value && had_nulls(table, &column.name)).then_some((table, column))
            }
            _ => None,
        };
        warnings.extend(needs_default.map(|(table, column)| {
            format!(
                "The column '{}' of the table '{}' can't be null, and no value of its type is known for the rows \
                 that there are. Add one with '.default_value(...)' if there can be rows.",
                column.name, table.name
            )
        }));
        model.apply(operation);
        let MigrationOperation::DropColumn { table, name } = operation else { continue };
        let columns = model.find_table(table).into_iter().flat_map(|t| &t.columns);
        let broken = columns.filter(|c| c.uses_column(name));
        warnings.extend(broken.map(|column| {
            format!(
                "The database computes the column '{}' of the table '{}' with the column '{name}', which this \
                 migration drops. Drop or change the computed column before that.",
                column.name, table.name
            )
        }));
    }
    warnings
}

/// New columns that values of a complex property need, although they can be null
/// because the complex property can be. No default would be right for all rows.
fn incomplete_values(
    model: &RelationalModel,
    provider: &dyn IRelationalProvider,
    operations: &[MigrationOperation],
) -> Vec<String> {
    let mut warnings = Vec::new();
    for entity_type in model.tables().iter().map(Table::entity_type).filter(|e| !e.is_view()) {
        let table_name =
            TableName { name: entity_type.table_name().into(), schema: entity_type.schema().map(Into::into) };
        let is_new = |property: &Property| {
            let name = provider.column_name(entity_type, property);
            operations.iter().any(|operation| {
                matches!(operation, MigrationOperation::AddColumn { table, column }
                    if *table == table_name && column.name == name)
            })
        };
        let properties = entity_type.properties();
        for property in properties.iter().filter(|p| p.needs_value() && !p.has_default_value() && is_new(p)) {
            let Some(marker) = property.null_markers().last() else { continue };
            if properties.iter().any(|p| p.null_markers().last() == Some(marker) && !is_new(p)) {
                let complex = properties[*marker].name().rsplit_once('.').map_or("", |(complex, _)| complex);
                warnings.push(format!(
                    "The new column '{}' of the table '{}' can be null, because '{complex}' can be, but a value of that \
                     needs it. Rows that have one can't be read correctly until you set it, for example with \
                     'migration.sql(...)'.",
                    provider.column_name(entity_type, property),
                    table_name.name
                ));
            }
        }
    }
    warnings
}

/// `MigrationOperation.IsDestructiveChange`
fn is_destructive(source: &DatabaseModel, operations: &[MigrationOperation]) -> bool {
    let mut model = source.clone();
    operations.iter().any(|operation| {
        let is_destructive = match operation {
            MigrationOperation::DropTable { .. }
            | MigrationOperation::DropColumn { .. }
            | MigrationOperation::DropSchema { .. } => true,
            MigrationOperation::AlterColumn { table, column } => {
                let old = model.find_table(table).and_then(|t| t.find_column(&column.name));
                old.is_some_and(|old| {
                    let is_shorter = |old: Option<usize>, new: Option<usize>| match (old, new) {
                        (Some(old), Some(new)) => new < old,
                        (old, new) => old.is_none() && new.is_some(),
                    };
                    (old.is_nullable && !column.is_nullable)
                        || old.db_type != column.db_type
                        || old.column_type != column.column_type
                        || is_shorter(old.max_length, column.max_length)
                        || (old.precision, old.scale) != (column.precision, column.scale)
                })
            }
            _ => false,
        };
        model.apply(operation);
        is_destructive
    })
}

/// `MigrationsOperations.GetMigrations(...)`
async fn list_migrations(migrator: &Migrator<'_>, arguments: &Arguments, token: &CancellationToken) -> Result<Value> {
    let ids = migrator.ids();
    let mut applied = None;
    let mut error = None;
    if arguments.get("noConnect") != Some(&Value::Bool(true)) {
        match migrator.applied(token).await {
            Ok(ids) => applied = Some(ids),
            Err(exception) => error = Some(exception.message().to_owned()),
        }
    }
    let migrations = ids.iter().map(|id| {
        let is_unique = ids.iter().filter(|other| name(other).eq_ignore_ascii_case(name(id))).count() == 1;
        json!({
            "id": id,
            "name": name(id),
            "safeName": if is_unique { name(id) } else { id },
            "applied": applied.as_ref().map(|applied| contains(applied, id)),
        })
    });
    Ok(json!({ "migrations": migrations.collect::<Vec<_>>(), "error": error }))
}

/// `MigrationsScaffolder.RemoveMigration(...)`. The command deletes the file.
async fn remove_migration(migrator: &Migrator<'_>, arguments: &Arguments, token: &CancellationToken) -> Result<Value> {
    let ids = migrator.ids();
    let Some((id, others)) = ids.split_last() else {
        return Err(Exception::invalid_operation("There is no migration to remove."));
    };
    let is_forced = arguments.get("force") == Some(&Value::Bool(true));
    let mut error = None;
    match migrator.applied(token).await {
        Ok(applied) if !contains(&applied, id) => {}
        Ok(_) if is_forced => {
            migrator.migrate(Some(others.last().map_or(INITIAL_DATABASE, |id| id)), token).await?;
        }
        Ok(_) => {
            // DesignStrings.RevertMigration
            return Err(Exception::invalid_operation(format!(
                "The migration '{id}' has already been applied to the database. Revert it and try again. If the \
                 migration has been applied to other databases, consider reverting its changes using a new migration \
                 instead."
            )));
        }
        // It may still be applied.
        Err(exception) if is_forced => error = Some(exception.message().to_owned()),
        Err(exception) => return Err(exception),
    }
    Ok(json!({ "id": id, "error": error }))
}

#[cfg(test)]
mod tests {
    use rustnet_entity_framework_core::DbType;

    use super::*;
    use crate::migrations::{DatabaseColumn, MigrationBuilder};

    #[test]
    fn a_new_migration_comes_after_the_others() -> Result<()> {
        let now = DateTime::new_hms(2027, 1, 31, 23, 59, 59)?;
        let next = |last: &str| next_timestamp(now, Some(&last.to_owned()));
        assert_eq!(next_timestamp(now, None)?, "20270131235959");
        assert_eq!(next("20270131235958_A")?, "20270131235959");
        assert_eq!(next("20270131235959_A")?, "20270201000000");
        assert_eq!(next("20300101000000_A")?, "20300101000001");
        // An id without a time.
        assert_eq!(next("a")?, "20270131235959");
        Ok(())
    }

    #[test]
    fn what_only_the_user_knows() {
        let mut migration = MigrationBuilder::new("test");
        migration.create_table("t", |table| {
            table.column::<String>("first");
            table.column::<String>("last");
            table.column::<String>("full").computed_column_sql("first || last", true);
        });
        let source = DatabaseModel::from_operations(migration.operations());
        let drop = |name: &str| MigrationOperation::DropColumn { table: "t".into(), name: name.into() };
        let warnings = missing_information(&source, &[drop("last")]);
        assert!(warnings.len() == 1 && warnings[0].contains("'full' of the table 't'"), "{warnings:?}");
        assert!(missing_information(&source, &[drop("full"), drop("last")]).is_empty());

        let mut column = DatabaseColumn::new("data", DbType::String, false);
        let add = MigrationOperation::AddColumn { table: "t".into(), column: column.clone() };
        let warnings = missing_information(&source, &[add]);
        assert!(warnings.len() == 1 && warnings[0].contains("'.default_value(...)'"), "{warnings:?}");
        column.default_value_sql = Some("'{}'".into());
        let add = MigrationOperation::AddColumn { table: "t".into(), column };
        assert!(missing_information(&source, &[add]).is_empty());
    }

    #[test]
    fn changes_that_can_lose_data() {
        let mut column = DatabaseColumn::new("a", DbType::String, true);
        column.max_length = Some(100);
        let mut table = MigrationBuilder::new("test");
        table.create_table("t", |table| {
            table.column::<Option<String>>("a").max_length(100);
        });
        let source = DatabaseModel::from_operations(table.operations());
        let is_destructive = |change: fn(&mut DatabaseColumn)| {
            let mut column = column.clone();
            change(&mut column);
            is_destructive(&source, &[MigrationOperation::AlterColumn { table: "t".into(), column }])
        };
        assert!(is_destructive(|c| c.is_nullable = false));
        assert!(!is_destructive(|c| c.max_length = Some(101)));
        assert!(!is_destructive(|c| c.max_length = None));
        assert!(is_destructive(|c| c.max_length = Some(99)));
        assert!(is_destructive(|c| c.db_type = DbType::Int32));
        assert!(is_destructive(|c| c.precision = Some(3)));
    }
}
