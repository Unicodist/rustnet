//! # rustnet-linq-async
//!
//! `System.Linq.AsyncEnumerable` for Rust: `IAsyncEnumerable<T>` query
//! operators on every [`Stream`], and async iterators with `yield_return`.
//!
//! ```
//! use rustnet_linq_async::prelude::*;
//! use std::time::Duration;
//!
//! // `async IAsyncEnumerable<int> Numbers()` with `yield return`.
//! fn numbers() -> impl IAsyncEnumerable<Item = i32> {
//!     async_enumerable(async |mut y| {
//!         for i in 1..=10 {
//!             tokio::time::sleep(Duration::from_millis(1)).await;
//!             y.yield_return(i).await;
//!         }
//!     })
//! }
//!
//! # #[tokio::main(flavor = "current_thread")]
//! # async fn main() {
//! let squares = numbers()
//!     .where_(|n| n % 2 == 0)
//!     .select(|n| n * n)
//!     .order_by_descending(|n| *n)
//!     .to_list_async()
//!     .await;
//! assert_eq!(squares.as_read_only(), [100, 64, 36, 16, 4]);
//!
//! let first_big = numbers().first_where_async(|n| *n > 7).await;
//! assert_eq!(first_big.ok(), Some(8));
//! # }
//! ```
//!
//! ## Shape
//!
//! - **Sources**: [`async_enumerable`] and [`try_async_enumerable`] (C# async
//!   iterators), [`AsyncEnumerable`]`::range/repeat/empty`,
//!   [`ToAsyncEnumerable::to_async_enumerable`] for any `IntoIterator`, and
//!   every existing `Stream` (channel readers, `tokio-stream`, `futures`).
//! - **Intermediate operators** are lazy and return streams, named as in
//!   `rustnet-linq` (`where_`, `select`, `select_many`, `take`, `order_by`,
//!   `group_by`, `join`, ...). Async callbacks use the `_await` suffix
//!   (`select_await`, `where_await`).
//! - **Terminal operators** end in `_async` and return futures:
//!   `to_list_async`, `first_async`, `count_async`, `sum_async`, ... Those
//!   that throw in .NET return `rustnet_system::Result`.
//! - **Fallible sequences** (`Stream<Item = Result<T>>`) get
//!   `try_to_list_async`, `try_to_array_async` and `try_for_each_async`,
//!   which stop at the first error like `await foreach` rethrowing it.
//! - **Cancellation** (feature `threading`, on by default):
//!   [`with_cancellation`](IAsyncEnumerable::with_cancellation) ends the
//!   sequence with `OperationCanceledException` once the token is canceled.
//!
//! The crate is runtime-agnostic; only `with_cancellation` needs
//! `rustnet-threading` (and so Tokio).
//!
//! ## With `futures::StreamExt`
//!
//! `take`, `skip`, `zip`, `take_while`, `skip_while` and `chunk` share names
//! with `futures::StreamExt`/`tokio_stream::StreamExt` methods and behave the
//! same way. If both traits are in scope, call one with fully qualified
//! syntax (`IAsyncEnumerable::take(s, 3)`).

pub mod adapters;
mod async_enumerable;
mod generator;
mod ordered;

pub use async_enumerable::{AsyncEnumerable, IAsyncEnumerable, NextAsync, ToAsyncEnumerable};
pub use futures_core::Stream;
pub use generator::{AsyncIterator, TryAsyncIterator, YieldReturn, Yielder, async_enumerable, try_async_enumerable};
pub use ordered::OrderedAsyncEnumerable;
pub use rustnet_linq::{Grouping, Lookup};

/// `using System.Linq;` for async sequences.
pub mod prelude {
    pub use crate::{
        AsyncEnumerable, IAsyncEnumerable, OrderedAsyncEnumerable, ToAsyncEnumerable, Yielder, async_enumerable,
        try_async_enumerable,
    };
    pub use rustnet_collections::{Dictionary, HashSet, List};
}
