//! A polling file watcher shared by every file provider in the process.

use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError, Weak};
use std::time::{Duration, Instant, SystemTime};

/// How often watched files are checked.
pub(crate) const POLL_INTERVAL: Duration = Duration::from_millis(250);

/// What we compare to notice a change: modification time and length,
/// or `None` while the file does not exist.
type Stamp = Option<(Option<SystemTime>, u64)>;

pub(crate) fn stamp(path: &std::path::Path) -> Stamp {
    std::fs::metadata(path).ok().map(|m| (m.modified().ok(), m.len()))
}

struct Watch {
    id: u64,
    path: PathBuf,
    last: Stamp,
    /// When a change was seen; the callback runs once `delay` has passed
    /// without further changes (`ReloadDelay`), so editors that write a
    /// file in several steps cause one reload.
    pending_since: Option<Instant>,
    delay: Duration,
    callback: Weak<dyn Fn() + Send + Sync>,
}

#[derive(Default)]
struct State {
    next_id: u64,
    watches: Vec<Watch>,
}

struct Watcher {
    state: Mutex<State>,
    wake: Condvar,
}

fn watcher() -> &'static Watcher {
    static WATCHER: OnceLock<&'static Watcher> = OnceLock::new();
    WATCHER.get_or_init(|| {
        let watcher: &'static Watcher = Box::leak(Box::new(Watcher { state: Mutex::default(), wake: Condvar::new() }));
        std::thread::Builder::new()
            .name("rustnet-config-file-watcher".into())
            .spawn(move || watcher.run())
            .expect("failed to start the configuration file watcher thread");
        watcher
    })
}

impl Watcher {
    fn run(&self) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if state.watches.is_empty() {
                state = self.wake.wait(state).unwrap_or_else(PoisonError::into_inner);
                continue;
            }
            let paths: Vec<(u64, PathBuf)> = state.watches.iter().map(|w| (w.id, w.path.clone())).collect();
            drop(state);
            // Stat outside the lock: a slow file system must not block (un)registration.
            let stamps: Vec<(u64, Stamp)> = paths.into_iter().map(|(id, p)| (id, stamp(&p))).collect();
            let now = Instant::now();
            let mut due = Vec::new();
            state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            state.watches.retain(|w| w.callback.strong_count() > 0);
            for (id, current) in stamps {
                if let Some(w) = state.watches.iter_mut().find(|w| w.id == id) {
                    if current != w.last {
                        w.last = current;
                        w.pending_since = Some(now);
                    } else if w.pending_since.is_some_and(|t| now.duration_since(t) >= w.delay) {
                        w.pending_since = None;
                        due.push(w.callback.clone());
                    }
                }
            }
            drop(state);
            for callback in due {
                if let Some(callback) = callback.upgrade() {
                    // A panicking reload must not stop the watcher for everyone else.
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| callback()));
                }
            }
            std::thread::sleep(POLL_INTERVAL);
            state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        }
    }
}

/// Keeps a file watched until dropped.
pub(crate) struct FileWatch {
    id: u64,
    _callback: Arc<dyn Fn() + Send + Sync>,
}

impl FileWatch {
    /// Calls `callback` (on the watcher thread) when `path` is created,
    /// changed or deleted, `delay` after the last change.
    pub(crate) fn new(path: PathBuf, delay: Duration, callback: Arc<dyn Fn() + Send + Sync>) -> Self {
        let w = watcher();
        let mut state = w.state.lock().unwrap_or_else(PoisonError::into_inner);
        let id = state.next_id;
        state.next_id += 1;
        let last = stamp(&path);
        state.watches.push(Watch { id, path, last, pending_since: None, delay, callback: Arc::downgrade(&callback) });
        drop(state);
        w.wake.notify_one();
        Self { id, _callback: callback }
    }
}

impl Drop for FileWatch {
    fn drop(&mut self) {
        let mut state = watcher().state.lock().unwrap_or_else(PoisonError::into_inner);
        state.watches.retain(|w| w.id != self.id);
    }
}
