//! `SqliteConnectionPool`: connections that are closed but kept open for the
//! next one with the same connection string, because opening one means
//! reading the schema and compiling the statements again.

use std::collections::HashMap;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, OnceLock};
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
    settings: Arc<SqliteConnectionStringBuilder>,
    /// The pool it belongs to, if it is pooled.
    key: Option<String>,
    /// The absolute path of the file, as SQLite resolved it. Empty for a
    /// database in memory.
    file: OnceLock<String>,
    /// The pool was cleared, or the application has changed a setting, so the connection must not come back to it.
    is_retired: AtomicBool,
    /// Nobody can use the connection any more, and it closes.
    is_closing: AtomicBool,
    closed: watch::Receiver<()>,
}

impl Status {
    pub(crate) fn set_file(&self, path: &str) {
        let _ = self.file.set(path.to_owned());
    }

    /// Keeps the connection from going back to the pool.
    pub(crate) fn retire(&self) {
        self.is_retired.store(true, Ordering::Relaxed);
    }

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

/// Which connections [`clear`] closes.
pub(crate) struct Database<'a> {
    data_source: &'a str,
    /// The absolute path, because the data source can be written in other
    /// ways.
    file: String,
}

impl<'a> Database<'a> {
    /// `file` is the path that SQLite reports.
    pub(crate) fn new(data_source: &'a str, file: String) -> Self {
        Self { data_source, file }
    }

    /// Finds the path, also if there is no file any more.
    pub(crate) fn of(data_source: &'a str) -> Self {
        let path = Path::new(data_source);
        let resolved = path.canonicalize().or_else(|error| {
            let name = path.file_name().ok_or(error)?;
            let directory = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
            Ok::<_, io::Error>(directory.canonicalize()?.join(name))
        });
        let file = resolved.map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        Self { data_source, file: file.trim_start_matches(r"\\?\").to_owned() }
    }
}

fn is_same_file(a: &str, b: &str) -> bool {
    if cfg!(windows) { a.eq_ignore_ascii_case(b) } else { a == b }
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
    let key = key(&settings);
    let status = Arc::new(Status {
        id,
        settings,
        key,
        file: OnceLock::new(),
        is_retired: AtomicBool::new(false),
        is_closing: AtomicBool::new(false),
        closed,
    });
    LIVE.lock().insert(status.id, status.clone());
    (status, Registration { id, _closed: sender })
}

/// Which pool connections with these settings belong to.
fn key(settings: &SqliteConnectionStringBuilder) -> Option<String> {
    if !settings.is_pooled() {
        return None;
    }
    let mut key = settings.to_string();
    let source = &settings.data_source;
    if !Path::new(source).is_absolute() && !source.starts_with("file:/") {
        // Another file after the application has changed its directory.
        if let Ok(directory) = std::env::current_dir() {
            key.push('\0');
            key.push_str(&directory.to_string_lossy());
        }
    }
    Some(key)
}

/// Takes a connection that is ready to use.
pub(crate) fn rent(settings: &SqliteConnectionStringBuilder) -> Option<Worker> {
    let key = key(settings)?;
    let mut pools = POOLS.lock();
    let pool = pools.get_mut(&key)?;
    std::iter::from_fn(|| pool.pop()).find(Worker::unpark)
}

/// Keeps a connection, or closes it if it isn't pooled.
pub(crate) fn give_back(worker: Worker) {
    if let Some(key) = worker.status().key.clone() {
        let mut pools = POOLS.lock();
        // Under the lock, so that `unpark` and `clear` come later.
        if !worker.status().is_retired.load(Ordering::Relaxed) && worker.park() {
            pools.entry(key).or_default().push(worker);
        }
    }
}

/// Closes the connection that hasn't been used for the longest time. Called
/// by a connection that wasn't used for [`IDLE_TIMEOUT`]: then that one
/// wasn't either.
pub(crate) fn remove_idle(status: &Status) {
    let Some(key) = &status.key else { return };
    let mut pools = POOLS.lock();
    if let Some(pool) = pools.get_mut(key) {
        if !pool.is_empty() {
            drop(pool.remove(0));
        }
        if pool.is_empty() {
            pools.remove(key);
        }
    }
}

/// `ClearPool`: closes the connections to a database that aren't used, and
/// waits for them and for others that are closing. Those that are used close
/// when they are given back. Connections with other options, such as another
/// mode, count too.
pub(crate) async fn clear(database: Option<Database<'_>>) {
    let is_cleared = |status: &Status| {
        database.as_ref().is_none_or(|database| {
            status.settings.data_source == database.data_source
                || status.file.get().is_some_and(|file| !file.is_empty() && is_same_file(file, &database.file))
        })
    };
    let closing: Vec<_> = {
        let mut pools = POOLS.lock();
        pools.retain(|_, pool| pool.first().is_some_and(|worker| !is_cleared(worker.status())));
        let live = LIVE.lock();
        let cleared = live.values().filter(|status| is_cleared(status));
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
