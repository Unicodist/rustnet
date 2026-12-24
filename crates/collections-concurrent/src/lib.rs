//! # rustnet-collections-concurrent
//!
//! `System.Collections.Concurrent` for Rust: thread-safe collections whose
//! methods all take `&self`, so they can be shared between threads through
//! an `Arc` or a scoped reference with no outer lock.
//!
//! | .NET | rustnet |
//! |---|---|
//! | `ConcurrentDictionary<TKey, TValue>` | [`ConcurrentDictionary`] (lock-striped `hashbrown` shards) |
//! | `ConcurrentQueue<T>` | [`ConcurrentQueue`] (two-lock segmented queue) |
//! | `ConcurrentStack<T>` | [`ConcurrentStack`] |
//! | `ConcurrentBag<T>` | [`ConcurrentBag`] (per-thread stripes with work stealing) |
//! | `BlockingCollection<T>` | [`BlockingCollection`] |
//! | `IProducerConsumerCollection<T>` | [`IProducerConsumerCollection`] |
//!
//! Like .NET, `try_*` methods report absence with `Option` rather than
//! failing, values come back by value (cloned; store an `Arc` for large
//! values), and `count`/`to_array` are moment-in-time snapshots.
//!
//! ```
//! use rustnet_collections_concurrent::{ConcurrentDictionary, ConcurrentQueue};
//! use std::sync::Arc;
//!
//! let work = Arc::new(ConcurrentQueue::new());
//! let results = Arc::new(ConcurrentDictionary::new());
//! (1..=100).for_each(|n| work.enqueue(n));
//! let workers: Vec<_> = (0..4)
//!     .map(|_| {
//!         let (work, results) = (Arc::clone(&work), Arc::clone(&results));
//!         std::thread::spawn(move || {
//!             while let Some(n) = work.try_dequeue() {
//!                 results.try_add(n, n * n);
//!             }
//!         })
//!     })
//!     .collect();
//! workers.into_iter().for_each(|w| w.join().unwrap());
//! assert_eq!(results.count(), 100);
//! assert_eq!(results.get(&12).unwrap(), 144);
//! ```

mod bag;
#[cfg(not(loom))]
mod blocking;
#[cfg(not(loom))]
mod dictionary;
pub mod queue;
#[cfg(feature = "serde")]
mod serialization;
mod stack;
mod sync;

pub use bag::ConcurrentBag;
#[cfg(not(loom))]
pub use blocking::{BlockingCollection, ConsumingIter, ToArray};
#[cfg(not(loom))]
pub use dictionary::{ConcurrentDictionary, IntoIter as DictionaryIntoIter, Iter as DictionaryIter};
pub use queue::{ConcurrentQueue, IntoIter as QueueIntoIter};
pub use stack::ConcurrentStack;

/// `IProducerConsumerCollection<T>`: a thread-safe collection that
/// [`BlockingCollection`] can wrap.
pub trait IProducerConsumerCollection<T> {
    /// `TryAdd(item)`: gives the item back if the collection refuses it.
    fn try_add(&self, item: T) -> Result<(), T>;
    /// `TryTake(out item)`
    fn try_take(&self) -> Option<T>;
    /// `Count`
    fn count(&self) -> usize;
}

#[cfg(all(test, not(loom)))]
mod tests {
    use super::*;

    #[test]
    fn all_collections_are_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<ConcurrentQueue<String>>();
        assert_send_sync::<ConcurrentStack<String>>();
        assert_send_sync::<ConcurrentBag<String>>();
        assert_send_sync::<ConcurrentDictionary<String, String>>();
        assert_send_sync::<BlockingCollection<String>>();
    }
}
