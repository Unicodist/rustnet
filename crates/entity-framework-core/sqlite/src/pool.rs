//! `SqliteConnectionPool`: connections that are closed but kept open for the
//! next one with the same connection string, because opening one means
//! reading the schema and compiling the statements again.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use parking_lot::Mutex;
use tokio::sync::watch;

use crate::connection_string::SqliteConnectionStringBuilder;
use crate::worker::Worker;

/// How long a connection stays in the pool.
pub(crate) const IDLE_TIMEOUT: Duration = Duration::from_secs(4 * 60);

/// By normalized connection string. The one that was used last is at the end.
static POOLS: LazyLock<Mutex<HashMap<String, Vec<Worker>>>> = LazyLock::new(Mutex::default);

/// All connections that have a file open. Locked after `POOLS`, never before.
static LIVE: LazyLock<Mutex<HashMap<u64, Arc<Status>>>> = LazyLock::new(Mutex::default);

/// What the pool knows of a connection, wherever it is.
pub(crate) struct Status {
    id: u64,
    pub(crate) settings: Arc<SqliteConnectionStringBuilder>,
    /// The pool was cleared, so the connection must not come back to it.
    is_retired: AtomicBool,
    /// Nobody can use the connection any more, and it closes.
    is_closing: AtomicBool,
    closed: watch::Receiver<()>,
}

impl Status {
    pub(crate) fn set_closing(&self) {
        self.is_closing.store(true, Ordering::Release);
    }

    /// Waits until the connection has closed its file.
    pub(crate) async fn wait_until_closed(&self) {
        // Nothing is sent. It ends when the sender is dropped.
        let mut closed = self.closed.clone();
        while closed.changed().await.is_ok() {}
    }
}

/// Belongs to the thread of a connection, which drops it after the connection.
pub(crate) struct Registration {
    id: u64,
    _closed: watch::Sender<()>,
}

impl Drop for Registration {
    fn drop(&mut self) {
        LIVE.lock().remove(&self.id);
    }
}

/// Called before a connection opens its file.
pub(crate) fn register(settings: Arc<SqliteConnectionStringBuilder>) -> (Arc<Status>, Registration) {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let (sender, closed) = watch::channel(());
    let status = Arc::new(Status {
        id,
        settings,
        is_retired: AtomicBool::new(false),
        is_closing: AtomicBool::new(false),
        closed,
    });
    LIVE.lock().insert(status.id, status.clone());
    (status, Registration { id, _closed: sender })
}

/// Takes a connection that is ready to use.
pub(crate) fn rent(settings: &SqliteConnectionStringBuilder) -> Option<Worker> {
    if !settings.is_pooled() {
        return None;
    }
    let mut pools = POOLS.lock();
    let pool = pools.get_mut(&settings.to_string())?;
    std::iter::from_fn(|| pool.pop()).find(Worker::unpark)
}

/// Keeps a connection, or closes it if it isn't pooled.
pub(crate) fn give_back(worker: Worker) {
    let settings = worker.status().settings.clone();
    if settings.is_pooled() {
        let mut pools = POOLS.lock();
        // Under the lock, so that `unpark` and `clear` come later.
        if !worker.status().is_retired.load(Ordering::Relaxed) && worker.park() {
            pools.entry(settings.to_string()).or_default().push(worker);
        }
    }
}

/// Closes the connection that hasn't been used for the longest time. Called
/// by a connection that wasn't used for [`IDLE_TIMEOUT`]: then that one
/// wasn't either.
pub(crate) fn remove_idle(settings: &SqliteConnectionStringBuilder) {
    let mut pools = POOLS.lock();
    let key = settings.to_string();
    if let Some(pool) = pools.get_mut(&key) {
        if !pool.is_empty() {
            drop(pool.remove(0));
        }
        if pool.is_empty() {
            pools.remove(&key);
        }
    }
}

/// `ClearPool`: closes the connections to a database that aren't used, and
/// waits for them and for others that are closing. Those that are used close
/// when they are given back. Connections with other options, such as another
/// mode, count too.
pub(crate) async fn clear(data_source: Option<&str>) {
    let is_cleared = |settings: &SqliteConnectionStringBuilder| data_source.is_none_or(|d| settings.data_source == d);
    let closing: Vec<_> = {
        let mut pools = POOLS.lock();
        pools.retain(|_, pool| pool.first().is_some_and(|worker| !is_cleared(&worker.status().settings)));
        let live = LIVE.lock();
        let cleared = live.values().filter(|status| is_cleared(&status.settings));
        cleared
            .inspect(|status| status.is_retired.store(true, Ordering::Relaxed))
            .filter(|status| status.is_closing.load(Ordering::Acquire))
            .cloned()
            .collect()
    };
    for status in closing {
        status.wait_until_closed().await;
    }
}
