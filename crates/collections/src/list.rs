//! `System.Collections.Generic.List<T>`

use rustnet_system::{Exception, Result};
use std::cmp::Ordering;
use std::ops::{Deref, DerefMut, Index, IndexMut};

/// A growable array with the `List<T>` API. Dereferences to `[T]`, so every
/// slice method is available too.
///
/// ```
/// use rustnet_collections::List;
/// let mut list = List::new();
/// list.add(3);
/// list.add_range([1, 2]);
/// list.sort();
/// assert_eq!(list.index_of(&2), Some(1));
/// assert_eq!(list.find(|x| *x > 1), Some(&2));
/// assert_eq!(list.count(), 3);
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct List<T> {
    items: Vec<T>,
}

impl<T> Default for List<T> {
    fn default() -> Self {
        Self { items: Vec::new() }
    }
}

fn out_of_range(param: &str) -> Exception {
    Exception::argument_out_of_range(
        param,
        "Index was out of range. Must be non-negative and less than the size of the collection.",
    )
}

impl<T> List<T> {
    /// `new List<T>()`
    pub fn new() -> Self {
        Self::default()
    }
    /// `new List<T>(capacity)`
    pub fn with_capacity(capacity: usize) -> Self {
        Self { items: Vec::with_capacity(capacity) }
    }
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
    /// `AddRange(collection)`
    pub fn add_range(&mut self, collection: impl IntoIterator<Item = T>) {
        self.items.extend(collection);
    }
    /// `Insert(index, item)`
    pub fn insert(&mut self, index: usize, item: T) -> Result<()> {
        if index > self.items.len() {
            return Err(Exception::argument_out_of_range("index", "Index must be within the bounds of the List."));
        }
        self.items.insert(index, item);
        Ok(())
    }
    /// `InsertRange(index, collection)`
    pub fn insert_range(&mut self, index: usize, collection: impl IntoIterator<Item = T>) -> Result<()> {
        if index > self.items.len() {
            return Err(Exception::argument_out_of_range("index", "Index must be within the bounds of the List."));
        }
        self.items.splice(index..index, collection);
        Ok(())
    }
    /// `RemoveAt(index)`: returns the removed item.
    pub fn remove_at(&mut self, index: usize) -> Result<T> {
        if index >= self.items.len() {
            return Err(out_of_range("index"));
        }
        Ok(self.items.remove(index))
    }
    /// `RemoveRange(index, count)`
    pub fn remove_range(&mut self, index: usize, count: usize) -> Result<()> {
        let end = index.checked_add(count).filter(|&e| e <= self.items.len()).ok_or_else(|| {
            Exception::argument("count", "Offset and length were out of bounds for the array or count is greater than the number of elements from index to the end of the source collection.")
        })?;
        self.items.drain(index..end);
        Ok(())
    }
    /// `RemoveAll(match)`: returns the number removed.
    pub fn remove_all(&mut self, mut predicate: impl FnMut(&T) -> bool) -> usize {
        let before = self.items.len();
        self.items.retain(|x| !predicate(x));
        before - self.items.len()
    }
    /// `Clear()`
    pub fn clear(&mut self) {
        self.items.clear();
    }
    /// The indexer getter, without panicking.
    pub fn get(&self, index: usize) -> Result<&T> {
        self.items.get(index).ok_or_else(|| out_of_range("index"))
    }
    /// The indexer setter: `list[index] = value`.
    pub fn set(&mut self, index: usize, value: T) -> Result<()> {
        let slot = self.items.get_mut(index).ok_or_else(|| out_of_range("index"))?;
        *slot = value;
        Ok(())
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
    /// `Exists(match)`
    pub fn exists(&self, predicate: impl FnMut(&T) -> bool) -> bool {
        self.items.iter().any(predicate)
    }
    /// `TrueForAll(match)`
    pub fn true_for_all(&self, predicate: impl FnMut(&T) -> bool) -> bool {
        self.items.iter().all(predicate)
    }
    /// `ForEach(action)`
    pub fn for_each(&self, action: impl FnMut(&T)) {
        self.items.iter().for_each(action);
    }
    /// `Sort(comparison)`: a stable sort with a comparison delegate.
    pub fn sort_by(&mut self, comparison: impl FnMut(&T, &T) -> Ordering) {
        self.items.sort_by(comparison);
    }
    /// `Reverse()`
    pub fn reverse(&mut self) {
        self.items.reverse();
    }
    /// `TrimExcess()`
    pub fn trim_excess(&mut self) {
        self.items.shrink_to_fit();
    }
    /// `ToArray()`
    pub fn to_array(&self) -> Vec<T>
    where
        T: Clone,
    {
        self.items.clone()
    }
    /// `GetRange(index, count)`
    pub fn get_range(&self, index: usize, count: usize) -> Result<List<T>>
    where
        T: Clone,
    {
        let end = index
            .checked_add(count)
            .filter(|&e| e <= self.items.len())
            .ok_or_else(|| Exception::argument("count", "Offset and length were out of bounds for the array or count is greater than the number of elements from index to the end of the source collection."))?;
        Ok(Self { items: self.items[index..end].to_vec() })
    }
    /// `FindAll(match)`
    pub fn find_all(&self, mut predicate: impl FnMut(&T) -> bool) -> List<T>
    where
        T: Clone,
    {
        self.items.iter().filter(|x| predicate(x)).cloned().collect()
    }
    /// `ConvertAll(converter)`
    pub fn convert_all<U>(&self, converter: impl FnMut(&T) -> U) -> List<U> {
        self.items.iter().map(converter).collect()
    }
    /// `AsReadOnly()`: a read-only view of this list.
    pub fn as_read_only(&self) -> crate::ReadOnlyCollection<'_, T> {
        crate::ReadOnlyCollection::new(&self.items)
    }
    /// Consumes the list, returning the underlying `Vec<T>`.
    pub fn into_vec(self) -> Vec<T> {
        self.items
    }
}

impl<T: PartialEq> List<T> {
    /// `Contains(item)`
    pub fn contains(&self, item: &T) -> bool {
        self.items.contains(item)
    }
    /// `IndexOf(item)`: `None` where .NET returns -1.
    pub fn index_of(&self, item: &T) -> Option<usize> {
        self.items.iter().position(|x| x == item)
    }
    /// `LastIndexOf(item)`
    pub fn last_index_of(&self, item: &T) -> Option<usize> {
        self.items.iter().rposition(|x| x == item)
    }
    /// `Remove(item)`: removes the first occurrence; returns whether one was found.
    pub fn remove(&mut self, item: &T) -> bool {
        match self.index_of(item) {
            Some(i) => {
                self.items.remove(i);
                true
            }
            None => false,
        }
    }
}

impl<T: Ord> List<T> {
    /// `Sort()`: a stable sort using the default comparer.
    pub fn sort(&mut self) {
        self.items.sort();
    }
    /// `BinarySearch(item)`: `Ok(index)` if found, otherwise `Err(insertion point)`
    /// (where .NET returns the bitwise complement).
    pub fn binary_search(&self, item: &T) -> std::result::Result<usize, usize> {
        self.items.binary_search(item)
    }
}

impl<T> Deref for List<T> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        &self.items
    }
}
impl<T> DerefMut for List<T> {
    fn deref_mut(&mut self) -> &mut [T] {
        &mut self.items
    }
}

impl<T> Index<usize> for List<T> {
    type Output = T;
    /// Panics like an unhandled `ArgumentOutOfRangeException`; use [`List::get`] to handle it.
    fn index(&self, index: usize) -> &T {
        match self.items.get(index) {
            Some(v) => v,
            None => panic!("{}", out_of_range("index")),
        }
    }
}
impl<T> IndexMut<usize> for List<T> {
    fn index_mut(&mut self, index: usize) -> &mut T {
        let len = self.items.len();
        match self.items.get_mut(index) {
            Some(v) => v,
            None => panic!("{} (count {len})", out_of_range("index")),
        }
    }
}

impl<T> FromIterator<T> for List<T> {
    fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> Self {
        Self { items: iter.into_iter().collect() }
    }
}
impl<T> Extend<T> for List<T> {
    fn extend<I: IntoIterator<Item = T>>(&mut self, iter: I) {
        self.items.extend(iter);
    }
}
impl<T> IntoIterator for List<T> {
    type Item = T;
    type IntoIter = std::vec::IntoIter<T>;
    fn into_iter(self) -> Self::IntoIter {
        self.items.into_iter()
    }
}
impl<'a, T> IntoIterator for &'a List<T> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;
    fn into_iter(self) -> Self::IntoIter {
        self.items.iter()
    }
}
impl<'a, T> IntoIterator for &'a mut List<T> {
    type Item = &'a mut T;
    type IntoIter = std::slice::IterMut<'a, T>;
    fn into_iter(self) -> Self::IntoIter {
        self.items.iter_mut()
    }
}
impl<T> From<Vec<T>> for List<T> {
    fn from(items: Vec<T>) -> Self {
        Self { items }
    }
}
impl<T, const N: usize> From<[T; N]> for List<T> {
    fn from(items: [T; N]) -> Self {
        Self { items: items.into() }
    }
}
impl<T> From<List<T>> for Vec<T> {
    fn from(list: List<T>) -> Self {
        list.items
    }
}

/// Collection initializer: `list![1, 2, 3]` is `new List<int> { 1, 2, 3 }`.
#[macro_export]
macro_rules! list {
    () => { $crate::List::new() };
    ($($x:expr),+ $(,)?) => { $crate::List::from(vec![$($x),+]) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crud() {
        let mut l: List<i32> = list![1, 2, 3, 2];
        assert!(l.remove(&2));
        assert_eq!(l.as_read_only(), &[1, 3, 2]);
        l.insert(0, 0).unwrap();
        assert!(l.insert(10, 0).is_err());
        assert_eq!(l.remove_at(1).unwrap(), 1);
        assert!(l.remove_at(99).is_err());
        l.set(0, 9).unwrap();
        assert_eq!(l[0], 9);
        l.insert_range(1, [7, 8]).unwrap();
        assert_eq!(l.to_array(), vec![9, 7, 8, 3, 2]);
        l.remove_range(1, 2).unwrap();
        assert!(l.remove_range(1, 99).is_err());
        assert_eq!(l.to_array(), vec![9, 3, 2]);
        assert_eq!(l.remove_all(|x| x % 3 == 0), 2);
        assert_eq!(l.count(), 1);
    }

    #[test]
    fn searching_and_sorting() {
        let mut l = list![5, 1, 4, 1, 3];
        assert_eq!(l.last_index_of(&1), Some(3));
        assert_eq!(l.find_last_index(|x| *x > 3), Some(2));
        assert!(l.exists(|x| *x == 4));
        assert!(l.true_for_all(|x| *x > 0));
        assert_eq!(l.find_all(|x| *x > 2).into_vec(), vec![5, 4, 3]);
        l.sort();
        assert_eq!(l.binary_search(&4), Ok(3));
        assert_eq!(l.binary_search(&2), Err(2));
        l.sort_by(|a, b| b.cmp(a));
        assert_eq!(l.get_range(0, 2).unwrap().into_vec(), vec![5, 4]);
        assert_eq!(l.convert_all(|x| x.to_string()).join(""), "54311");
        // slice methods via Deref
        assert_eq!(l.first(), Some(&5));
        assert_eq!(l.iter().sum::<i32>(), 14);
    }

    #[test]
    #[should_panic(expected = "ArgumentOutOfRangeException")]
    fn index_panics_like_dotnet() {
        let l: List<i32> = List::new();
        let _ = l[0];
    }
}
