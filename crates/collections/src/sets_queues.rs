//! `HashSet<T>`, `SortedSet<T>`, `Queue<T>` and `Stack<T>`.

use rustnet_system::{Exception, Result};
use std::borrow::Borrow;
use std::collections::hash_map::RandomState;
use std::collections::{BTreeSet, HashSet as StdHashSet, VecDeque};
use std::collections::{btree_set, hash_set};
use std::hash::{BuildHasher, Hash};

macro_rules! set_impl {
    ([$($gen:tt)*], $self_ty:ty, $set:ty, $tmp:ty, $module:ident, [$($qb:tt)*]) => {
        impl<$($gen)*> $self_ty {
            /// `Count`
            pub fn count(&self) -> usize {
                self.set.len()
            }
            /// `Add(item)`: returns `false` if the item was already present.
            pub fn add(&mut self, item: T) -> bool {
                self.set.insert(item)
            }
            /// `Remove(item)`
            pub fn remove<Q>(&mut self, item: &Q) -> bool
            where
                T: Borrow<Q>,
                Q: ?Sized + $($qb)*,
            {
                self.set.remove(item)
            }
            /// `RemoveWhere(match)`: returns the number removed.
            pub fn remove_where(&mut self, mut predicate: impl FnMut(&T) -> bool) -> usize {
                let before = self.set.len();
                self.set.retain(|x| !predicate(x));
                before - self.set.len()
            }
            /// `Contains(item)`
            pub fn contains<Q>(&self, item: &Q) -> bool
            where
                T: Borrow<Q>,
                Q: ?Sized + $($qb)*,
            {
                self.set.contains(item)
            }
            /// `Clear()`
            pub fn clear(&mut self) {
                self.set.clear();
            }
            /// `UnionWith(other)`
            pub fn union_with(&mut self, other: impl IntoIterator<Item = T>) {
                self.set.extend(other);
            }
            /// `IntersectWith(other)`
            pub fn intersect_with(&mut self, other: impl IntoIterator<Item = T>) {
                let keep: $tmp = other.into_iter().collect();
                self.set.retain(|x| keep.contains(x));
            }
            /// `ExceptWith(other)`
            pub fn except_with(&mut self, other: impl IntoIterator<Item = T>) {
                for x in other {
                    self.set.remove(&x);
                }
            }
            /// `SymmetricExceptWith(other)`
            pub fn symmetric_except_with(&mut self, other: impl IntoIterator<Item = T>) {
                let other: $tmp = other.into_iter().collect();
                for x in other {
                    if !self.set.remove(&x) {
                        self.set.insert(x);
                    }
                }
            }
            /// `IsSubsetOf(other)`
            pub fn is_subset_of(&self, other: &Self) -> bool {
                self.set.is_subset(&other.set)
            }
            /// `IsSupersetOf(other)`
            pub fn is_superset_of(&self, other: &Self) -> bool {
                self.set.is_superset(&other.set)
            }
            /// `IsProperSubsetOf(other)`
            pub fn is_proper_subset_of(&self, other: &Self) -> bool {
                self.set.len() < other.set.len() && self.set.is_subset(&other.set)
            }
            /// `IsProperSupersetOf(other)`
            pub fn is_proper_superset_of(&self, other: &Self) -> bool {
                other.is_proper_subset_of(self)
            }
            /// `Overlaps(other)`
            pub fn overlaps(&self, other: &Self) -> bool {
                !self.set.is_disjoint(&other.set)
            }
            /// `SetEquals(other)`
            pub fn set_equals(&self, other: &Self) -> bool {
                self.set == other.set
            }
            /// Enumerates the items.
            pub fn iter(&self) -> $module::Iter<'_, T> {
                self.set.iter()
            }
            /// `TryGetValue(equalValue, out actualValue)`
            pub fn try_get_value<Q>(&self, equal_value: &Q) -> Option<&T>
            where
                T: Borrow<Q>,
                Q: ?Sized + $($qb)*,
            {
                self.set.get(equal_value)
            }
        }

        impl<$($gen)*> Default for $self_ty
        where
            $set: Default,
        {
            fn default() -> Self {
                Self { set: Default::default() }
            }
        }
        impl<$($gen)*> FromIterator<T> for $self_ty
        where
            $set: Default,
        {
            fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> Self {
                let mut set: $set = Default::default();
                set.extend(iter);
                Self { set }
            }
        }
        impl<$($gen)*> Extend<T> for $self_ty {
            fn extend<I: IntoIterator<Item = T>>(&mut self, iter: I) {
                self.set.extend(iter);
            }
        }
        impl<$($gen)*> IntoIterator for $self_ty {
            type Item = T;
            type IntoIter = <$set as IntoIterator>::IntoIter;
            fn into_iter(self) -> Self::IntoIter {
                self.set.into_iter()
            }
        }
        impl<'a, $($gen)*> IntoIterator for &'a $self_ty {
            type Item = &'a T;
            type IntoIter = <&'a $set as IntoIterator>::IntoIter;
            fn into_iter(self) -> Self::IntoIter {
                self.set.iter()
            }
        }
        impl<$($gen)*, const N: usize> From<[T; N]> for $self_ty
        where
            $set: Default,
        {
            fn from(items: [T; N]) -> Self {
                items.into_iter().collect()
            }
        }
    };
}

/// `System.Collections.Generic.HashSet<T>`
///
/// ```
/// use rustnet_collections::HashSet;
/// let mut a: HashSet<i32> = [1, 2, 3].into();
/// assert!(!a.add(2));
/// a.intersect_with([2, 3, 4]);
/// assert!(a.set_equals(&[3, 2].into()));
/// ```
///
/// The hasher is pluggable through `S`, like passing an `IEqualityComparer<T>`.
#[derive(Debug, Clone)]
pub struct HashSet<T, S = RandomState> {
    set: StdHashSet<T, S>,
}

impl<T: Eq + Hash, S: BuildHasher> PartialEq for HashSet<T, S> {
    fn eq(&self, other: &Self) -> bool {
        self.set == other.set
    }
}
impl<T: Eq + Hash, S: BuildHasher> Eq for HashSet<T, S> {}
set_impl!([T: Eq + Hash, S: BuildHasher], HashSet<T, S>, StdHashSet<T, S>, StdHashSet<T>, hash_set, [Hash + Eq]);

impl<T: Eq + Hash> HashSet<T> {
    /// `new HashSet<T>()`
    pub fn new() -> Self {
        Self { set: StdHashSet::new() }
    }
    /// `new HashSet<T>(capacity)`
    pub fn with_capacity(capacity: usize) -> Self {
        Self { set: StdHashSet::with_capacity(capacity) }
    }
}

impl<T: Eq + Hash, S: BuildHasher> HashSet<T, S> {
    /// `new HashSet<T>(comparer)`
    pub fn with_hasher(hasher: S) -> Self {
        Self { set: StdHashSet::with_hasher(hasher) }
    }
    /// `EnsureCapacity(capacity)`: returns the new capacity.
    pub fn ensure_capacity(&mut self, capacity: usize) -> usize {
        self.set.reserve(capacity.saturating_sub(self.set.len()));
        self.set.capacity()
    }
    /// `TrimExcess()`
    pub fn trim_excess(&mut self) {
        self.set.shrink_to_fit();
    }
}

/// `System.Collections.Generic.SortedSet<T>`: enumerates in order.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SortedSet<T> {
    set: BTreeSet<T>,
}
set_impl!([T: Ord], SortedSet<T>, BTreeSet<T>, BTreeSet<T>, btree_set, [Ord]);

impl<T: Ord> SortedSet<T> {
    /// `new SortedSet<T>()`
    pub fn new() -> Self {
        Self { set: BTreeSet::new() }
    }
    /// `GetViewBetween(lowerValue, upperValue)`: the items in
    /// `[lower_value, upper_value]`. Fails with `ArgumentException` when
    /// `lower_value > upper_value`, as in .NET.
    pub fn get_view_between(&self, lower_value: &T, upper_value: &T) -> Result<btree_set::Range<'_, T>> {
        if lower_value > upper_value {
            return Err(Exception::argument("lowerValue", "Must be less than or equal to upperValue."));
        }
        Ok(self.set.range(lower_value..=upper_value))
    }
    /// `Min`
    pub fn min(&self) -> Option<&T> {
        self.set.first()
    }
    /// `Max`
    pub fn max(&self) -> Option<&T> {
        self.set.last()
    }
}

fn empty_collection(what: &str) -> Exception {
    Exception::invalid_operation(format!("{what} empty."))
}

/// `System.Collections.Generic.Queue<T>`: first in, first out.
///
/// ```
/// use rustnet_collections::Queue;
/// let mut q = Queue::new();
/// q.enqueue("a");
/// q.enqueue("b");
/// assert_eq!(q.dequeue().unwrap(), "a");
/// assert_eq!(q.peek().unwrap(), &"b");
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Queue<T> {
    items: VecDeque<T>,
}

impl<T> Queue<T> {
    /// `new Queue<T>()`
    pub fn new() -> Self {
        Self { items: VecDeque::new() }
    }
    /// `Count`
    pub fn count(&self) -> usize {
        self.items.len()
    }
    /// `Enqueue(item)`
    pub fn enqueue(&mut self, item: T) {
        self.items.push_back(item);
    }
    /// `Dequeue()`: fails with `InvalidOperationException` if empty.
    pub fn dequeue(&mut self) -> Result<T> {
        self.items.pop_front().ok_or_else(|| empty_collection("Queue"))
    }
    /// `TryDequeue(out result)`
    pub fn try_dequeue(&mut self) -> Option<T> {
        self.items.pop_front()
    }
    /// `Peek()`
    pub fn peek(&self) -> Result<&T> {
        self.items.front().ok_or_else(|| empty_collection("Queue"))
    }
    /// `TryPeek(out result)`
    pub fn try_peek(&self) -> Option<&T> {
        self.items.front()
    }
    /// `Clear()`
    pub fn clear(&mut self) {
        self.items.clear();
    }
    /// `Contains(item)`
    pub fn contains(&self, item: &T) -> bool
    where
        T: PartialEq,
    {
        self.items.contains(item)
    }
    /// Enumerates from front to back.
    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.items.iter()
    }
}

impl<T> Default for Queue<T> {
    fn default() -> Self {
        Self::new()
    }
}
impl<T> FromIterator<T> for Queue<T> {
    fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> Self {
        Self { items: iter.into_iter().collect() }
    }
}
impl<T> IntoIterator for Queue<T> {
    type Item = T;
    type IntoIter = std::collections::vec_deque::IntoIter<T>;
    fn into_iter(self) -> Self::IntoIter {
        self.items.into_iter()
    }
}

/// `System.Collections.Generic.Stack<T>`: last in, first out.
///
/// ```
/// use rustnet_collections::Stack;
/// let mut s: Stack<i32> = [1, 2, 3].into_iter().collect();
/// assert_eq!(s.pop().unwrap(), 3);
/// assert_eq!(s.iter().copied().collect::<Vec<_>>(), [2, 1]); // top first, like .NET
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Stack<T> {
    items: Vec<T>,
}

impl<T> Stack<T> {
    /// `new Stack<T>()`
    pub fn new() -> Self {
        Self { items: Vec::new() }
    }
    /// `Count`
    pub fn count(&self) -> usize {
        self.items.len()
    }
    /// `Push(item)`
    pub fn push(&mut self, item: T) {
        self.items.push(item);
    }
    /// `Pop()`: fails with `InvalidOperationException` if empty.
    pub fn pop(&mut self) -> Result<T> {
        self.items.pop().ok_or_else(|| empty_collection("Stack"))
    }
    /// `TryPop(out result)`
    pub fn try_pop(&mut self) -> Option<T> {
        self.items.pop()
    }
    /// `Peek()`
    pub fn peek(&self) -> Result<&T> {
        self.items.last().ok_or_else(|| empty_collection("Stack"))
    }
    /// `TryPeek(out result)`
    pub fn try_peek(&self) -> Option<&T> {
        self.items.last()
    }
    /// `Clear()`
    pub fn clear(&mut self) {
        self.items.clear();
    }
    /// `Contains(item)`
    pub fn contains(&self, item: &T) -> bool
    where
        T: PartialEq,
    {
        self.items.contains(item)
    }
    /// Enumerates from the top of the stack down, like .NET.
    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.items.iter().rev()
    }
}

impl<T> Default for Stack<T> {
    fn default() -> Self {
        Self::new()
    }
}
impl<T> FromIterator<T> for Stack<T> {
    /// Pushes each item in order, like `new Stack<T>(collection)`.
    fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> Self {
        Self { items: iter.into_iter().collect() }
    }
}
impl<T> IntoIterator for Stack<T> {
    type Item = T;
    type IntoIter = std::iter::Rev<std::vec::IntoIter<T>>;
    fn into_iter(self) -> Self::IntoIter {
        self.items.into_iter().rev()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustnet_system::ExceptionKind;

    #[test]
    fn set_operations() {
        let mut a: HashSet<i32> = [1, 2, 3].into();
        a.union_with([4]);
        a.except_with([1]);
        assert!(a.set_equals(&[2, 3, 4].into()));
        a.symmetric_except_with([4, 5]);
        assert!(a.set_equals(&[2, 3, 5].into()));
        let sub: HashSet<i32> = [2, 3].into();
        assert!(sub.is_proper_subset_of(&a));
        assert!(a.is_proper_superset_of(&sub));
        assert!(a.overlaps(&[5, 9].into()));
        assert_eq!(a.remove_where(|x| *x > 2), 2);
        assert_eq!(a.count(), 1);
    }

    #[test]
    fn sorted_set() {
        let s: SortedSet<&str> = ["pear", "apple", "fig"].into();
        assert_eq!(s.iter().copied().collect::<Vec<_>>(), ["apple", "fig", "pear"]);
        assert_eq!((s.min(), s.max()), (Some(&"apple"), Some(&"pear")));
        assert_eq!(s.get_view_between(&"b", &"g").unwrap().copied().collect::<Vec<_>>(), ["fig"]);
        assert!(s.get_view_between(&"z", &"a").is_err());
        let owned: HashSet<String> = ["a".to_string()].into();
        assert!(owned.contains("a"));
        assert_eq!(owned.try_get_value("a").map(String::as_str), Some("a"));
    }

    #[test]
    fn queue_and_stack_empty_errors() {
        let mut q: Queue<i32> = Queue::new();
        assert_eq!(q.dequeue().unwrap_err().kind(), &ExceptionKind::InvalidOperationException);
        assert!(q.try_peek().is_none());
        q.enqueue(1);
        assert!(q.contains(&1));
        assert_eq!(q.try_dequeue(), Some(1));

        let mut s: Stack<i32> = Stack::new();
        assert_eq!(s.pop().unwrap_err().message(), "Stack empty.");
        s.push(1);
        s.push(2);
        assert_eq!(s.peek().unwrap(), &2);
        assert_eq!(s.into_iter().collect::<Vec<_>>(), [2, 1]);
    }
}
