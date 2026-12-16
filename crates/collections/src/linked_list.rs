//! `System.Collections.Generic.LinkedList<T>` and `LinkedListNode<T>`.

use rustnet_system::{Exception, Result};
use std::fmt;
use std::hash::{Hash, Hasher};
use std::iter::FusedIterator;
use std::marker::PhantomData;
use std::ops::{Index, IndexMut};
use std::sync::atomic::{AtomicU64, Ordering};

/// Marks "no slot": the end of the list or of the free list.
const NIL: usize = usize::MAX;

/// Each list gets a process-unique id so a node handle from one list is
/// rejected by every other list, as .NET's `node.List != this` check does.
/// A `u64` incremented once per list cannot wrap in practice.
static NEXT_LIST_ID: AtomicU64 = AtomicU64::new(1);

fn next_list_id() -> u64 {
    NEXT_LIST_ID.fetch_add(1, Ordering::Relaxed)
}

fn foreign_node() -> Exception {
    Exception::invalid_operation("The LinkedList node does not belong to current LinkedList.")
}

fn empty_list() -> Exception {
    Exception::invalid_operation("The LinkedList is empty.")
}

/// `LinkedListNode<T>`: a handle to one node of a [`LinkedList`].
///
/// In .NET a node is an object that points back into its list. In Rust the
/// list owns its nodes, so a node is a small `Copy` handle that you pass back
/// to the list: `list.value(node)`, `list.next(node)`, `list.add_after(node, x)`
/// or `list[node]`.
///
/// A handle stays valid until its node is removed (or the list is cleared).
/// After that, every list rejects it: `value`/`next`/`previous` return `None`
/// (a removed .NET node has a `null` `Next`, `Previous` and `List`) and
/// `add_after`/`add_before`/`remove_node` fail with the .NET
/// `InvalidOperationException`. A handle can never reach a different node that
/// later reuses the same storage, and a handle from another list never works.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct LinkedListNode {
    list: u64,
    index: usize,
    generation: u64,
}

impl fmt::Debug for LinkedListNode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "LinkedListNode({}#{})", self.index, self.generation)
    }
}

enum Entry<T> {
    Occupied { value: T, prev: usize, next: usize },
    Vacant { next_free: usize },
}

struct Slot<T> {
    /// Bumped every time the slot is freed, so stale handles never match.
    generation: u64,
    entry: Entry<T>,
}

/// `LinkedList<T>`: a doubly linked list with O(1) insertion and removal at
/// both ends and next to any node.
///
/// Nodes live in one contiguous arena (a `Vec`) rather than in separate heap
/// allocations, so adding a node does not allocate once the arena has grown,
/// and walking the list stays cache-friendly. Removed slots are reused.
///
/// ```
/// use rustnet_collections::LinkedList;
///
/// let mut list = LinkedList::new();
/// let two = list.add_last(2);
/// list.add_first(1);
/// list.add_after(two, 4).unwrap();
/// list.add_before(list.last().unwrap(), 3).unwrap();
/// assert!(list.iter().eq(&[1, 2, 3, 4]));
///
/// list[two] = 20;
/// assert_eq!(list.next(two).map(|n| list[n]), Some(3));
/// assert_eq!(list.remove_node(two).unwrap(), 20);
/// assert_eq!(list.value(two), None); // the handle is now stale
/// assert_eq!(list.count(), 3);
/// ```
pub struct LinkedList<T> {
    slots: Vec<Slot<T>>,
    head: usize,
    tail: usize,
    free: usize,
    len: usize,
    id: u64,
}

impl<T> Default for LinkedList<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> LinkedList<T> {
    /// `new LinkedList<T>()`
    pub fn new() -> Self {
        Self::with_capacity(0)
    }

    /// Creates an empty list with room for `capacity` nodes before the arena
    /// reallocates. (.NET allocates per node, so it has no such constructor.)
    pub fn with_capacity(capacity: usize) -> Self {
        Self { slots: Vec::with_capacity(capacity), head: NIL, tail: NIL, free: NIL, len: 0, id: next_list_id() }
    }

    /// `Count`
    pub fn count(&self) -> usize {
        self.len
    }

    /// `First`: the first node, or `None` if the list is empty.
    pub fn first(&self) -> Option<LinkedListNode> {
        self.handle(self.head)
    }

    /// `Last`: the last node, or `None` if the list is empty.
    pub fn last(&self) -> Option<LinkedListNode> {
        self.handle(self.tail)
    }

    /// `First.Value`, without the node.
    pub fn first_value(&self) -> Option<&T> {
        self.value_at(self.head)
    }

    /// `Last.Value`, without the node.
    pub fn last_value(&self) -> Option<&T> {
        self.value_at(self.tail)
    }

    /// `node.List == list`: whether `node` is a live node of this list.
    pub fn contains_node(&self, node: LinkedListNode) -> bool {
        self.resolve(node).is_some()
    }

    /// `node.Value`: `None` if the node was removed or belongs to another list.
    pub fn value(&self, node: LinkedListNode) -> Option<&T> {
        self.resolve(node).and_then(|i| self.value_at(i))
    }

    /// `node.Value = ...`: mutable access to a node's value.
    pub fn value_mut(&mut self, node: LinkedListNode) -> Option<&mut T> {
        let i = self.resolve(node)?;
        match &mut self.slots[i].entry {
            Entry::Occupied { value, .. } => Some(value),
            Entry::Vacant { .. } => None,
        }
    }

    /// `node.Next`: the following node, or `None` at the end of the list (or
    /// if `node` is not a live node of this list).
    pub fn next(&self, node: LinkedListNode) -> Option<LinkedListNode> {
        let (_, next) = self.links(self.resolve(node)?);
        self.handle(next)
    }

    /// `node.Previous`: the preceding node, or `None` at the start of the list
    /// (or if `node` is not a live node of this list).
    pub fn previous(&self, node: LinkedListNode) -> Option<LinkedListNode> {
        let (prev, _) = self.links(self.resolve(node)?);
        self.handle(prev)
    }

    /// `AddFirst(value)`: returns the new node.
    pub fn add_first(&mut self, value: T) -> LinkedListNode {
        let i = self.link(value, NIL, self.head);
        self.handle_unchecked(i)
    }

    /// `AddLast(value)`: returns the new node.
    pub fn add_last(&mut self, value: T) -> LinkedListNode {
        let i = self.link(value, self.tail, NIL);
        self.handle_unchecked(i)
    }

    /// `AddAfter(node, value)`: fails with `InvalidOperationException` if
    /// `node` is not a live node of this list.
    pub fn add_after(&mut self, node: LinkedListNode, value: T) -> Result<LinkedListNode> {
        let at = self.resolve(node).ok_or_else(foreign_node)?;
        let (_, next) = self.links(at);
        let i = self.link(value, at, next);
        Ok(self.handle_unchecked(i))
    }

    /// `AddBefore(node, value)`: fails with `InvalidOperationException` if
    /// `node` is not a live node of this list.
    pub fn add_before(&mut self, node: LinkedListNode, value: T) -> Result<LinkedListNode> {
        let at = self.resolve(node).ok_or_else(foreign_node)?;
        let (prev, _) = self.links(at);
        let i = self.link(value, prev, at);
        Ok(self.handle_unchecked(i))
    }

    /// `Remove(node)`: unlinks the node and returns its value. Fails with
    /// `InvalidOperationException` if `node` is not a live node of this list.
    pub fn remove_node(&mut self, node: LinkedListNode) -> Result<T> {
        let i = self.resolve(node).ok_or_else(foreign_node)?;
        Ok(self.unlink(i))
    }

    /// `RemoveFirst()`: fails with `InvalidOperationException` on an empty list.
    pub fn remove_first(&mut self) -> Result<T> {
        if self.head == NIL {
            return Err(empty_list());
        }
        Ok(self.unlink(self.head))
    }

    /// `RemoveLast()`: fails with `InvalidOperationException` on an empty list.
    pub fn remove_last(&mut self) -> Result<T> {
        if self.tail == NIL {
            return Err(empty_list());
        }
        Ok(self.unlink(self.tail))
    }

    /// `Clear()`: removes every node. All existing handles become stale.
    pub fn clear(&mut self) {
        self.slots.clear();
        self.head = NIL;
        self.tail = NIL;
        self.free = NIL;
        self.len = 0;
        // A fresh id invalidates every handle without touching the slots.
        self.id = next_list_id();
    }

    /// Enumerates the values front to back (the list is double-ended, so
    /// `.rev()` walks it back to front).
    pub fn iter(&self) -> Iter<'_, T> {
        Iter { slots: &self.slots, front: self.head, back: self.tail, len: self.len }
    }

    /// Enumerates the values front to back, mutably.
    pub fn iter_mut(&mut self) -> IterMut<'_, T> {
        IterMut {
            slots: self.slots.as_mut_ptr(),
            front: self.head,
            back: self.tail,
            len: self.len,
            _marker: PhantomData,
        }
    }

    /// Enumerates the node handles front to back, for walking the list while
    /// inserting or removing around the current node.
    pub fn nodes(&self) -> Nodes<'_, T> {
        Nodes { list: self, front: self.head, back: self.tail, len: self.len }
    }

    /// `Find(value)` with a predicate: the first node whose value matches.
    pub fn find_where(&self, mut predicate: impl FnMut(&T) -> bool) -> Option<LinkedListNode> {
        self.nodes().find(|&n| predicate(&self[n]))
    }

    /// `FindLast(value)` with a predicate: the last node whose value matches.
    pub fn find_last_where(&self, mut predicate: impl FnMut(&T) -> bool) -> Option<LinkedListNode> {
        self.nodes().rev().find(|&n| predicate(&self[n]))
    }

    fn handle(&self, index: usize) -> Option<LinkedListNode> {
        (index != NIL).then(|| self.handle_unchecked(index))
    }

    fn handle_unchecked(&self, index: usize) -> LinkedListNode {
        LinkedListNode { list: self.id, index, generation: self.slots[index].generation }
    }

    /// Maps a handle to its slot index if it is a live node of this list.
    fn resolve(&self, node: LinkedListNode) -> Option<usize> {
        let slot = self.slots.get(node.index)?;
        // A matching generation implies the slot is occupied: generations are
        // bumped on removal and handles are only minted for occupied slots.
        (node.list == self.id && slot.generation == node.generation).then_some(node.index)
    }

    fn value_at(&self, index: usize) -> Option<&T> {
        match &self.slots.get(index)?.entry {
            Entry::Occupied { value, .. } => Some(value),
            Entry::Vacant { .. } => None,
        }
    }

    fn links(&self, index: usize) -> (usize, usize) {
        match self.slots[index].entry {
            Entry::Occupied { prev, next, .. } => (prev, next),
            Entry::Vacant { .. } => unreachable!("linked slot is vacant"),
        }
    }

    fn set_prev(&mut self, index: usize, to: usize) {
        if let Entry::Occupied { prev, .. } = &mut self.slots[index].entry {
            *prev = to;
        }
    }

    fn set_next(&mut self, index: usize, to: usize) {
        if let Entry::Occupied { next, .. } = &mut self.slots[index].entry {
            *next = to;
        }
    }

    /// Stores `value` in a free slot and links it between `prev` and `next`.
    fn link(&mut self, value: T, prev: usize, next: usize) -> usize {
        let entry = Entry::Occupied { value, prev, next };
        let index = if self.free != NIL {
            let index = self.free;
            let slot = &mut self.slots[index];
            self.free = match slot.entry {
                Entry::Vacant { next_free } => next_free,
                Entry::Occupied { .. } => unreachable!("free slot is occupied"),
            };
            slot.entry = entry;
            index
        } else {
            self.slots.push(Slot { generation: 0, entry });
            self.slots.len() - 1
        };
        if prev == NIL {
            self.head = index;
        } else {
            self.set_next(prev, index);
        }
        if next == NIL {
            self.tail = index;
        } else {
            self.set_prev(next, index);
        }
        self.len += 1;
        index
    }

    /// Unlinks an occupied slot, frees it and returns its value.
    fn unlink(&mut self, index: usize) -> T {
        let slot = &mut self.slots[index];
        slot.generation += 1;
        let Entry::Occupied { value, prev, next } =
            std::mem::replace(&mut slot.entry, Entry::Vacant { next_free: self.free })
        else {
            unreachable!("unlinking a vacant slot")
        };
        self.free = index;
        if prev == NIL {
            self.head = next;
        } else {
            self.set_next(prev, next);
        }
        if next == NIL {
            self.tail = prev;
        } else {
            self.set_prev(next, prev);
        }
        self.len -= 1;
        value
    }
}

impl<T: PartialEq> LinkedList<T> {
    /// `Contains(value)`
    pub fn contains(&self, value: &T) -> bool {
        self.iter().any(|v| v == value)
    }

    /// `Find(value)`: the first node holding `value`.
    pub fn find(&self, value: &T) -> Option<LinkedListNode> {
        self.find_where(|v| v == value)
    }

    /// `FindLast(value)`: the last node holding `value`.
    pub fn find_last(&self, value: &T) -> Option<LinkedListNode> {
        self.find_last_where(|v| v == value)
    }

    /// `Remove(value)`: removes the first occurrence; returns whether one was found.
    pub fn remove(&mut self, value: &T) -> bool {
        match self.find(value) {
            Some(node) => {
                let index = node.index;
                self.unlink(index);
                true
            }
            None => false,
        }
    }
}

impl<T> Index<LinkedListNode> for LinkedList<T> {
    type Output = T;
    /// `node.Value`. Panics with the .NET `InvalidOperationException` text if
    /// the node is not a live node of this list; use [`LinkedList::value`] to
    /// handle that case.
    fn index(&self, node: LinkedListNode) -> &T {
        match self.value(node) {
            Some(v) => v,
            None => panic!("{}", foreign_node()),
        }
    }
}

impl<T> IndexMut<LinkedListNode> for LinkedList<T> {
    fn index_mut(&mut self, node: LinkedListNode) -> &mut T {
        match self.value_mut(node) {
            Some(v) => v,
            None => panic!("{}", foreign_node()),
        }
    }
}

impl<T: Clone> Clone for LinkedList<T> {
    /// Copies the values into a new, compact list. Node handles of `self` do
    /// not work on the copy, just as .NET nodes belong to exactly one list.
    fn clone(&self) -> Self {
        let mut list = Self::with_capacity(self.len);
        list.extend(self.iter().cloned());
        list
    }
}

impl<T: fmt::Debug> fmt::Debug for LinkedList<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

impl<T: PartialEq> PartialEq for LinkedList<T> {
    fn eq(&self, other: &Self) -> bool {
        self.len == other.len && self.iter().eq(other.iter())
    }
}
impl<T: Eq> Eq for LinkedList<T> {}

impl<T: Hash> Hash for LinkedList<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        state.write_usize(self.len);
        for v in self {
            v.hash(state);
        }
    }
}

impl<T> FromIterator<T> for LinkedList<T> {
    fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> Self {
        let iter = iter.into_iter();
        let mut list = Self::with_capacity(iter.size_hint().0);
        list.extend(iter);
        list
    }
}

impl<T> Extend<T> for LinkedList<T> {
    fn extend<I: IntoIterator<Item = T>>(&mut self, iter: I) {
        let iter = iter.into_iter();
        self.slots.reserve(iter.size_hint().0);
        for v in iter {
            self.add_last(v);
        }
    }
}

impl<T> From<Vec<T>> for LinkedList<T> {
    fn from(items: Vec<T>) -> Self {
        items.into_iter().collect()
    }
}

impl<T, const N: usize> From<[T; N]> for LinkedList<T> {
    fn from(items: [T; N]) -> Self {
        items.into_iter().collect()
    }
}

impl<T> From<LinkedList<T>> for std::collections::LinkedList<T> {
    fn from(list: LinkedList<T>) -> Self {
        list.into_iter().collect()
    }
}

impl<T> From<std::collections::LinkedList<T>> for LinkedList<T> {
    fn from(list: std::collections::LinkedList<T>) -> Self {
        list.into_iter().collect()
    }
}

/// Borrowing iterator over a [`LinkedList`], front to back.
pub struct Iter<'a, T> {
    slots: &'a [Slot<T>],
    front: usize,
    back: usize,
    len: usize,
}

impl<T> Clone for Iter<'_, T> {
    fn clone(&self) -> Self {
        Self { ..*self }
    }
}

impl<'a, T> Iterator for Iter<'a, T> {
    type Item = &'a T;
    fn next(&mut self) -> Option<&'a T> {
        if self.len == 0 {
            return None;
        }
        let Entry::Occupied { value, next, .. } = &self.slots[self.front].entry else {
            unreachable!("linked slot is vacant")
        };
        self.front = *next;
        self.len -= 1;
        Some(value)
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.len, Some(self.len))
    }
}

impl<'a, T> DoubleEndedIterator for Iter<'a, T> {
    fn next_back(&mut self) -> Option<&'a T> {
        if self.len == 0 {
            return None;
        }
        let Entry::Occupied { value, prev, .. } = &self.slots[self.back].entry else {
            unreachable!("linked slot is vacant")
        };
        self.back = *prev;
        self.len -= 1;
        Some(value)
    }
}

impl<T> ExactSizeIterator for Iter<'_, T> {}
impl<T> FusedIterator for Iter<'_, T> {}

/// Mutably borrowing iterator over a [`LinkedList`], front to back.
pub struct IterMut<'a, T> {
    slots: *mut Slot<T>,
    front: usize,
    back: usize,
    len: usize,
    _marker: PhantomData<&'a mut [Slot<T>]>,
}

// SAFETY: `IterMut` is a `&mut [Slot<T>]` in disguise.
unsafe impl<T: Send> Send for IterMut<'_, T> {}
// SAFETY: as above; `&mut [T]` is `Sync` when `T` is.
unsafe impl<T: Sync> Sync for IterMut<'_, T> {}

impl<'a, T> IterMut<'a, T> {
    /// # Safety
    /// `index` must be a linked slot that has not been yielded yet.
    unsafe fn slot(&mut self, index: usize) -> &'a mut Entry<T> {
        // SAFETY: `slots` came from a `&'a mut Vec` that outlives the iterator
        // and is not resized while it exists. Every linked slot is visited at
        // most once (the `len` countdown stops front and back from crossing),
        // so no two returned references alias.
        unsafe { &mut (*self.slots.add(index)).entry }
    }
}

impl<'a, T> Iterator for IterMut<'a, T> {
    type Item = &'a mut T;
    fn next(&mut self) -> Option<&'a mut T> {
        if self.len == 0 {
            return None;
        }
        // SAFETY: `front` is linked and not yet yielded while `len > 0`.
        let Entry::Occupied { value, next, .. } = (unsafe { self.slot(self.front) }) else {
            unreachable!("linked slot is vacant")
        };
        self.front = *next;
        self.len -= 1;
        Some(value)
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.len, Some(self.len))
    }
}

impl<'a, T> DoubleEndedIterator for IterMut<'a, T> {
    fn next_back(&mut self) -> Option<&'a mut T> {
        if self.len == 0 {
            return None;
        }
        // SAFETY: `back` is linked and not yet yielded while `len > 0`.
        let Entry::Occupied { value, prev, .. } = (unsafe { self.slot(self.back) }) else {
            unreachable!("linked slot is vacant")
        };
        self.back = *prev;
        self.len -= 1;
        Some(value)
    }
}

impl<T> ExactSizeIterator for IterMut<'_, T> {}
impl<T> FusedIterator for IterMut<'_, T> {}

/// Iterator over the node handles of a [`LinkedList`], front to back.
pub struct Nodes<'a, T> {
    list: &'a LinkedList<T>,
    front: usize,
    back: usize,
    len: usize,
}

impl<T> Clone for Nodes<'_, T> {
    fn clone(&self) -> Self {
        Self { ..*self }
    }
}

impl<T> Iterator for Nodes<'_, T> {
    type Item = LinkedListNode;
    fn next(&mut self) -> Option<LinkedListNode> {
        if self.len == 0 {
            return None;
        }
        let node = self.list.handle_unchecked(self.front);
        self.front = self.list.links(self.front).1;
        self.len -= 1;
        Some(node)
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.len, Some(self.len))
    }
}

impl<T> DoubleEndedIterator for Nodes<'_, T> {
    fn next_back(&mut self) -> Option<LinkedListNode> {
        if self.len == 0 {
            return None;
        }
        let node = self.list.handle_unchecked(self.back);
        self.back = self.list.links(self.back).0;
        self.len -= 1;
        Some(node)
    }
}

impl<T> ExactSizeIterator for Nodes<'_, T> {}
impl<T> FusedIterator for Nodes<'_, T> {}

/// Owning iterator over a [`LinkedList`], front to back.
pub struct IntoIter<T> {
    list: LinkedList<T>,
}

impl<T> Iterator for IntoIter<T> {
    type Item = T;
    fn next(&mut self) -> Option<T> {
        self.list.remove_first().ok()
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.list.len, Some(self.list.len))
    }
}

impl<T> DoubleEndedIterator for IntoIter<T> {
    fn next_back(&mut self) -> Option<T> {
        self.list.remove_last().ok()
    }
}

impl<T> ExactSizeIterator for IntoIter<T> {}
impl<T> FusedIterator for IntoIter<T> {}

impl<T> IntoIterator for LinkedList<T> {
    type Item = T;
    type IntoIter = IntoIter<T>;
    fn into_iter(self) -> IntoIter<T> {
        IntoIter { list: self }
    }
}

impl<'a, T> IntoIterator for &'a LinkedList<T> {
    type Item = &'a T;
    type IntoIter = Iter<'a, T>;
    fn into_iter(self) -> Iter<'a, T> {
        self.iter()
    }
}

impl<'a, T> IntoIterator for &'a mut LinkedList<T> {
    type Item = &'a mut T;
    type IntoIter = IterMut<'a, T>;
    fn into_iter(self) -> IterMut<'a, T> {
        self.iter_mut()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustnet_system::ExceptionKind;

    fn values<T: Clone>(l: &LinkedList<T>) -> Vec<T> {
        l.iter().cloned().collect()
    }

    #[test]
    fn add_and_remove_at_both_ends() {
        let mut l = LinkedList::new();
        assert!(l.first().is_none() && l.last().is_none());
        assert!(l.remove_first().unwrap_err().is(&ExceptionKind::InvalidOperationException));
        assert_eq!(l.remove_last().unwrap_err().message(), "The LinkedList is empty.");
        l.add_last(2);
        l.add_first(1);
        l.add_last(3);
        assert_eq!(values(&l), [1, 2, 3]);
        assert_eq!(l.iter().rev().copied().collect::<Vec<_>>(), [3, 2, 1]);
        assert_eq!((l.first_value(), l.last_value()), (Some(&1), Some(&3)));
        assert_eq!(l.remove_first().unwrap(), 1);
        assert_eq!(l.remove_last().unwrap(), 3);
        assert_eq!(l.remove_last().unwrap(), 2);
        assert_eq!(l.count(), 0);
        assert!(l.first().is_none());
    }

    #[test]
    fn node_navigation_and_insertion() {
        let mut l = LinkedList::from([1, 3]);
        let one = l.first().unwrap();
        let three = l.next(one).unwrap();
        assert_eq!(l.previous(three), Some(one));
        assert_eq!(l.previous(one), None);
        assert_eq!(l.next(three), None);
        let two = l.add_after(one, 2).unwrap();
        let zero = l.add_before(one, 0).unwrap();
        l.add_after(three, 4).unwrap();
        assert_eq!(values(&l), [0, 1, 2, 3, 4]);
        assert_eq!(l.first(), Some(zero));
        assert_eq!(l[two], 2);
        *l.value_mut(two).unwrap() = 22;
        assert_eq!(l.nodes().map(|n| l[n]).collect::<Vec<_>>(), [0, 1, 22, 3, 4]);
        assert_eq!(l.nodes().next_back(), l.last());
    }

    #[test]
    fn stale_and_foreign_nodes_are_rejected() {
        let mut a = LinkedList::from([1, 2, 3]);
        let mut b = LinkedList::from([1, 2, 3]);
        let a2 = a.find(&2).unwrap();
        // Same slot index and generation, different list.
        let b2 = b.find(&2).unwrap();
        assert_eq!(a2.index, b2.index);
        assert!(!b.contains_node(a2));
        let err = b.add_after(a2, 9).unwrap_err();
        assert!(err.is(&ExceptionKind::InvalidOperationException));
        assert_eq!(err.message(), "The LinkedList node does not belong to current LinkedList.");
        assert!(b.remove_node(a2).is_err());

        assert_eq!(a.remove_node(a2).unwrap(), 2);
        assert_eq!(a.value(a2), None);
        assert_eq!(a.next(a2), None);
        assert!(a.remove_node(a2).is_err());
        // The freed slot is reused; the stale handle must not see the new node.
        let reused = a.add_last(7);
        assert_eq!(reused.index, a2.index);
        assert_eq!(a.value(a2), None);
        assert_eq!(a[reused], 7);

        let first = a.first().unwrap();
        a.clear();
        assert!(!a.contains_node(first));
        let fresh = a.add_last(5);
        assert_eq!(fresh.index, first.index);
        assert!(!a.contains_node(first));
        assert_eq!(b.add_before(b2, 0).map(|n| b[n]).unwrap(), 0);
    }

    #[test]
    #[should_panic(expected = "InvalidOperationException")]
    fn indexing_a_stale_node_panics_like_dotnet() {
        let mut l = LinkedList::from([1]);
        let n = l.first().unwrap();
        l.remove_first().unwrap();
        let _ = l[n];
    }

    #[test]
    fn find_contains_remove() {
        let mut l: LinkedList<i32> = [1, 2, 1, 3].into_iter().collect();
        assert!(l.contains(&3) && !l.contains(&4));
        let first = l.find(&1).unwrap();
        let last = l.find_last(&1).unwrap();
        assert_ne!(first, last);
        assert_eq!(l.next(last).map(|n| l[n]), Some(3));
        assert_eq!(l.find_where(|x| *x > 1).map(|n| l[n]), Some(2));
        assert_eq!(l.find_last_where(|x| *x < 3).map(|n| l[n]), Some(1));
        assert!(l.remove(&1));
        assert!(!l.remove(&9));
        assert_eq!(values(&l), [2, 1, 3]);
        assert!(!l.contains_node(first));
        assert!(l.contains_node(last));
    }

    #[test]
    fn iterators_and_traits() {
        let mut l = LinkedList::from(vec![String::from("a"), String::from("b"), String::from("c")]);
        for s in &mut l {
            s.push('!');
        }
        let mut it = l.iter_mut();
        it.next_back().unwrap().push('?');
        assert_eq!(it.len(), 2);
        assert_eq!(format!("{l:?}"), r#"["a!", "b!", "c!?"]"#);
        let copy = l.clone();
        assert_eq!(copy, l);
        assert!(!copy.contains_node(l.first().unwrap()));
        let mut it = l.into_iter();
        assert_eq!(it.next_back().as_deref(), Some("c!?"));
        assert_eq!(it.next().as_deref(), Some("a!"));
        assert_eq!(it.len(), 1);
        let std_list: std::collections::LinkedList<i32> = LinkedList::from([1, 2]).into();
        assert_eq!(LinkedList::from(std_list), LinkedList::from([1, 2]));
    }

    #[test]
    fn interleaved_operations_match_a_model() {
        // A small deterministic fuzz against VecDeque.
        let mut list = LinkedList::new();
        let mut model = std::collections::VecDeque::new();
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        for i in 0..if cfg!(miri) { 300 } else { 5_000 } {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            match seed % 6 {
                0 | 1 => {
                    list.add_last(i);
                    model.push_back(i);
                }
                2 => {
                    list.add_first(i);
                    model.push_front(i);
                }
                3 => assert_eq!(list.remove_first().ok(), model.pop_front()),
                4 => assert_eq!(list.remove_last().ok(), model.pop_back()),
                _ => {
                    if let Some(node) = list.nodes().nth((seed as usize >> 8) % (model.len() + 1)) {
                        let pos = (seed as usize >> 8) % (model.len() + 1);
                        assert_eq!(list.remove_node(node).unwrap(), model.remove(pos).unwrap());
                    }
                }
            }
            assert_eq!(list.count(), model.len());
        }
        assert!(list.iter().eq(model.iter()));
        assert!(list.iter().rev().eq(model.iter().rev()));
    }
}
