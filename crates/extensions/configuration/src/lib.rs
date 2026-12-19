//! # rustnet-extensions-configuration
//!
//! `Microsoft.Extensions.Configuration` for Rust: build an
//! [`IConfiguration`] from layered sources, read it by `:`-delimited,
//! case-insensitive keys, and get notified when it reloads.
//!
//! | .NET | rustnet |
//! |---|---|
//! | `ConfigurationBuilder`, `ConfigurationRoot`, `ConfigurationSection` | same names |
//! | `ConfigurationManager` | [`ConfigurationManager`] |
//! | `ConfigurationProvider` (base class) | [`ConfigurationProvider`] + [`forward_configuration_provider!`] |
//! | `AddInMemoryCollection` | [`MemoryConfigurationBuilderExtensions`] |
//! | `AddConfiguration` (chained) | [`ChainedBuilderExtensions`] |
//! | `ConfigurationKeyComparer` | [`ConfigurationKeyComparer`] |
//! | `GetDebugView()` | [`ConfigurationRootExtensions::get_debug_view`] |
//!
//! Providers for JSON files, environment variables and the command line
//! are separate crates, as in .NET; binding to structs is in the binder
//! crate.
//!
//! ```
//! use rustnet_extensions_configuration::*;
//!
//! let config = ConfigurationBuilder::new()
//!     .add_in_memory_collection([
//!         ("ConnectionStrings:Default", "Data Source=app.db"),
//!         ("Servers:0", "alpha"),
//!         ("Servers:1", "beta"),
//!     ])
//!     .build()?;
//!
//! assert_eq!(config.get_connection_string("Default").as_deref(), Some("Data Source=app.db"));
//! let servers: Vec<_> = config.get_section("Servers").get_children().iter().filter_map(|s| s.value()).collect();
//! assert_eq!(servers, ["alpha", "beta"]);
//! assert!(!config.get_section("Missing").exists());
//! # Ok::<(), rustnet_system::Exception>(())
//! ```

mod builder;
mod chained;
mod key;
mod manager;
mod memory;
mod provider;
mod root;
mod section;

pub use builder::ConfigurationBuilder;
pub use chained::{ChainedBuilderExtensions, ChainedConfigurationProvider, ChainedConfigurationSource};
pub use key::{ConfigurationKeyComparer, compare_ignore_case, eq_ignore_case};
pub use manager::ConfigurationManager;
pub use memory::{
    IntoConfigurationValue, MemoryConfigurationBuilderExtensions, MemoryConfigurationProvider,
    MemoryConfigurationSource,
};
pub use provider::{ConfigurationData, ConfigurationProvider};
pub use root::{ConfigurationRoot, ConfigurationRootExtensions};
pub use rustnet_extensions_configuration_abstractions::*;
pub use section::ConfigurationSection;

/// The abstractions crate, for paths like `abstractions::IConfiguration`.
pub use rustnet_extensions_configuration_abstractions as abstractions;

#[doc(hidden)]
pub mod __private {
    pub use rustnet_extensions_configuration_abstractions::IConfigurationProvider;
    pub use rustnet_extensions_primitives::IChangeToken;
    pub use rustnet_system::Result;

    pub fn short_type_name<T: ?Sized>() -> String {
        let full = std::any::type_name::<T>();
        let base = full.split('<').next().unwrap_or(full);
        base.rsplit("::").next().unwrap_or(base).to_owned()
    }
}
