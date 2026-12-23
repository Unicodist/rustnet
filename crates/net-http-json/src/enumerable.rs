//! `IAsyncEnumerable<T>` over a JSON array.

use std::fmt;
use std::future::Future;
use std::marker::PhantomData;
use std::pin::Pin;
use std::task::{Context, Poll, ready};

use futures_core::Stream;
use rustnet_net_http::{HttpContentStream, HttpRequestError, http_request_exception};
use rustnet_system::{Decoder, Encoding, Exception, Result};
use rustnet_threading::{CancellationToken, WhenCanceled};
use serde::de::DeserializeOwned;

use crate::array::{ArraySplitter, Step};
use crate::error::from_slice;

type Opening<'a> = Pin<Box<dyn Future<Output = Result<(HttpContentStream, Option<Encoding>)>> + Send + 'a>>;

enum Source<'a> {
    Opening(Opening<'a>),
    Reading(HttpContentStream, Option<Decoder>),
    /// The body has ended; what is left is in the splitter.
    Ended,
    /// Everything was returned, or an error was.
    Done,
}

/// The elements of a JSON array, each read as soon as it has arrived: what
/// `GetFromJsonAsAsyncEnumerable` and `ReadFromJsonAsAsyncEnumerable` return.
///
/// It is a [`Stream`] of `Result<T>`, so the `System.Linq.AsyncEnumerable`
/// operators apply; [`move_next_async`](Self::move_next_async) reads it
/// without any trait in scope. The first error ends it.
#[must_use = "nothing is read until it is enumerated"]
pub struct JsonAsyncEnumerable<'a, T> {
    source: Source<'a>,
    canceled: Option<WhenCanceled>,
    splitter: ArraySplitter,
    /// The most bytes one element may have.
    max_element_size: usize,
    _element: PhantomData<fn() -> T>,
}

impl<'a, T: DeserializeOwned> JsonAsyncEnumerable<'a, T> {
    pub(crate) fn new(
        open: impl Future<Output = Result<(HttpContentStream, Option<Encoding>)>> + Send + 'a,
        max_element_size: usize,
        cancellation_token: &CancellationToken,
    ) -> Self {
        JsonAsyncEnumerable {
            source: Source::Opening(Box::pin(open)),
            canceled: cancellation_token.can_be_canceled().then(|| cancellation_token.when_canceled()),
            splitter: ArraySplitter::new(),
            max_element_size,
            _element: PhantomData,
        }
    }

    /// `await enumerator.MoveNextAsync()` then `Current`: the next element,
    /// or `None` after the last one. Fails with `JsonException` if the text
    /// is not a JSON array or an element is not a `T`, and with
    /// `HttpRequestException` or `IOException` if the body can't be read.
    pub async fn move_next_async(&mut self) -> Result<Option<T>> {
        std::future::poll_fn(|cx| self.poll_element(cx)).await
    }

    fn poll_element(&mut self, cx: &mut Context<'_>) -> Poll<Result<Option<T>>> {
        if matches!(self.source, Source::Done) {
            return Poll::Ready(Ok(None));
        }
        if let Some(canceled) = &mut self.canceled {
            if Pin::new(canceled).poll(cx).is_ready() {
                self.source = Source::Done;
                return Poll::Ready(Err(Exception::task_canceled()));
            }
        }
        let result = ready!(self.poll_open(cx));
        if !matches!(result, Ok(Some(_))) {
            // Drops the connection too.
            self.source = Source::Done;
        }
        Poll::Ready(result)
    }

    fn poll_open(&mut self, cx: &mut Context<'_>) -> Poll<Result<Option<T>>> {
        loop {
            match &mut self.source {
                Source::Opening(open) => {
                    let (stream, encoding) = ready!(open.as_mut().poll(cx))?;
                    self.source = Source::Reading(stream, encoding.map(|e| e.get_decoder()));
                    continue;
                }
                Source::Done => return Poll::Ready(Ok(None)),
                Source::Reading(..) | Source::Ended => {}
            }
            match self.splitter.step(matches!(self.source, Source::Ended))? {
                Step::End => return Poll::Ready(Ok(None)),
                Step::Element(e) if e.range.len() > self.max_element_size => {
                    return Poll::Ready(Err(too_large(self.max_element_size)));
                }
                Step::Element(e) => {
                    let json = &self.splitter.text()[e.range];
                    return Poll::Ready(from_slice(json, || format!("$[{}]", e.index), e.start).map(Some));
                }
                Step::More if self.splitter.pending() > self.max_element_size => {
                    return Poll::Ready(Err(too_large(self.max_element_size)));
                }
                Step::More => {}
            }
            let Source::Reading(stream, decoder) = &mut self.source else {
                unreachable!("the splitter needs no more text once it has all")
            };
            let chunk = ready!(Pin::new(stream).poll_next(cx)).transpose()?;
            match decoder {
                None => self.splitter.push(chunk.as_deref().unwrap_or_default()),
                Some(decoder) => {
                    let mut text = String::new();
                    decoder.get_chars(chunk.as_deref().unwrap_or_default(), &mut text, chunk.is_none());
                    self.splitter.push(text.as_bytes());
                }
            }
            if chunk.is_none() {
                self.source = Source::Ended;
            }
        }
    }
}

fn too_large(max: usize) -> Exception {
    http_request_exception(
        HttpRequestError::ConfigurationLimitExceeded,
        format!("Cannot write more bytes to the buffer than the configured maximum buffer size: {max}."),
        None,
        None,
    )
}

impl<T: DeserializeOwned> Stream for JsonAsyncEnumerable<'_, T> {
    type Item = Result<T>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<T>>> {
        self.get_mut().poll_element(cx).map(Result::transpose)
    }
}

impl<T> fmt::Debug for JsonAsyncEnumerable<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = match self.source {
            Source::Opening(_) => "Opening",
            Source::Reading(..) => "Reading",
            Source::Ended => "Ended",
            Source::Done => "Done",
        };
        f.debug_struct("JsonAsyncEnumerable").field("state", &state).finish_non_exhaustive()
    }
}
