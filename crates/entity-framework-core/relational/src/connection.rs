//! `RelationalConnection` and its transactions.

use std::fmt::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use rustnet_entity_framework_core::storage::{DatabaseFuture, IDbContextTransaction, IRowReader};
use rustnet_entity_framework_core::{CoreOptions, DbType, DbValue};
use rustnet_extensions_logging_abstractions::{
    ILogger, ILoggerFactory, LogLevel, NullLoggerFactory, log_debug, log_error, log_information,
};
use rustnet_system::{Exception, ExceptionKind, Guid, Result};
use rustnet_threading::CancellationToken;

use crate::storage::{BatchKind, DbBatch, DbBatchResult, DbCommand, DbConnection, IRelationalProvider, TransactionId};

/// The connection of one context. It is open while an operation or a
/// transaction runs, or for as long as the application asks for.
pub(crate) struct RelationalConnection {
    pub(crate) provider: Arc<dyn IRelationalProvider>,
    pub(crate) db: Arc<dyn DbConnection>,
    pub(crate) command_timeout: Duration,
    pub(crate) sensitive: bool,
    connection_logger: Arc<dyn ILogger>,
    command_logger: Arc<dyn ILogger>,
    transaction_logger: Arc<dyn ILogger>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// How many [`Lease`]s there are.
    leases: usize,
    /// How often the connection was opened here, and so is closed here. More
    /// than once if somebody else has closed it meanwhile.
    opened: usize,
    /// The lease of `open_connection_async`.
    explicit: Vec<Lease>,
    transaction: Option<Weak<RelationalTransaction>>,
}

/// Keeps the connection open until it is dropped.
pub(crate) struct Lease(Weak<RelationalConnection>);

impl Drop for Lease {
    fn drop(&mut self) {
        // If the connection is gone, it is closed already.
        let Some(connection) = self.0.upgrade() else { return };
        let mut state = connection.state.lock();
        state.leases -= 1;
        if state.leases == 0 {
            let opened = std::mem::take(&mut state.opened);
            drop(state);
            connection.close(opened);
        }
    }
}

impl Drop for RelationalConnection {
    fn drop(&mut self) {
        let opened = self.state.get_mut().opened;
        self.close(opened);
    }
}

impl RelationalConnection {
    pub(crate) fn new(
        provider: Arc<dyn IRelationalProvider>,
        db: Arc<dyn DbConnection>,
        command_timeout: Option<Duration>,
        options: &CoreOptions,
    ) -> Self {
        let loggers: &dyn ILoggerFactory = match options.logger_factory() {
            Some(factory) => &**factory,
            None => &NullLoggerFactory,
        };
        Self {
            command_timeout: command_timeout.unwrap_or_else(|| db.default_timeout()),
            provider,
            db,
            sensitive: options.is_sensitive_data_logging_enabled(),
            connection_logger: loggers.create_logger("Microsoft.EntityFrameworkCore.Database.Connection"),
            command_logger: loggers.create_logger("Microsoft.EntityFrameworkCore.Database.Command"),
            transaction_logger: loggers.create_logger("Microsoft.EntityFrameworkCore.Database.Transaction"),
            state: Mutex::default(),
        }
    }

    /// Opens the connection if it isn't open. The context runs one operation
    /// at a time, so nobody else opens it meanwhile.
    pub(crate) async fn open(self: &Arc<Self>, token: &CancellationToken) -> Result<Lease> {
        // First, so that the end of a transaction doesn't close it meanwhile.
        let is_opened = {
            let mut state = self.state.lock();
            state.leases += 1;
            state.opened > 0
        };
        let lease = Lease(Arc::downgrade(self));
        let was_open = self.db.is_open();
        let needs_open = !was_open || !is_opened;
        if needs_open {
            self.db.open(token).await.inspect_err(|error| {
                log_error!(
                    self.connection_logger,
                    exception = error,
                    event_id = 20004,
                    "An error occurred using the connection to database '{Database}' on server '{Server}'.",
                    self.db.database(),
                    self.db.data_source()
                );
            })?;
            self.state.lock().opened += 1;
        }
        if !was_open {
            log_debug!(
                self.connection_logger,
                event_id = 20001,
                "Opened connection to database '{Database}' on server '{Server}'.",
                self.db.database(),
                self.db.data_source()
            );
        }
        Ok(lease)
    }

    /// `OpenConnection()`
    pub(crate) async fn open_explicitly(self: &Arc<Self>, token: &CancellationToken) -> Result<()> {
        let lease = self.open(token).await?;
        self.state.lock().explicit.push(lease);
        Ok(())
    }

    /// `CloseConnection()`
    pub(crate) fn close_explicitly(&self) {
        // Not under the lock, which dropping the lease takes.
        let lease = self.state.lock().explicit.pop();
        drop(lease);
    }

    fn close(&self, times: usize) {
        if times == 0 {
            return;
        }
        let was_open = self.db.is_open();
        for _ in 0..times {
            self.db.close();
        }
        if was_open && !self.db.is_open() {
            log_debug!(
                self.connection_logger,
                event_id = 20003,
                "Closed connection to database '{Database}' on server '{Server}'.",
                self.db.database(),
                self.db.data_source()
            );
        }
    }

    /// The active transaction of the application.
    pub(crate) fn current_transaction(&self) -> Option<Arc<RelationalTransaction>> {
        let transaction = self.state.lock().transaction.as_ref()?.upgrade()?;
        transaction.is_active().then_some(transaction)
    }

    fn batch(&self, commands: Vec<DbCommand>, kind: BatchKind, transaction: Option<TransactionId>) -> DbBatch {
        DbBatch { commands, kind, transaction, timeout: self.command_timeout }
    }

    /// Runs statements and logs them.
    pub(crate) async fn execute(
        &self,
        commands: Vec<DbCommand>,
        kind: BatchKind,
        transaction: Option<TransactionId>,
        token: &CancellationToken,
    ) -> DbBatchResult {
        let batch = Arc::new(self.batch(commands, kind, transaction));
        let result = self.db.execute(batch.clone(), token).await;
        for (command, done) in batch.commands.iter().zip(&result.results) {
            self.log_executed(command, done.elapsed);
        }
        if let (Some(error), Some(command)) = (&result.error, batch.commands.get(result.results.len())) {
            self.log_failed(command, error);
        }
        result
    }

    fn log_executed(&self, command: &DbCommand, elapsed: Duration) {
        if self.command_logger.is_enabled(LogLevel::Information) {
            log_information!(
                self.command_logger,
                event_id = 20101,
                "Executed DbCommand ({Elapsed}ms) [Parameters=[{Parameters}], CommandType='Text', \
                 CommandTimeout='{CommandTimeout}']\n{CommandText}",
                elapsed.as_millis() as u64,
                self.format_parameters(&command.parameters),
                self.command_timeout.as_secs(),
                command.text_to_log(self.sensitive)
            );
        }
    }

    fn log_failed(&self, command: &DbCommand, error: &Exception) {
        if !error.is(&ExceptionKind::OperationCanceledException) && self.command_logger.is_enabled(LogLevel::Error) {
            log_error!(
                self.command_logger,
                event_id = 20102,
                "Failed executing DbCommand [Parameters=[{Parameters}], CommandType='Text', \
                 CommandTimeout='{CommandTimeout}']\n{CommandText}",
                self.format_parameters(&command.parameters),
                self.command_timeout.as_secs(),
                command.text_to_log(self.sensitive)
            );
        }
    }

    /// Runs a query whose rows are read one after the other. The connection
    /// stays open until the reader is dropped.
    pub(crate) fn execute_reader(
        self: &Arc<Self>,
        command: DbCommand,
        lease: Lease,
        transaction: Option<TransactionId>,
        token: &CancellationToken,
    ) -> RelationalDataReader {
        let batch = Arc::new(self.batch(vec![command], BatchKind::Query, transaction));
        RelationalDataReader {
            reader: self.db.execute_reader(batch.clone(), token),
            _lease: lease,
            connection: self.clone(),
            batch,
            start: Some(Instant::now()),
        }
    }

    /// Runs one statement that isn't expected to fail in part.
    pub(crate) async fn execute_command(
        &self,
        command: DbCommand,
        kind: BatchKind,
        transaction: Option<TransactionId>,
        token: &CancellationToken,
    ) -> Result<Vec<Vec<DbValue>>> {
        let mut result = self.execute(vec![command], kind, transaction, token).await;
        match result.error {
            Some(error) => Err(error),
            None => Ok(result.results.pop().unwrap_or_default().rows),
        }
    }

    /// Runs a statement of a transaction, which .NET doesn't log as a command.
    async fn execute_transaction_statement(
        &self,
        text: &str,
        kind: BatchKind,
        id: TransactionId,
        token: &CancellationToken,
    ) -> Result<()> {
        self.execute_transaction_batch(text, kind, id, token).await.error.map_or(Ok(()), Err)
    }

    async fn execute_transaction_batch(
        &self,
        text: &str,
        kind: BatchKind,
        id: TransactionId,
        token: &CancellationToken,
    ) -> DbBatchResult {
        self.db.execute(Arc::new(self.batch(vec![DbCommand::new(text)], kind, Some(id))), token).await
    }

    /// `DbParameterCollectionExtensions.FormatParameters`
    pub(crate) fn format_parameters(&self, parameters: &[DbValue]) -> String {
        let helper = self.provider.sql_generation_helper();
        let mut text = String::new();
        for (index, value) in parameters.iter().enumerate() {
            if index > 0 {
                text.push_str(", ");
            }
            helper.append_parameter(&mut text, index);
            let _ = match (self.sensitive, value) {
                (false, _) => write!(text, "='?'"),
                (true, DbValue::Null) => write!(text, "=NULL"),
                (true, _) => write!(text, "='{value}'"),
            };
            let _ = match value {
                DbValue::Null => Ok(()),
                DbValue::String(v) => write!(text, " (Size = {})", v.chars().count()),
                DbValue::Binary(v) => write!(text, " (Size = {}) (DbType = Binary)", v.len()),
                _ if self.sensitive => Ok(()),
                _ => write!(text, " (DbType = {:?})", value.db_type().unwrap_or(DbType::String)),
            };
        }
        text
    }

    /// `BeginTransaction()`
    pub(crate) async fn begin_transaction(
        self: &Arc<Self>,
        token: &CancellationToken,
    ) -> Result<Arc<RelationalTransaction>> {
        if self.current_transaction().is_some() {
            return Err(Exception::invalid_operation(
                "The connection is already in a transaction and cannot participate in another transaction.",
            ));
        }
        let lease = self.open(token).await?;
        let transaction = Arc::new(RelationalTransaction {
            scope: TransactionScope::begin(self.clone(), token).await?,
            guid: Guid::new_guid(),
            lease: Mutex::new(Some(lease)),
        });
        self.state.lock().transaction = Some(Arc::downgrade(&transaction));
        Ok(transaction)
    }
}

/// `RelationalDataReader`: the rows of a query that runs.
pub(crate) struct RelationalDataReader {
    // Dropped in this order: the query ends before the connection is closed.
    reader: Box<dyn IRowReader>,
    _lease: Lease,
    connection: Arc<RelationalConnection>,
    batch: Arc<DbBatch>,
    /// When it started, until the first rows are there.
    start: Option<Instant>,
}

impl IRowReader for RelationalDataReader {
    fn read(&mut self) -> DatabaseFuture<'_, Option<Vec<Vec<DbValue>>>> {
        Box::pin(async move {
            let rows = self.reader.read().await;
            if let Some(command) = self.batch.commands.first() {
                match (&rows, self.start.take()) {
                    (Ok(_), Some(start)) => self.connection.log_executed(command, start.elapsed()),
                    // Also after some rows, when it was logged as executed.
                    (Err(error), _) => self.connection.log_failed(command, error),
                    (Ok(_), None) => {}
                }
            }
            rows
        })
    }
}

/// A transaction in the database, which is rolled back when it is dropped
/// before it has ended.
pub(crate) struct TransactionScope {
    connection: Arc<RelationalConnection>,
    pub(crate) id: TransactionId,
    is_active: Mutex<bool>,
    /// Set while a commit runs. It stays set if its future is dropped: then
    /// nobody knows whether the transaction was committed.
    is_committing: AtomicBool,
}

impl TransactionScope {
    pub(crate) async fn begin(connection: Arc<RelationalConnection>, token: &CancellationToken) -> Result<Self> {
        // Created first: this future can be dropped after the statement was
        // sent. Rolling back a transaction that never began does nothing.
        let scope = Self {
            connection,
            id: TransactionId::next(),
            is_active: Mutex::new(true),
            is_committing: AtomicBool::new(false),
        };
        let connection = &*scope.connection;
        let text = connection.provider.sql_generation_helper().begin_transaction_statement();
        let begun = connection.execute_transaction_statement(text, BatchKind::BeginTransaction, scope.id, token).await;
        if let Err(error) = begun {
            *scope.is_active.lock() = false;
            return Err(error);
        }
        log_debug!(connection.transaction_logger, event_id = 20200, "Began transaction.");
        Ok(scope)
    }

    async fn execute(&self, text: &str, token: &CancellationToken) -> Result<()> {
        if !*self.is_active.lock() {
            return Err(transaction_completed());
        }
        self.connection.execute_transaction_statement(text, BatchKind::Update, self.id, token).await
    }

    pub(crate) async fn commit(&self, token: &CancellationToken) -> Result<()> {
        let text = self.connection.provider.sql_generation_helper().commit_transaction_statement();
        self.is_committing.store(true, Ordering::Relaxed);
        let committed = self.execute(text, token).await;
        self.is_committing.store(false, Ordering::Relaxed);
        committed.inspect_err(|error| self.log_error(error))?;
        *self.is_active.lock() = false;
        log_debug!(self.connection.transaction_logger, event_id = 20202, "Committed transaction.");
        Ok(())
    }

    /// Also succeeds if the database has already rolled the transaction back.
    async fn rollback(&self, token: &CancellationToken) -> Result<()> {
        if !*self.is_active.lock() {
            return Err(transaction_completed());
        }
        let text = self.connection.provider.sql_generation_helper().rollback_transaction_statement();
        let result = self.connection.execute_transaction_batch(text, BatchKind::Rollback, self.id, token).await;
        if let Some(error) = result.error {
            self.log_error(&error);
            return Err(error);
        }
        *self.is_active.lock() = false;
        // The transaction had ended before. After a commit that was dropped,
        // that is because it was committed after all.
        if result.results.is_empty() && self.is_committing.load(Ordering::Relaxed) {
            let error = transaction_completed();
            self.log_error(&error);
            return Err(error);
        }
        self.log_rolled_back();
        Ok(())
    }

    fn log_error(&self, error: &Exception) {
        log_error!(
            self.connection.transaction_logger,
            exception = error,
            event_id = 20205,
            "An error occurred using a transaction."
        );
    }

    fn log_rolled_back(&self) {
        log_debug!(self.connection.transaction_logger, event_id = 20203, "Rolled back transaction.");
    }
}

impl Drop for TransactionScope {
    fn drop(&mut self) {
        if *self.is_active.get_mut() {
            let text = self.connection.provider.sql_generation_helper().rollback_transaction_statement();
            self.connection.post(text, BatchKind::Rollback, self.id);
            self.log_rolled_back();
        }
    }
}

impl RelationalConnection {
    /// Runs statements outside of a transaction without waiting for them.
    pub(crate) fn post_commands(&self, commands: Vec<DbCommand>) {
        self.db.post(self.batch(commands, BatchKind::Update, None));
    }

    fn post(&self, text: &str, kind: BatchKind, id: TransactionId) {
        self.db.post(self.batch(vec![DbCommand::new(text)], kind, Some(id)));
    }
}

/// A savepoint that is rolled back to when it is dropped before it is
/// released.
pub(crate) struct SavepointScope<'a> {
    connection: &'a RelationalConnection,
    id: TransactionId,
    is_active: bool,
}

/// `BatchExecutor.SavepointName`
const SAVEPOINT_NAME: &str = "__EFSavePoint";

impl<'a> SavepointScope<'a> {
    pub(crate) async fn create(
        connection: &'a RelationalConnection,
        id: TransactionId,
        token: &CancellationToken,
    ) -> Result<Self> {
        let mut scope = Self { connection, id, is_active: true };
        let text = connection.provider.sql_generation_helper().create_savepoint_statement(SAVEPOINT_NAME);
        let created = connection.execute_transaction_statement(&text, BatchKind::Update, id, token).await;
        if let Err(error) = created {
            scope.is_active = false;
            return Err(error);
        }
        Ok(scope)
    }

    pub(crate) async fn release(mut self, token: &CancellationToken) -> Result<()> {
        let text = self.connection.provider.sql_generation_helper().release_savepoint_statement(SAVEPOINT_NAME);
        self.connection.execute_transaction_statement(&text, BatchKind::Update, self.id, token).await?;
        self.is_active = false;
        Ok(())
    }
}

impl Drop for SavepointScope<'_> {
    fn drop(&mut self) {
        if self.is_active {
            let helper = self.connection.provider.sql_generation_helper();
            self.connection.post(&helper.rollback_to_savepoint_statement(SAVEPOINT_NAME), BatchKind::Update, self.id);
            self.connection.post(&helper.release_savepoint_statement(SAVEPOINT_NAME), BatchKind::Update, self.id);
        }
    }
}

/// `RelationalTransaction`: a transaction of the application.
pub(crate) struct RelationalTransaction {
    // Dropped in this order: roll back, then close the connection.
    scope: TransactionScope,
    guid: Guid,
    /// Until the transaction ends, also if the application keeps this object.
    lease: Mutex<Option<Lease>>,
}

impl RelationalTransaction {
    pub(crate) fn id(&self) -> TransactionId {
        self.scope.id
    }

    fn is_active(&self) -> bool {
        *self.scope.is_active.lock()
    }

    fn end(&self) {
        let lease = self.lease.lock().take();
        drop(lease);
    }
}

impl IDbContextTransaction for RelationalTransaction {
    fn transaction_id(&self) -> Guid {
        self.guid
    }

    fn commit<'a>(&'a self, token: &'a CancellationToken) -> DatabaseFuture<'a, ()> {
        Box::pin(async move {
            self.scope.commit(token).await?;
            self.end();
            Ok(())
        })
    }

    fn rollback<'a>(&'a self, token: &'a CancellationToken) -> DatabaseFuture<'a, ()> {
        Box::pin(async move {
            let result = self.scope.rollback(token).await;
            if !self.is_active() {
                self.end();
            }
            result
        })
    }

    fn supports_savepoints(&self) -> bool {
        true
    }

    fn create_savepoint<'a>(&'a self, name: &'a str, token: &'a CancellationToken) -> DatabaseFuture<'a, ()> {
        Box::pin(async move {
            let text = self.scope.connection.provider.sql_generation_helper().create_savepoint_statement(name);
            self.scope.execute(&text, token).await
        })
    }

    fn rollback_to_savepoint<'a>(&'a self, name: &'a str, token: &'a CancellationToken) -> DatabaseFuture<'a, ()> {
        Box::pin(async move {
            let text = self.scope.connection.provider.sql_generation_helper().rollback_to_savepoint_statement(name);
            self.scope.execute(&text, token).await
        })
    }

    fn release_savepoint<'a>(&'a self, name: &'a str, token: &'a CancellationToken) -> DatabaseFuture<'a, ()> {
        Box::pin(async move {
            let text = self.scope.connection.provider.sql_generation_helper().release_savepoint_statement(name);
            self.scope.execute(&text, token).await
        })
    }
}

/// The error for using a transaction that has ended. Drivers report it for a
/// batch whose [`DbBatch::transaction`] is no longer active.
pub fn transaction_completed() -> Exception {
    Exception::invalid_operation("This transaction has completed; it is no longer usable.")
}
