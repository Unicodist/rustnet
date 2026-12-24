//! The query operators.

use crate::{Averageable, OrderedEnumerable};
use rustnet_collections::{Dictionary, HashSet, List};
use rustnet_system::{Exception, Result};
use std::borrow::Borrow;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::collections::HashSet as StdHashSet;
use std::fmt::Debug;
use std::hash::Hash;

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

/// `IGrouping<TKey, TElement>`: a key and the elements that share it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grouping<K, T> {
    key: K,
    elements: Vec<T>,
}

impl<K, T> Grouping<K, T> {
    /// `Key`
    pub fn key(&self) -> &K {
        &self.key
    }
    /// The number of elements in the group.
    pub fn count(&self) -> usize {
        self.elements.len()
    }
    /// The elements, in source order.
    pub fn elements(&self) -> &[T] {
        &self.elements
    }
    /// Enumerates the elements by reference.
    pub fn iter(&self) -> std::slice::Iter<'_, T> {
        self.elements.iter()
    }
    /// Splits into the key and the elements.
    pub fn into_parts(self) -> (K, Vec<T>) {
        (self.key, self.elements)
    }
}

impl<K, T> IntoIterator for Grouping<K, T> {
    type Item = T;
    type IntoIter = std::vec::IntoIter<T>;
    fn into_iter(self) -> Self::IntoIter {
        self.elements.into_iter()
    }
}

impl<'g, K, T> IntoIterator for &'g Grouping<K, T> {
    type Item = &'g T;
    type IntoIter = std::slice::Iter<'g, T>;
    fn into_iter(self) -> Self::IntoIter {
        self.elements.iter()
    }
}

fn group<K: Eq + Hash + Clone, T>(
    items: impl Iterator<Item = T>,
    mut key_selector: impl FnMut(&T) -> K,
) -> Vec<Grouping<K, T>> {
    let mut index: HashMap<K, usize> = HashMap::new();
    let mut groups: Vec<Grouping<K, T>> = Vec::new();
    for item in items {
        let key = key_selector(&item);
        match index.get(&key) {
            Some(&i) => groups[i].elements.push(item),
            None => {
                index.insert(key.clone(), groups.len());
                groups.push(Grouping { key, elements: vec![item] });
            }
        }
    }
    groups
}

/// `ILookup<TKey, TElement>`: a one-to-many dictionary built by `to_lookup`.
/// Enumerates groupings in first-seen key order.
#[derive(Debug, Clone)]
pub struct Lookup<K, T> {
    index: HashMap<K, usize>,
    groups: Vec<Grouping<K, T>>,
}

impl<K: Eq + Hash, T> Lookup<K, T> {
    /// The indexer `lookup[key]`: an empty slice for a missing key, like .NET.
    pub fn get<Q>(&self, key: &Q) -> &[T]
    where
        K: Borrow<Q>,
        Q: ?Sized + Hash + Eq,
    {
        self.index.get(key).map(|&i| self.groups[i].elements.as_slice()).unwrap_or(&[])
    }
    /// `Contains(key)`
    pub fn contains<Q>(&self, key: &Q) -> bool
    where
        K: Borrow<Q>,
        Q: ?Sized + Hash + Eq,
    {
        self.index.contains_key(key)
    }
    /// `Count`: the number of keys.
    pub fn count(&self) -> usize {
        self.groups.len()
    }
    /// Enumerates the groupings.
    pub fn iter(&self) -> std::slice::Iter<'_, Grouping<K, T>> {
        self.groups.iter()
    }
}

/// The sequence produced by [`Enumerable::range`].
#[derive(Debug, Clone)]
pub struct RangeIterator {
    next: i64,
    end: i64,
}

impl Iterator for RangeIterator {
    type Item = i32;

    #[inline]
    fn next(&mut self) -> Option<i32> {
        if self.next < self.end {
            let v = self.next as i32;
            self.next += 1;
            Some(v)
        } else {
            None
        }
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        let n = (self.end - self.next) as usize;
        (n, Some(n))
    }

    #[inline]
    fn nth(&mut self, n: usize) -> Option<i32> {
        self.next = self.next.saturating_add(i64::try_from(n).unwrap_or(i64::MAX)).min(self.end);
        self.next()
    }
}

impl DoubleEndedIterator for RangeIterator {
    #[inline]
    fn next_back(&mut self) -> Option<i32> {
        if self.next < self.end {
            self.end -= 1;
            Some(self.end as i32)
        } else {
            None
        }
    }
}

impl ExactSizeIterator for RangeIterator {}
impl std::iter::FusedIterator for RangeIterator {}

/// `System.Linq.Enumerable` static generators.
pub struct Enumerable;

impl Enumerable {
    /// `Enumerable.Range(start, count)`: `count` consecutive integers from `start`.
    ///
    /// # Panics
    ///
    /// Panics with .NET's `ArgumentOutOfRangeException` message when
    /// `start + count - 1` exceeds `i32::MAX`. Use [`Enumerable::try_range`]
    /// to handle that case.
    pub fn range(start: i32, count: usize) -> RangeIterator {
        Self::try_range(start, count).unwrap_or_else(|e| panic!("{e}"))
    }

    /// `Enumerable.Range` that returns the `ArgumentOutOfRangeException`
    /// instead of panicking.
    pub fn try_range(start: i32, count: usize) -> Result<RangeIterator> {
        let next = i64::from(start);
        let end = i64::try_from(count)
            .ok()
            .and_then(|c| next.checked_add(c))
            .filter(|&end| end <= i64::from(i32::MAX) + 1)
            .ok_or_else(|| {
                Exception::argument_out_of_range("count", "start + count - 1 is larger than Int32.MaxValue.")
            })?;
        Ok(RangeIterator { next, end })
    }

    /// `Enumerable.Repeat(element, count)`
    pub fn repeat<T: Clone>(element: T, count: usize) -> std::iter::RepeatN<T> {
        std::iter::repeat_n(element, count)
    }

    /// `Enumerable.Empty<T>()`
    pub fn empty<T>() -> std::iter::Empty<T> {
        std::iter::empty()
    }
}

/// The sequence produced by [`IEnumerable::default_if_empty`]. Checks the
/// source for emptiness only when first enumerated.
#[derive(Debug, Clone)]
pub struct DefaultIfEmpty<I: Iterator> {
    source: I,
    state: DefaultState<I::Item>,
}

#[derive(Debug, Clone)]
enum DefaultState<T> {
    NotStarted(T),
    Passthrough,
    Done,
}

impl<I: Iterator> Iterator for DefaultIfEmpty<I> {
    type Item = I::Item;

    fn next(&mut self) -> Option<I::Item> {
        match std::mem::replace(&mut self.state, DefaultState::Done) {
            DefaultState::NotStarted(default) => match self.source.next() {
                Some(x) => {
                    self.state = DefaultState::Passthrough;
                    Some(x)
                }
                None => Some(default),
            },
            DefaultState::Passthrough => {
                let next = self.source.next();
                if next.is_some() {
                    self.state = DefaultState::Passthrough;
                }
                next
            }
            DefaultState::Done => None,
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        match self.state {
            DefaultState::NotStarted(_) => {
                let (lo, hi) = self.source.size_hint();
                (lo.max(1), hi.map(|h| h.max(1)))
            }
            DefaultState::Passthrough => self.source.size_hint(),
            DefaultState::Done => (0, Some(0)),
        }
    }
}

impl<I: Iterator> std::iter::FusedIterator for DefaultIfEmpty<I> {}

/// `IEnumerable<T>` with the LINQ extension methods. Implemented for every
/// `Iterator`, so call these on `.iter()`, `.into_iter()` or any adapter.
/// Operators are lazy where .NET's are; buffering operators (`order_by`,
/// `group_by`, `reverse`, `join`) consume the source when first enumerated or
/// called.
pub trait IEnumerable: Iterator + Sized {
    // ----- Filtering and projection -----

    /// `Where(predicate)`
    fn where_<P>(self, predicate: P) -> std::iter::Filter<Self, P>
    where
        P: FnMut(&Self::Item) -> bool,
    {
        self.filter(predicate)
    }

    /// `Where((x, index) => ...)`
    fn where_with_index<P>(self, mut predicate: P) -> impl Iterator<Item = Self::Item>
    where
        P: FnMut(&Self::Item, usize) -> bool,
    {
        self.enumerate().filter(move |(i, x)| predicate(x, *i)).map(|(_, x)| x)
    }

    /// `Select(selector)`
    fn select<B, F>(self, selector: F) -> std::iter::Map<Self, F>
    where
        F: FnMut(Self::Item) -> B,
    {
        self.map(selector)
    }

    /// `Select((x, index) => ...)`
    fn select_with_index<B, F>(self, mut selector: F) -> impl Iterator<Item = B>
    where
        F: FnMut(Self::Item, usize) -> B,
    {
        self.enumerate().map(move |(i, x)| selector(x, i))
    }

    /// `SelectMany(selector)`
    fn select_many<U, F>(self, selector: F) -> std::iter::FlatMap<Self, U, F>
    where
        U: IntoIterator,
        F: FnMut(Self::Item) -> U,
    {
        self.flat_map(selector)
    }

    /// `OfType<T>()` generalized: keeps the items `selector` can convert.
    fn of_type<B, F>(self, selector: F) -> std::iter::FilterMap<Self, F>
    where
        F: FnMut(Self::Item) -> Option<B>,
    {
        self.filter_map(selector)
    }

    // ----- Element operators -----

    /// `First()`: fails with `InvalidOperationException` on an empty sequence.
    fn first(mut self) -> Result<Self::Item> {
        self.next().ok_or_else(no_elements)
    }

    /// `First(predicate)`
    fn first_where(mut self, predicate: impl FnMut(&Self::Item) -> bool) -> Result<Self::Item> {
        self.find(predicate).ok_or_else(no_match)
    }

    /// `FirstOrDefault()`
    fn first_or_default(mut self) -> Self::Item
    where
        Self::Item: Default,
    {
        self.next().unwrap_or_default()
    }

    /// `FirstOrDefault(predicate)`
    fn first_or_default_where(mut self, predicate: impl FnMut(&Self::Item) -> bool) -> Self::Item
    where
        Self::Item: Default,
    {
        self.find(predicate).unwrap_or_default()
    }

    /// `Last(predicate)`
    fn last_where(self, mut predicate: impl FnMut(&Self::Item) -> bool) -> Result<Self::Item> {
        self.filter(|x| predicate(x)).last().ok_or_else(no_match)
    }

    /// `LastOrDefault()`
    fn last_or_default(self) -> Self::Item
    where
        Self::Item: Default,
    {
        self.last().unwrap_or_default()
    }

    /// `Single()`: fails unless the sequence has exactly one element.
    fn single(mut self) -> Result<Self::Item> {
        let first = self.next().ok_or_else(no_elements)?;
        if self.next().is_some() {
            return Err(more_than_one());
        }
        Ok(first)
    }

    /// `Single(predicate)`
    fn single_where(self, mut predicate: impl FnMut(&Self::Item) -> bool) -> Result<Self::Item> {
        let mut matches = self.filter(|x| predicate(x));
        let first = matches.next().ok_or_else(no_match)?;
        if matches.next().is_some() {
            return Err(more_than_one_match());
        }
        Ok(first)
    }

    /// `SingleOrDefault()`: default when empty, error when more than one.
    fn single_or_default(mut self) -> Result<Self::Item>
    where
        Self::Item: Default,
    {
        match self.next() {
            None => Ok(Default::default()),
            Some(first) if self.next().is_none() => Ok(first),
            Some(_) => Err(more_than_one()),
        }
    }

    /// `ElementAt(index)`
    fn element_at(mut self, index: usize) -> Result<Self::Item> {
        self.nth(index).ok_or_else(|| {
            Exception::argument_out_of_range(
                "index",
                "Index was out of range. Must be non-negative and less than the size of the collection.",
            )
        })
    }

    /// `ElementAtOrDefault(index)`
    fn element_at_or_default(mut self, index: usize) -> Self::Item
    where
        Self::Item: Default,
    {
        self.nth(index).unwrap_or_default()
    }

    /// `DefaultIfEmpty()`: lazy, like .NET.
    fn default_if_empty(self) -> DefaultIfEmpty<Self>
    where
        Self::Item: Default,
    {
        self.default_if_empty_with(Default::default())
    }

    /// `DefaultIfEmpty(defaultValue)`
    fn default_if_empty_with(self, default_value: Self::Item) -> DefaultIfEmpty<Self> {
        DefaultIfEmpty { source: self, state: DefaultState::NotStarted(default_value) }
    }

    // ----- Quantifiers and aggregates -----

    /// `Any()`: whether the sequence has at least one element.
    fn has_any(mut self) -> bool {
        self.next().is_some()
    }

    /// `Contains(value)`
    fn contains(mut self, value: &Self::Item) -> bool
    where
        Self::Item: PartialEq,
    {
        self.any(|x| x == *value)
    }

    /// `Count(predicate)`
    fn count_where(self, mut predicate: impl FnMut(&Self::Item) -> bool) -> usize {
        self.filter(|x| predicate(x)).count()
    }

    /// `Average()`: fails on an empty sequence. The result is a `Decimal`
    /// for a sequence of `Decimal` and `f64` for the other number types.
    ///
    /// ```
    /// use rustnet_linq::prelude::*;
    /// use rustnet_system::decimal;
    ///
    /// assert_eq!([1i32, 2].into_iter().average()?, 1.5);
    /// assert_eq!([decimal!(0.1), decimal!(0.2)].into_iter().average()?, decimal!(0.15));
    /// # Ok::<(), rustnet_system::Exception>(())
    /// ```
    fn average(self) -> Result<<Self::Item as Averageable>::Average>
    where
        Self::Item: Averageable,
    {
        self.average_by(|x| x)
    }

    /// `Average(selector)`
    fn average_by<T: Averageable>(mut self, mut selector: impl FnMut(Self::Item) -> T) -> Result<T::Average> {
        let (sum, n) = self.try_fold((T::Sum::default(), 0usize), |(mut sum, n), x| {
            selector(x).add_to(&mut sum)?;
            Ok::<_, Exception>((sum, n + 1))
        })?;
        if n == 0 { Err(no_elements()) } else { Ok(T::divide(sum, n)) }
    }

    /// `Sum(selector)`
    fn sum_by<S>(self, selector: impl FnMut(Self::Item) -> S) -> S
    where
        S: std::iter::Sum<S>,
    {
        self.map(selector).sum()
    }

    /// `Aggregate(func)`: fails on an empty sequence.
    fn aggregate(self, func: impl FnMut(Self::Item, Self::Item) -> Self::Item) -> Result<Self::Item> {
        self.reduce(func).ok_or_else(no_elements)
    }

    /// `Aggregate(seed, func)`
    fn aggregate_with_seed<A>(self, seed: A, func: impl FnMut(A, Self::Item) -> A) -> A {
        self.fold(seed, func)
    }

    /// `SequenceEqual(other)`
    fn sequence_equal<I>(self, other: I) -> bool
    where
        I: IntoIterator,
        Self::Item: PartialEq<I::Item>,
    {
        self.eq(other)
    }

    // ----- Set operators -----

    /// `Distinct()`: lazy, keeps the first occurrence.
    fn distinct(self) -> impl Iterator<Item = Self::Item>
    where
        Self::Item: Eq + Hash + Clone,
    {
        let mut seen = StdHashSet::new();
        self.filter(move |x| seen.insert(x.clone()))
    }

    /// `DistinctBy(keySelector)`
    fn distinct_by<K, F>(self, mut key_selector: F) -> impl Iterator<Item = Self::Item>
    where
        K: Eq + Hash,
        F: FnMut(&Self::Item) -> K,
    {
        let mut seen = StdHashSet::new();
        self.filter(move |x| seen.insert(key_selector(x)))
    }

    /// `Union(second)`
    fn union<I>(self, second: I) -> impl Iterator<Item = Self::Item>
    where
        I: IntoIterator<Item = Self::Item>,
        Self::Item: Eq + Hash + Clone,
    {
        self.chain(second).distinct()
    }

    /// `Intersect(second)`
    fn intersect<I>(self, second: I) -> impl Iterator<Item = Self::Item>
    where
        I: IntoIterator<Item = Self::Item>,
        Self::Item: Eq + Hash,
    {
        let mut keep: StdHashSet<Self::Item> = second.into_iter().collect();
        self.filter_map(move |x| keep.take(&x))
    }

    /// `Except(second)`
    fn except<I>(self, second: I) -> impl Iterator<Item = Self::Item>
    where
        I: IntoIterator<Item = Self::Item>,
        Self::Item: Eq + Hash + Clone,
    {
        let mut seen: StdHashSet<Self::Item> = second.into_iter().collect();
        self.filter(move |x| seen.insert(x.clone()))
    }

    // ----- Concatenation and partitioning -----

    /// `Concat(second)`
    fn concat<I>(self, second: I) -> std::iter::Chain<Self, I::IntoIter>
    where
        I: IntoIterator<Item = Self::Item>,
    {
        self.chain(second)
    }

    /// `Append(element)`
    fn append(self, element: Self::Item) -> std::iter::Chain<Self, std::iter::Once<Self::Item>> {
        self.chain(std::iter::once(element))
    }

    /// `Prepend(element)`
    fn prepend(self, element: Self::Item) -> std::iter::Chain<std::iter::Once<Self::Item>, Self> {
        std::iter::once(element).chain(self)
    }

    /// `Reverse()`: buffers the sequence (works for any iterator, unlike `rev`).
    fn reverse(self) -> std::iter::Rev<std::vec::IntoIter<Self::Item>> {
        self.collect::<Vec<_>>().into_iter().rev()
    }

    /// `SkipLast(count)`
    fn skip_last(self, count: usize) -> std::vec::IntoIter<Self::Item> {
        let mut v: Vec<_> = self.collect();
        v.truncate(v.len().saturating_sub(count));
        v.into_iter()
    }

    /// `TakeLast(count)`
    fn take_last(self, count: usize) -> std::vec::IntoIter<Self::Item> {
        let mut v: Vec<_> = self.collect();
        let start = v.len().saturating_sub(count);
        v.drain(..start);
        v.into_iter()
    }

    /// `Chunk(size)`: arrays of up to `size` elements.
    ///
    /// # Panics
    ///
    /// Panics with .NET's `ArgumentOutOfRangeException` message when `size` is 0.
    fn chunk(self, size: usize) -> impl Iterator<Item = Vec<Self::Item>> {
        assert!(size > 0, "{}", Exception::argument_out_of_range("size", "size must be greater than zero."));
        let mut it = self;
        std::iter::from_fn(move || {
            let chunk: Vec<_> = it.by_ref().take(size).collect();
            if chunk.is_empty() { None } else { Some(chunk) }
        })
    }

    // ----- Ordering -----

    /// `OrderBy(keySelector)`: a stable sort.
    fn order_by<K, F>(
        self,
        key_selector: F,
    ) -> OrderedEnumerable<Self::Item, impl Fn(&Self::Item, &Self::Item) -> Ordering>
    where
        K: Ord,
        F: Fn(&Self::Item) -> K,
    {
        OrderedEnumerable::new(self.collect(), move |a: &Self::Item, b: &Self::Item| {
            key_selector(a).cmp(&key_selector(b))
        })
    }

    /// `OrderByDescending(keySelector)`: a stable sort, descending.
    fn order_by_descending<K, F>(
        self,
        key_selector: F,
    ) -> OrderedEnumerable<Self::Item, impl Fn(&Self::Item, &Self::Item) -> Ordering>
    where
        K: Ord,
        F: Fn(&Self::Item) -> K,
    {
        OrderedEnumerable::new(self.collect(), move |a: &Self::Item, b: &Self::Item| {
            key_selector(b).cmp(&key_selector(a))
        })
    }

    /// `OrderBy(keySelector, comparer)` expressed as a comparison delegate.
    fn order_by_comparer<C>(self, comparer: C) -> OrderedEnumerable<Self::Item, C>
    where
        C: Fn(&Self::Item, &Self::Item) -> Ordering,
    {
        OrderedEnumerable::new(self.collect(), comparer)
    }

    /// `Order()` (.NET 7): sorts by the elements themselves.
    fn order(self) -> OrderedEnumerable<Self::Item, impl Fn(&Self::Item, &Self::Item) -> Ordering>
    where
        Self::Item: Ord,
    {
        OrderedEnumerable::new(self.collect(), |a: &Self::Item, b: &Self::Item| a.cmp(b))
    }

    /// `OrderDescending()` (.NET 7)
    fn order_descending(self) -> OrderedEnumerable<Self::Item, impl Fn(&Self::Item, &Self::Item) -> Ordering>
    where
        Self::Item: Ord,
    {
        OrderedEnumerable::new(self.collect(), |a: &Self::Item, b: &Self::Item| b.cmp(a))
    }

    // ----- Grouping and joining -----

    /// `GroupBy(keySelector)`: groups in first-seen key order.
    fn group_by<K, F>(self, key_selector: F) -> std::vec::IntoIter<Grouping<K, Self::Item>>
    where
        K: Eq + Hash + Clone,
        F: FnMut(&Self::Item) -> K,
    {
        group(self, key_selector).into_iter()
    }

    /// `ToLookup(keySelector)`
    fn to_lookup<K, F>(self, key_selector: F) -> Lookup<K, Self::Item>
    where
        K: Eq + Hash + Clone,
        F: FnMut(&Self::Item) -> K,
    {
        let groups = group(self, key_selector);
        let index = groups.iter().enumerate().map(|(i, g)| (g.key.clone(), i)).collect();
        Lookup { index, groups }
    }

    /// `Join(inner, outerKeySelector, innerKeySelector, resultSelector)`: an
    /// inner equi-join that preserves the outer order.
    fn join<I, K, R>(
        self,
        inner: I,
        mut outer_key_selector: impl FnMut(&Self::Item) -> K,
        inner_key_selector: impl FnMut(&I::Item) -> K,
        mut result_selector: impl FnMut(&Self::Item, &I::Item) -> R,
    ) -> std::vec::IntoIter<R>
    where
        I: IntoIterator,
        K: Eq + Hash + Clone,
    {
        let lookup = inner.into_iter().to_lookup(inner_key_selector);
        let mut out = Vec::new();
        for o in self {
            for i in lookup.get(&outer_key_selector(&o)) {
                out.push(result_selector(&o, i));
            }
        }
        out.into_iter()
    }

    /// `GroupJoin(inner, outerKeySelector, innerKeySelector, resultSelector)`
    fn group_join<I, K, R>(
        self,
        inner: I,
        mut outer_key_selector: impl FnMut(&Self::Item) -> K,
        inner_key_selector: impl FnMut(&I::Item) -> K,
        mut result_selector: impl FnMut(Self::Item, &[I::Item]) -> R,
    ) -> std::vec::IntoIter<R>
    where
        I: IntoIterator,
        K: Eq + Hash + Clone,
    {
        let lookup = inner.into_iter().to_lookup(inner_key_selector);
        self.map(|o| {
            let key = outer_key_selector(&o);
            result_selector(o, lookup.get(&key))
        })
        .collect::<Vec<_>>()
        .into_iter()
    }

    // ----- Conversion -----

    /// `ToList()`
    fn to_list(self) -> List<Self::Item> {
        self.collect()
    }

    /// `ToArray()`
    fn to_array(self) -> Vec<Self::Item> {
        self.collect()
    }

    /// `ToHashSet()`
    fn to_hash_set(self) -> HashSet<Self::Item>
    where
        Self::Item: Eq + Hash,
    {
        self.collect()
    }

    /// `ToDictionary(keySelector, elementSelector)`: fails with
    /// `ArgumentException` on a duplicate key.
    fn to_dictionary<K, V>(
        self,
        mut key_selector: impl FnMut(&Self::Item) -> K,
        mut element_selector: impl FnMut(Self::Item) -> V,
    ) -> Result<Dictionary<K, V>>
    where
        K: Eq + Hash + Debug,
    {
        let mut d = Dictionary::new();
        for x in self {
            let k = key_selector(&x);
            d.add(k, element_selector(x))?;
        }
        Ok(d)
    }
}

impl<I: Iterator> IEnumerable for I {}

#[cfg(test)]
mod tests {
    use super::*;
    use rustnet_system::ExceptionKind;
    use rustnet_system::{Decimal, decimal};

    #[test]
    fn element_operators() {
        let v = [1, 2, 3, 4];
        assert_eq!(v.iter().first().unwrap(), &1);
        assert_eq!(Enumerable::empty::<i32>().first().unwrap_err().message(), "Sequence contains no elements");
        assert_eq!(v.iter().copied().first_where(|x| x % 2 == 0).unwrap(), 2);
        assert!(v.iter().first_where(|x| **x > 9).is_err());
        assert_eq!(v.iter().copied().first_or_default_where(|x| *x > 9), 0);
        assert_eq!(v.iter().copied().last_where(|x| x % 2 == 1).unwrap(), 3);
        assert_eq!(Enumerable::empty::<i32>().last_or_default(), 0);
        assert_eq!([7].iter().single().unwrap(), &7);
        assert_eq!(v.iter().single().unwrap_err().kind(), &ExceptionKind::InvalidOperationException);
        assert_eq!(v.iter().copied().single_where(|x| *x == 3).unwrap(), 3);
        assert!(v.iter().single_where(|x| **x > 1).is_err());
        assert_eq!(Enumerable::empty::<i32>().single_or_default().unwrap(), 0);
        assert!(v.iter().copied().single_or_default().is_err());
        assert_eq!(v.iter().element_at(2).unwrap(), &3);
        assert!(v.iter().element_at(9).is_err());
        assert_eq!(v.iter().copied().element_at_or_default(9), 0);
        assert_eq!(Enumerable::empty::<i32>().default_if_empty().to_array(), [0]);
        assert_eq!(v.iter().copied().default_if_empty_with(9).count(), 4);
    }

    #[test]
    fn aggregates() {
        let v = [1, 2, 3, 4];
        assert!(v.iter().has_any());
        assert!(!Enumerable::empty::<i32>().has_any());
        assert!(v.iter().copied().contains(&3));
        assert_eq!(v.iter().count_where(|x| **x > 1), 3);
        assert_eq!(v.iter().copied().average().unwrap(), 2.5);
        assert!(Enumerable::empty::<i32>().average().is_err());
        assert_eq!(v.iter().average_by(|&x| Decimal::from(x)).unwrap(), decimal!(2.5));
        assert_eq!([decimal!(1.10), decimal!(2.20)].iter().sum::<Decimal>(), decimal!(3.3));
        assert!(Enumerable::empty::<Decimal>().average().is_err());
        assert_eq!([(1i64 << 53) + 1, 1, 1].into_iter().average().unwrap(), 9_007_199_254_740_995.0 / 3.0);
        assert_eq!([i64::MAX, i64::MIN].into_iter().average().unwrap(), -0.5);
        assert!([Decimal::MAX_VALUE; 2].into_iter().average().is_err(), "the sum overflows");
        assert_eq!(["a", "bb"].iter().sum_by(|s| s.len()), 3);
        assert_eq!(v.iter().copied().aggregate(|a, b| a * b).unwrap(), 24);
        assert_eq!(v.iter().aggregate_with_seed(String::new(), |acc, x| acc + &x.to_string()), "1234");
        assert!(v.iter().copied().sequence_equal([1, 2, 3, 4]));
        assert!(!v.iter().copied().sequence_equal([1, 2]));
    }

    #[test]
    fn projection_and_sets() {
        let words = ["apple", "Avocado", "banana", "apple", "cherry"];
        assert_eq!(words.iter().distinct().count(), 4);
        assert_eq!(
            words.iter().distinct_by(|w| w.to_lowercase().chars().next()).to_array(),
            [&"apple", &"banana", &"cherry"]
        );
        assert_eq!([1, 2].into_iter().union([2, 3]).to_array(), [1, 2, 3]);
        assert_eq!([1, 2, 3, 2].into_iter().intersect([2, 3, 4]).to_array(), [2, 3]);
        assert_eq!([1, 2, 3, 1].into_iter().except([2]).to_array(), [1, 3]);
        assert_eq!(words.iter().where_with_index(|_, i| i % 2 == 0).count(), 3);
        assert_eq!([10, 20].iter().select_with_index(|x, i| x + i).to_array(), [10, 21]);
        assert_eq!([[1, 2], [3, 4]].iter().select_many(|a| a.iter()).sum::<i32>(), 10);
        assert_eq!(["1", "x", "3"].iter().of_type(|s| s.parse::<i32>().ok()).to_array(), [1, 3]);
    }

    #[test]
    fn partitioning() {
        let r = || Enumerable::range(1, 5);
        assert_eq!(r().to_array(), [1, 2, 3, 4, 5]);
        assert_eq!(r().reverse().to_array(), [5, 4, 3, 2, 1]);
        assert_eq!(r().skip_last(2).to_array(), [1, 2, 3]);
        assert_eq!(r().take_last(2).to_array(), [4, 5]);
        assert_eq!(r().take_last(9).count(), 5);
        assert_eq!(r().chunk(2).to_array(), [vec![1, 2], vec![3, 4], vec![5]]);
        assert_eq!(r().prepend(0).append(6).concat([7]).count(), 8);
        assert_eq!(Enumerable::repeat("x", 3).to_array(), ["x", "x", "x"]);
        assert_eq!(Enumerable::range(i32::MAX, 1).to_array(), [i32::MAX]);
        assert_eq!(Enumerable::range(i32::MIN, 2).rev().to_array(), [i32::MIN + 1, i32::MIN]);
        assert_eq!(Enumerable::range(0, 1usize << 31).len(), 1usize << 31);
        assert_eq!(Enumerable::range(5, 0).count(), 0);
        assert!(Enumerable::try_range(i32::MAX, 2).is_err());
        assert!(Enumerable::try_range(0, usize::MAX).is_err());
        assert_eq!(Enumerable::range(0, 10).nth(3), Some(3));
        assert_eq!(Enumerable::range(0, 10).nth(30), None);
    }

    #[test]
    fn default_if_empty_is_lazy() {
        let mut pulled = 0;
        let q = [1, 2].into_iter().inspect(|_| pulled += 1).default_if_empty();
        drop(q);
        assert_eq!(pulled, 0);
        assert_eq!([1, 2].into_iter().default_if_empty().to_array(), [1, 2]);
        // A non-fused source that yields after None must not leak items.
        let mut calls = 0;
        let flaky = std::iter::from_fn(|| {
            calls += 1;
            if calls == 2 { Some(5) } else { None }
        });
        assert_eq!(flaky.default_if_empty().to_array(), [0]);
    }

    #[test]
    fn ordering_is_stable_with_then_by() {
        let people = [("bob", 30), ("amy", 25), ("cat", 30), ("dan", 25)];
        let by_age_then_name_desc: Vec<_> =
            people.iter().order_by(|p| p.1).then_by_descending(|p| p.0).select(|p| p.0).to_array();
        assert_eq!(by_age_then_name_desc, ["dan", "amy", "cat", "bob"]);
        let stable: Vec<_> = people.iter().order_by_descending(|p| p.1).select(|p| p.0).to_array();
        assert_eq!(stable, ["bob", "cat", "amy", "dan"]);
        assert_eq!([3, 1, 2].into_iter().order().to_array(), [1, 2, 3]);
        assert_eq!([3, 1, 2].into_iter().order_descending().rev().to_array(), [1, 2, 3]);
        let custom = ["bb", "a", "ccc"].iter().order_by(|s| s.len() % 2).then_by_comparer(|a, b| b.len().cmp(&a.len()));
        assert_eq!(custom.len(), 3);
        assert_eq!(custom.to_array(), [&"bb", &"ccc", &"a"]);
        assert_eq!([2, 3, 1].into_iter().order_by_comparer(|a, b| b.cmp(a)).to_array(), [3, 2, 1]);
    }

    #[test]
    fn then_by_after_partial_enumeration_keeps_full_order() {
        let mut ordered = [(1, 'b'), (0, 'z'), (1, 'a'), (2, 'c'), (1, 'c')].into_iter().order_by(|p| p.0);
        assert_eq!(ordered.next(), Some((0, 'z')));
        let rest: Vec<_> = ordered.then_by_descending(|p| p.1).collect();
        assert_eq!(rest, [(1, 'c'), (1, 'b'), (1, 'a'), (2, 'c')]);
    }

    #[test]
    fn grouping_and_lookup() {
        let words = ["one", "two", "three", "four", "five", "six"];
        let groups: Vec<_> = words.iter().group_by(|w| w.len()).collect();
        assert_eq!(groups.iter().map(|g| *g.key()).to_array(), [3, 5, 4]);
        assert_eq!(groups[0].elements(), [&"one", &"two", &"six"]);
        let lookup = words.iter().copied().to_lookup(|w| w.chars().next().unwrap());
        assert_eq!(lookup.get(&'t'), ["two", "three"]);
        assert!(lookup.get(&'z').is_empty());
        assert!(lookup.contains(&'f'));
        assert_eq!(lookup.count(), 4);
    }

    #[test]
    fn joins() {
        let customers = [(1, "Ada"), (2, "Alan"), (3, "Grace")];
        let orders = [(10, 1), (11, 3), (12, 1)];
        let joined: Vec<_> =
            customers.iter().join(orders.iter(), |c| c.0, |o| o.1, |c, o| format!("{}:{}", c.1, o.0)).collect();
        assert_eq!(joined, ["Ada:10", "Ada:12", "Grace:11"]);
        let counts: Vec<_> =
            customers.iter().group_join(orders.iter(), |c| c.0, |o| o.1, |c, os| (c.1, os.len())).collect();
        assert_eq!(counts, [("Ada", 2), ("Alan", 0), ("Grace", 1)]);
    }

    #[test]
    fn conversions() {
        let d = ["a", "bb"].iter().to_dictionary(|s| s.len(), |s| s.to_uppercase()).unwrap();
        assert_eq!(d[&2], "BB");
        let err = ["a", "b"].iter().to_dictionary(|s| s.len(), |s| *s).unwrap_err();
        assert_eq!(err.kind(), &ExceptionKind::ArgumentException);
        assert_eq!([1, 1, 2].into_iter().to_hash_set().count(), 2);
        assert_eq!([1, 2].into_iter().to_list().count(), 2);
    }

    #[test]
    fn where_is_lazy() {
        let mut calls = 0;
        let first = Enumerable::range(1, 1000)
            .where_(|x| {
                calls += 1;
                x % 7 == 0
            })
            .first()
            .unwrap();
        assert_eq!(first, 7);
        assert_eq!(calls, 7);
    }
}
