//! # rustnet-aspnetcore
//!
//! ASP.NET Core for Rust: [`WebApplication`] puts the generic host, the
//! Kestrel server, middleware and endpoint routing together.
//!
//! ```no_run
//! use rustnet_aspnetcore::*;
//! use serde::Serialize;
//!
//! #[derive(Serialize)]
//! struct Todo {
//!     id: u32,
//!     title: String,
//! }
//!
//! #[tokio::main]
//! async fn main() -> rustnet_system::Result<()> {
//!     let builder = WebApplication::create_builder_with_args(std::env::args().skip(1));
//!     let app = builder.build()?;
//!
//!     app.map_get("/", || "Hello World!");
//!     app.map_get("/todos/{id}", |FromRoute(id): FromRoute<u32>| async move {
//!         Results::ok(Todo { id, title: "Write an API".into() })
//!     });
//!
//!     app.run_async().await
//! }
//! ```
//!
//! | .NET | rustnet |
//! |---|---|
//! | `WebApplication.CreateBuilder(args)`, `CreateBuilder(options)`, `Create()` | [`WebApplication::create_builder_with_args`], [`WebApplication::create_builder_with_options`], [`WebApplication::create`] |
//! | `WebApplicationBuilder`, `builder.WebHost` | [`WebApplicationBuilder`], [`WebApplicationBuilder::web_host`] |
//! | `app.Run()`, `app.Run(url)`, `app.RunAsync()`, `app.StartAsync()`, `app.StopAsync()` | [`WebApplication::run`], [`WebApplication::run_with_url`], [`WebApplication::run_async`], [`WebApplication::start_async`], [`WebApplication::stop_async`] |
//! | `app.Urls` | [`WebApplication::urls`] |
//! | `app.Use`, `app.Map(path, branch)`, `app.Run(handler)` | [`IApplicationBuilder`] (`run_terminal` is the last one) |
//! | `app.MapGet`, `app.MapGroup`, ... | [`IEndpointRouteBuilder`] |
//! | `builder.Authentication`, `builder.Services.AddAuthorization()` | [`WebApplicationBuilder::authentication`], [`AuthorizationServiceCollectionExtensions`] |
//! | `RequireAuthorization()`, `AllowAnonymous()` | [`AuthorizationEndpointConventionBuilderExtensions`] |
//!
//! ## Addresses
//!
//! The server listens on `http://localhost:5000` unless told otherwise.
//! Highest priority first: `configure_kestrel` with `listen`,
//! [`WebApplication::urls`], then the `urls` setting (`--urls`,
//! `ASPNETCORE_URLS`, `use_urls`), then `http_ports` (`ASPNETCORE_HTTP_PORTS`).
//! Several URLs are separated by semicolons.
//!
//! ## Who may use an endpoint
//!
//! ```
//! use rustnet_aspnetcore::*;
//!
//! # fn main() -> rustnet_system::Result<()> {
//! let mut builder = WebApplication::create_builder();
//! builder.authentication(); // and its schemes, such as `.add_jwt_bearer()`
//! builder.services.add_authorization();
//! let app = builder.build()?;
//! app.map_get("/me", |user: ClaimsPrincipal| async move { user.name().unwrap_or("?").to_owned() }).require_authorization();
//! # Ok(()) }
//! ```
//!
//! JWT bearer tokens are in `rustnet-aspnetcore-authentication-jwt-bearer`.
//!
//! ## Differences from .NET
//!
//! - Middleware and endpoints are checked when the application starts, so a
//!   malformed route template fails `run_async`, not `map_get`.
//! - Not available yet: HTTPS and HTTP/2, the developer exception page, host
//!   filtering (`AllowedHosts`), forwarded headers and static files.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod application;
mod builder;
mod web_host_service;

pub use application::{ServerAddresses, WebApplication};
pub use builder::{ConfigureWebHostBuilder, WebApplicationBuilder, WebApplicationOptions};
pub use rustnet_aspnetcore_authentication::*;
pub use rustnet_aspnetcore_authorization::*;
pub use rustnet_aspnetcore_http::*;
pub use rustnet_aspnetcore_routing::*;
pub use rustnet_aspnetcore_server_kestrel::{KestrelServer, KestrelServerLimits, KestrelServerOptions};
pub use rustnet_extensions_hosting::*;
