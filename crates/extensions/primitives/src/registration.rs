//! The `IDisposable` returned by callback registrations.

use rustnet_system::IDisposable;
use std::fmt;

/// The handle returned when registering a callback: the `IDisposable` that
/// .NET's `RegisterChangeCallback`, `ChangeToken.OnChange` and
/// `IOptionsMonitor<T>.OnChange` return.
///
/// [`dispose`](IDisposable::dispose) unregisters the callback. Dropping the
/// handle without disposing it leaves the callback registered, exactly like
/// discarding the `IDisposable` in .NET, so fire-and-forget registrations
/// keep working. Wrap it in [`Using`](rustnet_system::Using) to unregister
/// at the end of a scope.
#[derive(Default)]
pub struct CallbackRegistration {
    unregister: Option<Box<dyn FnOnce() + Send + Sync + 'static>>,
}

impl CallbackRegistration {
    /// A registration whose disposal runs `unregister` (once).
    pub fn new(unregister: impl FnOnce() + Send + Sync + 'static) -> Self {
        Self { unregister: Some(Box::new(unregister)) }
    }

    /// A registration with nothing to undo (`EmptyDisposable`), returned
    /// when the callback already ran or can never run.
    pub const fn empty() -> Self {
        Self { unregister: None }
    }

    /// Whether disposing would still unregister something.
    pub fn is_active(&self) -> bool {
        self.unregister.is_some()
    }
}

impl IDisposable for CallbackRegistration {
    fn dispose(&mut self) {
        if let Some(unregister) = self.unregister.take() {
            unregister();
        }
    }
}

impl fmt::Debug for CallbackRegistration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CallbackRegistration").field("active", &self.is_active()).finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn dispose_runs_once() {
        let n = Arc::new(AtomicUsize::new(0));
        let c = n.clone();
        let mut r = CallbackRegistration::new(move || {
            c.fetch_add(1, Ordering::SeqCst);
        });
        assert!(r.is_active());
        r.dispose();
        r.dispose();
        assert!(!r.is_active());
        assert_eq!(n.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn drop_does_not_unregister() {
        let n = Arc::new(AtomicUsize::new(0));
        let c = n.clone();
        drop(CallbackRegistration::new(move || {
            c.fetch_add(1, Ordering::SeqCst);
        }));
        assert_eq!(n.load(Ordering::SeqCst), 0);
        let mut e = CallbackRegistration::empty();
        e.dispose();
    }
}
