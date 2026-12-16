//! # rustnet
//!
//! A .NET-style base class library for Rust. Modules mirror .NET namespaces,
//! type names match .NET, and methods use the .NET names in `snake_case`.
//!
//! Like .NET's NuGet packages, each namespace is a separate crate. This
//! umbrella crate re-exports them behind Cargo features (`collections`,
//! `linq`, `io` and `dependency-injection` are on by default), so an app
//! compiles only what it uses. See
//! `ROADMAP.md` in the repository for what is coming next.
//!
#![cfg_attr(feature = "linq", doc = include_str!("../docs/overview.md"))]

/// The `System` namespace.
pub mod system {
    pub use rustnet_system::{
        DateTime, DateTimeKind, DayOfWeek, DisposedFlag, Exception, ExceptionKind, Guid, IDisposable, Result,
        StringExtensions, TimeSpan, Using, string, throw, throw_if_null, using,
    };

    /// `System.Text`
    pub mod text {
        pub use rustnet_system::{Decoder, Encoding, StringBuilder};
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

    /// `System.IO`
    #[cfg(feature = "io")]
    pub mod io {
        pub use rustnet_io::*;
    }

    /// `System.Linq`
    #[cfg(feature = "linq")]
    pub mod linq {
        pub use rustnet_linq::{
            DefaultIfEmpty, Enumerable, Grouping, IEnumerable, Lookup, OrderedEnumerable, RangeIterator,
        };
    }
}

/// The `Microsoft` namespace: `Microsoft.Extensions.*` and, later,
/// `Microsoft.EntityFrameworkCore` and `Microsoft.AspNetCore`.
pub mod microsoft {
    /// `Microsoft.Extensions`
    pub mod extensions {
        /// `Microsoft.Extensions.DependencyInjection`: the container, plus
        /// [`abstractions`](dependency_injection::abstractions) for library
        /// authors.
        #[cfg(feature = "dependency-injection")]
        pub mod dependency_injection {
            pub use rustnet_extensions_dependency_injection::*;
        }
    }
}

/// The equivalent of the default global usings of a .NET project
/// (`System`, `System.Collections.Generic`, `System.IO`, `System.Linq`,
/// `System.Text`).
///
/// `System.IO` brings `File`, `Path` and `Directory`, which share names
/// with `std::fs::File` and `std::path::Path`; an explicit `use` of the std
/// type takes precedence over the prelude's glob import.
pub mod prelude {
    #[cfg(feature = "dependency-injection")]
    pub use crate::microsoft::extensions::dependency_injection::{
        IServiceProvider, IServiceScope, IServiceScopeFactory, Injectable, ServiceCollection,
        ServiceCollectionContainerBuilderExtensions, ServiceDescriptor, ServiceLifetime, ServiceProvider,
        ServiceProviderExt, ServiceProviderOptions, ServiceScope,
    };
    #[cfg(feature = "collections")]
    pub use crate::system::collections::generic::*;
    #[cfg(feature = "io")]
    pub use crate::system::io::*;
    #[cfg(feature = "linq")]
    pub use crate::system::linq::*;
    pub use crate::system::text::*;
    pub use crate::system::*;
}

/// Compiles and runs the examples in `README.md` as doctests.
#[cfg(all(doctest, feature = "linq"))]
#[doc = include_str!("../../../README.md")]
struct ReadmeDoctests;
