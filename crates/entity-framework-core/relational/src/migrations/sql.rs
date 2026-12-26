//! `MigrationsSqlGenerator`: the SQL that databases have in common.

use rustnet_entity_framework_core::DbValue;
use rustnet_system::{Exception, Result};

use crate::migrations::{
    DatabaseCheckConstraint, DatabaseColumn, DatabaseForeignKey, DatabaseIndex, DatabaseKey, DatabaseTable,
    MigrationOperation, ReferentialAction, TableName,
};
use crate::storage::{DbCommand, IRelationalProvider};

/// `MigrationCommand`: a statement of a migration.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct MigrationCommand {
    /// `CommandText`
    pub text: String,
    /// Whether the application has written the text. It can have several
    /// statements.
    pub is_raw: bool,
    /// `TransactionSuppressed`: whether it must not run in a transaction.
    pub suppress_transaction: bool,
}

/// What a migration runs.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct MigrationScript {
    /// The statements, which run in one transaction except for those that
    /// [can't](MigrationCommand::suppress_transaction).
    pub commands: Vec<MigrationCommand>,
    /// Settings of the connection that the commands need and that can't be
    /// changed in a transaction. They come before it.
    pub prologue: Vec<String>,
    /// Takes the [`prologue`](Self::prologue) back. This runs in any case after
    /// the transaction.
    pub epilogue: Vec<String>,
    /// A query for the number of rows that violate a foreign key, as an
    /// `Int64`, if the database doesn't check them with these settings. The
    /// migration fails if there are more afterwards.
    pub violations: Option<DbCommand>,
}

/// `MigrationsSqlGenerator`: collects the statements for operations. It has the
/// SQL that most databases understand; a provider adds the rest.
pub struct MigrationsSqlGenerator<'a> {
    provider: &'a dyn IRelationalProvider,
    commands: Vec<MigrationCommand>,
}

impl<'a> MigrationsSqlGenerator<'a> {
    /// For a provider, without statements.
    pub fn new(provider: &'a dyn IRelationalProvider) -> Self {
        Self { provider, commands: Vec::new() }
    }

    /// The statements.
    pub fn into_script(self) -> MigrationScript {
        MigrationScript { commands: self.commands, ..MigrationScript::default() }
    }

    /// Adds a statement.
    pub fn statement(&mut self, text: impl Into<String>) {
        self.commands.push(MigrationCommand { text: text.into(), is_raw: false, suppress_transaction: false });
    }

    /// `Generate(operation)`: adds the statements for an operation. Those for
    /// altering a column and renaming a table or an index are different in every
    /// database, so they are an error here.
    pub fn generate(&mut self, operation: &MigrationOperation) -> Result<()> {
        match operation {
            MigrationOperation::EnsureSchema { name } => {
                if let Some(statement) = self.provider.create_schema_statement(name) {
                    self.statement(statement);
                }
            }
            MigrationOperation::DropSchema { name } => {
                let name = self.identifier(name);
                self.statement(format!("DROP SCHEMA {name};"));
            }
            MigrationOperation::CreateTable(table) => {
                self.create_table(table)?;
                table.indexes.iter().for_each(|index| self.create_index(&table.name, index));
            }
            MigrationOperation::DropTable { table } => {
                let table = self.table(table);
                self.statement(format!("DROP TABLE {table};"));
            }
            MigrationOperation::AddColumn { table, column } => {
                let column = self.column_definition(column)?;
                let table = self.table(table);
                self.statement(format!("ALTER TABLE {table} ADD {column};"));
            }
            MigrationOperation::DropColumn { table, name } => {
                let (table, name) = (self.table(table), self.identifier(name));
                self.statement(format!("ALTER TABLE {table} DROP COLUMN {name};"));
            }
            MigrationOperation::RenameColumn { table, name, new_name } => {
                let (table, name, new_name) = (self.table(table), self.identifier(name), self.identifier(new_name));
                self.statement(format!("ALTER TABLE {table} RENAME COLUMN {name} TO {new_name};"));
            }
            MigrationOperation::AddPrimaryKey { table, key } => self.add_constraint(table, &self.primary_key(key)),
            MigrationOperation::AddUniqueConstraint { table, constraint } => {
                self.add_constraint(table, &self.unique_constraint(constraint));
            }
            MigrationOperation::AddForeignKey { table, foreign_key } => {
                self.add_constraint(table, &self.foreign_key(foreign_key));
            }
            MigrationOperation::AddCheckConstraint { table, constraint } => {
                self.add_constraint(table, &self.check_constraint(constraint));
            }
            MigrationOperation::DropPrimaryKey { table, name }
            | MigrationOperation::DropUniqueConstraint { table, name }
            | MigrationOperation::DropForeignKey { table, name }
            | MigrationOperation::DropCheckConstraint { table, name } => {
                let (table, name) = (self.table(table), self.identifier(name));
                self.statement(format!("ALTER TABLE {table} DROP CONSTRAINT {name};"));
            }
            MigrationOperation::CreateIndex { table, index } => self.create_index(table, index),
            MigrationOperation::DropIndex { table, name } => {
                // An index is in the schema of its table.
                let index = TableName { name: name.clone(), schema: table.schema.clone() };
                let index = self.table(&index);
                self.statement(format!("DROP INDEX {index};"));
            }
            MigrationOperation::InsertData { table, columns, values } => self.insert_data(table, columns, values)?,
            MigrationOperation::UpdateData { table, key_columns, key_values, columns, values } => {
                let table = self.table(table);
                for (key, row) in key_values.iter().zip(values) {
                    let assignments = columns
                        .iter()
                        .zip(row)
                        .map(|(column, value)| Ok(format!("{} = {}", self.identifier(column), self.literal(value)?)));
                    let assignments = assignments.collect::<Result<Vec<_>>>()?.join(", ");
                    let condition = self.condition(key_columns, key)?;
                    self.statement(format!("UPDATE {table} SET {assignments}\nWHERE {condition};"));
                }
            }
            MigrationOperation::DeleteData { table, key_columns, key_values } => {
                let table = self.table(table);
                for key in key_values {
                    let condition = self.condition(key_columns, key)?;
                    self.statement(format!("DELETE FROM {table}\nWHERE {condition};"));
                }
            }
            MigrationOperation::Sql { sql, suppress_transaction } => self.commands.push(MigrationCommand {
                text: sql.clone(),
                is_raw: true,
                suppress_transaction: *suppress_transaction,
            }),
            MigrationOperation::AlterColumn { .. }
            | MigrationOperation::RenameTable { .. }
            | MigrationOperation::RenameIndex { .. } => {
                // RelationalStrings.UnknownOperation
                return Err(Exception::not_supported(format!(
                    "The migrations SQL generator of '{}' is unable to generate SQL for operations of type '{}'.",
                    self.provider.name(),
                    operation.name()
                )));
            }
        }
        Ok(())
    }

    /// `"schema"."name"`
    pub fn table(&self, name: &TableName) -> String {
        self.provider.sql_generation_helper().delimit_table(&name.name, name.schema.as_deref())
    }

    /// `"name"`
    pub fn identifier(&self, name: &str) -> String {
        self.provider.sql_generation_helper().delimit_identifier(name)
    }

    /// `"first", "second"`
    pub fn columns(&self, names: &[String]) -> String {
        names.iter().map(|name| self.identifier(name)).collect::<Vec<_>>().join(", ")
    }

    /// A value as SQL.
    pub fn literal(&self, value: &DbValue) -> Result<String> {
        let mut sql = String::new();
        self.provider.sql_generation_helper().append_literal(&mut sql, value)?;
        Ok(sql)
    }

    /// `GetColumnType()`: the type of a column.
    pub fn column_type(&self, column: &DatabaseColumn) -> String {
        column.column_type.clone().unwrap_or_else(|| self.provider.store_type(column))
    }

    /// The default value of a column as an expression.
    pub fn default_value(&self, column: &DatabaseColumn) -> Result<Option<String>> {
        match (&column.default_value, &column.default_value_sql) {
            (_, Some(sql)) => Ok(Some(format!("({sql})"))),
            (Some(value), _) => self.literal(value).map(Some),
            _ => Ok(None),
        }
    }

    /// `ColumnDefinition()`: a column as `CREATE TABLE` and `ADD` have it.
    pub fn column_definition(&self, column: &DatabaseColumn) -> Result<String> {
        let identity = if column.is_identity { self.provider.identity_clause(column) } else { "" };
        Ok(self.column_start(column)? + identity)
    }

    /// The definition without what numbers the rows.
    fn column_start(&self, column: &DatabaseColumn) -> Result<String> {
        let mut sql = format!("{} {}", self.identifier(&column.name), self.column_type(column));
        if let Some(collation) = &column.collation {
            sql += &format!(" COLLATE {}", self.identifier(collation));
        }
        if let Some(expression) = &column.computed_column_sql {
            sql += &format!(" GENERATED ALWAYS AS ({expression})");
            if column.is_stored {
                sql += " STORED";
            }
            // Without `NULL`, which isn't allowed here everywhere.
            if !column.is_nullable {
                sql += " NOT NULL";
            }
            return Ok(sql);
        }
        sql += if column.is_nullable { " NULL" } else { " NOT NULL" };
        if let Some(default) = self.default_value(column)? {
            sql += &format!(" DEFAULT {default}");
        }
        Ok(sql)
    }

    /// `CreateTableOperation`, without the indexes of the table.
    pub fn create_table(&mut self, table: &DatabaseTable) -> Result<()> {
        // The key can be a part of its column.
        let inline = table.primary_key.as_ref().filter(|k| k.columns.len() == 1);
        let inline = inline.filter(|_| self.provider.is_primary_key_inline());
        let columns = table.columns.iter().map(|column| match inline {
            Some(key) if key.columns[0] == column.name => {
                let identity = if column.is_identity { self.provider.identity_clause(column) } else { "" };
                let name = self.identifier(&key.name);
                Ok(format!("{} CONSTRAINT {name} PRIMARY KEY{identity}", self.column_start(column)?))
            }
            _ => self.column_definition(column),
        });
        let mut lines = columns.collect::<Result<Vec<_>>>()?;
        if inline.is_none() {
            lines.extend(table.primary_key.iter().map(|k| self.primary_key(k)));
        }
        lines.extend(table.unique_constraints.iter().map(|c| self.unique_constraint(c)));
        lines.extend(table.check_constraints.iter().map(|c| self.check_constraint(c)));
        lines.extend(table.foreign_keys.iter().map(|c| self.foreign_key(c)));
        let name = self.table(&table.name);
        self.statement(format!("CREATE TABLE {name} (\n    {}\n);", lines.join(",\n    ")));
        Ok(())
    }

    /// `CreateIndexOperation`
    pub fn create_index(&mut self, table: &TableName, index: &DatabaseIndex) {
        let columns = index.columns.iter().enumerate().map(|(position, column)| {
            let is_descending = index.is_descending.get(position) == Some(&true);
            self.identifier(column) + if is_descending { " DESC" } else { "" }
        });
        let columns = columns.collect::<Vec<_>>().join(", ");
        let unique = if index.is_unique { "UNIQUE " } else { "" };
        let filter = index.filter.as_ref().map_or_else(String::new, |f| format!(" WHERE {f}"));
        let (name, table) = (self.identifier(&index.name), self.table(table));
        self.statement(format!("CREATE {unique}INDEX {name} ON {table} ({columns}){filter};"));
    }

    fn insert_data(&mut self, table: &TableName, columns: &[String], values: &[Vec<DbValue>]) -> Result<()> {
        let (table, columns) = (self.table(table), self.columns(columns));
        // Databases limit how many rows a statement can have.
        for rows in values.chunks(500) {
            let rows = rows.iter().map(|row| {
                let row = row.iter().map(|value| self.literal(value)).collect::<Result<Vec<_>>>()?;
                Ok(format!("({})", row.join(", ")))
            });
            let rows = rows.collect::<Result<Vec<_>>>()?.join(",\n");
            self.statement(format!("INSERT INTO {table} ({columns})\nVALUES {rows};"));
        }
        Ok(())
    }

    fn condition(&self, columns: &[String], values: &[DbValue]) -> Result<String> {
        let conditions = columns.iter().zip(values).map(|(column, value)| {
            let column = self.identifier(column);
            Ok(if value.is_null() {
                format!("{column} IS NULL")
            } else {
                format!("{column} = {}", self.literal(value)?)
            })
        });
        Ok(conditions.collect::<Result<Vec<_>>>()?.join(" AND "))
    }

    fn add_constraint(&mut self, table: &TableName, constraint: &str) {
        let table = self.table(table);
        self.statement(format!("ALTER TABLE {table} ADD {constraint};"));
    }

    fn primary_key(&self, key: &DatabaseKey) -> String {
        format!("CONSTRAINT {} PRIMARY KEY ({})", self.identifier(&key.name), self.columns(&key.columns))
    }

    fn unique_constraint(&self, constraint: &DatabaseKey) -> String {
        format!("CONSTRAINT {} UNIQUE ({})", self.identifier(&constraint.name), self.columns(&constraint.columns))
    }

    fn check_constraint(&self, constraint: &DatabaseCheckConstraint) -> String {
        format!("CONSTRAINT {} CHECK ({})", self.identifier(&constraint.name), constraint.sql)
    }

    fn foreign_key(&self, foreign_key: &DatabaseForeignKey) -> String {
        let action = |kind: &str, action: ReferentialAction| match action {
            ReferentialAction::NoAction => String::new(),
            ReferentialAction::Restrict => format!(" ON {kind} RESTRICT"),
            ReferentialAction::Cascade => format!(" ON {kind} CASCADE"),
            ReferentialAction::SetNull => format!(" ON {kind} SET NULL"),
            ReferentialAction::SetDefault => format!(" ON {kind} SET DEFAULT"),
        };
        format!(
            "CONSTRAINT {} FOREIGN KEY ({}) REFERENCES {} ({}){}{}",
            self.identifier(&foreign_key.name),
            self.columns(&foreign_key.columns),
            self.table(&foreign_key.principal_table),
            self.columns(&foreign_key.principal_columns),
            action("UPDATE", foreign_key.on_update),
            action("DELETE", foreign_key.on_delete),
        )
    }
}
