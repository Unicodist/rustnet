//! `System.Collections.Concurrent.BlockingCollection<T>`

use crate::{ConcurrentQueue, IProducerConsumerCollection};
use parking_lot::{Condvar, Mutex};
use rustnet_system::{Exception, Result};
use std::fmt;
use std::time::{Duration, Instant};

fn adding_completed() -> Exception {
    Exception::invalid_operation("The collection has been marked as complete with regards to additions.")
}

fn completed_and_empty() -> Exception {
    Exception::invalid_operation(
        "The collection argument is empty and has been marked as complete with regards to additions.",
    )
}

struct State {
    /// Items in the underlying collection that a taker may claim.
    available: usize,
    adding_completed: bool,
}

/// `BlockingCollection<T>`: a producer/consumer collection that blocks
/// takers while it is empty and, when bounded, adders while it is full.
///
/// It wraps any [`IProducerConsumerCollection`] (a [`ConcurrentQueue`] by
/// default, for FIFO order; pass a `ConcurrentStack` or `ConcurrentBag` for
/// LIFO or unordered). Producers call [`complete_adding`](Self::complete_adding)
/// when done; consumers then drain what is left and stop.
///
/// For async code, prefer `System.Threading.Channels` (`rustnet-threading`);
/// this type blocks the calling thread, as in .NET.
///
/// ```
/// use rustnet_collections_concurrent::BlockingCollection;
///
/// let jobs = BlockingCollection::bounded(2);
/// std::thread::scope(|s| {
///     s.spawn(|| {
///         for i in 0..5 {
///             jobs.add(i).unwrap(); // blocks while 2 jobs are waiting
///         }
///         jobs.complete_adding();
///     });
///     let done: Vec<i32> = jobs.get_consuming_enumerable().collect();
///     assert_eq!(done, [0, 1, 2, 3, 4]);
/// });
/// assert!(jobs.is_completed());
/// ```
pub struct BlockingCollection<T, C = ConcurrentQueue<T>> {
    collection: C,
    bounded_capacity: Option<usize>,
    state: Mutex<State>,
    not_empty: Condvar,
    not_full: Condvar,
    _marker: std::marker::PhantomData<fn(T) -> T>,
}

impl<T> BlockingCollection<T> {
    /// `new BlockingCollection<T>()`: unbounded, over a `ConcurrentQueue`.
    pub fn new() -> Self {
        Self::from_collection(ConcurrentQueue::new(), None)
    }

    /// `new BlockingCollection<T>(boundedCapacity)`: over a `ConcurrentQueue`.
    ///
    /// # Panics
    /// If `bounded_capacity` is 0 (.NET throws `ArgumentOutOfRangeException`).
    pub fn bounded(bounded_capacity: usize) -> Self {
        Self::from_collection(ConcurrentQueue::new(), Some(bounded_capacity))
    }
}

impl<T> Default for BlockingCollection<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T, C: IProducerConsumerCollection<T>> BlockingCollection<T, C> {
    /// `new BlockingCollection<T>(collection, boundedCapacity)`: wraps
    /// `collection`, which may already hold items. `None` means unbounded.
    ///
    /// # Panics
    /// If `bounded_capacity` is `Some(0)`, or smaller than the number of
    /// items `collection` already holds (.NET throws `ArgumentException`s).
    pub fn from_collection(collection: C, bounded_capacity: Option<usize>) -> Self {
        let available = collection.count();
        if let Some(capacity) = bounded_capacity {
            assert!(
                capacity > 0,
                "{}",
                Exception::argument_out_of_range("boundedCapacity", "The value must be positive.")
            );
            assert!(
                available <= capacity,
                "{}",
                Exception::argument(
                    "boundedCapacity",
                    "The collection argument contains more items than are allowed by the boundedCapacity."
                )
            );
        }
        Self {
            collection,
            bounded_capacity,
            state: Mutex::new(State { available, adding_completed: false }),
            not_empty: Condvar::new(),
            not_full: Condvar::new(),
            _marker: std::marker::PhantomData,
        }
    }

    /// `BoundedCapacity`: `None` if unbounded (.NET reports -1).
    pub fn bounded_capacity(&self) -> Option<usize> {
        self.bounded_capacity
    }

    /// `Count`
    pub fn count(&self) -> usize {
        self.state.lock().available
    }

    /// `IsAddingCompleted`
    pub fn is_adding_completed(&self) -> bool {
        self.state.lock().adding_completed
    }

    /// `IsCompleted`: adding is completed and the collection is empty.
    pub fn is_completed(&self) -> bool {
        let state = self.state.lock();
        state.adding_completed && state.available == 0
    }

    /// `CompleteAdding()`: no more items may be added; blocked takers wake
    /// up and finish once the collection drains.
    pub fn complete_adding(&self) {
        self.state.lock().adding_completed = true;
        self.not_empty.notify_all();
        self.not_full.notify_all();
    }

    /// `Add(item)`: blocks while the collection is full. Fails with
    /// `InvalidOperationException` once adding is completed.
    pub fn add(&self, item: T) -> Result<()> {
        match self.add_until(item, None) {
            Ok(()) => Ok(()),
            Err(AddError::Completed(_)) => Err(adding_completed()),
            Err(AddError::Refused(_)) => Err(add_refused()),
            // Only a deadline can time out.
            Err(AddError::Full(_)) => unreachable!("no deadline"),
        }
    }

    /// `TryAdd(item)`: adds without blocking. Returns the item back if the
    /// collection is full; fails with `InvalidOperationException` once adding
    /// is completed.
    pub fn try_add(&self, item: T) -> Result<std::result::Result<(), T>> {
        self.try_add_timeout(item, Duration::ZERO)
    }

    /// `TryAdd(item, timeout)`: waits up to `timeout` for room. Returns the
    /// item back on timeout; fails with `InvalidOperationException` once
    /// adding is completed.
    pub fn try_add_timeout(&self, item: T, timeout: Duration) -> Result<std::result::Result<(), T>> {
        match self.add_until(item, deadline_after(timeout)) {
            Ok(()) => Ok(Ok(())),
            Err(AddError::Full(item)) => Ok(Err(item)),
            Err(AddError::Completed(_)) => Err(adding_completed()),
            Err(AddError::Refused(_)) => Err(add_refused()),
        }
    }

    fn add_until(&self, item: T, deadline: Option<Instant>) -> std::result::Result<(), AddError<T>> {
        let mut state = self.state.lock();
        loop {
            if state.adding_completed {
                return Err(AddError::Completed(item));
            }
            let full = self.bounded_capacity.is_some_and(|cap| state.available >= cap);
            if !full {
                break;
            }
            match deadline {
                None => self.not_full.wait(&mut state),
                Some(deadline) => {
                    if self.not_full.wait_until(&mut state, deadline).timed_out() {
                        // One last look after the timeout.
                        if state.adding_completed {
                            return Err(AddError::Completed(item));
                        }
                        if self.bounded_capacity.is_some_and(|cap| state.available >= cap) {
                            return Err(AddError::Full(item));
                        }
                        break;
                    }
                }
            }
        }
        // Add under the state lock so `available` always matches what a
        // taker can claim.
        if let Err(item) = self.collection.try_add(item) {
            // The underlying collection refused it (a bounded custom one).
            return Err(AddError::Refused(item));
        }
        state.available += 1;
        drop(state);
        self.not_empty.notify_one();
        Ok(())
    }

    /// `Take()`: blocks until an item is available. Fails with
    /// `InvalidOperationException` once the collection is completed.
    pub fn take(&self) -> Result<T> {
        self.take_until(None).ok_or_else(completed_and_empty)
    }

    /// `TryTake(out item)`: takes without blocking.
    pub fn try_take(&self) -> Option<T> {
        self.take_until(Some(Instant::now()))
    }

    /// `TryTake(out item, timeout)`: waits up to `timeout` for an item.
    pub fn try_take_timeout(&self, timeout: Duration) -> Option<T> {
        self.take_until(deadline_after(timeout))
    }

    fn take_until(&self, deadline: Option<Instant>) -> Option<T> {
        let mut state = self.state.lock();
        while state.available == 0 {
            if state.adding_completed {
                return None;
            }
            match deadline {
                None => self.not_empty.wait(&mut state),
                Some(deadline) => {
                    if self.not_empty.wait_until(&mut state, deadline).timed_out() && state.available == 0 {
                        return None;
                    }
                }
            }
        }
        let item = self.collection.try_take().expect("an available item is in the collection");
        state.available -= 1;
        let completed = state.adding_completed && state.available == 0;
        drop(state);
        self.not_full.notify_one();
        if completed {
            // Wake every other taker so they observe completion.
            self.not_empty.notify_all();
        }
        Some(item)
    }

    /// `GetConsumingEnumerable()`: takes items until the collection is
    /// completed, blocking while it is empty.
    pub fn get_consuming_enumerable(&self) -> ConsumingIter<'_, T, C> {
        ConsumingIter { collection: self }
    }

    /// `ToArray()`: a moment-in-time copy.
    pub fn to_array(&self) -> Vec<T>
    where
        C: ToArray<T>,
    {
        let _state = self.state.lock();
        self.collection.to_array()
    }

    /// The wrapped collection.
    pub fn into_inner(self) -> C {
        self.collection
    }
}

enum AddError<T> {
    /// Still full at the deadline.
    Full(T),
    Completed(T),
    /// The underlying collection's `try_add` returned the item.
    Refused(T),
}

/// `now + timeout`, or no deadline when that overflows `Instant` (so
/// `Duration::MAX` waits forever, like .NET's `Timeout.Infinite`).
fn deadline_after(timeout: Duration) -> Option<Instant> {
    Instant::now().checked_add(timeout)
}

fn add_refused() -> Exception {
    Exception::invalid_operation("The underlying collection didn't accept the item.")
}

/// Collections that can copy their items out (`ToArray`).
pub trait ToArray<T> {
    /// A moment-in-time copy of the items.
    fn to_array(&self) -> Vec<T>;
}

impl<T: Clone> ToArray<T> for ConcurrentQueue<T> {
    fn to_array(&self) -> Vec<T> {
        ConcurrentQueue::to_array(self)
    }
}
impl<T: Clone> ToArray<T> for crate::ConcurrentStack<T> {
    fn to_array(&self) -> Vec<T> {
        crate::ConcurrentStack::to_array(self)
    }
}
impl<T: Clone> ToArray<T> for crate::ConcurrentBag<T> {
    fn to_array(&self) -> Vec<T> {
        crate::ConcurrentBag::to_array(self)
    }
}

/// The iterator of [`BlockingCollection::get_consuming_enumerable`].
pub struct ConsumingIter<'a, T, C> {
    collection: &'a BlockingCollection<T, C>,
}

impl<T, C: IProducerConsumerCollection<T>> Iterator for ConsumingIter<'_, T, C> {
    type Item = T;
    fn next(&mut self) -> Option<T> {
        self.collection.take_until(None)
    }
}

impl<T, C> fmt::Debug for BlockingCollection<T, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = self.state.lock();
        f.debug_struct("BlockingCollection")
            .field("count", &state.available)
            .field("bounded_capacity", &self.bounded_capacity)
            .field("is_adding_completed", &state.adding_completed)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A collection that holds at most one item and refuses the rest.
    struct OneSlot(std::sync::Mutex<Option<i32>>);

    impl IProducerConsumerCollection<i32> for OneSlot {
        fn try_add(&self, item: i32) -> std::result::Result<(), i32> {
            let mut slot = self.0.lock().unwrap();
            if slot.is_some() {
                return Err(item);
            }
            *slot = Some(item);
            Ok(())
        }
        fn try_take(&self) -> Option<i32> {
            self.0.lock().unwrap().take()
        }
        fn count(&self) -> usize {
            usize::from(self.0.lock().unwrap().is_some())
        }
    }

    #[test]
    fn refused_adds_fail_like_dotnet() {
        let c = BlockingCollection::from_collection(OneSlot(std::sync::Mutex::new(None)), None);
        c.add(1).unwrap();
        let e = c.add(2).unwrap_err();
        assert!(e.is(&ExceptionKind::InvalidOperationException));
        assert_eq!(e.message(), "The underlying collection didn't accept the item.");
        assert!(c.try_add(3).is_err());
        assert_eq!(c.count(), 1);
        assert_eq!(c.take().unwrap(), 1);
    }

    #[test]
    fn duration_max_waits_without_overflow() {
        let c = BlockingCollection::bounded(1);
        assert_eq!(c.try_add_timeout(1, Duration::MAX).unwrap(), Ok(()));
        assert_eq!(c.try_take_timeout(Duration::MAX), Some(1));
        std::thread::scope(|s| {
            s.spawn(|| {
                std::thread::sleep(Duration::from_millis(20));
                c.add(2).unwrap();
            });
            assert_eq!(c.try_take_timeout(Duration::MAX), Some(2));
        });
    }
    use crate::{ConcurrentBag, ConcurrentStack, IProducerConsumerCollection};
    use rustnet_system::ExceptionKind;

    #[test]
    fn non_blocking_and_timeouts() {
        let c = BlockingCollection::bounded(1);
        assert_eq!(c.bounded_capacity(), Some(1));
        assert_eq!(c.try_add(1).unwrap(), Ok(()));
        assert_eq!(c.try_add(2).unwrap(), Err(2));
        assert_eq!(c.try_add_timeout(3, Duration::from_millis(10)).unwrap(), Err(3));
        assert_eq!(c.count(), 1);
        assert_eq!(c.to_array(), [1]);
        assert_eq!(c.try_take(), Some(1));
        assert_eq!(c.try_take_timeout(Duration::from_millis(10)), None);
        c.complete_adding();
        assert!(c.is_adding_completed() && c.is_completed());
        let err = c.add(5).unwrap_err();
        assert!(err.is(&ExceptionKind::InvalidOperationException));
        assert_eq!(err.message(), "The collection has been marked as complete with regards to additions.");
        assert!(c.try_add(5).is_err());
        assert!(c.take().unwrap_err().is(&ExceptionKind::InvalidOperationException));
        assert!(format!("{c:?}").contains("is_adding_completed: true"));
    }

    #[test]
    fn other_underlying_collections() {
        let stack = BlockingCollection::from_collection(ConcurrentStack::new(), None);
        stack.add(1).unwrap();
        stack.add(2).unwrap();
        assert_eq!(stack.take().unwrap(), 2);
        let bag = BlockingCollection::from_collection([7].into_iter().collect::<ConcurrentBag<_>>(), Some(2));
        assert_eq!(bag.count(), 1);
        assert_eq!(bag.take().unwrap(), 7);
        assert_eq!(bag.into_inner().count(), 0);
    }

    #[test]
    #[should_panic(expected = "ArgumentOutOfRangeException")]
    fn zero_capacity_panics_like_dotnet() {
        let _ = BlockingCollection::<i32>::bounded(0);
    }

    #[test]
    fn producers_and_consumers() {
        let (producers, per) = if cfg!(miri) { (2, 20) } else { (4, 5_000) };
        let c = BlockingCollection::bounded(8);
        let total = std::sync::atomic::AtomicUsize::new(0);
        std::thread::scope(|s| {
            let handles: Vec<_> = (0..producers)
                .map(|p| {
                    let c = &c;
                    s.spawn(move || (0..per).for_each(|i| c.add(p * per + i).unwrap()))
                })
                .collect();
            for _ in 0..3 {
                s.spawn(|| {
                    for x in c.get_consuming_enumerable() {
                        total.fetch_add(x, std::sync::atomic::Ordering::Relaxed);
                    }
                });
            }
            handles.into_iter().for_each(|h| h.join().unwrap());
            c.complete_adding();
        });
        let n = producers * per;
        assert_eq!(total.into_inner(), n * (n - 1) / 2);
        assert!(c.is_completed());
    }

    #[test]
    fn complete_adding_wakes_blocked_takers() {
        let c: BlockingCollection<i32> = BlockingCollection::new();
        std::thread::scope(|s| {
            let taker = s.spawn(|| c.take());
            std::thread::sleep(Duration::from_millis(if cfg!(miri) { 1 } else { 20 }));
            c.complete_adding();
            assert!(taker.join().unwrap().is_err());
        });
    }
}
