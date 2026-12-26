//! `CSharpMigrationsGenerator`, for Rust: the source code of a migration.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use rustnet_entity_framework_core::{DbType, DbValue};
use rustnet_system::{DateOnly, DateTime, DateTimeKind, DateTimeOffset, Exception, Guid, Result, TimeSpan};

use crate::migrations::{
    DatabaseColumn, DatabaseForeignKey, DatabaseIndex, DatabaseTable, MigrationDifferences, MigrationOperation,
    ReferentialAction, TableName,
};

/// Lines get about as long as those of rustfmt, which finishes the work.
const MAX_WIDTH: usize = 100;
const MAX_CHAIN_WIDTH: usize = 60;

/// Names that the generated code can use, and so can't declare.
const RESERVED: [&str; 27] = [
    "Box",
    "DateOnly",
    "DateTime",
    "DateTimeKind",
    "DateTimeOffset",
    "Decimal",
    "Default",
    "Err",
    "Guid",
    "Migration",
    "MigrationBuilder",
    "None",
    "Ok",
    "Option",
    "ReferentialAction",
    "Result",
    "Self",
    "Some",
    "String",
    "TableName",
    "TimeOnly",
    "TimeSpan",
    "Vec",
    // Of the prelude: the code doesn't use them, but clippy and readers would
    // wonder.
    "Copy",
    "Drop",
    "Send",
    "Sync",
];

/// The name of the struct for a migration: `add_rating`, `Add rating` and
/// `AddRating` are all `AddRating`. `None` if there is nothing left of the name.
pub(super) fn struct_name(migration: &str) -> Option<String> {
    let words = migration.split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty());
    let mut name = String::new();
    for word in words {
        let mut chars = word.chars();
        name.extend(chars.next().into_iter().flat_map(char::to_uppercase));
        name.push_str(chars.as_str());
    }
    match name.chars().next()? {
        first if first.is_alphabetic() => {}
        _ => name.insert(0, 'M'),
    }
    if RESERVED.contains(&name.as_str()) {
        name.push_str("Migration");
    }
    Some(name)
}

/// `AddURLToBlogs2` is `add_url_to_blogs2`.
pub(super) fn snake_case(name: &str) -> String {
    let chars: Vec<char> = name.chars().collect();
    let mut result = String::new();
    for (position, c) in chars.iter().enumerate() {
        let is_start = c.is_uppercase()
            && position > 0
            && (!chars[position - 1].is_uppercase() || chars.get(position + 1).is_some_and(|c| c.is_lowercase()));
        if is_start && !result.ends_with('_') {
            result.push('_');
        }
        result.extend(c.to_lowercase());
    }
    result
}

/// Writes the source code of a migration.
pub(super) struct MigrationsCodeGenerator {
    code: String,
    /// What the code needs of `migrations`, and of `system`.
    migrations: BTreeSet<&'static str>,
    system: BTreeSet<&'static str>,
}

/// A statement of the form `target.call(..).call(..)`.
struct Statement {
    /// Up to the first call that can go on a line of its own.
    start: String,
    calls: Vec<String>,
}

impl Statement {
    fn new(start: String) -> Self {
        Self { start, calls: Vec::new() }
    }

    fn call(&mut self, call: impl Into<String>) {
        self.calls.push(call.into());
    }
}

/// The code of a value.
struct Value {
    code: String,
    /// It ends with `?`, which a closure without a result can't have.
    is_fallible: bool,
}

impl MigrationsCodeGenerator {
    /// `GenerateMigration(...)`: a file with the migration `id`, for an
    /// application that calls the framework `root`.
    pub(super) fn generate(root: &str, id: &str, name: &str, differences: &MigrationDifferences) -> Result<String> {
        let mut this = Self {
            code: String::new(),
            migrations: ["Migration", "MigrationBuilder"].into(),
            system: ["Result"].into(),
        };
        this.method("up", &differences.up)?;
        this.code.push('\n');
        this.method("down", &differences.down)?;
        let list = |names: BTreeSet<&str>| match names.len() {
            1 => names.into_iter().collect(),
            _ => format!("{{{}}}", names.into_iter().collect::<Vec<_>>().join(", ")),
        };
        let (migrations, system) = (list(this.migrations), list(this.system));
        Ok(format!(
            "use {root}::microsoft::entity_framework_core::migrations::{migrations};\n\
             use {root}::system::{system};\n\
             \n\
             pub struct {name};\n\
             \n\
             impl Migration for {name} {{\n    \
                 fn id(&self) -> &str {{\n        \
                     {id:?}\n    \
                 }}\n\
             \n\
             {}\
             }}\n",
            this.code
        ))
    }

    fn method(&mut self, name: &str, operations: &[MigrationOperation]) -> Result<()> {
        let parameter = if operations.is_empty() { "_migration" } else { "migration" };
        let _ = writeln!(self.code, "    fn {name}(&self, {parameter}: &mut MigrationBuilder) -> Result<()> {{");
        let mut statements = Vec::new();
        let mut values = 0;
        for operation in operations {
            let start = self.code.len();
            self.operation(operation, &mut values)?;
            statements.push(self.code.split_off(start));
        }
        let is_long = |statement: &str| statement.lines().count() > 1;
        for (position, statement) in statements.iter().enumerate() {
            if position > 0 && (is_long(statement) || is_long(&statements[position - 1])) {
                self.code.push('\n');
            }
            self.code.push_str(statement);
        }
        self.code.push_str("        Ok(())\n    }\n");
        Ok(())
    }

    fn statement(&mut self, indentation: usize, statement: &Statement) {
        let Statement { start, calls } = statement;
        let line = format!("{start}{};", calls.concat());
        let is_short = calls.len() < 2 || line.len() <= MAX_CHAIN_WIDTH;
        if is_short && indentation + line.len() <= MAX_WIDTH {
            let _ = writeln!(self.code, "{:indentation$}{line}", "");
            return;
        }
        let _ = write!(self.code, "{:indentation$}{start}", "");
        for call in calls {
            let _ = write!(self.code, "\n{:indentation$}    {call}", "");
        }
        self.code.push_str(";\n");
    }

    fn operation(&mut self, operation: &MigrationOperation, values: &mut usize) -> Result<()> {
        let statement = match operation {
            MigrationOperation::EnsureSchema { name } => format!("ensure_schema({name:?})"),
            MigrationOperation::DropSchema { name } => format!("drop_schema({name:?})"),
            MigrationOperation::CreateTable(table) => return self.create_table(table, values),
            MigrationOperation::DropTable { table } => format!("drop_table({})", self.table(table)),
            MigrationOperation::RenameTable { table, new_name } => {
                format!("rename_table({}, {})", self.table(table), self.table(new_name))
            }
            MigrationOperation::AddColumn { table, column } => return self.column("add_column", table, column),
            MigrationOperation::AlterColumn { table, column } => return self.column("alter_column", table, column),
            MigrationOperation::DropColumn { table, name } => {
                format!("drop_column({name:?}, {})", self.table(table))
            }
            MigrationOperation::RenameColumn { table, name, new_name } => {
                format!("rename_column({name:?}, {}, {new_name:?})", self.table(table))
            }
            MigrationOperation::AddPrimaryKey { table, key } => {
                format!("add_primary_key({:?}, {}, {})", key.name, self.table(table), columns(&key.columns))
            }
            MigrationOperation::DropPrimaryKey { table, name } => {
                format!("drop_primary_key({name:?}, {})", self.table(table))
            }
            MigrationOperation::AddUniqueConstraint { table, constraint } => {
                let (table, columns) = (self.table(table), columns(&constraint.columns));
                format!("add_unique_constraint({:?}, {table}, {columns})", constraint.name)
            }
            MigrationOperation::DropUniqueConstraint { table, name } => {
                format!("drop_unique_constraint({name:?}, {})", self.table(table))
            }
            MigrationOperation::AddForeignKey { table, foreign_key } => {
                let table = self.table(table);
                let start = format!("migration.add_foreign_key({:?}, {table}, ", foreign_key.name);
                let statement = self.foreign_key(start, foreign_key);
                self.statement(8, &statement);
                return Ok(());
            }
            MigrationOperation::DropForeignKey { table, name } => {
                format!("drop_foreign_key({name:?}, {})", self.table(table))
            }
            MigrationOperation::AddCheckConstraint { table, constraint } => {
                format!("add_check_constraint({:?}, {}, {:?})", constraint.name, self.table(table), constraint.sql)
            }
            MigrationOperation::DropCheckConstraint { table, name } => {
                format!("drop_check_constraint({name:?}, {})", self.table(table))
            }
            MigrationOperation::CreateIndex { table, index } => {
                self.create_index(table, index);
                return Ok(());
            }
            MigrationOperation::DropIndex { table, name } => format!("drop_index({name:?}, {})", self.table(table)),
            MigrationOperation::RenameIndex { table, name, new_name } => {
                format!("rename_index({name:?}, {}, {new_name:?})", self.table(table))
            }
            MigrationOperation::InsertData { .. }
            | MigrationOperation::UpdateData { .. }
            | MigrationOperation::DeleteData { .. }
            | MigrationOperation::Sql { .. } => {
                return Err(Exception::not_supported(format!(
                    "The differences between two models don't contain operations of type '{}'.",
                    operation.name()
                )));
            }
        };
        self.statement(8, &Statement::new(format!("migration.{statement}")));
        Ok(())
    }

    fn create_table(&mut self, table: &DatabaseTable, values: &mut usize) -> Result<()> {
        let mut body = Vec::new();
        for column in &table.columns {
            let start = format!("table.column::<{}>({:?})", self.column_type(column)?, column.name);
            let (mut statement, value) = self.column_calls(start, column)?;
            if let Some((position, value)) = value {
                *values += 1;
                let name = if *values == 1 { "default_value".to_owned() } else { format!("default_value_{values}") };
                self.statement(8, &Statement::new(format!("let {name} = {value}")));
                statement.calls[position] = format!(".default_value({name})");
            }
            body.push(statement);
        }
        if let Some(key) = &table.primary_key {
            body.push(Statement::new(format!("table.primary_key({:?}, {})", key.name, columns(&key.columns))));
        }
        for constraint in &table.unique_constraints {
            let columns = columns(&constraint.columns);
            body.push(Statement::new(format!("table.unique_constraint({:?}, {columns})", constraint.name)));
        }
        for constraint in &table.check_constraints {
            body.push(Statement::new(format!("table.check_constraint({:?}, {:?})", constraint.name, constraint.sql)));
        }
        for foreign_key in &table.foreign_keys {
            body.push(self.foreign_key(format!("table.foreign_key({:?}, ", foreign_key.name), foreign_key));
        }
        let name = self.table(&table.name);
        let _ = writeln!(self.code, "        migration.create_table({name}, |table| {{");
        body.iter().for_each(|statement| self.statement(12, statement));
        self.code.push_str("        });\n");
        for index in &table.indexes {
            self.create_index(&table.name, index);
        }
        Ok(())
    }

    fn column(&mut self, method: &str, table: &TableName, column: &DatabaseColumn) -> Result<()> {
        let (column_type, table) = (self.column_type(column)?, self.table(table));
        let start = format!("migration.{method}::<{column_type}>({:?}, {table})", column.name);
        let (statement, _) = self.column_calls(start, column)?;
        self.statement(8, &statement);
        Ok(())
    }

    /// Also returns the call that has a fallible default value, and the value.
    fn column_calls(&mut self, start: String, column: &DatabaseColumn) -> Result<(Statement, Option<(usize, String)>)> {
        let mut statement = Statement::new(start);
        let mut fallible = None;
        if let Some(column_type) = &column.column_type {
            statement.call(format!(".column_type({column_type:?})"));
        }
        if let Some(length) = column.max_length {
            statement.call(format!(".max_length({length})"));
        }
        // A scale has no effect without a precision.
        match (column.precision, column.scale) {
            (Some(precision), Some(scale)) => statement.call(format!(".precision_and_scale({precision}, {scale})")),
            (Some(precision), None) => statement.call(format!(".precision({precision})")),
            (None, _) => {}
        }
        if let Some(value) = &column.default_value {
            if value.db_type() != Some(column.db_type) {
                return Err(Exception::not_supported(format!(
                    "The default value of the column '{}' has another type than the column. Use \
                     'has_default_value_sql' instead.",
                    column.name
                )));
            }
            let value = self.value(value)?;
            if value.is_fallible {
                fallible = Some((statement.calls.len(), value.code.clone()));
            }
            statement.call(format!(".default_value({})", value.code));
        }
        if let Some(sql) = &column.default_value_sql {
            statement.call(format!(".default_value_sql({sql:?})"));
        }
        if let Some(sql) = &column.computed_column_sql {
            statement.call(format!(".computed_column_sql({sql:?}, {})", column.is_stored));
        }
        if let Some(collation) = &column.collation {
            statement.call(format!(".collation({collation:?})"));
        }
        if column.is_identity {
            statement.call(".identity()");
        }
        Ok((statement, fallible))
    }

    /// `start` has everything before the columns.
    fn foreign_key(&mut self, start: String, foreign_key: &DatabaseForeignKey) -> Statement {
        let table = self.table(&foreign_key.principal_table);
        let mut statement = Statement::new(format!(
            "{start}{}, {table}, {})",
            columns(&foreign_key.columns),
            columns(&foreign_key.principal_columns)
        ));
        for (method, action) in [("on_delete", foreign_key.on_delete), ("on_update", foreign_key.on_update)] {
            if action != ReferentialAction::NoAction {
                self.migrations.insert("ReferentialAction");
                statement.call(format!(".{method}(ReferentialAction::{action:?})"));
            }
        }
        statement
    }

    fn create_index(&mut self, table: &TableName, index: &DatabaseIndex) {
        let (table, columns) = (self.table(table), columns(&index.columns));
        let mut statement = Statement::new(format!("migration.create_index({:?}, {table}, {columns})", index.name));
        if index.is_unique {
            statement.call(".unique()");
        }
        if index.is_descending.contains(&true) {
            statement.call(format!(".descending({:?})", index.is_descending));
        }
        if let Some(filter) = &index.filter {
            statement.call(format!(".filter({filter:?})"));
        }
        self.statement(8, &statement);
    }

    fn table(&mut self, table: &TableName) -> String {
        match &table.schema {
            None => format!("{:?}", table.name),
            Some(schema) => {
                self.migrations.insert("TableName");
                format!("TableName::with_schema({:?}, {schema:?})", table.name)
            }
        }
    }

    fn column_type(&mut self, column: &DatabaseColumn) -> Result<String> {
        let mut system = |name| {
            self.system.insert(name);
            name
        };
        let name = match column.db_type {
            DbType::Boolean => "bool",
            DbType::SByte => "i8",
            DbType::Byte => "u8",
            DbType::Int16 => "i16",
            DbType::UInt16 => "u16",
            DbType::Int32 => "i32",
            DbType::UInt32 => "u32",
            DbType::Int64 => "i64",
            DbType::UInt64 => "u64",
            DbType::Single => "f32",
            DbType::Double => "f64",
            DbType::String => "String",
            DbType::Binary => "Vec<u8>",
            DbType::Decimal => system("Decimal"),
            DbType::Guid => system("Guid"),
            DbType::DateTime => system("DateTime"),
            DbType::DateTimeOffset => system("DateTimeOffset"),
            DbType::Date => system("DateOnly"),
            DbType::Time => system("TimeOnly"),
            DbType::TimeSpan => system("TimeSpan"),
            other => {
                return Err(Exception::not_supported(format!("A migration can't have a column of type {other:?}.")));
            }
        };
        Ok(if column.is_nullable { format!("Option<{name}>") } else { name.to_owned() })
    }

    /// `CSharpHelper.UnknownLiteral(value)`
    fn value(&mut self, value: &DbValue) -> Result<Value> {
        let code = match value {
            DbValue::Boolean(value) => value.to_string(),
            DbValue::SByte(_)
            | DbValue::Byte(_)
            | DbValue::Int16(_)
            | DbValue::UInt16(_)
            | DbValue::Int32(_)
            | DbValue::UInt32(_)
            | DbValue::Int64(_)
            | DbValue::UInt64(_) => value.to_string(),
            DbValue::Single(value) if value.is_finite() => format!("{value:?}"),
            DbValue::Double(value) if value.is_finite() => format!("{value:?}"),
            DbValue::Single(value) => not_finite("f32", f64::from(*value)),
            DbValue::Double(value) => not_finite("f64", *value),
            DbValue::Decimal(value) => {
                self.system.insert("decimal");
                format!("decimal!({value})")
            }
            DbValue::String(value) => format!("{value:?}"),
            DbValue::Binary(value) => format!("vec!{value:?}"),
            DbValue::Guid(value) => {
                self.system.insert("Guid");
                if *value == Guid::EMPTY { "Guid::EMPTY".to_owned() } else { format!("Guid::parse(\"{value}\")?") }
            }
            DbValue::DateTime(value) => self.date_time(*value),
            DbValue::DateTimeOffset(value) => {
                self.system.insert("DateTimeOffset");
                if *value == DateTimeOffset::MIN_VALUE && value.offset() == TimeSpan::ZERO {
                    "DateTimeOffset::MIN_VALUE".to_owned()
                } else {
                    let date_time = self.date_time(value.date_time());
                    format!("DateTimeOffset::new_with_offset({date_time}, {})?", self.time_span(value.offset()))
                }
            }
            DbValue::Date(value) => {
                self.system.insert("DateOnly");
                if *value == DateOnly::MIN_VALUE {
                    "DateOnly::MIN_VALUE".to_owned()
                } else {
                    format!("DateOnly::new({}, {}, {})?", value.year(), value.month(), value.day())
                }
            }
            DbValue::Time(value) => {
                self.system.insert("TimeOnly");
                let time = value.to_time_span();
                if time == TimeSpan::ZERO {
                    "TimeOnly::MIN_VALUE".to_owned()
                } else if time.ticks() % TimeSpan::TICKS_PER_SECOND == 0 {
                    format!("TimeOnly::new_hms({}, {}, {})?", value.hour(), value.minute(), value.second())
                } else {
                    format!("TimeOnly::from_ticks({})?", time.ticks())
                }
            }
            DbValue::TimeSpan(value) => self.time_span(*value),
            other => return Err(Exception::not_supported(format!("The value {other} can't be written as code."))),
        };
        Ok(Value { is_fallible: code.contains('?') && !matches!(value, DbValue::String(_)), code })
    }

    fn date_time(&mut self, value: DateTime) -> String {
        self.system.insert("DateTime");
        let (year, month, day) = (value.year(), value.month(), value.day());
        let (hour, minute, second) = (value.hour(), value.minute(), value.second());
        let mut code = if value.ticks() == 0 {
            "DateTime::MIN_VALUE".to_owned()
        } else if value.ticks() % TimeSpan::TICKS_PER_DAY == 0 {
            format!("DateTime::new({year}, {month}, {day})?")
        } else if value.ticks() % TimeSpan::TICKS_PER_SECOND == 0 {
            format!("DateTime::new_hms({year}, {month}, {day}, {hour}, {minute}, {second})?")
        } else {
            self.system.insert("DateTimeKind");
            return format!("DateTime::from_ticks({}, DateTimeKind::{:?})?", value.ticks(), value.kind());
        };
        if value.kind() != DateTimeKind::Unspecified {
            self.system.insert("DateTimeKind");
            let _ = write!(code, ".specify_kind(DateTimeKind::{:?})", value.kind());
        }
        code
    }

    fn time_span(&mut self, value: TimeSpan) -> String {
        self.system.insert("TimeSpan");
        let ticks = value.ticks();
        let (days, time) = (ticks / TimeSpan::TICKS_PER_DAY, ticks % TimeSpan::TICKS_PER_DAY);
        let hours = time / TimeSpan::TICKS_PER_HOUR;
        let minutes = time % TimeSpan::TICKS_PER_HOUR / TimeSpan::TICKS_PER_MINUTE;
        let seconds = time % TimeSpan::TICKS_PER_MINUTE / TimeSpan::TICKS_PER_SECOND;
        if ticks == 0 {
            "TimeSpan::ZERO".to_owned()
        } else if ticks % TimeSpan::TICKS_PER_SECOND != 0 {
            format!("TimeSpan::from_ticks({ticks})")
        } else if days == 0 {
            format!("TimeSpan::from_hms({hours}, {minutes}, {seconds})")
        } else {
            format!("TimeSpan::from_dhms({days}, {hours}, {minutes}, {seconds})")
        }
    }
}

fn not_finite(name: &str, value: f64) -> String {
    let constant = match value {
        _ if value.is_nan() => "NAN",
        _ if value > 0.0 => "INFINITY",
        _ => "NEG_INFINITY",
    };
    format!("{name}::{constant}")
}

/// An argument for `impl ColumnNames`.
fn columns(names: &[String]) -> String {
    match names {
        [name] => format!("{name:?}"),
        _ => format!("{names:?}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        let name = |text| struct_name(text).unwrap();
        assert_eq!(name("AddRating"), "AddRating");
        assert_eq!(name("add_rating"), "AddRating");
        assert_eq!(name("Add rating-2"), "AddRating2");
        assert_eq!(name("2ndTry"), "M2ndTry");
        assert_eq!(name("Guid"), "GuidMigration");
        assert_eq!(name("été"), "Été");
        assert!(struct_name("--").is_none());

        assert_eq!(snake_case("AddRating"), "add_rating");
        assert_eq!(snake_case("AddURLToBlogs2"), "add_url_to_blogs2");
        assert_eq!(snake_case("X"), "x");
        assert_eq!(snake_case("Été"), "été");
    }

    #[test]
    fn default_values_need_the_type_of_the_column() {
        let mut column = DatabaseColumn::new("a", DbType::Int32, false);
        column.default_value = Some(DbValue::Int64(1));
        let up = vec![MigrationOperation::AddColumn { table: "t".into(), column }];
        let differences = MigrationDifferences { up, down: Vec::new() };
        let error = MigrationsCodeGenerator::generate("rustnet", "1_A", "A", &differences).unwrap_err();
        assert!(error.message().contains("Use 'has_default_value_sql' instead"), "{}", error.message());
    }
}
