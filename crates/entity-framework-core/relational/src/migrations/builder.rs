//! `MigrationBuilder`: what a migration calls to describe its steps.

use std::marker::PhantomData;

use rustnet_entity_framework_core::{DbValue, IntoPropertyValue, PropertyValue, SqlParameters};
use rustnet_system::{Exception, Result};

use crate::migrations::{
    DatabaseCheckConstraint, DatabaseColumn, DatabaseForeignKey, DatabaseIndex, DatabaseKey, DatabaseTable,
    MigrationOperation, ReferentialAction, TableName,
};

/// The names of one or more columns: `"url"` or `["blog_id", "number"]`.
pub trait ColumnNames {
    /// The names in order.
    fn into_names(self) -> Vec<String>;
}

impl ColumnNames for &str {
    fn into_names(self) -> Vec<String> {
        vec![self.to_owned()]
    }
}

impl ColumnNames for String {
    fn into_names(self) -> Vec<String> {
        vec![self]
    }
}

impl<const N: usize> ColumnNames for [&str; N] {
    fn into_names(self) -> Vec<String> {
        self.map(str::to_owned).into()
    }
}

impl ColumnNames for &[&str] {
    fn into_names(self) -> Vec<String> {
        self.iter().map(|name| (*name).to_owned()).collect()
    }
}

impl ColumnNames for Vec<String> {
    fn into_names(self) -> Vec<String> {
        self
    }
}

/// `MigrationBuilder`: collects the steps of a [`Migration`](super::Migration).
///
/// The names in it are those of the database. The type of a column is that of
/// its values, and an `Option` makes a column that can be null. Where .NET has
/// optional arguments, a method returns a builder:
///
/// ```
/// use rustnet_entity_framework_core_relational::migrations::{MigrationBuilder, ReferentialAction};
///
/// fn up(migration: &mut MigrationBuilder) {
///     migration.create_table("posts", |table| {
///         table.column::<i32>("post_id").identity();
///         table.column::<String>("title").max_length(200);
///         table.column::<Option<String>>("content");
///         table.column::<i32>("blog_id");
///         table.primary_key("PK_posts", "post_id");
///         table
///             .foreign_key("FK_posts_blogs_blog_id", "blog_id", "blogs", "blog_id")
///             .on_delete(ReferentialAction::Cascade);
///     });
///     migration.create_index("IX_posts_blog_id", "posts", "blog_id");
///     migration.add_column::<i32>("rating", "blogs").default_value(3);
/// }
/// # let mut migration = MigrationBuilder::new("test");
/// # up(&mut migration);
/// # assert_eq!(migration.operations().len(), 3);
/// ```
///
/// A table in a schema is
/// [`TableName::with_schema("posts", "web")`](TableName::with_schema).
#[derive(Debug)]
pub struct MigrationBuilder {
    active_provider: String,
    operations: Vec<MigrationOperation>,
}

impl MigrationBuilder {
    /// `new MigrationBuilder(activeProvider)`
    pub fn new(active_provider: impl Into<String>) -> Self {
        Self { active_provider: active_provider.into(), operations: Vec::new() }
    }

    /// `ActiveProvider`: the name of the database provider, for a migration that
    /// does something else for each. The providers have methods such as
    /// `is_sqlite()` for this.
    pub fn active_provider(&self) -> &str {
        &self.active_provider
    }

    /// `Operations`
    pub fn operations(&self) -> &[MigrationOperation] {
        &self.operations
    }

    /// The operations, without the builder.
    pub fn into_operations(self) -> Vec<MigrationOperation> {
        self.operations
    }

    /// Adds an operation that was made without the other methods.
    pub fn operation(&mut self, operation: MigrationOperation) {
        self.operations.push(operation);
    }

    /// `EnsureSchema(name)`: creates a schema unless there is one. SQLite has no
    /// schemas and ignores it.
    pub fn ensure_schema(&mut self, name: impl Into<String>) {
        self.operation(MigrationOperation::EnsureSchema { name: name.into() });
    }

    /// `DropSchema(name)`
    pub fn drop_schema(&mut self, name: impl Into<String>) {
        self.operation(MigrationOperation::DropSchema { name: name.into() });
    }

    /// `CreateTable(name, table => ..., constraints: table => ...)`: `configure`
    /// adds the columns and the constraints.
    pub fn create_table(&mut self, name: impl Into<TableName>, configure: impl FnOnce(&mut CreateTableBuilder)) {
        let mut builder = CreateTableBuilder { table: DatabaseTable::new(name) };
        configure(&mut builder);
        self.operation(MigrationOperation::CreateTable(builder.table));
    }

    /// `DropTable(name)`
    pub fn drop_table(&mut self, name: impl Into<TableName>) {
        self.operation(MigrationOperation::DropTable { table: name.into() });
    }

    /// `RenameTable(name, newName)`: also moves the table if the new name has
    /// another schema.
    pub fn rename_table(&mut self, name: impl Into<TableName>, new_name: impl Into<TableName>) {
        self.operation(MigrationOperation::RenameTable { table: name.into(), new_name: new_name.into() });
    }

    /// `AddColumn<T>(name, table)`. If the table can have rows, the column needs
    /// a default value or a type that can be null.
    pub fn add_column<T: PropertyValue>(
        &mut self,
        name: impl Into<String>,
        table: impl Into<TableName>,
    ) -> ColumnBuilder<'_, T> {
        let column = DatabaseColumn::new(name, T::DB_TYPE, T::IS_NULLABLE);
        self.operation(MigrationOperation::AddColumn { table: table.into(), column });
        self.last_column()
    }

    /// `AlterColumn<T>(name, table)`: changes the type or another part of the
    /// definition of a column. Give the whole new definition: what isn't
    /// mentioned, such as a default value, is gone afterwards.
    ///
    /// If the column could be null before and can't be now, those that are get
    /// the default value.
    pub fn alter_column<T: PropertyValue>(
        &mut self,
        name: impl Into<String>,
        table: impl Into<TableName>,
    ) -> ColumnBuilder<'_, T> {
        let column = DatabaseColumn::new(name, T::DB_TYPE, T::IS_NULLABLE);
        self.operation(MigrationOperation::AlterColumn { table: table.into(), column });
        self.last_column()
    }

    fn last_column<T>(&mut self) -> ColumnBuilder<'_, T> {
        match self.operations.last_mut() {
            Some(MigrationOperation::AddColumn { column, .. } | MigrationOperation::AlterColumn { column, .. }) => {
                ColumnBuilder { column, _type: PhantomData }
            }
            _ => unreachable!("the caller has added it"),
        }
    }

    /// `DropColumn(name, table)`: also drops the constraints and indexes that
    /// contain the column.
    pub fn drop_column(&mut self, name: impl Into<String>, table: impl Into<TableName>) {
        self.operation(MigrationOperation::DropColumn { table: table.into(), name: name.into() });
    }

    /// `RenameColumn(name, table, newName)`
    pub fn rename_column(&mut self, name: impl Into<String>, table: impl Into<TableName>, new_name: impl Into<String>) {
        let (table, name, new_name) = (table.into(), name.into(), new_name.into());
        self.operation(MigrationOperation::RenameColumn { table, name, new_name });
    }

    /// `AddPrimaryKey(name, table, columns)`
    pub fn add_primary_key(&mut self, name: impl Into<String>, table: impl Into<TableName>, columns: impl ColumnNames) {
        let key = DatabaseKey { name: name.into(), columns: columns.into_names() };
        self.operation(MigrationOperation::AddPrimaryKey { table: table.into(), key });
    }

    /// `DropPrimaryKey(name, table)`
    pub fn drop_primary_key(&mut self, name: impl Into<String>, table: impl Into<TableName>) {
        self.operation(MigrationOperation::DropPrimaryKey { table: table.into(), name: name.into() });
    }

    /// `AddUniqueConstraint(name, table, columns)`
    pub fn add_unique_constraint(
        &mut self,
        name: impl Into<String>,
        table: impl Into<TableName>,
        columns: impl ColumnNames,
    ) {
        let constraint = DatabaseKey { name: name.into(), columns: columns.into_names() };
        self.operation(MigrationOperation::AddUniqueConstraint { table: table.into(), constraint });
    }

    /// `DropUniqueConstraint(name, table)`
    pub fn drop_unique_constraint(&mut self, name: impl Into<String>, table: impl Into<TableName>) {
        self.operation(MigrationOperation::DropUniqueConstraint { table: table.into(), name: name.into() });
    }

    /// `AddForeignKey(name, table, columns, principalTable, principalColumns)`:
    /// `columns` refer to a row of `principal_table`.
    pub fn add_foreign_key(
        &mut self,
        name: impl Into<String>,
        table: impl Into<TableName>,
        columns: impl ColumnNames,
        principal_table: impl Into<TableName>,
        principal_columns: impl ColumnNames,
    ) -> ForeignKeyBuilder<'_> {
        let (columns, principal_columns) = (columns.into_names(), principal_columns.into_names());
        let foreign_key = DatabaseForeignKey::new(name, columns, principal_table.into(), principal_columns);
        self.operation(MigrationOperation::AddForeignKey { table: table.into(), foreign_key });
        match self.operations.last_mut() {
            Some(MigrationOperation::AddForeignKey { foreign_key, .. }) => ForeignKeyBuilder { foreign_key },
            _ => unreachable!("added above"),
        }
    }

    /// `DropForeignKey(name, table)`
    pub fn drop_foreign_key(&mut self, name: impl Into<String>, table: impl Into<TableName>) {
        self.operation(MigrationOperation::DropForeignKey { table: table.into(), name: name.into() });
    }

    /// `AddCheckConstraint(name, table, sql)`: `sql` is the condition that every
    /// row must meet.
    pub fn add_check_constraint(
        &mut self,
        name: impl Into<String>,
        table: impl Into<TableName>,
        sql: impl Into<String>,
    ) {
        let constraint = DatabaseCheckConstraint { name: name.into(), sql: sql.into() };
        self.operation(MigrationOperation::AddCheckConstraint { table: table.into(), constraint });
    }

    /// `DropCheckConstraint(name, table)`
    pub fn drop_check_constraint(&mut self, name: impl Into<String>, table: impl Into<TableName>) {
        self.operation(MigrationOperation::DropCheckConstraint { table: table.into(), name: name.into() });
    }

    /// `CreateIndex(name, table, columns)`
    pub fn create_index(
        &mut self,
        name: impl Into<String>,
        table: impl Into<TableName>,
        columns: impl ColumnNames,
    ) -> CreateIndexBuilder<'_> {
        let index = DatabaseIndex::new(name, columns.into_names());
        self.operation(MigrationOperation::CreateIndex { table: table.into(), index });
        match self.operations.last_mut() {
            Some(MigrationOperation::CreateIndex { index, .. }) => CreateIndexBuilder { index },
            _ => unreachable!("added above"),
        }
    }

    /// `DropIndex(name, table)`
    pub fn drop_index(&mut self, name: impl Into<String>, table: impl Into<TableName>) {
        self.operation(MigrationOperation::DropIndex { table: table.into(), name: name.into() });
    }

    /// `RenameIndex(name, newName, table)`
    pub fn rename_index(&mut self, name: impl Into<String>, table: impl Into<TableName>, new_name: impl Into<String>) {
        let (table, name, new_name) = (table.into(), name.into(), new_name.into());
        self.operation(MigrationOperation::RenameIndex { table, name, new_name });
    }

    /// `InsertData(table, columns, values)`: adds rows. Each is a tuple with a
    /// value for every column:
    ///
    /// ```
    /// # use rustnet_entity_framework_core_relational::migrations::MigrationBuilder;
    /// # fn up(migration: &mut MigrationBuilder) -> rustnet_system::Result<()> {
    /// migration.insert_data("blogs", ["blog_id", "url"], [(1, "https://a.example"), (2, "https://b.example")])?;
    /// # Ok(()) }
    /// # up(&mut MigrationBuilder::new("test")).unwrap();
    /// ```
    ///
    /// Fails if a row has another number of values.
    pub fn insert_data<R: SqlParameters>(
        &mut self,
        table: impl Into<TableName>,
        columns: impl ColumnNames,
        values: impl IntoIterator<Item = R>,
    ) -> Result<()> {
        let (table, columns) = (table.into(), columns.into_names());
        let values = rows(values);
        if let Some(row) = values.iter().find(|row| row.len() != columns.len()) {
            // RelationalStrings.InsertDataOperationValuesCountMismatch
            return Err(Exception::invalid_operation(format!(
                "The number of values ({}) doesn't match the number of columns ({}) for the data insertion operation \
                 on '{}'. Provide the same number of values and columns.",
                row.len(),
                columns.len(),
                table.name
            )));
        }
        self.operation(MigrationOperation::InsertData { table, columns, values });
        Ok(())
    }

    /// `UpdateData(table, keyColumns, keyValues, columns, values)`: changes the
    /// rows whose `key_columns` have the values in `key_values`. Each row of
    /// `values` belongs to the one of `key_values` at the same position.
    pub fn update_data<K: SqlParameters, R: SqlParameters>(
        &mut self,
        table: impl Into<TableName>,
        key_columns: impl ColumnNames,
        key_values: impl IntoIterator<Item = K>,
        columns: impl ColumnNames,
        values: impl IntoIterator<Item = R>,
    ) -> Result<()> {
        let (table, key_columns, columns) = (table.into(), key_columns.into_names(), columns.into_names());
        let (key_values, values) = (rows(key_values), rows(values));
        check_keys(&table, &key_columns, &key_values, "modification")?;
        if let Some(row) = values.iter().find(|row| row.len() != columns.len()) {
            // RelationalStrings.UpdateDataOperationValuesCountMismatch
            return Err(Exception::invalid_operation(format!(
                "The number of values ({}) doesn't match the number of columns ({}) for the data modification \
                 operation on '{}'. Provide the same number of values and columns.",
                row.len(),
                columns.len(),
                table.name
            )));
        }
        if key_values.len() != values.len() {
            // RelationalStrings.UpdateDataOperationRowCountMismatch
            return Err(Exception::invalid_operation(format!(
                "The number of value rows ({}) doesn't match the number of key rows ({}) for the data modification \
                 operation on '{}'. Provide the same number of value rows and key rows.",
                values.len(),
                key_values.len(),
                table.name
            )));
        }
        self.operation(MigrationOperation::UpdateData { table, key_columns, key_values, columns, values });
        Ok(())
    }

    /// `DeleteData(table, keyColumns, keyValues)`: deletes the rows whose
    /// `key_columns` have the values in `key_values`.
    pub fn delete_data<K: SqlParameters>(
        &mut self,
        table: impl Into<TableName>,
        key_columns: impl ColumnNames,
        key_values: impl IntoIterator<Item = K>,
    ) -> Result<()> {
        let (table, key_columns, key_values) = (table.into(), key_columns.into_names(), rows(key_values));
        check_keys(&table, &key_columns, &key_values, "deletion")?;
        self.operation(MigrationOperation::DeleteData { table, key_columns, key_values });
        Ok(())
    }

    /// `Sql(sql)`: runs statements of your own.
    ///
    /// Later steps don't know what they do to a table. On SQLite, some steps
    /// make a new table and copy the rows into it, such as
    /// [`alter_column`](Self::alter_column): columns that were added here would
    /// be lost.
    pub fn sql(&mut self, sql: impl Into<String>) -> SqlBuilder<'_> {
        self.operation(MigrationOperation::Sql { sql: sql.into(), suppress_transaction: false });
        match self.operations.last_mut() {
            Some(MigrationOperation::Sql { suppress_transaction, .. }) => SqlBuilder { suppress_transaction },
            _ => unreachable!("added above"),
        }
    }
}

fn rows<R: SqlParameters>(values: impl IntoIterator<Item = R>) -> Vec<Vec<DbValue>> {
    values.into_iter().map(SqlParameters::into_db_values).collect()
}

fn check_keys(table: &TableName, columns: &[String], rows: &[Vec<DbValue>], kind: &str) -> Result<()> {
    let is_wrong = |row: &&Vec<DbValue>| row.len() != columns.len() || row.is_empty();
    rows.iter().find(is_wrong).map_or(Ok(()), |row| {
        // RelationalStrings.UpdateDataOperationKeyValuesCountMismatch and
        // DeleteDataOperationValuesCountMismatch
        Err(Exception::invalid_operation(format!(
            "The number of key values ({}) doesn't match the number of key columns ({}) for the data {kind} operation \
             on '{}'. Provide the same number of key values and key columns.",
            row.len(),
            columns.len(),
            table.name
        )))
    })
}

/// `CreateTableBuilder`: the columns and constraints of a new table.
#[derive(Debug)]
pub struct CreateTableBuilder {
    table: DatabaseTable,
}

impl CreateTableBuilder {
    /// `table.Column<T>()`, with the name that .NET takes from the property.
    pub fn column<T: PropertyValue>(&mut self, name: impl Into<String>) -> ColumnBuilder<'_, T> {
        self.table.columns.push(DatabaseColumn::new(name, T::DB_TYPE, T::IS_NULLABLE));
        let column = self.table.columns.last_mut().expect("added above");
        ColumnBuilder { column, _type: PhantomData }
    }

    /// `table.PrimaryKey(name, x => x.Id)`
    pub fn primary_key(&mut self, name: impl Into<String>, columns: impl ColumnNames) {
        self.table.primary_key = Some(DatabaseKey { name: name.into(), columns: columns.into_names() });
    }

    /// `table.UniqueConstraint(name, x => x.Url)`
    pub fn unique_constraint(&mut self, name: impl Into<String>, columns: impl ColumnNames) {
        self.table.unique_constraints.push(DatabaseKey { name: name.into(), columns: columns.into_names() });
    }

    /// `table.ForeignKey(name, x => x.BlogId, principalTable, principalColumns)`
    pub fn foreign_key(
        &mut self,
        name: impl Into<String>,
        columns: impl ColumnNames,
        principal_table: impl Into<TableName>,
        principal_columns: impl ColumnNames,
    ) -> ForeignKeyBuilder<'_> {
        let (columns, principal_columns) = (columns.into_names(), principal_columns.into_names());
        let foreign_key = DatabaseForeignKey::new(name, columns, principal_table.into(), principal_columns);
        self.table.foreign_keys.push(foreign_key);
        ForeignKeyBuilder { foreign_key: self.table.foreign_keys.last_mut().expect("added above") }
    }

    /// `table.CheckConstraint(name, sql)`: `sql` is the condition that every row
    /// must meet.
    pub fn check_constraint(&mut self, name: impl Into<String>, sql: impl Into<String>) {
        self.table.check_constraints.push(DatabaseCheckConstraint { name: name.into(), sql: sql.into() });
    }
}

/// The optional arguments of a column with values of type `T`.
#[derive(Debug)]
pub struct ColumnBuilder<'a, T> {
    column: &'a mut DatabaseColumn,
    _type: PhantomData<fn() -> T>,
}

impl<T: PropertyValue> ColumnBuilder<'_, T> {
    /// `type`: the type in the database, for example `varchar(200)`. The
    /// provider has one for `T` otherwise.
    pub fn column_type(self, name: impl Into<String>) -> Self {
        self.column.column_type = Some(name.into());
        self
    }

    /// `nullable`: whether the column accepts null. By default, it does if `T`
    /// is an `Option`.
    pub fn nullable(self, nullable: bool) -> Self {
        self.column.is_nullable = nullable;
        self
    }

    /// `maxLength`
    pub fn max_length(self, length: usize) -> Self {
        self.column.max_length = Some(length);
        self
    }

    /// `precision`: how many digits a `Decimal` has, or how many digits the
    /// seconds of a time have after the point.
    pub fn precision(self, precision: u32) -> Self {
        self.column.precision = Some(precision);
        self
    }

    /// `precision` and `scale`: how many digits a `Decimal` has, and how many of
    /// them come after the point.
    pub fn precision_and_scale(self, precision: u32, scale: u32) -> Self {
        self.column.scale = Some(scale);
        self.precision(precision)
    }

    /// `defaultValue`: the value for rows that don't set the column, also for
    /// those that the table has already.
    pub fn default_value(self, value: impl IntoPropertyValue<T>) -> Self {
        self.column.default_value = Some(value.into_property_value()).filter(|v| !v.is_null());
        self.column.default_value_sql = None;
        self
    }

    /// `defaultValueSql`: an expression instead of the value, for example
    /// `CURRENT_TIMESTAMP`.
    pub fn default_value_sql(self, sql: impl Into<String>) -> Self {
        self.column.default_value_sql = Some(sql.into());
        self.column.default_value = None;
        self
    }

    /// `computedColumnSql`: the database calculates the value with this
    /// expression, whenever it is read or, if `stored`, whenever the row is
    /// written. PostgreSQL before version 18 only has stored ones.
    pub fn computed_column_sql(self, sql: impl Into<String>, stored: bool) -> Self {
        self.column.computed_column_sql = Some(sql.into());
        self.column.is_stored = stored;
        self
    }

    /// `collation`: how the database compares and sorts the texts.
    pub fn collation(self, name: impl Into<String>) -> Self {
        self.column.collation = Some(name.into());
        self
    }

    /// `Annotation("Sqlite:Autoincrement", true)` and
    /// `Annotation("Npgsql:ValueGenerationStrategy", ...IdentityByDefaultColumn)`:
    /// the database numbers the rows with this column. In SQLite, it must be the
    /// primary key.
    pub fn identity(self) -> Self {
        self.column.is_identity = true;
        self
    }
}

/// The optional arguments of a foreign key.
#[derive(Debug)]
pub struct ForeignKeyBuilder<'a> {
    foreign_key: &'a mut DatabaseForeignKey,
}

impl ForeignKeyBuilder<'_> {
    /// `onDelete`
    pub fn on_delete(self, action: ReferentialAction) -> Self {
        self.foreign_key.on_delete = action;
        self
    }

    /// `onUpdate`
    pub fn on_update(self, action: ReferentialAction) -> Self {
        self.foreign_key.on_update = action;
        self
    }
}

/// The optional arguments of an index.
#[derive(Debug)]
pub struct CreateIndexBuilder<'a> {
    index: &'a mut DatabaseIndex,
}

impl CreateIndexBuilder<'_> {
    /// `unique: true`: no two rows can have the same values.
    pub fn unique(self) -> Self {
        self.index.is_unique = true;
        self
    }

    /// `filter`: only the rows that meet this condition are in the index.
    pub fn filter(self, sql: impl Into<String>) -> Self {
        self.index.filter = Some(sql.into());
        self
    }

    /// `descending`: for every column, whether it is sorted in descending order.
    /// An empty list, `[]`, means that all are.
    pub fn descending(self, descending: impl IntoIterator<Item = bool>) -> Self {
        self.index.is_descending = descending.into_iter().collect();
        if self.index.is_descending.is_empty() {
            self.index.is_descending = vec![true; self.index.columns.len()];
        }
        self
    }
}

/// The optional argument of [`MigrationBuilder::sql`].
#[derive(Debug)]
pub struct SqlBuilder<'a> {
    suppress_transaction: &'a mut bool,
}

impl SqlBuilder<'_> {
    /// `suppressTransaction: true`: for a statement that can't run in a
    /// transaction, such as `CREATE INDEX CONCURRENTLY` or `VACUUM`. If the
    /// migration fails, what came before stays, so make it the only step.
    pub fn suppress_transaction(self) -> Self {
        *self.suppress_transaction = true;
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_must_match_the_columns() {
        let mut migration = MigrationBuilder::new("test");
        let error = migration.insert_data("blogs", ["id", "url"], [vec![DbValue::Int32(1)]]).unwrap_err();
        assert!(error.message().starts_with("The number of values (1) doesn't match the number of columns (2)"));
        let error = migration.update_data("blogs", "id", [(1, 2)], "url", [("a",)]).unwrap_err();
        assert!(
            error.message().starts_with("The number of key values (2) doesn't match the number of key columns (1)")
        );
        let error = migration.update_data("blogs", "id", [(1,), (2,)], "url", [("a",)]).unwrap_err();
        assert!(error.message().starts_with("The number of value rows (1) doesn't match the number of key rows (2)"));
        let error = migration.update_data("blogs", "id", [(1,)], "url", [("a", "b")]).unwrap_err();
        assert!(error.message().contains("for the data modification operation on 'blogs'"));
        // It would delete every row.
        let error = migration.delete_data("blogs", [], [()]).unwrap_err();
        assert!(error.message().contains("for the data deletion operation on 'blogs'"));
        assert!(migration.operations().is_empty());
    }

    #[test]
    fn descending() {
        let mut migration = MigrationBuilder::new("test");
        migration.create_index("a", "t", ["x", "y"]).descending([]).unique();
        migration.create_index("b", "t", vec!["x".to_owned()]).descending([false]);
        let indexes = migration.into_operations().into_iter().map(|o| match o {
            MigrationOperation::CreateIndex { index, .. } => (index.is_unique, index.is_descending),
            _ => unreachable!(),
        });
        assert_eq!(indexes.collect::<Vec<_>>(), [(true, vec![true, true]), (false, vec![false])]);
    }
}
