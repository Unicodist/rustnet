//! The `System.Linq.AsyncEnumerable` operators.

use crate::adapters::{
    Buffered, Chunk, Concat, DefaultIfEmpty, FromIter, OfType, Select, SelectAwait, SelectMany, SelectManyIter,
    SelectWithIndex, Skip, SkipWhile, Take, TakeWhile, Where, WhereAwait, WhereWithIndex, Zip,
};
use crate::{OrderedAsyncEnumerable, async_enumerable};
use futures_core::Stream;
use rustnet_collections::{Dictionary, HashSet, List};
use rustnet_linq::{Averageable, Grouping, IEnumerable, Lookup, RangeIterator};
use rustnet_system::{Exception, Result};
use std::cmp::Ordering;
use std::collections::HashSet as StdHashSet;
use std::convert::Infallible;
use std::fmt::{self, Debug};
use std::future::Future;
use std::hash::Hash;
use std::iter::Sum;
use std::ops::ControlFlow;
use std::pin::{Pin, pin};
use std::task::{Context, Poll, ready};

fn no_elements() -> Exception {
    Exception::invalid_operation("Sequence contains no elements")
}
fn no_match() -> Exception {
    Exception::invalid_operation("Sequence contains no matching element")
}
fn more_than_one() -> Exception {
    Exception::invalid_operation("Sequence contains more than one element")
}
fn more_than_one_match() -> Exception {
    Exception::invalid_operation("Sequence contains more than one matching element")
}
fn index_out_of_range() -> Exception {
    Exception::argument_out_of_range(
        "index",
        "Index was out of range. Must be non-negative and less than the size of the collection.",
    )
}

/// The future returned by [`IAsyncEnumerable::next_async`]: one
/// `MoveNextAsync()` + `Current`.
#[must_use = "futures do nothing unless awaited"]
pub struct NextAsync<'a, S: ?Sized> {
    stream: Pin<&'a mut S>,
}

impl<S: ?Sized> Unpin for NextAsync<'_, S> {}

impl<S: Stream + ?Sized> Future for NextAsync<'_, S> {
    type Output = Option<S::Item>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<S::Item>> {
        self.stream.as_mut().poll_next(cx)
    }
}

impl<S: ?Sized> Debug for NextAsync<'_, S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NextAsync").finish_non_exhaustive()
    }
}

/// Awaits the next element of a pinned stream.
fn next<S: Stream + ?Sized>(stream: Pin<&mut S>) -> NextAsync<'_, S> {
    NextAsync { stream }
}

/// Folds a stream with early exit. The hot loop runs inside a single
/// `poll`, so a run of ready elements costs no `await` round trips.
async fn fold_while<S, A, B>(
    source: S,
    init: A,
    mut f: impl FnMut(A, S::Item) -> ControlFlow<B, A>,
) -> ControlFlow<B, A>
where
    S: Stream,
{
    let mut s = pin!(source);
    let mut acc = Some(init);
    std::future::poll_fn(move |cx| {
        loop {
            let Some(x) = ready!(s.as_mut().poll_next(cx)) else {
                return Poll::Ready(ControlFlow::Continue(acc.take().expect("polled after completion")));
            };
            match f(acc.take().expect("polled after completion"), x) {
                ControlFlow::Continue(a) => acc = Some(a),
                ControlFlow::Break(b) => return Poll::Ready(ControlFlow::Break(b)),
            }
        }
    })
    .await
}

/// Folds the whole stream.
async fn fold<S: Stream, A>(source: S, init: A, mut f: impl FnMut(A, S::Item) -> A) -> A {
    match fold_while(source, init, |a, x| ControlFlow::<Infallible, A>::Continue(f(a, x))).await {
        ControlFlow::Continue(a) => a,
    }
}

/// The first element matching `predicate`, stopping the source there.
async fn find<S: Stream>(source: S, mut predicate: impl FnMut(&S::Item) -> bool) -> Option<S::Item> {
    match fold_while(source, (), |(), x| if predicate(&x) { ControlFlow::Break(x) } else { ControlFlow::Continue(()) })
        .await
    {
        ControlFlow::Break(x) => Some(x),
        ControlFlow::Continue(()) => None,
    }
}

/// Drains a stream into a `Vec`, reserving its lower size bound up front.
async fn drain<S: Stream>(source: S) -> Vec<S::Item> {
    let capacity = source.size_hint().0;
    fold(source, Vec::with_capacity(capacity), |mut v, x| {
        v.push(x);
        v
    })
    .await
}

/// `IAsyncEnumerable<T>` with the `System.Linq.AsyncEnumerable` operators.
/// Implemented for every [`Stream`], so it applies to async iterators
/// ([`async_enumerable`]), channel readers
/// (`ChannelReader::read_all_async`), and any `futures`/`tokio-stream`
/// stream.
///
/// Intermediate operators (`where_`, `select`, `take`, `order_by`, ...) are
/// lazy and return streams; nothing runs until the result is enumerated.
/// Terminal operators end in `_async` (`to_list_async`, `first_async`,
/// `count_async`, ...) and return futures, like .NET's `ToListAsync`.
///
/// Operators with an async callback take a closure returning a future and
/// get an `_await` suffix (`select_await`, `where_await`): .NET's
/// `Select(Func<T, CancellationToken, ValueTask<R>>)` overloads. They run one
/// callback at a time, in order.
///
/// Operators that throw in .NET return `rustnet_system::Result`.
pub trait IAsyncEnumerable: Stream + Sized {
    // ----- Enumeration -----

    /// `await enumerator.MoveNextAsync()` then `Current`: the next element,
    /// or `None` at the end. Needs an `Unpin` stream; pin others first with
    /// `std::pin::pin!`.
    ///
    /// ```
    /// # use rustnet_linq_async::prelude::*;
    /// # #[tokio::main(flavor = "current_thread")] async fn main() {
    /// let mut numbers = AsyncEnumerable::range(1, 3);
    /// while let Some(n) = numbers.next_async().await {
    ///     println!("{n}");
    /// }
    /// # }
    /// ```
    fn next_async(&mut self) -> NextAsync<'_, Self>
    where
        Self: Unpin,
    {
        NextAsync { stream: Pin::new(self) }
    }

    /// `WithCancellation(token)`: the elements as `Ok`, ending with an
    /// `Err(OperationCanceledException)` once `token` is canceled, which is
    /// what `await foreach` over `WithCancellation` throws. The token is
    /// checked before every element and also wakes a waiting consumer.
    ///
    /// Pair with the `try_` operators to stop at the cancellation:
    /// `stream.with_cancellation(&token).try_to_list_async().await?`.
    #[cfg(feature = "threading")]
    fn with_cancellation(
        self,
        token: &rustnet_threading::CancellationToken,
    ) -> crate::adapters::WithCancellation<Self> {
        crate::adapters::WithCancellation { source: self, token: token.clone(), canceled: None, done: false }
    }

    // ----- Filtering and projection -----

    /// `Where(predicate)`
    fn where_<P>(self, predicate: P) -> Where<Self, P>
    where
        P: FnMut(&Self::Item) -> bool,
    {
        Where { source: self, predicate }
    }

    /// `Where((x, index) => ...)`
    fn where_with_index<P>(self, predicate: P) -> WhereWithIndex<Self, P>
    where
        P: FnMut(&Self::Item, usize) -> bool,
    {
        WhereWithIndex { source: self, predicate, index: 0 }
    }

    /// `Where(async (x, ct) => ...)`: an async predicate.
    fn where_await<P, Fut>(self, predicate: P) -> WhereAwait<Self, P, Fut>
    where
        P: FnMut(&Self::Item) -> Fut,
        Fut: Future<Output = bool>,
    {
        WhereAwait { source: self, predicate, pending: None, item: None }
    }

    /// `Select(selector)`
    fn select<B, F>(self, selector: F) -> Select<Self, F>
    where
        F: FnMut(Self::Item) -> B,
    {
        Select { source: self, selector }
    }

    /// `Select((x, index) => ...)`
    fn select_with_index<B, F>(self, selector: F) -> SelectWithIndex<Self, F>
    where
        F: FnMut(Self::Item, usize) -> B,
    {
        SelectWithIndex { source: self, selector, index: 0 }
    }

    /// `Select(async (x, ct) => ...)`: an async selector.
    fn select_await<F, Fut>(self, selector: F) -> SelectAwait<Self, F, Fut>
    where
        F: FnMut(Self::Item) -> Fut,
        Fut: Future,
    {
        SelectAwait { source: self, selector, pending: None }
    }

    /// `SelectMany(x => IAsyncEnumerable<R>)`: projects each element to an
    /// async sequence and flattens them in order.
    fn select_many<U, F>(self, selector: F) -> SelectMany<Self, F, U>
    where
        F: FnMut(Self::Item) -> U,
        U: Stream,
    {
        SelectMany { source: self, selector, inner: None }
    }

    /// `SelectMany(x => IEnumerable<R>)`: projects each element to a
    /// synchronous sequence and flattens them in order.
    fn select_many_iter<I, F>(self, selector: F) -> SelectManyIter<Self, F, I>
    where
        F: FnMut(Self::Item) -> I,
        I: IntoIterator,
    {
        SelectManyIter { source: self, selector, inner: None }
    }

    /// `OfType<T>()` / `Cast<T>()`: keeps the elements `selector` maps to
    /// `Some`, like `x is T t`.
    fn of_type<B, F>(self, selector: F) -> OfType<Self, F>
    where
        F: FnMut(Self::Item) -> Option<B>,
    {
        OfType { source: self, selector }
    }

    // ----- Partitioning -----

    /// `Take(count)`
    fn take(self, count: usize) -> Take<Self> {
        Take { source: self, remaining: count }
    }

    /// `Skip(count)`
    fn skip(self, count: usize) -> Skip<Self> {
        Skip { source: self, remaining: count }
    }

    /// `TakeWhile(predicate)`
    fn take_while<P>(self, predicate: P) -> TakeWhile<Self, P>
    where
        P: FnMut(&Self::Item) -> bool,
    {
        TakeWhile { source: self, predicate, done: false }
    }

    /// `SkipWhile(predicate)`
    fn skip_while<P>(self, predicate: P) -> SkipWhile<Self, P>
    where
        P: FnMut(&Self::Item) -> bool,
    {
        SkipWhile { source: self, predicate, skipping: true }
    }

    /// `TakeWhile(async (x, ct) => ...)`
    fn take_while_await<P, Fut>(self, mut predicate: P) -> impl Stream<Item = Self::Item>
    where
        P: FnMut(&Self::Item) -> Fut,
        Fut: Future<Output = bool>,
    {
        async_enumerable(async move |mut y| {
            let mut s = pin!(self);
            while let Some(x) = next(s.as_mut()).await {
                if !predicate(&x).await {
                    break;
                }
                y.yield_return(x).await;
            }
        })
    }

    /// `SkipWhile(async (x, ct) => ...)`
    fn skip_while_await<P, Fut>(self, mut predicate: P) -> impl Stream<Item = Self::Item>
    where
        P: FnMut(&Self::Item) -> Fut,
        Fut: Future<Output = bool>,
    {
        async_enumerable(async move |mut y| {
            let mut s = pin!(self);
            while let Some(x) = next(s.as_mut()).await {
                if !predicate(&x).await {
                    y.yield_return(x).await;
                    break;
                }
            }
            while let Some(x) = next(s.as_mut()).await {
                y.yield_return(x).await;
            }
        })
    }

    /// `TakeLast(count)`: buffers the whole sequence.
    fn take_last(self, count: usize) -> impl Stream<Item = Self::Item> {
        Buffered::new(self, move |mut v: Vec<Self::Item>| {
            let start = v.len().saturating_sub(count);
            v.drain(..start);
            v.into_iter()
        })
    }

    /// `SkipLast(count)`: buffers the whole sequence.
    fn skip_last(self, count: usize) -> impl Stream<Item = Self::Item> {
        Buffered::new(self, move |mut v: Vec<Self::Item>| {
            v.truncate(v.len().saturating_sub(count));
            v.into_iter()
        })
    }

    /// `Chunk(size)`: arrays of up to `size` elements.
    ///
    /// # Panics
    ///
    /// Panics with .NET's `ArgumentOutOfRangeException` message when `size` is 0.
    fn chunk(self, size: usize) -> Chunk<Self> {
        assert!(size > 0, "{}", Exception::argument_out_of_range("size", "size must be greater than zero."));
        Chunk { source: self, size, buffer: Vec::new(), done: false }
    }

    // ----- Concatenation -----

    /// `Concat(second)`
    fn concat<S>(self, second: S) -> Concat<Self, S>
    where
        S: Stream<Item = Self::Item>,
    {
        Concat { first: self, second, first_done: false }
    }

    /// `Append(element)`
    fn append(self, element: Self::Item) -> Concat<Self, FromIter<std::iter::Once<Self::Item>>> {
        self.concat(FromIter { iter: std::iter::once(element) })
    }

    /// `Prepend(element)`
    fn prepend(self, element: Self::Item) -> Concat<FromIter<std::iter::Once<Self::Item>>, Self> {
        Concat { first: FromIter { iter: std::iter::once(element) }, second: self, first_done: false }
    }

    /// `Zip(second)`: pairs, ending with the shorter sequence.
    fn zip<S>(self, second: S) -> Zip<Self, S>
    where
        S: Stream,
    {
        Zip { first: self, second, pending: None, done: false }
    }

    /// `DefaultIfEmpty()`
    fn default_if_empty(self) -> DefaultIfEmpty<Self>
    where
        Self::Item: Default,
    {
        self.default_if_empty_with(Default::default())
    }

    /// `DefaultIfEmpty(defaultValue)`
    fn default_if_empty_with(self, default_value: Self::Item) -> DefaultIfEmpty<Self> {
        DefaultIfEmpty { source: self, default: Some(default_value), done: false }
    }

    /// `Reverse()`: buffers the whole sequence.
    fn reverse(self) -> impl Stream<Item = Self::Item> {
        Buffered::new(self, |v: Vec<Self::Item>| v.into_iter().rev())
    }

    // ----- Set operators -----

    /// `Distinct()`: lazy, keeps the first occurrence.
    fn distinct(self) -> Where<Self, impl FnMut(&Self::Item) -> bool>
    where
        Self::Item: Eq + Hash + Clone,
    {
        let mut seen = StdHashSet::new();
        self.where_(move |x: &Self::Item| seen.insert(x.clone()))
    }

    /// `DistinctBy(keySelector)`
    fn distinct_by<K, F>(self, mut key_selector: F) -> Where<Self, impl FnMut(&Self::Item) -> bool>
    where
        K: Eq + Hash,
        F: FnMut(&Self::Item) -> K,
    {
        let mut seen = StdHashSet::new();
        self.where_(move |x: &Self::Item| seen.insert(key_selector(x)))
    }

    /// `Union(second)`: the distinct elements of both, first-seen order.
    fn union<S>(self, second: S) -> impl Stream<Item = Self::Item>
    where
        S: Stream<Item = Self::Item>,
        Self::Item: Eq + Hash + Clone,
    {
        self.concat(second).distinct()
    }

    /// `Intersect(second)`: the distinct elements of `self` that are also in
    /// `second`. `second` is buffered when enumeration starts.
    fn intersect<S>(self, second: S) -> impl Stream<Item = Self::Item>
    where
        S: Stream<Item = Self::Item>,
        Self::Item: Eq + Hash,
    {
        async_enumerable(async move |mut y| {
            let mut set: StdHashSet<Self::Item> = drain(second).await.into_iter().collect();
            let mut s = pin!(self);
            while let Some(x) = next(s.as_mut()).await {
                if set.remove(&x) {
                    y.yield_return(x).await;
                }
            }
        })
    }

    /// `Except(second)`: the distinct elements of `self` that are not in
    /// `second`. `second` is buffered when enumeration starts.
    fn except<S>(self, second: S) -> impl Stream<Item = Self::Item>
    where
        S: Stream<Item = Self::Item>,
        Self::Item: Eq + Hash + Clone,
    {
        async_enumerable(async move |mut y| {
            let mut set: StdHashSet<Self::Item> = drain(second).await.into_iter().collect();
            let mut s = pin!(self);
            while let Some(x) = next(s.as_mut()).await {
                if set.insert(x.clone()) {
                    y.yield_return(x).await;
                }
            }
        })
    }

    // ----- Ordering -----

    /// `OrderBy(keySelector)`: a stable sort, run on the first poll.
    fn order_by<K, F>(
        self,
        key_selector: F,
    ) -> OrderedAsyncEnumerable<Self, impl Fn(&Self::Item, &Self::Item) -> Ordering>
    where
        K: Ord,
        F: Fn(&Self::Item) -> K,
    {
        OrderedAsyncEnumerable::new(self, move |a: &Self::Item, b: &Self::Item| key_selector(a).cmp(&key_selector(b)))
    }

    /// `OrderByDescending(keySelector)`
    fn order_by_descending<K, F>(
        self,
        key_selector: F,
    ) -> OrderedAsyncEnumerable<Self, impl Fn(&Self::Item, &Self::Item) -> Ordering>
    where
        K: Ord,
        F: Fn(&Self::Item) -> K,
    {
        OrderedAsyncEnumerable::new(self, move |a: &Self::Item, b: &Self::Item| key_selector(b).cmp(&key_selector(a)))
    }

    /// `OrderBy(x => x, comparer)` expressed as a comparison delegate.
    fn order_by_comparer<C>(self, comparer: C) -> OrderedAsyncEnumerable<Self, C>
    where
        C: Fn(&Self::Item, &Self::Item) -> Ordering,
    {
        OrderedAsyncEnumerable::new(self, comparer)
    }

    /// `Order()`
    fn order(self) -> OrderedAsyncEnumerable<Self, impl Fn(&Self::Item, &Self::Item) -> Ordering>
    where
        Self::Item: Ord,
    {
        OrderedAsyncEnumerable::new(self, |a: &Self::Item, b: &Self::Item| a.cmp(b))
    }

    /// `OrderDescending()`
    fn order_descending(self) -> OrderedAsyncEnumerable<Self, impl Fn(&Self::Item, &Self::Item) -> Ordering>
    where
        Self::Item: Ord,
    {
        OrderedAsyncEnumerable::new(self, |a: &Self::Item, b: &Self::Item| b.cmp(a))
    }

    // ----- Grouping and joining -----

    /// `GroupBy(keySelector)`: groups in first-seen key order. Buffers the
    /// whole sequence.
    fn group_by<K, F>(self, key_selector: F) -> impl Stream<Item = Grouping<K, Self::Item>>
    where
        K: Eq + Hash + Clone,
        F: FnMut(&Self::Item) -> K,
    {
        Buffered::new(self, move |v: Vec<Self::Item>| v.into_iter().group_by(key_selector))
    }

    /// `Join(inner, outerKeySelector, innerKeySelector, resultSelector)`: an
    /// inner equi-join that preserves the outer order. `inner` is buffered
    /// when enumeration starts; the outer sequence streams.
    fn join<I, K, R>(
        self,
        inner: I,
        mut outer_key_selector: impl FnMut(&Self::Item) -> K,
        inner_key_selector: impl FnMut(&I::Item) -> K,
        mut result_selector: impl FnMut(&Self::Item, &I::Item) -> R,
    ) -> impl Stream<Item = R>
    where
        I: Stream,
        K: Eq + Hash + Clone,
    {
        async_enumerable(async move |mut y| {
            let lookup = drain(inner).await.into_iter().to_lookup(inner_key_selector);
            let mut s = pin!(self);
            while let Some(o) = next(s.as_mut()).await {
                for i in lookup.get(&outer_key_selector(&o)) {
                    y.yield_return(result_selector(&o, i)).await;
                }
            }
        })
    }

    /// `GroupJoin(inner, outerKeySelector, innerKeySelector, resultSelector)`:
    /// each outer element with its (possibly empty) matches. `inner` is
    /// buffered when enumeration starts; the outer sequence streams.
    fn group_join<I, K, R>(
        self,
        inner: I,
        mut outer_key_selector: impl FnMut(&Self::Item) -> K,
        inner_key_selector: impl FnMut(&I::Item) -> K,
        mut result_selector: impl FnMut(Self::Item, &[I::Item]) -> R,
    ) -> impl Stream<Item = R>
    where
        I: Stream,
        K: Eq + Hash + Clone,
    {
        async_enumerable(async move |mut y| {
            let lookup = drain(inner).await.into_iter().to_lookup(inner_key_selector);
            let mut s = pin!(self);
            while let Some(o) = next(s.as_mut()).await {
                let key = outer_key_selector(&o);
                y.yield_return(result_selector(o, lookup.get(&key))).await;
            }
        })
    }

    // ----- Element operators -----

    /// `FirstAsync()`: fails with `InvalidOperationException` on an empty
    /// sequence. Stops the source after the first element.
    fn first_async(self) -> impl Future<Output = Result<Self::Item>> {
        async move {
            let s = pin!(self);
            next(s).await.ok_or_else(no_elements)
        }
    }

    /// `FirstAsync(predicate)`
    fn first_where_async(
        self,
        mut predicate: impl FnMut(&Self::Item) -> bool,
    ) -> impl Future<Output = Result<Self::Item>> {
        async move { find(self, |x| predicate(x)).await.ok_or_else(no_match) }
    }

    /// `FirstOrDefaultAsync()`
    fn first_or_default_async(self) -> impl Future<Output = Self::Item>
    where
        Self::Item: Default,
    {
        async move {
            let s = pin!(self);
            next(s).await.unwrap_or_default()
        }
    }

    /// `FirstOrDefaultAsync(predicate)`
    fn first_or_default_where_async(
        self,
        predicate: impl FnMut(&Self::Item) -> bool,
    ) -> impl Future<Output = Self::Item>
    where
        Self::Item: Default,
    {
        async move { self.first_where_async(predicate).await.unwrap_or_default() }
    }

    /// `LastAsync()`: fails with `InvalidOperationException` on an empty sequence.
    fn last_async(self) -> impl Future<Output = Result<Self::Item>> {
        async move { fold(self, None, |_, x| Some(x)).await.ok_or_else(no_elements) }
    }

    /// `LastAsync(predicate)`
    fn last_where_async(
        self,
        mut predicate: impl FnMut(&Self::Item) -> bool,
    ) -> impl Future<Output = Result<Self::Item>> {
        async move { fold(self, None, |last, x| if predicate(&x) { Some(x) } else { last }).await.ok_or_else(no_match) }
    }

    /// `LastOrDefaultAsync()`
    fn last_or_default_async(self) -> impl Future<Output = Self::Item>
    where
        Self::Item: Default,
    {
        async move { self.last_async().await.unwrap_or_default() }
    }

    /// `LastOrDefaultAsync(predicate)`
    fn last_or_default_where_async(self, predicate: impl FnMut(&Self::Item) -> bool) -> impl Future<Output = Self::Item>
    where
        Self::Item: Default,
    {
        async move { self.last_where_async(predicate).await.unwrap_or_default() }
    }

    /// `SingleAsync()`: fails unless the sequence has exactly one element.
    fn single_async(self) -> impl Future<Output = Result<Self::Item>> {
        async move {
            let mut s = pin!(self);
            let first = next(s.as_mut()).await.ok_or_else(no_elements)?;
            if next(s.as_mut()).await.is_some() {
                return Err(more_than_one());
            }
            Ok(first)
        }
    }

    /// `SingleAsync(predicate)`: scans the whole sequence, like .NET, so a
    /// second match anywhere is reported.
    fn single_where_async(
        self,
        mut predicate: impl FnMut(&Self::Item) -> bool,
    ) -> impl Future<Output = Result<Self::Item>> {
        async move {
            let found = fold_while(self, None, |found, x| match (found, predicate(&x)) {
                (Some(_), true) => ControlFlow::Break(()),
                (None, true) => ControlFlow::Continue(Some(x)),
                (found, false) => ControlFlow::Continue(found),
            });
            match found.await {
                ControlFlow::Continue(found) => found.ok_or_else(no_match),
                ControlFlow::Break(()) => Err(more_than_one_match()),
            }
        }
    }

    /// `SingleOrDefaultAsync()`: default when empty, error when more than one.
    fn single_or_default_async(self) -> impl Future<Output = Result<Self::Item>>
    where
        Self::Item: Default,
    {
        async move {
            let mut s = pin!(self);
            match next(s.as_mut()).await {
                None => Ok(Default::default()),
                Some(first) if next(s.as_mut()).await.is_none() => Ok(first),
                Some(_) => Err(more_than_one()),
            }
        }
    }

    /// `ElementAtAsync(index)`
    fn element_at_async(self, index: usize) -> impl Future<Output = Result<Self::Item>> {
        async move {
            let at =
                fold_while(
                    self,
                    0usize,
                    |i, x| if i == index { ControlFlow::Break(x) } else { ControlFlow::Continue(i + 1) },
                );
            match at.await {
                ControlFlow::Break(x) => Ok(x),
                ControlFlow::Continue(_) => Err(index_out_of_range()),
            }
        }
    }

    /// `ElementAtOrDefaultAsync(index)`
    fn element_at_or_default_async(self, index: usize) -> impl Future<Output = Self::Item>
    where
        Self::Item: Default,
    {
        async move { self.element_at_async(index).await.unwrap_or_default() }
    }

    // ----- Quantifiers -----

    /// `AnyAsync()`: whether the sequence has at least one element.
    fn has_any_async(self) -> impl Future<Output = bool> {
        async move {
            let s = pin!(self);
            next(s).await.is_some()
        }
    }

    /// `AnyAsync(predicate)`: stops at the first match.
    fn any_async(self, predicate: impl FnMut(&Self::Item) -> bool) -> impl Future<Output = bool> {
        async move { self.first_where_async(predicate).await.is_ok() }
    }

    /// `AllAsync(predicate)`: stops at the first mismatch.
    fn all_async(self, mut predicate: impl FnMut(&Self::Item) -> bool) -> impl Future<Output = bool> {
        async move { !self.any_async(move |x| !predicate(x)).await }
    }

    /// `ContainsAsync(value)`
    fn contains_async(self, value: &Self::Item) -> impl Future<Output = bool>
    where
        Self::Item: PartialEq,
    {
        async move { self.any_async(|x| x == value).await }
    }

    /// `SequenceEqualAsync(second)`: same length and pairwise equal.
    fn sequence_equal_async<S>(self, second: S) -> impl Future<Output = bool>
    where
        S: Stream,
        Self::Item: PartialEq<S::Item>,
    {
        async move {
            let mut a = pin!(self);
            let mut b = pin!(second);
            loop {
                match (next(a.as_mut()).await, next(b.as_mut()).await) {
                    (Some(x), Some(y)) if x == y => {}
                    (None, None) => return true,
                    _ => return false,
                }
            }
        }
    }

    // ----- Aggregates -----

    /// `CountAsync()`
    fn count_async(self) -> impl Future<Output = usize> {
        fold(self, 0, |n, _| n + 1)
    }

    /// `CountAsync(predicate)`
    fn count_where_async(self, predicate: impl FnMut(&Self::Item) -> bool) -> impl Future<Output = usize> {
        self.where_(predicate).count_async()
    }

    /// `SumAsync()`: any type that can be summed with [`Sum`], with the same
    /// overflow behaviour as `Iterator::sum`.
    fn sum_async(self) -> impl Future<Output = Self::Item>
    where
        Self::Item: Sum<Self::Item>,
    {
        fold(self, std::iter::empty().sum(), |total: Self::Item, x| [total, x].into_iter().sum())
    }

    /// `SumAsync(selector)`
    fn sum_by_async<S>(self, selector: impl FnMut(Self::Item) -> S) -> impl Future<Output = S>
    where
        S: Sum<S>,
    {
        self.select(selector).sum_async()
    }

    /// `MinAsync()`: the first smallest element; fails on an empty sequence.
    fn min_async(self) -> impl Future<Output = Result<Self::Item>>
    where
        Self::Item: Ord,
    {
        self.aggregate_async(|a, b| if b < a { b } else { a })
    }

    /// `MaxAsync()`: the first largest element; fails on an empty sequence.
    fn max_async(self) -> impl Future<Output = Result<Self::Item>>
    where
        Self::Item: Ord,
    {
        self.aggregate_async(|a, b| if b > a { b } else { a })
    }

    /// `MinByAsync(keySelector)`: the first element with the smallest key.
    fn min_by_async<K: Ord>(
        self,
        mut key_selector: impl FnMut(&Self::Item) -> K,
    ) -> impl Future<Output = Result<Self::Item>> {
        async move {
            let best =
                self.select(|x| (key_selector(&x), x)).aggregate_async(|a, b| if b.0 < a.0 { b } else { a }).await?;
            Ok(best.1)
        }
    }

    /// `MaxByAsync(keySelector)`: the first element with the largest key.
    fn max_by_async<K: Ord>(
        self,
        mut key_selector: impl FnMut(&Self::Item) -> K,
    ) -> impl Future<Output = Result<Self::Item>> {
        async move {
            let best =
                self.select(|x| (key_selector(&x), x)).aggregate_async(|a, b| if b.0 > a.0 { b } else { a }).await?;
            Ok(best.1)
        }
    }

    /// `AverageAsync()`: fails on an empty sequence. The result is a
    /// `Decimal` for a sequence of `Decimal` and `f64` for the other number
    /// types.
    fn average_async(self) -> impl Future<Output = Result<<Self::Item as Averageable>::Average>>
    where
        Self::Item: Averageable,
    {
        self.average_by_async(|x| x)
    }

    /// `AverageAsync(selector)`
    fn average_by_async<T: Averageable>(
        self,
        mut selector: impl FnMut(Self::Item) -> T,
    ) -> impl Future<Output = Result<T::Average>> {
        async move {
            let sum = fold_while(self, (T::Average::default(), 0usize), |(mut sum, n), x| {
                match selector(x).add_to(&mut sum) {
                    Ok(()) => ControlFlow::Continue((sum, n + 1)),
                    Err(e) => ControlFlow::Break(e),
                }
            });
            match sum.await {
                ControlFlow::Break(e) => Err(e),
                ControlFlow::Continue((_, 0)) => Err(no_elements()),
                ControlFlow::Continue((sum, n)) => Ok(T::divide(sum, n)),
            }
        }
    }

    /// `AggregateAsync(func)`: fails on an empty sequence.
    fn aggregate_async(
        self,
        func: impl FnMut(Self::Item, Self::Item) -> Self::Item,
    ) -> impl Future<Output = Result<Self::Item>> {
        async move {
            let mut s = pin!(self);
            let first = next(s.as_mut()).await.ok_or_else(no_elements)?;
            Ok(fold(s, first, func).await)
        }
    }

    /// `AggregateAsync(seed, func)`
    fn aggregate_with_seed_async<A>(self, seed: A, func: impl FnMut(A, Self::Item) -> A) -> impl Future<Output = A> {
        fold(self, seed, func)
    }

    /// `AggregateAsync(seed, async (acc, x, ct) => ...)`: an async accumulator.
    fn aggregate_await_async<A, Fut>(
        self,
        seed: A,
        mut func: impl FnMut(A, Self::Item) -> Fut,
    ) -> impl Future<Output = A>
    where
        Fut: Future<Output = A>,
    {
        async move {
            let mut s = pin!(self);
            let mut acc = seed;
            while let Some(x) = next(s.as_mut()).await {
                acc = func(acc, x).await;
            }
            acc
        }
    }

    // ----- Actions -----

    /// `await foreach (var x in source) action(x);`
    fn for_each_async(self, mut action: impl FnMut(Self::Item)) -> impl Future<Output = ()> {
        fold(self, (), move |(), x| action(x))
    }

    /// `await foreach (var x in source) await action(x);`
    fn for_each_await_async<Fut>(self, mut action: impl FnMut(Self::Item) -> Fut) -> impl Future<Output = ()>
    where
        Fut: Future<Output = ()>,
    {
        async move {
            let mut s = pin!(self);
            while let Some(x) = next(s.as_mut()).await {
                action(x).await;
            }
        }
    }

    // ----- Conversion -----

    /// `ToListAsync()`
    fn to_list_async(self) -> impl Future<Output = List<Self::Item>> {
        async move { List::from(drain(self).await) }
    }

    /// `ToArrayAsync()`
    fn to_array_async(self) -> impl Future<Output = Vec<Self::Item>> {
        drain(self)
    }

    /// `ToHashSetAsync()`
    fn to_hash_set_async(self) -> impl Future<Output = HashSet<Self::Item>>
    where
        Self::Item: Eq + Hash,
    {
        fold(self, HashSet::new(), |mut set, x| {
            set.add(x);
            set
        })
    }

    /// `ToDictionaryAsync(keySelector, elementSelector)`: fails with
    /// `ArgumentException` on a duplicate key.
    fn to_dictionary_async<K, V>(
        self,
        mut key_selector: impl FnMut(&Self::Item) -> K,
        mut element_selector: impl FnMut(Self::Item) -> V,
    ) -> impl Future<Output = Result<Dictionary<K, V>>>
    where
        K: Eq + Hash + Debug,
    {
        async move {
            let built = fold_while(self, Dictionary::new(), |mut d, x| {
                let k = key_selector(&x);
                match d.add(k, element_selector(x)) {
                    Ok(()) => ControlFlow::Continue(d),
                    Err(e) => ControlFlow::Break(e),
                }
            });
            match built.await {
                ControlFlow::Continue(d) => Ok(d),
                ControlFlow::Break(e) => Err(e),
            }
        }
    }

    /// `ToLookupAsync(keySelector)`
    fn to_lookup_async<K, F>(self, key_selector: F) -> impl Future<Output = Lookup<K, Self::Item>>
    where
        K: Eq + Hash + Clone,
        F: FnMut(&Self::Item) -> K,
    {
        async move { drain(self).await.into_iter().to_lookup(key_selector) }
    }

    // ----- Fallible sequences (`Stream<Item = Result<T>>`) -----

    /// `await foreach` over a sequence that can fail (an async iterator from
    /// [`try_async_enumerable`](crate::try_async_enumerable), a channel's
    /// `read_all_async`, `with_cancellation`): collects the elements, or
    /// returns the first error, dropping the source there.
    fn try_to_list_async<T>(self) -> impl Future<Output = Result<List<T>>>
    where
        Self: Stream<Item = Result<T>>,
    {
        async move { self.try_to_array_async().await.map(List::from) }
    }

    /// Like [`try_to_list_async`](Self::try_to_list_async), into a `Vec`.
    fn try_to_array_async<T>(self) -> impl Future<Output = Result<Vec<T>>>
    where
        Self: Stream<Item = Result<T>>,
    {
        async move {
            let capacity = self.size_hint().0;
            let collected = fold_while(self, Vec::with_capacity(capacity), |mut out, x| match x {
                Ok(x) => {
                    out.push(x);
                    ControlFlow::Continue(out)
                }
                Err(e) => ControlFlow::Break(e),
            });
            match collected.await {
                ControlFlow::Continue(out) => Ok(out),
                ControlFlow::Break(e) => Err(e),
            }
        }
    }

    /// `await foreach (var x in source) action(x);` over a sequence that can
    /// fail: stops at, and returns, the first error.
    fn try_for_each_async<T>(self, mut action: impl FnMut(T)) -> impl Future<Output = Result<()>>
    where
        Self: Stream<Item = Result<T>>,
    {
        async move {
            let done = fold_while(self, (), |(), x| match x {
                Ok(x) => {
                    action(x);
                    ControlFlow::Continue(())
                }
                Err(e) => ControlFlow::Break(e),
            });
            match done.await {
                ControlFlow::Continue(()) => Ok(()),
                ControlFlow::Break(e) => Err(e),
            }
        }
    }
}

impl<S: Stream> IAsyncEnumerable for S {}

/// `ToAsyncEnumerable()`: any synchronous sequence as an async one.
pub trait ToAsyncEnumerable: IntoIterator + Sized {
    /// `source.ToAsyncEnumerable()`
    fn to_async_enumerable(self) -> FromIter<Self::IntoIter> {
        FromIter { iter: self.into_iter() }
    }
}

impl<I: IntoIterator> ToAsyncEnumerable for I {}

/// The static members of `System.Linq.AsyncEnumerable`.
#[derive(Debug, Clone, Copy)]
pub struct AsyncEnumerable;

impl AsyncEnumerable {
    /// `AsyncEnumerable.Range(start, count)`
    ///
    /// # Panics
    ///
    /// Panics if `start + count - 1` overflows `i32`, as .NET throws
    /// `ArgumentOutOfRangeException`. Use [`try_range`](Self::try_range) to
    /// get the error instead.
    pub fn range(start: i32, count: usize) -> FromIter<RangeIterator> {
        FromIter { iter: rustnet_linq::Enumerable::range(start, count) }
    }

    /// `AsyncEnumerable.Range(start, count)` returning the
    /// `ArgumentOutOfRangeException` instead of panicking.
    pub fn try_range(start: i32, count: usize) -> Result<FromIter<RangeIterator>> {
        Ok(FromIter { iter: rustnet_linq::Enumerable::try_range(start, count)? })
    }

    /// `AsyncEnumerable.Repeat(element, count)`
    pub fn repeat<T: Clone>(element: T, count: usize) -> FromIter<std::iter::RepeatN<T>> {
        FromIter { iter: std::iter::repeat_n(element, count) }
    }

    /// `AsyncEnumerable.Empty<T>()`
    pub fn empty<T>() -> FromIter<std::iter::Empty<T>> {
        FromIter { iter: std::iter::empty() }
    }

    /// `AsyncEnumerable.Create(...)`: an async iterator; see
    /// [`async_enumerable`].
    pub fn create<T, B, F>(body: B) -> crate::AsyncIterator<T, F>
    where
        B: FnOnce(crate::Yielder<T>) -> F,
        F: Future<Output = ()>,
    {
        async_enumerable(body)
    }

    /// A fallible async iterator; see
    /// [`try_async_enumerable`](crate::try_async_enumerable).
    pub fn try_create<T, B, F>(body: B) -> crate::TryAsyncIterator<T, F>
    where
        B: FnOnce(crate::Yielder<T>) -> F,
        F: Future<Output = Result<()>>,
    {
        crate::try_async_enumerable(body)
    }
}
