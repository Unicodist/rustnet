//! # rustnet-extensions-http
//!
//! `Microsoft.Extensions.Http` for Rust: `IHttpClientFactory`, which creates
//! `HttpClient`s that are configured in one place, share their connections,
//! follow DNS changes and log their requests.
//!
//! ```no_run
//! use rustnet_extensions_dependency_injection::*;
//! use rustnet_extensions_http::*;
//! use rustnet_net_http::HttpClient;
//! use std::sync::Arc;
//!
//! /// A typed client.
//! #[derive(Injectable)]
//! struct CatalogClient {
//!     http: Arc<HttpClient>,
//! }
//!
//! impl CatalogClient {
//!     async fn product(&self, id: u32) -> rustnet_system::Result<String> {
//!         self.http.get_string_async(format!("products/{id}").as_str()).await
//!     }
//! }
//!
//! # async fn run() -> rustnet_system::Result<()> {
//! let mut services = ServiceCollection::new();
//! services.add_http_client_typed_with::<CatalogClient>(|client| {
//!     client.set_base_address(Some("https://catalog.example.com/".parse()?))
//! });
//! services.add_http_client_named_with("search", |client| {
//!     client.set_base_address(Some("https://search.example.com/".parse()?))
//! });
//! let provider = services.build_service_provider()?;
//!
//! let product = provider.get_required_service::<CatalogClient>()?.product(7).await?;
//! let search = provider.get_required_service::<dyn IHttpClientFactory>()?.create_client("search")?;
//! let results = search.get_string_async("?q=lamp").await?;
//! # let _ = (product, results);
//! # Ok(()) }
//! ```
//!
//! | .NET | rustnet |
//! |---|---|
//! | `services.AddHttpClient()` | [`add_http_client`](HttpClientFactoryServiceCollectionExtensions::add_http_client) |
//! | `services.AddHttpClient(name)`, `(name, client => ...)` | [`add_http_client_named`](HttpClientFactoryServiceCollectionExtensions::add_http_client_named), [`add_http_client_named_with`](HttpClientFactoryServiceCollectionExtensions::add_http_client_named_with) |
//! | `services.AddHttpClient<TClient>()`, `(client => ...)`, `(name)` | [`add_http_client_typed`](HttpClientFactoryServiceCollectionExtensions::add_http_client_typed), [`_with`](HttpClientFactoryServiceCollectionExtensions::add_http_client_typed_with), [`_named`](HttpClientFactoryServiceCollectionExtensions::add_http_client_typed_named) |
//! | `services.AddHttpClient<TClient, TImpl>()`, `(name)` | [`add_http_client_typed_as`](HttpClientFactoryServiceCollectionExtensions::add_http_client_typed_as), [`add_http_client_typed_as_named`](HttpClientFactoryServiceCollectionExtensions::add_http_client_typed_as_named) |
//! | `services.ConfigureHttpClientDefaults(...)` | [`configure_http_client_defaults`](HttpClientFactoryServiceCollectionExtensions::configure_http_client_defaults) |
//! | `IHttpClientBuilder`, `HttpClientBuilderExtensions` | [`HttpClientBuilder`] |
//! | `IHttpClientFactory`, `IHttpMessageHandlerFactory` | [`IHttpClientFactory`], [`IHttpMessageHandlerFactory`] |
//! | `HttpClientFactoryOptions`, `HttpMessageHandlerBuilder`, `IHttpMessageHandlerBuilderFilter` | same names |
//! | `IHttpClientLogger` | [`IHttpClientLogger`] |
//!
//! ## Handler lifetime
//!
//! The clients of one name share a handler pipeline, which ends in a
//! `SocketsHttpHandler` and its connection pool. After two minutes (see
//! [`HttpClientBuilder::set_handler_lifetime`]) new clients get a new
//! pipeline. The old one is released as soon as the last client that uses it
//! is dropped, so .NET's periodic cleanup, and its log messages, don't exist
//! here.
//!
//! Cookies live in the pipeline too: clients of one name share them, and lose
//! them when it is replaced. Turn them off with `handler.set_use_cookies(false)`,
//! or set a container of your own.
//!
//! ## Logging
//!
//! Requests are logged at `Information`, headers at `Trace`, in the
//! categories `System.Net.Http.HttpClient.{name}.LogicalHandler` (the whole
//! pipeline) and `System.Net.Http.HttpClient.{name}.ClientHandler` (what is
//! sent), with .NET's messages and event ids. Header values are logged as `*`
//! unless [`HttpClientBuilder::redact_logged_headers`] says which ones are
//! secret, and so is the query of a URI, unless the environment variable
//! `DOTNET_SYSTEM_NET_HTTP_DISABLEURIREDACTION` is `1`.
//!
//! ## Differences from .NET
//!
//! - Overloads have names of their own: see the table.
//! - A mistake in the configuration (a handler lifetime under a second, two
//!   types with the same client name) is reported by `create_client`, not
//!   when it is registered.
//! - A pipeline that couldn't be built is built again by the next call. .NET
//!   remembers the exception until the application restarts.
//! - The scope a pipeline is built in ends once it is built. Handlers hold
//!   on to the services they have, so only services that nothing holds are
//!   released earlier. `SuppressHandlerScope` doesn't exist.
//! - Callbacks that configure a client get services from a scope of their
//!   own, where .NET uses the root provider.
//! - One handler instance can be part of several pipelines, because handlers
//!   don't hold the next one.
//! - `IHttpClientLogger` doesn't get the request in `LogRequestStop` (it is in
//!   the response) and `LogRequestFailed` (use the context), and has no
//!   asynchronous variant.
//! - `AddAsKeyed` is per name, not available for all clients at once: the
//!   container has no `KeyedService.AnyKey`.
//! - There are no metrics yet.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod builder;
mod configuration;
mod factory;
mod handler_builder;
mod logging;
mod options;
mod service_collection;
mod setup;
mod typed;

pub use builder::{AllClients, HttpClientBuilder, NamedClient};
pub use factory::{
    HttpClientFactoryExtensions, HttpMessageHandlerFactoryExtensions, IHttpClientFactory, IHttpMessageHandlerFactory,
};
pub use handler_builder::{HttpMessageHandlerBuilder, IHttpMessageHandlerBuilderFilter};
pub use logging::{HttpClientLoggerContext, IHttpClientLogger};
pub use options::{
    HttpClientAction, HttpClientFactoryOptions, HttpMessageHandlerBuilderAction, ShouldRedactHeaderValue,
};
pub use service_collection::HttpClientFactoryServiceCollectionExtensions;
