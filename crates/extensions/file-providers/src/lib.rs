//! # rustnet-extensions-file-providers
//!
//! `Microsoft.Extensions.FileProviders` for Rust: read-only access to files
//! wherever they are, by paths such as `/css/site.css`. Static files are
//! served through it.
//!
//! | .NET | rustnet |
//! |---|---|
//! | `IFileProvider`, `IFileInfo`, `IDirectoryContents` | [`IFileProvider`], [`IFileInfo`], [`IDirectoryContents`] |
//! | `PhysicalFileProvider`, `ExclusionFilters` | [`PhysicalFileProvider`], [`ExclusionFilters`] |
//! | `CompositeFileProvider`, `NullFileProvider` | [`CompositeFileProvider`], [`NullFileProvider`] |
//! | `NotFoundFileInfo`, `NotFoundDirectoryContents` | [`NotFoundFileInfo`], [`NotFoundDirectoryContents`] |
//!
//! ```
//! use rustnet_extensions_file_providers::*;
//!
//! let files = PhysicalFileProvider::new(std::env::current_dir()?)?;
//! let manifest = files.get_file_info("/Cargo.toml");
//! assert!(manifest.exists() && manifest.length() > 0);
//! // A path can't leave the root.
//! assert!(!files.get_file_info("/../Cargo.toml").exists());
//! # Ok::<(), rustnet_system::Exception>(())
//! ```
//!
//! ## Differences from .NET
//!
//! - `Watch` is not available yet.
//! - `PhysicalFileProvider` only finds regular files (and links to them),
//!   not sockets, pipes or devices.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod abstractions;
mod composite;
mod physical;

pub use abstractions::{
    IDirectoryContents, IFileInfo, IFileProvider, NotFoundDirectoryContents, NotFoundFileInfo, NullFileProvider,
};
pub use composite::CompositeFileProvider;
pub use physical::{ExclusionFilters, PhysicalDirectoryContents, PhysicalFileInfo, PhysicalFileProvider};
