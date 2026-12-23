//! # rustnet-extensions-hosting
//!
//! `Microsoft.Extensions.Hosting` for Rust: the generic host. It owns the
//! application's services, starts and stops its hosted services, and shuts
//! down gracefully on Ctrl+C or SIGTERM.
//!
//! ```no_run
//! use rustnet_extensions_hosting::*;
//! use rustnet_threading::CancellationToken;
//! use std::sync::Arc;
//! use std::time::Duration;
//!
//! #[derive(Injectable)]
//! struct Worker {
//!     lifetime: Arc<dyn IHostApplicationLifetime>,
//!     #[inject(default)]
//!     base: BackgroundServiceBase,
//! }
//!
//! impl BackgroundService for Worker {
//!     fn base(&self) -> &BackgroundServiceBase {
//!         &self.base
//!     }
//!
//!     async fn execute_async(self: Arc<Self>, stopping_token: CancellationToken) -> rustnet_system::Result<()> {
//!         while !stopping_token.is_cancellation_requested() {
//!             println!("working...");
//!             rustnet_threading::Task::delay_with_token(Duration::from_secs(1), &stopping_token).await?;
//!         }
//!         Ok(())
//!     }
//! }
//!
//! #[tokio::main]
//! async fn main() -> rustnet_system::Result<()> {
//!     let mut builder = Host::create_application_builder_with_args(std::env::args().skip(1));
//!     builder.services.add_hosted_service::<Worker>();
//!     builder.build()?.run_async().await
//! }
//! ```
//!
//! | .NET | rustnet |
//! |---|---|
//! | `Host.CreateApplicationBuilder(args)`, `HostApplicationBuilder` | [`Host::create_application_builder_with_args`], [`HostApplicationBuilder`] |
//! | `Host.CreateEmptyApplicationBuilder(settings)` | [`Host::create_empty_application_builder`] |
//! | `Host.CreateDefaultBuilder(args)`, `HostBuilder`, `HostBuilderContext` | [`Host::create_default_builder_with_args`], [`HostBuilder`], [`HostBuilderContext`] |
//! | `IHost` (`Microsoft.Extensions.Hosting.Internal.Host`) | [`Host`] |
//! | `HostOptions`, `BackgroundServiceExceptionBehavior` | [`HostOptions`], [`BackgroundServiceExceptionBehavior`] |
//! | `services.Configure<HostOptions>(...)` | `services.configure::<HostOptions>(...)`, [`HostBuilder::configure_host_options`] |
//! | `ApplicationLifetime`, `ConsoleLifetime`, `HostingEnvironment` | [`ApplicationLifetime`], [`ConsoleLifetime`], [`HostingEnvironment`] |
//!
//! Everything from `rustnet-extensions-hosting-abstractions` and
//! `rustnet-extensions-dependency-injection` is re-exported, so this crate
//! is the only one a host application needs.
//!
//! ## Environments
//!
//! The environment name comes from (highest priority first)
//! `HostApplicationBuilderSettings::environment_name`, the `--environment`
//! command line argument, the `DOTNET_ENVIRONMENT` variable, else
//! `Production`. In `Development` the service provider validates scopes and
//! every registration when the host is built.
//!
//! ## Configuration
//!
//! `builder.configuration` is a [`ConfigurationManager`] filled in .NET's
//! order: `DOTNET_`-prefixed environment variables and the command line for
//! the host settings, then `appsettings.json` and
//! `appsettings.{Environment}.json` from the content root (optional, reloaded
//! on change unless `hostBuilder:reloadConfigOnChange` is `false`), all
//! environment variables, and the command line again. `dyn IConfiguration`
//! is registered, and [`HostOptions`] reads `shutdownTimeoutSeconds`,
//! `startupTimeoutSeconds`, `servicesStartConcurrently` and
//! `servicesStopConcurrently`.
//!
//! ## Logging
//!
//! `builder.logging()` configures logging. The defaults read the `Logging`
//! section and add the console and debug providers. The host logs its
//! lifecycle with .NET's categories and event ids
//! (`Microsoft.Hosting.Lifetime`, `Microsoft.Extensions.Hosting.Internal.Host`),
//! so `"Microsoft.Hosting.Lifetime": "Warning"` silences the startup
//! messages as in .NET.

#![warn(missing_docs)]

mod application_lifetime;
mod builder;
mod console_lifetime;
mod host;
mod host_options;
mod signals;

pub use application_lifetime::ApplicationLifetime;
pub use builder::{HostApplicationBuilder, HostApplicationBuilderSettings, HostBuilder, HostBuilderContext};
pub use console_lifetime::ConsoleLifetime;
pub use host::Host;
pub use host_options::{
    BackgroundServiceExceptionBehavior, ConsoleLifetimeOptions, HostDefaults, HostOptions, HostingEnvironment,
};
pub use rustnet_extensions_dependency_injection::*;
pub use rustnet_extensions_hosting_abstractions::*;

// The namespaces a `Program.cs` sees through the host's package references,
// so `builder.configuration`, `builder.logging()` and
// `builder.services.configure::<T>()` work with this crate alone.
pub use rustnet_extensions_configuration::{
    ConfigurationManager, IConfiguration, IConfigurationBuilder, IConfigurationSection,
    MemoryConfigurationBuilderExtensions,
};
pub use rustnet_extensions_configuration_command_line::CommandLineConfigurationExtensions;
pub use rustnet_extensions_configuration_environment_variables::EnvironmentVariablesExtensions;
pub use rustnet_extensions_configuration_file_extensions::FileConfigurationExtensions;
pub use rustnet_extensions_configuration_json::JsonConfigurationExtensions;
pub use rustnet_extensions_logging::{
    ILogger, ILoggerFactory, LogLevel, Logger, LoggingBuilder, LoggingBuilderExtensions,
    LoggingServiceCollectionExtensions,
};
pub use rustnet_extensions_logging_configuration::LoggingBuilderConfigurationExtensions;
pub use rustnet_extensions_logging_console::ConsoleLoggerExtensions;
pub use rustnet_extensions_logging_debug::DebugLoggerExtensions;
pub use rustnet_extensions_options::{IOptions, IOptionsMonitor, IOptionsSnapshot, OptionsServiceCollectionExtensions};

/// `Microsoft.Extensions.Configuration`, with the providers the host uses.
pub mod configuration {
    pub use rustnet_extensions_configuration::*;
    pub use rustnet_extensions_configuration_command_line::*;
    pub use rustnet_extensions_configuration_environment_variables::*;
    pub use rustnet_extensions_configuration_file_extensions::*;
    pub use rustnet_extensions_configuration_json::*;
}

/// `Microsoft.Extensions.Logging`, with the providers the host uses.
pub mod logging {
    pub use rustnet_extensions_logging::*;
    pub use rustnet_extensions_logging_configuration::LoggingBuilderConfigurationExtensions;
    pub use rustnet_extensions_logging_console::ConsoleLoggerExtensions;
    pub use rustnet_extensions_logging_debug::DebugLoggerExtensions;
}

/// `Microsoft.Extensions.Options`
pub mod options {
    pub use rustnet_extensions_options::*;
}
