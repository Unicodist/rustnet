//! `System.IDisposable` and the `using` statement.
//!
//! Rust already runs `Drop` deterministically at scope end, which is what
//! `using` gives you in C#. `IDisposable` is still useful when disposal can be
//! requested explicitly, must be idempotent, or must be observable
//! (`ObjectDisposedException`). [`Using`] wraps a value and calls
//! [`IDisposable::dispose`] when it goes out of scope, exactly like
//! `using var x = ...;`.

use crate::{Exception, Result};
use std::future::Future;
use std::ops::{Deref, DerefMut};
use std::pin::Pin;

/// `System.IDisposable`
pub trait IDisposable {
    /// `Dispose()`. Implementations should be safe to call more than once.
    fn dispose(&mut self);
}

impl<T: IDisposable + ?Sized> IDisposable for Box<T> {
    fn dispose(&mut self) {
        (**self).dispose();
    }
}

impl<T: IDisposable + ?Sized> IDisposable for &mut T {
    /// Does nothing: a borrow does not own the resource, so disposing it
    /// leaves the value open for its owner (.NET's `leaveOpen: true`).
    fn dispose(&mut self) {}
}

/// A scope guard that disposes its value on drop: the `using` statement.
///
/// ```
/// use rustnet_system::{IDisposable, Using};
/// struct Conn { open: bool }
/// impl IDisposable for Conn { fn dispose(&mut self) { self.open = false; } }
///
/// let mut log = Vec::new();
/// {
///     let conn = Using::new(Conn { open: true });
///     log.push(conn.open);
/// } // dispose() runs here
/// assert_eq!(log, [true]);
/// ```
pub struct Using<T: IDisposable> {
    value: Option<T>,
}

impl<T: IDisposable> Using<T> {
    /// `using var x = value;`
    pub fn new(value: T) -> Self {
        Self { value: Some(value) }
    }

    /// Takes the value out without disposing it.
    pub fn into_inner(mut self) -> T {
        self.value.take().expect("value present until drop")
    }
}

impl<T: IDisposable> Deref for Using<T> {
    type Target = T;
    fn deref(&self) -> &T {
        self.value.as_ref().expect("value present until drop")
    }
}

impl<T: IDisposable> DerefMut for Using<T> {
    fn deref_mut(&mut self) -> &mut T {
        self.value.as_mut().expect("value present until drop")
    }
}

impl<T: IDisposable> Drop for Using<T> {
    fn drop(&mut self) {
        if let Some(v) = self.value.as_mut() {
            v.dispose();
        }
    }
}

/// `using (var x = value) { body }`: runs `body` and then disposes `value`,
/// even if `body` panics.
pub fn using<T: IDisposable, R>(value: T, body: impl FnOnce(&mut T) -> R) -> R {
    let mut guard = Using::new(value);
    body(&mut guard)
}

/// The future returned by [`IAsyncDisposable::dispose_async`].
pub type DisposeAsyncFuture<'a> = Pin<Box<dyn Future<Output = ()> + Send + 'a>>;

/// `System.IAsyncDisposable`: a resource released asynchronously (flushing a
/// stream, closing a connection gracefully).
///
/// The method returns a boxed future so the trait stays usable as
/// `dyn IAsyncDisposable`, which a service container needs to dispose
/// services it knows only by interface.
///
/// ```
/// use rustnet_system::{DisposeAsyncFuture, IAsyncDisposable, using_async};
///
/// struct Connection { log: Vec<&'static str> }
/// impl IAsyncDisposable for Connection {
///     fn dispose_async(&mut self) -> DisposeAsyncFuture<'_> {
///         Box::pin(async move { self.log.push("closed"); })
///     }
/// }
///
/// # let waker = std::task::Waker::noop();
/// # let mut cx = std::task::Context::from_waker(&waker);
/// let fut = using_async(Connection { log: vec![] }, async |c| {
///     c.log.push("queried");
///     c.log.len()
/// });
/// # let mut fut = std::pin::pin!(fut);
/// # assert_eq!(fut.as_mut().poll(&mut cx), std::task::Poll::Ready(1));
/// ```
pub trait IAsyncDisposable {
    /// `DisposeAsync()`. Implementations should be safe to call more than once.
    fn dispose_async(&mut self) -> DisposeAsyncFuture<'_>;
}

/// `await using (var x = value) { body }`: runs `body`, then awaits
/// `value.dispose_async()`, and returns the body's result.
///
/// Rust has no async drop, so if the returned future is itself dropped
/// before it completes (or `body` panics), `value` is dropped normally
/// without `dispose_async`. Implement `Drop` as a synchronous fallback when
/// that matters.
pub async fn using_async<T: IAsyncDisposable, R>(mut value: T, body: impl AsyncFnOnce(&mut T) -> R) -> R {
    let result = body(&mut value).await;
    value.dispose_async().await;
    result
}

/// A reusable flag for implementing the dispose pattern and
/// `ObjectDisposedException.ThrowIf(disposed, this)`.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct DisposedFlag(bool);

impl DisposedFlag {
    /// Marks the object disposed. Returns `true` only the first time, so
    /// `if flag.set() { release resources }` is idempotent.
    pub fn set(&mut self) -> bool {
        !std::mem::replace(&mut self.0, true)
    }
    /// Whether `dispose` has run.
    pub fn is_disposed(&self) -> bool {
        self.0
    }
    /// `ObjectDisposedException.ThrowIf(disposed, objectName)`
    pub fn throw_if_disposed(&self, object_name: &str) -> Result<()> {
        if self.0 { Err(Exception::object_disposed(object_name)) } else { Ok(()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;

    struct Res {
        disposed: DisposedFlag,
        count: Rc<Cell<u32>>,
    }
    impl IDisposable for Res {
        fn dispose(&mut self) {
            if self.disposed.set() {
                self.count.set(self.count.get() + 1);
            }
        }
    }

    #[test]
    fn using_disposes_once() {
        let count = Rc::new(Cell::new(0));
        let r = using(Res { disposed: DisposedFlag::default(), count: count.clone() }, |r| {
            r.disposed.throw_if_disposed("Res").unwrap();
            r.dispose();
            r.disposed.throw_if_disposed("Res").unwrap_err().message()
        });
        assert!(r.contains("Object name: 'Res'"));
        assert_eq!(count.get(), 1);
    }

    #[test]
    fn into_inner_skips_dispose() {
        let count = Rc::new(Cell::new(0));
        let g = Using::new(Res { disposed: DisposedFlag::default(), count: count.clone() });
        let _ = g.into_inner();
        assert_eq!(count.get(), 0);
    }
}
