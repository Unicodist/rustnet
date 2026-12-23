//! Small async helpers.

use std::future::Future;
use std::pin::pin;
use std::task::Poll;

use rustnet_system::{Exception, Result};
use rustnet_threading::CancellationToken;

/// Runs `future` until it completes or `token` is canceled, in which case
/// the future is dropped and `OperationCanceledException` is returned (the
/// exception .NET throws for a caller's token).
pub(crate) async fn cancellable<T>(future: impl Future<Output = Result<T>>, token: &CancellationToken) -> Result<T> {
    if !token.can_be_canceled() {
        return future.await;
    }
    if token.is_cancellation_requested() {
        return Err(Exception::task_canceled());
    }
    let mut future = pin!(future);
    let mut canceled = pin!(token.when_canceled());
    std::future::poll_fn(|cx| {
        if let Poll::Ready(r) = future.as_mut().poll(cx) {
            return Poll::Ready(r);
        }
        match canceled.as_mut().poll(cx) {
            Poll::Ready(()) => Poll::Ready(Err(Exception::task_canceled())),
            Poll::Pending => Poll::Pending,
        }
    })
    .await
}
