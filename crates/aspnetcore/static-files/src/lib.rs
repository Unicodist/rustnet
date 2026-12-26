//! # rustnet-aspnetcore-static-files
//!
//! `Microsoft.AspNetCore.StaticFiles` for Rust: serves the files of the web
//! root (`wwwroot`) or any other [`IFileProvider`]. `rustnet-aspnetcore`
//! makes it available on `WebApplication`.
//!
//! ```no_run
//! use rustnet_aspnetcore_http::IApplicationBuilder;
//! use rustnet_aspnetcore_static_files::*;
//!
//! fn configure(app: &impl IApplicationBuilder) {
//!     app.use_default_files(); // "/" is "/index.html"
//!     app.use_static_files();
//! }
//! ```
//!
//! | .NET | rustnet |
//! |---|---|
//! | `app.UseStaticFiles()`, `UseDefaultFiles()`, `UseFileServer()` | [`StaticFilesApplicationBuilderExtensions`] |
//! | `app.MapFallbackToFile("index.html")` | [`StaticFilesEndpointRouteBuilderExtensions`] |
//! | `StaticFileOptions`, `DefaultFilesOptions`, `FileServerOptions` | [`StaticFileOptions`], [`DefaultFilesOptions`], [`FileServerOptions`] |
//! | `StaticFileResponseContext` | [`StaticFileResponseContext`] |
//! | `IContentTypeProvider`, `FileExtensionContentTypeProvider` | [`IContentTypeProvider`], [`FileExtensionContentTypeProvider`] |
//! | `response.SendFileAsync(...)` | [`SendFileResponseExtensions`] |
//! | `IWebHostEnvironment` | [`IWebHostEnvironment`] |
//!
//! ## What is served
//!
//! `GET` and `HEAD` requests for files with a known extension. Hidden files,
//! names that start with a period, unknown extensions and missing files go
//! to the rest of the pipeline, as do requests that routing already matched
//! to an endpoint. As in .NET, only the file's own name counts: a file in
//! `.well-known` is served, and so is one in `.vscode`, so keep directories
//! like that out of the web root.
//!
//! Responses carry `ETag`, `Last-Modified` and `Accept-Ranges`. Conditional
//! requests get 304 and 412 responses, and a single byte range gets 206 or
//! 416; a request for several ranges gets the whole file.
//!
//! With [`serve_precompressed_files`](StaticFileOptions::serve_precompressed_files),
//! a request for `app.js` gets `app.js.br`, `app.js.zst` or `app.js.gz` if
//! the client accepts it. To compress other files as they are sent, add the
//! middleware of `rustnet-aspnetcore-response-compression` before this one.
//!
//! In a `WebApplication` routing comes first, and as in .NET it also answers
//! 405 for a path that only has endpoints for other methods: with
//! `map_post("/", ...)`, `GET /` is not a request for `index.html`. Call
//! `app.use_routing()` after `app.use_static_files()` to put files first.
//!
//! ## Differences from .NET
//!
//! - `If-None-Match` compares weakly, as RFC 9110 says, so a tag that a
//!   compressing proxy marked as weak still gets a 304.
//! - An `If-Range` that can't be read means "the whole file", not "the range".
//! - The redirect that adds a slash to a directory's path has no scheme and
//!   host, so it works behind a proxy that handles HTTPS.
//! - An error page (a file served with a status other than 200) ignores
//!   conditions and ranges, and has no `ETag`.
//! - Not available yet: directory browsing and `MapStaticAssets`.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod conditional;
mod content_types;
mod endpoints;
mod environment;
mod middleware;
mod options;
mod send_file;

pub use content_types::{FileExtensionContentTypeProvider, IContentTypeProvider};
pub use endpoints::StaticFilesEndpointRouteBuilderExtensions;
pub use environment::IWebHostEnvironment;
pub use middleware::StaticFilesApplicationBuilderExtensions;
pub use options::{
    DefaultFilesOptions, FileServerOptions, PrepareResponse, PrepareResponseAsync, StaticFileOptions,
    StaticFileResponseContext,
};
pub use rustnet_extensions_file_providers::*;
pub use send_file::SendFileResponseExtensions;
