//! `System.Collections.Generic.SortedList<TKey, TValue>`

use crate::{DefaultComparer, IComparer};
use rustnet_system::{Exception, ExceptionKind, Result};
use std::borrow::Borrow;
use std::fmt;
use std::iter::FusedIterator;
use std::ops::Index;

fn index_out_of_range() -> Exception {
    Exception::argument_out_of_range(
        "index",
        "Index was out of range. Must be non-negative and less than the size of the collection.",
    )
}

/// `SortedList<TKey, TValue>`: key/value pairs kept sorted by key in two
/// parallel arrays.
///
/// Lookups are binary searches (O(log n)); inserting or removing shifts the
/// arrays (O(n)), so it suits maps that are built once (or in key order) and
/// read often. Compared with [`SortedDictionary`](crate::SortedDictionary)
/// it uses less memory, iterates faster and supports access by index
/// ([`get_key_at_index`](Self::get_key_at_index), [`keys`](Self::keys)).
///
/// The key order comes from `C`, an [`IComparer`] that defaults to the
/// natural order of `K`; any `Fn(&K, &K) -> Ordering` closure works too.
///
/// ```
/// use rustnet_collections::SortedList;
///
/// let mut list = SortedList::new();
/// list.add("cherry", 3).unwrap();
/// list.add("apple", 1).unwrap();
/// list.add("banana", 2).unwrap();
/// assert!(list.add("apple", 9).is_err()); // ArgumentException
/// assert_eq!(list.keys(), ["apple", "banana", "cherry"]);
/// assert_eq!(list["banana"], 2);
/// assert_eq!(list.index_of_key("cherry"), Some(2));
/// assert_eq!(list.get_value_at_index(0).unwrap(), &1);
/// ```
#[derive(Clone)]
pub struct SortedList<K, V, C = DefaultComparer> {
    keys: Vec<K>,
    values: Vec<V>,
    comparer: C,
}

impl<K: Ord, V> SortedList<K, V> {
    /// `new SortedList<TKey, TValue>()`
    pub fn new() -> Self {
        Self::with_comparer(DefaultComparer)
    }

    /// `new SortedList<TKey, TValue>(capacity)`
    pub fn with_capacity(capacity: usize) -> Self {
        Self::with_capacity_and_comparer(capacity, DefaultComparer)
    }
}

impl<K: Ord, V> Default for SortedList<K, V> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K, V, C: IComparer<K>> SortedList<K, V, C> {
    /// `new SortedList<TKey, TValue>(comparer)`
    pub fn with_comparer(comparer: C) -> Self {
        Self { keys: Vec::new(), values: Vec::new(), comparer }
    }

    /// `new SortedList<TKey, TValue>(capacity, comparer)`
    pub fn with_capacity_and_comparer(capacity: usize, comparer: C) -> Self {
        Self { keys: Vec::with_capacity(capacity), values: Vec::with_capacity(capacity), comparer }
    }

    /// `Count`
    pub fn count(&self) -> usize {
        self.keys.len()
    }

    /// `Capacity`
    pub fn capacity(&self) -> usize {
        self.keys.capacity().min(self.values.capacity())
    }

    /// The `Capacity` setter: fails with `ArgumentOutOfRangeException` if
    /// `capacity` is less than `Count`.
    pub fn set_capacity(&mut self, capacity: usize) -> Result<()> {
        if capacity < self.keys.len() {
            return Err(Exception::argument_out_of_range("value", "capacity was less than the current size."));
        }
        if capacity > self.keys.capacity() {
            self.keys.reserve_exact(capacity - self.keys.len());
            self.values.reserve_exact(capacity - self.values.len());
        } else {
            self.keys.shrink_to(capacity);
            self.values.shrink_to(capacity);
        }
        Ok(())
    }

    /// `Comparer`
    pub fn comparer(&self) -> &C {
        &self.comparer
    }

    /// `Keys`: the keys in sorted order.
    pub fn keys(&self) -> &[K] {
        &self.keys
    }

    /// `Values`: the values in key order.
    pub fn values(&self) -> &[V] {
        &self.values
    }

    /// The values in key order, mutably (keys cannot change: that would
    /// break the order).
    pub fn values_mut(&mut self) -> &mut [V] {
        &mut self.values
    }

    /// Binary search for `key`: `Ok(index)` if present, `Err(insertion point)`.
    fn search<Q>(&self, key: &Q) -> std::result::Result<usize, usize>
    where
        K: Borrow<Q>,
        Q: ?Sized,
        C: IComparer<Q>,
    {
        self.keys.binary_search_by(|k| self.comparer.compare(k.borrow(), key))
    }

    /// `Add(key, value)`: fails with `ArgumentException` if the key exists.
    pub fn add(&mut self, key: K, value: V) -> Result<()>
    where
        K: fmt::Debug,
    {
        match self.search(&key) {
            // Like .NET, the duplicate-key `ArgumentException` has no parameter name.
            Ok(_) => Err(Exception::of_kind(
                ExceptionKind::ArgumentException,
                format!("An item with the same key has already been added. Key: {key:?}"),
            )),
            Err(i) => {
                self.insert_at(i, key, value);
                Ok(())
            }
        }
    }

    /// `TryAdd(key, value)`: returns `false` and leaves the list unchanged if
    /// the key exists.
    pub fn try_add(&mut self, key: K, value: V) -> bool {
        match self.search(&key) {
            Ok(_) => false,
            Err(i) => {
                self.insert_at(i, key, value);
                true
            }
        }
    }

    /// The indexer setter `list[key] = value`: inserts or overwrites. Returns
    /// the previous value, if any.
    pub fn set(&mut self, key: K, value: V) -> Option<V> {
        match self.search(&key) {
            Ok(i) => Some(std::mem::replace(&mut self.values[i], value)),
            Err(i) => {
                self.insert_at(i, key, value);
                None
            }
        }
    }

    fn insert_at(&mut self, index: usize, key: K, value: V) {
        self.keys.insert(index, key);
        self.values.insert(index, value);
    }

    /// The indexer getter `list[key]`: fails with `KeyNotFoundException`.
    pub fn get<Q>(&self, key: &Q) -> Result<&V>
    where
        K: Borrow<Q>,
        Q: ?Sized + fmt::Debug,
        C: IComparer<Q>,
    {
        self.try_get_value(key).ok_or_else(|| Exception::key_not_found(key))
    }

    /// Mutable indexer access: fails with `KeyNotFoundException`.
    pub fn get_mut<Q>(&mut self, key: &Q) -> Result<&mut V>
    where
        K: Borrow<Q>,
        Q: ?Sized + fmt::Debug,
        C: IComparer<Q>,
    {
        match self.search(key) {
            Ok(i) => Ok(&mut self.values[i]),
            Err(_) => Err(Exception::key_not_found(key)),
        }
    }

    /// `TryGetValue(key, out value)`
    pub fn try_get_value<Q>(&self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
        Q: ?Sized,
        C: IComparer<Q>,
    {
        self.search(key).ok().map(|i| &self.values[i])
    }

    /// `GetValueOrDefault(key)`
    pub fn get_value_or_default<Q>(&self, key: &Q) -> V
    where
        K: Borrow<Q>,
        Q: ?Sized,
        C: IComparer<Q>,
        V: Clone + Default,
    {
        self.try_get_value(key).cloned().unwrap_or_default()
    }

    /// `ContainsKey(key)`
    pub fn contains_key<Q>(&self, key: &Q) -> bool
    where
        K: Borrow<Q>,
        Q: ?Sized,
        C: IComparer<Q>,
    {
        self.search(key).is_ok()
    }

    /// `ContainsValue(value)`: a linear scan.
    pub fn contains_value(&self, value: &V) -> bool
    where
        V: PartialEq,
    {
        self.values.contains(value)
    }

    /// `IndexOfKey(key)`: `None` where .NET returns -1.
    pub fn index_of_key<Q>(&self, key: &Q) -> Option<usize>
    where
        K: Borrow<Q>,
        Q: ?Sized,
        C: IComparer<Q>,
    {
        self.search(key).ok()
    }

    /// `IndexOfValue(value)`: `None` where .NET returns -1.
    pub fn index_of_value(&self, value: &V) -> Option<usize>
    where
        V: PartialEq,
    {
        self.values.iter().position(|v| v == value)
    }

    /// `GetKeyAtIndex(index)`: fails with `ArgumentOutOfRangeException`.
    pub fn get_key_at_index(&self, index: usize) -> Result<&K> {
        self.keys.get(index).ok_or_else(index_out_of_range)
    }

    /// `GetValueAtIndex(index)`: fails with `ArgumentOutOfRangeException`.
    pub fn get_value_at_index(&self, index: usize) -> Result<&V> {
        self.values.get(index).ok_or_else(index_out_of_range)
    }

    /// `SetValueAtIndex(index, value)`: fails with `ArgumentOutOfRangeException`.
    /// Returns the previous value.
    pub fn set_value_at_index(&mut self, index: usize, value: V) -> Result<V> {
        let slot = self.values.get_mut(index).ok_or_else(index_out_of_range)?;
        Ok(std::mem::replace(slot, value))
    }

    /// `Remove(key)`: returns whether the key was found.
    pub fn remove<Q>(&mut self, key: &Q) -> bool
    where
        K: Borrow<Q>,
        Q: ?Sized,
        C: IComparer<Q>,
    {
        self.remove_value(key).is_some()
    }

    /// `Remove(key, out value)`: removes the key and returns its value.
    pub fn remove_value<Q>(&mut self, key: &Q) -> Option<V>
    where
        K: Borrow<Q>,
        Q: ?Sized,
        C: IComparer<Q>,
    {
        let i = self.search(key).ok()?;
        self.keys.remove(i);
        Some(self.values.remove(i))
    }

    /// `RemoveAt(index)`: fails with `ArgumentOutOfRangeException`. Returns
    /// the removed pair.
    pub fn remove_at(&mut self, index: usize) -> Result<(K, V)> {
        if index >= self.keys.len() {
            return Err(index_out_of_range());
        }
        Ok((self.keys.remove(index), self.values.remove(index)))
    }

    /// `Clear()`
    pub fn clear(&mut self) {
        self.keys.clear();
        self.values.clear();
    }

    /// `TrimExcess()`
    pub fn trim_excess(&mut self) {
        self.keys.shrink_to_fit();
        self.values.shrink_to_fit();
    }

    /// Enumerates the pairs in key order.
    pub fn iter(&self) -> Iter<'_, K, V> {
        Iter { keys: self.keys.iter(), values: self.values.iter() }
    }

    /// Enumerates the pairs in key order, with mutable values.
    pub fn iter_mut(&mut self) -> IterMut<'_, K, V> {
        IterMut { keys: self.keys.iter(), values: self.values.iter_mut() }
    }

    /// Appends pairs, keeping the last value for a duplicate key. Sorted
    /// input (the common case of building from another sorted map) appends
    /// in O(1) per pair; otherwise the arrays are re-sorted once, O(n log n).
    fn extend_pairs(&mut self, iter: impl IntoIterator<Item = (K, V)>) {
        let mut iter = iter.into_iter();
        let (lower, _) = iter.size_hint();
        let mut pending: Vec<(K, V)> = Vec::with_capacity(lower);
        while let Some((k, v)) = iter.next() {
            let in_order = match pending.last() {
                Some((last, _)) => self.comparer.compare(last, &k).is_lt(),
                None => self.keys.last().is_none_or(|last| self.comparer.compare(last, &k).is_lt()),
            };
            if in_order {
                pending.push((k, v));
            } else {
                // Fall back to one sort-and-merge for everything left.
                pending.push((k, v));
                pending.extend(iter);
                return self.merge_unsorted(pending);
            }
        }
        self.keys.reserve(pending.len());
        self.values.reserve(pending.len());
        for (k, v) in pending {
            self.keys.push(k);
            self.values.push(v);
        }
    }

    /// Merges unsorted `pending` pairs into the list in O((n + m) log m).
    ///
    /// Every comparer call happens before the list is touched, so a comparer
    /// that panics leaves the list exactly as it was.
    fn merge_unsorted(&mut self, mut pending: Vec<(K, V)>) {
        // A stable sort keeps insertion order among equal keys, so keeping
        // the last of each run makes the newest value win.
        pending.sort_by(|a, b| self.comparer.compare(&a.0, &b.0));
        let mut keep = vec![true; pending.len()];
        for i in 1..pending.len() {
            if self.comparer.compare(&pending[i - 1].0, &pending[i].0).is_eq() {
                keep[i - 1] = false;
            }
        }
        // Plan the merge: for each surviving pending pair, where it lands
        // among the existing keys and whether it replaces one.
        let mut plan: Vec<(usize, bool)> = Vec::with_capacity(pending.len());
        let mut lo = 0;
        for (k, _) in pending.iter().zip(&keep).filter(|(_, keep)| **keep).map(|(pair, _)| pair) {
            let found = self.keys[lo..].binary_search_by(|existing| self.comparer.compare(existing, k));
            let (at, replace) = match found {
                Ok(i) => (lo + i, true),
                Err(i) => (lo + i, false),
            };
            plan.push((at, replace));
            // Positions only move forward, and a replaced key is never
            // replaced twice, even under a comparer whose equality is not
            // transitive.
            lo = if replace { at + 1 } else { at };
        }
        // No comparer calls from here on.
        let added = plan.iter().filter(|(_, replace)| !replace).count();
        let mut keys = Vec::with_capacity(self.keys.len() + added);
        let mut values = Vec::with_capacity(self.keys.len() + added);
        let mut old = std::mem::take(&mut self.keys).into_iter().zip(std::mem::take(&mut self.values));
        let mut taken = 0;
        let new_pairs = pending.into_iter().zip(keep).filter(|(_, keep)| *keep).map(|(pair, _)| pair);
        for ((k, v), (at, replace)) in new_pairs.zip(plan) {
            for (ok, ov) in old.by_ref().take(at - taken) {
                keys.push(ok);
                values.push(ov);
            }
            taken = taken.max(at);
            if replace {
                old.next();
                taken += 1;
            }
            keys.push(k);
            values.push(v);
        }
        for (ok, ov) in old {
            keys.push(ok);
            values.push(ov);
        }
        self.keys = keys;
        self.values = values;
    }
}

impl<K, V, C> SortedList<K, V, C> {
    /// Splits the list into its sorted keys and the matching values.
    pub fn into_parts(self) -> (Vec<K>, Vec<V>) {
        (self.keys, self.values)
    }
}

impl<K, V, C: IComparer<K>> Extend<(K, V)> for SortedList<K, V, C> {
    /// Inserts every pair; a later value overwrites an earlier one for the
    /// same key, as with the indexer setter.
    fn extend<I: IntoIterator<Item = (K, V)>>(&mut self, iter: I) {
        let rest: Vec<(K, V)> = iter.into_iter().collect();
        if self.keys.is_empty() || rest.len() > self.keys.len() / 8 {
            self.extend_pairs(rest);
        } else {
            for (k, v) in rest {
                self.set(k, v);
            }
        }
    }
}

impl<K: Ord, V> FromIterator<(K, V)> for SortedList<K, V> {
    /// Builds the list in O(n log n) (O(n) for sorted input). A later value
    /// overwrites an earlier one for the same key.
    fn from_iter<I: IntoIterator<Item = (K, V)>>(iter: I) -> Self {
        let mut list = Self::new();
        list.extend_pairs(iter);
        list
    }
}

impl<K: Ord, V, const N: usize> From<[(K, V); N]> for SortedList<K, V> {
    fn from(items: [(K, V); N]) -> Self {
        items.into_iter().collect()
    }
}

impl<K, V, C, Q> Index<&Q> for SortedList<K, V, C>
where
    K: Borrow<Q>,
    Q: ?Sized + fmt::Debug,
    C: IComparer<K> + IComparer<Q>,
{
    type Output = V;
    /// Panics like an unhandled `KeyNotFoundException`; use
    /// [`SortedList::get`] or [`SortedList::try_get_value`] to handle it.
    fn index(&self, key: &Q) -> &V {
        match self.get(key) {
            Ok(v) => v,
            Err(e) => panic!("{e}"),
        }
    }
}

impl<K: fmt::Debug, V: fmt::Debug, C> fmt::Debug for SortedList<K, V, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_map().entries(self.keys.iter().zip(&self.values)).finish()
    }
}

impl<K: PartialEq, V: PartialEq, C> PartialEq for SortedList<K, V, C> {
    fn eq(&self, other: &Self) -> bool {
        self.keys == other.keys && self.values == other.values
    }
}
impl<K: Eq, V: Eq, C> Eq for SortedList<K, V, C> {}

/// Borrowing iterator over a [`SortedList`] in key order.
#[derive(Clone)]
pub struct Iter<'a, K, V> {
    keys: std::slice::Iter<'a, K>,
    values: std::slice::Iter<'a, V>,
}

impl<'a, K, V> Iterator for Iter<'a, K, V> {
    type Item = (&'a K, &'a V);
    fn next(&mut self) -> Option<Self::Item> {
        Some((self.keys.next()?, self.values.next()?))
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.keys.size_hint()
    }
}
impl<K, V> DoubleEndedIterator for Iter<'_, K, V> {
    fn next_back(&mut self) -> Option<Self::Item> {
        Some((self.keys.next_back()?, self.values.next_back()?))
    }
}
impl<K, V> ExactSizeIterator for Iter<'_, K, V> {}
impl<K, V> FusedIterator for Iter<'_, K, V> {}

/// Iterator over a [`SortedList`] in key order, with mutable values.
pub struct IterMut<'a, K, V> {
    keys: std::slice::Iter<'a, K>,
    values: std::slice::IterMut<'a, V>,
}

impl<'a, K, V> Iterator for IterMut<'a, K, V> {
    type Item = (&'a K, &'a mut V);
    fn next(&mut self) -> Option<Self::Item> {
        Some((self.keys.next()?, self.values.next()?))
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.keys.size_hint()
    }
}
impl<K, V> DoubleEndedIterator for IterMut<'_, K, V> {
    fn next_back(&mut self) -> Option<Self::Item> {
        Some((self.keys.next_back()?, self.values.next_back()?))
    }
}
impl<K, V> ExactSizeIterator for IterMut<'_, K, V> {}
impl<K, V> FusedIterator for IterMut<'_, K, V> {}

/// Owning iterator over a [`SortedList`] in key order.
pub struct IntoIter<K, V> {
    inner: std::iter::Zip<std::vec::IntoIter<K>, std::vec::IntoIter<V>>,
}

impl<K, V> Iterator for IntoIter<K, V> {
    type Item = (K, V);
    fn next(&mut self) -> Option<(K, V)> {
        self.inner.next()
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.inner.size_hint()
    }
}
impl<K, V> DoubleEndedIterator for IntoIter<K, V> {
    fn next_back(&mut self) -> Option<(K, V)> {
        self.inner.next_back()
    }
}
impl<K, V> ExactSizeIterator for IntoIter<K, V> {}
impl<K, V> FusedIterator for IntoIter<K, V> {}

impl<K, V, C> IntoIterator for SortedList<K, V, C> {
    type Item = (K, V);
    type IntoIter = IntoIter<K, V>;
    fn into_iter(self) -> IntoIter<K, V> {
        IntoIter { inner: self.keys.into_iter().zip(self.values) }
    }
}

impl<'a, K, V, C: IComparer<K>> IntoIterator for &'a SortedList<K, V, C> {
    type Item = (&'a K, &'a V);
    type IntoIter = Iter<'a, K, V>;
    fn into_iter(self) -> Iter<'a, K, V> {
        self.iter()
    }
}

impl<'a, K, V, C: IComparer<K>> IntoIterator for &'a mut SortedList<K, V, C> {
    type Item = (&'a K, &'a mut V);
    type IntoIter = IterMut<'a, K, V>;
    fn into_iter(self) -> IterMut<'a, K, V> {
        self.iter_mut()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cmp::Ordering;

    #[test]
    fn add_get_remove() {
        let mut l = SortedList::new();
        l.add(3, "c").unwrap();
        l.add(1, "a").unwrap();
        assert!(l.try_add(2, "b"));
        assert!(!l.try_add(2, "x"));
        let err = l.add(1, "z").unwrap_err();
        assert!(err.is(&ExceptionKind::ArgumentException));
        assert_eq!(err.message(), "An item with the same key has already been added. Key: 1");
        assert_eq!(l.keys(), [1, 2, 3]);
        assert_eq!(l.values(), ["a", "b", "c"]);
        assert!(l.get(&9).unwrap_err().is(&ExceptionKind::KeyNotFoundException));
        assert_eq!(l.set(2, "B"), Some("b"));
        assert_eq!(l.set(4, "d"), None);
        *l.get_mut(&4).unwrap() = "D";
        assert_eq!(l[&4], "D");
        assert!(l.contains_key(&1) && !l.contains_key(&7));
        assert!(l.contains_value(&"B"));
        assert_eq!(l.index_of_value(&"c"), Some(2));
        assert_eq!(l.index_of_key(&7), None);
        assert_eq!(l.remove_value(&1), Some("a"));
        assert!(!l.remove(&1));
        assert_eq!(l.remove_at(0).unwrap(), (2, "B"));
        assert!(l.remove_at(5).unwrap_err().is(&ExceptionKind::ArgumentOutOfRangeException));
        assert_eq!(l.set_value_at_index(1, "dd").unwrap(), "D");
        assert!(l.get_key_at_index(2).is_err());
        assert_eq!(l.iter().collect::<Vec<_>>(), [(&3, &"c"), (&4, &"dd")]);
        assert_eq!(l.get_value_or_default(&99), "");
        l.clear();
        assert_eq!(l.count(), 0);
    }

    #[test]
    fn borrowed_lookup_and_custom_comparer() {
        let l: SortedList<String, i32> = [("b".to_string(), 2), ("a".to_string(), 1)].into();
        assert_eq!(l["a"], 1);
        assert_eq!(l.try_get_value("b"), Some(&2));

        let mut desc = SortedList::with_comparer(|a: &i32, b: &i32| b.cmp(a));
        desc.extend([(1, 'a'), (3, 'c'), (2, 'b')]);
        assert_eq!(desc.keys(), [3, 2, 1]);
        assert_eq!(desc[&2], 'b');
    }

    #[test]
    #[should_panic(expected = "KeyNotFoundException")]
    fn indexer_panics_like_dotnet() {
        let l: SortedList<i32, i32> = SortedList::new();
        let _ = l[&1];
    }

    #[test]
    fn building_from_iterators() {
        // Unsorted with duplicates: the last value wins.
        let l: SortedList<i32, &str> = [(3, "c"), (1, "a"), (3, "C"), (2, "b"), (1, "A")].into_iter().collect();
        assert_eq!(l.keys(), [1, 2, 3]);
        assert_eq!(l.values(), ["A", "b", "C"]);
        // Sorted input takes the append-only path.
        let mut s: SortedList<i32, i32> = (0..100).map(|i| (i, i)).collect();
        s.extend((100..200).map(|i| (i, i)));
        assert_eq!(s.count(), 200);
        assert!(s.keys().windows(2).all(|w| w[0] < w[1]));
        // A few out-of-order keys into a big list go through `set`.
        s.extend([(50, -1), (250, 250)]);
        assert_eq!(s[&50], -1);
        assert_eq!(s.keys().last(), Some(&250));
        // Many out-of-order keys merge.
        s.extend((0..300).rev().map(|i| (i, i * 2)));
        assert_eq!(s.count(), 300);
        assert!(s.iter().all(|(k, v)| *v == k * 2));
    }

    #[test]
    fn a_panicking_comparer_keeps_existing_entries() {
        use std::panic::{AssertUnwindSafe, catch_unwind};
        use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
        static FAIL: AtomicBool = AtomicBool::new(false);
        let cmp = |a: &i32, b: &i32| {
            assert!(!FAIL.load(AtomicOrdering::Relaxed), "comparer failed");
            a.cmp(b)
        };
        let mut l = SortedList::with_comparer(cmp);
        l.extend((0..100).map(|i| (i, i)));
        FAIL.store(true, AtomicOrdering::Relaxed);
        let result = catch_unwind(AssertUnwindSafe(|| l.extend((0..50).rev().map(|i| (i, -i)))));
        assert!(result.is_err());
        FAIL.store(false, AtomicOrdering::Relaxed);
        assert_eq!(l.count(), 100);
        assert!(l.iter().all(|(k, v)| k == v));
    }

    #[test]
    fn merge_survives_a_non_transitive_comparer() {
        let near = |a: &f64, b: &f64| if (a - b).abs() < 0.06 { Ordering::Equal } else { a.total_cmp(b) };
        let mut l = SortedList::with_comparer(near);
        l.extend([(0.0, 0), (1.0, 1), (2.0, 2)]);
        l.extend([(1.04, 10), (0.95, 9)]);
        assert_eq!(l.count(), 4);
        assert!(l.keys().windows(2).all(|w| w[0] <= w[1]));
    }

    #[test]
    fn merge_replaces_and_interleaves() {
        let mut l: SortedList<i32, i32> = (0..20).step_by(2).map(|i| (i, i)).collect();
        // Out of order, with duplicates and keys past both ends.
        l.extend([(5, 50), (-1, -10), (4, 40), (25, 250), (5, 55), (0, 1), (19, 190), (3, 30)]);
        assert_eq!(l.keys(), [-1, 0, 2, 3, 4, 5, 6, 8, 10, 12, 14, 16, 18, 19, 25]);
        assert_eq!(l[&5], 55);
        assert_eq!(l[&4], 40);
        assert_eq!(l[&0], 1);
        assert_eq!(l[&6], 6);
    }

    #[test]
    fn capacity_and_iteration() {
        let mut l: SortedList<i32, i32> = SortedList::with_capacity(10);
        assert!(l.capacity() >= 10);
        l.extend([(1, 1), (2, 2)]);
        assert!(l.set_capacity(1).unwrap_err().is(&ExceptionKind::ArgumentOutOfRangeException));
        l.set_capacity(64).unwrap();
        assert!(l.capacity() >= 64);
        l.trim_excess();
        for (_, v) in &mut l {
            *v *= 10;
        }
        assert_eq!(l.values_mut(), [10, 20]);
        assert_eq!(format!("{l:?}"), "{1: 10, 2: 20}");
        assert_eq!(l.clone().into_iter().rev().collect::<Vec<_>>(), [(2, 20), (1, 10)]);
        assert_eq!(l.into_parts(), (vec![1, 2], vec![10, 20]));
    }
}
