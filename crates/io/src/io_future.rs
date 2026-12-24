//! [`IoFuture`]: what the asynchronous stream, reader and writer members return.

use rustnet_system::{Exception, Result};
use rustnet_threading::{CancellationToken, Task, WhenCanceled};
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};

/// The result of an asynchronous I/O member: a `ValueTask<T>` that may borrow
/// the stream and the buffer it works on.
///
/// An operation that can finish from memory (a buffered read, a
/// `MemoryStream`) is done when the method returns, and awaiting it costs no
/// allocation. The rest of an operation runs while the future is awaited, so
/// unlike a [`Task`](rustnet_threading::Task), it does not make progress on
/// its own: await it.
///
/// Dropping the future abandons the operation, which is also what canceling
/// its token does. A [`FileStream`](crate::FileStream) stays usable after
/// that, and an abandoned read loses no data.
///
/// ```
/// use rustnet_io::{IoFuture, MemoryStream, Stream};
/// use rustnet_threading::{CancellationToken, Task};
///
/// # Task::run(async {
/// let mut stream = MemoryStream::from(&b"abc"[..]);
/// let mut buffer = [0u8; 2];
/// let read: IoFuture<'_, usize> = stream.read_async(&mut buffer);
/// assert!(read.is_completed());
/// assert_eq!(read.await?, 2);
///
/// let canceled = CancellationToken::new(true);
/// assert!(stream.read_async_with_token(&mut buffer, &canceled).await.is_err());
/// # Ok(()) }).result().unwrap();
/// ```
#[must_use = "an I/O operation may not run until its future is awaited"]
pub struct IoFuture<'a, T> {
    repr: Repr<'a, T>,
    cancel: Option<WhenCanceled>,
    /// Further tokens, when `with_token` is chained.
    more_cancel: Vec<WhenCanceled>,
}

enum Repr<'a, T> {
    /// Finished; `None` once the result was taken.
    Ready(Option<Result<T>>),
    Pending(Pin<Box<dyn Future<Output = Result<T>> + Send + 'a>>),
}

impl<'a, T> IoFuture<'a, T> {
    /// An operation that `future` carries out, for implementing
    /// [`Stream::read_async`](crate::Stream::read_async) and its siblings.
    pub fn new(future: impl Future<Output = Result<T>> + Send + 'a) -> Self {
        Self { repr: Repr::Pending(Box::pin(future)), cancel: None, more_cancel: Vec::new() }
    }

    /// An operation that has already finished.
    pub fn from_result(result: Result<T>) -> Self {
        Self { repr: Repr::Ready(Some(result)), cancel: None, more_cancel: Vec::new() }
    }

    /// An operation that has already failed: `ValueTask.FromException(exception)`.
    pub fn from_exception(exception: Exception) -> Self {
        Self::from_result(Err(exception))
    }

    /// An operation that was canceled before it started: `ValueTask.FromCanceled(token)`.
    pub fn from_canceled() -> Self {
        Self::from_exception(Exception::task_canceled())
    }

    /// Whether the operation has already finished, so that awaiting it does
    /// not wait.
    pub fn is_completed(&self) -> bool {
        matches!(self.repr, Repr::Ready(_))
    }

    /// Makes the operation fail with `TaskCanceledException` when `token` is
    /// canceled before it finishes. This is what the `_with_token` members
    /// do; use it for members that have no such overload. Called again, it
    /// adds a token to the earlier ones.
    pub fn with_token(mut self, token: &CancellationToken) -> Self {
        if !self.is_completed() {
            if token.is_cancellation_requested() {
                return Self::from_canceled();
            }
            if token.can_be_canceled() {
                if let Some(earlier) = self.cancel.replace(token.when_canceled()) {
                    self.more_cancel.push(earlier);
                }
            }
        }
        self
    }
}

// The pending future is boxed and a result is only moved out, never pinned.
impl<T> Unpin for IoFuture<'_, T> {}

impl<T> Future for IoFuture<'_, T> {
    type Output = Result<T>;

    /// # Panics
    ///
    /// Panics if polled again after it returned `Ready`.
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<T>> {
        let this = self.get_mut();
        let result = match &mut this.repr {
            Repr::Ready(result) => return Poll::Ready(result.take().expect("an IoFuture can be awaited once")),
            Repr::Pending(future) => match future.as_mut().poll(cx) {
                Poll::Ready(result) => result,
                Poll::Pending => {
                    // Poll every token, so that each one can wake this future.
                    let mut canceled = false;
                    for cancel in this.cancel.iter_mut().chain(&mut this.more_cancel) {
                        canceled |= Pin::new(cancel).poll(cx).is_ready();
                    }
                    if !canceled {
                        return Poll::Pending;
                    }
                    Err(Exception::task_canceled())
                }
            },
        };
        this.repr = Repr::Ready(None);
        this.cancel = None;
        this.more_cancel.clear();
        Poll::Ready(result)
    }
}

impl<T> fmt::Debug for IoFuture<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IoFuture").field("is_completed", &self.is_completed()).finish()
    }
}

/// Lets other work, and a cancellation, in between the steps of a loop whose
/// steps may all finish without waiting.
#[derive(Default)]
pub(crate) struct Cooperate(u32);

impl Cooperate {
    /// Call once per step.
    pub(crate) async fn step(&mut self) {
        self.0 += 1;
        if self.0 % 32 == 0 {
            Task::yield_().await;
        }
    }
}
