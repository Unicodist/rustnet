//! # rustnet-collections
//!
//! `System.Collections.Generic` for Rust.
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
//! | `KeyNotFoundException`                 | `ExceptionKind::KeyNotFoundException` |
//!
//! Members that throw in .NET return `rustnet_system::Result`. Indexers
//! (`list[i]`, `dict[&k]`) panic with the .NET exception text instead, since
//! Rust's `Index` trait cannot return a `Result`; use `get` to handle the
//! failure.

mod dictionary;
mod list;
mod sets_queues;

pub use dictionary::{Dictionary, SortedDictionary};
pub use list::List;
pub use sets_queues::{HashSet, Queue, SortedSet, Stack};
