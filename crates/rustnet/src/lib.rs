//! # rustnet
//!
//! A .NET-style base class library for Rust. Modules mirror .NET namespaces,
//! type names match .NET, and methods use the .NET names in `snake_case`.
//!
//! Like .NET's NuGet packages, each namespace is a separate crate. This
//! umbrella crate re-exports them behind Cargo features (`collections`, `immutable`,
//! `concurrent`, `linq`, `io`, `dependency-injection` and `options` are on by default; `threading` adds
//! `Task`, `CancellationToken` and friends), so an app compiles only what it uses. See
//! `ROADMAP.md` in the repository for what is coming next.
//!
#![cfg_attr(feature = "linq", doc = include_str!("../docs/overview.md"))]

/// The `System` namespace.
pub mod system {
    pub use rustnet_system::{
        AdjustmentRule, Base64FormattingOptions, Convert, ConvertToBase, DateTime, DateTimeKind, DateTimeOffset,
        DayOfWeek, DisposeAsyncFuture, DisposedFlag, Exception, ExceptionKind, Guid, IAsyncDisposable, IConvertible,
        IDisposable, IFormattable, INumberBase, IParsable, Math, MathAbs, MathBigMul, MathDivRem, MathF, MathFloat,
        MathMinMax, MathSign, MidpointRounding, Result, StringExtensions, TimeSpan, TimeZoneInfo, TransitionTime,
        TypeCode, Using, ZonedTime, string, throw, throw_if_null, using, using_async,
    };

    /// `System.Globalization`
    pub mod globalization {
        pub use rustnet_system::globalization::{IFormatProvider, NumberFormatInfo, NumberStyles};
    }

    /// `System.Text`
    pub mod text {
        pub use rustnet_system::{Decoder, Encoding, StringBuilder};
    }

    /// `System.Collections`
    #[cfg(any(feature = "collections", feature = "immutable", feature = "concurrent"))]
    pub mod collections {
        /// `System.Collections.Generic`
        #[cfg(feature = "collections")]
        pub mod generic {
            pub use rustnet_collections::{
                DefaultComparer, Dictionary, HashSet, IComparer, LinkedList, LinkedListNode, List, PriorityQueue,
                Queue, SortedDictionary, SortedList, SortedSet, Stack, dict, list,
            };
        }

        /// `System.Collections.ObjectModel`
        #[cfg(feature = "collections")]
        pub mod object_model {
            pub use rustnet_collections::{ObservableCollection, ReadOnlyCollection, ReadOnlyDictionary};
        }

        /// `System.Collections.Concurrent`
        #[cfg(feature = "concurrent")]
        pub mod concurrent {
            pub use rustnet_collections_concurrent::*;
        }

        /// `System.Collections.Immutable`
        #[cfg(feature = "immutable")]
        pub mod immutable {
            pub use rustnet_collections_immutable::*;
        }

        /// `System.Collections.Specialized`
        #[cfg(feature = "collections")]
        pub mod specialized {
            pub use rustnet_collections::{
                EventToken, INotifyCollectionChanged, NotifyCollectionChangedAction, NotifyCollectionChangedEventArgs,
            };
        }
    }

    /// `System.ComponentModel`
    #[cfg(feature = "collections")]
    pub mod component_model {
        pub use rustnet_collections::{EventToken, INotifyPropertyChanged, PropertyChangedEventArgs};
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

        /// `Microsoft.Extensions.Primitives`: change tokens.
        #[cfg(feature = "primitives")]
        pub mod primitives {
            pub use rustnet_extensions_primitives::*;
        }

        /// `Microsoft.Extensions.Options`: `IOptions<T>`,
        /// `IOptionsSnapshot<T>`, `IOptionsMonitor<T>` and the
        /// `services.configure::<T>(...)` extensions.
        #[cfg(feature = "options")]
        pub mod options {
            pub use rustnet_extensions_options::*;
        }
    }
}

/// The equivalent of the implicit global usings of a .NET project
/// (`System`, `System.Collections.Generic`, `System.IO`, `System.Linq`,
/// `System.Text`, `System.Threading`, `System.Threading.Tasks`), for the
/// enabled features.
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
    #[cfg(feature = "options")]
    pub use crate::microsoft::extensions::options::{
        IOptions, IOptionsMonitor, IOptionsSnapshot, OptionsServiceCollectionExtensions,
    };
    #[cfg(feature = "collections")]
    pub use crate::system::collections::generic::*;
    #[cfg(feature = "io")]
    pub use crate::system::io::*;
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
