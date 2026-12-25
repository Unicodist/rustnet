//! The bodies that pass between a client and the application.

use bytes::Bytes;
use futures_core::Stream;
use http_body::{Body, Frame, SizeHint};
use rustnet_net_http::HttpContentStream;
use rustnet_system::{Exception, Result};
use std::collections::VecDeque;
use std::pin::Pin;
use std::task::{Context, Poll, ready};
use tokio::sync::mpsc;

/// The content of a request, read by the application as the client makes it.
pub(crate) struct RequestStream(pub HttpContentStream);

impl Body for RequestStream {
    type Data = Bytes;
    type Error = Exception;

    fn poll_frame(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<Frame<Bytes>>>> {
        Pin::new(&mut self.0).poll_next(cx).map_ok(Frame::data)
    }
}

/// A piece of a response, or `None` once it is complete. A channel that
/// closes without it belongs to a response that broke off.
pub(crate) type Part = Result<Option<Bytes>>;

/// The body of a response, sent by the task that runs the application.
/// Dropping it tells the application that the client has gone.
pub(crate) struct ResponseStream {
    /// What there was when the response started.
    pub ready: VecDeque<Bytes>,
    /// What comes after that, until it has ended.
    pub rest: Option<mpsc::Receiver<Part>>,
}

impl Body for ResponseStream {
    type Data = Bytes;
    type Error = Exception;

    fn poll_frame(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<Frame<Bytes>>>> {
        if let Some(chunk) = self.ready.pop_front() {
            return Poll::Ready(Some(Ok(Frame::data(chunk))));
        }
        let Some(rest) = &mut self.rest else { return Poll::Ready(None) };
        let part = ready!(rest.poll_recv(cx)).unwrap_or_else(|| Err(server_stopped()));
        if !matches!(part, Ok(Some(_))) {
            self.rest = None;
        }
        Poll::Ready(part.transpose().map(|part| part.map(Frame::data)))
    }

    fn is_end_stream(&self) -> bool {
        self.ready.is_empty() && self.rest.is_none()
    }

    fn size_hint(&self) -> SizeHint {
        let ready = self.ready.iter().map(|chunk| chunk.len() as u64).sum();
        if self.rest.is_none() {
            return SizeHint::with_exact(ready);
        }
        let mut hint = SizeHint::new();
        hint.set_lower(ready);
        hint
    }
}

pub(crate) fn server_stopped() -> Exception {
    Exception::io("The test server stopped before the response was complete.")
}
