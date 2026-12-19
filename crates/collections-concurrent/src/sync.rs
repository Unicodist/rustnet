//! Synchronization primitives, swapped for loom's under `--cfg loom` so the
//! concurrent parts can be model-checked.

#[cfg(loom)]
pub(crate) use loom::sync::Arc;
#[cfg(loom)]
pub(crate) use loom::sync::atomic::{AtomicUsize, Ordering};

#[cfg(not(loom))]
pub(crate) use std::sync::Arc;
#[cfg(not(loom))]
pub(crate) use std::sync::atomic::{AtomicUsize, Ordering};

/// `Arc::into_inner`, which loom's `Arc` lacks (loom runs are single-dropper,
/// so `try_unwrap` is equivalent there).
#[inline]
pub(crate) fn arc_into_inner<T>(arc: Arc<T>) -> Option<T> {
    #[cfg(loom)]
    return Arc::try_unwrap(arc).ok();
    #[cfg(not(loom))]
    return Arc::into_inner(arc);
}

/// A mutex with parking_lot's panic-free API. Under loom it wraps loom's
/// mutex; under Miri, std's (parking_lot's futex call trips Miri's
/// variadic-argument check).
#[cfg(not(any(loom, miri)))]
pub(crate) type Mutex<T> = parking_lot::Mutex<T>;

#[cfg(loom)]
use loom::sync::{Mutex as InnerMutex, MutexGuard};
#[cfg(all(miri, not(loom)))]
use std::sync::{Mutex as InnerMutex, MutexGuard};

#[cfg(any(loom, miri))]
pub(crate) struct Mutex<T>(InnerMutex<T>);

#[cfg(any(loom, miri))]
impl<T> Mutex<T> {
    pub(crate) fn new(value: T) -> Self {
        Self(InnerMutex::new(value))
    }
    pub(crate) fn lock(&self) -> MutexGuard<'_, T> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub(crate) fn get_mut(&mut self) -> &mut T {
        self.0.get_mut().unwrap_or_else(|e| e.into_inner())
    }
    pub(crate) fn into_inner(self) -> T {
        self.0.into_inner().unwrap_or_else(|e| e.into_inner())
    }
}

/// `UnsafeCell` with loom's closure-based access API.
#[cfg(loom)]
pub(crate) use loom::cell::UnsafeCell;

#[cfg(not(loom))]
pub(crate) struct UnsafeCell<T>(std::cell::UnsafeCell<T>);

#[cfg(not(loom))]
impl<T> UnsafeCell<T> {
    pub(crate) const fn new(value: T) -> Self {
        Self(std::cell::UnsafeCell::new(value))
    }
    #[inline]
    pub(crate) fn with<R>(&self, f: impl FnOnce(*const T) -> R) -> R {
        f(self.0.get())
    }
    #[inline]
    pub(crate) fn with_mut<R>(&self, f: impl FnOnce(*mut T) -> R) -> R {
        f(self.0.get())
    }
}
