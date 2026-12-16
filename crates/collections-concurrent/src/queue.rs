//! `System.Collections.Concurrent.ConcurrentQueue<T>`

use crate::IProducerConsumerCollection;
use crate::sync::{Arc, AtomicUsize, Mutex, Ordering, UnsafeCell};
use std::fmt;
use std::mem::MaybeUninit;

/// Items per segment: one allocation per 32 enqueues.
#[cfg(not(loom))]
const SEGMENT_SIZE: usize = 32;
/// Tiny segments under loom, so models cross segment boundaries.
#[cfg(loom)]
const SEGMENT_SIZE: usize = 2;

/// A fixed block of slots. Slots `[read, written)` hold initialized items.
///
/// `written` is advanced only by the holder of the tail lock and `read`
/// only by the holder of the head lock. A slot is written once, published
/// by the `Release` store to `written`, and read once after an `Acquire`
/// load observes it, so an enqueuer and a dequeuer never touch the same slot
/// at the same time.
struct Segment<T> {
    slots: [UnsafeCell<MaybeUninit<T>>; SEGMENT_SIZE],
    written: AtomicUsize,
    read: AtomicUsize,
    next: Mutex<Option<Arc<Segment<T>>>>,
}

impl<T> Segment<T> {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            slots: std::array::from_fn(|_| UnsafeCell::new(MaybeUninit::uninit())),
            written: AtomicUsize::new(0),
            read: AtomicUsize::new(0),
            next: Mutex::new(None),
        })
    }
}

impl<T> Drop for Segment<T> {
    fn drop(&mut self) {
        // No other reference exists, so plain loads are exact.
        let read = self.read.load(Ordering::Relaxed);
        let written = self.written.load(Ordering::Relaxed);
        for slot in &self.slots[read..written] {
            // SAFETY: slots in `[read, written)` are initialized and owned.
            slot.with_mut(|p| unsafe { (*p).assume_init_drop() });
        }
        // Unlink the rest of the chain iteratively: dropping a long queue
        // recursively would overflow the stack.
        let mut next = self.next.get_mut().take();
        while let Some(segment) = next {
            next = crate::sync::arc_into_inner(segment).and_then(|mut s| s.next.get_mut().take());
        }
    }
}

struct Cursor<T> {
    segment: Arc<Segment<T>>,
    index: usize,
}

/// `ConcurrentQueue<T>`: a thread-safe FIFO queue.
///
/// Producers and consumers take separate locks (the two-lock queue of
/// Michael and Scott) over a chain of 32-slot segments, so enqueuers never
/// wait for dequeuers and the hot paths allocate once per 32 items. Every
/// method takes `&self`: share the queue through an `Arc` or a reference.
///
/// ```
/// use rustnet_collections_concurrent::ConcurrentQueue;
/// use std::sync::Arc;
///
/// let queue = Arc::new(ConcurrentQueue::new());
/// let producers: Vec<_> = (0..4)
///     .map(|p| {
///         let queue = Arc::clone(&queue);
///         std::thread::spawn(move || (0..100).for_each(|i| queue.enqueue(p * 100 + i)))
///     })
///     .collect();
/// producers.into_iter().for_each(|h| h.join().unwrap());
/// assert_eq!(queue.count(), 400);
/// let mut sum = 0;
/// while let Some(x) = queue.try_dequeue() {
///     sum += x;
/// }
/// assert_eq!(sum, (0..400).sum());
/// ```
pub struct ConcurrentQueue<T> {
    head: Mutex<Cursor<T>>,
    tail: Mutex<Cursor<T>>,
    /// Incremented under the tail lock before an item is published, and
    /// `dequeued` after an item is taken, so `enqueued >= dequeued` always
    /// holds for loads in the order `dequeued` then `enqueued`.
    enqueued: AtomicUsize,
    dequeued: AtomicUsize,
}

// SAFETY: the queue owns its items and hands each to exactly one thread;
// slot access is synchronized as described on `Segment`.
unsafe impl<T: Send> Send for ConcurrentQueue<T> {}
// SAFETY: like `Mutex<T>`, a shared queue only moves items between threads
// or lends `&T` to one thread at a time (`try_peek`/`to_array` clone under
// the head lock), so `T: Send` suffices.
unsafe impl<T: Send> Sync for ConcurrentQueue<T> {}

impl<T> Default for ConcurrentQueue<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> ConcurrentQueue<T> {
    /// `new ConcurrentQueue<T>()`
    pub fn new() -> Self {
        let segment = Segment::new();
        Self {
            head: Mutex::new(Cursor { segment: Arc::clone(&segment), index: 0 }),
            tail: Mutex::new(Cursor { segment, index: 0 }),
            enqueued: AtomicUsize::new(0),
            dequeued: AtomicUsize::new(0),
        }
    }

    /// `Count`: a moment-in-time count.
    pub fn count(&self) -> usize {
        let dequeued = self.dequeued.load(Ordering::Acquire);
        let enqueued = self.enqueued.load(Ordering::Acquire);
        enqueued.saturating_sub(dequeued)
    }

    /// `IsEmpty`
    pub fn is_empty(&self) -> bool {
        self.count() == 0
    }

    /// `Enqueue(item)`
    pub fn enqueue(&self, item: T) {
        let mut tail = self.tail.lock();
        if tail.index == SEGMENT_SIZE {
            let next = Segment::new();
            *tail.segment.next.lock() = Some(Arc::clone(&next));
            tail.segment = next;
            tail.index = 0;
        }
        let index = tail.index;
        // SAFETY: only the tail-lock holder writes, slot `index` is past
        // `written`, so no reader can see it yet.
        tail.segment.slots[index].with_mut(|p| unsafe { (*p).write(item) });
        tail.index = index + 1;
        self.enqueued.fetch_add(1, Ordering::AcqRel);
        tail.segment.written.store(index + 1, Ordering::Release);
    }

    /// Runs `f` on the head item (advancing past exhausted segments) with
    /// the head lock held; `take` decides whether the item is consumed.
    fn with_head<R>(&self, f: impl FnOnce(&mut Cursor<T>) -> R) -> Option<R> {
        let mut head = self.head.lock();
        loop {
            if head.index < SEGMENT_SIZE {
                let written = head.segment.written.load(Ordering::Acquire);
                return (head.index < written).then(|| f(&mut head));
            }
            let next = head.segment.next.lock().clone()?;
            head.segment = next;
            head.index = 0;
        }
    }

    /// `TryDequeue(out result)`
    pub fn try_dequeue(&self) -> Option<T> {
        self.with_head(|head| {
            let index = head.index;
            // SAFETY: `index < written` (checked by `with_head` with an
            // Acquire load), the slot is initialized and only the head-lock
            // holder reads it; bumping `read` hands ownership to us.
            let item = head.segment.slots[index].with(|p| unsafe { (*p).assume_init_read() });
            head.index = index + 1;
            head.segment.read.store(index + 1, Ordering::Relaxed);
            self.dequeued.fetch_add(1, Ordering::AcqRel);
            item
        })
    }

    /// `TryPeek(out result)`: a clone of the head item.
    pub fn try_peek(&self) -> Option<T>
    where
        T: Clone,
    {
        self.with_head(|head| {
            // SAFETY: as in `try_dequeue`; the item is only borrowed.
            head.segment.slots[head.index].with(|p| unsafe { (*p).assume_init_ref().clone() })
        })
    }

    /// `Clear()`
    pub fn clear(&self) {
        while self.try_dequeue().is_some() {}
    }

    /// `ToArray()`: a moment-in-time copy, front first. Briefly blocks both
    /// enqueuers and dequeuers.
    pub fn to_array(&self) -> Vec<T>
    where
        T: Clone,
    {
        // Lock order everywhere: head, then tail.
        let head = self.head.lock();
        let _tail = self.tail.lock();
        let mut items = Vec::with_capacity(self.count());
        let mut segment = Arc::clone(&head.segment);
        let mut start = head.index;
        loop {
            let written = segment.written.load(Ordering::Acquire);
            for slot in &segment.slots[start.min(written)..written] {
                // SAFETY: with both locks held nothing is written or taken;
                // `[read, written)` is initialized.
                items.push(slot.with(|p| unsafe { (*p).assume_init_ref().clone() }));
            }
            let next = segment.next.lock().clone();
            match next {
                Some(next) => {
                    segment = next;
                    start = 0;
                }
                None => return items,
            }
        }
    }
}

impl<T> IProducerConsumerCollection<T> for ConcurrentQueue<T> {
    fn try_add(&self, item: T) -> Result<(), T> {
        self.enqueue(item);
        Ok(())
    }
    fn try_take(&self) -> Option<T> {
        self.try_dequeue()
    }
    fn count(&self) -> usize {
        ConcurrentQueue::count(self)
    }
}

impl<T> FromIterator<T> for ConcurrentQueue<T> {
    fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> Self {
        let mut queue = Self::new();
        queue.extend(iter);
        queue
    }
}

impl<T> Extend<T> for ConcurrentQueue<T> {
    fn extend<I: IntoIterator<Item = T>>(&mut self, iter: I) {
        (&*self).extend(iter);
    }
}

impl<T> Extend<T> for &ConcurrentQueue<T> {
    fn extend<I: IntoIterator<Item = T>>(&mut self, iter: I) {
        for item in iter {
            self.enqueue(item);
        }
    }
}

impl<T> IntoIterator for ConcurrentQueue<T> {
    type Item = T;
    type IntoIter = IntoIter<T>;
    fn into_iter(self) -> IntoIter<T> {
        IntoIter { queue: self }
    }
}

/// Owning iterator over a [`ConcurrentQueue`], front first.
pub struct IntoIter<T> {
    queue: ConcurrentQueue<T>,
}

impl<T> Iterator for IntoIter<T> {
    type Item = T;
    fn next(&mut self) -> Option<T> {
        self.queue.try_dequeue()
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        let n = self.queue.count();
        (n, Some(n))
    }
}

impl<T: Clone + fmt::Debug> fmt::Debug for ConcurrentQueue<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.to_array()).finish()
    }
}

#[cfg(all(test, not(loom)))]
mod tests {
    use super::*;

    #[test]
    fn fifo_across_segments() {
        let q = ConcurrentQueue::new();
        assert_eq!(q.try_dequeue(), None);
        assert_eq!(q.try_peek(), None::<String>);
        for i in 0..100 {
            q.enqueue(i.to_string());
        }
        assert_eq!(q.count(), 100);
        assert_eq!(q.try_peek().as_deref(), Some("0"));
        for i in 0..70 {
            assert_eq!(q.try_dequeue(), Some(i.to_string()));
        }
        assert_eq!(q.to_array(), (70..100).map(|i| i.to_string()).collect::<Vec<_>>());
        q.enqueue("x".into());
        assert_eq!(q.count(), 31);
        assert!(format!("{q:?}").starts_with("[\"70\""));
        q.clear();
        assert!(q.is_empty());
        // Dropping a queue with items left in several segments drops them all.
        let q: ConcurrentQueue<String> = (0..1000).map(|i| i.to_string()).collect();
        let _ = q.try_dequeue();
        drop(q);
    }

    #[test]
    fn huge_queues_drop_without_overflow() {
        let n = if cfg!(miri) { 10_000 } else { 5_000_000 };
        let q: ConcurrentQueue<u8> = std::iter::repeat_n(1, n).collect();
        assert_eq!(q.count(), n);
        drop(q);
    }

    #[test]
    fn mpmc_delivers_every_item_once_in_producer_order() {
        let (producers, per) = if cfg!(miri) { (2, 100) } else { (4, 50_000) };
        let q = std::sync::Arc::new(ConcurrentQueue::new());
        std::thread::scope(|s| {
            for p in 0..producers {
                let q = &q;
                s.spawn(move || (0..per).for_each(|i| q.enqueue((p, i))));
            }
            let consumers: Vec<_> = (0..producers)
                .map(|_| {
                    let q = &q;
                    s.spawn(move || {
                        let mut got = Vec::new();
                        let mut idle = 0;
                        while idle < 1000 {
                            match q.try_dequeue() {
                                Some(x) => {
                                    got.push(x);
                                    idle = 0;
                                }
                                None => {
                                    idle += 1;
                                    std::thread::yield_now();
                                }
                            }
                        }
                        got
                    })
                })
                .collect();
            let mut all: Vec<(usize, usize)> = Vec::new();
            for c in consumers {
                let got = c.join().unwrap();
                // Each consumer sees each producer's items in order.
                for p in 0..producers {
                    let mine: Vec<_> = got.iter().filter(|x| x.0 == p).map(|x| x.1).collect();
                    assert!(mine.windows(2).all(|w| w[0] < w[1]));
                }
                all.extend(got);
            }
            all.extend(std::iter::from_fn(|| q.try_dequeue()));
            all.sort_unstable();
            let expected: Vec<_> = (0..producers).flat_map(|p| (0..per).map(move |i| (p, i))).collect();
            assert_eq!(all, expected);
        });
    }
}

#[cfg(all(test, loom))]
mod loom_tests {
    use super::*;

    #[test]
    fn concurrent_enqueue_and_dequeue() {
        loom::model(|| {
            let q = Arc::new(ConcurrentQueue::new());
            let producer = {
                let q = Arc::clone(&q);
                loom::thread::spawn(move || {
                    q.enqueue(1);
                    q.enqueue(2);
                })
            };
            let consumer = {
                let q = Arc::clone(&q);
                loom::thread::spawn(move || {
                    let a = q.try_dequeue();
                    let b = q.try_dequeue();
                    // FIFO: never 2 before 1.
                    assert!(!(a == Some(2) && b == Some(1)));
                    a.into_iter().chain(b).count()
                })
            };
            producer.join().unwrap();
            let taken = consumer.join().unwrap();
            assert_eq!(q.count(), 2 - taken);
        });
    }

    #[test]
    fn segment_crossing_with_peek() {
        loom::model(|| {
            let q = Arc::new(ConcurrentQueue::new());
            q.enqueue(0);
            let producer = {
                let q = Arc::clone(&q);
                loom::thread::spawn(move || {
                    q.enqueue(1);
                    q.enqueue(2);
                })
            };
            let consumer = {
                let q = Arc::clone(&q);
                loom::thread::spawn(move || {
                    let mut seen = Vec::new();
                    for _ in 0..2 {
                        let peeked = q.try_peek();
                        let taken = q.try_dequeue();
                        // Single consumer: the peeked head is what comes out.
                        if peeked.is_some() {
                            assert_eq!(peeked, taken);
                        }
                        seen.extend(taken);
                    }
                    seen
                })
            };
            producer.join().unwrap();
            let mut seen = consumer.join().unwrap();
            while let Some(x) = q.try_dequeue() {
                seen.push(x);
            }
            assert_eq!(seen, [0, 1, 2]);
            assert!(q.is_empty());
        });
    }
}
