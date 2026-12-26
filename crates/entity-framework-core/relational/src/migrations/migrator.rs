//! `Migrator` and `HistoryRepository`: applies and reverts migrations, and
//! remembers in the database which ones it has.

use std::collections::{HashSet, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use rustnet_entity_framework_core::{DbType, DbValue};
use rustnet_extensions_logging_abstractions::{
    ILogger, ILoggerFactory, LogLevel, NullLoggerFactory, log_debug, log_information, log_warning,
};
use rustnet_system::{Exception, Result};
use rustnet_threading::{CancellationToken, Task};

use crate::connection::{RelationalConnection, SavepointScope, TransactionScope};
use crate::database::RelationalDatabase;
use crate::migrations::{
    DatabaseColumn, DatabaseKey, DatabaseModel, DatabaseTable, INITIAL_DATABASE, Migration, MigrationBuilder,
    MigrationCommand, MigrationOperation, MigrationScript, MigrationsModelDiffer, MigrationsSqlGenerator, TableName,
};
use crate::storage::{BatchKind, DbCommand, IRelationalProvider, TransactionId};

/// `HistoryRepository.DefaultTableName`
const HISTORY_TABLE: &str = "__EFMigrationsHistory";
const ID_COLUMN: &str = "MigrationId";
const VERSION_COLUMN: &str = "ProductVersion";

/// `IMigrationsDatabaseLock`: how processes that migrate the same database wait
/// for each other. The commands that try to take the lock don't wait, and
/// return one `Boolean`: whether they have it.
#[derive(Debug, Clone)]
pub struct MigrationsLock {
    /// Creates what the lock needs, unless it is there.
    pub prepare: Option<String>,
    /// Takes the lock until the transaction ends.
    pub try_lock_transaction: DbCommand,
    /// Takes the lock until [`unlock`](Self::unlock), for a migration that can't
    /// run in a transaction.
    pub try_lock: DbCommand,
    /// Gives it back. This must not take a lock away from somebody else.
    pub unlock: String,
}

/// What a migrator does with one migration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Direction {
    Up,
    Down,
}

/// The migrations in the history of the database, and the tables they made.
struct State {
    applied: Vec<String>,
    model: DatabaseModel,
}

/// What happened to a step.
enum Outcome {
    Done,
    /// Another process has changed the history to this meanwhile.
    Changed(Vec<String>),
}

/// What makes a migration atomic.
enum Scope<'a> {
    Transaction(TransactionScope),
    /// In a transaction of the application.
    Savepoint(SavepointScope<'a>, TransactionId),
}

impl Scope<'_> {
    fn id(&self) -> TransactionId {
        match self {
            Self::Transaction(scope) => scope.id,
            Self::Savepoint(_, id) => *id,
        }
    }

    async fn complete(self, token: &CancellationToken) -> Result<()> {
        match self {
            Self::Transaction(scope) => scope.commit(token).await,
            Self::Savepoint(scope, _) => scope.release(token).await,
        }
    }
}

/// Runs statements when it is dropped, unless [`run`](Self::run) did before.
struct Cleanup<'a> {
    connection: &'a RelationalConnection,
    statements: Vec<String>,
}

impl Cleanup<'_> {
    async fn run(mut self) -> Result<()> {
        // Also when the token is canceled now: what was done stays.
        let commands: Vec<_> = self.statements.iter().map(|s| DbCommand::new(s.as_str())).collect();
        if !commands.is_empty() {
            let token = CancellationToken::default();
            let result = self.connection.execute(commands, BatchKind::Update, None, &token).await;
            result.error.map_or(Ok(()), Err)?;
        }
        self.statements.clear();
        Ok(())
    }
}

impl Drop for Cleanup<'_> {
    fn drop(&mut self) {
        let commands: Vec<_> = self.statements.iter().map(|s| DbCommand::new(s.as_str())).collect();
        if !commands.is_empty() {
            self.connection.post_commands(commands);
        }
    }
}

/// `Migrator`
pub(crate) struct Migrator<'a> {
    database: &'a RelationalDatabase,
    /// Sorted by their ids.
    migrations: Vec<Box<dyn Migration>>,
    history: TableName,
    lock: MigrationsLock,
    logger: Arc<dyn ILogger>,
}

impl<'a> Migrator<'a> {
    pub(crate) fn new(database: &'a RelationalDatabase) -> Result<Self> {
        let options = &database.options;
        let mut migrations = options.migrations_assembly.map(|migrations| migrations()).unwrap_or_default();
        migrations.sort_by(|a, b| a.id().cmp(b.id()));
        let mut ids = HashSet::new();
        if let Some(id) = migrations.iter().map(|m| m.id()).find(|id| !ids.insert(id.to_ascii_lowercase())) {
            return Err(Exception::invalid_operation(format!("There are several migrations with the id '{id}'.")));
        }
        if let Some(migration) = migrations.iter().find(|m| m.id().is_empty() || m.id() == INITIAL_DATABASE) {
            let id = migration.id();
            return Err(Exception::invalid_operation(format!("'{id}' can't be the id of a migration.")));
        }
        let loggers: &dyn ILoggerFactory = match &database.logger_factory {
            Some(factory) => &**factory,
            None => &NullLoggerFactory,
        };
        Ok(Self {
            database,
            migrations,
            history: options.migrations_history_table.clone().unwrap_or_else(|| HISTORY_TABLE.into()),
            lock: database.connection.provider.migrations_lock(),
            logger: loggers.create_logger("Microsoft.EntityFrameworkCore.Migrations"),
        })
    }

    fn connection(&self) -> &'a Arc<RelationalConnection> {
        &self.database.connection
    }

    fn provider(&self) -> &'a dyn IRelationalProvider {
        &*self.database.connection.provider
    }

    /// `GetMigrations()`
    pub(crate) fn ids(&self) -> Vec<String> {
        self.migrations.iter().map(|m| m.id().to_owned()).collect()
    }

    /// `GetAppliedMigrations()`
    pub(crate) async fn applied(&self, token: &CancellationToken) -> Result<Vec<String>> {
        if !self.database.exists(token).await? {
            return Ok(Vec::new());
        }
        let _lease = self.connection().open(token).await?;
        let current = self.connection().current_transaction().map(|t| t.id());
        Ok(self.read_history(current, token).await?.unwrap_or_default())
    }

    /// `GetPendingMigrations()`
    pub(crate) async fn pending(&self, token: &CancellationToken) -> Result<Vec<String>> {
        let applied = self.applied(token).await?;
        Ok(self.ids().into_iter().filter(|id| !contains(&applied, id)).collect())
    }

    /// `HasPendingModelChanges()`: whether the model isn't the one that the
    /// migrations make.
    pub(crate) fn has_pending_model_changes(&self) -> Result<bool> {
        MigrationsModelDiffer::new(self.provider()).has_differences(&self.all_applied()?, &self.database.model)
    }

    /// The tables that all migrations make together.
    pub(crate) fn all_applied(&self) -> Result<DatabaseModel> {
        self.model(&self.ids())
    }

    /// The ids in the history, or `None` if there is no such table.
    async fn read_history(
        &self,
        transaction: Option<TransactionId>,
        token: &CancellationToken,
    ) -> Result<Option<Vec<String>>> {
        let exists = self.provider().table_exists_command(&self.history);
        if !self.query_boolean(exists, BatchKind::Query, transaction, token).await? {
            return Ok(None);
        }
        let sql = MigrationsSqlGenerator::new(self.provider());
        let (id, table) = (sql.identifier(ID_COLUMN), sql.table(&self.history));
        let command =
            DbCommand { columns: Arc::new([DbType::String]), ..DbCommand::new(format!("SELECT {id}\nFROM {table};")) };
        let rows = self.connection().execute_command(command, BatchKind::Query, transaction, token).await?;
        let ids = rows.into_iter().filter_map(|row| match row.into_iter().next() {
            Some(DbValue::String(id)) => Some(id),
            _ => None,
        });
        // Not in the database, which can have another order for texts.
        let mut ids: Vec<_> = ids.collect();
        ids.sort();
        Ok(Some(ids))
    }

    async fn query_boolean(
        &self,
        command: DbCommand,
        kind: BatchKind,
        transaction: Option<TransactionId>,
        token: &CancellationToken,
    ) -> Result<bool> {
        let rows = self.connection().execute_command(command, kind, transaction, token).await?;
        Ok(rows.first().and_then(|row| row.first()) == Some(&DbValue::Boolean(true)))
    }

    /// `Migrate(targetMigration)`
    pub(crate) async fn migrate(&self, target: Option<&str>, token: &CancellationToken) -> Result<()> {
        let logger = &self.logger;
        let target = target.map(|t| self.find_target(t)).transpose()?;
        if self.migrations.is_empty() {
            log_information!(
                logger,
                event_id = 20406,
                "No migrations were found. Pass them to 'migrations_assembly' in the options of the database provider."
            );
        }
        // .NET fails here. But tables made by `sql` look like a change, and the
        // migrations may well be right.
        let is_unknown = target.is_none() && !self.migrations.is_empty() && logger.is_enabled(LogLevel::Warning);
        if is_unknown && self.has_pending_model_changes().unwrap_or_default() {
            // RelationalStrings.PendingModelChanges
            log_warning!(
                logger,
                event_id = 20409,
                "The model has pending changes, which no migration makes. Add a new migration before updating the \
                 database, for example with 'rustnet ef migrations add'."
            );
        }
        let connection = self.connection();
        log_debug!(
            logger,
            event_id = 20400,
            "Migrating using database '{Database}' on server '{Server}'.",
            connection.db.database(),
            connection.db.data_source()
        );
        if !self.database.exists(token).await? {
            self.provider().create(&*connection.db, connection.command_timeout, token).await?;
        }
        let _lease = connection.open(token).await?;
        let current = connection.current_transaction().map(|t| t.id());
        // Without the lock: most often, there is nothing to do.
        let mut state = State::new(self.read_history(current, token).await?.unwrap_or_default());
        let mut steps = self.plan(target, &state.applied);
        if steps.is_empty() {
            log_information!(
                logger,
                event_id = 20405,
                "No migrations were applied. The database is already up to date."
            );
            return Ok(());
        }
        if current.is_none() && !self.database.has_tables(None, token).await? {
            self.provider().initialize(&*connection.db, connection.command_timeout, token).await?;
        }
        state.model = self.model(&state.applied)?;
        log_information!(
            logger,
            event_id = 20411,
            "Acquiring an exclusive lock for migration application. See \
             https://aka.ms/efcore-docs-migrations-lock for more information if this takes too long."
        );
        while let Some((position, direction)) = steps.front().copied() {
            let migration = &*self.migrations[position];
            if contains(&state.applied, migration.id()) == (direction == Direction::Up) {
                // Another process was faster.
                steps.pop_front();
                continue;
            }
            match self.run_step(migration, direction, &mut state.model, &state.applied, current, token).await? {
                Outcome::Done => {
                    state.record(migration.id(), direction);
                    steps.pop_front();
                }
                Outcome::Changed(applied) => state = State { model: self.model(&applied)?, applied },
            }
        }
        Ok(())
    }

    /// `GetMigrationId(nameOrId)`: the position of the migration, or `None` for
    /// [`INITIAL_DATABASE`].
    fn find_target(&self, name_or_id: &str) -> Result<Option<usize>> {
        if name_or_id == INITIAL_DATABASE {
            return Ok(None);
        }
        let by_id = self.migrations.iter().position(|m| is_same(m.id(), name_or_id));
        let by_name = || self.migrations.iter().position(|m| is_same(name(m.id()), name_or_id));
        by_id.or_else(by_name).map(Some).ok_or_else(|| {
            // RelationalStrings.MigrationNotFound
            Exception::invalid_operation(format!("The migration '{name_or_id}' was not found."))
        })
    }

    /// `PopulateMigrations`: first what to revert, the latest first, and then
    /// what to apply. The target is that of [`find_target`](Self::find_target),
    /// or `None` for the last migration.
    fn plan(&self, target: Option<Option<usize>>, applied: &[String]) -> VecDeque<(usize, Direction)> {
        // How many of the migrations the database has afterwards.
        let count = match target {
            None => self.migrations.len(),
            Some(None) => 0,
            Some(Some(position)) => position + 1,
        };
        let is_applied = |position: &usize| contains(applied, self.migrations[*position].id());
        let reverted = (count..self.migrations.len()).rev().filter(|p| is_applied(p)).map(|p| (p, Direction::Down));
        let missing = (0..count).filter(|p| !is_applied(p)).map(|p| (p, Direction::Up));
        reverted.chain(missing).collect()
    }

    fn operations(&self, migration: &dyn Migration, direction: Direction) -> Result<Vec<MigrationOperation>> {
        let mut builder = MigrationBuilder::new(self.provider().name());
        match direction {
            Direction::Up => migration.up(&mut builder)?,
            Direction::Down => migration.down(&mut builder)?,
        }
        Ok(builder.into_operations())
    }

    /// The tables that some migrations have made.
    fn model(&self, applied: &[String]) -> Result<DatabaseModel> {
        let mut model = DatabaseModel::default();
        for migration in self.migrations.iter().filter(|m| contains(applied, m.id())) {
            self.operations(&**migration, Direction::Up)?.iter().for_each(|o| model.apply(o));
        }
        Ok(model)
    }

    /// Applies or reverts a migration, unless `applied` isn't the history any
    /// more once nobody else can change it. Then `model` has no meaning.
    async fn run_step(
        &self,
        migration: &dyn Migration,
        direction: Direction,
        model: &mut DatabaseModel,
        applied: &[String],
        current: Option<TransactionId>,
        token: &CancellationToken,
    ) -> Result<Outcome> {
        let operations = self.operations(migration, direction)?;
        let mut script = self.provider().generate_migration(&operations, model)?;
        let is_suppressed = script.commands.iter().any(|c| c.suppress_transaction);
        if current.is_some() && (is_suppressed || !script.prologue.is_empty() || !script.epilogue.is_empty()) {
            return Err(Exception::not_supported(format!(
                "The migration '{}' can't run in the transaction that the application has started, because it has \
                 steps that need to be outside of one. Call 'migrate_async' without a transaction: each migration has \
                 its own.",
                migration.id()
            )));
        }
        // As the database has it, which can differ in upper and lower case.
        let id = applied.iter().find(|id| is_same(id, migration.id())).map_or(migration.id(), |id| id);
        let history = [self.history_operation(id, direction)];
        let history = self.provider().generate_migration(&history, &mut DatabaseModel::default())?;
        script.commands.extend(history.commands);

        if is_suppressed {
            return self.run_suppressed(migration, direction, script, applied, token).await;
        }
        let connection = self.connection();
        let cleanup = Cleanup { connection, statements: std::mem::take(&mut script.epilogue) };
        self.run(std::mem::take(&mut script.prologue), None, token).await?;
        let scope = self.lock_transaction(current, token).await?;
        if let Some(changed) = self.check_history(applied, Some(scope.id()), token).await? {
            drop(scope);
            cleanup.run().await?;
            return Ok(Outcome::Changed(changed));
        }
        self.log_start(migration, direction);
        self.run_commands(script.commands, script.violations.as_ref(), scope.id(), token).await?;
        scope.complete(token).await?;
        cleanup.run().await?;
        Ok(Outcome::Done)
    }

    /// Runs a migration that has steps which can't be in a transaction.
    async fn run_suppressed(
        &self,
        migration: &dyn Migration,
        direction: Direction,
        script: MigrationScript,
        applied: &[String],
        token: &CancellationToken,
    ) -> Result<Outcome> {
        let connection = self.connection();
        let lock = self.lock(token).await?;
        if let Some(changed) = self.check_history(applied, None, token).await? {
            lock.run().await?;
            return Ok(Outcome::Changed(changed));
        }
        self.log_start(migration, direction);
        let cleanup = Cleanup { connection, statements: script.epilogue };
        self.run(script.prologue, None, token).await?;
        let mut commands = script.commands.into_iter().peekable();
        while let Some(first) = commands.next() {
            if first.suppress_transaction {
                log_warning!(
                    self.logger,
                    event_id = 20410,
                    "The migration operation '{Command}' from migration '{Migration}' cannot be executed in a \
                     transaction. If the app is terminated or an unrecoverable error occurs while this operation is \
                     being executed then the migration will be left in a partially applied state and would need to be \
                     reverted manually before it can be applied again. Create a separate migration that contains just \
                     this operation.",
                    first.text,
                    migration.id()
                );
                self.execute(vec![first], None, token).await?;
                continue;
            }
            let mut batch = vec![first];
            while let Some(command) = commands.next_if(|c| !c.suppress_transaction) {
                batch.push(command);
            }
            let scope = TransactionScope::begin(connection.clone(), token).await?;
            self.run_commands(batch, script.violations.as_ref(), scope.id, token).await?;
            scope.commit(token).await?;
        }
        cleanup.run().await?;
        lock.run().await?;
        Ok(Outcome::Done)
    }

    fn log_start(&self, migration: &dyn Migration, direction: Direction) {
        let logger = &self.logger;
        match direction {
            Direction::Up => {
                log_information!(logger, event_id = 20402, "Applying migration '{Migration}'.", migration.id());
            }
            Direction::Down => {
                log_information!(logger, event_id = 20401, "Reverting migration '{Migration}'.", migration.id());
            }
        }
    }

    /// Begins a transaction that has the lock.
    async fn lock_transaction(&self, current: Option<TransactionId>, token: &CancellationToken) -> Result<Scope<'a>> {
        let connection = self.connection();
        let mut wait = Wait::default();
        loop {
            let scope = match current {
                Some(id) => Scope::Savepoint(SavepointScope::create(connection, id, token).await?, id),
                None => Scope::Transaction(TransactionScope::begin(connection.clone(), token).await?),
            };
            let id = Some(scope.id());
            self.run(self.lock.prepare.clone().into_iter().collect(), id, token).await?;
            let lock = self.lock.try_lock_transaction.clone();
            if self.query_boolean(lock, BatchKind::Update, id, token).await? {
                return Ok(scope);
            }
            // Not while it waits: what has the lock may need others to end their
            // transactions.
            drop(scope);
            wait.next(token).await?;
        }
    }

    /// Takes the lock without a transaction. Dropping the result gives it back.
    async fn lock(&self, token: &CancellationToken) -> Result<Cleanup<'a>> {
        let connection = self.connection();
        self.run(self.lock.prepare.clone().into_iter().collect(), None, token).await?;
        let mut wait = Wait::default();
        loop {
            // Created first: this future can be dropped after the statement was
            // sent.
            let mut lock = Cleanup { connection, statements: vec![self.lock.unlock.clone()] };
            let command = self.lock.try_lock.clone();
            match self.query_boolean(command, BatchKind::Update, None, token).await {
                Ok(true) => return Ok(lock),
                Ok(false) => lock.statements.clear(),
                Err(error) => return Err(error),
            }
            wait.next(token).await?;
        }
    }

    /// Creates the table of the history if there is none, and returns the
    /// history if it isn't `expected`.
    async fn check_history(
        &self,
        expected: &[String],
        transaction: Option<TransactionId>,
        token: &CancellationToken,
    ) -> Result<Option<Vec<String>>> {
        let applied = match self.read_history(transaction, token).await? {
            Some(applied) => applied,
            None => {
                let mut operations = Vec::new();
                if let Some(schema) = &self.history.schema {
                    operations.push(MigrationOperation::EnsureSchema { name: schema.clone() });
                }
                operations.push(MigrationOperation::CreateTable(self.history_table()));
                let script = self.provider().generate_migration(&operations, &mut DatabaseModel::default())?;
                self.execute(script.commands, transaction, token).await?;
                Vec::new()
            }
        };
        Ok((applied != expected).then_some(applied))
    }

    fn history_table(&self) -> DatabaseTable {
        let column = |name: &str, length| DatabaseColumn {
            max_length: Some(length),
            ..DatabaseColumn::new(name, DbType::String, false)
        };
        let key = DatabaseKey { name: format!("PK_{}", self.history.name), columns: vec![ID_COLUMN.to_owned()] };
        DatabaseTable {
            columns: vec![column(ID_COLUMN, 150), column(VERSION_COLUMN, 32)],
            primary_key: Some(key),
            ..DatabaseTable::new(&self.history)
        }
    }

    /// `GetInsertScript` and `GetDeleteScript`
    fn history_operation(&self, id: &str, direction: Direction) -> MigrationOperation {
        let table = self.history.clone();
        let id = DbValue::String(id.to_owned());
        match direction {
            Direction::Up => MigrationOperation::InsertData {
                table,
                columns: vec![ID_COLUMN.to_owned(), VERSION_COLUMN.to_owned()],
                values: vec![vec![id, DbValue::String(env!("CARGO_PKG_VERSION").to_owned())]],
            },
            Direction::Down => MigrationOperation::DeleteData {
                table,
                key_columns: vec![ID_COLUMN.to_owned()],
                key_values: vec![vec![id]],
            },
        }
    }

    /// Runs commands in a transaction, and checks the foreign keys if the
    /// database doesn't.
    async fn run_commands(
        &self,
        commands: Vec<MigrationCommand>,
        violations: Option<&DbCommand>,
        transaction: TransactionId,
        token: &CancellationToken,
    ) -> Result<()> {
        // The database can have some already, from times without checks. An
        // error means that a foreign key of some table was wrong before, so
        // they can't be counted.
        let mut before = None;
        if let Some(command) = violations {
            before = self.count(command, transaction, token).await.ok().map(|count| (command, count));
        }
        token.throw_if_cancellation_requested()?;
        self.execute(commands, Some(transaction), token).await?;
        if let Some((command, before)) = before {
            let after = self.count(command, transaction, token).await?;
            if after > before {
                return Err(Exception::invalid_operation(format!(
                    "FOREIGN KEY constraint failed: after the migration, {after} rows would refer to rows that don't \
                     exist. Delete or change them in the migration, with 'sql', 'update_data' or 'delete_data'."
                )));
            }
        }
        Ok(())
    }

    async fn count(&self, command: &DbCommand, transaction: TransactionId, token: &CancellationToken) -> Result<i64> {
        let connection = self.connection();
        let rows = connection.execute_command(command.clone(), BatchKind::Query, Some(transaction), token).await?;
        match rows.first().and_then(|row| row.first()) {
            Some(DbValue::Int64(count)) => Ok(*count),
            _ => Ok(0),
        }
    }

    async fn execute(
        &self,
        commands: Vec<MigrationCommand>,
        transaction: Option<TransactionId>,
        token: &CancellationToken,
    ) -> Result<()> {
        let mut commands = commands.into_iter().peekable();
        while let Some(first) = commands.next() {
            // SQL of the application goes alone: a provider may have to take it
            // apart.
            let is_raw = first.is_raw;
            let mut batch = vec![DbCommand { is_raw, ..DbCommand::new(first.text) }];
            while let Some(command) = commands.next_if(|c| !is_raw && !c.is_raw) {
                batch.push(DbCommand::new(command.text));
            }
            let result = self.connection().execute(batch, BatchKind::Update, transaction, token).await;
            result.error.map_or(Ok(()), Err)?;
        }
        Ok(())
    }

    async fn run(
        &self,
        statements: Vec<String>,
        transaction: Option<TransactionId>,
        token: &CancellationToken,
    ) -> Result<()> {
        if statements.is_empty() {
            return Ok(());
        }
        let commands = statements.into_iter().map(DbCommand::new).collect();
        let result = self.connection().execute(commands, BatchKind::Update, transaction, token).await;
        result.error.map_or(Ok(()), Err)
    }
}

impl State {
    fn new(applied: Vec<String>) -> Self {
        Self { applied, model: DatabaseModel::default() }
    }

    fn record(&mut self, id: &str, direction: Direction) {
        match direction {
            Direction::Up => {
                let position = self.applied.iter().position(|a| **a > *id).unwrap_or(self.applied.len());
                self.applied.insert(position, id.to_owned());
            }
            Direction::Down => self.applied.retain(|a| !is_same(a, id)),
        }
    }
}

/// The pauses between two tries to take the lock.
struct Wait(Duration);

impl Default for Wait {
    fn default() -> Self {
        Self(Duration::from_millis(25))
    }
}

impl Wait {
    async fn next(&mut self, token: &CancellationToken) -> Result<()> {
        Task::delay_with_token(self.0, token).await?;
        self.0 = (self.0 * 2).min(Duration::from_secs(1));
        Ok(())
    }
}

/// The time in an id, which can be missing, and the name.
pub(crate) fn split_id(id: &str) -> (&str, &str) {
    match id.split_once('_') {
        Some((time, name)) if time.len() == 14 && time.bytes().all(|b| b.is_ascii_digit()) => (time, name),
        _ => ("", id),
    }
}

/// `MigrationsIdGenerator.GetName(id)`: the part after the time.
pub(crate) fn name(id: &str) -> &str {
    split_id(id).1
}

fn is_same(id: &str, other: &str) -> bool {
    id.eq_ignore_ascii_case(other)
}

pub(crate) fn contains(ids: &[String], id: &str) -> bool {
    ids.iter().any(|other| is_same(other, id))
}
