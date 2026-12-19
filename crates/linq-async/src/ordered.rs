//! `IOrderedAsyncEnumerable<T>`: the result of `OrderBy`, extendable with `ThenBy`.

use futures_core::Stream;
use std::cmp::Ordering;
use std::fmt;
use std::pin::Pin;
use std::task::{Context, Poll, ready};

pin_project_lite::pin_project! {
    /// A sorted async sequence. The source is drained and stably sorted on
    /// the first poll, so `then_by` calls made before that refine the order
    /// with one composed, statically dispatched comparison.
    ///
    /// Key selectors run on each comparison, which is fastest for cheap keys.
    /// For expensive keys, project them first
    /// (`select(|x| (key(&x), x))`) and order by the projected key.
    #[must_use = "streams do nothing unless polled"]
    pub struct OrderedAsyncEnumerable<S, C>
    where
        S: Stream,
    {
        #[pin]
        source: S,
        source_done: bool,
        items: Vec<S::Item>,
        sorted: Option<std::vec::IntoIter<S::Item>>,
        comparer: C,
    }
}

impl<S: Stream, C> fmt::Debug for OrderedAsyncEnumerable<S, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OrderedAsyncEnumerable").field("sorted", &self.sorted.is_some()).finish_non_exhaustive()
    }
}

impl<S, C> OrderedAsyncEnumerable<S, C>
where
    S: Stream,
    C: Fn(&S::Item, &S::Item) -> Ordering,
{
    pub(crate) fn new(source: S, comparer: C) -> Self {
        Self { source, source_done: false, items: Vec::new(), sorted: None, comparer }
    }

    fn refine<D>(self, next: D) -> OrderedAsyncEnumerable<S, impl Fn(&S::Item, &S::Item) -> Ordering>
    where
        D: Fn(&S::Item, &S::Item) -> Ordering,
    {
        // If enumeration already started, the remaining elements are sorted
        // again with the combined comparer, so the result stays fully ordered.
        let mut items = self.items;
        if let Some(rest) = self.sorted {
            items.extend(rest);
        }
        let first = self.comparer;
        OrderedAsyncEnumerable {
            source: self.source,
            source_done: self.source_done,
            items,
            sorted: None,
            comparer: move |a: &S::Item, b: &S::Item| first(a, b).then_with(|| next(a, b)),
        }
    }

    /// `ThenBy(keySelector)`
    pub fn then_by<K, F>(self, key_selector: F) -> OrderedAsyncEnumerable<S, impl Fn(&S::Item, &S::Item) -> Ordering>
    where
        K: Ord,
        F: Fn(&S::Item) -> K,
    {
        self.refine(move |a: &S::Item, b: &S::Item| key_selector(a).cmp(&key_selector(b)))
    }

    /// `ThenByDescending(keySelector)`
    pub fn then_by_descending<K, F>(
        self,
        key_selector: F,
    ) -> OrderedAsyncEnumerable<S, impl Fn(&S::Item, &S::Item) -> Ordering>
    where
        K: Ord,
        F: Fn(&S::Item) -> K,
    {
        self.refine(move |a: &S::Item, b: &S::Item| key_selector(b).cmp(&key_selector(a)))
    }

    /// `ThenBy(keySelector, comparer)` expressed as a comparison delegate.
    pub fn then_by_comparer<D>(self, comparer: D) -> OrderedAsyncEnumerable<S, impl Fn(&S::Item, &S::Item) -> Ordering>
    where
        D: Fn(&S::Item, &S::Item) -> Ordering,
    {
        self.refine(comparer)
    }
}

impl<S, C> Stream for OrderedAsyncEnumerable<S, C>
where
    S: Stream,
    C: Fn(&S::Item, &S::Item) -> Ordering,
{
    type Item = S::Item;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<S::Item>> {
        let mut this = self.project();
        if this.sorted.is_none() {
            // A source that already ended (before a late `then_by`) is not
            // polled again.
            if !*this.source_done {
                if this.items.is_empty() {
                    this.items.reserve(this.source.size_hint().0);
                }
                while let Some(x) = ready!(this.source.as_mut().poll_next(cx)) {
                    this.items.push(x);
                }
                *this.source_done = true;
            }
            let mut items = std::mem::take(this.items);
            let cmp = &*this.comparer;
            items.sort_by(|a, b| cmp(a, b));
            *this.sorted = Some(items.into_iter());
        }
        Poll::Ready(this.sorted.as_mut().and_then(Iterator::next))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        match &self.sorted {
            Some(it) => it.size_hint(),
            None if self.source_done => (self.items.len(), Some(self.items.len())),
            None => {
                let (lo, hi) = self.source.size_hint();
                let n = self.items.len();
                (lo.saturating_add(n), hi.and_then(|h| h.checked_add(n)))
            }
        }
    }
}
