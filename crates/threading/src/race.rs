//! Racing an operation against a timeout and a cancellation token.

use crate::cancellation::{CancellationToken, WhenCanceled};
use crate::runtime;
use pin_project_lite::pin_project;
use rustnet_system::{Exception, Result};
use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::time::Sleep;

pin_project! {
    /// Completes with `Ok(Some(output))` when `future` does, `Ok(None)` when
    /// the timeout elapses first, and `OperationCanceledException` when the
    /// token is canceled first. A ready `future` wins ties.
    pub(crate) struct Race<F> {
        #[pin]
        future: F,
        #[pin]
        sleep: Option<Sleep>,
        cancel: Option<WhenCanceled>,
    }
}

impl<F> Race<F> {
    /// `timeout`: `None` waits forever.
    pub(crate) fn new(future: F, timeout: Option<Duration>, token: &CancellationToken) -> Self {
        Self {
            future,
            sleep: timeout.map(runtime::sleep),
            cancel: token.can_be_canceled().then(|| token.when_canceled()),
        }
    }
}

impl<F: Future> Future for Race<F> {
    type Output = Result<Option<F::Output>>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.project();
        if let Poll::Ready(output) = this.future.poll(cx) {
            return Poll::Ready(Ok(Some(output)));
        }
        if let Some(cancel) = this.cancel {
            if Pin::new(cancel).poll(cx).is_ready() {
                return Poll::Ready(Err(Exception::operation_canceled()));
            }
        }
        if let Some(sleep) = this.sleep.as_pin_mut() {
            if sleep.poll(cx).is_ready() {
                return Poll::Ready(Ok(None));
            }
        }
        Poll::Pending
    }
}
