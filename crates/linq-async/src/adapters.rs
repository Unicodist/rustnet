//! The lazy stream types returned by the [`IAsyncEnumerable`](crate::IAsyncEnumerable)
//! operators, like the adapters in `std::iter`.
//!
//! Each adapter is a plain struct generic over its source and closures, so a
//! query compiles to one statically dispatched state machine with no boxing.

use futures_core::Stream;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll, ready};

macro_rules! debug_struct {
    ($name:ident < $($g:ident),* >) => {
        impl<$($g),*> fmt::Debug for $name<$($g),*> {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_struct(stringify!($name)).finish_non_exhaustive()
            }
        }
    };
}

pin_project_lite::pin_project! {
    /// [`where_`](crate::IAsyncEnumerable::where_): the elements that match a predicate.
    #[must_use = "streams do nothing unless polled"]
    pub struct Where<S, P> {
        #[pin]
        pub(crate) source: S,
        pub(crate) predicate: P,
    }
}
debug_struct!(Where<S, P>);

impl<S, P> Stream for Where<S, P>
where
    S: Stream,
    P: FnMut(&S::Item) -> bool,
{
    type Item = S::Item;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<S::Item>> {
        let mut this = self.project();
        loop {
            match ready!(this.source.as_mut().poll_next(cx)) {
                Some(x) if (this.predicate)(&x) => return Poll::Ready(Some(x)),
                Some(_) => {}
                None => return Poll::Ready(None),
            }
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (0, self.source.size_hint().1)
    }
}

pin_project_lite::pin_project! {
    /// [`where_with_index`](crate::IAsyncEnumerable::where_with_index).
    #[must_use = "streams do nothing unless polled"]
    pub struct WhereWithIndex<S, P> {
        #[pin]
        pub(crate) source: S,
        pub(crate) predicate: P,
        pub(crate) index: usize,
    }
}
debug_struct!(WhereWithIndex<S, P>);

impl<S, P> Stream for WhereWithIndex<S, P>
where
    S: Stream,
    P: FnMut(&S::Item, usize) -> bool,
{
    type Item = S::Item;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<S::Item>> {
        let mut this = self.project();
        loop {
            let Some(x) = ready!(this.source.as_mut().poll_next(cx)) else { return Poll::Ready(None) };
            let i = *this.index;
            *this.index += 1;
            if (this.predicate)(&x, i) {
                return Poll::Ready(Some(x));
            }
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (0, self.source.size_hint().1)
    }
}

pin_project_lite::pin_project! {
    /// [`select`](crate::IAsyncEnumerable::select): each element projected.
    #[must_use = "streams do nothing unless polled"]
    pub struct Select<S, F> {
        #[pin]
        pub(crate) source: S,
        pub(crate) selector: F,
    }
}
debug_struct!(Select<S, F>);

impl<S, F, B> Stream for Select<S, F>
where
    S: Stream,
    F: FnMut(S::Item) -> B,
{
    type Item = B;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<B>> {
        let this = self.project();
        Poll::Ready(ready!(this.source.poll_next(cx)).map(this.selector))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.source.size_hint()
    }
}

pin_project_lite::pin_project! {
    /// [`select_with_index`](crate::IAsyncEnumerable::select_with_index).
    #[must_use = "streams do nothing unless polled"]
    pub struct SelectWithIndex<S, F> {
        #[pin]
        pub(crate) source: S,
        pub(crate) selector: F,
        pub(crate) index: usize,
    }
}
debug_struct!(SelectWithIndex<S, F>);

impl<S, F, B> Stream for SelectWithIndex<S, F>
where
    S: Stream,
    F: FnMut(S::Item, usize) -> B,
{
    type Item = B;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<B>> {
        let this = self.project();
        let Some(x) = ready!(this.source.poll_next(cx)) else { return Poll::Ready(None) };
        let i = *this.index;
        *this.index += 1;
        Poll::Ready(Some((this.selector)(x, i)))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.source.size_hint()
    }
}

pin_project_lite::pin_project! {
    /// [`select_await`](crate::IAsyncEnumerable::select_await): each element
    /// projected by an async selector, one at a time and in order.
    #[must_use = "streams do nothing unless polled"]
    pub struct SelectAwait<S, F, Fut> {
        #[pin]
        pub(crate) source: S,
        pub(crate) selector: F,
        #[pin]
        pub(crate) pending: Option<Fut>,
    }
}
debug_struct!(SelectAwait<S, F, Fut>);

impl<S, F, Fut> Stream for SelectAwait<S, F, Fut>
where
    S: Stream,
    F: FnMut(S::Item) -> Fut,
    Fut: Future,
{
    type Item = Fut::Output;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Fut::Output>> {
        let mut this = self.project();
        if this.pending.is_none() {
            let Some(x) = ready!(this.source.as_mut().poll_next(cx)) else { return Poll::Ready(None) };
            this.pending.set(Some((this.selector)(x)));
        }
        let fut = this.pending.as_mut().as_pin_mut().expect("set above");
        let out = ready!(fut.poll(cx));
        this.pending.set(None);
        Poll::Ready(Some(out))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let extra = usize::from(self.pending.is_some());
        let (lo, hi) = self.source.size_hint();
        (lo.saturating_add(extra), hi.and_then(|h| h.checked_add(extra)))
    }
}

pin_project_lite::pin_project! {
    /// [`where_await`](crate::IAsyncEnumerable::where_await): the elements that
    /// match an async predicate, tested one at a time and in order.
    #[must_use = "streams do nothing unless polled"]
    pub struct WhereAwait<S, P, Fut>
    where
        S: Stream,
    {
        #[pin]
        pub(crate) source: S,
        pub(crate) predicate: P,
        #[pin]
        pub(crate) pending: Option<Fut>,
        pub(crate) item: Option<S::Item>,
    }
}

impl<S: Stream, P, Fut> fmt::Debug for WhereAwait<S, P, Fut> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WhereAwait").finish_non_exhaustive()
    }
}

impl<S, P, Fut> Stream for WhereAwait<S, P, Fut>
where
    S: Stream,
    P: FnMut(&S::Item) -> Fut,
    Fut: Future<Output = bool>,
{
    type Item = S::Item;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<S::Item>> {
        let mut this = self.project();
        loop {
            if let Some(fut) = this.pending.as_mut().as_pin_mut() {
                let keep = ready!(fut.poll(cx));
                this.pending.set(None);
                let item = this.item.take();
                if keep {
                    return Poll::Ready(item);
                }
            }
            let Some(x) = ready!(this.source.as_mut().poll_next(cx)) else { return Poll::Ready(None) };
            this.pending.set(Some((this.predicate)(&x)));
            *this.item = Some(x);
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let extra = usize::from(self.item.is_some());
        (0, self.source.size_hint().1.and_then(|h| h.checked_add(extra)))
    }
}

pin_project_lite::pin_project! {
    /// [`of_type`](crate::IAsyncEnumerable::of_type): filter and project in one step.
    #[must_use = "streams do nothing unless polled"]
    pub struct OfType<S, F> {
        #[pin]
        pub(crate) source: S,
        pub(crate) selector: F,
    }
}
debug_struct!(OfType<S, F>);

impl<S, F, B> Stream for OfType<S, F>
where
    S: Stream,
    F: FnMut(S::Item) -> Option<B>,
{
    type Item = B;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<B>> {
        let mut this = self.project();
        loop {
            let Some(x) = ready!(this.source.as_mut().poll_next(cx)) else { return Poll::Ready(None) };
            if let Some(y) = (this.selector)(x) {
                return Poll::Ready(Some(y));
            }
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (0, self.source.size_hint().1)
    }
}

pin_project_lite::pin_project! {
    /// [`select_many`](crate::IAsyncEnumerable::select_many): each element
    /// projected to an async sequence, flattened.
    #[must_use = "streams do nothing unless polled"]
    pub struct SelectMany<S, F, U> {
        #[pin]
        pub(crate) source: S,
        pub(crate) selector: F,
        #[pin]
        pub(crate) inner: Option<U>,
    }
}
debug_struct!(SelectMany<S, F, U>);

impl<S, F, U> Stream for SelectMany<S, F, U>
where
    S: Stream,
    F: FnMut(S::Item) -> U,
    U: Stream,
{
    type Item = U::Item;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<U::Item>> {
        let mut this = self.project();
        loop {
            if let Some(inner) = this.inner.as_mut().as_pin_mut() {
                if let Some(x) = ready!(inner.poll_next(cx)) {
                    return Poll::Ready(Some(x));
                }
                this.inner.set(None);
            }
            let Some(x) = ready!(this.source.as_mut().poll_next(cx)) else { return Poll::Ready(None) };
            this.inner.set(Some((this.selector)(x)));
        }
    }
}

pin_project_lite::pin_project! {
    /// [`select_many_iter`](crate::IAsyncEnumerable::select_many_iter): each
    /// element projected to a synchronous sequence, flattened.
    #[must_use = "streams do nothing unless polled"]
    pub struct SelectManyIter<S, F, I>
    where
        I: IntoIterator,
    {
        #[pin]
        pub(crate) source: S,
        pub(crate) selector: F,
        pub(crate) inner: Option<I::IntoIter>,
    }
}

impl<S, F, I: IntoIterator> fmt::Debug for SelectManyIter<S, F, I> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SelectManyIter").finish_non_exhaustive()
    }
}

impl<S, F, I> Stream for SelectManyIter<S, F, I>
where
    S: Stream,
    F: FnMut(S::Item) -> I,
    I: IntoIterator,
{
    type Item = I::Item;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<I::Item>> {
        let mut this = self.project();
        loop {
            if let Some(x) = this.inner.as_mut().and_then(Iterator::next) {
                return Poll::Ready(Some(x));
            }
            *this.inner = None;
            let Some(x) = ready!(this.source.as_mut().poll_next(cx)) else { return Poll::Ready(None) };
            *this.inner = Some((this.selector)(x).into_iter());
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let lo = self.inner.as_ref().map_or(0, |i| i.size_hint().0);
        (lo, None)
    }
}

pin_project_lite::pin_project! {
    /// [`take`](crate::IAsyncEnumerable::take): at most `count` elements.
    #[must_use = "streams do nothing unless polled"]
    pub struct Take<S> {
        #[pin]
        pub(crate) source: S,
        pub(crate) remaining: usize,
    }
}
debug_struct!(Take<S>);

impl<S: Stream> Stream for Take<S> {
    type Item = S::Item;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<S::Item>> {
        let this = self.project();
        if *this.remaining == 0 {
            return Poll::Ready(None);
        }
        let next = ready!(this.source.poll_next(cx));
        *this.remaining = if next.is_some() { *this.remaining - 1 } else { 0 };
        Poll::Ready(next)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        if self.remaining == 0 {
            return (0, Some(0));
        }
        let (lo, hi) = self.source.size_hint();
        (lo.min(self.remaining), Some(hi.map_or(self.remaining, |h| h.min(self.remaining))))
    }
}

pin_project_lite::pin_project! {
    /// [`skip`](crate::IAsyncEnumerable::skip): all but the first `count` elements.
    #[must_use = "streams do nothing unless polled"]
    pub struct Skip<S> {
        #[pin]
        pub(crate) source: S,
        pub(crate) remaining: usize,
    }
}
debug_struct!(Skip<S>);

impl<S: Stream> Stream for Skip<S> {
    type Item = S::Item;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<S::Item>> {
        let mut this = self.project();
        while *this.remaining > 0 {
            if ready!(this.source.as_mut().poll_next(cx)).is_none() {
                *this.remaining = 0;
                return Poll::Ready(None);
            }
            *this.remaining -= 1;
        }
        this.source.poll_next(cx)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let (lo, hi) = self.source.size_hint();
        (lo.saturating_sub(self.remaining), hi.map(|h| h.saturating_sub(self.remaining)))
    }
}

pin_project_lite::pin_project! {
    /// [`take_while`](crate::IAsyncEnumerable::take_while).
    #[must_use = "streams do nothing unless polled"]
    pub struct TakeWhile<S, P> {
        #[pin]
        pub(crate) source: S,
        pub(crate) predicate: P,
        pub(crate) done: bool,
    }
}
debug_struct!(TakeWhile<S, P>);

impl<S, P> Stream for TakeWhile<S, P>
where
    S: Stream,
    P: FnMut(&S::Item) -> bool,
{
    type Item = S::Item;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<S::Item>> {
        let this = self.project();
        if *this.done {
            return Poll::Ready(None);
        }
        match ready!(this.source.poll_next(cx)) {
            Some(x) if (this.predicate)(&x) => Poll::Ready(Some(x)),
            _ => {
                *this.done = true;
                Poll::Ready(None)
            }
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        if self.done { (0, Some(0)) } else { (0, self.source.size_hint().1) }
    }
}

pin_project_lite::pin_project! {
    /// [`skip_while`](crate::IAsyncEnumerable::skip_while).
    #[must_use = "streams do nothing unless polled"]
    pub struct SkipWhile<S, P> {
        #[pin]
        pub(crate) source: S,
        pub(crate) predicate: P,
        pub(crate) skipping: bool,
    }
}
debug_struct!(SkipWhile<S, P>);

impl<S, P> Stream for SkipWhile<S, P>
where
    S: Stream,
    P: FnMut(&S::Item) -> bool,
{
    type Item = S::Item;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<S::Item>> {
        let mut this = self.project();
        if !*this.skipping {
            return this.source.poll_next(cx);
        }
        loop {
            match ready!(this.source.as_mut().poll_next(cx)) {
                Some(x) if (this.predicate)(&x) => {}
                other => {
                    *this.skipping = false;
                    return Poll::Ready(other);
                }
            }
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let (lo, hi) = self.source.size_hint();
        if self.skipping { (0, hi) } else { (lo, hi) }
    }
}

pin_project_lite::pin_project! {
    /// [`concat`](crate::IAsyncEnumerable::concat), `append` and `prepend`.
    #[must_use = "streams do nothing unless polled"]
    pub struct Concat<A, B> {
        #[pin]
        pub(crate) first: A,
        #[pin]
        pub(crate) second: B,
        pub(crate) first_done: bool,
    }
}
debug_struct!(Concat<A, B>);

impl<A, B> Stream for Concat<A, B>
where
    A: Stream,
    B: Stream<Item = A::Item>,
{
    type Item = A::Item;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<A::Item>> {
        let this = self.project();
        if !*this.first_done {
            if let Some(x) = ready!(this.first.poll_next(cx)) {
                return Poll::Ready(Some(x));
            }
            *this.first_done = true;
        }
        this.second.poll_next(cx)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let (lo2, hi2) = self.second.size_hint();
        if self.first_done {
            return (lo2, hi2);
        }
        let (lo1, hi1) = self.first.size_hint();
        (lo1.saturating_add(lo2), hi1.zip(hi2).and_then(|(a, b)| a.checked_add(b)))
    }
}

pin_project_lite::pin_project! {
    /// [`zip`](crate::IAsyncEnumerable::zip): pairs, ending with the shorter sequence.
    #[must_use = "streams do nothing unless polled"]
    pub struct Zip<A, B>
    where
        A: Stream,
    {
        #[pin]
        pub(crate) first: A,
        #[pin]
        pub(crate) second: B,
        pub(crate) pending: Option<A::Item>,
        pub(crate) done: bool,
    }
}

impl<A: Stream, B> fmt::Debug for Zip<A, B> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Zip").field("done", &self.done).finish_non_exhaustive()
    }
}

impl<A, B> Stream for Zip<A, B>
where
    A: Stream,
    B: Stream,
{
    type Item = (A::Item, B::Item);

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.project();
        if *this.done {
            return Poll::Ready(None);
        }
        if this.pending.is_none() {
            match ready!(this.first.poll_next(cx)) {
                Some(a) => *this.pending = Some(a),
                None => {
                    *this.done = true;
                    return Poll::Ready(None);
                }
            }
        }
        match ready!(this.second.poll_next(cx)) {
            Some(b) => Poll::Ready(Some((this.pending.take().expect("set above"), b))),
            None => {
                *this.done = true;
                *this.pending = None;
                Poll::Ready(None)
            }
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        if self.done {
            return (0, Some(0));
        }
        let extra = usize::from(self.pending.is_some());
        let (lo1, hi1) = self.first.size_hint();
        let (lo2, hi2) = self.second.size_hint();
        let (lo1, hi1) = (lo1.saturating_add(extra), hi1.and_then(|h| h.checked_add(extra)));
        let hi = match (hi1, hi2) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        (lo1.min(lo2), hi)
    }
}

pin_project_lite::pin_project! {
    /// [`default_if_empty`](crate::IAsyncEnumerable::default_if_empty).
    #[must_use = "streams do nothing unless polled"]
    pub struct DefaultIfEmpty<S>
    where
        S: Stream,
    {
        #[pin]
        pub(crate) source: S,
        pub(crate) default: Option<S::Item>,
        pub(crate) done: bool,
    }
}

impl<S: Stream> fmt::Debug for DefaultIfEmpty<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DefaultIfEmpty").finish_non_exhaustive()
    }
}

impl<S: Stream> Stream for DefaultIfEmpty<S> {
    type Item = S::Item;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<S::Item>> {
        let this = self.project();
        if *this.done {
            return Poll::Ready(None);
        }
        match ready!(this.source.poll_next(cx)) {
            Some(x) => {
                *this.default = None;
                Poll::Ready(Some(x))
            }
            None => {
                // The source is not polled again after it ended.
                *this.done = true;
                Poll::Ready(this.default.take())
            }
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        if self.done {
            return (0, Some(0));
        }
        let (lo, hi) = self.source.size_hint();
        if self.default.is_some() { (lo.max(1), hi.map(|h| h.max(1))) } else { (lo, hi) }
    }
}

pin_project_lite::pin_project! {
    /// [`chunk`](crate::IAsyncEnumerable::chunk): arrays of up to `size` elements.
    #[must_use = "streams do nothing unless polled"]
    pub struct Chunk<S>
    where
        S: Stream,
    {
        #[pin]
        pub(crate) source: S,
        pub(crate) size: usize,
        pub(crate) buffer: Vec<S::Item>,
        pub(crate) done: bool,
    }
}

impl<S: Stream> fmt::Debug for Chunk<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Chunk").field("size", &self.size).finish_non_exhaustive()
    }
}

impl<S: Stream> Stream for Chunk<S> {
    type Item = Vec<S::Item>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Vec<S::Item>>> {
        let mut this = self.project();
        if *this.done {
            return Poll::Ready(None);
        }
        while this.buffer.len() < *this.size {
            match ready!(this.source.as_mut().poll_next(cx)) {
                Some(x) => {
                    if this.buffer.capacity() == 0 {
                        // Never trust `size` alone for the allocation: a huge
                        // chunk size over a short source must not reserve it.
                        let expected = this.source.size_hint().0.saturating_add(1);
                        this.buffer.reserve((*this.size).min(expected));
                    }
                    this.buffer.push(x);
                }
                None => {
                    *this.done = true;
                    break;
                }
            }
        }
        if this.buffer.is_empty() { Poll::Ready(None) } else { Poll::Ready(Some(std::mem::take(this.buffer))) }
    }
}

pin_project_lite::pin_project! {
    /// A buffering operator (`reverse`, `skip_last`, `take_last`, `group_by`):
    /// drains the source on the first poll, then yields the result of
    /// `finish(elements)`.
    #[must_use = "streams do nothing unless polled"]
    pub struct Buffered<S, F, I>
    where
        S: Stream,
    {
        #[pin]
        pub(crate) source: S,
        pub(crate) items: Vec<S::Item>,
        pub(crate) finish: Option<F>,
        pub(crate) output: Option<I>,
    }
}

impl<S: Stream, F, I> fmt::Debug for Buffered<S, F, I> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Buffered").field("buffered", &self.items.len()).finish_non_exhaustive()
    }
}

impl<S, F, I> Buffered<S, F, I>
where
    S: Stream,
{
    pub(crate) fn new(source: S, finish: F) -> Self {
        Self { source, items: Vec::new(), finish: Some(finish), output: None }
    }
}

impl<S, F, I> Stream for Buffered<S, F, I>
where
    S: Stream,
    F: FnOnce(Vec<S::Item>) -> I,
    I: Iterator,
{
    type Item = I::Item;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<I::Item>> {
        let mut this = self.project();
        if this.output.is_none() {
            if this.items.is_empty() {
                this.items.reserve(this.source.size_hint().0);
            }
            while let Some(x) = ready!(this.source.as_mut().poll_next(cx)) {
                this.items.push(x);
            }
            let finish = this.finish.take().expect("Buffered polled after completion");
            *this.output = Some(finish(std::mem::take(this.items)));
        }
        Poll::Ready(this.output.as_mut().and_then(Iterator::next))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        match &self.output {
            Some(out) => out.size_hint(),
            None => (0, None),
        }
    }
}

pin_project_lite::pin_project! {
    /// A synchronous sequence as an async one:
    /// [`to_async_enumerable`](crate::ToAsyncEnumerable::to_async_enumerable)
    /// and the [`AsyncEnumerable`](crate::AsyncEnumerable) factories.
    #[must_use = "streams do nothing unless polled"]
    pub struct FromIter<I> {
        pub(crate) iter: I,
    }
}

impl<I: fmt::Debug> fmt::Debug for FromIter<I> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("FromIter").field(&self.iter).finish()
    }
}

impl<I: Clone> Clone for FromIter<I> {
    fn clone(&self) -> Self {
        Self { iter: self.iter.clone() }
    }
}

impl<I: Iterator> Stream for FromIter<I> {
    type Item = I::Item;

    fn poll_next(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Option<I::Item>> {
        Poll::Ready(self.project().iter.next())
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.iter.size_hint()
    }
}

#[cfg(feature = "threading")]
pin_project_lite::pin_project! {
    /// [`with_cancellation`](crate::IAsyncEnumerable::with_cancellation): the
    /// elements as `Ok`, then one `OperationCanceledException` once the token
    /// is canceled.
    #[must_use = "streams do nothing unless polled"]
    pub struct WithCancellation<S> {
        #[pin]
        pub(crate) source: S,
        pub(crate) token: rustnet_threading::CancellationToken,
        pub(crate) canceled: Option<rustnet_threading::WhenCanceled>,
        pub(crate) done: bool,
    }
}

#[cfg(feature = "threading")]
impl<S> fmt::Debug for WithCancellation<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WithCancellation").field("token", &self.token).field("done", &self.done).finish()
    }
}

#[cfg(feature = "threading")]
impl<S: Stream> Stream for WithCancellation<S> {
    type Item = rustnet_system::Result<S::Item>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.project();
        if *this.done {
            return Poll::Ready(None);
        }
        if this.token.is_cancellation_requested() {
            *this.done = true;
            *this.canceled = None;
            return Poll::Ready(Some(Err(rustnet_system::Exception::operation_canceled())));
        }
        match this.source.poll_next(cx) {
            Poll::Ready(Some(x)) => Poll::Ready(Some(Ok(x))),
            Poll::Ready(None) => {
                *this.done = true;
                *this.canceled = None;
                Poll::Ready(None)
            }
            Poll::Pending => {
                // Only a stream that is waiting needs a wake-up on cancel; the
                // ready path above costs one atomic load per element.
                if !this.token.can_be_canceled() {
                    return Poll::Pending;
                }
                let canceled = this.canceled.get_or_insert_with(|| this.token.when_canceled());
                if Pin::new(canceled).poll(cx).is_ready() {
                    *this.done = true;
                    *this.canceled = None;
                    return Poll::Ready(Some(Err(rustnet_system::Exception::operation_canceled())));
                }
                Poll::Pending
            }
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        if self.done {
            return (0, Some(0));
        }
        let (_, hi) = self.source.size_hint();
        (0, hi.and_then(|h| h.checked_add(1)))
    }
}
