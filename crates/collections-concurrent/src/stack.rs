//! `System.Collections.Concurrent.ConcurrentStack<T>`

use crate::IProducerConsumerCollection;
use crate::sync::Mutex;
use std::fmt;

/// `ConcurrentStack<T>`: a thread-safe LIFO stack.
///
/// A stack has a single hot spot (its top), so every lock-free design
/// serializes on one atomic anyway; a short critical section around a `Vec`
/// is as fast in practice, never allocates per push, and makes
/// `push_range`/`try_pop_range` truly atomic, as .NET promises.
///
/// ```
/// use rustnet_collections_concurrent::ConcurrentStack;
///
/// let stack = ConcurrentStack::new();
/// stack.push(1);
/// stack.push_range([2, 3, 4]);
/// assert_eq!(stack.try_peek(), Some(4));
/// assert_eq!(stack.try_pop_range(2), [4, 3]);
/// assert_eq!(stack.try_pop(), Some(2));
/// assert_eq!(stack.count(), 1);
/// ```
pub struct ConcurrentStack<T> {
    items: Mutex<Vec<T>>,
}

impl<T> Default for ConcurrentStack<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> ConcurrentStack<T> {
    /// `new ConcurrentStack<T>()`
    pub fn new() -> Self {
        Self { items: Mutex::new(Vec::new()) }
    }

    /// `Count`
    pub fn count(&self) -> usize {
        self.items.lock().len()
    }

    /// `IsEmpty`
    pub fn is_empty(&self) -> bool {
        self.items.lock().is_empty()
    }

    /// `Push(item)`
    pub fn push(&self, item: T) {
        self.items.lock().push(item);
    }

    /// `PushRange(items)`: pushes all items atomically, in order (the last
    /// one ends up on top). Collects first so the lock is held only for the
    /// copy.
    pub fn push_range(&self, items: impl IntoIterator<Item = T>) {
        let mut batch: Vec<T> = items.into_iter().collect();
        self.items.lock().append(&mut batch);
    }

    /// `TryPop(out result)`
    pub fn try_pop(&self) -> Option<T> {
        self.items.lock().pop()
    }

    /// `TryPopRange(items, 0, count)`: pops up to `count` items atomically,
    /// top first.
    pub fn try_pop_range(&self, count: usize) -> Vec<T> {
        let mut items = self.items.lock();
        let start = items.len().saturating_sub(count);
        let mut popped = items.split_off(start);
        drop(items);
        popped.reverse();
        popped
    }

    /// `TryPeek(out result)`: a clone of the top item.
    pub fn try_peek(&self) -> Option<T>
    where
        T: Clone,
    {
        self.items.lock().last().cloned()
    }

    /// `Clear()`
    pub fn clear(&self) {
        // Drop the items outside the lock.
        let items = std::mem::take(&mut *self.items.lock());
        drop(items);
    }

    /// `ToArray()`: a moment-in-time copy, top first.
    pub fn to_array(&self) -> Vec<T>
    where
        T: Clone,
    {
        let mut items = self.items.lock().clone();
        items.reverse();
        items
    }
}

impl<T> IProducerConsumerCollection<T> for ConcurrentStack<T> {
    fn try_add(&self, item: T) -> Result<(), T> {
        self.push(item);
        Ok(())
    }
    fn try_take(&self) -> Option<T> {
        self.try_pop()
    }
    fn count(&self) -> usize {
        ConcurrentStack::count(self)
    }
}

impl<T> FromIterator<T> for ConcurrentStack<T> {
    /// Pushes the items in order (the last one ends up on top).
    fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> Self {
        Self { items: Mutex::new(iter.into_iter().collect()) }
    }
}

impl<T> IntoIterator for ConcurrentStack<T> {
    type Item = T;
    type IntoIter = std::iter::Rev<std::vec::IntoIter<T>>;
    /// Pops everything, top first.
    fn into_iter(self) -> Self::IntoIter {
        self.items.into_inner().into_iter().rev()
    }
}

impl<T: Clone + fmt::Debug> fmt::Debug for ConcurrentStack<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.to_array()).finish()
    }
}

#[cfg(all(test, not(loom)))]
mod tests {
    use super::*;

    #[test]
    fn lifo_and_ranges() {
        let s: ConcurrentStack<i32> = (1..=3).collect();
        assert_eq!(s.to_array(), [3, 2, 1]);
        assert_eq!(format!("{s:?}"), "[3, 2, 1]");
        assert_eq!(s.try_pop_range(10), [3, 2, 1]);
        assert!(s.is_empty());
        assert_eq!(s.try_pop(), None);
        assert_eq!(s.try_peek(), None);
        s.push_range([5, 6]);
        s.clear();
        assert_eq!(s.count(), 0);
        s.push(7);
        assert_eq!(s.into_iter().collect::<Vec<_>>(), [7]);
    }

    #[test]
    fn push_range_is_atomic() {
        let s = ConcurrentStack::new();
        std::thread::scope(|scope| {
            for t in 0..4 {
                let s = &s;
                scope.spawn(move || (0..100).for_each(|_| s.push_range([t; 8])));
            }
        });
        // Every run of 8 is contiguous: ranges never interleave.
        let all = s.to_array();
        assert_eq!(all.len(), 3200);
        assert!(all.chunks(8).all(|c| c.iter().all(|x| *x == c[0])));
    }
}
