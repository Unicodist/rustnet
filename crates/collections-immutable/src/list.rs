//! `ImmutableList<T>` and `ImmutableList<T>.Builder`.

use crate::errors::{index_out_of_range, insert_out_of_range, range_out_of_bounds};
use imbl::Vector;
use imbl::shared_ptr::DefaultSharedPtr;
use rustnet_system::{Exception, Result};
use std::cmp::Ordering;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::ops::Index;

/// `ImmutableList<T>`: a persistent list. Every "modifying" method returns a
/// new list and leaves `self` untouched; the two share almost all of their
/// structure, so each operation is O(log n) in time and extra memory.
///
/// It is backed by an RRB tree ([`imbl::Vector`]), which beats .NET's AVL
/// tree on indexing, iteration and appends. Cloning is O(1). Lists are
/// `Send + Sync` when `T` is, so they can be shared freely between threads.
///
/// ```
/// use rustnet_collections_immutable::ImmutableList;
///
/// let empty = ImmutableList::empty();
/// let one = empty.add(1);
/// let three = one.add_range([2, 3]);
/// let changed = three.set_item(0, 10).unwrap();
/// assert_eq!(empty.count(), 0);
/// assert_eq!(three, [1, 2, 3]);
/// assert_eq!(changed, [10, 2, 3]);
/// assert!(three.insert(9, 0).is_err()); // ArgumentOutOfRangeException
/// ```
#[derive(Clone)]
pub struct ImmutableList<T> {
    items: Vector<T>,
}

impl<T: Clone> Default for ImmutableList<T> {
    fn default() -> Self {
        Self::empty()
    }
}

impl<T: Clone> ImmutableList<T> {
    /// `ImmutableList<T>.Empty`
    pub fn empty() -> Self {
        Self { items: Vector::new() }
    }

    /// `ImmutableList.Create(item)`
    pub fn create(item: T) -> Self {
        Self { items: Vector::unit(item) }
    }

    /// `ImmutableList.CreateRange(items)`
    pub fn create_range(items: impl IntoIterator<Item = T>) -> Self {
        items.into_iter().collect()
    }

    /// `ImmutableList.CreateBuilder<T>()`
    pub fn create_builder() -> ImmutableListBuilder<T> {
        ImmutableListBuilder { items: Vector::new() }
    }

    /// `Count`
    pub fn count(&self) -> usize {
        self.items.len()
    }

    /// `IsEmpty`
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// The indexer, without panicking: fails with `ArgumentOutOfRangeException`.
    pub fn get(&self, index: usize) -> Result<&T> {
        self.items.get(index).ok_or_else(index_out_of_range)
    }

    /// `ItemRef(index)`: the element without the `Result`, or `None`.
    pub fn try_get(&self, index: usize) -> Option<&T> {
        self.items.get(index)
    }

    /// Enumerates the elements by reference, a leaf chunk at a time (close
    /// to slice iteration speed).
    pub fn iter(&self) -> ListIter<'_, T> {
        ListIter::new(&self.items)
    }

    /// `Add(value)`
    #[must_use = "an immutable list is never changed in place; use the returned list"]
    pub fn add(&self, value: T) -> Self {
        let mut items = self.items.clone();
        items.push_back(value);
        Self { items }
    }

    /// `AddRange(items)`
    #[must_use = "an immutable list is never changed in place; use the returned list"]
    pub fn add_range(&self, items: impl IntoIterator<Item = T>) -> Self {
        let mut list = self.items.clone();
        list.extend(items);
        Self { items: list }
    }

    /// `Insert(index, item)`: fails with `ArgumentOutOfRangeException` if
    /// `index > Count`.
    pub fn insert(&self, index: usize, item: T) -> Result<Self> {
        if index > self.items.len() {
            return Err(insert_out_of_range());
        }
        let mut items = self.items.clone();
        items.insert(index, item);
        Ok(Self { items })
    }

    /// `InsertRange(index, items)`: fails with `ArgumentOutOfRangeException`
    /// if `index > Count`.
    pub fn insert_range(&self, index: usize, items: impl IntoIterator<Item = T>) -> Result<Self> {
        if index > self.items.len() {
            return Err(insert_out_of_range());
        }
        let mut head = self.items.clone();
        let tail = head.split_off(index);
        head.extend(items);
        head.append(tail);
        Ok(Self { items: head })
    }

    /// `RemoveAt(index)`: fails with `ArgumentOutOfRangeException`.
    pub fn remove_at(&self, index: usize) -> Result<Self> {
        if index >= self.items.len() {
            return Err(index_out_of_range());
        }
        let mut items = self.items.clone();
        items.remove(index);
        Ok(Self { items })
    }

    /// `RemoveRange(index, count)`: fails with `ArgumentException` if the
    /// range does not fit.
    pub fn remove_range(&self, index: usize, count: usize) -> Result<Self> {
        let end = index.checked_add(count).filter(|&e| e <= self.items.len()).ok_or_else(range_out_of_bounds)?;
        let mut head = self.items.clone();
        let tail = head.split_off(end);
        head.truncate(index);
        head.append(tail);
        Ok(Self { items: head })
    }

    /// `RemoveAll(match)`
    #[must_use = "an immutable list is never changed in place; use the returned list"]
    pub fn remove_all(&self, mut predicate: impl FnMut(&T) -> bool) -> Self {
        let mut items = self.items.clone();
        items.retain(|x| !predicate(x));
        Self { items }
    }

    /// `SetItem(index, value)`: fails with `ArgumentOutOfRangeException`.
    pub fn set_item(&self, index: usize, value: T) -> Result<Self> {
        if index >= self.items.len() {
            return Err(index_out_of_range());
        }
        Ok(Self { items: self.items.update(index, value) })
    }

    /// `Clear()`: the empty list.
    #[must_use = "an immutable list is never changed in place; use the returned list"]
    pub fn clear(&self) -> Self {
        Self::empty()
    }

    /// `GetRange(index, count)`: fails with `ArgumentException` if the range
    /// does not fit. O(log n): the result shares structure with `self`.
    pub fn get_range(&self, index: usize, count: usize) -> Result<Self> {
        let end = index.checked_add(count).filter(|&e| e <= self.items.len()).ok_or_else(range_out_of_bounds)?;
        let mut items = self.items.clone();
        items.truncate(end);
        Ok(Self { items: items.split_off(index) })
    }

    /// `Reverse()`
    #[must_use = "an immutable list is never changed in place; use the returned list"]
    pub fn reverse(&self) -> Self {
        Self { items: self.items.iter().rev().cloned().collect() }
    }

    /// `Sort(comparison)`: a stable sort.
    #[must_use = "an immutable list is never changed in place; use the returned list"]
    pub fn sort_by(&self, comparison: impl FnMut(&T, &T) -> Ordering) -> Self {
        Self { items: stable_sorted(&self.items, comparison) }
    }

    /// `Find(match)`
    pub fn find(&self, mut predicate: impl FnMut(&T) -> bool) -> Option<&T> {
        self.items.iter().find(|x| predicate(x))
    }

    /// `FindLast(match)`
    pub fn find_last(&self, mut predicate: impl FnMut(&T) -> bool) -> Option<&T> {
        self.items.iter().rev().find(|x| predicate(x))
    }

    /// `FindIndex(match)`
    pub fn find_index(&self, predicate: impl FnMut(&T) -> bool) -> Option<usize> {
        self.items.iter().position(predicate)
    }

    /// `FindLastIndex(match)`
    pub fn find_last_index(&self, predicate: impl FnMut(&T) -> bool) -> Option<usize> {
        self.items.iter().rposition(predicate)
    }

    /// `FindAll(match)`
    #[must_use]
    pub fn find_all(&self, predicate: impl FnMut(&T) -> bool) -> Self {
        let mut predicate = predicate;
        Self { items: self.items.iter().filter(|x| predicate(x)).cloned().collect() }
    }

    /// `Exists(match)`
    pub fn exists(&self, predicate: impl FnMut(&T) -> bool) -> bool {
        self.items.iter().any(predicate)
    }

    /// `TrueForAll(match)`
    pub fn true_for_all(&self, predicate: impl FnMut(&T) -> bool) -> bool {
        self.items.iter().all(predicate)
    }

    /// `ConvertAll(converter)`
    pub fn convert_all<U: Clone>(&self, converter: impl FnMut(&T) -> U) -> ImmutableList<U> {
        ImmutableList { items: self.items.iter().map(converter).collect() }
    }

    /// `ToBuilder()`: an O(1) mutable copy for batching many changes.
    pub fn to_builder(&self) -> ImmutableListBuilder<T> {
        ImmutableListBuilder { items: self.items.clone() }
    }

    /// The underlying persistent vector.
    pub fn into_inner(self) -> Vector<T> {
        self.items
    }
}

impl<T: Clone + PartialEq> ImmutableList<T> {
    /// `Contains(value)`
    pub fn contains(&self, value: &T) -> bool {
        self.items.contains(value)
    }

    /// `IndexOf(value)`: `None` where .NET returns -1.
    pub fn index_of(&self, value: &T) -> Option<usize> {
        self.items.index_of(value)
    }

    /// `LastIndexOf(value)`
    pub fn last_index_of(&self, value: &T) -> Option<usize> {
        self.items.iter().rposition(|x| x == value)
    }

    /// `Remove(value)`: the list without the first occurrence of `value`
    /// (an unchanged clone if there is none).
    #[must_use = "an immutable list is never changed in place; use the returned list"]
    pub fn remove(&self, value: &T) -> Self {
        match self.index_of(value) {
            Some(i) => {
                let mut items = self.items.clone();
                items.remove(i);
                Self { items }
            }
            None => self.clone(),
        }
    }

    /// `Replace(oldValue, newValue)`: replaces the first occurrence. Fails
    /// with `ArgumentException` if `old_value` is not in the list.
    pub fn replace(&self, old_value: &T, new_value: T) -> Result<Self> {
        let i = self.index_of(old_value).ok_or_else(|| Exception::argument("oldValue", "Cannot find the old value"))?;
        Ok(Self { items: self.items.update(i, new_value) })
    }
}

impl<T: Clone + Ord> ImmutableList<T> {
    /// `Sort()`: a stable sort using the default comparer.
    #[must_use = "an immutable list is never changed in place; use the returned list"]
    pub fn sort(&self) -> Self {
        self.sort_by(Ord::cmp)
    }

    /// `BinarySearch(item)`: `Ok(index)` if found, otherwise
    /// `Err(insertion point)` (where .NET returns the bitwise complement).
    pub fn binary_search(&self, item: &T) -> std::result::Result<usize, usize> {
        self.items.binary_search(item)
    }
}

impl<T: Clone> Index<usize> for ImmutableList<T> {
    type Output = T;
    /// Panics like an unhandled `ArgumentOutOfRangeException`; use
    /// [`ImmutableList::get`] to handle it.
    fn index(&self, index: usize) -> &T {
        match self.items.get(index) {
            Some(v) => v,
            None => panic!("{}", index_out_of_range()),
        }
    }
}

impl<T: Clone> FromIterator<T> for ImmutableList<T> {
    fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> Self {
        Self { items: iter.into_iter().collect() }
    }
}

impl<T: Clone> From<Vector<T>> for ImmutableList<T> {
    fn from(items: Vector<T>) -> Self {
        Self { items }
    }
}

impl<T: Clone> From<Vec<T>> for ImmutableList<T> {
    fn from(items: Vec<T>) -> Self {
        items.into_iter().collect()
    }
}

impl<T: Clone, const N: usize> From<[T; N]> for ImmutableList<T> {
    fn from(items: [T; N]) -> Self {
        items.into_iter().collect()
    }
}

impl<T: Clone> From<ImmutableList<T>> for Vec<T> {
    fn from(list: ImmutableList<T>) -> Self {
        list.items.into_iter().collect()
    }
}

impl<'a, T: Clone> IntoIterator for &'a ImmutableList<T> {
    type Item = &'a T;
    type IntoIter = ListIter<'a, T>;
    fn into_iter(self) -> Self::IntoIter {
        ListIter::new(&self.items)
    }
}

impl<T: Clone> IntoIterator for ImmutableList<T> {
    type Item = T;
    type IntoIter = imbl::vector::ConsumingIter<T, DefaultSharedPtr>;
    fn into_iter(self) -> Self::IntoIter {
        self.items.into_iter()
    }
}

impl<T: Clone + fmt::Debug> fmt::Debug for ImmutableList<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.items.iter()).finish()
    }
}

impl<T: Clone + PartialEq> PartialEq for ImmutableList<T> {
    fn eq(&self, other: &Self) -> bool {
        self.items == other.items
    }
}
impl<T: Clone + Eq> Eq for ImmutableList<T> {}

impl<T: Clone + PartialEq, const N: usize> PartialEq<[T; N]> for ImmutableList<T> {
    fn eq(&self, other: &[T; N]) -> bool {
        self.items.len() == N && self.items.iter().eq(other.iter())
    }
}

impl<T: Clone + PartialEq> PartialEq<[T]> for ImmutableList<T> {
    fn eq(&self, other: &[T]) -> bool {
        self.items.len() == other.len() && self.items.iter().eq(other.iter())
    }
}

impl<T: Clone + Hash> Hash for ImmutableList<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.items.hash(state);
    }
}

/// A stable sort (`imbl::Vector::sort_by` is a quicksort, so it is not):
/// sort a flat copy with `slice::sort_by` and rebuild the tree.
fn stable_sorted<T: Clone>(items: &Vector<T>, comparison: impl FnMut(&T, &T) -> Ordering) -> Vector<T> {
    let mut flat: Vec<T> = ListIter::new(items).cloned().collect();
    flat.sort_by(comparison);
    flat.into_iter().collect()
}

/// Borrowing iterator over an [`ImmutableList`] (or its builder).
///
/// It walks the tree's leaf chunks as slices instead of looking each index
/// up, which makes it several times faster than indexed access.
pub struct ListIter<'a, T> {
    inner: std::iter::Flatten<imbl::vector::Chunks<'a, T, DefaultSharedPtr>>,
    remaining: usize,
}

impl<'a, T> ListIter<'a, T> {
    fn new(items: &'a Vector<T>) -> Self {
        Self { inner: items.leaves().flatten(), remaining: items.len() }
    }
}

impl<'a, T> Iterator for ListIter<'a, T> {
    type Item = &'a T;
    #[inline]
    fn next(&mut self) -> Option<&'a T> {
        let item = self.inner.next()?;
        self.remaining -= 1;
        Some(item)
    }
    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.remaining, Some(self.remaining))
    }
    fn fold<B, F: FnMut(B, &'a T) -> B>(self, init: B, f: F) -> B {
        self.inner.fold(init, f)
    }
}

impl<'a, T> DoubleEndedIterator for ListIter<'a, T> {
    #[inline]
    fn next_back(&mut self) -> Option<&'a T> {
        let item = self.inner.next_back()?;
        self.remaining -= 1;
        Some(item)
    }
}

impl<T> ExactSizeIterator for ListIter<'_, T> {}
impl<T> std::iter::FusedIterator for ListIter<'_, T> {}

/// `ImmutableList<T>.Builder`: a mutable list that turns back into an
/// [`ImmutableList`] in O(1).
///
/// Use it to apply many changes without allocating an intermediate list per
/// change. `to_builder` and `to_immutable` are O(1) (structure is shared
/// and copied lazily on write).
///
/// ```
/// use rustnet_collections_immutable::ImmutableList;
///
/// let start = ImmutableList::create_range(0..3);
/// let mut builder = start.to_builder();
/// builder.add(3);
/// builder.set(0, 100).unwrap();
/// builder.remove_at(1).unwrap();
/// let done = builder.to_immutable();
/// assert_eq!(done, [100, 2, 3]);
/// assert_eq!(start, [0, 1, 2]);
/// ```
#[derive(Clone)]
pub struct ImmutableListBuilder<T> {
    items: Vector<T>,
}

impl<T: Clone> Default for ImmutableListBuilder<T> {
    fn default() -> Self {
        ImmutableList::create_builder()
    }
}

impl<T: Clone> ImmutableListBuilder<T> {
    /// `Count`
    pub fn count(&self) -> usize {
        self.items.len()
    }

    /// The indexer getter: fails with `ArgumentOutOfRangeException`.
    pub fn get(&self, index: usize) -> Result<&T> {
        self.items.get(index).ok_or_else(index_out_of_range)
    }

    /// The indexer setter: fails with `ArgumentOutOfRangeException`. Returns
    /// the previous value.
    pub fn set(&mut self, index: usize, value: T) -> Result<T> {
        if index >= self.items.len() {
            return Err(index_out_of_range());
        }
        Ok(self.items.set(index, value))
    }

    /// `Add(item)`
    pub fn add(&mut self, item: T) {
        self.items.push_back(item);
    }

    /// `AddRange(items)`
    pub fn add_range(&mut self, items: impl IntoIterator<Item = T>) {
        self.items.extend(items);
    }

    /// `Insert(index, item)`: fails with `ArgumentOutOfRangeException`.
    pub fn insert(&mut self, index: usize, item: T) -> Result<()> {
        if index > self.items.len() {
            return Err(insert_out_of_range());
        }
        self.items.insert(index, item);
        Ok(())
    }

    /// `RemoveAt(index)`: returns the removed item. Fails with
    /// `ArgumentOutOfRangeException`.
    pub fn remove_at(&mut self, index: usize) -> Result<T> {
        if index >= self.items.len() {
            return Err(index_out_of_range());
        }
        Ok(self.items.remove(index))
    }

    /// `RemoveAll(match)`: returns the number removed.
    pub fn remove_all(&mut self, mut predicate: impl FnMut(&T) -> bool) -> usize {
        let before = self.items.len();
        self.items.retain(|x| !predicate(x));
        before - self.items.len()
    }

    /// `Remove(item)`: removes the first occurrence; returns whether one was found.
    pub fn remove(&mut self, item: &T) -> bool
    where
        T: PartialEq,
    {
        match self.items.index_of(item) {
            Some(i) => {
                self.items.remove(i);
                true
            }
            None => false,
        }
    }

    /// `Contains(item)`
    pub fn contains(&self, item: &T) -> bool
    where
        T: PartialEq,
    {
        self.items.contains(item)
    }

    /// `IndexOf(item)`
    pub fn index_of(&self, item: &T) -> Option<usize>
    where
        T: PartialEq,
    {
        self.items.index_of(item)
    }

    /// `Sort()`
    pub fn sort(&mut self)
    where
        T: Ord,
    {
        self.sort_by(Ord::cmp);
    }

    /// `Sort(comparison)`
    pub fn sort_by(&mut self, comparison: impl FnMut(&T, &T) -> Ordering) {
        self.items = stable_sorted(&self.items, comparison);
    }

    /// `Reverse()`
    pub fn reverse(&mut self) {
        self.items = self.items.iter().rev().cloned().collect();
    }

    /// `Clear()`
    pub fn clear(&mut self) {
        self.items.clear();
    }

    /// Enumerates the elements by reference, a leaf chunk at a time (close
    /// to slice iteration speed).
    pub fn iter(&self) -> ListIter<'_, T> {
        ListIter::new(&self.items)
    }

    /// `ToImmutable()`: O(1).
    pub fn to_immutable(&self) -> ImmutableList<T> {
        ImmutableList { items: self.items.clone() }
    }
}

impl<T: Clone> Extend<T> for ImmutableListBuilder<T> {
    fn extend<I: IntoIterator<Item = T>>(&mut self, iter: I) {
        self.items.extend(iter);
    }
}

impl<'a, T: Clone> IntoIterator for &'a ImmutableListBuilder<T> {
    type Item = &'a T;
    type IntoIter = ListIter<'a, T>;
    fn into_iter(self) -> Self::IntoIter {
        ListIter::new(&self.items)
    }
}

impl<T: Clone + fmt::Debug> fmt::Debug for ImmutableListBuilder<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.items.iter()).finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustnet_system::ExceptionKind;

    #[test]
    fn persistent_updates_leave_originals_untouched() {
        let a: ImmutableList<i32> = ImmutableList::create_range(0..5);
        let b = a.add(5);
        let c = a.insert(0, -1).unwrap();
        let d = a.remove_at(2).unwrap();
        let e = a.set_item(4, 40).unwrap();
        assert_eq!(a, [0, 1, 2, 3, 4]);
        assert_eq!(b, [0, 1, 2, 3, 4, 5]);
        assert_eq!(c, [-1, 0, 1, 2, 3, 4]);
        assert_eq!(d, [0, 1, 3, 4]);
        assert_eq!(e, [0, 1, 2, 3, 40]);
        assert_eq!(a.insert_range(2, [7, 8]).unwrap(), [0, 1, 7, 8, 2, 3, 4]);
        assert_eq!(a.remove_range(1, 3).unwrap(), [0, 4]);
        assert_eq!(a.get_range(1, 3).unwrap(), [1, 2, 3]);
        assert_eq!(a.remove_all(|x| x % 2 == 0), [1, 3]);
        assert_eq!(a.remove(&3), [0, 1, 2, 4]);
        assert_eq!(a.remove(&99), a);
        assert_eq!(a.replace(&2, 20).unwrap(), [0, 1, 20, 3, 4]);
        assert_eq!(a.reverse(), [4, 3, 2, 1, 0]);
        assert_eq!(a.reverse().sort(), a);
        assert_eq!(a.sort_by(|x, y| y.cmp(x)), [4, 3, 2, 1, 0]);
        assert!(a.clear().is_empty());
        assert_eq!(ImmutableList::create(1), [1]);
    }

    #[test]
    fn sorts_are_stable() {
        let pairs: Vec<(u8, u32)> = (0..2_000u32).map(|i| ((i * 7 % 5) as u8, i)).collect();
        let list = ImmutableList::create_range(pairs.iter().copied());
        let sorted = list.sort_by(|a, b| a.0.cmp(&b.0));
        let mut expected = pairs.clone();
        expected.sort_by_key(|p| p.0);
        assert!(sorted.iter().eq(expected.iter()));
        let mut builder = list.to_builder();
        builder.sort_by(|a, b| a.0.cmp(&b.0));
        assert!(builder.iter().eq(expected.iter()));
    }

    #[test]
    fn errors_match_dotnet() {
        let a = ImmutableList::create_range([1, 2]);
        assert!(a.insert(3, 0).unwrap_err().is(&ExceptionKind::ArgumentOutOfRangeException));
        assert!(a.insert_range(3, [0]).is_err());
        assert!(a.remove_at(2).unwrap_err().is(&ExceptionKind::ArgumentOutOfRangeException));
        assert!(a.set_item(2, 0).is_err());
        assert!(a.get(2).is_err());
        assert!(a.remove_range(1, 2).unwrap_err().is(&ExceptionKind::ArgumentException));
        assert!(a.get_range(usize::MAX, 2).is_err());
        let err = a.replace(&9, 0).unwrap_err();
        assert!(err.is(&ExceptionKind::ArgumentException));
        assert_eq!(err.param_name(), Some("oldValue"));
    }

    #[test]
    #[should_panic(expected = "ArgumentOutOfRangeException")]
    fn indexer_panics_like_dotnet() {
        let _ = ImmutableList::<i32>::empty()[0];
    }

    #[test]
    fn searching() {
        let a = ImmutableList::create_range([5, 1, 4, 1, 3]);
        assert_eq!(a[2], 4);
        assert_eq!(a.try_get(9), None);
        assert!(a.contains(&4));
        assert_eq!(a.index_of(&1), Some(1));
        assert_eq!(a.last_index_of(&1), Some(3));
        assert_eq!(a.find(|x| *x > 3), Some(&5));
        assert_eq!(a.find_last(|x| *x > 3), Some(&4));
        assert_eq!(a.find_index(|x| *x == 4), Some(2));
        assert_eq!(a.find_last_index(|x| *x == 5), Some(0));
        assert_eq!(a.find_all(|x| *x < 4), [1, 1, 3]);
        assert!(a.exists(|x| *x == 3) && a.true_for_all(|x| *x > 0));
        assert_eq!(a.convert_all(|x| x * 10), [50, 10, 40, 10, 30]);
        assert_eq!(a.sort().binary_search(&4), Ok(3));
        assert_eq!(format!("{a:?}"), "[5, 1, 4, 1, 3]");
        assert_eq!(Vec::from(a.clone()), vec![5, 1, 4, 1, 3]);
        assert_eq!(a.iter().copied().sum::<i32>(), 14);
    }

    #[test]
    fn builder_round_trip() {
        let mut b = ImmutableList::create_builder();
        b.add_range(0..10);
        b.extend([10]);
        assert_eq!(b.count(), 11);
        assert_eq!(b.set(0, 100).unwrap(), 0);
        assert!(b.set(11, 0).is_err());
        b.insert(1, 1).unwrap();
        assert!(b.insert(99, 0).is_err());
        assert_eq!(b.remove_at(0).unwrap(), 100);
        assert!(b.remove(&5) && !b.remove(&50));
        assert_eq!(b.remove_all(|x| *x > 8), 2);
        b.reverse();
        b.sort();
        b.sort_by(|x, y| y.cmp(x));
        assert_eq!(b.index_of(&8), Some(0));
        assert!(b.contains(&1));
        let snapshot = b.to_immutable();
        b.clear();
        assert_eq!(snapshot, [8, 7, 6, 4, 3, 2, 1, 1]);
        assert_eq!(b.count(), 0);
        assert_eq!(b.get(0).unwrap_err().kind(), &ExceptionKind::ArgumentOutOfRangeException);
    }

    #[test]
    fn shared_across_threads() {
        let list = ImmutableList::create_range(0..1000);
        let handles: Vec<_> = (0..4)
            .map(|t| {
                let list = list.clone();
                std::thread::spawn(move || list.add(t).iter().copied().sum::<i32>())
            })
            .collect();
        let sums: Vec<i32> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        assert_eq!(sums, [499_500, 499_501, 499_502, 499_503]);
        assert_eq!(list.count(), 1000);
    }
}
