//! # rustnet-collections
//!
//! `System.Collections.Generic` and `System.Collections.ObjectModel` for Rust.
//!
//! | .NET                                   | rustnet                 |
//! |----------------------------------------|-------------------------|
//! | `List<T>`                              | [`List`], [`list!`]     |
//! | `Dictionary<TKey, TValue>`             | [`Dictionary`], [`dict!`] |
//! | `SortedDictionary<TKey, TValue>`       | [`SortedDictionary`]    |
//! | `HashSet<T>`                           | [`HashSet`]             |
//! | `SortedSet<T>`                         | [`SortedSet`]           |
//! | `Queue<T>`                             | [`Queue`]               |
//! | `Stack<T>`                             | [`Stack`]               |
//! | `LinkedList<T>`, `LinkedListNode<T>`   | [`LinkedList`], [`LinkedListNode`] |
//! | `PriorityQueue<TElement, TPriority>`   | [`PriorityQueue`]       |
//! | `SortedList<TKey, TValue>`             | [`SortedList`]          |
//! | `IComparer<T>`, `Comparer<T>.Default`  | [`IComparer`], [`DefaultComparer`] |
//! | `ReadOnlyCollection<T>`                | [`ReadOnlyCollection`]  |
//! | `ReadOnlyDictionary<TKey, TValue>`     | [`ReadOnlyDictionary`]  |
//! | `ObservableCollection<T>`              | [`ObservableCollection`] |
//! | `INotifyCollectionChanged`, `INotifyPropertyChanged` | [`INotifyCollectionChanged`], [`INotifyPropertyChanged`] |
//! | `KeyNotFoundException`                 | `ExceptionKind::KeyNotFoundException` |
//!
//! Members that throw in .NET return `rustnet_system::Result`. Indexers
//! (`list[i]`, `dict[&k]`) panic with the .NET exception text instead, since
//! Rust's `Index` trait cannot return a `Result`; use `get` to handle the
//! failure.

mod comparer;
mod dictionary;
pub mod linked_list;
mod list;
mod object_model;
mod priority_queue;
#[cfg(feature = "serde")]
mod serialization;
mod sets_queues;
pub mod sorted_list;

pub use comparer::{DefaultComparer, IComparer};
pub use dictionary::{Dictionary, SortedDictionary};
pub use linked_list::{LinkedList, LinkedListNode};
pub use list::List;
pub use object_model::{
    EventToken, INotifyCollectionChanged, INotifyPropertyChanged, NotifyCollectionChangedAction,
    NotifyCollectionChangedEventArgs, ObservableCollection, PropertyChangedEventArgs, ReadOnlyCollection,
    ReadOnlyDictionary,
};
pub use priority_queue::PriorityQueue;
pub use sets_queues::{HashSet, Queue, SortedSet, Stack};
pub use sorted_list::SortedList;
