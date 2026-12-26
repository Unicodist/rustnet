//! `RelationalModel`: the tables of a model, and the SQL that doesn't change.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use rustnet_entity_framework_core::metadata::{EntityType, ForeignKey, Model, Property};
use rustnet_entity_framework_core::{DbType, PropertySet};
use rustnet_system::{Exception, Result};

use crate::migrations::{
    DatabaseColumn, DatabaseForeignKey, DatabaseIndex, DatabaseKey, DatabaseModel, DatabaseTable, MigrationOperation,
    TableName,
};
use crate::storage::IRelationalProvider;

/// `IRelationalModel`: the tables that the entity types map to.
#[derive(Debug)]
pub struct RelationalModel {
    tables: Vec<Table>,
    foreign_keys: Vec<Arc<ForeignKey>>,
}

/// `ITable`: the table of an entity type.
#[derive(Debug)]
pub struct Table {
    entity_type: Arc<EntityType>,
    /// Quoted, with the schema.
    pub(crate) delimited_name: String,
    /// Quoted, by the index of the property.
    pub(crate) columns: Vec<String>,
    /// Those that nobody can write.
    pub(crate) system_columns: PropertySet,
    pub(crate) column_types: Arc<[DbType]>,
    /// Has no meaning for a keyless type, which nothing is found in by key.
    pub(crate) select_by_key: Arc<str>,
}

impl RelationalModel {
    pub(crate) fn new(model: &Model, provider: &dyn IRelationalProvider) -> Result<Self> {
        let sql = provider.sql_generation_helper();
        let normalize =
            |name: &str| if sql.are_identifiers_case_sensitive() { name.to_owned() } else { name.to_ascii_lowercase() };
        let mut by_name: HashMap<String, &EntityType> = HashMap::new();
        let mut tables = Vec::with_capacity(model.entity_types().len());
        for entity_type in model.entity_types() {
            let table = Table::new(entity_type, provider);
            // Several types can read from one view, or with `to_view` from the
            // table of another type.
            let is_table = !entity_type.is_view();
            let other = is_table.then(|| by_name.insert(normalize(&table.delimited_name), entity_type)).flatten();
            if let Some(other) = other {
                // RelationalStrings.IncompatibleTableNoRelationship
                return Err(Exception::invalid_operation(format!(
                    "The table '{}' cannot be used for entity type '{}' since it is being used for entity type '{}' and \
                     potentially other entity types, but there is no linking relationship. Map the entity types to \
                     different tables.",
                    entity_type.table_name(),
                    entity_type.name(),
                    other.name()
                )));
            }
            let mut columns: HashMap<String, &Property> = HashMap::new();
            for property in entity_type.properties() {
                if let Some(other) = columns.insert(normalize(provider.column_name(entity_type, property)), property) {
                    // RelationalStrings.DuplicateColumnNameSameHierarchy
                    let name = entity_type.name();
                    return Err(Exception::invalid_operation(format!(
                        "'{name}.{}' and '{name}.{}' are both mapped to column '{}' in '{}', but the properties are \
                         contained within the same hierarchy. All properties on an entity type must be mapped to \
                         different columns.",
                        other.name(),
                        property.name(),
                        provider.column_name(entity_type, property),
                        entity_type.table_name()
                    )));
                }
            }
            tables.push(table);
        }
        let is_table = |entity_type: usize| !tables[entity_type].entity_type.is_view();
        let foreign_keys = model.foreign_keys().iter();
        // A view has no constraints, and nothing can refer to one.
        let foreign_keys =
            foreign_keys.filter(|fk| is_table(fk.declaring_entity_type()) && is_table(fk.principal_entity_type()));
        let foreign_keys = foreign_keys.cloned().collect();
        Ok(Self { tables, foreign_keys })
    }

    /// `Tables`, in the order of the entity types.
    pub fn tables(&self) -> &[Table] {
        &self.tables
    }

    /// `GetTableMappings()`: the table of an entity type.
    pub(crate) fn table(&self, entity_type: &EntityType) -> &Table {
        &self.tables[entity_type.index()]
    }

    /// The statements that create the whole model.
    pub(crate) fn create_statements(&self, provider: &dyn IRelationalProvider) -> Result<Vec<String>> {
        let operations = self.create_operations(provider);
        let script = provider.generate_migration(&operations, &mut DatabaseModel::default())?;
        Ok(script.commands.into_iter().map(|c| c.text).collect())
    }

    /// `GenerateCreateScript()`
    pub(crate) fn create_script(&self, provider: &dyn IRelationalProvider) -> Result<String> {
        Ok(self.create_statements(provider)?.iter().map(|s| format!("{s}\n\n")).collect())
    }

    /// The operations that create the whole model, without its views: the
    /// schemas, the tables, each after those that it refers to, and then the
    /// indexes. `DatabaseModel::from_operations` makes a model of them that can
    /// be compared with the one of the migrations.
    pub fn create_operations(&self, provider: &dyn IRelationalProvider) -> Vec<MigrationOperation> {
        let order = self.creation_order();
        let mut is_created = vec![false; self.tables.len()];
        let schemas: BTreeSet<_> = order.iter().filter_map(|i| self.tables[*i].entity_type.schema()).collect();
        let schemas = schemas.into_iter().map(|name| MigrationOperation::EnsureSchema { name: name.to_owned() });
        let mut operations: Vec<_> = schemas.collect();
        let mut later = Vec::new();
        // Of constraints per table, and of indexes in the whole database.
        let mut names = HashSet::new();
        for index in &order {
            names.clear();
            is_created[*index] = true;
            let mut table = self.tables[*index].create_table(provider);
            for foreign_key in self.foreign_keys.iter().filter(|fk| fk.declaring_entity_type() == *index) {
                let constraint = self.constraint(foreign_key, provider, &mut names);
                if is_created[foreign_key.principal_entity_type()] {
                    table.foreign_keys.push(constraint);
                } else {
                    // The tables refer to each other.
                    let table = table.name.clone();
                    later.push(MigrationOperation::AddForeignKey { table, foreign_key: constraint });
                }
            }
            operations.push(MigrationOperation::CreateTable(table));
        }
        operations.append(&mut later);
        // Names of the application stay as they are.
        let indexes = order.iter().flat_map(|i| self.tables[*i].entity_type.indexes());
        let mut names: HashSet<_> = indexes.filter_map(|i| Some(i.database_name()?.to_lowercase())).collect();
        for index in order {
            let table = &self.tables[index];
            for index in table.entity_type.indexes() {
                let name = index.database_name().map_or_else(
                    || {
                        let name = format!("IX_{}_{}", table.name(), table.column_names(index.properties()).join("_"));
                        unique_name(&name, provider.max_identifier_length(), &mut names)
                    },
                    str::to_owned,
                );
                let index = DatabaseIndex {
                    is_unique: index.is_unique(),
                    filter: index.filter().map(str::to_owned),
                    is_descending: index.is_descending().to_vec(),
                    ..DatabaseIndex::new(name, table.column_names(index.properties()))
                };
                operations.push(MigrationOperation::CreateIndex { table: table.table_name(), index });
            }
        }
        operations
    }

    /// The tables, principals first. The order of the model decides where
    /// foreign keys don't, and where tables refer to each other in a circle.
    fn creation_order(&self) -> Vec<usize> {
        let mut waiting: Vec<usize> =
            (0..self.tables.len()).filter(|i| !self.tables[*i].entity_type.is_view()).collect();
        let mut order = Vec::with_capacity(waiting.len());
        while !waiting.is_empty() {
            let is_ready = |table: &usize| {
                let mut foreign_keys = self.foreign_keys.iter().filter(|fk| fk.declaring_entity_type() == *table);
                foreign_keys.all(|fk| {
                    let principal = fk.principal_entity_type();
                    principal == *table || !waiting.contains(&principal)
                })
            };
            let next = waiting.iter().position(is_ready).unwrap_or(0);
            order.push(waiting.remove(next));
        }
        order
    }

    fn constraint(
        &self,
        foreign_key: &ForeignKey,
        provider: &dyn IRelationalProvider,
        names: &mut HashSet<String>,
    ) -> DatabaseForeignKey {
        let table = &self.tables[foreign_key.declaring_entity_type()];
        let principal = &self.tables[foreign_key.principal_entity_type()];
        let columns = table.column_names(foreign_key.properties());
        let name = foreign_key.constraint_name().map_or_else(
            || {
                let name = format!("FK_{}_{}_{}", table.name(), principal.name(), columns.join("_"));
                unique_name(&name, provider.max_identifier_length(), names)
            },
            str::to_owned,
        );
        let principal_columns = principal.column_names(foreign_key.principal_properties());
        DatabaseForeignKey {
            on_delete: foreign_key.delete_behavior().into(),
            ..DatabaseForeignKey::new(name, columns, principal.table_name(), principal_columns)
        }
    }
}

/// `Uniquifier.Uniquify`: adds a number to a name that is taken, and shortens
/// one that is too long, so that it ends with `~` and the number. Databases
/// don't distinguish case everywhere.
fn unique_name(name: &str, max_length: Option<usize>, names: &mut HashSet<String>) -> String {
    let mut unique = truncate(name, max_length, None);
    let mut number = 0;
    while !names.insert(unique.to_lowercase()) {
        number += 1;
        unique = truncate(name, max_length, Some(number));
    }
    unique
}

/// `Uniquifier.Truncate`
pub(crate) fn truncate(name: &str, max_length: Option<usize>, number: Option<u32>) -> String {
    let number = number.map_or_else(String::new, |n| n.to_string());
    match max_length {
        Some(max) if name.len() + number.len() > max => {
            let mut end = max.saturating_sub(number.len() + 1);
            while !name.is_char_boundary(end) {
                end -= 1;
            }
            format!("{}~{number}", &name[..end])
        }
        _ => format!("{name}{number}"),
    }
}

impl Table {
    fn new(entity_type: &Arc<EntityType>, provider: &dyn IRelationalProvider) -> Self {
        let sql = provider.sql_generation_helper();
        let delimited_name = sql.delimit_table(entity_type.table_name(), entity_type.schema());
        let columns: Vec<_> = entity_type
            .properties()
            .iter()
            .map(|p| sql.delimit_identifier(provider.column_name(entity_type, p)))
            .collect();
        let mut select_by_key = format!("SELECT {}\nFROM {delimited_name}\nWHERE ", columns.join(", "));
        for (i, property) in entity_type.key_properties().enumerate() {
            if i > 0 {
                select_by_key.push_str(" AND ");
            }
            select_by_key.push_str(&columns[property.index()]);
            select_by_key.push_str(" = ");
            sql.append_parameter(&mut select_by_key, i);
        }
        Self {
            entity_type: entity_type.clone(),
            system_columns: entity_type
                .properties()
                .iter()
                .filter(|p| provider.is_system_column(p))
                .map(Property::index)
                .collect(),
            column_types: entity_type.properties().iter().map(Property::db_type).collect(),
            select_by_key: (select_by_key + ";").into(),
            delimited_name,
            columns,
        }
    }

    /// The entity type that maps to the table.
    pub fn entity_type(&self) -> &Arc<EntityType> {
        &self.entity_type
    }

    /// `Name`
    pub fn name(&self) -> &str {
        self.entity_type.table_name()
    }

    /// `PrimaryKey.Name`: `PK_` and the name of the table.
    pub fn primary_key_name(&self) -> String {
        format!("PK_{}", self.name())
    }

    fn table_name(&self) -> TableName {
        TableName { name: self.name().to_owned(), schema: self.entity_type.schema().map(str::to_owned) }
    }

    /// The names of the columns of some properties.
    fn column_names(&self, properties: &[usize]) -> Vec<String> {
        properties.iter().map(|p| self.entity_type.properties()[*p].column_name().to_owned()).collect()
    }

    /// The table without its foreign keys and indexes.
    fn create_table(&self, provider: &dyn IRelationalProvider) -> DatabaseTable {
        let entity_type = &*self.entity_type;
        let key = entity_type.key_properties();
        // The columns of the key come first, as in .NET.
        let others = entity_type.properties().iter().filter(|p| !p.is_primary_key());
        let columns = key.clone().chain(others).filter(|p| !provider.is_system_column(p));
        let columns = columns.map(|property| DatabaseColumn {
            is_nullable: provider.is_column_nullable(property),
            is_identity: provider.is_identity(entity_type, property),
            ..DatabaseColumn::from_property(property)
        });
        let primary_key = (!entity_type.is_keyless()).then(|| DatabaseKey {
            name: self.primary_key_name(),
            columns: key.map(|p| p.column_name().to_owned()).collect(),
        });
        DatabaseTable { columns: columns.collect(), primary_key, ..DatabaseTable::new(self.table_name()) }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::time::Duration;

    use rustnet_entity_framework_core::query::Method;
    use rustnet_entity_framework_core::storage::DatabaseFuture;
    use rustnet_entity_framework_core::{Collection, DbValue, Entity, ModelBuilder, Reference};
    use rustnet_threading::CancellationToken;

    use super::*;
    use crate::SqlExpression;
    use crate::migrations::{MigrationScript, MigrationsLock, MigrationsSqlGenerator};
    use crate::storage::{DbCommand, DbConnection, ISqlGenerationHelper, MethodArgument};

    #[derive(Entity)]
    struct Author {
        author_id: i32,
        #[inverse_property(author)]
        books: Collection<Book>,
        best_book_id: Option<i32>,
        best_book: Reference<Book>,
    }

    #[derive(Entity)]
    struct Book {
        #[key]
        author_id: i32,
        #[key]
        number: i32,
        id: i32,
        author: Reference<Author>,
    }

    /// Standard SQL, only for creating tables.
    pub(crate) struct Provider;

    impl ISqlGenerationHelper for Provider {
        fn append_literal(&self, sql: &mut String, value: &DbValue) -> Result<()> {
            sql.push_str(&value.to_string());
            Ok(())
        }
    }

    impl IRelationalProvider for Provider {
        fn name(&self) -> &str {
            "test"
        }

        fn sql_generation_helper(&self) -> &dyn ISqlGenerationHelper {
            self
        }

        fn create_connection(&self) -> Result<Arc<dyn DbConnection>> {
            unreachable!()
        }

        fn type_name(&self, db_type: DbType) -> &'static str {
            if db_type == DbType::String { "text" } else { "integer" }
        }

        fn translate_method(&self, _: Method, _: &[MethodArgument<'_>]) -> Option<SqlExpression> {
            None
        }

        fn max_parameters(&self) -> usize {
            1
        }

        fn is_identity(&self, _: &EntityType, _: &Property) -> bool {
            false
        }

        fn generate_migration(
            &self,
            operations: &[MigrationOperation],
            _: &mut DatabaseModel,
        ) -> Result<MigrationScript> {
            let mut sql = MigrationsSqlGenerator::new(self);
            operations.iter().try_for_each(|o| sql.generate(o))?;
            Ok(sql.into_script())
        }

        fn migrations_lock(&self) -> MigrationsLock {
            unreachable!()
        }

        fn table_exists_command(&self, _: &TableName) -> DbCommand {
            unreachable!()
        }

        fn has_tables_command(&self) -> DbCommand {
            unreachable!()
        }

        fn exists<'a>(
            &'a self,
            _: &'a dyn DbConnection,
            _: Duration,
            _: &'a CancellationToken,
        ) -> DatabaseFuture<'a, bool> {
            unreachable!()
        }

        fn create<'a>(
            &'a self,
            _: &'a dyn DbConnection,
            _: Duration,
            _: &'a CancellationToken,
        ) -> DatabaseFuture<'a, bool> {
            unreachable!()
        }

        fn delete<'a>(
            &'a self,
            _: &'a dyn DbConnection,
            _: Duration,
            _: &'a CancellationToken,
        ) -> DatabaseFuture<'a, ()> {
            unreachable!()
        }
    }

    #[test]
    fn tables_that_refer_to_each_other() -> Result<()> {
        let mut builder = ModelBuilder::new();
        builder.entity::<Book>().has_key(|b| b.id).to_table("books");
        builder.entity::<Author>().to_table("authors");
        let model = RelationalModel::new(&builder.finalize_model()?, &Provider)?;
        let statements = model.create_statements(&Provider)?;
        assert_eq!(statements.len(), 5, "{statements:#?}");
        assert!(statements[0].starts_with("CREATE TABLE \"books\"") && !statements[0].contains("FOREIGN KEY"));
        assert!(statements[1].contains(
            r#"CONSTRAINT "FK_authors_books_best_book_id" FOREIGN KEY ("best_book_id") REFERENCES "books" ("id")"#
        ));
        assert_eq!(
            statements[2..],
            [
                r#"ALTER TABLE "books" ADD CONSTRAINT "FK_books_authors_author_id" FOREIGN KEY ("author_id") REFERENCES "authors" ("author_id") ON DELETE CASCADE;"#,
                r#"CREATE INDEX "IX_books_author_id" ON "books" ("author_id");"#,
                r#"CREATE INDEX "IX_authors_best_book_id" ON "authors" ("best_book_id");"#,
            ]
        );
        Ok(())
    }

    #[test]
    fn long_names() {
        let mut names = HashSet::new();
        let mut unique = |name: &str| unique_name(name, Some(8), &mut names);
        assert_eq!([unique("12345678"), unique("12345678")], ["12345678", "123456~1"]);
        assert_eq!([unique("123456789"), unique("123456789")], ["1234567~", "123456~2"]);
        assert_eq!([unique("a"), unique("A"), unique("123456é89")], ["a", "A1", "123456~"]);
    }
}
