//! # rustnet
//!
//! A .NET-style base class library for Rust. Modules mirror .NET namespaces,
//! type names match .NET, and methods use the .NET names in `snake_case`.
//!
//! ```
//! use rustnet::prelude::*;
//!
//! let mut orders: List<(Guid, &str, f64)> = List::new();
//! orders.add((Guid::new_guid(), "books", 12.5));
//! orders.add((Guid::new_guid(), "games", 60.0));
//! orders.add((Guid::new_guid(), "books", 7.5));
//!
//! let totals = orders.iter()
//!     .group_by(|o| o.1)
//!     .select(|g| (*g.key(), g.iter().sum_by(|o| o.2)))
//!     .order_by_descending(|t| t.1 as i64)
//!     .to_list();
//! assert_eq!(totals[0], ("games", 60.0));
//!
//! let mut sb = StringBuilder::new();
//! sb.append_join(", ", totals.iter().select(|t| t.0));
//! assert_eq!(sb.to_string(), "games, books");
//! ```
//!
//! | .NET namespace                | rustnet module                          |
//! |-------------------------------|-----------------------------------------|
//! | `System`                      | [`system`]                              |
//! | `System.Text`                 | [`system::text`]                        |
//! | `System.Collections.Generic`  | [`system::collections::generic`]        |
//! | `System.Linq`                 | [`system::linq`]                        |
//!
//! See `ROADMAP.md` in the repository for what is coming next.

/// The `System` namespace.
pub mod system {
    pub use rustnet_system::{
        DateTime, DateTimeKind, DayOfWeek, DisposedFlag, Exception, ExceptionKind, Guid, IDisposable, Result,
        StringExtensions, TimeSpan, Using, string, throw, throw_if_null, using,
    };

    /// `System.Text`
    pub mod text {
        pub use rustnet_system::StringBuilder;
    }

    /// `System.Collections`
    pub mod collections {
        /// `System.Collections.Generic`
        pub mod generic {
            pub use rustnet_collections::{
                Dictionary, HashSet, List, Queue, SortedDictionary, SortedSet, Stack, dict, list,
            };
        }
    }

    /// `System.Linq`
    pub mod linq {
        pub use rustnet_linq::{Enumerable, Grouping, IEnumerable, Lookup, OrderedEnumerable};
    }
}

/// The equivalent of the default global usings of a .NET project
/// (`System`, `System.Collections.Generic`, `System.Linq`, `System.Text`).
pub mod prelude {
    pub use crate::system::collections::generic::*;
    pub use crate::system::linq::*;
    pub use crate::system::text::*;
    pub use crate::system::*;
}

/// Compiles and runs the examples in `README.md` as doctests.
#[cfg(doctest)]
#[doc = include_str!("../../../README.md")]
struct ReadmeDoctests;
