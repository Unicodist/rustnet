//! # rustnet-collections-immutable
//!
//! `System.Collections.Immutable` for Rust: persistent collections whose
//! "modifying" methods return a new collection and leave the original
//! untouched. Versions share structure, so a change costs O(log n) rather
//! than a copy, cloning is O(1), and every collection is `Send + Sync` when
//! its elements are: share them across threads without locks.
//!
//! | .NET | rustnet | Backed by |
//! |---|---|---|
//! | `ImmutableList<T>` (+ `Builder`) | [`ImmutableList`], [`ImmutableListBuilder`] | RRB tree ([`imbl::Vector`]) |
//! | `ImmutableArray<T>` (+ `Builder`) | [`ImmutableArray`], [`ImmutableArrayBuilder`] | `Arc<[T]>` |
//! | `ImmutableDictionary<K, V>` (+ `Builder`) | [`ImmutableDictionary`], [`ImmutableDictionaryBuilder`] | HAMT ([`imbl::HashMap`]) |
//! | `ImmutableSortedDictionary<K, V>` (+ `Builder`) | [`ImmutableSortedDictionary`], [`ImmutableSortedDictionaryBuilder`] | B-tree ([`imbl::OrdMap`]) |
//! | `ImmutableHashSet<T>` (+ `Builder`) | [`ImmutableHashSet`], [`ImmutableHashSetBuilder`] | HAMT |
//! | `ImmutableSortedSet<T>` (+ `Builder`) | [`ImmutableSortedSet`], [`ImmutableSortedSetBuilder`] | B-tree ([`imbl::OrdSet`]) |
//! | `ImmutableStack<T>` | [`ImmutableStack`] | shared linked list |
//! | `ImmutableQueue<T>` | [`ImmutableQueue`] | two stacks, as in .NET |
//! | `ToImmutableList()`, `ToImmutableDictionary()`, ... | [`ImmutableEnumerable`] | |
//!
//! ```
//! use rustnet_collections_immutable::{ImmutableEnumerable, ImmutableList};
//!
//! let primes = [2, 3, 5, 7].into_iter().to_immutable_list();
//! let more = primes.add(11);
//! assert_eq!(primes.count(), 4);
//! assert_eq!(more.count(), 5);
//!
//! let by_parity = (1..=6).to_immutable_dictionary(|n| *n, |n| n % 2 == 0).unwrap();
//! assert!(by_parity[&4]);
//! ```
//!
//! Every method that returns a new collection is `#[must_use]`, so calling
//! `list.add(x);` and dropping the result is a compiler warning rather than
//! a silent bug. Elements must be `Clone`: updating a shared node copies it.

mod array;
mod dictionary;
mod errors;
mod list;
#[cfg(feature = "serde")]
mod serialization;
mod set;
mod stack_queue;

pub use array::{ImmutableArray, ImmutableArrayBuilder};
pub use dictionary::{
    ImmutableDictionary, ImmutableDictionaryBuilder, ImmutableSortedDictionary, ImmutableSortedDictionaryBuilder,
};
pub use imbl;
pub use list::{ImmutableList, ImmutableListBuilder, ListIter};
pub use set::{
    HashSetIntoIter, HashSetIter, ImmutableHashSet, ImmutableHashSetBuilder, ImmutableSortedSet,
    ImmutableSortedSetBuilder,
};
pub use stack_queue::{ImmutableQueue, ImmutableStack, QueueIter, StackIter};

use rustnet_system::Result;
use std::fmt::Debug;
use std::hash::Hash;

/// The `ToImmutable*` LINQ extension methods, on every iterator.
pub trait ImmutableEnumerable: Iterator + Sized {
    /// `ToImmutableList()`
    fn to_immutable_list(self) -> ImmutableList<Self::Item>
    where
        Self::Item: Clone,
    {
        self.collect()
    }

    /// `ToImmutableArray()`
    fn to_immutable_array(self) -> ImmutableArray<Self::Item> {
        self.collect()
    }

    /// `ToImmutableHashSet()`
    fn to_immutable_hash_set(self) -> ImmutableHashSet<Self::Item>
    where
        Self::Item: Hash + Eq + Clone,
    {
        self.collect()
    }

    /// `ToImmutableSortedSet()`
    fn to_immutable_sorted_set(self) -> ImmutableSortedSet<Self::Item>
    where
        Self::Item: Ord + Clone,
    {
        self.collect()
    }

    /// `ToImmutableStack()` (pushes in order: the last item ends up on top).
    fn to_immutable_stack(self) -> ImmutableStack<Self::Item> {
        self.collect()
    }

    /// `ToImmutableQueue()`
    fn to_immutable_queue(self) -> ImmutableQueue<Self::Item>
    where
        Self::Item: Clone,
    {
        self.collect()
    }

    /// `ToImmutableDictionary(keySelector, elementSelector)`: fails with
    /// `ArgumentException` on a key repeated with a different value.
    fn to_immutable_dictionary<K, V>(
        self,
        mut key_selector: impl FnMut(&Self::Item) -> K,
        mut element_selector: impl FnMut(&Self::Item) -> V,
    ) -> Result<ImmutableDictionary<K, V>>
    where
        K: Hash + Eq + Clone + Debug,
        V: Clone + PartialEq,
    {
        ImmutableDictionary::create_range(self.map(|x| (key_selector(&x), element_selector(&x))))
    }

    /// `ToImmutableSortedDictionary(keySelector, elementSelector)`: fails
    /// with `ArgumentException` on a key repeated with a different value.
    fn to_immutable_sorted_dictionary<K, V>(
        self,
        mut key_selector: impl FnMut(&Self::Item) -> K,
        mut element_selector: impl FnMut(&Self::Item) -> V,
    ) -> Result<ImmutableSortedDictionary<K, V>>
    where
        K: Ord + Clone + Debug,
        V: Clone + PartialEq,
    {
        ImmutableSortedDictionary::create_range(self.map(|x| (key_selector(&x), element_selector(&x))))
    }
}

impl<I: Iterator> ImmutableEnumerable for I {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn to_immutable_extensions() {
        let words = ["pear", "apple", "fig", "apple"];
        assert_eq!(words.iter().to_immutable_list().count(), 4);
        assert_eq!(words.iter().to_immutable_array().length(), 4);
        assert_eq!(words.iter().to_immutable_hash_set().count(), 3);
        assert_eq!(words.iter().to_immutable_sorted_set().min(), Some(&&"apple"));
        assert_eq!(words.iter().to_immutable_stack().peek().unwrap(), &&"apple");
        assert_eq!(words.iter().to_immutable_queue().peek().unwrap(), &&"pear");
        let lengths = words.iter().to_immutable_dictionary(|w| **w, |w| w.len()).unwrap();
        assert_eq!(lengths["fig"], 3);
        let sorted = words.iter().to_immutable_sorted_dictionary(|w| w.len(), |w| **w);
        // "pear" and "fig"... lengths 4,5,3,5: "apple" twice with the same value is fine.
        assert_eq!(sorted.unwrap().keys().copied().collect::<Vec<_>>(), [3, 4, 5]);
        assert!(["a", "b"].iter().to_immutable_dictionary(|_| 1, |w| **w).is_err());
    }

    #[test]
    fn all_collections_are_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<ImmutableList<String>>();
        assert_send_sync::<ImmutableArray<String>>();
        assert_send_sync::<ImmutableDictionary<String, String>>();
        assert_send_sync::<ImmutableSortedDictionary<String, String>>();
        assert_send_sync::<ImmutableHashSet<String>>();
        assert_send_sync::<ImmutableSortedSet<String>>();
    }
}
