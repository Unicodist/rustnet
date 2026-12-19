//! Async iterators: the equivalent of a C# `async IAsyncEnumerable<T>`
//! method with `yield return`.
//!
//! A body future receives a [`Yielder`] and awaits
//! [`Yielder::yield_return`] for every element. The returned stream polls the
//! body; each `yield_return` hands its value to the stream and suspends the
//! body until the consumer asks for the next element, exactly like the state
//! machine the C# compiler generates.
//!
//! The hand-off goes through a thread-local slot that is only set while the
//! stream is polling its own body, keyed by an identity shared between the
//! stream and its yielder. A yielder therefore can never write into a
//! different stream's slot (or one of another item type), even when async
//! iterators are nested or a yielder escapes its body.

use futures_core::Stream;
use rustnet_system::Result;
use std::cell::Cell;
use std::fmt;
use std::future::Future;
use std::marker::PhantomData;
use std::pin::Pin;
use std::ptr;
use std::sync::Arc;
use std::task::{Context, Poll};

/// The identity that ties a [`Yielder`] to the stream that created it. Its
/// heap address is unique for as long as either side holds the `Arc`.
struct Identity;

thread_local! {
    /// `(identity, slot)` of the async iterator currently polling its body on
    /// this thread, or nulls when none is.
    static CURRENT: Cell<(*const Identity, *mut ())> = const { Cell::new((ptr::null(), ptr::null_mut())) };
}

/// Restores the previous [`CURRENT`] value, also on unwind, so nested async
/// iterators and panicking bodies leave the slot consistent.
struct Restore<'a> {
    cell: &'a Cell<(*const Identity, *mut ())>,
    previous: (*const Identity, *mut ()),
}

impl Drop for Restore<'_> {
    fn drop(&mut self) {
        self.cell.set(self.previous);
    }
}

/// Polls `body` with this iterator's slot installed. Returns the element the
/// body yielded during this poll, if any, and the body's poll result.
#[inline]
fn poll_body<T, F: Future>(
    identity: &Arc<Identity>,
    body: Pin<&mut F>,
    cx: &mut Context<'_>,
) -> (Option<T>, Poll<F::Output>) {
    let mut slot: Option<T> = None;
    let id = Arc::as_ptr(identity);
    let poll = CURRENT.with(|cell| {
        let previous = cell.replace((id, ptr::from_mut(&mut slot).cast()));
        let _restore = Restore { cell, previous };
        body.poll(cx)
    });
    (slot, poll)
}

/// The handle an async iterator body uses to produce elements: C#'s
/// `yield return`. Created by [`async_enumerable`] or
/// [`try_async_enumerable`]; only usable from inside that body.
pub struct Yielder<T> {
    /// Keeps the identity's address from being reused while this lives.
    _identity: Arc<Identity>,
    /// `Arc::as_ptr(&identity)`, cached for the per-element check.
    id: *const Identity,
    _item: PhantomData<fn(T)>,
}

impl<T> Yielder<T> {
    /// `yield return value;`: hands `value` to the consumer and suspends the
    /// body until the next element is requested.
    ///
    /// # Panics
    ///
    /// Panics if awaited anywhere but inside the body of the async iterator
    /// that created this yielder (for example after moving the yielder into a
    /// spawned task).
    pub fn yield_return(&mut self, value: T) -> YieldReturn<'_, T> {
        YieldReturn { yielder: self, value: Some(value) }
    }
}

impl<T> Yielder<T> {
    fn new(identity: &Arc<Identity>) -> Self {
        Self { _identity: Arc::clone(identity), id: Arc::as_ptr(identity), _item: PhantomData }
    }
}

// SAFETY: `id` is only compared, never dereferenced; the rest is `Arc` and
// `PhantomData<fn(T)>`, which are `Send + Sync`.
unsafe impl<T> Send for Yielder<T> {}
// SAFETY: as above; `&Yielder` exposes nothing.
unsafe impl<T> Sync for Yielder<T> {}

impl<T> fmt::Debug for Yielder<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Yielder").finish_non_exhaustive()
    }
}

/// The future returned by [`Yielder::yield_return`].
#[must_use = "`yield_return` does nothing unless awaited"]
pub struct YieldReturn<'a, T> {
    yielder: &'a mut Yielder<T>,
    value: Option<T>,
}

impl<T> Unpin for YieldReturn<'_, T> {}

impl<T> Future for YieldReturn<'_, T> {
    type Output = ();

    fn poll(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<()> {
        let this = self.get_mut();
        if this.value.is_none() {
            // Second poll: the consumer took the value and asked for more.
            return Poll::Ready(());
        }
        let (id, slot) = CURRENT.with(Cell::get);
        assert!(
            ptr::eq(id, this.yielder.id),
            "yield_return was awaited outside the body of the async iterator that created the Yielder"
        );
        // SAFETY: `CURRENT` holds this identity only while `poll_body` for the
        // stream that owns it is on the stack, and that stream created the
        // yielder with the same `T`, so `slot` points to a live, exclusively
        // borrowed `Option<T>`.
        let slot = unsafe { &mut *slot.cast::<Option<T>>() };
        if slot.is_none() {
            *slot = this.value.take();
        }
        // Otherwise an earlier yield in this same poll (completed early by a
        // combinator such as `select`) already filled the slot: keep the
        // value and write it on the next poll, so nothing is overwritten.
        // No wake-up: the stream returns the element as `Ready`, and the
        // consumer polls again when it wants the next one.
        Poll::Pending
    }
}

pin_project_lite::pin_project! {
    /// The stream returned by [`async_enumerable`].
    #[must_use = "streams do nothing unless polled"]
    pub struct AsyncIterator<T, F> {
        identity: Arc<Identity>,
        #[pin]
        body: F,
        done: bool,
        _item: PhantomData<fn() -> T>,
    }
}

impl<T, F> Stream for AsyncIterator<T, F>
where
    F: Future<Output = ()>,
{
    type Item = T;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<T>> {
        let this = self.project();
        if *this.done {
            return Poll::Ready(None);
        }
        match poll_body(this.identity, this.body, cx) {
            (Some(item), poll) => {
                // The body may finish in the same poll that yielded.
                *this.done = poll.is_ready();
                Poll::Ready(Some(item))
            }
            (None, Poll::Ready(())) => {
                *this.done = true;
                Poll::Ready(None)
            }
            (None, Poll::Pending) => Poll::Pending,
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        if self.done { (0, Some(0)) } else { (0, None) }
    }
}

impl<T, F> fmt::Debug for AsyncIterator<T, F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AsyncIterator").field("done", &self.done).finish_non_exhaustive()
    }
}

pin_project_lite::pin_project! {
    /// The stream returned by [`try_async_enumerable`].
    #[must_use = "streams do nothing unless polled"]
    pub struct TryAsyncIterator<T, F> {
        identity: Arc<Identity>,
        #[pin]
        body: F,
        done: bool,
        // An error the body returned in the same poll as its last element.
        error: Option<rustnet_system::Exception>,
        _item: PhantomData<fn() -> T>,
    }
}

impl<T, F> Stream for TryAsyncIterator<T, F>
where
    F: Future<Output = Result<()>>,
{
    type Item = Result<T>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<T>>> {
        let this = self.project();
        if *this.done {
            return Poll::Ready(this.error.take().map(Err));
        }
        match poll_body(this.identity, this.body, cx) {
            (Some(item), Poll::Ready(result)) => {
                *this.done = true;
                *this.error = result.err();
                Poll::Ready(Some(Ok(item)))
            }
            (Some(item), Poll::Pending) => Poll::Ready(Some(Ok(item))),
            (None, Poll::Ready(result)) => {
                *this.done = true;
                Poll::Ready(result.err().map(Err))
            }
            (None, Poll::Pending) => Poll::Pending,
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let pending = usize::from(self.error.is_some());
        if self.done { (pending, Some(pending)) } else { (0, None) }
    }
}

impl<T, F> fmt::Debug for TryAsyncIterator<T, F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TryAsyncIterator").field("done", &self.done).finish_non_exhaustive()
    }
}

/// An async iterator: the equivalent of a C# `async IAsyncEnumerable<T>`
/// method. `body` receives a [`Yielder`] and runs lazily, from the first
/// poll, suspending at every `yield_return` until the consumer asks for the
/// next element.
///
/// ```
/// use rustnet_linq_async::prelude::*;
/// use std::time::Duration;
///
/// fn countdown(from: u32) -> impl IAsyncEnumerable<Item = u32> {
///     async_enumerable(async move |mut y| {
///         for i in (1..=from).rev() {
///             tokio::time::sleep(Duration::from_millis(1)).await;
///             y.yield_return(i).await;
///         }
///     })
/// }
///
/// # #[tokio::main(flavor = "current_thread")]
/// # async fn main() {
/// let list = countdown(3).to_list_async().await;
/// assert_eq!(list.as_read_only(), [3, 2, 1]);
/// # }
/// ```
pub fn async_enumerable<T, B, F>(body: B) -> AsyncIterator<T, F>
where
    B: FnOnce(Yielder<T>) -> F,
    F: Future<Output = ()>,
{
    let identity = Arc::new(Identity);
    let body = body(Yielder::new(&identity));
    AsyncIterator { identity, body, done: false, _item: PhantomData }
}

/// A fallible async iterator: a C# async iterator that may throw. Elements
/// are yielded as `Ok`; if the body returns an error, the stream yields it as
/// its last element, the way `await foreach` would rethrow it.
///
/// ```
/// use rustnet_linq_async::prelude::*;
/// use rustnet_system::Exception;
///
/// # #[tokio::main(flavor = "current_thread")]
/// # async fn main() {
/// let rows = try_async_enumerable(async |mut y| {
///     y.yield_return(1).await;
///     Err(Exception::invalid_operation("connection lost"))
/// });
/// let err = rows.try_to_list_async().await.unwrap_err();
/// assert_eq!(err.message(), "connection lost");
/// # }
/// ```
pub fn try_async_enumerable<T, B, F>(body: B) -> TryAsyncIterator<T, F>
where
    B: FnOnce(Yielder<T>) -> F,
    F: Future<Output = Result<()>>,
{
    let identity = Arc::new(Identity);
    let body = body(Yielder::new(&identity));
    TryAsyncIterator { identity, body, done: false, error: None, _item: PhantomData }
}

#[cfg(test)]
mod tests {
    //! Executor-free tests of the hand-off, so Miri can check the unsafe slot
    //! access (CI runs `cargo miri test -p rustnet-linq-async --lib`).
    use super::*;
    use std::task::Waker;

    fn poll_next<S: Stream + Unpin>(s: &mut S) -> Poll<Option<S::Item>> {
        Pin::new(s).poll_next(&mut Context::from_waker(Waker::noop()))
    }

    /// A future that is pending once, then ready.
    struct YieldOnce(bool);
    impl Future for YieldOnce {
        type Output = ();
        fn poll(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<()> {
            if self.0 {
                Poll::Ready(())
            } else {
                self.0 = true;
                Poll::Pending
            }
        }
    }

    #[test]
    fn yields_values_in_order_across_pending_polls() {
        let mut s = Box::pin(async_enumerable(async |mut y| {
            y.yield_return(String::from("a")).await;
            YieldOnce(false).await;
            y.yield_return(String::from("b")).await;
        }));
        assert_eq!(poll_next(&mut s), Poll::Ready(Some("a".into())));
        assert_eq!(poll_next(&mut s), Poll::Pending);
        assert_eq!(poll_next(&mut s), Poll::Ready(Some("b".into())));
        assert_eq!(poll_next(&mut s), Poll::Ready(None));
        assert_eq!(poll_next(&mut s), Poll::Ready(None));
    }

    #[test]
    fn nested_iterators_restore_the_outer_slot() {
        let mut outer = Box::pin(async_enumerable(async |mut y| {
            let mut inner = Box::pin(async_enumerable(async |mut y2| {
                y2.yield_return(vec![1u8]).await;
                y2.yield_return(vec![2u8]).await;
            }));
            loop {
                let next = std::future::poll_fn(|cx| inner.as_mut().poll_next(cx)).await;
                let Some(v) = next else { break };
                y.yield_return(v.len() as u64 * 10 + u64::from(v[0])).await;
            }
        }));
        assert_eq!(poll_next(&mut outer), Poll::Ready(Some(11)));
        assert_eq!(poll_next(&mut outer), Poll::Ready(Some(12)));
        assert_eq!(poll_next(&mut outer), Poll::Ready(None));
    }

    #[test]
    fn dropping_mid_iteration_drops_pending_state() {
        let mut s = Box::pin(async_enumerable(async |mut y| {
            let owned = String::from("held across the yield");
            y.yield_return(owned.len()).await;
            y.yield_return(owned.len() + 1).await;
        }));
        assert_eq!(poll_next(&mut s), Poll::Ready(Some(21)));
        drop(s);
    }

    #[test]
    fn try_iterator_yields_the_error_last() {
        let mut s = Box::pin(try_async_enumerable(async |mut y| {
            y.yield_return(1).await;
            Err(rustnet_system::Exception::invalid_operation("x"))
        }));
        assert!(matches!(poll_next(&mut s), Poll::Ready(Some(Ok(1)))));
        assert!(matches!(poll_next(&mut s), Poll::Ready(Some(Err(_)))));
        assert!(matches!(poll_next(&mut s), Poll::Ready(None)));
    }

    /// Completes the first future that is ready, dropping the other, like
    /// `futures::future::select`.
    async fn race<A: Future<Output = ()>, B: Future<Output = ()>>(a: A, b: B) {
        let (mut a, mut b) = (std::pin::pin!(a), std::pin::pin!(b));
        std::future::poll_fn(|cx| {
            if a.as_mut().poll(cx).is_ready() || b.as_mut().poll(cx).is_ready() {
                Poll::Ready(())
            } else {
                Poll::Pending
            }
        })
        .await;
    }

    #[test]
    fn body_finishing_in_the_yielding_poll_is_not_resumed() {
        let mut s = Box::pin(async_enumerable(async |mut y| race(y.yield_return(1), std::future::ready(())).await));
        assert_eq!(poll_next(&mut s), Poll::Ready(Some(1)));
        assert_eq!(poll_next(&mut s), Poll::Ready(None));
    }

    #[test]
    fn try_body_error_in_the_yielding_poll_is_kept() {
        let mut s = Box::pin(try_async_enumerable(async |mut y| {
            race(y.yield_return(1), std::future::ready(())).await;
            Err(rustnet_system::Exception::invalid_operation("late"))
        }));
        assert!(matches!(poll_next(&mut s), Poll::Ready(Some(Ok(1)))));
        assert!(matches!(poll_next(&mut s), Poll::Ready(Some(Err(e))) if e.message() == "late"));
        assert!(matches!(poll_next(&mut s), Poll::Ready(None)));
    }

    #[test]
    fn a_second_yield_in_one_poll_waits_instead_of_overwriting() {
        let mut s = Box::pin(async_enumerable(async |mut y| {
            race(y.yield_return(1), std::future::ready(())).await;
            y.yield_return(2).await;
        }));
        assert_eq!(poll_next(&mut s), Poll::Ready(Some(1)));
        assert_eq!(poll_next(&mut s), Poll::Ready(Some(2)));
        assert_eq!(poll_next(&mut s), Poll::Ready(None));
    }

    #[test]
    fn a_panicking_body_restores_the_slot() {
        let mut s = Box::pin(async_enumerable(async |mut y: Yielder<i32>| {
            y.yield_return(1).await;
            panic!("body failed");
        }));
        assert_eq!(poll_next(&mut s), Poll::Ready(Some(1)));
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| poll_next(&mut s)));
        assert!(caught.is_err());
        assert!(CURRENT.with(Cell::get).0.is_null(), "slot restored on unwind");
    }
}
