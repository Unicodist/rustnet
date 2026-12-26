//! # rustnet-aspnetcore-response-compression
//!
//! `Microsoft.AspNetCore.ResponseCompression` for Rust: middleware that
//! compresses responses with Zstandard, Brotli or gzip, whichever the client
//! prefers.
//!
//! ```
//! use rustnet_aspnetcore_http::IApplicationBuilder;
//! use rustnet_aspnetcore_response_compression::*;
//! use rustnet_extensions_dependency_injection_abstractions::ServiceCollection;
//! use rustnet_extensions_options::OptionsServiceCollectionExtensions;
//!
//! fn add_services(services: &mut ServiceCollection) {
//!     services.add_response_compression_with(|options| {
//!         options.mime_types.push("image/svg+xml".into());
//!     });
//!     services.configure::<BrotliCompressionProviderOptions>(|options| {
//!         options.level = CompressionLevel::Optimal;
//!     });
//! }
//!
//! fn configure(app: &impl IApplicationBuilder) {
//!     app.use_response_compression(); // before what writes responses
//! }
//! ```
//!
//! | .NET | rustnet |
//! |---|---|
//! | `services.AddResponseCompression()`, `(options => ...)` | [`ResponseCompressionServicesExtensions`] |
//! | `app.UseResponseCompression()` | [`ResponseCompressionBuilderExtensions`] |
//! | `ResponseCompressionOptions`, `ResponseCompressionDefaults` | [`ResponseCompressionOptions`], [`ResponseCompressionDefaults`] |
//! | `options.Providers.Add<T>()`, `Add(instance)` | [`CompressionProviderCollection`] |
//! | `ICompressionProvider` | [`ICompressionProvider`], [`CompressionStream`] |
//! | `ZstandardCompressionProvider`, `BrotliCompressionProvider`, `GzipCompressionProvider` and their options | same names |
//! | `IResponseCompressionProvider`, `ResponseCompressionProvider` | same names |
//! | `IHttpsCompressionFeature` | [`HttpsCompressionMode`], set as a feature |
//!
//! ## What is compressed
//!
//! Responses with a [content type](ResponseCompressionOptions::mime_types)
//! that is worth it, such as text and JSON, for clients that send
//! `Accept-Encoding`. Not a part of a file (`Content-Range`), nor a response
//! that has a `Content-Encoding`: setting that to `identity` keeps the
//! middleware from compressing a response. Very small responses can get
//! larger, as in .NET.
//!
//! ## HTTPS
//!
//! Off by default. Compressing a page that has both a secret, such as an
//! antiforgery token, and something the request chose can reveal the secret
//! (the CRIME and BREACH attacks). Turn it on for everything with
//! [`enable_for_https`](ResponseCompressionOptions::enable_for_https), or
//! for one response with [`HttpsCompressionMode`]. Static files are the same
//! for everyone, so theirs is on.
//!
//! ## Streaming
//!
//! What the application has written is sent whenever it waits for something,
//! as without compression, so server-sent events and progress reports arrive
//! at once. (.NET keeps them until the application calls `FlushAsync`.) Few
//! large writes compress better than many small ones.
//!
//! ## Files
//!
//! Compressing the same file for each request is a waste:
//! `StaticFileOptions::serve_precompressed_files` serves `app.js.br` for
//! `app.js`, and this middleware leaves such responses alone.
//!
//! ## Differences from .NET
//!
//! - `Vary: Accept-Encoding` is on every response that would be compressed
//!   for another client, also a 304. .NET adds it to all responses, even
//!   images, from version 11 on, and only to compressed ones before.
//! - An encoding the client refuses is never used: with `br;q=0, *`, .NET
//!   uses Brotli.
//! - A compressed file has no `Accept-Ranges`, and its `ETag` is weak. With
//!   .NET's headers, a client that resumes a download adds a part of the
//!   original file to a compressed one.
//! - The content type may also be set by an `OnStarting` callback.
//! - A response that is ready at once has a `Content-Length`.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod middleware;
mod options;
mod provider;
mod providers;

pub use middleware::{ResponseCompressionBuilderExtensions, ResponseCompressionServicesExtensions};
pub use options::{CompressionProviderCollection, ResponseCompressionDefaults, ResponseCompressionOptions};
pub use provider::{IResponseCompressionProvider, ResponseCompressionProvider};
pub use providers::{
    BrotliCompressionProvider, BrotliCompressionProviderOptions, CompressionOutput, CompressionStream,
    GzipCompressionProvider, GzipCompressionProviderOptions, ICompressionProvider,
};
#[cfg(feature = "zstd")]
pub use providers::{ZstandardCompressionProvider, ZstandardCompressionProviderOptions};
pub use rustnet_aspnetcore_http::HttpsCompressionMode;
pub use rustnet_io::compression::{CompressionLevel, ZstandardCompressionOptions};
