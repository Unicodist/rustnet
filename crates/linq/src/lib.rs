//! # rustnet-linq
//!
//! `System.Linq` for Rust: the standard query operators as methods on every
//! iterator, through the [`IEnumerable`] extension trait.
//!
//! ```
//! use rustnet_linq::prelude::*;
//!
//! struct Person { name: &'static str, age: u32, city: &'static str }
//! let people = [
//!     Person { name: "Ada", age: 36, city: "London" },
//!     Person { name: "Alan", age: 41, city: "London" },
//!     Person { name: "Grace", age: 85, city: "Arlington" },
//! ];
//!
//! let names = people.iter()
//!     .where_(|p| p.age > 40)
//!     .order_by(|p| p.name)
//!     .select(|p| p.name)
//!     .to_list();
//! assert_eq!(names.as_read_only(), ["Alan", "Grace"]);
//!
//! let by_city = people.iter().group_by(|p| p.city).select(|g| (*g.key(), g.count())).to_list();
//! assert_eq!(by_city.as_read_only(), [("London", 2), ("Arlington", 1)]);
//! ```
//!
//! ## Naming
//!
//! Operators keep their .NET names in `snake_case`. Where .NET overloads a
//! name with a predicate, the predicate form gets a `_where` suffix
//! (`First(pred)` is `first_where(pred)`). Where Rust's `Iterator` already
//! has an equivalent method with the same name, rustnet uses Rust's rather
//! than shadowing it:
//!
//! | .NET | rustnet |
//! |---|---|
//! | `Where` | `where_` (`where` is a Rust keyword) |
//! | `Count()` / `Count(pred)` | `count()` / `count_where(pred)` |
//! | `Any()` / `Any(pred)` | `has_any()` / `any(pred)` |
//! | `All(pred)` | `all(pred)` |
//! | `Skip`, `Take`, `SkipWhile`, `TakeWhile`, `Zip` | the `Iterator` methods of the same name |
//! | `Sum`, `Min`, `Max`, `MinBy`, `MaxBy` | `sum`, `min`, `max`, `min_by_key`, `max_by_key` |
//! | `Average` | `average` / `average_by(selector)`: a `Decimal` for `Decimal`, `f64` for other numbers |
//! | `Last()` | `last()` returns `Option`; `last_or_default`, `last_where` |
//!
//! Operators that throw in .NET (`First`, `Single`, `ElementAt`, `Average`,
//! `Aggregate`, `ToDictionary`) return `rustnet_system::Result`.

mod average;
mod enumerable;
mod ordered;

pub use average::Averageable;
pub use enumerable::{DefaultIfEmpty, Enumerable, Grouping, IEnumerable, Lookup, RangeIterator};
pub use ordered::OrderedEnumerable;

/// `using System.Linq;` plus the collection types LINQ produces.
pub mod prelude {
    pub use crate::{DefaultIfEmpty, Enumerable, Grouping, IEnumerable, Lookup, OrderedEnumerable, RangeIterator};
    pub use rustnet_collections::{Dictionary, HashSet, List};
}
