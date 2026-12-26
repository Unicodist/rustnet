//! `NpgsqlMigrationsSqlGenerator` and `NpgsqlHistoryRepository`

use std::sync::Arc;

use rustnet_entity_framework_core::{DbType, DbValue};
use rustnet_entity_framework_core_relational::migrations::{
    DatabaseColumn, DatabaseModel, DatabaseTable, MigrationBuilder, MigrationOperation, MigrationScript,
    MigrationsLock, MigrationsSqlGenerator, TableName,
};
use rustnet_entity_framework_core_relational::storage::{DbCommand, IRelationalProvider};
use rustnet_system::{Exception, Result};

use crate::provider::is_serial;
use crate::value::check_time;

/// `NpgsqlMigrationBuilderExtensions`
pub trait NpgsqlMigrationBuilderExtensions {
    /// `IsNpgsql()`: whether the migration is for a PostgreSQL database.
    fn is_npgsql(&self) -> bool;
}

impl NpgsqlMigrationBuilderExtensions for MigrationBuilder {
    fn is_npgsql(&self) -> bool {
        self.active_provider() == env!("CARGO_PKG_NAME")
    }
}

/// `Generate(operations, model)`
pub(crate) fn generate(
    provider: &dyn IRelationalProvider,
    operations: &[MigrationOperation],
    model: &mut DatabaseModel,
) -> Result<MigrationScript> {
    let mut sql = MigrationsSqlGenerator::new(provider);
    for operation in operations {
        check_times(&sql, operation, model)?;
        match operation {
            MigrationOperation::AlterColumn { table, column } => {
                let definition = model.find_table(table);
                match definition.and_then(|t| t.find_column(&column.name).map(|old| (t, old))) {
                    Some((definition, old)) if is_other_computation(old, column) => {
                        replace_columns(&mut sql, table, definition, &[column], |_| Ok(()))?;
                    }
                    Some((definition, old)) => {
                        let dependents = dependent_columns(&sql, definition, old, column);
                        replace_columns(&mut sql, table, definition, &dependents, |sql| {
                            alter_column(sql, table, Some(old), column)
                        })?;
                    }
                    None => alter_column(&mut sql, table, None, column)?,
                }
            }
            MigrationOperation::RenameTable { table, new_name } => rename_table(&mut sql, table, new_name)?,
            MigrationOperation::RenameIndex { table, name, new_name } => {
                let index = sql.table(&TableName { name: name.clone(), schema: table.schema.clone() });
                let new_name = sql.identifier(new_name);
                sql.statement(format!("ALTER INDEX {index} RENAME TO {new_name};"));
            }
            MigrationOperation::InsertData { table, columns, .. } => {
                sql.generate(operation)?;
                let known = model.find_table(table).map_or(&[][..], |t| &t.columns);
                for column in
                    known.iter().filter(|c| (c.is_identity || has_serial_type(c)) && columns.contains(&c.name))
                {
                    restart_identity(&mut sql, table, column)?;
                }
            }
            _ => sql.generate(operation)?,
        }
        model.apply(operation);
    }
    Ok(sql.into_script())
}

fn has_serial_type(column: &DatabaseColumn) -> bool {
    column.column_type.as_deref().is_some_and(is_serial)
}

/// The type `serial` is only for new columns. They have this type then.
fn type_of_values(column_type: &str) -> String {
    match column_type.trim().to_ascii_lowercase().as_str() {
        "smallserial" | "serial2" => "smallint".to_owned(),
        "serial" | "serial4" => "integer".to_owned(),
        "bigserial" | "serial8" => "bigint".to_owned(),
        _ => column_type.to_owned(),
    }
}

/// The name of the sequence that numbers the rows of a table, whose name is
/// quoted.
fn serial_sequence(sql: &MigrationsSqlGenerator<'_>, table: &str, column: &DatabaseColumn) -> Result<String> {
    let (table, column) = (DbValue::String(table.to_owned()), DbValue::String(column.name.clone()));
    Ok(format!("pg_get_serial_sequence({}, {})", sql.literal(&table)?, sql.literal(&column)?))
}

/// Refuses a `DateTime` that a save would refuse too: the server would convert
/// it with the time zone of the session.
fn check_times(sql: &MigrationsSqlGenerator<'_>, operation: &MigrationOperation, model: &DatabaseModel) -> Result<()> {
    let check = |column: &DatabaseColumn, value: &DbValue| check_time(&sql.column_type(column), value);
    let check_default = |c: &DatabaseColumn| c.default_value.as_ref().map_or(Ok(()), |value| check(c, value));
    let check_rows = |table: &TableName, columns: &[String], rows: &[Vec<DbValue>]| {
        let table = model.find_table(table);
        for (position, column) in columns.iter().enumerate() {
            let Some(column) = table.and_then(|t| t.find_column(column)) else { continue };
            rows.iter().filter_map(|row| row.get(position)).try_for_each(|value| check(column, value))?;
        }
        Ok(())
    };
    match operation {
        MigrationOperation::CreateTable(table) => table.columns.iter().try_for_each(check_default),
        MigrationOperation::AddColumn { column, .. } | MigrationOperation::AlterColumn { column, .. } => {
            check_default(column)
        }
        MigrationOperation::InsertData { table, columns, values } => check_rows(table, columns, values),
        MigrationOperation::UpdateData { table, key_columns, key_values, columns, values } => {
            check_rows(table, key_columns, key_values)?;
            check_rows(table, columns, values)
        }
        MigrationOperation::DeleteData { table, key_columns, key_values } => check_rows(table, key_columns, key_values),
        _ => Ok(()),
    }
}

/// The generated numbers go on after those that rows were inserted with.
fn restart_identity(sql: &mut MigrationsSqlGenerator<'_>, table: &TableName, column: &DatabaseColumn) -> Result<()> {
    let table = sql.table(table);
    let sequence = serial_sequence(sql, &table, column)?;
    let name = sql.identifier(&column.name);
    sql.statement(format!(
        "SELECT setval(\n    {sequence},\n    GREATEST(\n        (SELECT MAX({name}) FROM {table}) + 1,\n        \
         nextval({sequence})),\n    false);"
    ));
    Ok(())
}

fn rename_table(sql: &mut MigrationsSqlGenerator<'_>, table: &TableName, new_name: &TableName) -> Result<()> {
    let mut table = table.clone();
    if table.name != new_name.name {
        let (old, new) = (sql.table(&table), sql.identifier(&new_name.name));
        sql.statement(format!("ALTER TABLE {old} RENAME TO {new};"));
        table.name.clone_from(&new_name.name);
    }
    if table.schema != new_name.schema {
        let table_name = sql.table(&table);
        match &new_name.schema {
            Some(schema) => {
                let schema = sql.identifier(schema);
                sql.statement(format!("ALTER TABLE {table_name} SET SCHEMA {schema};"));
            }
            // The default one depends on the connection.
            None => {
                let table_name = sql.literal(&DbValue::String(table_name))?;
                sql.statement(format!(
                    "DO $EF$\nBEGIN\n    EXECUTE format('ALTER TABLE %s SET SCHEMA %I', {table_name}, \
                     current_schema());\nEND $EF$;"
                ));
            }
        }
    }
    Ok(())
}

fn is_other_computation(old: &DatabaseColumn, new: &DatabaseColumn) -> bool {
    new.computed_column_sql.is_some()
        && (&old.computed_column_sql, old.is_stored) != (&new.computed_column_sql, new.is_stored)
}

/// The computed columns that depend on a column whose type or collation changes.
/// PostgreSQL refuses that while they exist.
fn dependent_columns<'t>(
    sql: &MigrationsSqlGenerator<'_>,
    definition: &'t DatabaseTable,
    old: &DatabaseColumn,
    new: &DatabaseColumn,
) -> Vec<&'t DatabaseColumn> {
    let is_same_type = sql.column_type(old).eq_ignore_ascii_case(&sql.column_type(new));
    if is_same_type && old.collation == new.collation {
        return Vec::new();
    }
    let others = definition.columns.iter().filter(|c| c.name != new.name);
    others.filter(|c| c.uses_column(&new.name)).collect()
}

/// Drops computed columns and adds them again, `columns`, after a change. There
/// is no other way to change how they are calculated, or what they are
/// calculated from. Dropping them also drops the indexes and constraints with
/// them (.NET loses them), so they are made again.
fn replace_columns(
    sql: &mut MigrationsSqlGenerator<'_>,
    table: &TableName,
    definition: &DatabaseTable,
    columns: &[&DatabaseColumn],
    change: impl FnOnce(&mut MigrationsSqlGenerator<'_>) -> Result<()>,
) -> Result<()> {
    let has_column = |names: &[String]| columns.iter().any(|c| names.contains(&c.name));
    // PostgreSQL knows which columns a condition uses; here, its text is enough
    // to make it again.
    let uses = |uses_column: &dyn Fn(&str) -> bool| columns.iter().any(|c| uses_column(&c.name));
    let checks: Vec<_> = definition.check_constraints.iter().filter(|c| uses(&|name| c.uses_column(name))).collect();
    let indexes: Vec<_> = definition.indexes.iter().filter(|i| uses(&|name| i.uses_column(name))).collect();
    let table = || table.clone();
    for check in &checks {
        sql.generate(&MigrationOperation::DropCheckConstraint { table: table(), name: check.name.clone() })?;
    }
    for index in &indexes {
        sql.generate(&MigrationOperation::DropIndex { table: table(), name: index.name.clone() })?;
    }
    for column in columns {
        sql.generate(&MigrationOperation::DropColumn { table: table(), name: column.name.clone() })?;
    }
    change(sql)?;
    for column in columns {
        sql.generate(&MigrationOperation::AddColumn { table: table(), column: (*column).clone() })?;
    }
    for key in definition.primary_key.iter().filter(|k| has_column(&k.columns)) {
        sql.generate(&MigrationOperation::AddPrimaryKey { table: table(), key: key.clone() })?;
    }
    for constraint in definition.unique_constraints.iter().filter(|c| has_column(&c.columns)) {
        sql.generate(&MigrationOperation::AddUniqueConstraint { table: table(), constraint: constraint.clone() })?;
    }
    for foreign_key in definition.foreign_keys.iter().filter(|f| has_column(&f.columns)) {
        sql.generate(&MigrationOperation::AddForeignKey { table: table(), foreign_key: foreign_key.clone() })?;
    }
    for check in checks {
        sql.generate(&MigrationOperation::AddCheckConstraint { table: table(), constraint: check.clone() })?;
    }
    for index in indexes {
        sql.generate(&MigrationOperation::CreateIndex { table: table(), index: index.clone() })?;
    }
    Ok(())
}

/// `Generate(AlterColumnOperation)`. `old` is what the column was like, or
/// `None` if no migration has created it; then everything is set.
fn alter_column(
    sql: &mut MigrationsSqlGenerator<'_>,
    table: &TableName,
    old: Option<&DatabaseColumn>,
    new: &DatabaseColumn,
) -> Result<()> {
    let name = sql.identifier(&new.name);
    let was_computed = old.is_some_and(|c| c.computed_column_sql.is_some()) && new.computed_column_sql.is_none();
    if was_computed && old.is_some_and(|c| !c.is_stored) {
        return Err(Exception::not_supported(format!(
            "PostgreSQL has no values for the column '{}' that it could keep. Add another column, copy the values with \
             'sql', and drop this one.",
            new.name
        )));
    }
    let name_of_table = table;
    let table = sql.table(table);
    let alter = |sql: &mut MigrationsSqlGenerator<'_>, change: &str| {
        sql.statement(format!("ALTER TABLE {table} ALTER COLUMN {name} {change};"));
    };

    let is_identity = |c: &DatabaseColumn| c.is_identity && !has_serial_type(c);
    if old.is_some_and(has_serial_type) != has_serial_type(new) {
        return Err(Exception::not_supported(format!(
            "The type of the column '{}' can't change from or to 'serial'. Create a sequence with 'sql', or use \
             'identity' for a new column.",
            new.name
        )));
    }
    let (default, type_name) = (sql.default_value(new)?, type_of_values(&sql.column_type(new)));
    let old_default = old.map(|c| sql.default_value(c)).transpose()?;
    let is_same_type = old.is_some_and(|c| type_of_values(&sql.column_type(c)).eq_ignore_ascii_case(&type_name));
    let mut has_default = match &old_default {
        Some(old_default) => old_default.is_some(),
        // Dropping one that there isn't does nothing.
        None => !new.is_identity,
    };
    if was_computed {
        // The values stay.
        alter(sql, "DROP EXPRESSION");
    }
    if old.is_some_and(is_identity) && !is_identity(new) {
        alter(sql, "DROP IDENTITY");
    }
    if !is_same_type || old.is_some_and(|c| c.collation != new.collation) {
        // The old one may have no meaning for the new type.
        if has_default && !is_same_type {
            alter(sql, "DROP DEFAULT");
            has_default = false;
        }
        let collation = match &new.collation {
            Some(collation) => format!(" COLLATE {}", sql.identifier(collation)),
            None if is_same_type => " COLLATE \"default\"".to_owned(),
            None => String::new(),
        };
        alter(sql, &format!("TYPE {type_name}{collation}"));
        if has_serial_type(new) {
            let sequence = serial_sequence(sql, &table, new)?;
            sql.statement(format!(
                "DO $EF$\nBEGIN\n    EXECUTE 'ALTER SEQUENCE ' || {sequence} || ' AS {type_name}';\nEND $EF$;"
            ));
        }
    }
    match (old.map(|c| c.is_nullable), new.is_nullable) {
        (Some(false) | None, true) => alter(sql, "DROP NOT NULL"),
        (Some(true) | None, false) => {
            if let Some(default) = &default {
                sql.statement(format!("UPDATE {table} SET {name} = {default} WHERE {name} IS NULL;"));
            }
            alter(sql, "SET NOT NULL");
        }
        _ => {}
    }
    let is_same_default = old_default.is_some_and(|old_default| old_default == default) && is_same_type;
    match &default {
        Some(default) if !is_same_default => alter(sql, &format!("SET DEFAULT {default}")),
        None if has_default => alter(sql, "DROP DEFAULT"),
        _ => {}
    }
    if is_identity(new) && old.is_none_or(|c| !c.is_identity) {
        alter(sql, "ADD GENERATED BY DEFAULT AS IDENTITY");
        restart_identity(sql, name_of_table, new)?;
    }
    Ok(())
}

/// Any number that others don't use: "migrate" in ASCII.
const LOCK_KEY: i64 = 0x6d_6967_7261_7465;

/// An advisory lock, which doesn't keep others from reading the history. The one
/// of a session ends with it, also if the application crashes.
pub(crate) fn migrations_lock() -> MigrationsLock {
    let boolean = |text: String| DbCommand { columns: Arc::new([DbType::Boolean]), ..DbCommand::new(text) };
    MigrationsLock {
        prepare: None,
        try_lock_transaction: boolean(format!("SELECT pg_try_advisory_xact_lock({LOCK_KEY});")),
        try_lock: boolean(format!("SELECT pg_try_advisory_lock({LOCK_KEY});")),
        unlock: format!("SELECT pg_advisory_unlock({LOCK_KEY});"),
    }
}
