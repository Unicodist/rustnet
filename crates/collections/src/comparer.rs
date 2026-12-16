//! `IComparer<T>` and `Comparer<T>.Default`.

use std::cmp::Ordering;

/// `System.Collections.Generic.IComparer<T>`: orders two values.
///
/// Sorted collections that accept a comparer in .NET ([`SortedList`],
/// [`PriorityQueue`]) take one here as a type parameter that defaults to
/// [`DefaultComparer`]. Any `Fn(&T, &T) -> Ordering` closure (a .NET
/// `Comparison<T>` delegate) is a comparer, so a custom order is a lambda away:
///
/// ```
/// use rustnet_collections::PriorityQueue;
/// // A max-priority queue: reverse the default order.
/// let mut queue = PriorityQueue::with_comparer(|a: &i32, b: &i32| b.cmp(a));
/// queue.enqueue("low", 1);
/// queue.enqueue("high", 9);
/// assert_eq!(queue.dequeue().unwrap(), "high");
/// ```
///
/// A comparer must be a total order, consistent with itself between calls.
/// A comparer that is not leaves the collection in an unspecified (but
/// memory-safe) order, exactly as in .NET.
///
/// [`SortedList`]: crate::SortedList
/// [`PriorityQueue`]: crate::PriorityQueue
pub trait IComparer<T: ?Sized> {
    /// `Compare(x, y)`: `Less` if `x` sorts before `y`, `Greater` if after.
    fn compare(&self, x: &T, y: &T) -> Ordering;
}

/// `Comparer<T>.Default`: the natural order of `T`, from its [`Ord`] impl.
///
/// It is a zero-sized type, so collections that use it pay nothing to store it
/// and the comparison inlines to `Ord::cmp`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct DefaultComparer;

impl<T: Ord + ?Sized> IComparer<T> for DefaultComparer {
    #[inline]
    fn compare(&self, x: &T, y: &T) -> Ordering {
        x.cmp(y)
    }
}

impl<T: ?Sized, F: Fn(&T, &T) -> Ordering> IComparer<T> for F {
    #[inline]
    fn compare(&self, x: &T, y: &T) -> Ordering {
        self(x, y)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_and_closure() {
        assert_eq!(DefaultComparer.compare(&1, &2), Ordering::Less);
        assert_eq!(IComparer::<str>::compare(&DefaultComparer, "b", "a"), Ordering::Greater);
        let rev = |a: &i32, b: &i32| b.cmp(a);
        assert_eq!(rev.compare(&1, &2), Ordering::Greater);
    }
}
