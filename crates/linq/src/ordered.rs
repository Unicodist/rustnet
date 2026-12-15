//! `IOrderedEnumerable<T>`: the result of `OrderBy`, extendable with `ThenBy`.

use std::cmp::Ordering;

enum State<T> {
    Pending(Vec<T>),
    Sorted(std::vec::IntoIter<T>),
}

/// A sorted sequence. Sorting is stable and deferred until the first element
/// is requested, so `then_by` calls can refine the order first.
///
/// The comparer `C` is a concrete closure type, so a chain such as
/// `order_by(..).then_by(..).then_by_descending(..)` compiles to a single
/// statically-dispatched comparison with no boxing.
///
/// Key selectors run on each comparison rather than once per element, which
/// is fastest for cheap keys (fields, copies). For expensive keys, project
/// them first (`select(|x| (key(&x), x))`) and order by the projected key.
pub struct OrderedEnumerable<T, C> {
    state: State<T>,
    comparer: C,
}

impl<T, C> OrderedEnumerable<T, C>
where
    C: Fn(&T, &T) -> Ordering,
{
    pub(crate) fn new(items: Vec<T>, comparer: C) -> Self {
        Self { state: State::Pending(items), comparer }
    }

    fn refine<D>(self, next: D) -> OrderedEnumerable<T, impl Fn(&T, &T) -> Ordering>
    where
        D: Fn(&T, &T) -> Ordering,
    {
        // If enumeration already started, the remaining items are re-sorted
        // with the combined comparer, so the result is still fully ordered.
        let items = match self.state {
            State::Pending(items) => items,
            State::Sorted(rest) => rest.collect(),
        };
        let first = self.comparer;
        OrderedEnumerable::new(items, move |a: &T, b: &T| first(a, b).then_with(|| next(a, b)))
    }

    /// `ThenBy(keySelector)`
    pub fn then_by<K, F>(self, key_selector: F) -> OrderedEnumerable<T, impl Fn(&T, &T) -> Ordering>
    where
        K: Ord,
        F: Fn(&T) -> K,
    {
        self.refine(move |a: &T, b: &T| key_selector(a).cmp(&key_selector(b)))
    }

    /// `ThenByDescending(keySelector)`
    pub fn then_by_descending<K, F>(self, key_selector: F) -> OrderedEnumerable<T, impl Fn(&T, &T) -> Ordering>
    where
        K: Ord,
        F: Fn(&T) -> K,
    {
        self.refine(move |a: &T, b: &T| key_selector(b).cmp(&key_selector(a)))
    }

    /// `ThenBy(keySelector, comparer)` expressed as a comparison delegate.
    pub fn then_by_comparer<D>(self, comparer: D) -> OrderedEnumerable<T, impl Fn(&T, &T) -> Ordering>
    where
        D: Fn(&T, &T) -> Ordering,
    {
        self.refine(comparer)
    }

    fn sorted(&mut self) -> &mut std::vec::IntoIter<T> {
        if let State::Pending(items) = &mut self.state {
            let mut items = std::mem::take(items);
            let cmp = &self.comparer;
            items.sort_by(|a, b| cmp(a, b));
            self.state = State::Sorted(items.into_iter());
        }
        match &mut self.state {
            State::Sorted(it) => it,
            State::Pending(_) => unreachable!("sorted above"),
        }
    }
}

impl<T, C> Iterator for OrderedEnumerable<T, C>
where
    C: Fn(&T, &T) -> Ordering,
{
    type Item = T;

    fn next(&mut self) -> Option<T> {
        self.sorted().next()
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        match &self.state {
            State::Pending(items) => (items.len(), Some(items.len())),
            State::Sorted(it) => it.size_hint(),
        }
    }
}

impl<T, C> DoubleEndedIterator for OrderedEnumerable<T, C>
where
    C: Fn(&T, &T) -> Ordering,
{
    fn next_back(&mut self) -> Option<T> {
        self.sorted().next_back()
    }
}

impl<T, C> ExactSizeIterator for OrderedEnumerable<T, C> where C: Fn(&T, &T) -> Ordering {}

impl<T, C> std::iter::FusedIterator for OrderedEnumerable<T, C> where C: Fn(&T, &T) -> Ordering {}
