//! A change token that fires when triggered.

use crate::{CallbackRegistration, ChangeCallback, IChangeToken};
use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};

/// A change token that fires when [`trigger`](Self::trigger) is called: the
/// `CancellationChangeToken` over a private `CancellationTokenSource` that
/// .NET's `ConfigurationReloadToken` and most providers use.
///
/// Callbacks run synchronously on the thread that calls `trigger`, in
/// registration order. A callback registered after the token fired runs
/// immediately on the registering thread, as in .NET.
///
/// ```
/// use rustnet_extensions_primitives::{IChangeToken, TriggerChangeToken};
/// use std::sync::Arc;
/// use std::sync::atomic::{AtomicBool, Ordering};
///
/// let token = TriggerChangeToken::new();
/// let fired = Arc::new(AtomicBool::new(false));
/// let flag = fired.clone();
/// token.register_change_callback(Box::new(move || flag.store(true, Ordering::SeqCst)));
///
/// assert!(!token.has_changed());
/// token.trigger();
/// assert!(token.has_changed() && fired.load(Ordering::SeqCst));
/// ```
pub struct TriggerChangeToken {
    state: Arc<State>,
}

#[derive(Default)]
struct State {
    changed: AtomicBool,
    callbacks: Mutex<Callbacks>,
}

#[derive(Default)]
struct Callbacks {
    next_id: u64,
    pending: Vec<(u64, ChangeCallback)>,
}

impl State {
    fn callbacks(&self) -> MutexGuard<'_, Callbacks> {
        // Callbacks run outside the lock, so it is never poisoned by user code.
        self.callbacks.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl TriggerChangeToken {
    /// A token that has not changed yet.
    pub fn new() -> Self {
        Self { state: Arc::new(State::default()) }
    }

    /// Marks the token as changed and runs the registered callbacks
    /// (`CancellationTokenSource.Cancel()`). Only the first call has an
    /// effect.
    ///
    /// Every callback runs even if one panics; the first panic is then
    /// resumed on the caller, the way `Cancel()` throws an
    /// `AggregateException` after running all callbacks.
    pub fn trigger(&self) {
        if self.state.changed.swap(true, Ordering::AcqRel) {
            return;
        }
        let pending = std::mem::take(&mut self.state.callbacks().pending);
        let mut panic = None;
        for (_, callback) in pending {
            if let Err(payload) = catch_unwind(AssertUnwindSafe(callback)) {
                panic.get_or_insert(payload);
            }
        }
        if let Some(payload) = panic {
            resume_unwind(payload);
        }
    }
}

impl TriggerChangeToken {
    /// How many callbacks are registered and waiting for the token to fire.
    pub fn pending_callbacks(&self) -> usize {
        self.state.callbacks().pending.len()
    }
}

impl Default for TriggerChangeToken {
    fn default() -> Self {
        Self::new()
    }
}

impl IChangeToken for TriggerChangeToken {
    fn has_changed(&self) -> bool {
        self.state.changed.load(Ordering::Acquire)
    }

    fn active_change_callbacks(&self) -> bool {
        true
    }

    fn register_change_callback(&self, callback: ChangeCallback) -> CallbackRegistration {
        let id = {
            let mut callbacks = self.state.callbacks();
            // Checked under the lock: `trigger` sets the flag before taking
            // the lock, so a callback is either drained by it or run here.
            if !self.state.changed.load(Ordering::Acquire) {
                let id = callbacks.next_id;
                callbacks.next_id += 1;
                callbacks.pending.push((id, callback));
                Some(id)
            } else {
                drop(callbacks);
                callback();
                None
            }
        };
        match id {
            Some(id) => {
                let state: Weak<State> = Arc::downgrade(&self.state);
                CallbackRegistration::new(move || {
                    if let Some(state) = state.upgrade() {
                        let mut callbacks = state.callbacks();
                        if let Some(i) = callbacks.pending.iter().position(|(cid, _)| *cid == id) {
                            // Drop the callback outside the lock: its captures may
                            // own registrations of their own.
                            let removed = callbacks.pending.remove(i);
                            drop(callbacks);
                            drop(removed);
                        }
                    }
                })
            }
            None => CallbackRegistration::empty(),
        }
    }
}

impl fmt::Debug for TriggerChangeToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TriggerChangeToken").field("has_changed", &self.has_changed()).finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustnet_system::IDisposable;
    use std::sync::atomic::AtomicUsize;

    fn counter() -> (Arc<AtomicUsize>, impl Fn() -> ChangeCallback) {
        let n = Arc::new(AtomicUsize::new(0));
        let c = n.clone();
        (n, move || {
            let c = c.clone();
            Box::new(move || {
                c.fetch_add(1, Ordering::SeqCst);
            })
        })
    }

    #[test]
    fn fires_once_in_order() {
        let token = TriggerChangeToken::new();
        let order = Arc::new(Mutex::new(Vec::new()));
        for i in 0..3 {
            let o = order.clone();
            token.register_change_callback(Box::new(move || o.lock().unwrap().push(i)));
        }
        token.trigger();
        token.trigger();
        assert_eq!(*order.lock().unwrap(), [0, 1, 2]);
    }

    #[test]
    fn late_registration_runs_immediately() {
        let token = TriggerChangeToken::new();
        token.trigger();
        let (n, cb) = counter();
        let r = token.register_change_callback(cb());
        assert_eq!(n.load(Ordering::SeqCst), 1);
        assert!(!r.is_active());
    }

    #[test]
    fn disposed_registration_does_not_fire() {
        let token = TriggerChangeToken::new();
        let (n, cb) = counter();
        let mut r = token.register_change_callback(cb());
        token.register_change_callback(cb());
        r.dispose();
        token.trigger();
        assert_eq!(n.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn dispose_after_token_dropped_is_harmless() {
        let token = TriggerChangeToken::new();
        let (_, cb) = counter();
        let mut r = token.register_change_callback(cb());
        drop(token);
        r.dispose();
    }

    #[test]
    fn callback_can_register_on_same_token() {
        let token = Arc::new(TriggerChangeToken::new());
        let (n, cb) = counter();
        let t = token.clone();
        let inner = cb();
        token.register_change_callback(Box::new(move || {
            t.register_change_callback(inner);
        }));
        token.trigger();
        assert_eq!(n.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn all_callbacks_run_before_panic_resumes() {
        let token = TriggerChangeToken::new();
        let (n, cb) = counter();
        token.register_change_callback(Box::new(|| panic!("boom")));
        token.register_change_callback(cb());
        let result = catch_unwind(AssertUnwindSafe(|| token.trigger()));
        assert!(result.is_err());
        assert_eq!(n.load(Ordering::SeqCst), 1);
        assert!(token.has_changed());
    }

    #[test]
    fn concurrent_register_and_trigger_never_loses_a_callback() {
        for _ in 0..200 {
            let token = Arc::new(TriggerChangeToken::new());
            let (n, cb) = counter();
            let handles: Vec<_> = (0..4)
                .map(|_| {
                    let t = token.clone();
                    let c = cb();
                    std::thread::spawn(move || {
                        t.register_change_callback(c);
                    })
                })
                .collect();
            token.trigger();
            for h in handles {
                h.join().unwrap();
            }
            assert_eq!(n.load(Ordering::SeqCst), 4);
        }
    }
}
