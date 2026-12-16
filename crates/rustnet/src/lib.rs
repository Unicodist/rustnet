//! # rustnet
//!
//! A .NET-style base class library for Rust. Modules mirror .NET namespaces,
//! type names match .NET, and methods use the .NET names in `snake_case`.
//!
//! Like .NET's NuGet packages, each namespace is a separate crate. This
//! umbrella crate re-exports them behind Cargo features (`collections` and
//! `linq` are on by default), so an app compiles only what it uses. See
//! `ROADMAP.md` in the repository for what is coming next.
//!
#![cfg_attr(feature = "linq", doc = include_str!("../docs/overview.md"))]

/// The `System` namespace.
pub mod system {
    pub use rustnet_system::{
        Base64FormattingOptions, Convert, ConvertToBase, DateTime, DateTimeKind, DayOfWeek, DisposedFlag, Exception,
        ExceptionKind, Guid, IConvertible, IDisposable, IFormattable, INumberBase, IParsable, Math, MathAbs,
        MathBigMul, MathDivRem, MathF, MathFloat, MathMinMax, MathSign, MidpointRounding, Result, StringExtensions,
        TimeSpan, TypeCode, Using, string, throw, throw_if_null, using,
    };

    /// `System.Globalization`
    pub mod globalization {
        pub use rustnet_system::globalization::{IFormatProvider, NumberFormatInfo, NumberStyles};
    }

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

    /// `System.Linq`
    #[cfg(feature = "linq")]
    pub mod linq {
        pub use rustnet_linq::{
            DefaultIfEmpty, Enumerable, Grouping, IEnumerable, Lookup, OrderedEnumerable, RangeIterator,
        };
    }
}

/// The equivalent of the default global usings of a .NET project
/// (`System`, `System.Collections.Generic`, `System.Linq`, `System.Text`).
pub mod prelude {
    #[cfg(feature = "collections")]
    pub use crate::system::collections::generic::*;
    #[cfg(feature = "linq")]
    pub use crate::system::linq::*;
    pub use crate::system::text::*;
    pub use crate::system::*;
}

/// Compiles and runs the examples in `README.md` as doctests.
#[cfg(all(doctest, feature = "linq"))]
#[doc = include_str!("../../../README.md")]
struct ReadmeDoctests;
