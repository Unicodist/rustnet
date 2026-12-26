//! `SqliteMigrationsSqlGenerator` and `SqliteHistoryRepository`: SQLite can only
//! change a few things about a table, so the others need a new one.

use std::borrow::Cow;
use std::sync::Arc;

use rustnet_entity_framework_core::{DbType, DbValue};
use rustnet_entity_framework_core_relational::migrations::{
    DatabaseColumn, DatabaseKey, DatabaseModel, DatabaseTable, MigrationBuilder, MigrationOperation, MigrationScript,
    MigrationsLock, MigrationsSqlGenerator, TableName,
};
use rustnet_entity_framework_core_relational::storage::{DbCommand, IRelationalProvider};
use rustnet_system::{DateTime, Exception, Guid, Result};

/// `SqliteMigrationBuilderExtensions`
pub trait SqliteMigrationBuilderExtensions {
    /// `IsSqlite()`: whether the migration is for a SQLite database.
    fn is_sqlite(&self) -> bool;
}

impl SqliteMigrationBuilderExtensions for MigrationBuilder {
    fn is_sqlite(&self) -> bool {
        self.active_provider() == env!("CARGO_PKG_NAME")
    }
}

/// A table that is created or rebuilt after more operations about it are
/// known.
struct Pending {
    name: TableName,
    /// What it was like before, or `None` for a new one.
    before: Option<DatabaseTable>,
}

/// `Generate(operations, model)`. `are_foreign_keys_checked` is what the
/// connection does outside of migrations.
pub(crate) fn generate(
    provider: &dyn IRelationalProvider,
    operations: &[MigrationOperation],
    model: &mut DatabaseModel,
    are_foreign_keys_checked: bool,
) -> Result<MigrationScript> {
    let mut generator = Generator { sql: MigrationsSqlGenerator::new(provider), pending: Vec::new(), rebuilds: false };
    for operation in operations {
        generator.operation(operation, model)?;
        model.apply(operation);
    }
    generator.flush(model)?;
    let mut script = generator.sql.into_script();
    if generator.rebuilds {
        // In case that the migration fails before it takes this back.
        script.epilogue.push("PRAGMA legacy_alter_table = 0;".to_owned());
        // Dropping the old table would delete the rows that refer to it.
        if are_foreign_keys_checked {
            script.prologue.push("PRAGMA foreign_keys = 0;".to_owned());
            script.epilogue.push("PRAGMA foreign_keys = 1;".to_owned());
            script.violations = Some(DbCommand {
                columns: Arc::new([DbType::Int64]),
                ..DbCommand::new("SELECT COUNT(*) FROM pragma_foreign_key_check;")
            });
        }
    }
    Ok(script)
}

struct Generator<'a> {
    sql: MigrationsSqlGenerator<'a>,
    pending: Vec<Pending>,
    rebuilds: bool,
}

impl Generator<'_> {
    /// `RewriteOperations`: adds the statements for an operation. `model` has
    /// the tables before it.
    fn operation(&mut self, operation: &MigrationOperation, model: &DatabaseModel) -> Result<()> {
        match operation {
            // There are no schemas.
            MigrationOperation::EnsureSchema { .. } | MigrationOperation::DropSchema { .. } => {}
            MigrationOperation::CreateTable(table) => {
                self.pending.push(Pending { name: table.name.clone(), before: None });
            }
            MigrationOperation::AddColumn { table, .. } | MigrationOperation::CreateIndex { table, .. }
                if self.is_pending(table) => {}
            MigrationOperation::AddColumn { table, column } if !self.can_add(column)? => {
                self.rebuild(table, operation, model)?;
            }
            MigrationOperation::AddColumn { .. } | MigrationOperation::CreateIndex { .. } => {
                self.sql.generate(operation)?;
            }
            MigrationOperation::AlterColumn { table, column: DatabaseColumn { name, .. } } => {
                let known = self.rebuild(table, operation, model)?;
                check(known.find_column(name).is_some(), table, "column", name)?;
            }
            MigrationOperation::DropColumn { table, name } => {
                let known = self.rebuild(table, operation, model)?;
                check(known.find_column(name).is_some(), table, "column", name)?;
                for index in known.indexes.iter().filter(|i| i.uses_column(name)) {
                    self.drop_old_index(table, &index.name);
                }
                // A new column with the same name doesn't get the old values.
                let pending = self.pending.iter_mut().filter(|p| p.name == *table);
                pending.filter_map(|p| p.before.as_mut()).for_each(|t| t.columns.retain(|c| c.name != *name));
            }
            MigrationOperation::AddPrimaryKey { table, .. }
            | MigrationOperation::AddUniqueConstraint { table, .. }
            | MigrationOperation::AddForeignKey { table, .. }
            | MigrationOperation::AddCheckConstraint { table, .. } => {
                self.rebuild(table, operation, model)?;
            }
            MigrationOperation::DropPrimaryKey { table, name } => {
                let known = self.rebuild(table, operation, model)?;
                check(known.primary_key.as_ref().is_some_and(|k| k.name == *name), table, "primary key", name)?;
            }
            MigrationOperation::DropUniqueConstraint { table, name } => {
                let known = self.rebuild(table, operation, model)?;
                check(known.unique_constraints.iter().any(|c| c.name == *name), table, "unique constraint", name)?;
            }
            MigrationOperation::DropForeignKey { table, name } => {
                let known = self.rebuild(table, operation, model)?;
                check(known.foreign_keys.iter().any(|c| c.name == *name), table, "foreign key", name)?;
            }
            MigrationOperation::DropCheckConstraint { table, name } => {
                let known = self.rebuild(table, operation, model)?;
                check(known.check_constraints.iter().any(|c| c.name == *name), table, "check constraint", name)?;
            }
            MigrationOperation::DropIndex { table, name } => {
                if self.is_pending(table) {
                    let known = model.find_table(table).is_some_and(|t| t.indexes.iter().any(|i| i.name == *name));
                    check(known, table, "index", name)?;
                    self.drop_old_index(table, name);
                } else {
                    self.sql.generate(operation)?;
                }
            }
            MigrationOperation::RenameIndex { table, name, new_name } => {
                let index = model.find_table(table).and_then(|t| t.indexes.iter().find(|i| i.name == *name));
                let index = index.ok_or_else(|| invalid_operation(operation))?;
                if self.is_pending(table) {
                    self.drop_old_index(table, name);
                } else {
                    self.drop_index(name);
                    let mut index = index.clone();
                    index.name.clone_from(new_name);
                    self.sql.create_index(table, &index);
                }
            }
            MigrationOperation::RenameTable { table, new_name } => {
                self.flush(model)?;
                // The other schema isn't seen.
                if table.name != new_name.name {
                    let (table, new_name) = (self.sql.table(table), self.sql.table(new_name));
                    self.sql.statement(format!("ALTER TABLE {table} RENAME TO {new_name};"));
                }
            }
            // The others, such as SQL of the application, need the tables.
            _ => {
                self.flush(model)?;
                self.sql.generate(operation)?;
            }
        }
        Ok(())
    }

    /// Whether SQLite can add a column to a table that has rows.
    fn can_add(&self, column: &DatabaseColumn) -> Result<bool> {
        if column.computed_column_sql.is_some() {
            return Ok(!column.is_stored);
        }
        Ok(!column.is_identity
            && match self.sql.default_value(column)? {
                // Only constants. Expressions are in parentheses.
                Some(default) => !default.starts_with('('),
                // It refuses this also for a table without rows.
                None => column.is_nullable,
            })
    }

    fn drop_index(&mut self, name: &str) {
        let name = self.sql.identifier(name);
        self.sql.statement(format!("DROP INDEX {name};"));
    }

    /// Drops an index that a table still has before it is rebuilt, because
    /// another table can get one with the same name.
    fn drop_old_index(&mut self, table: &TableName, name: &str) {
        let pending = self.pending.iter_mut().filter(|p| p.name == *table);
        let old = pending.filter_map(|p| p.before.as_mut()).next();
        let count = old.as_ref().map_or(0, |t| t.indexes.len());
        if old.is_some_and(|t| {
            t.indexes.retain(|i| i.name != *name);
            t.indexes.len() < count
        }) {
            self.drop_index(name);
        }
    }

    fn is_pending(&self, table: &TableName) -> bool {
        self.pending.iter().any(|p| p.name == *table)
    }

    /// Marks a table for a rebuild, and returns what it is like now.
    fn rebuild<'m>(
        &mut self,
        name: &TableName,
        operation: &MigrationOperation,
        model: &'m DatabaseModel,
    ) -> Result<&'m DatabaseTable> {
        let table = model.find_table(name).ok_or_else(|| invalid_operation(operation))?;
        if !self.is_pending(name) {
            self.pending.push(Pending { name: name.clone(), before: Some(table.clone()) });
        }
        Ok(table)
    }

    /// Creates and rebuilds the tables that wait for it.
    fn flush(&mut self, model: &DatabaseModel) -> Result<()> {
        let pending = std::mem::take(&mut self.pending);
        let tables = pending.iter().filter_map(|p| Some((model.find_table(&p.name)?, p.before.as_ref())));
        for (table, before) in tables.clone() {
            let table = with_row_id(table);
            check_identity(&table, &self.sql)?;
            match before {
                None => self.sql.create_table(&table)?,
                Some(before) => {
                    let refers = |t: &DatabaseTable| t.foreign_keys.iter().any(|f| f.principal_table == table.name);
                    let is_referenced = model.tables().iter().any(refers);
                    self.rebuild_table(&with_row_id(before), &table, is_referenced)?;
                }
            }
        }
        for (table, _) in tables {
            table.indexes.iter().for_each(|index| self.sql.create_index(&table.name, index));
        }
        Ok(())
    }

    /// The procedure of <https://www.sqlite.org/lang_altertable.html#otheralter>
    fn rebuild_table(&mut self, before: &DatabaseTable, after: &DatabaseTable, is_referenced: bool) -> Result<()> {
        self.rebuilds = true;
        let new = TableName::new(format!("ef_temp_{}", after.name.name));
        let old_name = self.sql.table(&after.name);
        let mut columns = Vec::new();
        let mut values = Vec::new();
        for column in after.columns.iter().filter(|c| c.computed_column_sql.is_none()) {
            // The others get their default.
            let Some(old) = before.find_column(&column.name) else { continue };
            let name = self.sql.identifier(&column.name);
            if let Some(key) = numbers_to_make_unique(before, column).filter(|_| !is_referenced) {
                // Other rows would refer to the old numbers, so without them the
                // unique constraint has to find the duplicates.
                // They can have been stored as text.
                let order: Vec<_> = key
                    .iter()
                    .map(|c| match *c == column.name {
                        true => format!("CAST({name} AS INTEGER)"),
                        false => self.sql.identifier(c),
                    })
                    .collect();
                values.push(format!(
                    "CASE WHEN (SELECT COUNT(*) = COUNT(DISTINCT {name}) FROM {old_name}) THEN {name} ELSE \
                     ROW_NUMBER() OVER (ORDER BY {}) END",
                    order.join(", ")
                ));
                columns.push(name);
                continue;
            }
            let default = self.sql.default_value(column)?.filter(|_| old.is_nullable && !column.is_nullable);
            values.push(default.map_or_else(|| name.clone(), |default| format!("IFNULL({name}, {default})")));
            columns.push(name);
        }
        if columns.is_empty() {
            return Err(Exception::not_supported(format!(
                "The table '{}' would lose all columns that it has. Drop it and create another one.",
                after.name.name
            )));
        }
        let mut table = after.clone();
        table.name = new.clone();
        self.sql.create_table(&table)?;
        let new_name = self.sql.table(&new);
        self.sql.statement(format!(
            "INSERT INTO {new_name} ({})\nSELECT {}\nFROM {old_name};",
            columns.join(", "),
            values.join(", ")
        ));
        if counts_rows(before) && counts_rows(after) {
            // The numbers of deleted rows aren't used again.
            let old = self.sql.literal(&DbValue::String(after.name.name.clone()))?;
            let new = self.sql.literal(&DbValue::String(new.name))?;
            self.sql.statement(format!("DELETE FROM \"sqlite_sequence\" WHERE \"name\" = {new};"));
            self.sql.statement(format!(
                "INSERT INTO \"sqlite_sequence\" (\"name\", \"seq\")\nSELECT {new}, \"seq\"\nFROM \
                 \"sqlite_sequence\"\nWHERE \"name\" = {old};"
            ));
        }
        self.sql.statement(format!("DROP TABLE {old_name};"));
        // Otherwise, this fails for a view that uses the table, and changes the
        // foreign keys to it. Other renames have to change them.
        self.sql.statement("PRAGMA legacy_alter_table = 1;");
        self.sql.statement(format!("ALTER TABLE {new_name} RENAME TO {old_name};"));
        self.sql.statement("PRAGMA legacy_alter_table = 0;");
        Ok(())
    }
}

/// SQLite only numbers the rows of a table whose key is that number. If it is
/// one of several columns of the key, as in the tables of owned types, it becomes
/// the key, and all of them a unique constraint that foreign keys can refer to.
fn with_row_id(table: &DatabaseTable) -> Cow<'_, DatabaseTable> {
    let Some(key) = table.primary_key.as_ref().filter(|k| k.columns.len() > 1) else { return Cow::Borrowed(table) };
    let Some(number) = table.columns.iter().find(|c| c.is_identity && key.columns.contains(&c.name)) else {
        return Cow::Borrowed(table);
    };
    let mut changed = table.clone();
    changed.unique_constraints.insert(0, DatabaseKey { name: format!("AK_{}", table.name.name), ..key.clone() });
    changed.primary_key = Some(DatabaseKey { columns: vec![number.name.clone()], ..key.clone() });
    Cow::Owned(changed)
}

/// The columns of the old key if a column of it now numbers all rows. Until now,
/// rows could have the same number.
fn numbers_to_make_unique<'t>(before: &'t DatabaseTable, column: &DatabaseColumn) -> Option<&'t [String]> {
    let key = before.primary_key.as_ref().map(|k| &*k.columns)?;
    (column.is_identity && key.len() > 1 && key.contains(&column.name)).then_some(key)
}

/// Whether the table has an `AUTOINCREMENT` column.
fn counts_rows(table: &DatabaseTable) -> bool {
    table.columns.iter().any(|c| c.is_identity)
}

/// SQLite only numbers rows with the column that is their id.
fn check_identity(table: &DatabaseTable, sql: &MigrationsSqlGenerator<'_>) -> Result<()> {
    let is_key = |name: &String| table.primary_key.as_ref().is_some_and(|k| k.columns == [name.as_str()]);
    let is_valid =
        |c: &DatabaseColumn| is_key(&c.name) && sql.column_type(c).eq_ignore_ascii_case("INTEGER") && !c.is_nullable;
    match table.columns.iter().find(|c| c.is_identity && !is_valid(c)) {
        None => Ok(()),
        Some(column) => Err(Exception::not_supported(format!(
            "SQLite can't generate values for the column '{}' of the table '{}'. A column with 'identity' must have \
             the type 'INTEGER' and be the primary key, with no other column.",
            column.name, table.name.name
        ))),
    }
}

/// An error for something that a table doesn't have.
fn check(is_known: bool, table: &TableName, kind: &str, name: &str) -> Result<()> {
    if is_known {
        return Ok(());
    }
    Err(Exception::invalid_operation(format!(
        "The migrations haven't created a {kind} '{name}' in the table '{}'.",
        table.name
    )))
}

/// `SqliteStrings.InvalidMigrationOperation`
fn invalid_operation(operation: &MigrationOperation) -> Exception {
    Exception::not_supported(format!(
        "SQLite does not support this migration operation ('{}') for a table that the migrations haven't created. See \
         https://go.microsoft.com/fwlink/?LinkId=723262 for more information and examples.",
        operation.name()
    ))
}

/// `SqliteMigrationDatabaseLock`: a row in a table, which .NET also uses. The
/// transactions of SQLite are exclusive, so they only have to look for it.
pub(crate) fn migrations_lock() -> MigrationsLock {
    let boolean = |text: String| DbCommand { columns: Arc::new([DbType::Boolean]), ..DbCommand::new(text) };
    // Tells the row from that of another process.
    let owner = format!("{} {}", DateTime::utc_now(), Guid::new_guid()).replace('\'', "");
    MigrationsLock {
        prepare: Some(
            "CREATE TABLE IF NOT EXISTS \"__EFMigrationsLock\" (\n    \"Id\" INTEGER NOT NULL CONSTRAINT \
             \"PK___EFMigrationsLock\" PRIMARY KEY,\n    \"Timestamp\" TEXT NOT NULL\n);"
                .to_owned(),
        ),
        try_lock_transaction: boolean("SELECT NOT EXISTS (SELECT 1 FROM \"__EFMigrationsLock\");".to_owned()),
        try_lock: boolean(format!(
            "INSERT INTO \"__EFMigrationsLock\" (\"Id\", \"Timestamp\")\nVALUES (1, '{owner}')\nON CONFLICT DO \
             NOTHING\nRETURNING 1;"
        )),
        unlock: format!("DELETE FROM \"__EFMigrationsLock\" WHERE \"Timestamp\" = '{owner}';"),
    }
}
