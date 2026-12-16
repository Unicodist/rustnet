//! # rustnet-extensions-options
//!
//! `Microsoft.Extensions.Options` for Rust: strongly typed settings,
//! configured and validated through dependency injection.
//!
//! | .NET | rustnet |
//! |---|---|
//! | `IOptions<T>` / `IOptionsSnapshot<T>` / `IOptionsMonitor<T>` | [`IOptions`] / [`IOptionsSnapshot`] / [`IOptionsMonitor`] |
//! | `IConfigureOptions<T>`, `IConfigureNamedOptions<T>` | [`IConfigureOptions`] (`configure_named` is a provided method) |
//! | `IPostConfigureOptions<T>`, `IValidateOptions<T>` | [`IPostConfigureOptions`], [`IValidateOptions`] |
//! | `IOptionsFactory<T>`, `IOptionsMonitorCache<T>`, `IOptionsChangeTokenSource<T>` | [`IOptionsFactory`], [`IOptionsMonitorCache`], [`IOptionsChangeTokenSource`] |
//! | `OptionsFactory`, `OptionsManager`, `OptionsMonitor`, `OptionsCache`, `OptionsWrapper` | same names |
//! | `Options.Create(value)`, `Options.DefaultName` | [`Options::create`], [`Options::DEFAULT_NAME`] |
//! | `services.AddOptions<T>()` / `Configure<T>` / `PostConfigure<T>` / `ConfigureAll<T>` | [`OptionsServiceCollectionExtensions`] |
//! | `OptionsBuilder<T>` (`Configure`, `PostConfigure`, `Validate`, `ValidateOnStart`) | [`OptionsBuilder`] |
//! | `ValidateOptionsResult`, `ValidateOptionsResultBuilder`, `OptionsValidationException` | same names |
//! | `IStartupValidator` | [`IStartupValidator`] |
//!
//! ## Example
//!
//! ```
//! use rustnet_extensions_dependency_injection::*;
//! use rustnet_extensions_options::*;
//! use std::sync::Arc;
//!
//! #[derive(Default)]
//! struct SmtpOptions {
//!     host: String,
//!     port: u16,
//! }
//!
//! #[derive(Injectable)]
//! struct EmailSender {
//!     options: Arc<dyn IOptions<SmtpOptions>>,
//! }
//!
//! impl EmailSender {
//!     fn endpoint(&self) -> rustnet_system::Result<String> {
//!         let o = self.options.value()?;
//!         Ok(format!("{}:{}", o.host, o.port))
//!     }
//! }
//!
//! let mut services = ServiceCollection::new();
//! services
//!     .add_options::<SmtpOptions>()
//!     .configure(|o| {
//!         o.host = "smtp.example.com".into();
//!         o.port = 587;
//!     })
//!     .validate_with_message(|o| o.port != 0, "Port is required.");
//! services.add_singleton::<EmailSender, EmailSender>();
//!
//! let provider = services.build_service_provider()?;
//! let sender = provider.get_required_service::<EmailSender>()?;
//! assert_eq!(sender.endpoint()?, "smtp.example.com:587");
//! # Ok::<(), rustnet_system::Exception>(())
//! ```
//!
//! ## Differences from .NET
//!
//! - Options types implement `Default` (the `new()` constraint) and are
//!   `Send + Sync + 'static`. Instances are shared as `Arc<T>` and are
//!   immutable once created; a reload creates a new instance.
//! - `Value`, `Get` and `CurrentValue` return
//!   [`Result`](rustnet_system::Result), since they throw
//!   `OptionsValidationException` in .NET. Failures are not cached.
//! - Configure callbacks with dependencies (`Configure<TDep>`) take a
//!   [`FromServiceProvider`](rustnet_extensions_dependency_injection_abstractions::FromServiceProvider)
//!   value: `.configure_with_services(|o, clock: &Arc<dyn IClock>| ...)`.

mod builder;
mod cache;
mod configure;
mod extensions;
mod factory;
mod manager;
mod monitor;
mod startup;
mod traits;
mod validation;

pub use builder::{DEFAULT_VALIDATION_FAILURE_MESSAGE, OptionsBuilder};
pub use cache::OptionsCache;
pub use configure::{ConfigureNamedOptions, PostConfigureOptions, ValidateOptions};
pub use extensions::OptionsServiceCollectionExtensions;
pub use factory::OptionsFactory;
pub use manager::{Options, OptionsManager, OptionsWrapper, UnnamedOptionsManager};
pub use monitor::OptionsMonitor;
pub use startup::{StartupValidator, StartupValidatorOptions};
pub use traits::{
    IConfigureOptions, IOptions, IOptionsChangeTokenSource, IOptionsFactory, IOptionsMonitor, IOptionsMonitorCache,
    IOptionsSnapshot, IPostConfigureOptions, IStartupValidator, IValidateOptions, OptionsChangeListener,
};
pub use validation::{OptionsValidationException, ValidateOptionsResult, ValidateOptionsResultBuilder};

/// `Microsoft.Extensions.Primitives`, re-exported for change tokens.
pub use rustnet_extensions_primitives as primitives;
