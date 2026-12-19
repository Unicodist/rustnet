//! # rustnet-extensions-configuration-abstractions
//!
//! `Microsoft.Extensions.Configuration.Abstractions` for Rust: the
//! interfaces that configuration consumers and provider authors depend on.
//!
//! | .NET | rustnet |
//! |---|---|
//! | `IConfiguration`, `IConfigurationSection`, `IConfigurationRoot` | [`IConfiguration`], [`IConfigurationSection`], [`IConfigurationRoot`] |
//! | `IConfigurationProvider`, `IConfigurationSource`, `IConfigurationBuilder` | [`IConfigurationProvider`], [`IConfigurationSource`], [`IConfigurationBuilder`] |
//! | `ConfigurationPath` | [`ConfigurationPath`] |
//! | `ConfigurationReloadToken` | [`ConfigurationReloadToken`] |
//! | (implicit `IConfigurationSection` → `IConfiguration` conversion) | [`IntoConfiguration`] |
//! | `ConfigurationExtensions` (`GetConnectionString`, `GetRequiredSection`, `Exists`, `AsEnumerable`) | [`ConfigurationExtensions`] |
//!
//! Configuration objects are shared as `Arc<dyn IConfiguration>` (and the
//! section and root variants); every method takes `&self`, because the
//! tree is read and reloaded from many threads.

mod extensions;
mod into;
mod path;
mod reload_token;
mod traits;

pub use extensions::{ConfigurationExtensions, combine_path};
pub use into::IntoConfiguration;
pub use path::ConfigurationPath;
pub use reload_token::ConfigurationReloadToken;
pub use traits::{
    AsConfiguration, ConfigurationProperty, IConfiguration, IConfigurationBuilder, IConfigurationProvider,
    IConfigurationRoot, IConfigurationSection, IConfigurationSource,
};
