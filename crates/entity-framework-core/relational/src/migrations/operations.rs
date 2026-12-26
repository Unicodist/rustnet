//! `Microsoft.EntityFrameworkCore.Migrations.Operations`: what a migration
//! does, and the parts of a table that the operations are about.

use std::sync::Arc;

use rustnet_entity_framework_core::metadata::{DeleteBehavior, Property};
use rustnet_entity_framework_core::{DbType, DbValue};

use crate::migrations::database_model::mentions_column;
use crate::storage::IRelationalProvider;

/// The name of a table, with its schema if it isn't in the default one. A text
/// is the name of a table in the default schema.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TableName {
    /// The name.
    pub name: String,
    /// The schema, or `None` for the default one.
    pub schema: Option<String>,
}

impl TableName {
    /// A table in the default schema.
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into(), schema: None }
    }

    /// A table in another schema.
    pub fn with_schema(name: impl Into<String>, schema: impl Into<String>) -> Self {
        Self { name: name.into(), schema: Some(schema.into()) }
    }
}

impl From<&str> for TableName {
    fn from(name: &str) -> Self {
        Self::new(name)
    }
}

impl From<String> for TableName {
    fn from(name: String) -> Self {
        Self::new(name)
    }
}

impl From<&TableName> for TableName {
    fn from(name: &TableName) -> Self {
        name.clone()
    }
}

/// `ColumnOperation`: the definition of a column.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct DatabaseColumn {
    /// `Name`
    pub name: String,
    /// `ClrType`: the type of the values.
    pub db_type: DbType,
    /// `ColumnType`, or `None` for the one that the provider has for
    /// [`db_type`](Self::db_type) and the lengths.
    pub column_type: Option<String>,
    /// `IsNullable`
    pub is_nullable: bool,
    /// `MaxLength`
    pub max_length: Option<usize>,
    /// `Precision`
    pub precision: Option<u32>,
    /// `Scale`
    pub scale: Option<u32>,
    /// `DefaultValue`
    pub default_value: Option<DbValue>,
    /// `DefaultValueSql`
    pub default_value_sql: Option<String>,
    /// `ComputedColumnSql`: the expression that the database calculates the
    /// value with.
    pub computed_column_sql: Option<String>,
    /// `IsStored`: whether a computed value is stored, and not calculated when
    /// it is read.
    pub is_stored: bool,
    /// `Collation`
    pub collation: Option<String>,
    /// Whether the database numbers the rows with this column.
    pub is_identity: bool,
    /// What the column is for, if it comes from a model.
    pub(crate) property: MappedProperty,
}

/// The property of a column. It isn't part of the definition, so it makes no
/// difference when columns are compared.
#[derive(Debug, Clone, Default)]
pub(crate) struct MappedProperty(Option<Arc<Property>>);

impl PartialEq for MappedProperty {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl DatabaseColumn {
    /// A column without anything special.
    pub fn new(name: impl Into<String>, db_type: DbType, is_nullable: bool) -> Self {
        Self {
            name: name.into(),
            db_type,
            column_type: None,
            is_nullable,
            max_length: None,
            precision: None,
            scale: None,
            default_value: None,
            default_value_sql: None,
            computed_column_sql: None,
            is_stored: false,
            collation: None,
            is_identity: false,
            property: MappedProperty::default(),
        }
    }

    /// Whether the database computes the column with the column `name`.
    pub fn uses_column(&self, name: &str) -> bool {
        self.computed_column_sql.as_ref().is_some_and(|sql| mentions_column(sql, name))
    }

    /// The value for the rows that exist when the column is added, or `None` if
    /// nobody knows one. A property that is stored in another way has its own.
    pub(crate) fn default_for_rows(&self, provider: &dyn IRelationalProvider) -> Option<DbValue> {
        if let Some(property) = &self.property.0 {
            let value = property.default_for_rows()?;
            if value != self.db_type.default_value() {
                return Some(value);
            }
        }
        provider.default_for_rows(self)
    }

    /// The column that the model gives to a property.
    pub fn from_property(property: &Property) -> Self {
        Self {
            column_type: property.column_type().map(str::to_owned),
            max_length: property.max_length(),
            precision: property.precision(),
            scale: property.scale(),
            default_value: property.default_value().filter(|v| !v.is_null()).cloned(),
            default_value_sql: property.default_value_sql().map(str::to_owned),
            property: MappedProperty(Some(Arc::new(property.clone()))),
            ..Self::new(property.column_name(), property.db_type(), property.is_nullable())
        }
    }
}

/// A primary key or another constraint for unique values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DatabaseKey {
    /// `Name`
    pub name: String,
    /// `Columns`
    pub columns: Vec<String>,
}

/// `ReferentialAction`: what happens to the rows that refer to a row which is
/// deleted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ReferentialAction {
    /// Deleting the row is an error.
    #[default]
    NoAction,
    /// Deleting the row is an error, also in a statement that deletes the rows
    /// that refer to it.
    Restrict,
    /// They are deleted.
    Cascade,
    /// Their foreign keys become null.
    SetNull,
    /// Their foreign keys become the default of the column.
    SetDefault,
}

impl From<DeleteBehavior> for ReferentialAction {
    fn from(behavior: DeleteBehavior) -> Self {
        match behavior {
            DeleteBehavior::Cascade => Self::Cascade,
            DeleteBehavior::SetNull => Self::SetNull,
            DeleteBehavior::Restrict => Self::Restrict,
            _ => Self::NoAction,
        }
    }
}

/// A foreign key constraint.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct DatabaseForeignKey {
    /// `Name`
    pub name: String,
    /// `Columns`
    pub columns: Vec<String>,
    /// `PrincipalTable`: the table that they refer to.
    pub principal_table: TableName,
    /// `PrincipalColumns`
    pub principal_columns: Vec<String>,
    /// `OnDelete`
    pub on_delete: ReferentialAction,
    /// `OnUpdate`: what happens when the key that they refer to changes.
    pub on_update: ReferentialAction,
}

impl DatabaseForeignKey {
    /// A constraint without actions.
    pub fn new(
        name: impl Into<String>,
        columns: Vec<String>,
        principal_table: TableName,
        principal_columns: Vec<String>,
    ) -> Self {
        Self {
            name: name.into(),
            columns,
            principal_table,
            principal_columns,
            on_delete: ReferentialAction::NoAction,
            on_update: ReferentialAction::NoAction,
        }
    }
}

/// A `CHECK` constraint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DatabaseCheckConstraint {
    /// `Name`
    pub name: String,
    /// `Sql`: the condition that every row must meet.
    pub sql: String,
}

impl DatabaseCheckConstraint {
    /// Whether the condition contains the column `name`. Databases drop the
    /// constraint together with it.
    pub fn uses_column(&self, name: &str) -> bool {
        mentions_column(&self.sql, name)
    }
}

/// An index.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct DatabaseIndex {
    /// `Name`
    pub name: String,
    /// `Columns`
    pub columns: Vec<String>,
    /// `IsUnique`
    pub is_unique: bool,
    /// `Filter`: the condition for the rows in the index.
    pub filter: Option<String>,
    /// `IsDescending` of every column. Empty if none is.
    pub is_descending: Vec<bool>,
}

impl DatabaseIndex {
    /// An index that isn't unique.
    pub fn new(name: impl Into<String>, columns: Vec<String>) -> Self {
        Self { name: name.into(), columns, is_unique: false, filter: None, is_descending: Vec::new() }
    }

    /// Whether the column `name` is in the index or its filter. Databases drop
    /// the index together with it.
    pub fn uses_column(&self, name: &str) -> bool {
        self.columns.iter().any(|c| c == name) || self.filter.as_ref().is_some_and(|f| mentions_column(f, name))
    }
}

/// A table.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct DatabaseTable {
    /// The name.
    pub name: TableName,
    /// `Columns`
    pub columns: Vec<DatabaseColumn>,
    /// `PrimaryKey`
    pub primary_key: Option<DatabaseKey>,
    /// `UniqueConstraints`
    pub unique_constraints: Vec<DatabaseKey>,
    /// `ForeignKeys`
    pub foreign_keys: Vec<DatabaseForeignKey>,
    /// `CheckConstraints`
    pub check_constraints: Vec<DatabaseCheckConstraint>,
    /// `Indexes`
    pub indexes: Vec<DatabaseIndex>,
}

impl DatabaseTable {
    /// A table without columns.
    pub fn new(name: impl Into<TableName>) -> Self {
        Self {
            name: name.into(),
            columns: Vec::new(),
            primary_key: None,
            unique_constraints: Vec::new(),
            foreign_keys: Vec::new(),
            check_constraints: Vec::new(),
            indexes: Vec::new(),
        }
    }

    /// The column with a name.
    pub fn find_column(&self, name: &str) -> Option<&DatabaseColumn> {
        self.columns.iter().find(|c| c.name == name)
    }
}

/// `MigrationOperation`: one step of a migration. A
/// [`MigrationBuilder`](super::MigrationBuilder) creates them.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum MigrationOperation {
    /// `EnsureSchemaOperation`: creates a schema unless there is one.
    EnsureSchema {
        /// The schema.
        name: String,
    },
    /// `DropSchemaOperation`
    DropSchema {
        /// The schema.
        name: String,
    },
    /// `CreateTableOperation`
    CreateTable(DatabaseTable),
    /// `DropTableOperation`
    DropTable {
        /// The table.
        table: TableName,
    },
    /// `RenameTableOperation`
    RenameTable {
        /// The table.
        table: TableName,
        /// Its new name.
        new_name: TableName,
    },
    /// `AddColumnOperation`
    AddColumn {
        /// The table.
        table: TableName,
        /// The new column.
        column: DatabaseColumn,
    },
    /// `AlterColumnOperation`
    AlterColumn {
        /// The table.
        table: TableName,
        /// What the column with this name is afterwards.
        column: DatabaseColumn,
    },
    /// `DropColumnOperation`
    DropColumn {
        /// The table.
        table: TableName,
        /// The column.
        name: String,
    },
    /// `RenameColumnOperation`
    RenameColumn {
        /// The table.
        table: TableName,
        /// The column.
        name: String,
        /// Its new name.
        new_name: String,
    },
    /// `AddPrimaryKeyOperation`
    AddPrimaryKey {
        /// The table.
        table: TableName,
        /// The new constraint.
        key: DatabaseKey,
    },
    /// `DropPrimaryKeyOperation`
    DropPrimaryKey {
        /// The table.
        table: TableName,
        /// The name of the constraint.
        name: String,
    },
    /// `AddUniqueConstraintOperation`
    AddUniqueConstraint {
        /// The table.
        table: TableName,
        /// The new constraint.
        constraint: DatabaseKey,
    },
    /// `DropUniqueConstraintOperation`
    DropUniqueConstraint {
        /// The table.
        table: TableName,
        /// The name of the constraint.
        name: String,
    },
    /// `AddForeignKeyOperation`
    AddForeignKey {
        /// The table.
        table: TableName,
        /// The new constraint.
        foreign_key: DatabaseForeignKey,
    },
    /// `DropForeignKeyOperation`
    DropForeignKey {
        /// The table.
        table: TableName,
        /// The name of the constraint.
        name: String,
    },
    /// `AddCheckConstraintOperation`
    AddCheckConstraint {
        /// The table.
        table: TableName,
        /// The new constraint.
        constraint: DatabaseCheckConstraint,
    },
    /// `DropCheckConstraintOperation`
    DropCheckConstraint {
        /// The table.
        table: TableName,
        /// The name of the constraint.
        name: String,
    },
    /// `CreateIndexOperation`
    CreateIndex {
        /// The table.
        table: TableName,
        /// The new index.
        index: DatabaseIndex,
    },
    /// `DropIndexOperation`
    DropIndex {
        /// The table.
        table: TableName,
        /// The index.
        name: String,
    },
    /// `RenameIndexOperation`
    RenameIndex {
        /// The table.
        table: TableName,
        /// The index.
        name: String,
        /// Its new name.
        new_name: String,
    },
    /// `InsertDataOperation`
    InsertData {
        /// The table.
        table: TableName,
        /// The columns that get a value.
        columns: Vec<String>,
        /// The values of each row.
        values: Vec<Vec<DbValue>>,
    },
    /// `UpdateDataOperation`
    UpdateData {
        /// The table.
        table: TableName,
        /// The columns that identify a row.
        key_columns: Vec<String>,
        /// Their values for each row.
        key_values: Vec<Vec<DbValue>>,
        /// The columns that get a new value.
        columns: Vec<String>,
        /// The new values for each row.
        values: Vec<Vec<DbValue>>,
    },
    /// `DeleteDataOperation`
    DeleteData {
        /// The table.
        table: TableName,
        /// The columns that identify a row.
        key_columns: Vec<String>,
        /// Their values for each row.
        key_values: Vec<Vec<DbValue>>,
    },
    /// `SqlOperation`
    Sql {
        /// The statements.
        sql: String,
        /// `SuppressTransaction`: whether they must not run in a transaction.
        suppress_transaction: bool,
    },
}

impl MigrationOperation {
    /// The name of the operation in .NET, for messages.
    pub fn name(&self) -> &'static str {
        match self {
            Self::EnsureSchema { .. } => "EnsureSchemaOperation",
            Self::DropSchema { .. } => "DropSchemaOperation",
            Self::CreateTable(_) => "CreateTableOperation",
            Self::DropTable { .. } => "DropTableOperation",
            Self::RenameTable { .. } => "RenameTableOperation",
            Self::AddColumn { .. } => "AddColumnOperation",
            Self::AlterColumn { .. } => "AlterColumnOperation",
            Self::DropColumn { .. } => "DropColumnOperation",
            Self::RenameColumn { .. } => "RenameColumnOperation",
            Self::AddPrimaryKey { .. } => "AddPrimaryKeyOperation",
            Self::DropPrimaryKey { .. } => "DropPrimaryKeyOperation",
            Self::AddUniqueConstraint { .. } => "AddUniqueConstraintOperation",
            Self::DropUniqueConstraint { .. } => "DropUniqueConstraintOperation",
            Self::AddForeignKey { .. } => "AddForeignKeyOperation",
            Self::DropForeignKey { .. } => "DropForeignKeyOperation",
            Self::AddCheckConstraint { .. } => "AddCheckConstraintOperation",
            Self::DropCheckConstraint { .. } => "DropCheckConstraintOperation",
            Self::CreateIndex { .. } => "CreateIndexOperation",
            Self::DropIndex { .. } => "DropIndexOperation",
            Self::RenameIndex { .. } => "RenameIndexOperation",
            Self::InsertData { .. } => "InsertDataOperation",
            Self::UpdateData { .. } => "UpdateDataOperation",
            Self::DeleteData { .. } => "DeleteDataOperation",
            Self::Sql { .. } => "SqlOperation",
        }
    }
}
