//! `DatabaseModel`: the tables that migrations have made.

use crate::migrations::{DatabaseTable, MigrationOperation, TableName};

/// `DatabaseModel`: the tables of a database, as far as migrations have created
/// them. It comes from the operations and not from the database, so it doesn't
/// know what [`sql`](super::MigrationBuilder::sql) has changed.
///
/// .NET keeps a snapshot of the model for each migration instead, and
/// needs to be told what a column was like before it is altered.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DatabaseModel {
    pub(super) tables: Vec<DatabaseTable>,
}

impl DatabaseModel {
    /// What there is after some operations on an empty database.
    pub fn from_operations(operations: &[MigrationOperation]) -> Self {
        let mut model = Self::default();
        operations.iter().for_each(|o| model.apply(o));
        model
    }

    /// `Tables`, in the order in which they were created.
    pub fn tables(&self) -> &[DatabaseTable] {
        &self.tables
    }

    /// The table with a name.
    pub fn find_table(&self, name: &TableName) -> Option<&DatabaseTable> {
        self.tables.iter().find(|t| t.name == *name)
    }

    /// Changes the tables as an operation does. One that is about a table which
    /// the migrations haven't created has no effect.
    pub fn apply(&mut self, operation: &MigrationOperation) {
        match operation {
            MigrationOperation::CreateTable(table) => {
                self.tables.retain(|t| t.name != table.name);
                self.tables.push(table.clone());
            }
            MigrationOperation::DropTable { table } => self.tables.retain(|t| t.name != *table),
            MigrationOperation::RenameTable { table, new_name } => {
                for other in &mut self.tables {
                    if other.name == *table {
                        other.name = new_name.clone();
                    }
                    for foreign_key in other.foreign_keys.iter_mut().filter(|fk| fk.principal_table == *table) {
                        foreign_key.principal_table = new_name.clone();
                    }
                }
            }
            MigrationOperation::RenameColumn { table, name, new_name } => {
                let rename = |columns: &mut Vec<String>| {
                    columns.iter_mut().filter(|c| *c == name).for_each(|c| c.clone_from(new_name));
                };
                for other in &mut self.tables {
                    let foreign_keys = other.foreign_keys.iter_mut().filter(|fk| fk.principal_table == *table);
                    foreign_keys.for_each(|fk| rename(&mut fk.principal_columns));
                }
                self.change(table, |table| {
                    for column in &mut table.columns {
                        if column.name == *name {
                            column.name.clone_from(new_name);
                        }
                        if let Some(sql) = &mut column.computed_column_sql {
                            *sql = rename_column(sql, name, new_name);
                        }
                    }
                    table.primary_key.iter_mut().for_each(|k| rename(&mut k.columns));
                    table.unique_constraints.iter_mut().for_each(|k| rename(&mut k.columns));
                    table.foreign_keys.iter_mut().for_each(|k| rename(&mut k.columns));
                    for constraint in &mut table.check_constraints {
                        constraint.sql = rename_column(&constraint.sql, name, new_name);
                    }
                    for index in &mut table.indexes {
                        rename(&mut index.columns);
                        if let Some(filter) = &mut index.filter {
                            *filter = rename_column(filter, name, new_name);
                        }
                    }
                });
            }
            MigrationOperation::AddColumn { table, column } => {
                self.change(table, |table| table.columns.push(column.clone()));
            }
            MigrationOperation::AlterColumn { table, column } => self.change(table, |table| {
                if let Some(old) = table.columns.iter_mut().find(|c| c.name == column.name) {
                    old.clone_from(column);
                }
            }),
            // Databases also drop the constraints and indexes with the column.
            MigrationOperation::DropColumn { table, name } => self.change(table, |table| {
                table.columns.retain(|c| c.name != *name);
                table.primary_key.take_if(|k| k.columns.contains(name));
                table.unique_constraints.retain(|k| !k.columns.contains(name));
                table.foreign_keys.retain(|k| !k.columns.contains(name));
                table.check_constraints.retain(|c| !c.uses_column(name));
                table.indexes.retain(|i| !i.uses_column(name));
            }),
            MigrationOperation::AddPrimaryKey { table, key } => {
                self.change(table, |table| table.primary_key = Some(key.clone()));
            }
            MigrationOperation::DropPrimaryKey { table, .. } => self.change(table, |table| table.primary_key = None),
            MigrationOperation::AddUniqueConstraint { table, constraint } => {
                self.change(table, |table| table.unique_constraints.push(constraint.clone()));
            }
            MigrationOperation::DropUniqueConstraint { table, name } => {
                self.change(table, |table| table.unique_constraints.retain(|c| c.name != *name));
            }
            MigrationOperation::AddForeignKey { table, foreign_key } => {
                self.change(table, |table| table.foreign_keys.push(foreign_key.clone()));
            }
            MigrationOperation::DropForeignKey { table, name } => {
                self.change(table, |table| table.foreign_keys.retain(|c| c.name != *name));
            }
            MigrationOperation::AddCheckConstraint { table, constraint } => {
                self.change(table, |table| table.check_constraints.push(constraint.clone()));
            }
            MigrationOperation::DropCheckConstraint { table, name } => {
                self.change(table, |table| table.check_constraints.retain(|c| c.name != *name));
            }
            MigrationOperation::CreateIndex { table, index } => {
                self.change(table, |table| table.indexes.push(index.clone()));
            }
            MigrationOperation::DropIndex { table, name } => {
                self.change(table, |table| table.indexes.retain(|i| i.name != *name));
            }
            MigrationOperation::RenameIndex { table, name, new_name } => self.change(table, |table| {
                let indexes = table.indexes.iter_mut().filter(|i| i.name == *name);
                indexes.for_each(|i| i.name.clone_from(new_name));
            }),
            MigrationOperation::EnsureSchema { .. }
            | MigrationOperation::DropSchema { .. }
            | MigrationOperation::InsertData { .. }
            | MigrationOperation::UpdateData { .. }
            | MigrationOperation::DeleteData { .. }
            | MigrationOperation::Sql { .. } => {}
        }
    }

    fn change(&mut self, name: &TableName, change: impl FnOnce(&mut DatabaseTable)) {
        if let Some(table) = self.tables.iter_mut().find(|t| t.name == *name) {
            change(table);
        }
    }
}

/// The parts of an expression: whether each can be the name `name` of a column,
/// and its text.
fn split<'a>(sql: &'a str, name: &str) -> Vec<(bool, &'a str)> {
    let is_word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    let mut parts = Vec::new();
    let mut rest = sql;
    // `[name]` is a quoted name, unless it is the subscript of an array, as in
    // `tags[1]` or `ARRAY[[a], [b]]`.
    let mut depth = 0;
    let mut can_have_subscript = false;
    // `CAST(a AS text)`, `a::text`, `COLLATE nocase`
    let mut is_type = false;
    while let Some(first) = rest.chars().next() {
        let is_quoted = first == '[' && depth == 0 && !can_have_subscript;
        let length = match first {
            '[' if is_quoted => rest.find(']').map_or(rest.len(), |end| end + 1),
            '[' | ']' => 1,
            // A doubled quote starts another part, which is no name either.
            '\'' | '"' | '`' => rest[1..].find(first).map_or(rest.len(), |end| end + 2),
            _ if is_word(first) => rest.find(|c| !is_word(c)).unwrap_or(rest.len()),
            _ => rest.find(|c| is_word(c) || matches!(c, '\'' | '"' | '`' | '[' | ']')).unwrap_or(rest.len()),
        };
        let (part, after) = rest.split_at(length);
        let is_column = match first {
            '\'' => false,
            _ if is_quoted => part.strip_prefix('[').and_then(|p| p.strip_suffix(']')) == Some(name),
            '"' | '`' => part.len() > 1 && part[1..part.len() - 1] == *name,
            _ => {
                part.eq_ignore_ascii_case(name) && !is_type && !after.trim_start().starts_with('(')
                // `x'00'`
                && !(is_word(first) && after.starts_with('\''))
            }
        };
        match first {
            '[' if !is_quoted => depth += 1,
            ']' => depth = (depth - 1).max(0),
            _ => {}
        }
        can_have_subscript = is_word(first) || matches!(first, '"' | '\'' | ']') || part.ends_with(')');
        if !part.trim().is_empty() {
            is_type = part.trim_end().ends_with("::") || ["as", "collate"].iter().any(|w| part.eq_ignore_ascii_case(w));
        }
        parts.push((is_column, part));
        rest = after;
    }
    parts
}

/// Whether an expression contains a column.
pub(super) fn mentions_column(sql: &str, name: &str) -> bool {
    split(sql, name).iter().any(|(is_column, _)| *is_column)
}

/// An expression after a column that it can contain was renamed. Databases do
/// the same with the expressions they have stored.
fn rename_column(sql: &str, name: &str, new_name: &str) -> String {
    let quoted = format!("\"{}\"", new_name.replace('"', "\"\""));
    split(sql, name).into_iter().map(|(is_column, part)| if is_column { &quoted } else { part }).collect()
}

#[cfg(test)]
mod tests {
    use rustnet_entity_framework_core::DbType;

    use super::*;
    use crate::migrations::MigrationBuilder;

    #[test]
    fn expressions() {
        let sql = r#""rating" > 0 AND Rating < 9 AND 'rating' <> note AND rating(1) = "rating2" AND rating_1 = 1"#;
        assert_eq!(
            rename_column(sql, "rating", "stars"),
            r#""stars" > 0 AND "stars" < 9 AND 'rating' <> note AND rating(1) = "rating2" AND rating_1 = 1"#
        );
        assert!(mentions_column("length(url) > 1", "url") && !mentions_column("length(url) > 1", "length"));
        assert_eq!(rename_column("[a] > 0 AND [a b] = f(x)[a]", "a", "c"), "\"c\" > 0 AND [a b] = f(x)[\"c\"]");
        assert_eq!(rename_column("ARRAY[[a], [b]] = t[a]", "a", "c"), "ARRAY[[\"c\"], [b]] = t[\"c\"]");
        // Not columns.
        let sql = "CAST(a AS text) <> text::Text COLLATE Text AND b <> text'00'";
        assert_eq!(rename_column(sql, "text", "c"), "CAST(a AS text) <> \"c\"::Text COLLATE Text AND b <> text'00'");
        // Not closed.
        assert!(!mentions_column("b = [a", "a") && !mentions_column("]] [", "a"));
        assert!(!mentions_column("a = 'url", "url") && !mentions_column("\"", "url"));
        assert_eq!(rename_column("'it''s é' || é", "é", "a\"b"), "'it''s é' || \"a\"\"b\"");
    }

    #[test]
    fn operations_change_the_tables() {
        let mut migration = MigrationBuilder::new("test");
        migration.create_table("blogs", |table| {
            table.column::<i32>("id").identity();
            table.column::<String>("url");
            table.column::<i32>("rating");
            table.primary_key("pk", "id");
            table.unique_constraint("ak", "url");
            table.check_constraint("ck", "rating > 0");
        });
        migration.create_table("posts", |table| {
            table.column::<i32>("id");
            table.column::<i32>("blog_id");
            table.foreign_key("fk", "blog_id", "blogs", "id");
        });
        migration.create_index("ix", "blogs", ["url", "rating"]).filter("url <> ''");
        migration.rename_column("id", "blogs", "blog_id");
        migration.rename_column("url", "blogs", "address");
        migration.rename_table("blogs", TableName::with_schema("sites", "web"));
        let mut model = DatabaseModel::from_operations(migration.operations());

        let sites = TableName::with_schema("sites", "web");
        let blogs = model.find_table(&sites).unwrap();
        assert_eq!(blogs.primary_key.as_ref().unwrap().columns, ["blog_id"]);
        assert_eq!(blogs.unique_constraints[0].columns, ["address"]);
        assert_eq!(blogs.indexes[0].columns, ["address", "rating"]);
        assert_eq!(blogs.indexes[0].filter.as_deref(), Some("\"address\" <> ''"));
        let foreign_key = &model.find_table(&"posts".into()).unwrap().foreign_keys[0];
        assert_eq!(
            (&foreign_key.principal_table, &foreign_key.principal_columns[..]),
            (&sites, &["blog_id".into()][..])
        );

        let mut migration = MigrationBuilder::new("test");
        migration.alter_column::<Option<i64>>("address", &sites);
        migration.drop_column("rating", &sites);
        migration.drop_table("unknown");
        migration.operations().iter().for_each(|o| model.apply(o));
        let blogs = model.find_table(&sites).unwrap();
        let address = blogs.find_column("address").unwrap();
        assert_eq!((address.db_type, address.is_nullable), (DbType::Int64, true));
        assert_eq!((blogs.columns.len(), blogs.indexes.len(), blogs.check_constraints.len()), (2, 0, 0));
        assert_eq!(blogs.unique_constraints.len(), 1);
    }
}
