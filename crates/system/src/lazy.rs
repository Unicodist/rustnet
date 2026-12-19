//! `System.Lazy<T>`.

use std::fmt;
use std::ops::Deref;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

/// `System.Lazy<T>`: a value created on first use, by a factory that runs at
/// most once.
///
/// Thread-safe in the way .NET's default mode,
/// `LazyThreadSafetyMode.ExecutionAndPublication`, is: when several threads
/// ask at once, one runs the factory and the others wait for its value.
///
/// .NET caches an exception the factory throws. In Rust, use a
/// `Lazy<Result<T>>` for the same effect: the first `Err` is kept and
/// returned on every access. A factory that panics leaves the `Lazy`
/// poisoned, and later accesses panic too.
///
/// ```
/// use rustnet_system::Lazy;
///
/// let config = Lazy::new(|| "loaded".to_string());
/// assert!(!config.is_value_created());
/// assert_eq!(config.to_string(), "Value is not created.");
/// assert_eq!(config.value(), "loaded");
/// assert!(config.is_value_created());
///
/// // It works in a static too.
/// static TABLE: Lazy<Vec<u32>> = Lazy::new(|| (0..10).map(|i| i * i).collect());
/// assert_eq!(TABLE[3], 9);
/// ```
pub struct Lazy<T, F = fn() -> T> {
    cell: OnceLock<T>,
    factory: Mutex<Option<F>>,
    /// The thread running the factory (see [`thread_token`]), or 0.
    running: AtomicUsize,
}

/// A non-zero number unique to the current thread while it lives.
fn thread_token() -> usize {
    thread_local!(static TOKEN: u8 = const { 0 });
    TOKEN.with(|t| t as *const u8 as usize)
}

/// Clears `running` even if the factory panics.
struct Running<'a>(&'a AtomicUsize);

impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.0.store(0, Ordering::Release);
    }
}

impl<T, F: FnOnce() -> T> Lazy<T, F> {
    /// `new Lazy<T>(valueFactory)`.
    pub const fn new(value_factory: F) -> Self {
        Lazy { cell: OnceLock::new(), factory: Mutex::new(Some(value_factory)), running: AtomicUsize::new(0) }
    }

    /// `Value`: the value, created by the factory on first access.
    ///
    /// # Panics
    ///
    /// If the factory reads this same `Lazy` (.NET throws
    /// `InvalidOperationException`: "ValueFactory attempted to access the
    /// Value property of this instance."), or an earlier run of the factory
    /// panicked.
    pub fn value(&self) -> &T {
        if let Some(value) = self.cell.get() {
            return value;
        }
        self.create()
    }

    #[cold]
    fn create(&self) -> &T {
        let me = thread_token();
        if self.running.load(Ordering::Acquire) == me {
            panic!("ValueFactory attempted to access the Value property of this instance.");
        }
        self.cell.get_or_init(|| {
            self.running.store(me, Ordering::Release);
            let _running = Running(&self.running);
            let factory = self.factory.lock().unwrap_or_else(PoisonError::into_inner).take();
            match factory {
                Some(factory) => factory(),
                None => panic!("Lazy instance has previously been poisoned"),
            }
        })
    }

    /// Consumes the `Lazy`, creating the value if needed.
    pub fn into_value(self) -> T {
        self.value();
        self.cell.into_inner().expect("value() created the value")
    }
}

impl<T, F> Lazy<T, F> {
    /// `new Lazy<T>(value)`: an already-created value.
    pub fn from_value(value: T) -> Self {
        Lazy { cell: OnceLock::from(value), factory: Mutex::new(None), running: AtomicUsize::new(0) }
    }

    /// `IsValueCreated`.
    pub fn is_value_created(&self) -> bool {
        self.cell.get().is_some()
    }

    /// The value if it has been created, without creating it.
    pub fn get(&self) -> Option<&T> {
        self.cell.get()
    }
}

impl<T: Default> Default for Lazy<T> {
    /// `new Lazy<T>()`: creates `T::default()` on first use.
    fn default() -> Self {
        Lazy::new(T::default)
    }
}

impl<T, F> From<T> for Lazy<T, F> {
    fn from(value: T) -> Self {
        Lazy::from_value(value)
    }
}

impl<T, F: FnOnce() -> T> Deref for Lazy<T, F> {
    type Target = T;
    fn deref(&self) -> &T {
        self.value()
    }
}

impl<T: fmt::Display, F> fmt::Display for Lazy<T, F> {
    /// `ToString()`: the value's text, or "Value is not created.". Never
    /// creates the value.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.cell.get() {
            Some(value) => value.fmt(f),
            None => f.write_str("Value is not created."),
        }
    }
}

impl<T: fmt::Debug, F> fmt::Debug for Lazy<T, F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut d = f.debug_struct("Lazy");
        match self.cell.get() {
            Some(value) => d.field("value", value),
            None => d.field("value", &format_args!("<not created>")),
        };
        d.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::AtomicU32;

    #[test]
    fn creates_once() {
        let calls = AtomicU32::new(0);
        let lazy = Lazy::new(|| {
            calls.fetch_add(1, Ordering::SeqCst);
            42
        });
        assert_eq!(lazy.get(), None);
        assert_eq!(*lazy, 42);
        assert_eq!(*lazy.value(), 42);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(lazy.to_string(), "42");
        assert_eq!(format!("{lazy:?}"), "Lazy { value: 42 }");
        assert_eq!(lazy.into_value(), 42);
    }

    #[test]
    fn concurrent_access_runs_the_factory_once() {
        let calls = Arc::new(AtomicU32::new(0));
        let c = calls.clone();
        let lazy = Arc::new(Lazy::new(move || {
            c.fetch_add(1, Ordering::SeqCst);
            std::thread::sleep(std::time::Duration::from_millis(20));
            String::from("v")
        }));
        let handles: Vec<_> = (0..8)
            .map(|_| {
                let lazy = lazy.clone();
                std::thread::spawn(move || lazy.value().clone())
            })
            .collect();
        for h in handles {
            assert_eq!(h.join().unwrap(), "v");
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn values_defaults_and_results() {
        let lazy: Lazy<Vec<i32>> = Lazy::default();
        assert_eq!(format!("{lazy:?}"), "Lazy { value: <not created> }");
        assert!(lazy.is_empty());
        let ready: Lazy<i32> = Lazy::from_value(5);
        assert!(ready.is_value_created());
        assert_eq!(*ready, 5);
        let failing: Lazy<crate::Result<i32>> = Lazy::new(|| Err(crate::Exception::invalid_operation("boom")));
        assert!(failing.value().is_err());
        assert!(failing.value().is_err());
    }

    #[test]
    fn recursion_is_reported() {
        static SELF_REF: Lazy<i32> = Lazy::new(|| *SELF_REF + 1);
        let err = std::panic::catch_unwind(|| *SELF_REF).unwrap_err();
        let msg = err.downcast_ref::<&str>().copied().unwrap_or_default();
        assert_eq!(msg, "ValueFactory attempted to access the Value property of this instance.");
        // The factory was consumed by the failed run.
        assert!(std::panic::catch_unwind(|| *SELF_REF).is_err());
    }
}
