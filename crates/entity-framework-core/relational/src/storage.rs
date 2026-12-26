//! What a provider for a SQL database implements: `System.Data.Common` and
//! the storage services of EF Core, reduced to what the context needs.

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use rustnet_entity_framework_core::metadata::{EntityType, Property};
use rustnet_entity_framework_core::query::{BinaryOperator, Method};
use rustnet_entity_framework_core::storage::{Aggregate, DatabaseFuture, IRowReader};
use rustnet_entity_framework_core::{CoreOptions, DbType, DbValue};
use rustnet_system::{Exception, Result};
use rustnet_threading::CancellationToken;

use crate::metadata::RelationalModel;
use crate::migrations::{
    DatabaseColumn, DatabaseModel, MigrationOperation, MigrationScript, MigrationsLock, TableName,
};
use crate::sql::SqlExpression;

/// `DbCommand`: a statement with its parameters.
#[derive(Clone)]
pub struct DbCommand {
    /// `CommandText`. Statements that are repeated share the text, so drivers
    /// can recognize them.
    pub text: Arc<str>,
    /// The text to log, if `text` has values of the application in it, which
    /// can be confidential. Such a statement isn't repeated either, so drivers
    /// shouldn't keep it prepared.
    pub masked_text: Option<Arc<str>>,
    /// The values of the parameters, in the order of
    /// [`ISqlGenerationHelper::append_parameter`].
    pub parameters: Vec<DbValue>,
    /// The types to read the columns of the result as. The driver converts
    /// what the database returns.
    pub columns: Arc<[DbType]>,
    /// The names of the columns to read, if the database decides about their
    /// order: then the driver finds each of them by its name, with
    /// [`column_ordinals`]. Otherwise, the result has exactly
    /// [`columns`](Self::columns).
    pub column_names: Option<Arc<[Arc<str>]>>,
    /// Whether the application has written the text, or a part of it. It can
    /// have several statements, and change the settings of the session.
    pub is_raw: bool,
}

/// `BuildIndexMap`: the positions of the columns in a result that has the
/// columns `actual`. An exact name goes before one in another case.
pub fn column_ordinals(names: &[Arc<str>], actual: &[impl AsRef<str>]) -> Result<Vec<usize>> {
    // A single value of `sql_query`: there is no doubt which column it is.
    if let ([name], [_]) = (names, actual) {
        if **name == *"value" {
            return Ok(vec![0]);
        }
    }
    let find = |name: &Arc<str>| {
        let mut positions = actual.iter().map(AsRef::as_ref);
        let position = positions.clone().position(|a| *a == **name);
        position.or_else(|| positions.position(|a| a.to_lowercase() == name.to_lowercase())).ok_or_else(|| {
            // RelationalStrings.FromSqlMissingColumn
            Exception::invalid_operation(format!(
                "The required column '{name}' was not present in the results of a 'from_sql' or 'sql_query' operation."
            ))
        })
    };
    names.iter().map(find).collect()
}

impl DbCommand {
    /// A statement without parameters and results.
    pub fn new(text: impl Into<Arc<str>>) -> Self {
        Self {
            text: text.into(),
            masked_text: None,
            parameters: Vec::new(),
            columns: Arc::new([]),
            column_names: None,
            is_raw: false,
        }
    }

    /// The text, without values unless `is_sensitive_data_logged`.
    pub(crate) fn text_to_log(&self, is_sensitive_data_logged: bool) -> &str {
        match &self.masked_text {
            Some(masked) if !is_sensitive_data_logged => masked,
            _ => &self.text,
        }
    }
}

/// Doesn't show the values, which can be confidential.
impl fmt::Debug for DbCommand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DbCommand")
            .field("text", &self.text_to_log(false))
            .field("parameters", &self.parameters.len())
            .field("columns", &self.columns)
            .finish()
    }
}

/// Identifies a transaction, so that a statement never runs outside of the
/// transaction it belongs to, or in another one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TransactionId(u64);

impl TransactionId {
    /// For a new transaction.
    #[allow(clippy::should_implement_trait)]
    pub fn next() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

/// What the statements of a [`DbBatch`] do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatchKind {
    /// They only read, so they can be interrupted at any time.
    Query,
    /// They change something.
    Update,
    /// The statements start the [transaction](DbBatch::transaction), and may
    /// also use and end it.
    BeginTransaction,
    /// The one statement rolls the [transaction](DbBatch::transaction) back.
    /// If it is no longer active, there is nothing to do: that is no error,
    /// and the statement has no result.
    Rollback,
}

/// `DbBatch`: statements to run one after the other, in one round trip if
/// possible. They stop at the first one that fails.
#[derive(Debug, Clone)]
pub struct DbBatch {
    /// The statements.
    pub commands: Vec<DbCommand>,
    /// What they do.
    pub kind: BatchKind,
    /// The transaction they are part of. When it is no longer active, for
    /// example because the database rolled it back after an error, the driver
    /// must fail instead of running them. Without one, it must fail if a
    /// transaction is active: another context, which shares the connection,
    /// could roll it back.
    pub transaction: Option<TransactionId>,
    /// `CommandTimeout` of each statement. Zero means no limit.
    pub timeout: Duration,
}

/// What one statement did.
#[derive(Debug, Clone, Default)]
pub struct DbResult {
    /// The rows it returned, with the requested columns.
    pub rows: Vec<Vec<DbValue>>,
    /// `RecordsAffected`: the rows it inserted, updated or deleted.
    pub rows_affected: usize,
    /// How long it took.
    pub elapsed: Duration,
}

/// What a [`DbBatch`] did.
#[derive(Debug, Default)]
pub struct DbBatchResult {
    /// The results of the statements that succeeded, in order.
    pub results: Vec<DbResult>,
    /// Why the statement after them failed.
    pub error: Option<Exception>,
}

impl DbBatchResult {
    /// A batch that failed before its first statement.
    pub fn failed(error: Exception) -> Self {
        Self { results: Vec::new(), error: Some(error) }
    }
}

/// The future that [`DbConnection::execute`] returns.
pub type ExecuteFuture<'a> = Pin<Box<dyn Future<Output = DbBatchResult> + Send + 'a>>;

/// `DbConnection`: a connection to a database.
///
/// Batches run one at a time, in the order in which `execute` and `post` are
/// called.
pub trait DbConnection: Send + Sync {
    /// `ConnectionString`
    fn connection_string(&self) -> &str;

    /// `Database`: the name of the database, for the log.
    fn database(&self) -> &str;

    /// `DataSource`: the server or file, for the log.
    fn data_source(&self) -> &str;

    /// `DefaultTimeout`: the timeout of batches when the options of the
    /// context have none.
    fn default_timeout(&self) -> Duration;

    /// `State == ConnectionState.Open`
    fn is_open(&self) -> bool;

    /// `OpenAsync()`, if the connection isn't open. Contexts can share a
    /// connection, so it stays open until [`close`](Self::close) was called as
    /// often as this has succeeded.
    fn open<'a>(&'a self, token: &'a CancellationToken) -> DatabaseFuture<'a, ()>;

    /// Takes back one [`open`](Self::open). The last one closes the
    /// connection, after the batches that were posted. A transaction that is
    /// still active is rolled back.
    fn close(&self);

    /// Closes the connection at once for everybody, to delete the database.
    /// It counts as open still for those who opened it, and the next `open`
    /// opens it again.
    fn force_close(&self);

    /// Runs a batch. When the future is dropped or `token` is canceled, the
    /// batch stops as soon as it can, and the statements that haven't started
    /// don't run.
    fn execute<'a>(&'a self, batch: Arc<DbBatch>, token: &'a CancellationToken) -> ExecuteFuture<'a>;

    /// `ExecuteReaderAsync()`: runs a batch with one query, whose rows are read
    /// one after the other. An error comes with the first rows that are read.
    ///
    /// The batch runs until the reader is dropped or has returned the last row.
    /// Until then, [`execute`](Self::execute) must fail with
    /// [`open_reader`], and batches that are posted wait. The timeout is for
    /// each wait for the database.
    fn execute_reader(&self, batch: Arc<DbBatch>, token: &CancellationToken) -> Box<dyn IRowReader>;

    /// Runs a batch without waiting for it, and ignores errors. Used to clean
    /// up after an operation that was dropped.
    fn post(&self, batch: DbBatch);
}

/// The error for a batch while there is a reader on the same connection. It
/// can't wait, because the reader could be read after it.
pub fn open_reader() -> Exception {
    Exception::invalid_operation(
        "There is already an open DataReader associated with this Connection which must be closed first: read the \
         stream to its end or drop it.",
    )
}

/// A reader for a batch that couldn't start.
pub fn failed_reader(error: Exception) -> Box<dyn IRowReader> {
    struct FailedReader(Option<Exception>);

    impl IRowReader for FailedReader {
        fn read(&mut self) -> DatabaseFuture<'_, Option<Vec<Vec<DbValue>>>> {
            let error = self.0.take();
            Box::pin(async { error.map_or(Ok(None), Err) })
        }
    }

    Box::new(FailedReader(Some(error)))
}

/// `ISqlGenerationHelper`: how the database writes SQL. The defaults are
/// standard SQL.
pub trait ISqlGenerationHelper: Send + Sync {
    /// `DelimitIdentifier(name)`: `"name"`
    fn delimit_identifier(&self, name: &str) -> String {
        format!("\"{}\"", name.replace('"', "\"\""))
    }

    /// `DelimitIdentifier(name, schema)`: `"schema"."name"`
    fn delimit_table(&self, name: &str, schema: Option<&str>) -> String {
        match schema {
            Some(schema) => format!("{}.{}", self.delimit_identifier(schema), self.delimit_identifier(name)),
            None => self.delimit_identifier(name),
        }
    }

    /// Whether `"Name"` and `"name"` are different columns.
    fn are_identifiers_case_sensitive(&self) -> bool {
        true
    }

    /// Writes the placeholder of the parameter at `index`: `@p0`
    fn append_parameter(&self, sql: &mut String, index: usize) {
        use fmt::Write;
        let _ = write!(sql, "@p{index}");
    }

    /// `GenerateSqlLiteral(value)`: writes a value as part of the SQL. Used
    /// for the values of a list that has more than
    /// [`max_parameters`](IRelationalProvider::max_parameters).
    fn append_literal(&self, sql: &mut String, value: &DbValue) -> Result<()>;

    /// `StartTransactionStatement`
    fn begin_transaction_statement(&self) -> &str {
        "BEGIN TRANSACTION;"
    }

    /// `CommitTransactionStatement`
    fn commit_transaction_statement(&self) -> &str {
        "COMMIT;"
    }

    /// The statement that rolls the transaction back.
    fn rollback_transaction_statement(&self) -> &str {
        "ROLLBACK;"
    }

    /// `GenerateCreateSavepointStatement(name)`
    fn create_savepoint_statement(&self, name: &str) -> String {
        format!("SAVEPOINT {};", self.delimit_identifier(name))
    }

    /// `GenerateRollbackToSavepointStatement(name)`
    fn rollback_to_savepoint_statement(&self, name: &str) -> String {
        format!("ROLLBACK TO SAVEPOINT {};", self.delimit_identifier(name))
    }

    /// `GenerateReleaseSavepointStatement(name)`
    fn release_savepoint_statement(&self, name: &str) -> String {
        format!("RELEASE SAVEPOINT {};", self.delimit_identifier(name))
    }
}

/// An argument for [`IRelationalProvider::translate_method`].
#[derive(Debug, Clone)]
pub struct MethodArgument<'a> {
    /// The type of the value.
    pub db_type: DbType,
    /// The type that `has_column_type` gave the column, if the argument is
    /// one.
    pub column_type: Option<&'a str>,
    /// The SQL.
    pub sql: SqlExpression,
}

/// The part of a database provider that differs between SQL databases. Pass
/// it to [`RelationalDatabaseProvider::new`](crate::RelationalDatabaseProvider::new).
pub trait IRelationalProvider: Send + Sync {
    /// The name of the provider, usually that of its crate.
    fn name(&self) -> &str;

    /// `ISqlGenerationHelper`
    fn sql_generation_helper(&self) -> &dyn ISqlGenerationHelper;

    /// Creates a connection for a context, without opening it.
    fn create_connection(&self) -> Result<Arc<dyn DbConnection>>;

    /// `SetConnectionString(connectionString)`: a provider with the same options
    /// for another database. `rustnet ef` needs it for `--connection`.
    fn with_connection_string(&self, connection_string: &str) -> Result<Arc<dyn IRelationalProvider>> {
        let _ = connection_string;
        Err(Exception::not_supported(format!(
            "The database provider '{}' can't use another connection string.",
            self.name()
        )))
    }

    /// `IRelationalTypeMappingSource`: the type of a column that has none set
    /// with `has_column_type`.
    fn store_type(&self, column: &DatabaseColumn) -> String {
        self.type_name(column.db_type).to_owned()
    }

    /// `GetColumnName()`: the column that a property is stored in.
    fn column_name<'a>(&self, entity_type: &EntityType, property: &'a Property) -> &'a str {
        let _ = entity_type;
        property.column_name()
    }

    /// Whether the column of a property is created as `NULL`.
    fn is_column_nullable(&self, property: &Property) -> bool {
        property.is_nullable()
    }

    /// Whether every table has the column without declaring it, such as the
    /// version of a row.
    fn is_system_column(&self, property: &Property) -> bool {
        let _ = property;
        false
    }

    /// The type to convert a value to with `CAST`, and the usual one of a
    /// column.
    fn type_name(&self, db_type: DbType) -> &'static str;

    /// `IMethodCallTranslator` and `IMemberTranslator`: the SQL for a method,
    /// given its arguments, or `None` for the one of standard
    /// SQL. Only `LENGTH`, `LOWER`, `UPPER`, `TRIM`, `LTRIM`, `RTRIM` and `LIKE`
    /// have one. When
    /// an argument is null, the result must be null too.
    fn translate_method(&self, method: Method, arguments: &[MethodArgument<'_>]) -> Option<SqlExpression>;

    /// The SQL for an arithmetic operator, given its operands and their type,
    /// or `None` for the one of standard SQL.
    fn translate_binary(
        &self,
        operator: BinaryOperator,
        db_type: DbType,
        left: &SqlExpression,
        right: &SqlExpression,
    ) -> Option<SqlExpression> {
        let _ = (operator, db_type, left, right);
        None
    }

    /// The SQL for a conversion between number types, or `None` for `CAST`.
    /// Converting to an integer must drop the fraction.
    fn translate_cast(&self, operand: &SqlExpression, from: DbType, to: DbType) -> Option<SqlExpression> {
        let _ = (operand, from, to);
        None
    }

    /// The SQL for a value that is compared, or `None` for `value` itself. The
    /// value is computed from a column that has the type `column_type` of its
    /// own. It is only different in databases such as SQLite, where that
    /// decides how a value is stored.
    fn translate_comparand(&self, value: &SqlExpression, db_type: DbType, column_type: &str) -> Option<SqlExpression> {
        let _ = (value, db_type, column_type);
        None
    }

    /// The SQL that converts a value of a column that has the type
    /// `column_type` of its own to [`type_name`](Self::type_name), for a `CASE`
    /// or `COALESCE` whose other value has another type. `None` if the database
    /// does the right thing by itself.
    fn translate_store_type(&self, value: &SqlExpression, db_type: DbType, column_type: &str) -> Option<SqlExpression> {
        let _ = (value, db_type, column_type);
        None
    }

    /// The SQL for a value that `ExecuteUpdate` stores in a column, or `None`
    /// for `value` itself. The types are those that the model gives to the
    /// column that the value comes from, if there is one, and to the column
    /// that it is stored in; `None` is [`type_name`](Self::type_name).
    fn translate_assignment(
        &self,
        value: &SqlExpression,
        db_type: DbType,
        source_type: Option<&str>,
        column_type: Option<&str>,
    ) -> Option<SqlExpression> {
        let _ = (value, db_type, source_type, column_type);
        None
    }

    /// The type for a constant that stands for a value of a column with the type
    /// `column_type` of its own. It must not change the constant, so it has no
    /// length. `None` for [`type_name`](Self::type_name).
    fn constant_type_name(&self, db_type: DbType, column_type: &str) -> Option<String> {
        let _ = (db_type, column_type);
        None
    }

    /// The SQL for whether a value is one of a list (or none of it, if `is_in`
    /// is false), or `None` for `IN (...)`. None of the values is null. When
    /// the operand is null, the result must be null too.
    fn translate_in(
        &self,
        operand: &SqlExpression,
        db_type: DbType,
        values: &[DbValue],
        is_in: bool,
    ) -> Option<SqlExpression> {
        let _ = (operand, db_type, values, is_in);
        None
    }

    /// What follows a key in `ORDER BY` to say where nulls go, or `None` for
    /// the default of the database.
    fn null_ordering(&self, is_descending: bool) -> Option<&'static str> {
        let _ = is_descending;
        None
    }

    /// The SQL for an aggregate of values with this type, or `None` for the
    /// function of standard SQL.
    fn translate_aggregate(
        &self,
        aggregate: Aggregate,
        db_type: DbType,
        value: &SqlExpression,
    ) -> Option<SqlExpression> {
        let _ = (aggregate, db_type, value);
        None
    }

    /// Gives an aggregate of a group the type that expressions with it expect,
    /// if the function of the database returns another one. `source` is the
    /// type of the values that are aggregated, if there are any.
    fn cast_aggregate(
        &self,
        sql: SqlExpression,
        aggregate: Aggregate,
        source: Option<DbType>,
        result: DbType,
    ) -> SqlExpression {
        let _ = (aggregate, source, result);
        sql
    }

    /// Whether a calculation without a result is null, and not an error or
    /// `NaN`: a division by zero, or infinity minus infinity.
    fn is_undefined_null(&self) -> bool {
        false
    }

    /// Whether the database can compare and calculate with values of a type.
    /// It can't if it stores them as something with another order. A query
    /// that needs it is an error then.
    fn is_ordered(&self, db_type: DbType) -> bool {
        let _ = db_type;
        true
    }

    /// How many parameters a statement can have.
    fn max_parameters(&self) -> usize;

    /// The `LIMIT` for all rows, if the database needs one before `OFFSET`.
    fn no_limit(&self) -> Option<&'static str> {
        None
    }

    /// `ModelValidator.Validate(model)`: checks what the database can't do.
    /// Called once for every model.
    fn validate(&self, model: &RelationalModel, options: &CoreOptions) -> Result<()> {
        let _ = (model, options);
        Ok(())
    }

    /// Whether `CREATE TABLE` declares a key of one column with the column
    /// and not after all columns.
    fn is_primary_key_inline(&self) -> bool {
        false
    }

    /// `IModel.GetMaxIdentifierLength()`, in bytes: names of constraints and
    /// indexes that are longer are shortened. `None` if there is no limit.
    fn max_identifier_length(&self) -> Option<usize> {
        None
    }

    /// Whether the database numbers the rows of a table with the column of a
    /// property.
    fn is_identity(&self, entity_type: &EntityType, property: &Property) -> bool;

    /// Whether an `INSERT` has to find the next number for a property itself,
    /// because the database can't generate one: it is a part of the key of an
    /// owned type, whose other parts are those of the owner. The entities of
    /// every owner are then numbered from 1.
    fn is_numbered_by_owner(&self, entity_type: &EntityType, property: &Property) -> bool {
        let _ = (entity_type, property);
        false
    }

    /// What follows the definition of a column that numbers the rows.
    fn identity_clause(&self, column: &DatabaseColumn) -> &'static str {
        let _ = column;
        " GENERATED BY DEFAULT AS IDENTITY"
    }

    /// `IMigrationsSqlGenerator.Generate(operations, model)`: the SQL for
    /// operations. `model` has the tables that migrations have created before,
    /// and has to [change](DatabaseModel::apply) with the operations.
    fn generate_migration(
        &self,
        operations: &[MigrationOperation],
        model: &mut DatabaseModel,
    ) -> Result<MigrationScript>;

    /// `AcquireDatabaseLock()`: how to keep others from migrating the database.
    fn migrations_lock(&self) -> MigrationsLock;

    /// `HistoryRepository.ExistsSql`: a query that returns one `Boolean`: whether
    /// there is a table with this name.
    fn table_exists_command(&self, table: &TableName) -> DbCommand;

    /// The value that existing rows get in a new column that can't be null, or
    /// `None` if only the application can know one for the type of the column.
    fn default_for_rows(&self, column: &DatabaseColumn) -> Option<DbValue> {
        Some(column.db_type.default_value())
    }

    /// `EnsureSchemaOperation`: the statement that creates a schema if there is
    /// none, or `None` if the database has no schemas.
    fn create_schema_statement(&self, name: &str) -> Option<String> {
        let _ = name;
        None
    }

    /// The statement that keeps other connections from creating tables until
    /// the transaction ends, or `None` if starting a transaction does.
    fn lock_command(&self) -> Option<DbCommand> {
        None
    }

    /// A query that returns one `Boolean`: whether the database has tables.
    fn has_tables_command(&self) -> DbCommand;

    /// `RelationalDatabaseCreator.Exists()`: whether the database exists. The
    /// connection may be open already.
    fn exists<'a>(
        &'a self,
        connection: &'a dyn DbConnection,
        timeout: Duration,
        token: &'a CancellationToken,
    ) -> DatabaseFuture<'a, bool>;

    /// `RelationalDatabaseCreator.Create()`: creates an empty database. The
    /// connection isn't open, because there was nothing to connect to. Returns
    /// false if somebody else has created it meanwhile.
    fn create<'a>(
        &'a self,
        connection: &'a dyn DbConnection,
        timeout: Duration,
        token: &'a CancellationToken,
    ) -> DatabaseFuture<'a, bool>;

    /// Prepares a database that has no tables yet, before the first are
    /// created. Not called in a transaction of the application. `timeout` is
    /// the one for statements.
    fn initialize<'a>(
        &'a self,
        connection: &'a dyn DbConnection,
        timeout: Duration,
        token: &'a CancellationToken,
    ) -> DatabaseFuture<'a, ()> {
        let _ = (connection, timeout, token);
        Box::pin(async { Ok(()) })
    }

    /// `RelationalDatabaseCreator.Delete()`: deletes the database. The
    /// connection may be closed afterwards; the next operation opens it.
    /// `timeout` is the one for statements.
    fn delete<'a>(
        &'a self,
        connection: &'a dyn DbConnection,
        timeout: Duration,
        token: &'a CancellationToken,
    ) -> DatabaseFuture<'a, ()>;
}
