//! `System.Collections.Concurrent.ConcurrentBag<T>`

use crate::IProducerConsumerCollection;
use crate::sync::{AtomicUsize, Mutex, Ordering};
use crossbeam_utils::CachePadded;
use std::collections::VecDeque;
use std::fmt;

/// Hands each thread a home stripe, round-robin, the first time it uses any
/// bag. A thread keeps the same index for every bag, so its adds and takes
/// stay on one uncontended lock.
#[cfg(not(loom))]
fn home_index() -> usize {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    std::thread_local! {
        static HOME: usize = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    HOME.with(|h| *h)
}

/// Under loom every model thread shares one OS thread, so derive the stripe
/// from loom's thread id instead (main = 0, first spawned = 1, ...).
#[cfg(loom)]
fn home_index() -> usize {
    let id = format!("{:?}", loom::thread::current().id());
    id.bytes().filter(u8::is_ascii_digit).fold(0, |n, d| n * 10 + usize::from(d - b'0'))
}

/// `ConcurrentBag<T>`: a thread-safe, unordered collection optimized for
/// threads that both add and take, like .NET's work-stealing bag.
///
/// Items live in per-thread stripes (each its own cache line and lock).
/// A thread adds to and takes from its own stripe, newest first, which keeps
/// the locks uncontended; when its stripe is empty it steals the oldest item
/// from another stripe.
///
/// ```
/// use rustnet_collections_concurrent::ConcurrentBag;
///
/// let bag = ConcurrentBag::new();
/// std::thread::scope(|s| {
///     for t in 0..4 {
///         let bag = &bag;
///         s.spawn(move || (0..10).for_each(|i| bag.add(t * 10 + i)));
///     }
/// });
/// assert_eq!(bag.count(), 40);
/// let mut all = bag.to_array();
/// all.sort();
/// assert_eq!(all, (0..40).collect::<Vec<_>>());
/// ```
pub struct ConcurrentBag<T> {
    stripes: Box<[CachePadded<Mutex<VecDeque<T>>>]>,
    /// Bumped whenever a stripe goes from empty to non-empty, so a scan that
    /// found every stripe empty can tell whether it raced an add (.NET's
    /// `_emptyToNonEmptyListTransitionCount`).
    transitions: CachePadded<AtomicUsize>,
}

impl<T> Default for ConcurrentBag<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> ConcurrentBag<T> {
    /// `new ConcurrentBag<T>()`: one stripe per hardware thread (rounded up
    /// to a power of two, at least 4).
    pub fn new() -> Self {
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
        let stripes = if cfg!(loom) { 2 } else { threads.next_power_of_two().max(4) };
        Self {
            stripes: (0..stripes).map(|_| CachePadded::new(Mutex::new(VecDeque::new()))).collect(),
            transitions: CachePadded::new(AtomicUsize::new(0)),
        }
    }

    fn home(&self) -> usize {
        // `stripes.len()` is a power of two.
        home_index() & (self.stripes.len() - 1)
    }

    /// `Count`: a moment-in-time count. Like .NET's, it briefly locks
    /// every stripe, so prefer `is_empty` or `try_take` in hot loops.
    pub fn count(&self) -> usize {
        self.with_all(|stripes| stripes.iter().map(|s| s.len()).sum())
    }

    /// `IsEmpty`: true only if the bag was empty at some instant during the
    /// call. Needs no more than one lock at a time.
    pub fn is_empty(&self) -> bool {
        self.find_in_stripes(0, |stripe| (!stripe.is_empty()).then_some(())).is_none()
    }

    /// `Add(item)`
    pub fn add(&self, item: T) {
        let mut stripe = self.stripes[self.home()].lock();
        if stripe.is_empty() {
            // Before the item becomes visible (still under the lock), so a
            // scan that misses the item sees the bump.
            self.transitions.fetch_add(1, Ordering::AcqRel);
        }
        stripe.push_back(item);
    }

    /// `TryTake(out result)`: the newest item of this thread's stripe, or
    /// the oldest item stolen from another stripe.
    pub fn try_take(&self) -> Option<T> {
        let home = self.home();
        let local = self.stripes[home].lock().pop_back();
        local.or_else(|| self.find_in_stripes(home, VecDeque::pop_front))
    }

    /// Applies `f` to each stripe in turn, starting after `home` and ending
    /// with it, until one yields a value. One stripe at a time is cheap but
    /// can miss an item that moves mid-scan (taken from a later stripe and
    /// re-added to an earlier one), so a scan that finds nothing is retried
    /// while stripes went from empty to non-empty during it. Like .NET's
    /// bag, this never fails while the bag stays non-empty for the whole
    /// call.
    fn find_in_stripes<R>(&self, home: usize, mut f: impl FnMut(&mut VecDeque<T>) -> Option<R>) -> Option<R> {
        let n = self.stripes.len();
        loop {
            let before = self.transitions.load(Ordering::Acquire);
            if let Some(found) = (1..=n).find_map(|offset| f(&mut self.stripes[(home + offset) & (n - 1)].lock())) {
                return Some(found);
            }
            if self.transitions.load(Ordering::Acquire) == before {
                return None;
            }
        }
    }

    /// `TryPeek(out result)`: a clone of the item `try_take` would return.
    pub fn try_peek(&self) -> Option<T>
    where
        T: Clone,
    {
        let home = self.home();
        let local = self.stripes[home].lock().back().cloned();
        local.or_else(|| self.find_in_stripes(home, |stripe| stripe.front().cloned()))
    }

    /// Locks every stripe in order (the only multi-lock path, so it cannot
    /// deadlock) for a moment-in-time view.
    fn with_all<R>(&self, f: impl FnOnce(&mut [&mut VecDeque<T>]) -> R) -> R {
        let mut guards: Vec<_> = self.stripes.iter().map(|s| s.lock()).collect();
        let mut stripes: Vec<&mut VecDeque<T>> = guards.iter_mut().map(|g| &mut **g).collect();
        f(&mut stripes)
    }

    /// `Clear()`: removes every item atomically.
    pub fn clear(&self) {
        let removed: Vec<VecDeque<T>> =
            self.with_all(|stripes| stripes.iter_mut().map(|s| std::mem::take(&mut **s)).collect());
        // Items drop outside the locks.
        drop(removed);
    }

    /// `ToArray()`: a moment-in-time copy, in no particular order.
    pub fn to_array(&self) -> Vec<T>
    where
        T: Clone,
    {
        self.with_all(|stripes| stripes.iter().flat_map(|s| s.iter().cloned()).collect())
    }
}

impl<T> IProducerConsumerCollection<T> for ConcurrentBag<T> {
    fn try_add(&self, item: T) -> Result<(), T> {
        self.add(item);
        Ok(())
    }
    fn try_take(&self) -> Option<T> {
        ConcurrentBag::try_take(self)
    }
    fn count(&self) -> usize {
        ConcurrentBag::count(self)
    }
}

impl<T> FromIterator<T> for ConcurrentBag<T> {
    fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> Self {
        let bag = Self::new();
        for item in iter {
            bag.add(item);
        }
        bag
    }
}

impl<T> IntoIterator for ConcurrentBag<T> {
    type Item = T;
    type IntoIter = std::iter::Flatten<std::vec::IntoIter<VecDeque<T>>>;
    fn into_iter(self) -> Self::IntoIter {
        let stripes: Vec<VecDeque<T>> =
            self.stripes.into_vec().into_iter().map(|s| CachePadded::into_inner(s).into_inner()).collect();
        stripes.into_iter().flatten()
    }
}

impl<T: Clone + fmt::Debug> fmt::Debug for ConcurrentBag<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.to_array()).finish()
    }
}

#[cfg(all(test, loom))]
mod loom_tests {
    use super::*;
    use loom::sync::Arc;

    #[test]
    fn add_take_and_steal_lose_nothing() {
        loom::model(|| {
            let bag = Arc::new(ConcurrentBag::new());
            let worker = {
                let bag = Arc::clone(&bag);
                loom::thread::spawn(move || {
                    bag.add(1);
                    bag.try_take()
                })
            };
            bag.add(2);
            let mine = bag.try_take();
            let theirs = worker.join().unwrap();
            let mut all: Vec<_> = mine.into_iter().chain(theirs).chain(bag.try_take()).collect();
            all.sort_unstable();
            // Both threads found an item: neither take failed while the bag
            // held one.
            assert_eq!(all, [1, 2]);
            assert!(bag.is_empty());
        });
    }
}

#[cfg(all(test, not(loom)))]
mod tests {
    use super::*;

    #[test]
    fn local_lifo_and_stealing() {
        let bag = ConcurrentBag::new();
        bag.add(1);
        bag.add(2);
        assert_eq!(bag.try_peek(), Some(2));
        assert_eq!(bag.try_take(), Some(2));
        // Another thread steals what is left.
        std::thread::scope(|s| {
            s.spawn(|| assert_eq!(bag.try_take(), Some(1)));
        });
        assert_eq!(bag.try_take(), None);
        assert!(bag.is_empty());
        let bag: ConcurrentBag<i32> = (0..10).collect();
        bag.clear();
        assert_eq!(bag.count(), 0);
        let bag: ConcurrentBag<i32> = (0..3).collect();
        assert_eq!(format!("{bag:?}"), "[0, 1, 2]");
        assert_eq!(bag.into_iter().count(), 3);
    }

    #[test]
    fn producers_and_consumers_lose_nothing() {
        let (threads, per) = if cfg!(miri) { (2, 50) } else { (8, 20_000) };
        let bag = ConcurrentBag::new();
        let taken = AtomicUsize::new(0);
        std::thread::scope(|s| {
            for t in 0..threads {
                let (bag, taken) = (&bag, &taken);
                s.spawn(move || {
                    for i in 0..per {
                        bag.add(t * per + i);
                        if i % 2 == 0 && bag.try_take().is_some() {
                            taken.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                });
            }
        });
        assert_eq!(bag.count() + taken.load(Ordering::Relaxed), threads * per);
        assert_eq!(bag.to_array().len(), bag.count());
    }
}
