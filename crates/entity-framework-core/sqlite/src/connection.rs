//! `SqliteConnection`

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use parking_lot::Mutex;
use rustnet_entity_framework_core::storage::{DatabaseFuture, IRowReader};
use rustnet_entity_framework_core_relational::storage::{
    BatchKind, DbBatch, DbBatchResult, DbConnection, ExecuteFuture, failed_reader, open_reader,
};
use rustnet_system::{Exception, Result};
use rustnet_threading::CancellationToken;

use crate::connection_string::SqliteConnectionStringBuilder;
use crate::pool;
use crate::reader::{ReaderGuard, SqliteDataReader};
use crate::worker::{CancelOnDrop, Worker};

/// `SqliteConnection`: a connection to a SQLite database. Contexts create
/// their own; create one yourself to share it between contexts with
/// `use_sqlite_connection`, above all for tests with a database in memory:
///
/// ```
/// use rustnet_entity_framework_core::*;
/// use rustnet_entity_framework_core_sqlite::*;
///
/// # #[derive(Entity, Default)]
/// # struct Blog { blog_id: i32, url: String }
/// # #[derive(DbContext)]
/// # struct BloggingContext { context: DbContext, blogs: DbSet<Blog> }
/// # #[tokio::main(flavor = "current_thread")]
/// # async fn main() -> rustnet_system::Result<()> {
/// let connection = SqliteConnection::new("Data Source=:memory:")?;
/// connection.open_async().await?; // the database lives until the connection is closed
///
/// let options = DbContextOptionsBuilder::new().use_sqlite_connection(&connection).options();
/// BloggingContext::new(options.clone())?.database().ensure_created_async().await?;
///
/// let context = BloggingContext::new(options)?;
/// context.blogs.add(Blog { url: "https://a.example".into(), ..Default::default() })?;
/// assert_eq!(context.save_changes_async().await?, 1);
/// # Ok(()) }
/// ```
///
/// Clones refer to the same connection. It is closed when the last one is
/// dropped. A connection has one transaction at a time, so contexts that
/// share it must take turns: while one saves or has a transaction, operations
/// of the others fail.
#[derive(Clone)]
pub struct SqliteConnection {
    inner: Arc<Inner>,
}

struct Inner {
    settings: Arc<SqliteConnectionStringBuilder>,
    connection_string: String,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    worker: Option<Arc<Worker>>,
    /// Whether the application has opened the connection, and so closes it.
    is_opened: bool,
    /// How often contexts have opened it.
    users: usize,
}

impl State {
    fn close(&mut self) {
        // A batch that runs now holds a reference. Its connection isn't
        // pooled, but closed after it.
        if let Some(worker) = self.worker.take().and_then(Arc::into_inner) {
            pool::give_back(worker);
        }
    }
}

impl Drop for State {
    fn drop(&mut self) {
        self.close();
    }
}

impl SqliteConnection {
    /// `new SqliteConnection(connectionString)`: see
    /// [`SqliteConnectionStringBuilder`] for the keywords. The connection is
    /// closed.
    pub fn new(connection_string: &str) -> Result<Self> {
        Ok(Self::with_settings(Arc::new(connection_string.parse()?), connection_string))
    }

    pub(crate) fn with_settings(settings: Arc<SqliteConnectionStringBuilder>, connection_string: &str) -> Self {
        let connection_string = connection_string.to_owned();
        Self { inner: Arc::new(Inner { settings, connection_string, state: Mutex::default() }) }
    }

    pub(crate) fn settings(&self) -> &SqliteConnectionStringBuilder {
        &self.inner.settings
    }

    /// `ConnectionString`
    pub fn connection_string(&self) -> &str {
        &self.inner.connection_string
    }

    /// `DataSource`
    pub fn data_source(&self) -> &str {
        &self.inner.settings.data_source
    }

    /// `State == ConnectionState.Open`
    pub fn is_open(&self) -> bool {
        self.inner.state.lock().worker.is_some()
    }

    /// `OpenAsync()`. Does nothing if the connection is open.
    pub async fn open_async(&self) -> Result<()> {
        self.open_for(|state| state.is_opened = true).await
    }

    /// Opens the connection if it isn't open, and then notes for whom.
    async fn open_for(&self, note: impl FnOnce(&mut State)) -> Result<()> {
        {
            let mut state = self.inner.state.lock();
            if state.worker.is_some() {
                note(&mut state);
                return Ok(());
            }
        }
        let worker = match pool::rent(&self.inner.settings) {
            Some(worker) => worker,
            None => Worker::open(self.inner.settings.clone()).await?,
        };
        let mut state = self.inner.state.lock();
        note(&mut state);
        if state.worker.is_some() {
            // Somebody else was faster.
            drop(state);
            pool::give_back(worker);
        } else {
            state.worker = Some(Arc::new(worker));
        }
        Ok(())
    }

    /// `Close()`: rolls back an open transaction. The database file stays open
    /// for the next connection, unless pooling is off.
    pub fn close(&self) {
        let mut state = self.inner.state.lock();
        state.is_opened = false;
        state.close();
    }

    /// Like [`close`](Self::close), and waits until the file is closed. For a
    /// connection that isn't pooled.
    pub(crate) async fn close_and_wait(&self) {
        let status = self.worker().map(|worker| worker.status().clone());
        self.close();
        if let Some(status) = status {
            status.wait_until_closed().await;
        }
    }

    /// `ClearPool(connection)`: closes the files of the database that are open
    /// without being used, for example to delete them. Connections that are
    /// used now close theirs when they are closed.
    pub async fn clear_pool_async(connection: &SqliteConnection) {
        pool::clear(Some(pool::Database::of(connection.data_source()))).await;
    }

    /// `ClearAllPools()`: closes all files that are open without being used.
    /// Call it at the end of an application whose files should be complete
    /// without their `-wal` file.
    pub async fn clear_all_pools_async() {
        pool::clear(None).await;
    }

    fn worker(&self) -> Option<Arc<Worker>> {
        self.inner.state.lock().worker.clone()
    }
}

fn not_open() -> Exception {
    Exception::invalid_operation("ExecuteReader can only be called when the connection is open.")
}

impl DbConnection for SqliteConnection {
    fn connection_string(&self) -> &str {
        self.connection_string()
    }

    fn database(&self) -> &str {
        "main"
    }

    fn data_source(&self) -> &str {
        self.data_source()
    }

    fn default_timeout(&self) -> Duration {
        Duration::from_secs(self.settings().default_timeout.into())
    }

    fn is_open(&self) -> bool {
        self.is_open()
    }

    fn open<'a>(&'a self, token: &'a CancellationToken) -> DatabaseFuture<'a, ()> {
        Box::pin(async move {
            token.throw_if_cancellation_requested()?;
            self.open_for(|state| state.users += 1).await
        })
    }

    fn close(&self) {
        let mut state = self.inner.state.lock();
        state.users = state.users.saturating_sub(1);
        if state.users == 0 && !state.is_opened {
            state.close();
        }
    }

    fn force_close(&self) {
        self.inner.state.lock().close();
    }

    fn execute<'a>(&'a self, batch: Arc<DbBatch>, token: &'a CancellationToken) -> ExecuteFuture<'a> {
        Box::pin(async move {
            let Some(worker) = self.worker() else {
                if batch.kind == BatchKind::Rollback {
                    return DbBatchResult::default(); // closing has rolled it back
                }
                return DbBatchResult::failed(not_open());
            };
            if worker.has_reader().load(Ordering::Acquire) {
                return DbBatchResult::failed(open_reader());
            }
            let cancellation = CancelOnDrop(Arc::default());
            let target = cancellation.0.clone();
            let _registration = token.register(move || target.cancel());
            worker.execute(batch, cancellation.0.clone()).await
        })
    }

    fn execute_reader(&self, batch: Arc<DbBatch>, token: &CancellationToken) -> Box<dyn IRowReader> {
        let Some(worker) = self.worker() else { return failed_reader(not_open()) };
        let Some(guard) = ReaderGuard::new(worker) else { return failed_reader(open_reader()) };
        let cancellation = CancelOnDrop(Arc::default());
        let target = cancellation.0.clone();
        Box::new(SqliteDataReader {
            messages: guard.worker().read(batch, cancellation.0.clone()),
            _registration: token.register(move || target.cancel()),
            cancellation,
            _guard: guard,
        })
    }

    fn post(&self, batch: DbBatch) {
        if let Some(worker) = self.worker() {
            worker.post(batch);
        }
    }
}

impl fmt::Debug for SqliteConnection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SqliteConnection")
            .field("connection_string", &self.connection_string())
            .field("is_open", &self.is_open())
            .finish()
    }
}
