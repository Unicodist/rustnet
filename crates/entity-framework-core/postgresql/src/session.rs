//! The task that a connection lives on.
//!
//! Every connection has a task of its own and gets its work over a channel.
//! That keeps the order of the statements when a future is dropped, and
//! notices when the server closes a connection that nobody uses.

use std::collections::{HashMap, VecDeque};
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use fallible_iterator::FallibleIterator;
use postgres_protocol::Oid;
use postgres_protocol::message::backend::{DataRowBody, Message};
use postgres_protocol::message::frontend::{self, BindError};
use rustnet_entity_framework_core::DbValue;
use rustnet_entity_framework_core_relational::storage::{
    BatchKind, DbBatch, DbBatchResult, DbCommand, DbResult, TransactionId, column_ordinals,
};
use rustnet_entity_framework_core_relational::transaction_completed;
use rustnet_system::{Exception, Result};
use tokio::sync::{Notify, mpsc, oneshot};
use tokio::task::JoinHandle;

use crate::connector::{Connector, Target};
use crate::exception::{
    is_fatal, npgsql_exception, postgres_exception, protocol_exception, stream_exception, timeout_exception,
};
use crate::pool::Pool;
use crate::raw_sql;
use crate::reader::{self, Message as ReaderMessage, RowSender};
use crate::value::{self, oid};
use crate::{PostgresErrorCodes, PostgresExceptionExtensions};

pub(crate) const BEGIN: &str = "BEGIN;";
const COMMIT: &str = "COMMIT;";

/// For how many statements a connection remembers the types of parameters, and
/// counts how often they run.
const MAX_REMEMBERED: usize = 1000;

/// What `ReadyForQuery` says when there is no transaction.
const IDLE: u8 = b'I';

/// Tells a batch to stop.
#[derive(Default)]
pub(crate) struct Cancellation {
    is_canceled: AtomicBool,
    notify: Notify,
}

impl Cancellation {
    pub(crate) fn cancel(&self) {
        self.is_canceled.store(true, Ordering::Release);
        self.notify.notify_one();
    }

    pub(crate) fn is_canceled(&self) -> bool {
        self.is_canceled.load(Ordering::Acquire)
    }

    /// Only one task can wait.
    async fn canceled(&self) {
        while !self.is_canceled() {
            self.notify.notified().await;
        }
    }
}

enum Job {
    Run {
        batch: Arc<DbBatch>,
        cancellation: Arc<Cancellation>,
        reply: Option<oneshot::Sender<DbBatchResult>>,
    },
    /// Runs a query, and sends its rows while it runs.
    Read {
        batch: Arc<DbBatch>,
        cancellation: Arc<Cancellation>,
        rows: RowSender,
    },
    /// The connection goes to the pool.
    Park,
    /// The connection has left the pool.
    Unpark,
}

/// What others know of a connection.
#[derive(Default)]
pub(crate) struct Status {
    /// Why the connection is lost.
    broken: OnceLock<Exception>,
}

impl Status {
    pub(crate) fn is_broken(&self) -> bool {
        self.broken.get().is_some()
    }

    fn error(&self) -> Exception {
        self.broken.get().cloned().unwrap_or_else(|| {
            // Its task ends without a word if the runtime does.
            npgsql_exception("The connection is closed, because the async runtime that opened it has ended.")
        })
    }
}

/// An open connection. When this is dropped, it is closed after the jobs that
/// are waiting.
pub(crate) struct Session {
    pub(crate) id: u64,
    jobs: mpsc::UnboundedSender<Job>,
    status: Arc<Status>,
    /// Whether a transaction was started, and neither committed nor rolled
    /// back.
    has_transaction: AtomicBool,
    /// Whether a [`ReaderGuard`](crate::reader::ReaderGuard) exists.
    pub(crate) has_reader: AtomicBool,
    pub(crate) opened: Instant,
}

impl Session {
    /// Starts the task of a connection.
    pub(crate) fn start(id: u64, connector: Connector, target: Arc<Target>, pool: std::sync::Weak<Pool>) -> Self {
        let (jobs, receiver) = mpsc::unbounded_channel();
        let status = Arc::new(Status::default());
        let task = Task {
            id,
            connector,
            target,
            pool,
            status: status.clone(),
            state: State::Ended,
            types: HashMap::new(),
            prepared: HashMap::new(),
            prepared_names: 0,
            savepoints: Vec::new(),
            stale: Vec::new(),
            clock: 0,
            needs_reset: false,
        };
        tokio::spawn(task.run(receiver));
        Self {
            id,
            jobs,
            status,
            has_transaction: AtomicBool::new(false),
            has_reader: AtomicBool::new(false),
            opened: Instant::now(),
        }
    }

    /// Whether the connection can still be used, as far as is known.
    pub(crate) fn is_open(&self) -> bool {
        !self.status.is_broken() && !self.jobs.is_closed()
    }

    pub(crate) async fn execute(&self, batch: Arc<DbBatch>, cancellation: Arc<Cancellation>) -> DbBatchResult {
        let kind = batch.kind;
        let is_commit = batch.commands.iter().any(|c| &*c.text == COMMIT);
        match kind {
            BatchKind::BeginTransaction => self.has_transaction.store(true, Ordering::Release),
            BatchKind::Rollback => self.has_transaction.store(false, Ordering::Release),
            _ => {}
        }
        let (reply, result) = oneshot::channel();
        // If the task is gone, so is `reply`, and `result` fails.
        let _ = self.jobs.send(Job::Run { batch, cancellation, reply: Some(reply) });
        let result = result.await.unwrap_or_else(|_| match kind {
            // The transaction has ended with the connection.
            BatchKind::Rollback => DbBatchResult::default(),
            _ => DbBatchResult::failed(self.status.error()),
        });
        if is_commit && result.error.is_none() || kind == BatchKind::BeginTransaction && result.error.is_some() {
            self.has_transaction.store(false, Ordering::Release);
        }
        result
    }

    pub(crate) fn read(&self, batch: Arc<DbBatch>, cancellation: Arc<Cancellation>) -> mpsc::Receiver<ReaderMessage> {
        let (messages, receiver) = mpsc::channel(reader::CAPACITY);
        // If the task is gone, so is the sender, which the reader notices.
        let _ = self.jobs.send(Job::Read { batch, cancellation, rows: RowSender::new(messages) });
        receiver
    }

    /// Why the connection is lost.
    pub(crate) fn lost(&self) -> Exception {
        self.status.error()
    }

    pub(crate) fn post(&self, batch: DbBatch) {
        if batch.kind == BatchKind::Rollback {
            self.has_transaction.store(false, Ordering::Release);
        }
        let _ = self.jobs.send(Job::Run { batch: Arc::new(batch), cancellation: Arc::default(), reply: None });
    }

    /// Whether the connection is lost with a transaction that nobody has
    /// rolled back yet.
    pub(crate) fn has_lost_transaction(&self) -> bool {
        !self.is_open() && self.has_transaction.load(Ordering::Acquire)
    }

    /// Rolls back what isn't committed. Returns false if the task has ended.
    pub(crate) fn park(&self) -> bool {
        self.is_open() && self.jobs.send(Job::Park).is_ok()
    }

    /// Returns false if the task has ended.
    pub(crate) fn unpark(&self) -> bool {
        self.is_open() && self.jobs.send(Job::Unpark).is_ok()
    }
}

/// Why a batch doesn't go on.
enum Failure {
    /// The server or the driver refuses a statement. The connection is fine.
    Statement(Exception),
    /// The connection is lost.
    Connection(Exception),
}

impl From<Exception> for Failure {
    /// What the server sends can't be understood.
    fn from(error: Exception) -> Self {
        Self::Connection(error)
    }
}

/// The transaction of the connection.
#[derive(Clone, Copy, PartialEq)]
enum State {
    /// There is none.
    Ended,
    /// `BEGIN` is sent with the next statement, which saves a round trip.
    Starting(TransactionId),
    /// It is active, or has failed and waits for `ROLLBACK`.
    Active(Option<TransactionId>),
}

#[derive(Clone, Copy, PartialEq)]
enum Reason {
    Canceled,
    Timeout,
}

/// What can interrupt the batch that runs.
struct Watch<'a> {
    cancellation: &'a Cancellation,
    can_cancel: bool,
    timeout: Duration,
    /// For the statement that runs. After an interruption, until when the
    /// server must have reacted.
    deadline: Option<Instant>,
    interrupted: Option<Reason>,
    /// Whether it was canceled before the last wait. The answer may have been
    /// on the way then, but not any more.
    was_canceled: bool,
    /// Asks the server to stop.
    request: Option<JoinHandle<()>>,
}

impl Watch<'_> {
    fn restart(&mut self) {
        if self.interrupted.is_none() {
            self.deadline = (!self.timeout.is_zero()).then(|| Instant::now() + self.timeout);
        }
    }

    /// The error for a statement that ended with `error`.
    fn explain(&self, error: Exception) -> Exception {
        match self.interrupted {
            Some(Reason::Canceled) => Exception::operation_canceled().with_inner(error),
            Some(Reason::Timeout) => timeout_exception(),
            None => error,
        }
    }
}

/// The types that the server found out for a statement.
#[derive(Default)]
struct Description {
    parameters: Vec<Oid>,
    columns: Vec<Oid>,
    /// Of the columns, if the command finds them by name.
    names: Option<Vec<String>>,
}

/// Where the values of a command are in a row.
enum Columns {
    /// In their order.
    All,
    /// At these positions.
    At(Vec<usize>),
    /// Nobody wants the rows.
    Ignored,
}

/// A statement that the server keeps, or may keep soon.
struct Prepared {
    uses: u32,
    last_used: u64,
    statement: Option<(String, Arc<Description>)>,
}

/// An answer of the server that is expected.
enum Expected {
    /// `Bind` and `Execute` of a statement such as `BEGIN`.
    Complete,
    /// `Parse` and `Describe`. The statement is kept if it has a name.
    Describe { name: Option<String>, command: usize },
    /// The description is already known.
    Known(Arc<Description>),
    /// `Bind` and `Execute` of the command.
    Execute { command: usize, columns: Columns },
    /// `Close` of the prepared statement with this name.
    Close(String),
}

struct Task {
    id: u64,
    connector: Connector,
    target: Arc<Target>,
    pool: std::sync::Weak<Pool>,
    status: Arc<Status>,
    state: State,
    /// The types of the parameters of statements that have a `DateTime`, or
    /// `UNSPECIFIED` for those that weren't one.
    types: HashMap<Arc<str>, Arc<[Oid]>>,
    prepared: HashMap<Arc<str>, Prepared>,
    prepared_names: u64,
    /// The names of the savepoints, as in the statements.
    savepoints: Vec<String>,
    /// Prepared statements to close with the next batch.
    stale: Vec<String>,
    clock: u64,
    /// Whether SQL of the application has run, which can have changed the
    /// settings of the session.
    needs_reset: bool,
}

/// `GenerateResetMessage`: `DISCARD ALL`, but the prepared statements stay.
const RESET: [&str; 7] = [
    "SET SESSION AUTHORIZATION DEFAULT",
    "RESET ALL",
    "CLOSE ALL",
    "UNLISTEN *",
    "SELECT pg_advisory_unlock_all()",
    "DISCARD SEQUENCES",
    "DISCARD TEMP",
];

impl Task {
    async fn run(mut self, mut jobs: mpsc::UnboundedReceiver<Job>) {
        let idle_lifetime = match self.target.settings.connection_idle_lifetime {
            0 => None,
            seconds => Some(Duration::from_secs(seconds.into())),
        };
        let mut idle_since = None;
        loop {
            let idle_end = idle_lifetime.and_then(|lifetime| Some(idle_since? + lifetime));
            let job = tokio::select! {
                biased;
                job = jobs.recv() => match job {
                    Some(job) => job,
                    None => return self.connector.close().await,
                },
                error = watch_idle(&mut self.connector, &self.target) => {
                    let _ = self.status.broken.set(error);
                    return;
                }
                () = sleep_until(idle_end) => {
                    // If the pool keeps it, or it isn't there any more, ask
                    // again later.
                    if let Some(pool) = self.pool.upgrade() {
                        pool.remove_idle(self.id);
                    }
                    idle_since = Some(Instant::now());
                    continue;
                }
            };
            match job {
                // Cleaning up after a save that was dropped when it had already
                // released its savepoint. An error would end the transaction.
                Job::Run { batch, reply: None, .. }
                    if Savepoint::of(&batch).is_some_and(|s| s.is_missing(&self.savepoints)) => {}
                Job::Run { batch, cancellation, reply } => {
                    let result = self.run_batch(&batch, &cancellation, None).await;
                    if let Some(reply) = reply {
                        let _ = reply.send(result);
                    }
                }
                Job::Read { batch, cancellation, mut rows } => {
                    let result = self.run_batch(&batch, &cancellation, Some(&mut rows)).await;
                    rows.finish(result.error).await;
                }
                Job::Park => {
                    idle_since = Some(Instant::now());
                    if self.state != State::Ended {
                        self.rollback().await;
                    }
                    if std::mem::take(&mut self.needs_reset) && !self.status.is_broken() {
                        self.reset().await;
                    }
                }
                Job::Unpark => idle_since = None,
            }
            if self.status.is_broken() {
                return;
            }
        }
    }

    /// Takes back the settings, temporary tables, locks and so on of the
    /// application, before somebody else uses the connection.
    async fn reset(&mut self) {
        // They aren't worth being prepared.
        let command = |text: &&'static str| DbCommand { masked_text: Some((*text).into()), ..DbCommand::new(*text) };
        let batch = DbBatch {
            commands: RESET.iter().map(command).collect(),
            kind: BatchKind::Update,
            transaction: None,
            timeout: self.command_timeout(),
        };
        if let Some(error) = self.run_batch(&batch, &Cancellation::default(), None).await.error {
            // Then nobody can use it.
            let _ = self.status.broken.set(error);
        }
    }

    fn command_timeout(&self) -> Duration {
        Duration::from_secs(self.target.settings.command_timeout.into())
    }

    async fn rollback(&mut self) {
        let batch = DbBatch {
            commands: vec![DbCommand::new("ROLLBACK;")],
            kind: BatchKind::Rollback,
            transaction: match self.state {
                State::Starting(id) | State::Active(Some(id)) => Some(id),
                _ => None,
            },
            timeout: self.command_timeout(),
        };
        self.run_batch(&batch, &Cancellation::default(), None).await;
    }

    /// Runs a batch. The rows are in the result, unless there is a `sender` for
    /// them.
    async fn run_batch(
        &mut self,
        batch: &DbBatch,
        cancellation: &Cancellation,
        sender: Option<&mut RowSender>,
    ) -> DbBatchResult {
        let [command] = &batch.commands[..] else { return self.run_statements(batch, cancellation, sender).await };
        if !command.is_raw {
            return self.run_statements(batch, cancellation, sender).await;
        }
        self.needs_reset = true;
        let commands = match raw_sql::split(command) {
            Ok(Some(commands)) => commands,
            Ok(None) => return self.run_statements(batch, cancellation, sender).await,
            Err(error) => return DbBatchResult::failed(error),
        };
        let script = DbBatch { commands, ..batch.clone() };
        let DbBatchResult { results, error } = self.run_statements(&script, cancellation, sender).await;
        if error.is_some() {
            return DbBatchResult { results: Vec::new(), error };
        }
        let mut result = DbResult::default();
        for mut part in results {
            // Only one has rows.
            result.rows.append(&mut part.rows);
            result.rows_affected += part.rows_affected;
            result.elapsed += part.elapsed;
        }
        DbBatchResult { results: vec![result], error: None }
    }

    /// `batch` has one command, or several without raw SQL, or the statements
    /// of one raw command.
    async fn run_statements(
        &mut self,
        batch: &DbBatch,
        cancellation: &Cancellation,
        mut sender: Option<&mut RowSender>,
    ) -> DbBatchResult {
        let id = match self.state {
            State::Ended => None,
            State::Starting(id) => Some(id),
            State::Active(id) => id,
        };
        if batch.kind == BatchKind::BeginTransaction {
            if self.state != State::Ended {
                return DbBatchResult::failed(Exception::invalid_operation(
                    "A transaction is already in progress; nested/concurrent transactions aren't supported.",
                ));
            }
        } else if batch.transaction.is_some() && (self.state == State::Ended || batch.transaction != id) {
            return match batch.kind {
                BatchKind::Rollback => DbBatchResult::default(),
                _ => DbBatchResult::failed(transaction_completed()),
            };
        } else if batch.transaction.is_none() && self.state != State::Ended && batch.kind != BatchKind::Rollback {
            // Of another context, which can roll it back.
            return DbBatchResult::failed(Exception::invalid_operation(
                "Execute requires the command to have a transaction object when the connection assigned to the command \
                 is in a pending local transaction. The Transaction property of the command has not been initialized.",
            ));
        }
        let savepoint = Savepoint::of(batch);
        let can_refuse = batch.kind != BatchKind::Rollback && savepoint.is_none();
        // A canceled statement would end the transaction, and this one takes no
        // time.
        let can_cancel = can_refuse && !batch.commands.iter().any(|c| &*c.text == COMMIT);
        if can_refuse && cancellation.is_canceled() {
            return DbBatchResult::failed(Exception::operation_canceled());
        }
        if batch.commands.is_empty() {
            return DbBatchResult::default();
        }
        if let ([command], Some(id)) = (&batch.commands[..], batch.transaction) {
            let is_starting = matches!(self.state, State::Starting(_));
            let state = match batch.kind {
                BatchKind::BeginTransaction if &*command.text == BEGIN => Some(State::Starting(id)),
                BatchKind::Rollback if is_starting => Some(State::Ended),
                _ if is_starting && &*command.text == COMMIT => Some(State::Ended),
                _ => None,
            };
            if let Some(state) = state {
                self.state = state;
                return DbBatchResult { results: vec![DbResult::default()], error: None };
            }
        }

        let (mut result, has_stale_statement) =
            self.send_batch(batch, cancellation, can_cancel, sender.as_deref_mut()).await;
        let can_repeat = has_stale_statement && batch.kind == BatchKind::Query && self.state == State::Ended;
        if can_repeat && sender.as_deref_mut().is_none_or(RowSender::restart) {
            // Nothing has changed, so it can start again.
            (result, _) = self.send_batch(batch, cancellation, can_cancel, sender).await;
        }
        if self.state == State::Ended {
            self.savepoints.clear();
        } else if let (Some(savepoint), None) = (savepoint, &result.error) {
            savepoint.apply(&mut self.savepoints);
        }
        result
    }

    /// Runs a batch, and returns whether it failed because of a prepared
    /// statement that is out of date.
    async fn send_batch(
        &mut self,
        batch: &DbBatch,
        cancellation: &Cancellation,
        can_cancel: bool,
        sender: Option<&mut RowSender>,
    ) -> (DbBatchResult, bool) {
        let mut watch = Watch {
            cancellation,
            can_cancel,
            timeout: batch.timeout,
            deadline: None,
            interrupted: None,
            was_canceled: false,
            request: None,
        };
        watch.restart();
        let mut run = Run {
            batch,
            expected: VecDeque::new(),
            results: Vec::with_capacity(batch.commands.len()),
            description: Arc::default(),
            refused: None,
            started: Instant::now(),
            sender,
            has_rows: false,
        };
        let mut failure = self.run_commands(&mut run, &mut watch).await.err();
        if run.refused.is_some() && batch.commands.len() > 1 && self.state == State::Ended {
            // The server doesn't know that a script has failed, and would keep
            // what the statements before have done.
            if let Err(error) = self.execute_simple("ROLLBACK") {
                failure = Some(error);
            } else {
                run.expected.push_back(Expected::Complete);
            }
        }
        if !matches!(failure, Some(Failure::Connection(_))) {
            // The server leaves out everything between an error and this.
            frontend::sync(&mut self.connector.write);
            if failure.is_none() {
                failure = self.receive(&mut run, &mut watch).await.err();
            }
            match failure {
                Some(Failure::Connection(_)) => {}
                failure_of_statement => {
                    let ready = self.receive_ready(batch, &mut watch).await;
                    failure = ready.err().or(failure_of_statement);
                }
            }
        }
        // It must not stop the next statement.
        if let Some(request) = watch.request.take() {
            let limit = cancellation_timeout(&self.target).unwrap_or(Duration::from_secs(15));
            let aborted = request.abort_handle();
            tokio::select! {
                _ = request => {}
                () = tokio::time::sleep(limit) => {
                    aborted.abort();
                    if !matches!(failure, Some(Failure::Connection(_))) {
                        let _ = self.status.broken.set(timeout_exception());
                    }
                }
            }
        }
        // What the server has left out after an error is closed next time.
        self.stale.extend(run.expected.drain(..).filter_map(|expected| match expected {
            Expected::Close(name) => Some(name),
            _ => None,
        }));
        let mut has_stale_statement = false;
        let error = failure.map(|failure| match failure {
            Failure::Statement(error) => {
                has_stale_statement = self.forget_prepared(&error);
                match error.sql_state() {
                    Some(PostgresErrorCodes::QUERY_CANCELED) => watch.explain(error),
                    _ => error,
                }
            }
            Failure::Connection(error) => {
                let _ = self.status.broken.set(error.clone());
                watch.explain(error)
            }
        });
        (DbBatchResult { results: run.results, error }, has_stale_statement)
    }

    /// After an error that a prepared statement can cause: others can have
    /// changed the table, or a pooler has given us another connection. All of
    /// them are prepared again.
    fn forget_prepared(&mut self, error: &Exception) -> bool {
        let is_stale = matches!(
            error.sql_state(),
            Some(PostgresErrorCodes::FEATURE_NOT_SUPPORTED | PostgresErrorCodes::INVALID_SQL_STATEMENT_NAME)
        );
        let had_any = self.prepared.values().any(|prepared| prepared.statement.is_some());
        if is_stale && had_any {
            // Closed when the next batch is sent.
            for prepared in self.prepared.values_mut() {
                if let Some((name, _)) = prepared.statement.take() {
                    self.stale.push(name);
                }
            }
        }
        is_stale && had_any
    }

    /// Sends a statement without parameters and rows.
    fn execute_simple(&mut self, text: &str) -> std::result::Result<(), Failure> {
        let write = &mut self.connector.write;
        frontend::parse("", text, [], write).map_err(protocol_exception)?;
        frontend::bind("", "", [], [(); 0], |(), _| unreachable!(), [], write).map_err(bind_error)?;
        frontend::execute("", 0, write).map_err(protocol_exception)?;
        Ok(())
    }

    /// Sends the statements. Their answers may still be on the way when this
    /// returns.
    async fn run_commands(&mut self, run: &mut Run<'_>, watch: &mut Watch<'_>) -> std::result::Result<(), Failure> {
        for name in std::mem::take(&mut self.stale) {
            frontend::close(b'S', &name, &mut self.connector.write).map_err(protocol_exception)?;
            run.expected.push_back(Expected::Close(name));
        }
        if let State::Starting(_) = self.state {
            self.execute_simple(BEGIN)?;
            run.expected.push_back(Expected::Complete);
        }
        let commands = &run.batch.commands;
        let mut start = 0;
        while let Some(first) = commands.get(start) {
            // Statements with the same text are prepared once.
            let count = commands[start..].iter().take_while(|c| Arc::ptr_eq(&c.text, &first.text)).count();
            let (count, types) = merge_types(&commands[start..start + count]);
            self.run_group(run, watch, start..start + count, types).await?;
            if run.refused.is_some() {
                break;
            }
            start += count;
        }
        Ok(())
    }

    /// Runs statements with the same text. `types` are those of their
    /// parameters, as far as the values tell.
    async fn run_group(
        &mut self,
        run: &mut Run<'_>,
        watch: &mut Watch<'_>,
        range: Range<usize>,
        mut types: Vec<Option<Oid>>,
    ) -> std::result::Result<(), Failure> {
        let batch = run.batch;
        let commands = &batch.commands[range.clone()];
        let first = &commands[0];
        let is_repeatable = first.masked_text.is_none();
        let settings = self.target.settings.clone();
        let mut name = None;
        if settings.max_auto_prepare > 0 && is_repeatable {
            self.clock += 1;
            if self.prepared.len() >= MAX_REMEMBERED && !self.prepared.contains_key(&first.text) {
                self.prepared.retain(|_, prepared| prepared.statement.is_some());
            }
            let prepared =
                self.prepared.entry(first.text.clone()).or_insert(Prepared { uses: 0, last_used: 0, statement: None });
            prepared.uses = prepared.uses.saturating_add(commands.len() as u32);
            prepared.last_used = self.clock;
            match &prepared.statement {
                Some((name, description))
                    if fits_prepared(commands, &types, &description.parameters)
                        && (first.column_names.is_none() || description.names.is_some()) =>
                {
                    let (name, description) = (name.clone(), description.clone());
                    run.expected.push_back(Expected::Known(description.clone()));
                    return self.bind(run, range, &name, &description.parameters, &description);
                }
                // With other types than before, it isn't worth it.
                Some(_) => {}
                None if prepared.uses >= settings.auto_prepare_min_usages => {
                    self.prepared_names += 1;
                    name = Some(format!("_auto{}", self.prepared_names));
                }
                None => {}
            }
        }
        if name.is_some() && !self.make_room(run, settings.max_auto_prepare as usize)? {
            name = None;
        }
        let statement = name.clone().unwrap_or_default();

        // The type of a `DateTime` depends on the column. The server knows it.
        // It is asked again if the values don't fit, because the column can have
        // another type by now.
        let known = self.types.get(&first.text).filter(|_| types.contains(&None));
        if let Some(known) = known.filter(|known| fits(commands, &types, known)) {
            types.iter_mut().zip(known.iter()).for_each(|(t, known)| *t = t.or(Some(*known)));
        }
        // Where the columns are, which decides about their formats.
        let needs_names = first.column_names.is_some();
        let must_ask = types.contains(&None);
        let declared: Vec<_> = types.iter().map(|t| t.unwrap_or(oid::UNSPECIFIED)).collect();
        if !self.prepare(run, name, range.start, &declared) {
            return Ok(());
        }
        if !must_ask && !needs_names {
            // The names and the number of the columns don't matter.
            return self.bind(run, range, &statement, &declared, &Description::default());
        }
        frontend::flush(&mut self.connector.write);
        self.receive(run, watch).await?;
        let description = run.description.clone();
        if !must_ask {
            return self.bind(run, range, &statement, &declared, &description);
        }
        let resolved = &description.parameters;
        let mut targets = declared;
        let mut is_certain = resolved.len() == types.len();
        for (index, target) in targets.iter_mut().enumerate().filter(|(index, _)| types[*index].is_none()) {
            *target = match resolved.get(index) {
                Some(&(oid::TIMESTAMP | oid::TIMESTAMPTZ)) => resolved[index],
                _ => {
                    is_certain = false;
                    let values = commands.iter().filter_map(|c| c.parameters.get(index));
                    values.map(value::date_time_type).next().unwrap_or(oid::TIMESTAMPTZ)
                }
            };
        }
        if is_certain {
            if is_repeatable {
                if self.types.len() >= MAX_REMEMBERED {
                    self.types.clear();
                }
                // Those that are null now can be a `DateTime` later.
                let is_time = |t: &Oid| matches!(*t, oid::TIMESTAMP | oid::TIMESTAMPTZ);
                let known = resolved.iter().map(|t| if is_time(t) { *t } else { oid::UNSPECIFIED });
                self.types.insert(first.text.clone(), known.collect());
            }
            return self.bind(run, range, &statement, &targets, &description);
        }
        // Neither of the types, such as `date`: send what Npgsql does.
        if !self.prepare(run, None, range.start, &targets) {
            return Ok(());
        }
        if needs_names {
            frontend::flush(&mut self.connector.write);
            self.receive(run, watch).await?;
        }
        let description = run.description.clone();
        self.bind(run, range, "", &targets, &description)
    }

    /// Sends the text of a command. Returns false if that isn't possible.
    fn prepare(&mut self, run: &mut Run<'_>, name: Option<String>, command: usize, types: &[Oid]) -> bool {
        let write = &mut self.connector.write;
        let length = write.len();
        let statement = name.as_deref().unwrap_or_default();
        let text = &run.batch.commands[command].text;
        let sent = frontend::parse(statement, text, types.iter().copied(), write)
            .and_then(|()| frontend::describe(b'S', statement, write));
        if let Err(error) = sent {
            write.truncate(length);
            let error = Exception::argument("command_text", format!("The statement can't be sent: {error}"));
            run.refused = Some(Failure::Statement(error));
            return false;
        }
        run.expected.push_back(Expected::Describe { name, command });
        true
    }

    /// Closes prepared statements until there is room for one more. Returns
    /// false if this batch needs all of them.
    fn make_room(&mut self, run: &mut Run<'_>, max: usize) -> std::result::Result<bool, Failure> {
        let is_new = |e: &&Expected| matches!(e, Expected::Describe { name: Some(_), .. });
        let new = run.expected.iter().filter(is_new).count();
        while self.prepared.values().filter(|p| p.statement.is_some()).count() + new >= max {
            let candidates = self.prepared.values_mut().filter(|p| p.statement.is_some());
            let Some(oldest) = candidates.min_by_key(|p| p.last_used) else { return Ok(false) };
            oldest.uses = 0;
            if let Some((name, _)) = oldest.statement.take() {
                frontend::close(b'S', &name, &mut self.connector.write).map_err(protocol_exception)?;
                run.expected.push_back(Expected::Close(name));
            }
        }
        Ok(true)
    }

    /// Runs a statement with the parameters of each command. Its `description`
    /// isn't in `run` yet if the answers to earlier statements are still on
    /// their way.
    fn bind(
        &mut self,
        run: &mut Run<'_>,
        range: Range<usize>,
        statement: &str,
        targets: &[Oid],
        description: &Description,
    ) -> std::result::Result<(), Failure> {
        let write = &mut self.connector.write;
        for index in range {
            let command = &run.batch.commands[index];
            let length = write.len();
            let columns = match run.columns(index, description) {
                Ok(columns) => columns,
                Err(error) => {
                    run.refused = Some(Failure::Statement(error));
                    return Ok(());
                }
            };
            let formats: Vec<i16> = match &columns {
                Columns::All => command.columns.iter().map(|t| value::result_format(*t)).collect(),
                // As text, which is the default.
                Columns::Ignored => Vec::new(),
                Columns::At(positions) => {
                    let mut formats = vec![0; description.columns.len()];
                    for (position, db_type) in positions.iter().zip(command.columns.iter()) {
                        formats[*position] = value::result_format(*db_type);
                    }
                    formats
                }
            };
            let bound = frontend::bind(
                "",
                statement,
                command.parameters.iter().map(value::parameter_format),
                command.parameters.iter().enumerate(),
                |(position, value), buffer| {
                    let target = targets.get(position).copied().unwrap_or(oid::UNSPECIFIED);
                    value::write(value, target, buffer).map_err(Into::into)
                },
                formats,
                write,
            );
            if let Err(error) = bound {
                write.truncate(length);
                run.refused = Some(bind_error(error));
                return Ok(());
            }
            frontend::execute("", 0, write).map_err(protocol_exception)?;
            run.expected.push_back(Expected::Execute { command: index, columns });
        }
        Ok(())
    }

    /// Takes the answers that are expected.
    async fn receive(&mut self, run: &mut Run<'_>, watch: &mut Watch<'_>) -> std::result::Result<(), Failure> {
        while let Some(expected) = run.expected.pop_front() {
            match expected {
                Expected::Complete => {
                    self.expect_complete(watch).await?;
                    watch.restart();
                }
                Expected::Close(_) => match self.message(watch).await? {
                    Message::CloseComplete => {}
                    _ => return Err(unexpected("CloseComplete")),
                },
                Expected::Known(description) => run.description = description,
                Expected::Describe { name, command } => {
                    let has_names = run.batch.commands[command].column_names.is_some();
                    let description = Arc::new(self.receive_description(has_names, watch).await?);
                    if let Some(name) = name {
                        let text = &run.batch.commands[command].text;
                        match self.prepared.get_mut(text) {
                            Some(prepared) => {
                                let other = prepared.statement.replace((name, description.clone()));
                                self.stale.extend(other.map(|(name, _)| name));
                            }
                            None => self.stale.push(name),
                        }
                    }
                    run.description = description;
                }
                Expected::Execute { command, columns } => {
                    let result = self.receive_result(run, command, &columns, watch).await?;
                    run.results.push(result);
                    watch.restart();
                }
            }
        }
        // What the driver has refused comes after the statements before it.
        match run.refused.take() {
            Some(failure) => Err(failure),
            None => Ok(()),
        }
    }

    async fn expect_complete(&mut self, watch: &mut Watch<'_>) -> std::result::Result<(), Failure> {
        loop {
            match self.message(watch).await? {
                Message::ParseComplete | Message::BindComplete => {}
                Message::CommandComplete(_) => return Ok(()),
                _ => return Err(unexpected("CommandComplete")),
            }
        }
    }

    async fn receive_description(
        &mut self,
        has_names: bool,
        watch: &mut Watch<'_>,
    ) -> std::result::Result<Description, Failure> {
        let mut description = Description::default();
        loop {
            match self.message(watch).await? {
                Message::ParseComplete => {}
                Message::ParameterDescription(body) => {
                    description.parameters = body.parameters().collect().map_err(protocol_exception)?;
                }
                Message::RowDescription(body) => {
                    description.columns =
                        body.fields().map(|f| Ok(f.type_oid())).collect().map_err(protocol_exception)?;
                    if has_names {
                        let names = body.fields().map(|f| Ok(f.name().to_owned()));
                        description.names = Some(names.collect().map_err(protocol_exception)?);
                    }
                    return Ok(description);
                }
                Message::NoData => {
                    description.names = has_names.then(Vec::new);
                    return Ok(description);
                }
                _ => return Err(unexpected("RowDescription")),
            }
        }
    }

    async fn receive_result(
        &mut self,
        run: &mut Run<'_>,
        index: usize,
        columns: &Columns,
        watch: &mut Watch<'_>,
    ) -> std::result::Result<DbResult, Failure> {
        let command = &run.batch.commands[index];
        let mut result = DbResult::default();
        loop {
            let message = match &mut run.sender {
                None => self.message(watch).await?,
                Some(sender) => match self.buffered_message()? {
                    Some(message) => message,
                    None => {
                        sender.flush().await;
                        // The time that the reader needs doesn't count.
                        watch.restart();
                        self.wait(watch).await?;
                        continue;
                    }
                },
            };
            match message {
                Message::BindComplete => {}
                Message::DataRow(row) => {
                    if command.columns.is_empty() || matches!(columns, Columns::Ignored) {
                        continue;
                    }
                    let read = || match columns {
                        Columns::At(positions) => read_columns(&row, &run.description.columns, command, positions),
                        _ => read_row(&row, &run.description.columns, command),
                    };
                    match &mut run.sender {
                        None => result.rows.push(read()?),
                        Some(sender) if sender.is_closed() => {}
                        Some(sender) => sender.push(read()?).await,
                    }
                }
                Message::CommandComplete(body) => {
                    let tag = body.tag().map_err(protocol_exception)?;
                    if tag == "ROLLBACK" && &*command.text == COMMIT {
                        return Err(Failure::Statement(npgsql_exception(
                            "The transaction could not be committed, because one of its statements had failed. It has \
                             been rolled back.",
                        )));
                    }
                    result.rows_affected = rows_affected(tag);
                    break;
                }
                Message::EmptyQueryResponse => break,
                // The server waits for data, and doesn't look at what comes
                // after this statement.
                Message::CopyInResponse(_) => {
                    return Err(Failure::Connection(Exception::not_supported("COPY isn't supported.")));
                }
                Message::CopyOutResponse(_) | Message::CopyData(_) | Message::CopyDone => {}
                _ => return Err(unexpected("CommandComplete")),
            }
        }
        let now = Instant::now();
        result.elapsed = now - std::mem::replace(&mut run.started, now);
        Ok(result)
    }

    /// Waits for the answer to `Sync`, and notes what became of the
    /// transaction.
    async fn receive_ready(&mut self, batch: &DbBatch, watch: &mut Watch<'_>) -> std::result::Result<(), Failure> {
        loop {
            match self.message(watch).await {
                Ok(Message::ReadyForQuery(body)) => {
                    let id = match self.state {
                        State::Starting(id) => Some(id),
                        State::Active(id) => id,
                        State::Ended => batch.transaction,
                    };
                    self.state = if body.status() == IDLE { State::Ended } else { State::Active(id) };
                    return Ok(());
                }
                // The rest of a statement that has failed.
                Ok(_) => {}
                Err(Failure::Statement(error)) if is_fatal(&error) => return Err(Failure::Connection(error)),
                // Such as a deferred constraint, which is checked now.
                Err(Failure::Statement(error)) => {
                    Box::pin(self.receive_ready(batch, watch)).await?;
                    return Err(Failure::Statement(error));
                }
                Err(error) => return Err(error),
            }
        }
    }

    /// The next message that belongs to the batch.
    async fn message(&mut self, watch: &mut Watch<'_>) -> std::result::Result<Message, Failure> {
        loop {
            match self.buffered_message()? {
                Some(message) => return Ok(message),
                None => self.wait(watch).await?,
            }
        }
    }

    /// The next message, if it has already arrived.
    fn buffered_message(&mut self) -> std::result::Result<Option<Message>, Failure> {
        loop {
            match self.connector.parse()? {
                Some(Message::ErrorResponse(body)) => {
                    let error = postgres_exception(&body, self.target.settings.include_error_detail);
                    return Err(match is_fatal(&error) {
                        true => Failure::Connection(error),
                        false => Failure::Statement(error),
                    });
                }
                Some(Message::NoticeResponse(_) | Message::ParameterStatus(_) | Message::NotificationResponse(_)) => {}
                message => return Ok(message),
            }
        }
    }

    /// Waits for data, and interrupts the statement if it is canceled or
    /// takes too long.
    async fn wait(&mut self, watch: &mut Watch<'_>) -> std::result::Result<(), Failure> {
        let can_cancel = watch.can_cancel && watch.interrupted.is_none();
        let was_canceled = std::mem::replace(&mut watch.was_canceled, watch.cancellation.is_canceled());
        let reason = tokio::select! {
            biased;
            // Not after the data, which could always be there.
            () = std::future::ready(()), if can_cancel && was_canceled => Reason::Canceled,
            read = self.connector.fill() => return read.map_err(|e| Failure::Connection(stream_exception(&e))),
            () = watch.cancellation.canceled(), if can_cancel => Reason::Canceled,
            () = sleep_until(watch.deadline) => Reason::Timeout,
        };
        let timeout = cancellation_timeout(&self.target);
        if watch.interrupted.is_some() || timeout == Some(Duration::ZERO) {
            // The server doesn't react, or doesn't get the time to.
            watch.interrupted.get_or_insert(reason);
            return Err(Failure::Connection(timeout_exception()));
        }
        watch.interrupted = Some(reason);
        watch.deadline = timeout.map(|timeout| Instant::now() + timeout);
        if let Some(key) = self.connector.key {
            let (target, is_encrypted) = (self.target.clone(), self.connector.is_encrypted());
            watch.request = Some(tokio::spawn(async move {
                // If it fails, the deadline passes.
                let _ = target.cancel(key, is_encrypted).await;
            }));
        }
        Ok(())
    }
}

/// A statement that makes, keeps or undoes a savepoint, with its name. It runs
/// even if it is canceled: what comes after it to clean up needs the
/// savepoint.
#[derive(Clone, Copy)]
enum Savepoint<'a> {
    Create(&'a str),
    Release(&'a str),
    RollbackTo(&'a str),
}

impl<'a> Savepoint<'a> {
    fn of(batch: &'a DbBatch) -> Option<Self> {
        let [command] = &batch.commands[..] else { return None };
        let after = |keyword| command.text.strip_prefix(keyword);
        let release = || after("RELEASE SAVEPOINT ").map(Self::Release);
        let rollback = || after("ROLLBACK TO SAVEPOINT ").map(Self::RollbackTo);
        after("SAVEPOINT ").map(Self::Create).or_else(release).or_else(rollback)
    }

    /// Whether it needs a savepoint that isn't there.
    fn is_missing(self, savepoints: &[String]) -> bool {
        match self {
            Self::Create(_) => false,
            Self::Release(name) | Self::RollbackTo(name) => !savepoints.iter().any(|s| s == name),
        }
    }

    /// Notes that it was successful.
    fn apply(self, savepoints: &mut Vec<String>) {
        let position = |name: &str| savepoints.iter().rposition(|s| s == name).unwrap_or(savepoints.len());
        match self {
            Self::Create(name) => savepoints.push(name.to_owned()),
            // Those that were made after it are gone too.
            Self::Release(name) => savepoints.truncate(position(name)),
            Self::RollbackTo(name) => savepoints.truncate(position(name) + 1),
        }
    }
}

/// The batch that runs.
struct Run<'a> {
    batch: &'a DbBatch,
    expected: VecDeque<Expected>,
    results: Vec<DbResult>,
    /// Of the statement whose rows come next.
    description: Arc<Description>,
    /// Why the driver doesn't send the next statement.
    refused: Option<Failure>,
    started: Instant,
    sender: Option<&'a mut RowSender>,
    /// Whether a statement of a script has returned the rows of the command.
    has_rows: bool,
}

impl Run<'_> {
    /// Which columns of the statement that comes next are read. The first
    /// statement of a script that returns rows decides about those of the
    /// command, as the first result of a `DbDataReader`.
    fn columns(&mut self, command: usize, description: &Description) -> Result<Columns> {
        let commands = &self.batch.commands;
        let Some(names) = &commands[command].column_names else { return Ok(Columns::All) };
        let actual = description.names.as_deref().unwrap_or_default();
        let is_last = command + 1 == commands.len();
        if self.has_rows || actual.is_empty() && !is_last {
            return Ok(Columns::Ignored);
        }
        self.has_rows = true;
        column_ordinals(names, actual).map(Columns::At)
    }
}

/// How long the server has to stop a statement: `None` for no limit, and zero
/// if it isn't asked.
fn cancellation_timeout(target: &Target) -> Option<Duration> {
    match target.settings.cancellation_timeout {
        0 => None,
        timeout => Some(Duration::from_millis(timeout.max(0).unsigned_abs().into())),
    }
}

/// Never ends without a deadline.
async fn sleep_until(deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline.into()).await,
        None => std::future::pending().await,
    }
}

/// Reads what the server sends between batches. Ends when the connection does.
async fn watch_idle(connector: &mut Connector, target: &Target) -> Exception {
    loop {
        match connector.parse() {
            Ok(Some(Message::ErrorResponse(body))) => {
                return postgres_exception(&body, target.settings.include_error_detail);
            }
            Ok(Some(_)) => {}
            Ok(None) => {
                if let Err(error) = connector.fill().await {
                    return stream_exception(&error);
                }
            }
            Err(error) => return error,
        }
    }
}

fn unexpected(expected: &str) -> Failure {
    Failure::Connection(protocol_exception(format!("something else than {expected}")))
}

fn bind_error(error: BindError) -> Failure {
    Failure::Statement(match error {
        BindError::Conversion(error) => match error.downcast::<Exception>() {
            Ok(error) => *error,
            Err(error) => npgsql_exception(error.to_string()),
        },
        BindError::Serialization(error) => npgsql_exception(error.to_string()),
    })
}

/// The types of the parameters of statements with the same text: one that is
/// null in one of them can have a value in another. `None` stands for a
/// `DateTime`. Returns for how many of the statements they are right.
fn merge_types(commands: &[DbCommand]) -> (usize, Vec<Option<Oid>>) {
    // The type and whether it is that of a value.
    let mut merged = vec![(Some(oid::UNSPECIFIED), false); commands[0].parameters.len()];
    let mut count = 0;
    for command in commands {
        let fits = command.parameters.len() == merged.len()
            && merged.iter().zip(&command.parameters).all(|((merged, is_known), value)| {
                !is_known || value.is_null() || *merged == value::parameter_type(value)
            });
        if !fits {
            break;
        }
        for (merged, value) in merged.iter_mut().zip(&command.parameters) {
            if !value.is_null() {
                *merged = (value::parameter_type(value), true);
            }
        }
        count += 1;
    }
    (count, merged.into_iter().map(|(merged, _)| merged).collect())
}

/// Whether every `DateTime` of the commands can be sent as the type that is
/// known for it.
fn fits(commands: &[DbCommand], types: &[Option<Oid>], known: &[Oid]) -> bool {
    let is_time = |t: Oid| matches!(t, oid::TIMESTAMP | oid::TIMESTAMPTZ);
    types.len() == known.len()
        && types.iter().zip(known).enumerate().filter(|(_, (t, _))| t.is_none()).all(|(index, (_, known))| {
            is_time(*known)
                && commands.iter().all(|c| c.parameters.get(index).is_none_or(|v| value::can_be_written_as(v, *known)))
        })
}

/// Whether a prepared statement can take the parameters of the commands.
fn fits_prepared(commands: &[DbCommand], types: &[Option<Oid>], prepared: &[Oid]) -> bool {
    fits(commands, types, prepared)
        && types.iter().zip(prepared).all(|(t, prepared)| match t {
            // As text, which works for every type.
            Some(oid::UNSPECIFIED) | None => true,
            Some(t) => t == prepared,
        })
}

fn read_row(row: &DataRowBody, types: &[Oid], command: &DbCommand) -> Result<Vec<DbValue>> {
    let mut values = Vec::with_capacity(command.columns.len());
    let mut ranges = row.ranges();
    for (index, db_type) in command.columns.iter().enumerate() {
        let range = ranges.next().map_err(protocol_exception)?;
        let (Some(range), Some(oid)) = (range, types.get(index)) else {
            return Err(protocol_exception("a row with too few columns"));
        };
        values.push(match range {
            Some(range) => value::read(*oid, &row.buffer()[range], *db_type),
            None => DbValue::Null,
        });
    }
    Ok(values)
}

/// Like [`read_row`], for columns at other positions.
fn read_columns(row: &DataRowBody, types: &[Oid], command: &DbCommand, positions: &[usize]) -> Result<Vec<DbValue>> {
    let ranges: Vec<_> = row.ranges().collect().map_err(protocol_exception)?;
    let values = positions.iter().zip(command.columns.iter()).map(|(position, db_type)| {
        let (Some(range), Some(oid)) = (ranges.get(*position), types.get(*position)) else {
            return Err(protocol_exception("a row with too few columns"));
        };
        Ok(match range {
            Some(range) => value::read(*oid, &row.buffer()[range.clone()], *db_type),
            None => DbValue::Null,
        })
    });
    values.collect()
}

/// The number in a tag such as `INSERT 0 1`, for statements that change rows.
fn rows_affected(tag: &str) -> usize {
    match tag.split_once(' ') {
        Some(("INSERT" | "UPDATE" | "DELETE" | "MERGE", rest)) => {
            rest.rsplit(' ').next().and_then(|count| count.parse().ok()).unwrap_or(0)
        }
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command(parameters: Vec<DbValue>) -> DbCommand {
        DbCommand { parameters, ..DbCommand::new("SELECT") }
    }

    #[test]
    fn a_null_takes_the_type_of_the_other_statements() {
        let commands = [
            command(vec![DbValue::Null, DbValue::Int32(1)]),
            command(vec![DbValue::Int64(1), DbValue::Null]),
            command(vec![DbValue::Int64(2), DbValue::Int32(2)]),
            command(vec![DbValue::String("a".into()), DbValue::Int32(2)]),
        ];
        assert_eq!(merge_types(&commands), (3, vec![Some(oid::INT8), Some(oid::INT4)]));
        assert_eq!(merge_types(&commands[3..]), (1, vec![Some(oid::UNSPECIFIED), Some(oid::INT4)]));
    }

    #[test]
    fn counts_changed_rows() {
        let expected = [("INSERT 0 3", 3), ("UPDATE 2", 2), ("DELETE 1", 1), ("MERGE 4", 4)];
        for (tag, count) in expected.into_iter().chain([("SELECT 5", 0), ("BEGIN", 0), ("CREATE TABLE", 0)]) {
            assert_eq!(rows_affected(tag), count, "{tag}");
        }
    }
}
