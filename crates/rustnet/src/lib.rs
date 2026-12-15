//! # rustnet
//!
//! A .NET-style base class library for Rust. Modules mirror .NET namespaces,
//! type names match .NET, and methods use the .NET names in `snake_case`.
//!
//! Like .NET's NuGet packages, each namespace is a separate crate. This
//! umbrella crate re-exports them behind Cargo features (`collections` and
//! `linq` are on by default; `threading` adds `Task`, `CancellationToken` and
//! friends), so an app compiles only what it uses. See
//! `ROADMAP.md` in the repository for what is coming next.
//!
#![cfg_attr(feature = "linq", doc = include_str!("../docs/overview.md"))]

/// The `System` namespace.
pub mod system {
    pub use rustnet_system::{
        DateTime, DateTimeKind, DayOfWeek, DisposeAsyncFuture, DisposedFlag, Exception, ExceptionKind, Guid,
        IAsyncDisposable, IDisposable, Result, StringExtensions, TimeSpan, Using, string, throw, throw_if_null, using,
        using_async,
    };

    /// `System.Text`
    pub mod text {
        pub use rustnet_system::StringBuilder;
    }

    /// `System.Collections`
    #[cfg(feature = "collections")]
    pub mod collections {
        /// `System.Collections.Generic`
        pub mod generic {
            pub use rustnet_collections::{
                Dictionary, HashSet, List, Queue, SortedDictionary, SortedSet, Stack, dict, list,
            };
        }
    }

    /// `System.Threading`
    #[cfg(feature = "threading")]
    pub mod threading {
        pub use rustnet_threading::{
            CancellationToken, CancellationTokenRegistration, CancellationTokenSource, PeriodicTimer, SemaphoreSlim,
            SemaphoreWaitAsync, Timeout, Timer, WhenCanceled,
        };

        /// `System.Threading.Tasks`
        pub mod tasks {
            pub use rustnet_threading::{Task, TaskCompletionSource, TaskStatus, ValueTask, WhenAny, YieldAwaitable};
        }
    }

    /// `System.Linq`
    #[cfg(feature = "linq")]
    pub mod linq {
        pub use rustnet_linq::{
            DefaultIfEmpty, Enumerable, Grouping, IEnumerable, Lookup, OrderedEnumerable, RangeIterator,
        };
    }
}

/// The equivalent of the implicit global usings of a .NET project
/// (`System`, `System.Collections.Generic`, `System.Linq`, `System.Text`,
/// `System.Threading`, `System.Threading.Tasks`), for the enabled features.
pub mod prelude {
    #[cfg(feature = "collections")]
    pub use crate::system::collections::generic::*;
    #[cfg(feature = "linq")]
    pub use crate::system::linq::*;
    pub use crate::system::text::*;
    #[cfg(feature = "threading")]
    pub use crate::system::threading::tasks::*;
    #[cfg(feature = "threading")]
    pub use crate::system::threading::*;
    pub use crate::system::*;
}

/// Compiles and runs the examples in `README.md` as doctests.
#[cfg(all(doctest, feature = "linq"))]
#[doc = include_str!("../../../README.md")]
struct ReadmeDoctests;
