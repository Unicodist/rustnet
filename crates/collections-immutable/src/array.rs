//! `ImmutableArray<T>` and `ImmutableArray<T>.Builder`.

use crate::errors::{index_out_of_range, insert_out_of_range, range_out_of_bounds};
use rustnet_system::{Exception, Result};
use std::fmt;
use std::hash::{Hash, Hasher};
use std::ops::{Deref, Index};
use std::sync::Arc;

/// `ImmutableArray<T>`: an immutable, contiguous array.
///
/// Reading is as fast as a slice (it dereferences to `[T]`) and cloning is
/// O(1) (an `Arc` bump), but every "modifying" method copies the whole array,
/// exactly as in .NET. Prefer it for data that is built once and read often;
/// prefer [`ImmutableList`](crate::ImmutableList) for data that keeps
/// changing.
///
/// ```
/// use rustnet_collections_immutable::ImmutableArray;
///
/// let primes = ImmutableArray::create_range([2, 3, 5]);
/// let more = primes.add(7);
/// assert_eq!(primes.length(), 3);
/// assert_eq!(more, [2, 3, 5, 7]);
/// assert_eq!(more.iter().sum::<i32>(), 17); // slice methods via Deref
/// ```
pub struct ImmutableArray<T> {
    items: Arc<[T]>,
}

impl<T> Clone for ImmutableArray<T> {
    fn clone(&self) -> Self {
        Self { items: Arc::clone(&self.items) }
    }
}

impl<T> Default for ImmutableArray<T> {
    fn default() -> Self {
        Self::empty()
    }
}

impl<T> ImmutableArray<T> {
    /// `ImmutableArray<T>.Empty`
    pub fn empty() -> Self {
        Self { items: Arc::from(Vec::new()) }
    }

    /// `ImmutableArray.Create(item)`
    pub fn create(item: T) -> Self {
        Self { items: Arc::from(vec![item]) }
    }

    /// `ImmutableArray.CreateRange(items)`
    pub fn create_range(items: impl IntoIterator<Item = T>) -> Self {
        items.into_iter().collect()
    }

    /// `ImmutableArray.CreateBuilder<T>()`
    pub fn create_builder() -> ImmutableArrayBuilder<T> {
        ImmutableArrayBuilder { items: Vec::new() }
    }

    /// `ImmutableArray.CreateBuilder<T>(initialCapacity)`
    pub fn create_builder_with_capacity(initial_capacity: usize) -> ImmutableArrayBuilder<T> {
        ImmutableArrayBuilder { items: Vec::with_capacity(initial_capacity) }
    }

    /// `Length`
    pub fn length(&self) -> usize {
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

    /// `AsSpan()`: the elements as a slice.
    pub fn as_span(&self) -> &[T] {
        &self.items
    }
}

impl<T: Clone> ImmutableArray<T> {
    fn rebuild(&self, extra: usize, build: impl FnOnce(&mut Vec<T>)) -> Self {
        let mut items = Vec::with_capacity(self.items.len() + extra);
        build(&mut items);
        Self { items: Arc::from(items) }
    }

    /// `Add(item)`: O(n).
    #[must_use = "an immutable array is never changed in place; use the returned array"]
    pub fn add(&self, item: T) -> Self {
        self.rebuild(1, |v| {
            v.extend_from_slice(&self.items);
            v.push(item);
        })
    }

    /// `AddRange(items)`: O(n + m).
    #[must_use = "an immutable array is never changed in place; use the returned array"]
    pub fn add_range(&self, items: impl IntoIterator<Item = T>) -> Self {
        let items = items.into_iter();
        let extra = items.size_hint().0;
        self.rebuild(extra, |v| {
            v.extend_from_slice(&self.items);
            v.extend(items);
        })
    }

    /// `Insert(index, item)`: fails with `ArgumentOutOfRangeException`.
    pub fn insert(&self, index: usize, item: T) -> Result<Self> {
        self.insert_range(index, [item])
    }

    /// `InsertRange(index, items)`: fails with `ArgumentOutOfRangeException`.
    pub fn insert_range(&self, index: usize, items: impl IntoIterator<Item = T>) -> Result<Self> {
        if index > self.items.len() {
            return Err(insert_out_of_range());
        }
        let items = items.into_iter();
        let extra = items.size_hint().0;
        Ok(self.rebuild(extra, |v| {
            v.extend_from_slice(&self.items[..index]);
            v.extend(items);
            v.extend_from_slice(&self.items[index..]);
        }))
    }

    /// `RemoveAt(index)`: fails with `ArgumentOutOfRangeException`.
    pub fn remove_at(&self, index: usize) -> Result<Self> {
        if index >= self.items.len() {
            return Err(index_out_of_range());
        }
        self.remove_range(index, 1)
    }

    /// `RemoveRange(index, length)`: fails with `ArgumentException`.
    pub fn remove_range(&self, index: usize, length: usize) -> Result<Self> {
        let end = index.checked_add(length).filter(|&e| e <= self.items.len()).ok_or_else(range_out_of_bounds)?;
        Ok(self.rebuild(0, |v| {
            v.extend_from_slice(&self.items[..index]);
            v.extend_from_slice(&self.items[end..]);
        }))
    }

    /// `RemoveAll(match)`
    #[must_use = "an immutable array is never changed in place; use the returned array"]
    pub fn remove_all(&self, mut predicate: impl FnMut(&T) -> bool) -> Self {
        self.items.iter().filter(|x| !predicate(x)).cloned().collect()
    }

    /// `SetItem(index, item)`: fails with `ArgumentOutOfRangeException`.
    pub fn set_item(&self, index: usize, item: T) -> Result<Self> {
        if index >= self.items.len() {
            return Err(index_out_of_range());
        }
        let mut items = self.items.to_vec();
        items[index] = item;
        Ok(Self { items: Arc::from(items) })
    }

    /// `Clear()`: the empty array.
    #[must_use = "an immutable array is never changed in place; use the returned array"]
    pub fn clear(&self) -> Self {
        Self::empty()
    }

    /// `Sort(comparison)`: a stable sort.
    #[must_use = "an immutable array is never changed in place; use the returned array"]
    pub fn sort_by(&self, comparison: impl FnMut(&T, &T) -> std::cmp::Ordering) -> Self {
        let mut items = self.items.to_vec();
        items.sort_by(comparison);
        Self { items: Arc::from(items) }
    }

    /// `Sort()`: a stable sort using the default comparer.
    #[must_use = "an immutable array is never changed in place; use the returned array"]
    pub fn sort(&self) -> Self
    where
        T: Ord,
    {
        self.sort_by(Ord::cmp)
    }

    /// `ToBuilder()`: a mutable copy.
    pub fn to_builder(&self) -> ImmutableArrayBuilder<T> {
        ImmutableArrayBuilder { items: self.items.to_vec() }
    }

    /// `Remove(item)`: the array without the first occurrence of `item`.
    #[must_use = "an immutable array is never changed in place; use the returned array"]
    pub fn remove(&self, item: &T) -> Self
    where
        T: PartialEq,
    {
        match self.index_of(item) {
            Some(i) => self.rebuild(0, |v| {
                v.extend_from_slice(&self.items[..i]);
                v.extend_from_slice(&self.items[i + 1..]);
            }),
            None => self.clone(),
        }
    }

    /// `Replace(oldValue, newValue)`: fails with `ArgumentException` if
    /// `old_value` is not present.
    pub fn replace(&self, old_value: &T, new_value: T) -> Result<Self>
    where
        T: PartialEq,
    {
        let i = self.index_of(old_value).ok_or_else(|| Exception::argument("oldValue", "Cannot find the old value"))?;
        self.set_item(i, new_value)
    }
}

impl<T: PartialEq> ImmutableArray<T> {
    /// `IndexOf(item)`: `None` where .NET returns -1.
    pub fn index_of(&self, item: &T) -> Option<usize> {
        self.items.iter().position(|x| x == item)
    }

    /// `LastIndexOf(item)`
    pub fn last_index_of(&self, item: &T) -> Option<usize> {
        self.items.iter().rposition(|x| x == item)
    }
}

impl<T> Deref for ImmutableArray<T> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        &self.items
    }
}

impl<T> AsRef<[T]> for ImmutableArray<T> {
    fn as_ref(&self) -> &[T] {
        &self.items
    }
}

impl<T> Index<usize> for ImmutableArray<T> {
    type Output = T;
    /// Panics like an unhandled `IndexOutOfRangeException`; use
    /// [`ImmutableArray::get`] to handle it.
    fn index(&self, index: usize) -> &T {
        match self.items.get(index) {
            Some(v) => v,
            None => panic!("{}", Exception::index_out_of_range()),
        }
    }
}

impl<T> FromIterator<T> for ImmutableArray<T> {
    fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> Self {
        Self { items: iter.into_iter().collect() }
    }
}

impl<T> From<Vec<T>> for ImmutableArray<T> {
    fn from(items: Vec<T>) -> Self {
        Self { items: Arc::from(items) }
    }
}

impl<T, const N: usize> From<[T; N]> for ImmutableArray<T> {
    fn from(items: [T; N]) -> Self {
        Self::from(Vec::from(items))
    }
}

impl<T> From<Arc<[T]>> for ImmutableArray<T> {
    fn from(items: Arc<[T]>) -> Self {
        Self { items }
    }
}

impl<T> From<ImmutableArray<T>> for Arc<[T]> {
    fn from(array: ImmutableArray<T>) -> Self {
        array.items
    }
}

impl<'a, T> IntoIterator for &'a ImmutableArray<T> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;
    fn into_iter(self) -> Self::IntoIter {
        self.items.iter()
    }
}

impl<T: fmt::Debug> fmt::Debug for ImmutableArray<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.items.iter()).finish()
    }
}

impl<T: PartialEq> PartialEq for ImmutableArray<T> {
    fn eq(&self, other: &Self) -> bool {
        self.items == other.items
    }
}
impl<T: Eq> Eq for ImmutableArray<T> {}

impl<T: PartialEq, const N: usize> PartialEq<[T; N]> for ImmutableArray<T> {
    fn eq(&self, other: &[T; N]) -> bool {
        self.items[..] == other[..]
    }
}

impl<T: PartialEq> PartialEq<[T]> for ImmutableArray<T> {
    fn eq(&self, other: &[T]) -> bool {
        self.items[..] == *other
    }
}

impl<T: Hash> Hash for ImmutableArray<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.items.hash(state);
    }
}

/// `ImmutableArray<T>.Builder`: a growable array that becomes an
/// [`ImmutableArray`]. Dereferences to `Vec<T>`, so every `Vec` method works.
///
/// ```
/// use rustnet_collections_immutable::ImmutableArray;
///
/// let mut builder = ImmutableArray::create_builder_with_capacity(3);
/// builder.add(1);
/// builder.add_range([2, 3]);
/// let array = builder.move_to_immutable();
/// assert_eq!(array, [1, 2, 3]);
/// assert_eq!(builder.count(), 0);
/// ```
#[derive(Clone, Default)]
pub struct ImmutableArrayBuilder<T> {
    items: Vec<T>,
}

impl<T> ImmutableArrayBuilder<T> {
    /// `Count`
    pub fn count(&self) -> usize {
        self.items.len()
    }

    /// `Capacity`
    pub fn capacity(&self) -> usize {
        self.items.capacity()
    }

    /// `Add(item)`
    pub fn add(&mut self, item: T) {
        self.items.push(item);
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

    /// `RemoveAt(index)`: fails with `ArgumentOutOfRangeException`.
    pub fn remove_at(&mut self, index: usize) -> Result<T> {
        if index >= self.items.len() {
            return Err(index_out_of_range());
        }
        Ok(self.items.remove(index))
    }

    /// `ToImmutable()`: copies the contents; the builder keeps them.
    pub fn to_immutable(&self) -> ImmutableArray<T>
    where
        T: Clone,
    {
        ImmutableArray::from(self.items.clone())
    }

    /// `MoveToImmutable()` / `DrainToImmutable()`: moves the contents out
    /// without copying the elements and leaves the builder empty. (.NET's
    /// `MoveToImmutable` also requires `Count == Capacity`; Rust can always
    /// move, so this never fails.)
    pub fn move_to_immutable(&mut self) -> ImmutableArray<T> {
        ImmutableArray::from(std::mem::take(&mut self.items))
    }
}

impl<T> Deref for ImmutableArrayBuilder<T> {
    type Target = Vec<T>;
    fn deref(&self) -> &Vec<T> {
        &self.items
    }
}

impl<T> std::ops::DerefMut for ImmutableArrayBuilder<T> {
    fn deref_mut(&mut self) -> &mut Vec<T> {
        &mut self.items
    }
}

impl<T> Extend<T> for ImmutableArrayBuilder<T> {
    fn extend<I: IntoIterator<Item = T>>(&mut self, iter: I) {
        self.items.extend(iter);
    }
}

impl<T: fmt::Debug> fmt::Debug for ImmutableArrayBuilder<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.items.iter()).finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustnet_system::ExceptionKind;

    #[test]
    fn copy_on_write_operations() {
        let a = ImmutableArray::create_range([3, 1, 2]);
        assert_eq!(a.add(4), [3, 1, 2, 4]);
        assert_eq!(a.add_range([5, 6]), [3, 1, 2, 5, 6]);
        assert_eq!(a.insert(1, 9).unwrap(), [3, 9, 1, 2]);
        assert_eq!(a.insert_range(3, [7, 8]).unwrap(), [3, 1, 2, 7, 8]);
        assert_eq!(a.remove_at(0).unwrap(), [1, 2]);
        assert_eq!(a.remove_range(0, 2).unwrap(), [2]);
        assert_eq!(a.remove_all(|x| *x > 1), [1]);
        assert_eq!(a.set_item(2, 0).unwrap(), [3, 1, 0]);
        assert_eq!(a.remove(&1), [3, 2]);
        assert_eq!(a.remove(&10), a);
        assert_eq!(a.replace(&1, 10).unwrap(), [3, 10, 2]);
        assert_eq!(a.sort(), [1, 2, 3]);
        assert_eq!(a.sort_by(|x, y| y.cmp(x)), [3, 2, 1]);
        assert_eq!(a.index_of(&2), Some(2));
        assert_eq!(a.last_index_of(&9), None);
        assert!(a.clear().is_empty());
        assert_eq!(a, [3, 1, 2]);
        assert_eq!(a.length(), 3);
        assert_eq!(a.as_span(), &[3, 1, 2]);
        assert_eq!(ImmutableArray::create('x'), ['x']);
        assert_eq!(format!("{a:?}"), "[3, 1, 2]");
    }

    #[test]
    fn errors_match_dotnet() {
        let a = ImmutableArray::create_range([1]);
        assert!(a.insert(2, 0).unwrap_err().is(&ExceptionKind::ArgumentOutOfRangeException));
        assert!(a.remove_at(1).is_err());
        assert!(a.remove_range(1, 1).unwrap_err().is(&ExceptionKind::ArgumentException));
        assert!(a.set_item(1, 0).is_err());
        assert!(a.get(1).is_err());
        assert!(a.replace(&5, 0).is_err());
    }

    #[test]
    #[should_panic(expected = "IndexOutOfRangeException")]
    fn indexer_panics_like_dotnet() {
        let _ = ImmutableArray::<u8>::empty()[0];
    }

    #[test]
    fn builder() {
        let mut b = ImmutableArray::create_range([1, 2]).to_builder();
        b.add(3);
        b.insert(0, 0).unwrap();
        assert!(b.insert(9, 0).is_err());
        assert_eq!(b.remove_at(3).unwrap(), 3);
        assert!(b.remove_at(3).is_err());
        b.extend([4]);
        b.push(5); // Vec methods via DerefMut
        assert!(b.capacity() >= b.count());
        let copy = b.to_immutable();
        let moved = b.move_to_immutable();
        assert_eq!(copy, moved);
        assert_eq!(moved, [0, 1, 2, 4, 5]);
        assert_eq!(b.count(), 0);
        let arc: Arc<[i32]> = moved.clone().into();
        assert_eq!(ImmutableArray::from(arc), moved);
    }
}
