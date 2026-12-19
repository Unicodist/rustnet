//! # rustnet-system
//!
//! The `System` namespace of rustnet: the core types every other rustnet
//! crate builds on.
//!
//! | .NET                         | rustnet                                   |
//! |------------------------------|-------------------------------------------|
//! | `System.Exception` & friends | [`Exception`], [`ExceptionKind`], [`throw!`] |
//! | `System.Guid`                | [`Guid`]                                  |
//! | `System.TimeSpan`            | [`TimeSpan`]                              |
//! | `System.DateTime`            | [`DateTime`], [`DateTimeKind`], [`DayOfWeek`] |
//! | `System.Text.StringBuilder`  | [`StringBuilder`]                         |
//! | `System.Text.Encoding`       | [`Encoding`], [`Decoder`]                 |
//! | `System.String` statics      | [`string`] module                         |
//! | `System.String` methods      | [`StringExtensions`]                      |
//! | `System.IDisposable`, `using`| [`IDisposable`], [`Using`], [`using()`]   |
//! | `IFormattable`, `IParsable`, `INumberBase` | [`IFormattable`], [`IParsable`], [`INumberBase`] on every primitive number |
//! | `System.Math`, `System.MathF`, `MidpointRounding` | [`Math`], [`MathF`], [`MidpointRounding`] |
//! | `System.Globalization`       | [`globalization`] (`NumberFormatInfo`, `NumberStyles`, `IFormatProvider`) |
//! | `System.IAsyncDisposable`, `await using` | [`IAsyncDisposable`], [`using_async()`] |
//!
//! Conventions used across rustnet: type names match .NET, method names are
//! the .NET names in `snake_case`, and members that throw in .NET return
//! [`Result<T>`] with an [`Exception`] as the error.

mod convert;
mod date_format;
mod date_time;
mod date_time_offset;
mod disposable;
mod encoding;
mod exception;
pub mod globalization;
mod guid;
mod math;
mod number;
mod text;
mod time_span;
mod time_zone_info;

pub use convert::{Base64FormattingOptions, Convert, ConvertToBase, IConvertible, TypeCode};
pub use date_time::{DateTime, DateTimeKind, DayOfWeek};
pub use date_time_offset::DateTimeOffset;
pub use disposable::{DisposeAsyncFuture, DisposedFlag, IAsyncDisposable, IDisposable, Using, using, using_async};
pub use encoding::{Decoder, Encoding};
pub use exception::{Exception, ExceptionKind};
pub use guid::Guid;
pub use math::{Math, MathAbs, MathBigMul, MathDivRem, MathF, MathFloat, MathMinMax, MathSign, MidpointRounding};
pub use number::{IFormattable, INumberBase, IParsable};
pub use text::{StringBuilder, StringExtensions, string};
pub use time_span::TimeSpan;
pub use time_zone_info::{AdjustmentRule, TimeZoneInfo, TransitionTime, ZonedTime};

/// `Result<T, Exception>`: the return type of every member that throws in .NET.
///
/// The error type defaults to [`Exception`] but can be overridden, so a glob
/// import of this alias never breaks code that writes `Result<T, E>`.
pub type Result<T, E = Exception> = std::result::Result<T, E>;
