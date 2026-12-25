//! # rustnet-system
//!
//! The `System` namespace of rustnet: the core types every other rustnet
//! crate builds on.
//!
//! | .NET                         | rustnet                                   |
//! |------------------------------|-------------------------------------------|
//! | `System.Exception` & friends | [`Exception`], [`ExceptionKind`], [`throw!`] |
//! | `System.Guid`                | [`Guid`]                                  |
//! | `System.Decimal`, C#'s `1.5m` | [`Decimal`], [`decimal!`]                |
//! | `System.TimeSpan`            | [`TimeSpan`]                              |
//! | `System.DateTime`            | [`DateTime`], [`DateTimeKind`], [`DayOfWeek`] |
//! | `System.DateTimeOffset`, `TimeZoneInfo` | [`DateTimeOffset`], [`TimeZoneInfo`] |
//! | `System.DateOnly`, `System.TimeOnly` | [`DateOnly`], [`TimeOnly`]       |
//! | `System.Text.StringBuilder`  | [`StringBuilder`]                         |
//! | `String.Format`, `AppendFormat`, `CompositeFormat`, `ICustomFormatter` | [`string_format!`], [`append_format!`], [`string::format`], [`CompositeFormat`], [`FormatArg`], [`ICustomFormatter`] |
//! | `System.Text.Encoding`       | [`Encoding`], [`Decoder`]                 |
//! | `System.String` statics      | [`string`] module                         |
//! | `System.String` methods      | [`StringExtensions`]                      |
//! | `System.IDisposable`, `using`| [`IDisposable`], [`Using`], [`using()`]   |
//! | `IFormattable`, `IParsable`, `INumberBase` | [`IFormattable`], [`IParsable`], [`INumberBase`] on every primitive number and [`Decimal`] |
//! | `System.Math`, `System.MathF`, `MidpointRounding` | [`Math`], [`MathF`], [`MidpointRounding`] |
//! | `System.Globalization`       | [`globalization`] (`NumberFormatInfo`, `NumberStyles`, `DateTimeStyles`, `IFormatProvider`) |
//! | `System.Random`              | [`Random`], [`Random::shared`]            |
//! | `System.Lazy<T>`             | [`Lazy`]                                  |
//! | `System.Version`             | [`Version`]                               |
//! | `System.Environment` (+ `SpecialFolder`, `EnvironmentVariableTarget`) | [`Environment`], [`SpecialFolder`], [`SpecialFolderOption`], [`EnvironmentVariableTarget`], [`ProcessCpuUsage`] |
//! | `System.OperatingSystem`, `System.PlatformID` | [`OperatingSystem`], [`PlatformID`] |
//! | `System.IAsyncDisposable`, `await using` | [`IAsyncDisposable`], [`using_async()`] |
//!
//! With the `serde` feature the value types ([`Guid`], [`DateTime`],
//! [`DateTimeOffset`], [`DateOnly`], [`TimeOnly`], [`TimeSpan`], [`Decimal`],
//! [`Version`] and [`DayOfWeek`]) work in JSON, configuration and any other
//! serde format, with the text `System.Text.Json` uses. A
//! [`Decimal`] in JSON needs the `json` feature.
//!
//! Conventions used across rustnet: type names match .NET, method names are
//! the .NET names in `snake_case`, and members that throw in .NET return
//! [`Result<T>`] with an [`Exception`] as the error.

mod composite;
mod convert;
mod date_format;
mod date_only;
mod date_parse;
mod date_time;
mod date_time_offset;
mod decimal;
mod disposable;
mod encoding;
mod environment;
mod exception;
pub mod globalization;
mod guid;
mod lazy;
mod math;
mod number;
mod operating_system;
mod random;
#[cfg(feature = "serde")]
mod serialization;
mod text;
mod time_only;
mod time_span;
mod time_span_text;
mod time_zone_info;
mod version;

#[doc(hidden)]
pub use composite::__private as __private_composite;
pub use composite::{CompositeFormat, FormatArg, ICustomFormatter};
pub use convert::{Base64FormattingOptions, Convert, ConvertToBase, IConvertible, TypeCode};
pub use date_only::DateOnly;
pub use date_time::{DateTime, DateTimeKind, DayOfWeek};
pub use date_time_offset::DateTimeOffset;
pub use decimal::{Decimal, DecimalOperand};
pub use disposable::{DisposeAsyncFuture, DisposedFlag, IAsyncDisposable, IDisposable, Using, using, using_async};
pub use encoding::{Decoder, Encoding};
pub use environment::{Environment, EnvironmentVariableTarget, ProcessCpuUsage, SpecialFolder, SpecialFolderOption};
pub use exception::{Exception, ExceptionKind};
pub use guid::Guid;
pub use lazy::Lazy;
pub use math::{
    Math, MathAbs, MathBigMul, MathDivRem, MathF, MathFloat, MathMinMax, MathRound, MathSign, MidpointRounding,
};
#[doc(hidden)]
pub use number::__private as __private_number;
pub use number::{IFormattable, INumberBase, IParsable};
pub use operating_system::{OperatingSystem, PlatformID};
pub use random::{Random, RandomFloat, RandomInteger, SharedRandom};
#[cfg(feature = "serde")]
#[doc(hidden)]
pub use serialization::{
    collections as __serialization, conversion_error as __conversion_error, serialize_value as __serialize_value,
};
pub use text::{StringBuilder, StringExtensions, string};
pub use time_only::TimeOnly;
pub use time_span::TimeSpan;
pub use time_zone_info::{AdjustmentRule, TimeZoneInfo, TransitionTime, ZonedTime};
pub use version::Version;

/// `Result<T, Exception>`: the return type of every member that throws in .NET.
///
/// The error type defaults to [`Exception`] but can be overridden, so a glob
/// import of this alias never breaks code that writes `Result<T, E>`.
pub type Result<T, E = Exception> = std::result::Result<T, E>;
