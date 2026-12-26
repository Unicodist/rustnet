//! `NpgsqlConnection`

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

use crate::connection_string::NpgsqlConnectionStringBuilder;
use crate::connector::Target;
use crate::pool::{Lease, Pool};
use crate::reader::{NpgsqlDataReader, ReaderGuard};
use crate::session::Cancellation;

/// `NpgsqlConnection`: a connection to a PostgreSQL database. Contexts create
/// their own; create one yourself to share it between contexts with
/// `use_npgsql_connection`:
///
/// ```no_run
/// use rustnet_entity_framework_core::*;
/// use rustnet_entity_framework_core_postgresql::*;
///
/// # async fn example() -> rustnet_system::Result<()> {
/// let connection = NpgsqlConnection::new("Host=localhost;Database=blogs;Username=app")?;
/// connection.open_async().await?;
/// let mut options = DbContextOptionsBuilder::new();
/// options.use_npgsql_connection(&connection);
/// # Ok(()) }
/// ```
///
/// Clones refer to the same connection. It goes back to the pool when the last
/// one is dropped. A connection has one transaction at a time, so contexts that
/// share it must take turns: while one saves or has a transaction, operations
/// of the others fail.
#[derive(Clone)]
pub struct NpgsqlConnection {
    inner: Arc<Inner>,
}

struct Inner {
    settings: Arc<NpgsqlConnectionStringBuilder>,
    connection_string: String,
    data_source: String,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    lease: Option<Arc<Lease>>,
    /// Whether the application has opened the connection, and so closes it.
    is_opened: bool,
    /// How often contexts have opened it.
    users: usize,
}

impl State {
    fn lease(&self) -> Option<&Arc<Lease>> {
        self.lease.as_ref().filter(|lease| lease.session.is_open())
    }

    fn close(&mut self) {
        // A batch that runs now holds a reference. Its connection isn't
        // pooled, but closed after it.
        if let Some(lease) = self.lease.take().and_then(Arc::into_inner) {
            lease.give_back();
        }
    }
}

impl Drop for State {
    fn drop(&mut self) {
        self.close();
    }
}

impl NpgsqlConnection {
    /// `new NpgsqlConnection(connectionString)`: see
    /// [`NpgsqlConnectionStringBuilder`] for the keywords. The connection is
    /// closed.
    pub fn new(connection_string: &str) -> Result<Self> {
        let settings: NpgsqlConnectionStringBuilder = connection_string.parse()?;
        Ok(Self::with_settings(Arc::new(settings.resolve()?)))
    }

    /// The settings must be resolved.
    pub(crate) fn with_settings(settings: Arc<NpgsqlConnectionStringBuilder>) -> Self {
        let connection_string = settings.without_password();
        let data_source = Target::data_source(&settings);
        Self { inner: Arc::new(Inner { settings, connection_string, data_source, state: Mutex::default() }) }
    }

    pub(crate) fn settings(&self) -> &Arc<NpgsqlConnectionStringBuilder> {
        &self.inner.settings
    }

    /// `ConnectionString`, without the password. .NET leaves it out as well
    /// once the connection was open.
    pub fn connection_string(&self) -> &str {
        &self.inner.connection_string
    }

    /// `DataSource`, such as `tcp://localhost:5432`
    pub fn data_source(&self) -> &str {
        &self.inner.data_source
    }

    /// `Database`
    pub fn database(&self) -> &str {
        self.inner.settings.database()
    }

    /// `State == ConnectionState.Open`. False too after the connection was
    /// lost.
    pub fn is_open(&self) -> bool {
        self.inner.state.lock().lease().is_some()
    }

    /// `OpenAsync()`. Does nothing if the connection is open.
    pub async fn open_async(&self) -> Result<()> {
        self.open_for(&CancellationToken::none(), |state| state.is_opened = true).await
    }

    /// Opens the connection if it isn't open, and then notes for whom.
    async fn open_for(&self, token: &CancellationToken, note: impl FnOnce(&mut State)) -> Result<()> {
        {
            let mut state = self.inner.state.lock();
            // A lost one stays until its transaction is rolled back.
            // Statements fail with the reason then.
            let is_kept = |lease: &Arc<Lease>| lease.session.is_open() || lease.session.has_lost_transaction();
            if state.lease.as_ref().is_some_and(is_kept) {
                note(&mut state);
                return Ok(());
            }
        }
        let lease = Pool::rent(&self.inner.settings, token).await?;
        let mut state = self.inner.state.lock();
        note(&mut state);
        if state.lease().is_some() {
            // Somebody else was faster.
            drop(state);
            lease.give_back();
        } else {
            state.lease = Some(Arc::new(lease));
        }
        Ok(())
    }

    /// `Close()`: rolls back an open transaction. The connection to the server
    /// stays open for the next one, unless pooling is off.
    pub fn close(&self) {
        let mut state = self.inner.state.lock();
        state.is_opened = false;
        state.close();
    }

    /// `ClearPool(connection)`: closes the connections with this connection
    /// string that aren't used. Those that are used close when they are given
    /// back.
    pub fn clear_pool(connection: &NpgsqlConnection) {
        Pool::clear(&connection.inner.settings);
    }

    /// `ClearAllPools()`: closes all connections that aren't used.
    pub fn clear_all_pools() {
        Pool::clear_all();
    }
}

fn not_open() -> Exception {
    Exception::invalid_operation("Connection is not open")
}

/// Cancels a batch when the future that waits for it is dropped.
struct CancelOnDrop(Arc<Cancellation>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

impl DbConnection for NpgsqlConnection {
    fn connection_string(&self) -> &str {
        self.connection_string()
    }

    fn database(&self) -> &str {
        self.database()
    }

    fn data_source(&self) -> &str {
        self.data_source()
    }

    fn default_timeout(&self) -> Duration {
        Duration::from_secs(self.inner.settings.command_timeout.into())
    }

    fn is_open(&self) -> bool {
        self.is_open()
    }

    fn open<'a>(&'a self, token: &'a CancellationToken) -> DatabaseFuture<'a, ()> {
        Box::pin(self.open_for(token, |state| state.users += 1))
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
        // Not only the open one: a lost connection knows why it was lost.
        let lease = self.inner.state.lock().lease.clone();
        Box::pin(async move {
            let Some(lease) = lease else {
                if batch.kind == BatchKind::Rollback {
                    return DbBatchResult::default(); // closing has rolled it back
                }
                return DbBatchResult::failed(not_open());
            };
            if lease.session.has_reader.load(Ordering::Acquire) {
                return DbBatchResult::failed(open_reader());
            }
            let cancellation = CancelOnDrop(Arc::default());
            let target = cancellation.0.clone();
            let _registration = token.register(move || target.cancel());
            lease.session.execute(batch, cancellation.0.clone()).await
        })
    }

    fn execute_reader(&self, batch: Arc<DbBatch>, token: &CancellationToken) -> Box<dyn IRowReader> {
        let lease = self.inner.state.lock().lease.clone();
        let Some(lease) = lease else { return failed_reader(not_open()) };
        let Some(guard) = ReaderGuard::new(lease) else { return failed_reader(open_reader()) };
        let cancellation = Arc::<Cancellation>::default();
        let target = cancellation.clone();
        Box::new(NpgsqlDataReader {
            is_in_transaction: batch.transaction.is_some(),
            messages: guard.0.session.read(batch, cancellation.clone()),
            _registration: token.register(move || target.cancel()),
            cancellation,
            guard,
        })
    }

    fn post(&self, batch: DbBatch) {
        if let Some(lease) = &self.inner.state.lock().lease {
            lease.session.post(batch);
        }
    }
}

impl fmt::Debug for NpgsqlConnection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NpgsqlConnection")
            .field("connection_string", &self.connection_string())
            .field("is_open", &self.is_open())
            .finish()
    }
}
