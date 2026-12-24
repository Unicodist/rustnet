//! `System.Collections.Concurrent.ConcurrentQueue<T>`

use crate::IProducerConsumerCollection;
use crate::sync::{Arc, AtomicUsize, Mutex, Ordering, UnsafeCell};
use crossbeam_utils::CachePadded;
use std::fmt;
use std::mem::MaybeUninit;

/// Slots in the first segment; each new segment doubles, up to
/// [`MAX_SEGMENT`], like .NET's queue segments.
#[cfg(not(loom))]
const FIRST_SEGMENT: usize = 32;
#[cfg(not(loom))]
const MAX_SEGMENT: usize = 1024;
/// Tiny segments under loom, so models cross segment boundaries.
#[cfg(loom)]
const FIRST_SEGMENT: usize = 2;
#[cfg(loom)]
const MAX_SEGMENT: usize = 2;

type Slot<T> = UnsafeCell<MaybeUninit<T>>;

/// A fixed block of slots. Which slots hold items is tracked by the queue's
/// cursors, not by the segment: the segment never drops items itself.
struct Segment<T> {
    slots: Box<[Slot<T>]>,
    /// Set (by the tail-lock holder) before any item of the next segment is
    /// published, so a reader that saw the item also sees the link.
    next: Mutex<Option<Arc<Segment<T>>>>,
}

impl<T> Segment<T> {
    fn with_capacity(capacity: usize) -> Arc<Self> {
        Arc::new(Self {
            slots: (0..capacity).map(|_| UnsafeCell::new(MaybeUninit::uninit())).collect(),
            next: Mutex::new(None),
        })
    }
}

impl<T> Drop for Segment<T> {
    fn drop(&mut self) {
        // Unlink the rest of the chain iteratively: dropping a long chain
        // recursively would overflow the stack.
        let mut next = self.next.get_mut().take();
        while let Some(segment) = next {
            next = crate::sync::arc_into_inner(segment).and_then(|mut s| s.next.get_mut().take());
        }
    }
}

/// One end of the queue: a segment, the next slot in it, and the item's
/// position counted from the queue's creation (wrapping).
struct Cursor<T> {
    segment: Arc<Segment<T>>,
    index: usize,
    position: usize,
}

impl<T> Cursor<T> {
    /// The slot at the cursor, stepping into the next segment when this one
    /// is used up. The caller guarantees the next segment exists (an item
    /// at this position was published, or the tail is about to link one).
    fn slot(&mut self) -> &Slot<T> {
        if self.index == self.segment.slots.len() {
            let next = self.segment.next.lock().clone();
            self.segment = next.expect("a published item's segment is linked");
            self.index = 0;
        }
        &self.segment.slots[self.index]
    }

    fn advance(&mut self) {
        self.index += 1;
        self.position = self.position.wrapping_add(1);
    }
}

/// `ConcurrentQueue<T>`: a thread-safe FIFO queue.
///
/// Producers and consumers take separate locks (the two-lock queue of
/// Michael and Scott) over a chain of segments that grow from 32 to 1024
/// slots, so enqueuers never wait for dequeuers or snapshots, and the hot
/// paths do no atomic read-modify-write beyond the lock itself.
///
/// The locks are what make `try_peek`, `to_array` and `clear` exact. If you
/// never need those and many threads enqueue and dequeue in tight loops, a
/// lock-free queue such as crossbeam's `SegQueue` scales further. Every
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
/// assert_eq!(sum, (0..400).sum::<i32>());
/// ```
pub struct ConcurrentQueue<T> {
    head: CachePadded<Mutex<Cursor<T>>>,
    tail: CachePadded<Mutex<Cursor<T>>>,
    /// The cursors' positions, published for lock-free readers. Positions
    /// `[head_position, tail_position)` hold items: `tail_position` is
    /// stored (Release) after its item is written and `head_position` after
    /// its item is taken.
    head_position: CachePadded<AtomicUsize>,
    tail_position: CachePadded<AtomicUsize>,
}

// SAFETY: the queue owns its items and hands each to exactly one thread;
// a slot is written by the tail-lock holder before its position is
// published, and read or taken only by the head-lock holder after.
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
        let segment = Segment::with_capacity(FIRST_SEGMENT);
        let cursor = |segment| CachePadded::new(Mutex::new(Cursor { segment, index: 0, position: 0 }));
        Self {
            head: cursor(Arc::clone(&segment)),
            tail: cursor(segment),
            head_position: CachePadded::new(AtomicUsize::new(0)),
            tail_position: CachePadded::new(AtomicUsize::new(0)),
        }
    }

    /// `Count`: a moment-in-time count.
    pub fn count(&self) -> usize {
        // Head first: the head never passes the tail, and a tail load that
        // follows an Acquire of the head sees at least the position the
        // dequeuer saw.
        let head = self.head_position.load(Ordering::Acquire);
        let tail = self.tail_position.load(Ordering::Acquire);
        tail.wrapping_sub(head)
    }

    /// `IsEmpty`
    pub fn is_empty(&self) -> bool {
        self.count() == 0
    }

    /// `Enqueue(item)`
    pub fn enqueue(&self, item: T) {
        let mut tail = self.tail.lock();
        let len = tail.segment.slots.len();
        if tail.index == len {
            let next = Segment::with_capacity((len * 2).min(MAX_SEGMENT));
            *tail.segment.next.lock() = Some(next);
        }
        // SAFETY: only the tail-lock holder writes, and this position is not
        // published yet, so no reader touches the slot.
        tail.slot().with_mut(|p| unsafe { (*p).write(item) });
        tail.advance();
        self.tail_position.store(tail.position, Ordering::Release);
    }

    /// Runs `f` on the head item with the head lock held, if there is one.
    fn with_head<R>(&self, f: impl FnOnce(&mut Cursor<T>) -> R) -> Option<R> {
        let mut head = self.head.lock();
        (head.position != self.tail_position.load(Ordering::Acquire)).then(|| f(&mut head))
    }

    /// `TryDequeue(out result)`
    pub fn try_dequeue(&self) -> Option<T> {
        self.with_head(|head| {
            // SAFETY: the position is published (checked by `with_head`
            // with an Acquire load), so the slot is initialized; only the
            // head-lock holder reads it, and advancing hands ownership to us.
            let item = head.slot().with(|p| unsafe { (*p).assume_init_read() });
            head.advance();
            self.head_position.store(head.position, Ordering::Release);
            item
        })
    }

    /// `TryPeek(out result)`: a clone of the head item.
    pub fn try_peek(&self) -> Option<T>
    where
        T: Clone,
    {
        // SAFETY: as in `try_dequeue`; the item is only borrowed.
        self.with_head(|head| head.slot().with(|p| unsafe { (*p).assume_init_ref().clone() }))
    }

    /// `Clear()`: removes the items present when it starts. Items enqueued
    /// meanwhile stay.
    pub fn clear(&self) {
        let mut head = self.head.lock();
        let end = self.tail_position.load(Ordering::Acquire);
        while head.position != end {
            // SAFETY: as in `try_dequeue`.
            let item = head.slot().with(|p| unsafe { (*p).assume_init_read() });
            head.advance();
            self.head_position.store(head.position, Ordering::Release);
            drop(item);
        }
    }

    /// `ToArray()`: a moment-in-time copy, front first. Blocks dequeuers
    /// while it copies; enqueuers carry on.
    pub fn to_array(&self) -> Vec<T>
    where
        T: Clone,
    {
        let head = self.head.lock();
        let end = self.tail_position.load(Ordering::Acquire);
        let mut items = Vec::with_capacity(end.wrapping_sub(head.position));
        let mut cursor = Cursor { segment: Arc::clone(&head.segment), index: head.index, position: head.position };
        while cursor.position != end {
            // SAFETY: positions before `end` are published and, with the
            // head lock held, nobody takes them.
            items.push(cursor.slot().with(|p| unsafe { (*p).assume_init_ref().clone() }));
            cursor.advance();
        }
        items
    }
}

impl<T> Drop for ConcurrentQueue<T> {
    fn drop(&mut self) {
        let end = self.tail_position.load(Ordering::Relaxed);
        let head = self.head.get_mut();
        while head.position != end {
            // SAFETY: `&mut self`: the published, untaken items are ours.
            head.slot().with_mut(|p| unsafe { (*p).assume_init_drop() });
            head.advance();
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
        let q = ConcurrentQueue::new();
        let running = std::sync::atomic::AtomicUsize::new(producers);
        std::thread::scope(|s| {
            let (q, running) = (&q, &running);
            for p in 0..producers {
                s.spawn(move || {
                    (0..per).for_each(|i| q.enqueue((p, i)));
                    running.fetch_sub(1, std::sync::atomic::Ordering::Release);
                });
            }
            let consumers: Vec<_> = (0..producers)
                .map(|_| {
                    s.spawn(move || {
                        let mut got = Vec::new();
                        loop {
                            // Looked at first: only a queue that is empty after
                            // the last producer has ended stays empty.
                            let is_last = running.load(std::sync::atomic::Ordering::Acquire) == 0;
                            match q.try_dequeue() {
                                Some(x) => got.push(x),
                                None if is_last => break got,
                                None => std::thread::yield_now(),
                            }
                        }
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
            assert!(q.is_empty());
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
