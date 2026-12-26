//! `RelationalDatabase` and `RelationalDatabaseCreator`.

use std::any::Any;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use rustnet_entity_framework_core::metadata::Model;
use rustnet_entity_framework_core::storage::{
    DatabaseFuture, ExecuteTarget, IDatabase, IDatabaseProvider, IDbContextTransaction, IRowReader, KeyPropagator,
    PropertySetter, Query, QuerySource, SaveResult, UpdateEntry,
};
use rustnet_entity_framework_core::{CoreOptions, DbValue};
use rustnet_extensions_logging_abstractions::ILoggerFactory;
use rustnet_system::Result;
use rustnet_threading::CancellationToken;

use crate::connection::{RelationalConnection, SavepointScope, TransactionScope};
use crate::metadata::RelationalModel;
use crate::migrations::{MigrationsAssembly, TableName};
use crate::query::QueryTranslator;
use crate::storage::{BatchKind, DbCommand, IRelationalProvider, TransactionId};
use crate::update::{UpdateSqlGenerator, batches, consume};

/// `RelationalOptionsExtension`: the options that all SQL databases have.
#[derive(Debug, Clone, Default)]
pub struct RelationalOptions {
    /// `CommandTimeout`, or `None` for the default of the connection.
    pub command_timeout: Option<Duration>,
    /// `MaxBatchSize`: how many statements are sent at once, or `None` for
    /// the default.
    pub max_batch_size: Option<usize>,
    /// `MigrationsAssembly`: a function that returns the migrations.
    pub migrations_assembly: Option<MigrationsAssembly>,
    /// `MigrationsHistoryTableName` and `MigrationsHistoryTableSchema`, or
    /// `None` for `__EFMigrationsHistory`.
    pub migrations_history_table: Option<TableName>,
}

const DEFAULT_MAX_BATCH_SIZE: usize = 1000;

/// Makes an [`IDatabaseProvider`] of an [`IRelationalProvider`].
pub struct RelationalDatabaseProvider {
    provider: Arc<dyn IRelationalProvider>,
    options: RelationalOptions,
}

impl RelationalDatabaseProvider {
    /// For the `use_*` method of a provider.
    pub fn new(provider: Arc<dyn IRelationalProvider>, options: RelationalOptions) -> Self {
        Self { provider, options }
    }
}

impl fmt::Debug for RelationalDatabaseProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RelationalDatabaseProvider")
            .field("name", &self.provider.name())
            .field("options", &self.options)
            .finish()
    }
}

impl IDatabaseProvider for RelationalDatabaseProvider {
    fn name(&self) -> &str {
        self.provider.name()
    }

    fn create_database(&self, model: &Arc<Model>, options: &CoreOptions) -> Result<Arc<dyn IDatabase>> {
        let provider = &self.provider;
        let model = model.get_or_add_runtime_annotation(|| {
            let model = RelationalModel::new(model, &**provider)?;
            provider.validate(&model, options)?;
            Ok(model)
        })?;
        let connection = provider.create_connection()?;
        Ok(Arc::new(RelationalDatabase {
            model,
            connection: Arc::new(RelationalConnection::new(
                provider.clone(),
                connection,
                self.options.command_timeout,
                options.logger_factory(),
                options.is_sensitive_data_logging_enabled(),
            )),
            options: self.options.clone(),
            logger_factory: options.logger_factory().cloned(),
        }))
    }
}

/// The database access of a context.
pub(crate) struct RelationalDatabase {
    pub(crate) model: Arc<RelationalModel>,
    pub(crate) connection: Arc<RelationalConnection>,
    pub(crate) options: RelationalOptions,
    pub(crate) logger_factory: Option<Arc<dyn ILoggerFactory>>,
}

/// What makes the changes of one save atomic.
enum SaveScope<'a> {
    /// One statement is atomic by itself.
    Statement,
    Transaction(TransactionScope),
    Savepoint(SavepointScope<'a>),
}

impl SaveScope<'_> {
    /// Keeps the changes.
    async fn complete(self, token: &CancellationToken) -> Result<()> {
        match self {
            Self::Statement => Ok(()),
            Self::Transaction(scope) => scope.commit(token).await,
            Self::Savepoint(scope) => scope.release(token).await,
        }
    }
}

impl RelationalDatabase {
    fn provider(&self) -> &dyn IRelationalProvider {
        &*self.connection.provider
    }

    fn query_command(&self, query: &Query) -> Result<DbCommand> {
        match (&query.key, &query.source) {
            (Some(key), QuerySource::Table(entity_type)) => {
                let table = self.model.table(entity_type);
                Ok(DbCommand {
                    parameters: key.clone(),
                    columns: table.column_types.clone(),
                    ..DbCommand::new(table.select_by_key.clone())
                })
            }
            _ => QueryTranslator::new(self.provider(), &self.model).translate(query),
        }
    }

    /// `RelationalQueryStringFactory.Create`
    fn query_string(&self, query: &Query) -> Result<String> {
        let command = self.query_command(query)?;
        let parameters = self.connection.format_parameters(&command.parameters);
        // A line break in a value would end the comment, and what follows would
        // be SQL.
        let parameters = parameters.replace('\r', "\\r").replace('\n', "\\n");
        let text = command.text_to_log(self.connection.sensitive);
        Ok(if parameters.is_empty() { text.to_owned() } else { format!("-- {parameters}\n{text}") })
    }

    async fn query(&self, query: &Query, token: &CancellationToken) -> Result<Vec<Vec<DbValue>>> {
        let command = self.query_command(query)?;
        let _lease = self.connection.open(token).await?;
        let transaction = self.connection.current_transaction().map(|t| t.id());
        self.connection.execute_command(command, BatchKind::Query, transaction, token).await
    }

    async fn read(&self, query: &Query, token: &CancellationToken) -> Result<Box<dyn IRowReader>> {
        let command = self.query_command(query)?;
        let lease = self.connection.open(token).await?;
        let transaction = self.connection.current_transaction().map(|t| t.id());
        Ok(Box::new(self.connection.execute_reader(command, lease, transaction, token)))
    }

    /// `ExecuteNonQuery()`: the number of rows that a statement has changed.
    pub(crate) async fn execute(&self, command: DbCommand, token: &CancellationToken) -> Result<usize> {
        let _lease = self.connection.open(token).await?;
        let transaction = self.connection.current_transaction().map(|t| t.id());
        let mut result = self.connection.execute(vec![command], BatchKind::Update, transaction, token).await;
        match result.error {
            Some(error) => Err(error),
            None => Ok(result.results.pop().unwrap_or_default().rows_affected),
        }
    }

    /// `BatchExecutor.Execute`
    async fn save_changes(&self, entries: &[UpdateEntry], token: &CancellationToken) -> Result<SaveResult> {
        let max_batch_size = self.options.max_batch_size.unwrap_or(DEFAULT_MAX_BATCH_SIZE).max(1);
        let batches = batches(entries, max_batch_size);
        let count = batches.iter().map(Vec::len).sum();
        if count == 0 {
            return Ok(SaveResult::default());
        }
        let connection = &self.connection;
        let _lease = connection.open(token).await?;
        // Dropping the scope, also when this future is dropped, takes the
        // changes back.
        let mut transaction = connection.current_transaction().map(|t| t.id());
        let scope = match transaction {
            Some(id) => SaveScope::Savepoint(SavepointScope::create(connection, id, token).await?),
            None if count == 1 => SaveScope::Statement,
            None => {
                let scope = TransactionScope::begin(connection.clone(), token).await?;
                transaction = Some(scope.id);
                SaveScope::Transaction(scope)
            }
        };

        let mut generated_values = Vec::new();
        let mut generator = UpdateSqlGenerator::new(&self.model, self.provider().sql_generation_helper());
        let mut keys = KeyPropagator::new(entries);
        for positions in &batches {
            let commands = positions.iter().map(|i| Ok(generator.command(&entries[*i], &keys.current_values(*i)?)));
            let commands = commands.collect::<Result<_>>()?;
            let result = connection.execute(commands, BatchKind::Update, transaction, token).await;
            let consumed = generated_values.len();
            consume(entries, positions, result, &mut generated_values)?;
            generated_values[consumed..].iter().for_each(|g| keys.add_generated(g));
        }

        scope.complete(token).await?;
        Ok(SaveResult { rows_affected: count, generated_values })
    }

    /// `HasTables()`
    pub(crate) async fn has_tables(&self, id: Option<TransactionId>, token: &CancellationToken) -> Result<bool> {
        let command = self.provider().has_tables_command();
        let rows = self.connection.execute_command(command, BatchKind::Query, id, token).await?;
        Ok(rows.first().and_then(|row| row.first()) == Some(&DbValue::Boolean(true)))
    }

    /// Creates the tables if there are none, and returns whether it did. It
    /// looks again in a transaction, so that two processes don't both do it.
    async fn create_tables(&self, token: &CancellationToken) -> Result<bool> {
        let connection = &self.connection;
        let _lease = connection.open(token).await?;
        let current = connection.current_transaction();
        if self.has_tables(current.as_ref().map(|t| t.id()), token).await? {
            return Ok(false);
        }
        // All tables or none.
        let (id, scope) = match &current {
            Some(current) => {
                (current.id(), SaveScope::Savepoint(SavepointScope::create(connection, current.id(), token).await?))
            }
            None => {
                self.provider().initialize(&*connection.db, connection.command_timeout, token).await?;
                let scope = TransactionScope::begin(connection.clone(), token).await?;
                if let Some(command) = self.provider().lock_command() {
                    connection.execute_command(command, BatchKind::Update, Some(scope.id), token).await?;
                }
                if self.has_tables(Some(scope.id), token).await? {
                    return Ok(false);
                }
                (scope.id, SaveScope::Transaction(scope))
            }
        };
        let statements = self.model.create_statements(self.provider())?.into_iter().map(DbCommand::new).collect();
        if let Some(error) = connection.execute(statements, BatchKind::Update, Some(id), token).await.error {
            return Err(error);
        }
        scope.complete(token).await?;
        Ok(true)
    }

    pub(crate) async fn exists(&self, token: &CancellationToken) -> Result<bool> {
        self.provider().exists(&*self.connection.db, self.connection.command_timeout, token).await
    }

    async fn ensure_created(&self, token: &CancellationToken) -> Result<bool> {
        let connection = &self.connection;
        let is_new = !self.exists(token).await?
            && self.provider().create(&*connection.db, connection.command_timeout, token).await?;
        // Keeps a database in memory alive between the steps.
        let _lease = self.connection.open(token).await?;
        let created = self.create_tables(token).await?;
        Ok(created || is_new)
    }

    pub(crate) async fn ensure_deleted(&self, token: &CancellationToken) -> Result<bool> {
        if !self.exists(token).await? {
            return Ok(false);
        }
        // It would end with the database.
        if let Some(transaction) = self.connection.current_transaction() {
            let result = transaction.rollback(token).await;
            // An error can also mean that it had ended before.
            if self.connection.current_transaction().is_some() {
                result?;
            }
        }
        self.provider().delete(&*self.connection.db, self.connection.command_timeout, token).await?;
        Ok(true)
    }
}

impl IDatabase for RelationalDatabase {
    fn query<'a>(&'a self, query: &'a Query, token: &'a CancellationToken) -> DatabaseFuture<'a, Vec<Vec<DbValue>>> {
        Box::pin(self.query(query, token))
    }

    fn read<'a>(&'a self, query: &'a Query, token: &'a CancellationToken) -> DatabaseFuture<'a, Box<dyn IRowReader>> {
        Box::pin(self.read(query, token))
    }

    fn execute_delete<'a>(
        &'a self,
        query: &'a Query,
        target: &'a ExecuteTarget,
        token: &'a CancellationToken,
    ) -> DatabaseFuture<'a, usize> {
        Box::pin(async move {
            let command = QueryTranslator::new(self.provider(), &self.model).translate_delete(query, target)?;
            self.execute(command, token).await
        })
    }

    fn execute_update<'a>(
        &'a self,
        query: &'a Query,
        target: &'a ExecuteTarget,
        setters: &'a [PropertySetter],
        token: &'a CancellationToken,
    ) -> DatabaseFuture<'a, usize> {
        Box::pin(async move {
            let command =
                QueryTranslator::new(self.provider(), &self.model).translate_update(query, target, setters)?;
            self.execute(command, token).await
        })
    }

    fn query_string(&self, query: &Query) -> Result<String> {
        self.query_string(query)
    }

    fn save_changes<'a>(
        &'a self,
        entries: &'a [UpdateEntry],
        token: &'a CancellationToken,
    ) -> DatabaseFuture<'a, SaveResult> {
        Box::pin(self.save_changes(entries, token))
    }

    fn ensure_created<'a>(&'a self, token: &'a CancellationToken) -> DatabaseFuture<'a, bool> {
        Box::pin(self.ensure_created(token))
    }

    fn ensure_deleted<'a>(&'a self, token: &'a CancellationToken) -> DatabaseFuture<'a, bool> {
        Box::pin(self.ensure_deleted(token))
    }

    fn can_connect<'a>(&'a self, token: &'a CancellationToken) -> DatabaseFuture<'a, bool> {
        // `RelationalDatabaseCreator.CanConnect`: an error means no.
        Box::pin(async move {
            let exists = self.exists(token).await;
            token.throw_if_cancellation_requested()?;
            Ok(exists.unwrap_or(false))
        })
    }

    fn begin_transaction<'a>(
        &'a self,
        token: &'a CancellationToken,
    ) -> DatabaseFuture<'a, Arc<dyn IDbContextTransaction>> {
        Box::pin(async move { Ok(self.connection.begin_transaction(token).await? as Arc<dyn IDbContextTransaction>) })
    }

    fn current_transaction(&self) -> Option<Arc<dyn IDbContextTransaction>> {
        Some(self.connection.current_transaction()?)
    }

    fn provider_services(&self) -> Option<&(dyn Any + Send + Sync)> {
        Some(self)
    }

    #[cfg(feature = "design")]
    fn design_command<'a>(
        &'a self,
        command: &'a str,
        arguments: &'a serde_json::Map<String, serde_json::Value>,
        token: &'a CancellationToken,
    ) -> DatabaseFuture<'a, serde_json::Value> {
        Box::pin(crate::design::execute(self, command, arguments, token))
    }
}
