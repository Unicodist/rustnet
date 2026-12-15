//! `System.Collections.Generic.PriorityQueue<TElement, TPriority>`

use crate::{DefaultComparer, IComparer};
use rustnet_system::{Exception, Result};
use std::cmp::Ordering;
use std::fmt;
use std::mem::{ManuallyDrop, swap};
use std::ptr;

/// .NET's `PriorityQueue` is a quaternary (4-ary) min-heap: shallower than a
/// binary heap, so dequeues touch fewer cache lines.
const LOG2_ARITY: usize = 2;
const ARITY: usize = 1 << LOG2_ARITY;

fn empty_queue() -> Exception {
    Exception::invalid_operation("Queue empty.")
}

#[inline]
fn parent(index: usize) -> usize {
    (index - 1) >> LOG2_ARITY
}

#[inline]
fn first_child(index: usize) -> usize {
    (index << LOG2_ARITY) + 1
}

/// `PriorityQueue<TElement, TPriority>`: elements dequeued in priority order,
/// lowest priority first.
///
/// Like .NET it is an array-backed 4-ary min-heap: `enqueue` and `dequeue`
/// are O(log n), `peek` is O(1), building from an iterator is O(n). Elements
/// with equal priority come out in no particular order. The priority order
/// comes from `C`, an [`IComparer`] that defaults to the natural order of
/// `P`; any `Fn(&P, &P) -> Ordering` closure works too.
///
/// ```
/// use rustnet_collections::PriorityQueue;
///
/// let mut queue = PriorityQueue::new();
/// queue.enqueue("write docs", 3);
/// queue.enqueue("fix bug", 1);
/// queue.enqueue("review", 2);
/// assert_eq!(queue.peek().unwrap(), &"fix bug");
/// assert_eq!(queue.try_dequeue(), Some(("fix bug", 1)));
/// assert_eq!(queue.dequeue().unwrap(), "review");
/// assert_eq!(queue.count(), 1);
/// ```
#[derive(Clone)]
pub struct PriorityQueue<E, P, C = DefaultComparer> {
    nodes: Vec<(E, P)>,
    comparer: C,
}

impl<E, P: Ord> PriorityQueue<E, P> {
    /// `new PriorityQueue<TElement, TPriority>()`
    pub fn new() -> Self {
        Self::with_comparer(DefaultComparer)
    }

    /// `new PriorityQueue<TElement, TPriority>(initialCapacity)`
    pub fn with_capacity(initial_capacity: usize) -> Self {
        Self::with_capacity_and_comparer(initial_capacity, DefaultComparer)
    }
}

impl<E, P: Ord> Default for PriorityQueue<E, P> {
    fn default() -> Self {
        Self::new()
    }
}

impl<E, P, C: IComparer<P>> PriorityQueue<E, P, C> {
    /// `new PriorityQueue<TElement, TPriority>(comparer)`
    pub fn with_comparer(comparer: C) -> Self {
        Self { nodes: Vec::new(), comparer }
    }

    /// `new PriorityQueue<TElement, TPriority>(initialCapacity, comparer)`
    pub fn with_capacity_and_comparer(initial_capacity: usize, comparer: C) -> Self {
        Self { nodes: Vec::with_capacity(initial_capacity), comparer }
    }

    /// `new PriorityQueue<TElement, TPriority>(items, comparer)`: builds the
    /// heap in O(n).
    pub fn from_items_with_comparer(items: impl IntoIterator<Item = (E, P)>, comparer: C) -> Self {
        let mut queue = Self { nodes: items.into_iter().collect(), comparer };
        queue.heapify();
        queue
    }

    /// `Count`
    pub fn count(&self) -> usize {
        self.nodes.len()
    }

    /// `Capacity`
    pub fn capacity(&self) -> usize {
        self.nodes.capacity()
    }

    /// `Comparer`
    pub fn comparer(&self) -> &C {
        &self.comparer
    }

    /// `UnorderedItems`: the `(element, priority)` pairs in heap order.
    pub fn unordered_items(&self) -> &[(E, P)] {
        &self.nodes
    }

    /// Consumes the queue, returning its pairs in heap order.
    pub fn into_unordered_items(self) -> Vec<(E, P)> {
        self.nodes
    }

    /// `Enqueue(element, priority)`
    pub fn enqueue(&mut self, element: E, priority: P) {
        self.nodes.push((element, priority));
        self.sift_up(self.nodes.len() - 1);
    }

    /// `Peek()`: the lowest-priority element. Fails with
    /// `InvalidOperationException` if the queue is empty.
    pub fn peek(&self) -> Result<&E> {
        self.nodes.first().map(|(e, _)| e).ok_or_else(empty_queue)
    }

    /// `TryPeek(out element, out priority)`
    pub fn try_peek(&self) -> Option<(&E, &P)> {
        self.nodes.first().map(|(e, p)| (e, p))
    }

    /// `Dequeue()`: removes and returns the lowest-priority element. Fails
    /// with `InvalidOperationException` if the queue is empty.
    pub fn dequeue(&mut self) -> Result<E> {
        self.try_dequeue().map(|(e, _)| e).ok_or_else(empty_queue)
    }

    /// `TryDequeue(out element, out priority)`
    pub fn try_dequeue(&mut self) -> Option<(E, P)> {
        let mut last = self.nodes.pop()?;
        if !self.nodes.is_empty() {
            swap(&mut last, &mut self.nodes[0]);
            self.sift_down(0);
        }
        Some(last)
    }

    /// `EnqueueDequeue(element, priority)`: enqueues, then dequeues, more
    /// efficiently than the two calls. Returns the new element itself when
    /// its priority is not greater than the current minimum.
    pub fn enqueue_dequeue(&mut self, element: E, priority: P) -> E {
        match self.nodes.first_mut() {
            Some(root) if self.comparer.compare(&priority, &root.1) == Ordering::Greater => {
                let (old, _) = std::mem::replace(root, (element, priority));
                self.sift_down(0);
                old
            }
            _ => element,
        }
    }

    /// `DequeueEnqueue(element, priority)`: dequeues, then enqueues, more
    /// efficiently than the two calls. Fails with `InvalidOperationException`
    /// if the queue is empty.
    pub fn dequeue_enqueue(&mut self, element: E, priority: P) -> Result<E> {
        let root = self.nodes.first_mut().ok_or_else(empty_queue)?;
        let (old, _) = std::mem::replace(root, (element, priority));
        self.sift_down(0);
        Ok(old)
    }

    /// `EnqueueRange(items)`: builds the heap in O(n) when the queue was
    /// empty (as .NET does), otherwise sifts each item in. If the iterator
    /// panics, the items enqueued so far stay in a valid heap.
    pub fn enqueue_range(&mut self, items: impl IntoIterator<Item = (E, P)>) {
        if self.nodes.is_empty() {
            let mut items: Vec<(E, P)> = items.into_iter().collect();
            self.nodes.append(&mut items);
            self.heapify();
        } else {
            let items = items.into_iter();
            self.nodes.reserve(items.size_hint().0);
            for (element, priority) in items {
                self.enqueue(element, priority);
            }
        }
    }

    /// `EnqueueRange(elements, priority)`: enqueues every element with the
    /// same priority.
    pub fn enqueue_range_with_priority(&mut self, elements: impl IntoIterator<Item = E>, priority: P)
    where
        P: Clone,
    {
        self.enqueue_range(elements.into_iter().map(|e| (e, priority.clone())));
    }

    /// `Clear()`
    pub fn clear(&mut self) {
        self.nodes.clear();
    }

    /// `EnsureCapacity(capacity)`: returns the new capacity.
    pub fn ensure_capacity(&mut self, capacity: usize) -> usize {
        self.nodes.reserve(capacity.saturating_sub(self.nodes.len()));
        self.nodes.capacity()
    }

    /// `TrimExcess()`
    pub fn trim_excess(&mut self) {
        self.nodes.shrink_to_fit();
    }

    /// `Remove(element, out removedElement, out priority)` (.NET 9): removes
    /// the first element (in heap order) for which `matches` returns `true`.
    /// O(n).
    pub fn remove_where(&mut self, mut matches: impl FnMut(&E) -> bool) -> Option<(E, P)> {
        let index = self.nodes.iter().position(|(e, _)| matches(e))?;
        let last = self.nodes.len() - 1;
        if index == last {
            return self.nodes.pop();
        }
        self.nodes.swap(index, last);
        let removed = self.nodes.pop()?;
        // The moved-in node may belong above or below the hole.
        if self.comparer.compare(&self.nodes[index].1, &removed.1) == Ordering::Less {
            self.sift_up(index);
        } else {
            self.sift_down(index);
        }
        Some(removed)
    }

    /// `Remove(element, out removedElement, out priority)` (.NET 9) with the
    /// default equality comparer.
    pub fn remove(&mut self, element: &E) -> Option<(E, P)>
    where
        E: PartialEq,
    {
        self.remove_where(|e| e == element)
    }

    fn heapify(&mut self) {
        let len = self.nodes.len();
        if len > 1 {
            for i in (0..=parent(len - 1)).rev() {
                self.sift_down(i);
            }
        }
    }

    fn sift_up(&mut self, index: usize) {
        // SAFETY: `index` is in bounds for every caller.
        let mut hole = unsafe { Hole::new(&mut self.nodes, index) };
        while hole.pos() > 0 {
            let p = parent(hole.pos());
            // SAFETY: `p < hole.pos()`, so it is in bounds and not the hole.
            if self.comparer.compare(&hole.element().1, unsafe { &hole.get(p).1 }) != Ordering::Less {
                break;
            }
            // SAFETY: as above.
            unsafe { hole.move_to(p) };
        }
    }

    fn sift_down(&mut self, index: usize) {
        let len = self.nodes.len();
        // SAFETY: `index` is in bounds for every caller.
        let mut hole = unsafe { Hole::new(&mut self.nodes, index) };
        loop {
            let first = first_child(hole.pos());
            if first >= len {
                break;
            }
            let end = first.saturating_add(ARITY).min(len);
            let mut min = first;
            for child in first + 1..end {
                // SAFETY: children are in `first..len`, never the hole.
                if self.comparer.compare(unsafe { &hole.get(child).1 }, unsafe { &hole.get(min).1 }) == Ordering::Less {
                    min = child;
                }
            }
            // SAFETY: `min` is a child in bounds.
            if self.comparer.compare(&hole.element().1, unsafe { &hole.get(min).1 }) != Ordering::Greater {
                break;
            }
            // SAFETY: as above.
            unsafe { hole.move_to(min) };
        }
    }
}

impl<E: fmt::Debug, P: fmt::Debug, C> fmt::Debug for PriorityQueue<E, P, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PriorityQueue").field("count", &self.nodes.len()).field("unordered_items", &self.nodes).finish()
    }
}

impl<E, P: Ord> FromIterator<(E, P)> for PriorityQueue<E, P> {
    /// `new PriorityQueue<TElement, TPriority>(items)`: builds the heap in O(n).
    fn from_iter<I: IntoIterator<Item = (E, P)>>(iter: I) -> Self {
        Self::from_items_with_comparer(iter, DefaultComparer)
    }
}

impl<E, P, C: IComparer<P>> Extend<(E, P)> for PriorityQueue<E, P, C> {
    fn extend<I: IntoIterator<Item = (E, P)>>(&mut self, iter: I) {
        self.enqueue_range(iter);
    }
}

impl<E, P: Ord, const N: usize> From<[(E, P); N]> for PriorityQueue<E, P> {
    fn from(items: [(E, P); N]) -> Self {
        items.into_iter().collect()
    }
}

/// A hole in a slice: an element temporarily moved out so sifting moves each
/// displaced element once instead of swapping. On drop (including during a
/// panic in the comparer) the element is written back into the hole, so the
/// slice is always fully initialized. This is the technique `std`'s
/// `BinaryHeap` uses.
struct Hole<'a, T> {
    data: &'a mut [T],
    element: ManuallyDrop<T>,
    pos: usize,
}

impl<'a, T> Hole<'a, T> {
    /// # Safety
    /// `pos` must be in bounds.
    unsafe fn new(data: &'a mut [T], pos: usize) -> Self {
        debug_assert!(pos < data.len());
        // SAFETY: `pos` is in bounds; the duplicate is never dropped because
        // `Drop` writes `element` back over it.
        let element = unsafe { ptr::read(data.get_unchecked(pos)) };
        Hole { data, element: ManuallyDrop::new(element), pos }
    }

    fn pos(&self) -> usize {
        self.pos
    }

    fn element(&self) -> &T {
        &self.element
    }

    /// # Safety
    /// `index` must be in bounds and not equal to `pos`.
    unsafe fn get(&self, index: usize) -> &T {
        debug_assert!(index != self.pos && index < self.data.len());
        // SAFETY: guaranteed by the caller.
        unsafe { self.data.get_unchecked(index) }
    }

    /// Moves the element at `index` into the hole; the hole moves to `index`.
    ///
    /// # Safety
    /// `index` must be in bounds and not equal to `pos`.
    unsafe fn move_to(&mut self, index: usize) {
        debug_assert!(index != self.pos && index < self.data.len());
        // SAFETY: both indices are in bounds and distinct.
        unsafe {
            let ptr = self.data.as_mut_ptr();
            ptr::copy_nonoverlapping(ptr.add(index), ptr.add(self.pos), 1);
        }
        self.pos = index;
    }
}

impl<T> Drop for Hole<'_, T> {
    fn drop(&mut self) {
        // SAFETY: `pos` is in bounds and holds a bitwise duplicate that is
        // overwritten without being dropped.
        unsafe {
            let pos = self.pos;
            ptr::copy_nonoverlapping(&*self.element, self.data.get_unchecked_mut(pos), 1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustnet_system::ExceptionKind;

    fn drain<E, P, C: IComparer<P>>(q: &mut PriorityQueue<E, P, C>) -> Vec<E> {
        std::iter::from_fn(|| q.try_dequeue().map(|(e, _)| e)).collect()
    }

    #[test]
    fn empty_queue_errors() {
        let mut q: PriorityQueue<&str, i32> = PriorityQueue::new();
        let err = q.dequeue().unwrap_err();
        assert!(err.is(&ExceptionKind::InvalidOperationException));
        assert_eq!(err.message(), "Queue empty.");
        assert!(q.peek().is_err());
        assert!(q.dequeue_enqueue("a", 1).is_err());
        assert_eq!(q.try_peek(), None);
        assert_eq!(q.enqueue_dequeue("a", 1), "a");
        assert_eq!(q.count(), 0);
    }

    #[test]
    fn dequeues_in_priority_order() {
        let mut q = PriorityQueue::with_capacity(4);
        for (i, p) in [5, 3, 8, 1, 9, 2, 7, 4, 6, 0].into_iter().enumerate() {
            q.enqueue(i, p);
        }
        assert_eq!(q.try_peek(), Some((&9, &0)));
        let priorities: Vec<i32> = std::iter::from_fn(|| q.try_dequeue().map(|(_, p)| p)).collect();
        assert_eq!(priorities, (0..10).collect::<Vec<_>>());
    }

    #[test]
    fn custom_comparer_and_combined_ops() {
        let mut q = PriorityQueue::with_comparer(|a: &u32, b: &u32| b.cmp(a));
        q.enqueue_range([("a", 1), ("b", 5), ("c", 3)]);
        // Max-heap: "b" is the root; enqueue_dequeue with a higher priority
        // returns the new element straight away.
        assert_eq!(q.enqueue_dequeue("z", 10), "z");
        assert_eq!(q.enqueue_dequeue("d", 2), "b");
        assert_eq!(q.dequeue_enqueue("e", 0).unwrap(), "c");
        assert_eq!(drain(&mut q), ["d", "a", "e"]);
    }

    #[test]
    fn range_with_priority_remove_and_capacity() {
        let mut q: PriorityQueue<char, i32> = [('x', 2), ('y', 1)].into();
        q.enqueue_range_with_priority(['a', 'b'], 0);
        assert_eq!(q.count(), 4);
        assert_eq!(q.remove(&'y'), Some(('y', 1)));
        assert_eq!(q.remove(&'q'), None);
        assert_eq!(q.remove_where(|e| *e == 'x'), Some(('x', 2)));
        let mut rest = drain(&mut q);
        rest.sort();
        assert_eq!(rest, ['a', 'b']);
        assert!(q.ensure_capacity(100) >= 100);
        q.trim_excess();
        assert_eq!(q.capacity(), 0);
    }

    #[test]
    fn a_panicking_iterator_leaves_a_valid_heap() {
        use std::panic::{AssertUnwindSafe, catch_unwind};
        let mut q = PriorityQueue::new();
        q.enqueue("a", 5);
        let result = catch_unwind(AssertUnwindSafe(|| {
            q.enqueue_range((0..3).map(|i| if i == 2 { panic!("iterator failed") } else { ("x", 0) }))
        }));
        assert!(result.is_err());
        assert_eq!(q.count(), 3);
        assert_eq!(q.try_peek(), Some((&"x", &0)));
        let mut empty: PriorityQueue<&str, i32> = PriorityQueue::new();
        let result = catch_unwind(AssertUnwindSafe(|| {
            empty.enqueue_range((0..3).map(|i| if i == 2 { panic!("iterator failed") } else { ("x", i) }))
        }));
        assert!(result.is_err());
        assert_eq!(empty.count(), 0);
    }

    #[test]
    fn matches_a_sorted_model_under_random_ops() {
        let mut q = PriorityQueue::new();
        let mut model: Vec<u64> = Vec::new();
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        for i in 0..if cfg!(miri) { 300u64 } else { 20_000 } {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let p = seed % 1000;
            match seed % 7 {
                0..=2 => {
                    q.enqueue(i, p);
                    model.push(p);
                }
                3 => {
                    model.sort_unstable();
                    let got = q.try_dequeue().map(|(_, p)| p);
                    assert_eq!(got, (!model.is_empty()).then(|| model.remove(0)));
                }
                4 => {
                    if !model.is_empty() {
                        model.sort_unstable();
                        let got = q.dequeue_enqueue(i, p).ok();
                        assert!(got.is_some());
                        model[0] = p;
                    }
                }
                5 => {
                    model.sort_unstable();
                    q.enqueue_dequeue(i, p);
                    if model.first().is_some_and(|&m| p > m) {
                        model[0] = p;
                    }
                }
                _ => {
                    let target = q.unordered_items().get((p as usize) % (q.count() + 1)).map(|n| n.0);
                    if let Some(t) = target {
                        let (_, rp) = q.remove(&t).unwrap();
                        let pos = model.iter().position(|&m| m == rp).unwrap();
                        model.swap_remove(pos);
                    }
                }
            }
            assert_eq!(q.count(), model.len());
            assert_eq!(q.try_peek().map(|(_, p)| *p), model.iter().min().copied());
        }
        let from_iter: PriorityQueue<u64, u64> = q.unordered_items().iter().copied().collect();
        let mut a: Vec<_> = std::iter::from_fn({
            let mut q = from_iter;
            move || q.try_dequeue().map(|(_, p)| p)
        })
        .collect();
        let mut b = model.clone();
        b.sort_unstable();
        a.sort_unstable();
        assert_eq!(a, b);
    }

    #[test]
    fn a_panicking_comparer_leaves_the_heap_intact() {
        use std::panic::{AssertUnwindSafe, catch_unwind};
        use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};
        static CALLS: AtomicUsize = AtomicUsize::new(0);
        let cmp = |a: &i32, b: &i32| {
            if CALLS.fetch_add(1, AtomicOrdering::Relaxed) == 20 {
                panic!("comparer failed");
            }
            a.cmp(b)
        };
        let mut q = PriorityQueue::with_comparer(cmp);
        let result = catch_unwind(AssertUnwindSafe(|| {
            for i in 0..100 {
                q.enqueue(String::from("value"), 100 - i);
            }
        }));
        assert!(result.is_err());
        // Every element is still owned exactly once (Miri checks for leaks
        // and double drops here).
        assert!(q.count() > 0);
        assert!(q.unordered_items().iter().all(|(s, _)| s == "value"));
    }
}
