//! `ImmutableStack<T>` and `ImmutableQueue<T>`.

use crate::errors::empty_instance;
use rustnet_system::Result;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::iter::FusedIterator;
use std::sync::{Arc, OnceLock};

struct Node<T> {
    value: T,
    next: Option<Arc<Node<T>>>,
}

/// `ImmutableStack<T>`: a persistent LIFO stack (a shared singly linked
/// list). `push`, `pop` and `peek` are O(1) and never copy elements; every
/// version shares its tail with the versions it came from.
///
/// ```
/// use rustnet_collections_immutable::ImmutableStack;
///
/// let empty = ImmutableStack::empty();
/// let one = empty.push(1);
/// let two = one.push(2);
/// assert_eq!(two.peek().unwrap(), &2);
/// assert_eq!(two.pop().unwrap(), one);
/// assert!(empty.pop().is_err()); // InvalidOperationException
/// assert_eq!(two.iter().copied().collect::<Vec<_>>(), [2, 1]);
/// ```
pub struct ImmutableStack<T> {
    head: Option<Arc<Node<T>>>,
}

impl<T> Clone for ImmutableStack<T> {
    fn clone(&self) -> Self {
        Self { head: self.head.clone() }
    }
}

impl<T> Default for ImmutableStack<T> {
    fn default() -> Self {
        Self::empty()
    }
}

impl<T> ImmutableStack<T> {
    /// `ImmutableStack<T>.Empty`
    pub const fn empty() -> Self {
        Self { head: None }
    }

    /// `ImmutableStack.Create(item)`
    pub fn create(item: T) -> Self {
        Self::empty().push(item)
    }

    /// `ImmutableStack.CreateRange(items)`: pushes the items in order, so the
    /// last one ends up on top.
    pub fn create_range(items: impl IntoIterator<Item = T>) -> Self {
        let mut stack = Self::empty();
        for item in items {
            stack = stack.push(item);
        }
        stack
    }

    /// `IsEmpty`
    pub fn is_empty(&self) -> bool {
        self.head.is_none()
    }

    /// `Push(value)`
    #[must_use = "an immutable stack is never changed in place; use the returned stack"]
    pub fn push(&self, value: T) -> Self {
        Self { head: Some(Arc::new(Node { value, next: self.head.clone() })) }
    }

    /// `Peek()`: fails with `InvalidOperationException` on an empty stack.
    pub fn peek(&self) -> Result<&T> {
        self.head.as_ref().map(|n| &n.value).ok_or_else(empty_instance)
    }

    /// `Pop()`: the stack without its top. Fails with
    /// `InvalidOperationException` on an empty stack.
    pub fn pop(&self) -> Result<Self> {
        let head = self.head.as_ref().ok_or_else(empty_instance)?;
        Ok(Self { head: head.next.clone() })
    }

    /// `Pop(out value)`: the top value and the stack without it.
    pub fn pop_value(&self) -> Result<(T, Self)>
    where
        T: Clone,
    {
        let head = self.head.as_ref().ok_or_else(empty_instance)?;
        Ok((head.value.clone(), Self { head: head.next.clone() }))
    }

    /// `Clear()`: the empty stack.
    #[must_use = "an immutable stack is never changed in place; use the returned stack"]
    pub fn clear(&self) -> Self {
        Self::empty()
    }

    /// Enumerates from the top down.
    pub fn iter(&self) -> StackIter<'_, T> {
        StackIter { next: self.head.as_deref() }
    }

    /// The stack in reverse order (bottom element on top). O(n).
    #[must_use]
    pub fn reverse(&self) -> Self
    where
        T: Clone,
    {
        Self::create_range(self.iter().cloned())
    }
}

impl<T> Drop for ImmutableStack<T> {
    /// Drops long chains iteratively: the default recursive drop of a
    /// million-node list would overflow the thread's stack. `Arc::into_inner`
    /// guarantees that exactly one of several threads dropping stacks that
    /// share a tail takes ownership of each node, so no drop ever recurses.
    fn drop(&mut self) {
        let mut next = self.head.take();
        while let Some(node) = next {
            next = Arc::into_inner(node).and_then(|mut node| node.next.take());
        }
    }
}

/// Borrowing iterator over an [`ImmutableStack`], top first.
pub struct StackIter<'a, T> {
    next: Option<&'a Node<T>>,
}

impl<T> Clone for StackIter<'_, T> {
    fn clone(&self) -> Self {
        Self { next: self.next }
    }
}

impl<'a, T> Iterator for StackIter<'a, T> {
    type Item = &'a T;
    fn next(&mut self) -> Option<&'a T> {
        let node = self.next?;
        self.next = node.next.as_deref();
        Some(&node.value)
    }
}

impl<T> FusedIterator for StackIter<'_, T> {}

impl<'a, T> IntoIterator for &'a ImmutableStack<T> {
    type Item = &'a T;
    type IntoIter = StackIter<'a, T>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<T> FromIterator<T> for ImmutableStack<T> {
    /// Pushes the items in order (the last one ends up on top).
    fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> Self {
        Self::create_range(iter)
    }
}

impl<T: fmt::Debug> fmt::Debug for ImmutableStack<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

impl<T: PartialEq> PartialEq for ImmutableStack<T> {
    fn eq(&self, other: &Self) -> bool {
        self.iter().eq(other.iter())
    }
}
impl<T: Eq> Eq for ImmutableStack<T> {}

impl<T: Hash> Hash for ImmutableStack<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        for v in self.iter() {
            v.hash(state);
        }
    }
}

/// `ImmutableQueue<T>`: a persistent FIFO queue, built like .NET's from two
/// immutable stacks (a front stack to dequeue from and a reversed back stack
/// to enqueue onto). `enqueue` and `peek` are O(1); `dequeue` is amortized
/// O(1), also when the same version is dequeued many times: like .NET, each
/// queue caches its reversed back stack. (That cache is interior mutability,
/// so unlike the other immutable collections the queue is invariant in `T`.)
///
/// ```
/// use rustnet_collections_immutable::ImmutableQueue;
///
/// let q = ImmutableQueue::empty().enqueue(1).enqueue(2).enqueue(3);
/// assert_eq!(q.peek().unwrap(), &1);
/// let rest = q.dequeue().unwrap();
/// assert_eq!(rest.iter().copied().collect::<Vec<_>>(), [2, 3]);
/// assert_eq!(q.iter().count(), 3); // q itself is unchanged
/// ```
pub struct ImmutableQueue<T> {
    /// Invariant: `forwards` is empty only if the whole queue is empty.
    forwards: ImmutableStack<T>,
    backwards: ImmutableStack<T>,
    /// `backwards` reversed, computed once per instance (as .NET caches
    /// `BackwardsReversed`), so dequeuing the same version repeatedly costs
    /// one reversal, not one per call.
    backwards_reversed: OnceLock<ImmutableStack<T>>,
}

impl<T> Clone for ImmutableQueue<T> {
    fn clone(&self) -> Self {
        Self {
            forwards: self.forwards.clone(),
            backwards: self.backwards.clone(),
            backwards_reversed: self.backwards_reversed.clone(),
        }
    }
}

impl<T> Default for ImmutableQueue<T> {
    fn default() -> Self {
        Self::empty()
    }
}

impl<T> ImmutableQueue<T> {
    /// `ImmutableQueue<T>.Empty`
    pub const fn empty() -> Self {
        Self::from_stacks(ImmutableStack::empty(), ImmutableStack::empty())
    }

    const fn from_stacks(forwards: ImmutableStack<T>, backwards: ImmutableStack<T>) -> Self {
        Self { forwards, backwards, backwards_reversed: OnceLock::new() }
    }

    /// `IsEmpty`
    pub fn is_empty(&self) -> bool {
        self.forwards.is_empty()
    }

    /// `Peek()`: fails with `InvalidOperationException` on an empty queue.
    pub fn peek(&self) -> Result<&T> {
        self.forwards.peek()
    }

    /// `Clear()`: the empty queue.
    #[must_use = "an immutable queue is never changed in place; use the returned queue"]
    pub fn clear(&self) -> Self {
        Self::empty()
    }

    /// Enumerates from the front.
    pub fn iter(&self) -> QueueIter<'_, T> {
        QueueIter { forwards: self.forwards.iter(), backwards: self.backwards.iter().collect::<Vec<_>>() }
    }
}

impl<T: Clone> ImmutableQueue<T> {
    /// `ImmutableQueue.Create(item)`
    pub fn create(item: T) -> Self {
        Self::empty().enqueue(item)
    }

    /// `ImmutableQueue.CreateRange(items)`
    pub fn create_range(items: impl IntoIterator<Item = T>) -> Self {
        // Build the front stack directly so the first dequeue is O(1).
        let items: Vec<T> = items.into_iter().collect();
        Self::from_stacks(ImmutableStack::create_range(items.into_iter().rev()), ImmutableStack::empty())
    }

    /// `Enqueue(value)`
    #[must_use = "an immutable queue is never changed in place; use the returned queue"]
    pub fn enqueue(&self, value: T) -> Self {
        if self.is_empty() {
            Self::from_stacks(ImmutableStack::create(value), ImmutableStack::empty())
        } else {
            Self::from_stacks(self.forwards.clone(), self.backwards.push(value))
        }
    }

    /// `Dequeue()`: the queue without its front. Fails with
    /// `InvalidOperationException` on an empty queue.
    pub fn dequeue(&self) -> Result<Self> {
        let forwards = self.forwards.pop()?;
        Ok(if !forwards.is_empty() {
            let mut next = Self::from_stacks(forwards, self.backwards.clone());
            // Same back stack, so the same reversal.
            next.backwards_reversed = self.backwards_reversed.clone();
            next
        } else if self.backwards.is_empty() {
            Self::empty()
        } else {
            let reversed = self.backwards_reversed.get_or_init(|| self.backwards.reverse());
            Self::from_stacks(reversed.clone(), ImmutableStack::empty())
        })
    }

    /// `Dequeue(out value)`: the front value and the queue without it.
    pub fn dequeue_value(&self) -> Result<(T, Self)> {
        let value = self.peek()?.clone();
        Ok((value, self.dequeue()?))
    }
}

/// Borrowing iterator over an [`ImmutableQueue`], front first.
pub struct QueueIter<'a, T> {
    forwards: StackIter<'a, T>,
    /// The back stack, top (newest) first; yielded from the end.
    backwards: Vec<&'a T>,
}

impl<'a, T> Iterator for QueueIter<'a, T> {
    type Item = &'a T;
    fn next(&mut self) -> Option<&'a T> {
        self.forwards.next().or_else(|| self.backwards.pop())
    }
}

impl<T> FusedIterator for QueueIter<'_, T> {}

impl<'a, T> IntoIterator for &'a ImmutableQueue<T> {
    type Item = &'a T;
    type IntoIter = QueueIter<'a, T>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<T: Clone> FromIterator<T> for ImmutableQueue<T> {
    fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> Self {
        Self::create_range(iter)
    }
}

impl<T: fmt::Debug> fmt::Debug for ImmutableQueue<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

impl<T: PartialEq> PartialEq for ImmutableQueue<T> {
    fn eq(&self, other: &Self) -> bool {
        self.iter().eq(other.iter())
    }
}
impl<T: Eq> Eq for ImmutableQueue<T> {}

#[cfg(test)]
mod tests {
    use super::*;
    use rustnet_system::ExceptionKind;

    #[test]
    fn stack() {
        let s: ImmutableStack<i32> = (1..=3).collect();
        assert_eq!(s.peek().unwrap(), &3);
        let (top, rest) = s.pop_value().unwrap();
        assert_eq!(top, 3);
        assert_eq!(rest.iter().copied().collect::<Vec<_>>(), [2, 1]);
        assert_eq!(s.reverse().iter().copied().collect::<Vec<_>>(), [1, 2, 3]);
        assert_eq!(format!("{s:?}"), "[3, 2, 1]");
        assert!(s.clear().is_empty());
        let empty = ImmutableStack::<i32>::empty();
        let err = empty.peek().unwrap_err();
        assert!(err.is(&ExceptionKind::InvalidOperationException));
        assert_eq!(err.message(), "This operation does not apply to an empty instance.");
        assert!(empty.pop().is_err() && empty.pop_value().is_err());
        assert_eq!(ImmutableStack::create(1), ImmutableStack::create_range([1]));
    }

    #[test]
    fn long_stacks_drop_without_overflow() {
        let n = if cfg!(miri) { 1_000 } else { 1_000_000 };
        let s = ImmutableStack::create_range(0..n);
        let shared = s.pop().unwrap();
        drop(s);
        assert_eq!(shared.peek().unwrap(), &(n - 2));
        drop(shared);
    }

    #[test]
    fn queue_matches_a_model() {
        let mut q = ImmutableQueue::empty();
        let mut model = std::collections::VecDeque::new();
        let mut versions = Vec::new();
        for i in 0..if cfg!(miri) { 200 } else { 2_000 } {
            if i % 3 == 2 {
                match q.dequeue_value() {
                    Ok((v, rest)) => {
                        assert_eq!(Some(v), model.pop_front());
                        q = rest;
                    }
                    Err(e) => {
                        assert!(e.is(&ExceptionKind::InvalidOperationException));
                        assert!(model.is_empty());
                    }
                }
            } else {
                q = q.enqueue(i);
                model.push_back(i);
            }
            assert!(q.iter().eq(model.iter()));
            versions.push((q.clone(), model.clone()));
        }
        // Old versions are untouched.
        for (q, model) in versions {
            assert!(q.iter().eq(model.iter()));
        }
    }

    #[test]
    fn dequeuing_one_version_repeatedly_reverses_once() {
        let n = if cfg!(miri) { 100 } else { 100_000 };
        let q = (0..n).fold(ImmutableQueue::create(-1), |q, i| q.enqueue(i));
        let start = std::time::Instant::now();
        for _ in 0..1_000 {
            assert_eq!(q.dequeue().unwrap().peek().unwrap(), &0);
        }
        // One O(n) reversal, not a thousand of them.
        if !cfg!(miri) && !cfg!(debug_assertions) {
            assert!(start.elapsed() < std::time::Duration::from_secs(1));
        }
        assert!(q.backwards_reversed.get().is_some());
    }

    #[test]
    fn queue_basics() {
        let q = ImmutableQueue::create_range([1, 2, 3]);
        assert_eq!(q.peek().unwrap(), &1);
        assert_eq!(q, [1, 2, 3].into_iter().collect());
        assert_eq!(format!("{q:?}"), "[1, 2, 3]");
        assert!(q.clear().is_empty());
        assert!(ImmutableQueue::<i32>::empty().dequeue().is_err());
        assert_eq!(ImmutableQueue::create(5).dequeue().unwrap(), ImmutableQueue::empty());
    }

    #[test]
    fn thread_safe() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<ImmutableStack<String>>();
        assert_send_sync::<ImmutableQueue<String>>();
    }
}
