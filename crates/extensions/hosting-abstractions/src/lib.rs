//! # rustnet-extensions-hosting-abstractions
//!
//! `Microsoft.Extensions.Hosting.Abstractions` for Rust: the types a library
//! needs to run work inside a generic host, without depending on the host
//! implementation (`rustnet-extensions-hosting`).
//!
//! | .NET | rustnet |
//! |---|---|
//! | `IHostedService`, `IHostedLifecycleService` | [`IHostedService`], [`IHostedLifecycleService`] |
//! | `BackgroundService` | [`BackgroundService`] + [`BackgroundServiceBase`] |
//! | `services.AddHostedService<T>()` | [`ServiceCollectionHostedServiceExtensions::add_hosted_service`] |
//! | `IHost` and its `Run`/`RunAsync`/`Start`/`WaitForShutdown` extensions | [`IHost`], [`HostingAbstractionsHostExtensions`] |
//! | `IHostApplicationLifetime`, `IHostLifetime` | [`IHostApplicationLifetime`], [`IHostLifetime`] |
//! | `IHostEnvironment`, `Environments`, `IsDevelopment()` | [`IHostEnvironment`], [`Environments`], [`HostEnvironmentEnvExtensions`] |
//!
//! ## Async methods
//!
//! .NET's hosting interfaces return `Task`. Their Rust counterparts return a
//! [`HostingFuture`], a boxed `Send` future yielding
//! `rustnet_system::Result<()>`, so the traits work as `dyn` interfaces in
//! the container. Hosted services are shared as `Arc`s, and their methods
//! take `self: Arc<Self>`, so the returned future owns what it needs:
//!
//! ```
//! use rustnet_extensions_hosting_abstractions::*;
//! use rustnet_threading::CancellationToken;
//! use std::sync::Arc;
//! use std::sync::atomic::{AtomicBool, Ordering};
//!
//! #[derive(Default)]
//! struct CacheWarmer { warm: AtomicBool }
//!
//! impl IHostedService for CacheWarmer {
//!     fn start_async(self: Arc<Self>, _token: CancellationToken) -> HostingFuture<'static> {
//!         Box::pin(async move {
//!             self.warm.store(true, Ordering::Release);
//!             Ok(())
//!         })
//!     }
//!     fn stop_async(self: Arc<Self>, _token: CancellationToken) -> HostingFuture<'static> {
//!         Box::pin(async { Ok(()) })
//!     }
//! }
//! ```

#![warn(missing_docs)]

mod background_service;
mod environment;
mod host;
mod hosted_service;
mod lifetime;

pub use background_service::{BackgroundService, BackgroundServiceBase};
pub use environment::{Environments, HostEnvironmentEnvExtensions, IHostEnvironment};
pub use host::{HostingAbstractionsHostExtensions, IHost};
pub use hosted_service::{
    HostingFuture, IHostedLifecycleService, IHostedService, ServiceCollectionHostedServiceExtensions,
};
pub use lifetime::{IHostApplicationLifetime, IHostLifetime};
