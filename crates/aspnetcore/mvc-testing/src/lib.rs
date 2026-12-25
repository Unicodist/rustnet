//! # rustnet-aspnetcore-mvc-testing
//!
//! `Microsoft.AspNetCore.Mvc.Testing` for Rust: [`WebApplicationFactory`]
//! starts a web application from its own `main` function, in memory, and
//! hands out `HttpClient`s for it. Tests can replace services and
//! configuration first.
//!
//! ```
//! use rustnet_aspnetcore::*;
//! use rustnet_aspnetcore_mvc_testing::WebApplicationFactory;
//!
//! // What `main` does, or `main` itself.
//! fn run() -> rustnet_system::Result<()> {
//!     let builder = WebApplication::create_builder_with_args(std::env::args().skip(1));
//!     let app = builder.build()?;
//!     app.map_get("/", || "Hello World!");
//!     app.run()
//! }
//!
//! // #[cfg(test)] mod tests
//! # #[tokio::main(flavor = "current_thread")]
//! async fn says_hello() -> rustnet_system::Result<()> {
//!     let factory = WebApplicationFactory::new(run);
//!     let client = factory.create_client()?;
//!     assert_eq!(client.get_string_async("/").await?, "Hello World!");
//!     Ok(())
//! }
//! # fn main() { says_hello().unwrap() }
//! ```
//!
//! ## Which function to pass
//!
//! Any function that builds and runs the application: `main` itself (from
//! tests inside `src/main.rs`), with or without `#[tokio::main]`, or a
//! `pub fn run()` or `pub async fn run()` in the application's library that
//! `main` calls (from tests in `tests/`). A function that returns the
//! [`WebApplication`](rustnet_aspnetcore::WebApplication) instead of running it also
//! works. See [`EntryPoint`].
//!
//! The first `WebApplication` the function builds, on the thread that called
//! it, is the one under test.
//!
//! ## Replacing services
//!
//! ```
//! # use rustnet_aspnetcore::*;
//! # use rustnet_aspnetcore_mvc_testing::WebApplicationFactory;
//! # use std::sync::Arc;
//! # trait IEmailSender: Send + Sync { fn name(&self) -> &'static str; }
//! # struct Smtp; impl IEmailSender for Smtp { fn name(&self) -> &'static str { "smtp" } }
//! # struct FakeSender; impl IEmailSender for FakeSender { fn name(&self) -> &'static str { "fake" } }
//! # fn run() -> rustnet_system::Result<()> {
//! #     let mut builder = WebApplication::create_builder();
//! #     builder.services.add_singleton_factory::<dyn IEmailSender, _>(|_| Ok(Arc::new(Smtp)));
//! #     builder.build()?.run()
//! # }
//! let factory = WebApplicationFactory::new(run).with_web_host_builder(|builder| {
//!     builder.use_setting("Shop:Currency", "EUR").configure_test_services(|services| {
//!         services.add_singleton_factory::<dyn IEmailSender, _>(|_| Ok(Arc::new(FakeSender)));
//!     })
//! });
//! let sender = factory.services()?.get_required_service::<dyn IEmailSender>()?;
//! assert_eq!(sender.name(), "fake");
//! # Ok::<(), rustnet_system::Exception>(())
//! ```
//!
//! ## Sharing one application between tests
//!
//! Where xUnit has `IClassFixture<WebApplicationFactory<Program>>`, use a
//! `static`. The application runs on threads of its own, so it outlives the
//! runtime of the test that happened to start it.
//!
//! ```
//! # use rustnet_aspnetcore::*;
//! # use rustnet_aspnetcore_mvc_testing::WebApplicationFactory;
//! # fn run() -> rustnet_system::Result<()> { WebApplication::create()?.run() }
//! use std::sync::LazyLock;
//!
//! static FACTORY: LazyLock<WebApplicationFactory> = LazyLock::new(|| WebApplicationFactory::new(run));
//! # FACTORY.create_client().unwrap();
//! ```
//!
//! | .NET | rustnet |
//! |---|---|
//! | `new WebApplicationFactory<Program>()` | [`WebApplicationFactory::new`] |
//! | `WithWebHostBuilder`, `ConfigureWebHost` | [`WebApplicationFactory::with_web_host_builder`] |
//! | `IWebHostBuilder`, `ConfigureTestServices` | [`WebHostBuilder`] |
//! | `CreateClient`, `CreateDefaultClient`, `ClientOptions` | [`WebApplicationFactory::create_client`], [`WebApplicationFactory::create_default_client`], [`WebApplicationFactoryClientOptions`] |
//! | `Services`, `Server`, `StartServer()`, `UseKestrel()` | [`WebApplicationFactory::services`], [`WebApplicationFactory::server`], [`WebApplicationFactory::start_server`], [`WebApplicationFactory::use_kestrel`] |
//! | `Dispose()`, `DisposeAsync()` | dropping the factory, [`WebApplicationFactory::dispose_async`] |
//! | `RedirectHandler`, `CookieContainerHandler` | [`handlers`] |
//!
//! ## Differences from .NET
//!
//! - The environment is `Development`, as in .NET, but the content root is
//!   the current directory: Cargo runs tests in their package's directory.
//!   For an application in another package, call
//!   [`use_content_root`](WebHostBuilder::use_content_root).
//! - Environment, settings and content root are there from
//!   `WebApplication::create_builder` on, even if the application doesn't
//!   pass its arguments to it. The arguments of the test runner are left out.
//! - Instead of a subclass that overrides `ConfigureWebHost`, write a
//!   function that returns a configured factory.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod entry_point;
mod factory;
pub mod handlers;
mod host;
mod web_host_builder;

pub use entry_point::{EntryPoint, EntryPointResult};
pub use factory::{WebApplicationFactory, WebApplicationFactoryClientOptions};
pub use web_host_builder::WebHostBuilder;
