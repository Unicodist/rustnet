//! `IAsyncEnumerable`: the elements of a query one after the other.

use std::fmt;
use std::future::{Future, poll_fn};
use std::pin::Pin;
use std::task::{Context, Poll, ready};
use std::vec;

use futures_core::Stream;
use rustnet_system::Result;

use super::conversion::RowConverter;
use super::element::{Data, Layout, QueryResult, QueryTrackingBehavior, Rows};
use super::queryable::Queryable;
use crate::context::OwnedOperation;
use crate::storage::IRowReader;

/// Reads the next elements, or `None` at the end.
type NextPart<R> = Pin<Box<dyn Future<Output = Result<Option<Part<R>>>> + Send>>;

/// `IAsyncEnumerable<T>`: the elements of a query, which are read while they
/// are used; see
/// [`as_async_enumerable`](Queryable::as_async_enumerable).
///
/// The query starts when the first element is asked for, and stops when this is
/// dropped. After an error, there are no more elements.
#[must_use = "a query does nothing until its elements are asked for"]
pub struct AsyncEnumerable<R> {
    /// Those that have been read.
    elements: vec::IntoIter<R>,
    /// Reads the next ones. `None` at the end.
    next: Option<NextPart<R>>,
}

/// Some elements, and what reads those after them.
struct Part<R> {
    elements: Vec<R>,
    next: Option<NextPart<R>>,
}

/// A query that runs.
struct Cursor {
    // Dropped in this order: the query ends before the context is free.
    reader: Box<dyn IRowReader>,
    operation: OwnedOperation,
    layout: Layout,
    converter: RowConverter,
}

impl Cursor {
    /// Boxed, because the result has the future for the next elements.
    fn read<T: QueryResult, M: QueryTrackingBehavior>(mut self) -> NextPart<M::Result<T>> {
        Box::pin(async move {
            let Some(mut rows) = self.reader.read().await? else { return Ok(None) };
            self.converter.convert(&mut rows)?;
            let data = Data::new(&self.layout, rows)?;
            let elements = M::read::<T>(Rows { context: &self.operation.0, data })?;
            Ok(Some(Part { elements, next: Some(self.read::<T, M>()) }))
        })
    }
}

async fn start<T: QueryResult, M: QueryTrackingBehavior>(query: Queryable<T, M>) -> Result<Option<Part<M::Result<T>>>> {
    query.check_context()?;
    let layout = T::layout(query.context.model())?;
    if !query.includes.is_empty() || layout.has_owned() {
        let elements = query.context.read::<T, M>(&query.query, &query.includes, query.filters(), &query.token).await?;
        return Ok(Some(Part { elements, next: None }));
    }
    query.token.throw_if_cancellation_requested()?;
    let filtered = query.filters().apply(&query.query)?;
    let operation = query.context.clone().begin_owned_operation()?;
    let translated = filtered.translated()?;
    let reader = query.context.database.read(&translated.query, &query.token).await?;
    Cursor { reader, operation, layout, converter: translated.rows }.read::<T, M>().await
}

impl<R: Send + 'static> AsyncEnumerable<R> {
    pub(super) fn new<T: QueryResult, M: QueryTrackingBehavior<Result<T> = R>>(query: Queryable<T, M>) -> Self {
        Self { elements: Vec::new().into_iter(), next: Some(Box::pin(start(query))) }
    }

    /// `MoveNextAsync()` and `Current`: the next element, or `None` at the end.
    ///
    /// The same as `next_async` of `IAsyncEnumerable` in `rustnet-linq-async`.
    pub async fn next_async(&mut self) -> Option<Result<R>> {
        poll_fn(|cx| self.poll(cx)).await
    }
}

impl<R> AsyncEnumerable<R> {
    fn poll(&mut self, cx: &mut Context<'_>) -> Poll<Option<Result<R>>> {
        loop {
            if let Some(element) = self.elements.next() {
                return Poll::Ready(Some(Ok(element)));
            }
            let Some(next) = &mut self.next else { return Poll::Ready(None) };
            let part = ready!(next.as_mut().poll(cx));
            // Also drops what the query needs, if this is the end.
            self.next = None;
            match part {
                Ok(Some(part)) => {
                    self.elements = part.elements.into_iter();
                    self.next = part.next;
                }
                Ok(None) => return Poll::Ready(None),
                Err(error) => return Poll::Ready(Some(Err(error))),
            }
        }
    }
}

impl<R> Unpin for AsyncEnumerable<R> {}

impl<R> Stream for AsyncEnumerable<R> {
    type Item = Result<R>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<R>>> {
        self.get_mut().poll(cx)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.elements.len(), if self.next.is_none() { Some(self.elements.len()) } else { None })
    }
}

impl<R> fmt::Debug for AsyncEnumerable<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AsyncEnumerable").field("is_ended", &self.next.is_none()).finish_non_exhaustive()
    }
}
