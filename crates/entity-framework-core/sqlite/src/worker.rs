//! The thread that a connection lives on.
//!
//! SQLite blocks while it reads the disk and while it waits for a lock, which
//! would stop other tasks of the async runtime. So every connection has a
//! thread of its own and gets its work over a channel. That also keeps the
//! order of the statements when a future is dropped.

use std::borrow::Cow;
use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread;
use std::time::{Duration, Instant};

use rusqlite::config::DbConfig;
use rusqlite::fallible_iterator::FallibleIterator;
use rusqlite::{Batch, CachedStatement, Connection, OpenFlags, Statement, ffi};
use rustnet_entity_framework_core::DbValue;
use rustnet_entity_framework_core_relational::storage::{
    BatchKind, DbBatch, DbBatchResult, DbCommand, DbResult, TransactionId, column_ordinals,
};
use rustnet_entity_framework_core_relational::transaction_completed;
use rustnet_system::{Exception, Result};
use tokio::sync::{mpsc, oneshot};

use crate::connection_string::{SqliteCacheMode, SqliteConnectionStringBuilder, SqliteOpenMode};
use crate::exception::{extended_code, sqlite_exception, without_sql};
use crate::pool::{self, Status};
use crate::raw_sql::{changes_connection, is_script};
use crate::reader::{self, Message, RowSender};
use crate::value::{Parameter, read, to_parameter};

/// Statements that stay compiled, for each connection.
const STATEMENT_CACHE_CAPACITY: usize = 64;

/// How often a running statement looks for cancellation, in instructions of
/// SQLite's virtual machine.
const PROGRESS_INTERVAL: i32 = 1000;

/// Tells a batch to stop.
#[derive(Default)]
pub(crate) struct Cancellation(AtomicBool);

impl Cancellation {
    pub(crate) fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub(crate) fn is_canceled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// Cancels a batch when the future or the reader that waits for it is dropped.
pub(crate) struct CancelOnDrop(pub(crate) Arc<Cancellation>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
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

/// A connection that is open. When this is dropped, it is closed after the
/// jobs that are waiting.
pub(crate) struct Worker {
    jobs: Sender<Job>,
    status: Arc<Status>,
    has_reader: AtomicBool,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.status.set_closing();
    }
}

impl Worker {
    pub(crate) async fn open(settings: Arc<SqliteConnectionStringBuilder>) -> Result<Self> {
        let (jobs, receiver) = channel();
        let (reply, opened) = oneshot::channel();
        let (status, registration) = pool::register(settings.clone());
        let worker = Self { jobs, status: status.clone(), has_reader: AtomicBool::new(false) };
        thread::Builder::new()
            .name("sqlite".to_owned())
            .spawn(move || {
                // Dropped last, when the connection is closed.
                let _registration = registration;
                match open(&settings) {
                    Ok(connection) => {
                        status.set_file(connection.path().unwrap_or_default());
                        // An error means that nobody waits for the connection.
                        if reply.send(Ok(())).is_ok() {
                            run(connection, &receiver, &status);
                        }
                    }
                    Err(error) => drop(reply.send(Err(error))),
                }
            })
            .map_err(|e| Exception::invalid_operation(format!("Can't start a thread for the connection: {e}")))?;
        opened.await.map_err(|_| connection_lost())??;
        Ok(worker)
    }

    pub(crate) fn status(&self) -> &Arc<Status> {
        &self.status
    }

    pub(crate) async fn execute(&self, batch: Arc<DbBatch>, cancellation: Arc<Cancellation>) -> DbBatchResult {
        let (reply, result) = oneshot::channel();
        // If the thread is gone, so is `reply`, and `result` fails.
        let _ = self.jobs.send(Job::Run { batch, cancellation, reply: Some(reply) });
        result.await.unwrap_or_else(|_| DbBatchResult::failed(connection_lost()))
    }

    /// Whether a [`ReaderGuard`](crate::reader::ReaderGuard) exists.
    pub(crate) fn has_reader(&self) -> &AtomicBool {
        &self.has_reader
    }

    pub(crate) fn read(&self, batch: Arc<DbBatch>, cancellation: Arc<Cancellation>) -> mpsc::Receiver<Message> {
        let (messages, receiver) = mpsc::channel(reader::CAPACITY);
        // If the thread is gone, so is the sender, which the reader notices.
        let _ = self.jobs.send(Job::Read { batch, cancellation, rows: RowSender::new(messages) });
        receiver
    }

    pub(crate) fn post(&self, batch: DbBatch) {
        let _ = self.jobs.send(Job::Run { batch: Arc::new(batch), cancellation: Arc::default(), reply: None });
    }

    /// Returns false if the thread has ended.
    pub(crate) fn park(&self) -> bool {
        self.jobs.send(Job::Park).is_ok()
    }

    /// Returns false if the thread has ended.
    pub(crate) fn unpark(&self) -> bool {
        self.jobs.send(Job::Unpark).is_ok()
    }
}

pub(crate) fn connection_lost() -> Exception {
    Exception::invalid_operation("The thread of the SQLite connection has ended.")
}

/// What the callbacks of SQLite need to know about the running statement.
struct Current {
    cancellation: Arc<Cancellation>,
    can_interrupt: bool,
    deadline: Option<Instant>,
}

thread_local! {
    static CURRENT: RefCell<Option<Current>> = const { RefCell::new(None) };
}

fn current<T>(get: impl FnOnce(&Current) -> T) -> Option<T> {
    CURRENT.with_borrow(|current| current.as_ref().map(get))
}

fn is_canceled() -> bool {
    current(|c| c.cancellation.is_canceled()).unwrap_or(false)
}

/// Waits a little for a lock, or returns false to give up.
fn wait_for_lock(attempt: i32) -> bool {
    // The delays of SQLite's own handler.
    const DELAYS: [u64; 12] = [1, 2, 5, 10, 15, 20, 25, 25, 25, 50, 50, 100];
    let delay = DELAYS[usize::try_from(attempt).unwrap_or(0).min(DELAYS.len() - 1)];
    let mut delay = Duration::from_millis(delay);
    if is_canceled() {
        return false;
    }
    if let Some(deadline) = current(|c| c.deadline).flatten() {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return false;
        }
        delay = delay.min(left);
    }
    thread::sleep(delay);
    // Again, so that a save that was dropped meanwhile isn't written.
    !is_canceled()
}

fn open(settings: &SqliteConnectionStringBuilder) -> Result<Connection> {
    // The connection never leaves its thread.
    let mut flags = OpenFlags::SQLITE_OPEN_NO_MUTEX;
    flags |= match settings.mode {
        SqliteOpenMode::ReadWriteCreate => OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
        SqliteOpenMode::ReadWrite => OpenFlags::SQLITE_OPEN_READ_WRITE,
        SqliteOpenMode::ReadOnly => OpenFlags::SQLITE_OPEN_READ_ONLY,
        SqliteOpenMode::Memory => {
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE | OpenFlags::SQLITE_OPEN_MEMORY
        }
    };
    flags |= match settings.cache {
        SqliteCacheMode::Default => OpenFlags::empty(),
        SqliteCacheMode::Private => OpenFlags::SQLITE_OPEN_PRIVATE_CACHE,
        SqliteCacheMode::Shared => OpenFlags::SQLITE_OPEN_SHARED_CACHE,
    };
    let mut data_source = Cow::Borrowed(settings.data_source.as_str());
    if data_source.get(..5).is_some_and(|s| s.eq_ignore_ascii_case("file:")) {
        flags |= OpenFlags::SQLITE_OPEN_URI;
    } else if settings.mode == SqliteOpenMode::Memory {
        // Only databases in memory that have a URI can be shared.
        flags |= OpenFlags::SQLITE_OPEN_URI;
        let name = data_source.replace('%', "%25").replace('?', "%3F").replace('#', "%23");
        data_source = Cow::Owned(format!("file:{name}"));
    }
    let connection = match &settings.vfs {
        Some(vfs) => Connection::open_with_flags_and_vfs(&*data_source, flags, vfs.as_str()),
        None => Connection::open_with_flags(&*data_source, flags),
    }
    .map_err(sqlite_exception)?;
    let configure = || {
        connection.busy_handler(Some(wait_for_lock))?;
        connection.progress_handler(
            PROGRESS_INTERVAL,
            Some(|| current(|c| c.can_interrupt && c.cancellation.is_canceled()).unwrap_or(false)),
        )?;
        // The last chance to keep a canceled save from being written: another
        // connection can release its lock after `wait_for_lock` has looked.
        connection.commit_hook(Some(is_canceled))?;
        // SQLite would read `"name"` as the text 'name' if there is no such
        // column, and return that for a table that lacks it.
        connection.set_db_config(DbConfig::SQLITE_DBCONFIG_DQS_DML, false)?;
        connection.set_prepared_statement_cache_capacity(STATEMENT_CACHE_CAPACITY);
        let foreign_keys = settings.foreign_keys.unwrap_or(true);
        connection.execute_batch(&format!("PRAGMA foreign_keys = {};", i32::from(foreign_keys)))?;
        if settings.recursive_triggers {
            connection.execute_batch("PRAGMA recursive_triggers = 1;")?;
        }
        Ok(())
    };
    configure().map_err(sqlite_exception)?;
    Ok(connection)
}

fn run(connection: Connection, jobs: &Receiver<Job>, status: &Status) {
    let mut transaction = None;
    let mut is_parked = false;
    loop {
        let job = if is_parked {
            match jobs.recv_timeout(pool::IDLE_TIMEOUT) {
                Ok(job) => job,
                // Nobody has used the connection for a while. If it isn't in
                // the pool, somebody has just taken it.
                Err(RecvTimeoutError::Timeout) => {
                    pool::remove_idle(status);
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => return,
            }
        } else {
            let Ok(job) = jobs.recv() else { return };
            job
        };
        match job {
            Job::Run { batch, cancellation, reply } => {
                let result = run_batch(&connection, status, &mut transaction, &batch, cancellation, None);
                if let Some(reply) = reply {
                    let _ = reply.send(result);
                }
            }
            Job::Read { batch, cancellation, mut rows } => {
                let sender = Some(&mut rows);
                let result = run_batch(&connection, status, &mut transaction, &batch, cancellation, sender);
                rows.finish(result.error);
            }
            Job::Park => {
                is_parked = true;
                if !connection.is_autocommit() {
                    let _ = connection.execute_batch("ROLLBACK;");
                }
                transaction = None;
            }
            Job::Unpark => is_parked = false,
        }
    }
}

/// Runs a batch. The rows are in the result, unless there is a `sender` for
/// them.
fn run_batch(
    connection: &Connection,
    status: &Status,
    transaction: &mut Option<TransactionId>,
    batch: &DbBatch,
    cancellation: Arc<Cancellation>,
    mut sender: Option<&mut RowSender>,
) -> DbBatchResult {
    let is_in_transaction = !connection.is_autocommit();
    if batch.kind == BatchKind::BeginTransaction {
        if is_in_transaction {
            return DbBatchResult::failed(Exception::invalid_operation(
                "SqliteConnection does not support nested transactions.",
            ));
        }
    } else if batch.transaction.is_some() && !(is_in_transaction && batch.transaction == *transaction) {
        return match batch.kind {
            BatchKind::Rollback => DbBatchResult::default(),
            _ => DbBatchResult::failed(transaction_completed()),
        };
    } else if batch.transaction.is_none() && is_in_transaction {
        // Of another context, which can roll it back. Reading fails too, as
        // in .NET: it would see what may never be committed.
        return DbBatchResult::failed(Exception::invalid_operation(
            "Execute requires the command to have a transaction object when the connection assigned to the command is \
             in a pending local transaction. The Transaction property of the command has not been initialized.",
        ));
    }

    let mut result = DbBatchResult { results: Vec::with_capacity(batch.commands.len()), error: None };
    let mut statement = None;
    for command in &batch.commands {
        let start = Instant::now();
        CURRENT.set(Some(Current {
            cancellation: cancellation.clone(),
            can_interrupt: batch.kind == BatchKind::Query,
            deadline: (!batch.timeout.is_zero()).then(|| start + batch.timeout),
        }));
        if command.is_raw && changes_connection(&command.text) {
            status.retire();
        }
        let mut rows = match &mut sender {
            Some(sender) => RowSink::Send(sender),
            None => RowSink::Collect(Vec::new()),
        };
        match execute(connection, command, batch.kind, &mut statement, &mut rows) {
            Ok(rows_affected) => {
                let rows = if let RowSink::Collect(rows) = rows { rows } else { Vec::new() };
                result.results.push(DbResult { rows, rows_affected, elapsed: start.elapsed() });
            }
            Err(error) => {
                result.error = Some(error);
                break;
            }
        }
    }
    drop(statement);
    CURRENT.set(None);

    // Some errors end the transaction.
    if connection.is_autocommit() {
        *transaction = None;
    } else if batch.kind == BatchKind::BeginTransaction {
        *transaction = batch.transaction;
    }
    result
}

/// The statement that ran last, and its text.
type LastStatement<'a> = Option<(&'a Arc<str>, CachedStatement<'a>)>;

/// Where the rows of a statement go.
enum RowSink<'a> {
    /// Nobody wants them.
    Ignore,
    Collect(Vec<Vec<DbValue>>),
    Send(&'a mut RowSender),
}

impl RowSink<'_> {
    /// Forgets the rows, or returns false if somebody has seen them already.
    fn restart(&mut self) -> bool {
        match self {
            Self::Ignore => true,
            Self::Collect(rows) => {
                rows.clear();
                true
            }
            Self::Send(sender) => sender.restart(),
        }
    }

    /// Returns false if no more rows are wanted.
    fn push(&mut self, row: Vec<DbValue>) -> bool {
        match self {
            Self::Ignore => true,
            Self::Collect(rows) => {
                rows.push(row);
                true
            }
            Self::Send(sender) => sender.push(row),
        }
    }
}

/// Why a statement has failed.
enum Failure {
    Sqlite(rusqlite::Error),
    Other(Exception),
}

impl From<rusqlite::Error> for Failure {
    fn from(error: rusqlite::Error) -> Self {
        Self::Sqlite(error)
    }
}

/// Runs a command and returns how many rows it has changed.
fn execute<'a>(
    connection: &'a Connection,
    command: &'a DbCommand,
    kind: BatchKind,
    last: &mut LastStatement<'a>,
    rows: &mut RowSink<'_>,
) -> Result<usize> {
    let parameters = command.parameters.iter().map(to_parameter).collect::<Result<Vec<_>>>()?;
    if command.is_raw && is_script(&command.text) {
        // It can wait for a statement to return to the cache.
        *last = None;
        return execute_script(connection, command, kind, &parameters, rows);
    }
    retry(connection, command, rows, |rows| {
        let mut single_use;
        let statement: &mut Statement<'a> = if command.masked_text.is_some() {
            // Its text is long and won't come again.
            single_use = connection.prepare(&command.text)?;
            &mut single_use
        } else {
            if last.as_ref().is_none_or(|(text, _)| !Arc::ptr_eq(text, &command.text)) {
                // Return the last one to the cache first.
                *last = None;
                *last = Some((&command.text, connection.prepare_cached(&command.text)?));
            }
            &mut last.as_mut().expect("set above").1
        };
        if command.is_raw {
            let mut unused = vec![true; parameters.len()];
            mark_used(statement, &mut unused);
            check_unused(&unused).map_err(Failure::Other)?;
        }
        step(connection, statement, command, kind, &parameters, rows)
    })
}

/// Runs several statements. The first one that returns rows decides about
/// those of the command, as the first result of a `DbDataReader`.
fn execute_script(
    connection: &Connection,
    command: &DbCommand,
    kind: BatchKind,
    parameters: &[Parameter<'_>],
    rows: &mut RowSink<'_>,
) -> Result<usize> {
    let mut statements = Batch::new(connection, &command.text);
    let mut unused = vec![true; parameters.len()];
    let mut rows_affected = 0;
    let mut has_rows = false;
    // Each statement only once the one before has run, which it can depend on.
    while let Some(mut statement) = retry(connection, command, &mut RowSink::Ignore, |_| Ok(statements.next()?))? {
        let mut ignored = RowSink::Ignore;
        let returns_rows = statement.column_count() > 0 && !has_rows;
        has_rows |= returns_rows;
        let rows = if returns_rows { &mut *rows } else { &mut ignored };
        mark_used(&statement, &mut unused);
        rows_affected +=
            retry(connection, command, rows, |rows| step(connection, &mut statement, command, kind, parameters, rows))?;
    }
    if !has_rows {
        if let Some(names) = &command.column_names {
            column_ordinals(names, &[""; 0])?;
        }
    }
    check_unused(&unused)?;
    Ok(rows_affected)
}

/// Runs a statement again while the database is locked.
fn retry<'r, T>(
    connection: &Connection,
    command: &DbCommand,
    rows: &mut RowSink<'r>,
    mut run: impl FnMut(&mut RowSink<'r>) -> std::result::Result<T, Failure>,
) -> Result<T> {
    let mut attempt = 0;
    loop {
        if is_canceled() {
            return Err(Exception::operation_canceled());
        }
        let error = match run(rows) {
            Ok(result) => return Ok(result),
            Err(Failure::Sqlite(error)) => without_sql(error, &command.text),
            Err(Failure::Other(error)) => return Err(error),
        };
        let code = extended_code(&error);
        // SQLite doesn't call the busy handler for a lock in a shared cache,
        // nor when a statement such as `PRAGMA journal_mode` reads first and
        // writes later. The statement has done nothing, so it can start
        // again. Not in a transaction, where two would wait for each other.
        let is_worth_waiting = match code {
            Some(ffi::SQLITE_LOCKED_SHAREDCACHE) => true,
            Some(code) => code & 0xFF == ffi::SQLITE_BUSY && connection.is_autocommit(),
            None => false,
        };
        if is_worth_waiting && rows.restart() && wait_for_lock(attempt) {
            attempt += 1;
            continue;
        }
        let was_stopped = code.is_some_and(|c| {
            c == ffi::SQLITE_CONSTRAINT_COMMITHOOK
                || matches!(c & 0xFF, ffi::SQLITE_INTERRUPT | ffi::SQLITE_BUSY | ffi::SQLITE_LOCKED)
        });
        return Err(if was_stopped && is_canceled() {
            Exception::operation_canceled()
        } else {
            sqlite_exception(error)
        });
    }
}

fn step(
    connection: &Connection,
    statement: &mut Statement<'_>,
    command: &DbCommand,
    kind: BatchKind,
    parameters: &[Parameter<'_>],
    sink: &mut RowSink<'_>,
) -> std::result::Result<usize, Failure> {
    if command.is_raw {
        bind_by_name(statement, parameters)?;
        // An `INSERT` can return rows too.
        let can_interrupt = kind == BatchKind::Query && statement.readonly();
        CURRENT.with_borrow_mut(|current| current.iter_mut().for_each(|c| c.can_interrupt = can_interrupt));
    } else {
        for (index, parameter) in parameters.iter().enumerate() {
            statement.raw_bind_parameter(index + 1, parameter)?;
        }
    }
    let changes = connection.total_changes();
    let is_wanted = !command.columns.is_empty() && !matches!(sink, RowSink::Ignore);
    // Where the columns are, if that isn't their order.
    let mut ordinals = None;
    let ordinals_of = |statement: &Statement<'_>| {
        let names = command.column_names.as_ref().filter(|_| is_wanted);
        names.map(|names| column_ordinals(names, &statement.column_names())).transpose().map_err(Failure::Other)
    };
    if command.column_names.is_some() && is_wanted && !statement.readonly() {
        // Before it changes anything.
        if let Err(error) = ordinals_of(statement) {
            if !is_outdated(connection, statement, |statement| ordinals_of(statement).is_ok()) {
                return Err(error);
            }
        }
    }
    let mut is_first = true;
    let mut rows = statement.raw_query();
    while let Some(row) = rows.next()? {
        if !is_wanted {
            continue;
        }
        if is_first {
            // Not before the first step, which compiles the statement again if
            // the tables have changed.
            ordinals = ordinals_of(row.as_ref())?;
            is_first = false;
        }
        let ordinal = |i: usize| ordinals.as_ref().map_or(i, |ordinals: &Vec<usize>| ordinals[i]);
        let values = command.columns.iter().enumerate().map(|(i, t)| Ok(read(row.get_ref(ordinal(i))?, *t)));
        if !sink.push(values.collect::<rusqlite::Result<Vec<DbValue>>>()?) || is_canceled() {
            return Err(Failure::Other(Exception::operation_canceled()));
        }
    }
    drop(rows);
    if is_first {
        ordinals_of(statement)?;
    }
    // `changes` still has the number of an earlier statement if this one can't
    // change rows.
    let has_changed = connection.total_changes() != changes;
    Ok(if has_changed { usize::try_from(connection.changes()).unwrap_or(usize::MAX) } else { 0 })
}

/// Whether another connection has changed the tables since the statement was
/// compiled, and it is what `is_expected` wants once it is compiled again. That
/// happens in its first step.
fn is_outdated(
    connection: &Connection,
    statement: &Statement<'_>,
    is_expected: impl Fn(&Statement<'_>) -> bool,
) -> bool {
    // Reads the current tables.
    let _ = connection.query_row("SELECT 1 FROM sqlite_master LIMIT 1", [], |_| Ok(()));
    let again = statement.expanded_sql().and_then(|sql| connection.prepare(&sql).ok());
    again.is_some_and(|statement| is_expected(&statement))
}

/// The parameters in a statement: their index and name, and which of those of
/// the command it is.
fn used_parameters<'a>(statement: &'a Statement<'_>) -> impl Iterator<Item = (usize, &'a str, Option<usize>)> {
    (1..=statement.parameter_count()).map(|index| {
        let name = statement.parameter_name(index).unwrap_or("?");
        let number = name.strip_prefix("@p").and_then(|n| n.parse::<usize>().ok());
        // Not `@p01`.
        (index, name, number.filter(|n| name.len() == format!("@p{n}").len()))
    })
}

fn mark_used(statement: &Statement<'_>, unused: &mut [bool]) {
    for (_, _, number) in used_parameters(statement) {
        if let Some(unused) = number.and_then(|n| unused.get_mut(n)) {
            *unused = false;
        }
    }
}

/// A value that the SQL doesn't use is a mistake, such as `LIKE '%{0}%'`, which
/// would look for this text.
fn check_unused(unused: &[bool]) -> Result<()> {
    match unused.iter().position(|unused| *unused) {
        None => Ok(()),
        Some(number) => Err(Exception::invalid_operation(format!(
            "The SQL doesn't use the parameter '@p{number}'. In quotes, its placeholder is a part of the text: remove \
             them, because the value needs none.",
        ))),
    }
}

/// The application can use parameters in any order, and in several statements.
fn bind_by_name(statement: &mut Statement<'_>, parameters: &[Parameter<'_>]) -> std::result::Result<(), Failure> {
    let mut missing = Vec::new();
    let mut found = Vec::new();
    for (index, name, number) in used_parameters(statement) {
        match number.and_then(|n| parameters.get(n)) {
            Some(parameter) => found.push((index, parameter)),
            None => missing.push(name.to_owned()),
        }
    }
    for (index, parameter) in found {
        statement.raw_bind_parameter(index, parameter)?;
    }
    if missing.is_empty() {
        return Ok(());
    }
    // Resources.MissingParameters
    Err(Failure::Other(Exception::invalid_operation(format!(
        "Must add values for the following parameters: {}",
        missing.join(", ")
    ))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_save_that_is_canceled_after_it_got_the_lock_is_not_written() {
        let connection = open(&"Data Source=:memory:".parse().unwrap()).unwrap();
        connection.execute_batch("CREATE TABLE t (a);").unwrap();
        let insert = || connection.execute("INSERT INTO t VALUES (1);", []).map(|_| ());
        let count = || connection.query_row("SELECT COUNT(*) FROM t", [], |row| row.get::<_, i64>(0)).unwrap();
        let cancellation = Arc::new(Cancellation::default());
        CURRENT.set(Some(Current { cancellation: cancellation.clone(), can_interrupt: false, deadline: None }));
        insert().unwrap();
        cancellation.cancel();
        let error = insert().unwrap_err();
        assert_eq!(extended_code(&error), Some(ffi::SQLITE_CONSTRAINT_COMMITHOOK));
        assert_eq!(count(), 1);
        // The same for the end of a transaction.
        connection.execute_batch("BEGIN IMMEDIATE;").unwrap();
        insert().unwrap();
        assert!(connection.execute_batch("COMMIT;").is_err());
        assert!(connection.is_autocommit());
        CURRENT.set(None);
        assert_eq!(count(), 1);
        insert().unwrap();
        assert_eq!(count(), 2);
    }
}
