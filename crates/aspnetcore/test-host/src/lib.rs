//! # rustnet-aspnetcore-test-host
//!
//! `Microsoft.AspNetCore.TestHost` for Rust: [`TestServer`] runs a web
//! application in memory. Its clients call the middleware and endpoints
//! directly, so a test needs no port and no network.
//!
//! ```
//! use rustnet_aspnetcore::*;
//! use rustnet_aspnetcore_test_host::*;
//!
//! # #[tokio::main(flavor = "current_thread")]
//! # async fn main() -> rustnet_system::Result<()> {
//! let mut builder = WebApplication::create_builder();
//! builder.web_host().use_test_server();
//! let app = builder.build()?;
//! app.map_get("/hello/{name}", |FromRoute(name): FromRoute<String>| async move { format!("Hello, {name}!") });
//! app.start_async().await?;
//!
//! let client = app.get_test_client()?;
//! assert_eq!(client.get_string_async("/hello/Ada").await?, "Hello, Ada!");
//! app.stop_async().await
//! # }
//! ```
//!
//! To test a whole application the way its `main` sets it up, use
//! `WebApplicationFactory` from `rustnet-aspnetcore-mvc-testing`.
//!
//! | .NET | rustnet |
//! |---|---|
//! | `builder.WebHost.UseTestServer()` | [`WebHostBuilderExtensions::use_test_server`] |
//! | `host.GetTestServer()`, `host.GetTestClient()` | [`HostBuilderTestServerExtensions`] |
//! | `TestServer`, `CreateClient`, `CreateHandler`, `CreateRequest`, `SendAsync` | [`TestServer`] |
//! | `TestServerOptions` | [`TestServerOptions`] |
//! | `RequestBuilder` | [`RequestBuilder`] |
//!
//! ## What a client sees
//!
//! - An exception the application doesn't handle comes out of the client's
//!   method, so a test shows what went wrong instead of a 500 response. If
//!   part of the body had been sent, reading the body fails with it as the
//!   inner exception. (In the Development environment, the developer
//!   exception page handles exceptions, so there is a 500 response.)
//! - Dropping a response, or canceling the request, cancels
//!   `RequestAborted`.
//! - Redirects are not followed and cookies are not kept: that is
//!   `WebApplicationFactory`'s work.
//! - No server adds headers such as `Date` and `Server`.
//!
//! ## Differences from .NET
//!
//! - Requests run on the Tokio runtime the application was started on, not
//!   on the client's. Under a paused clock (`start_paused = true`) that is
//!   the same one, so timeouts in the application pass at once.
//! - Stopping the application waits for the requests in progress, as with
//!   Kestrel, and refuses others. In .NET only disposing the server does.
//! - A response with fewer bytes than its `Content-Length` fails, as it does
//!   with Kestrel.
//! - [`TestServer::send_async`] returns the response's body next to the
//!   context, because `HttpResponse` has no body to read.
//! - There is no WebSocket client yet.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod body;
mod extensions;
mod handler;
mod request_builder;
mod server;

#[doc(hidden)]
pub use extensions::NoopHostLifetime;
pub use extensions::{HostBuilderTestServerExtensions, WebHostBuilderExtensions};
pub use handler::ClientHandler;
pub use request_builder::RequestBuilder;
pub use server::{TestServer, TestServerOptions};
