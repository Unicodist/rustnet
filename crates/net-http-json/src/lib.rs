//! # rustnet-net-http-json
//!
//! `System.Net.Http.Json` for Rust: send and receive JSON with
//! [`HttpClient`](rustnet_net_http::HttpClient) in one call. Any type that
//! implements serde's `Serialize` or `Deserialize` works.
//!
//! ```no_run
//! use rustnet_net_http::HttpClient;
//! use rustnet_net_http_json::{HttpClientJsonExtensions, HttpContentJsonExtensions};
//! use serde::{Deserialize, Serialize};
//!
//! #[derive(Serialize)]
//! #[serde(rename_all = "camelCase")]
//! struct NewOrder {
//!     sku: String,
//!     unit_count: u32,
//! }
//!
//! #[derive(Deserialize)]
//! struct Order {
//!     id: u64,
//! }
//!
//! # async fn run() -> rustnet_system::Result<()> {
//! let client = HttpClient::new();
//! let order: Order = client.get_from_json_async("https://api.example.com/orders/7").await?;
//!
//! let new = NewOrder { sku: "A1".into(), unit_count: 2 };
//! let mut response = client.post_as_json_async("https://api.example.com/orders", &new).await?;
//! response.ensure_success_status_code()?;
//! let created: Order = response.content.read_from_json_async().await?;
//! # let _ = (order.id, created.id);
//! # Ok(()) }
//! ```
//!
//! | .NET | rustnet |
//! |---|---|
//! | `client.GetFromJsonAsync<T>(uri)` | [`HttpClientJsonExtensions::get_from_json_async`] |
//! | `client.DeleteFromJsonAsync<T>(uri)` | [`HttpClientJsonExtensions::delete_from_json_async`] |
//! | `client.PostAsJsonAsync(uri, value)`, `PutAsJsonAsync`, `PatchAsJsonAsync` | [`HttpClientJsonExtensions::post_as_json_async`], [`put_as_json_async`](HttpClientJsonExtensions::put_as_json_async), [`patch_as_json_async`](HttpClientJsonExtensions::patch_as_json_async) |
//! | `client.GetFromJsonAsAsyncEnumerable<T>(uri)` | [`HttpClientJsonExtensions::get_from_json_as_async_enumerable`] |
//! | `content.ReadFromJsonAsync<T>()` | [`HttpContentJsonExtensions::read_from_json_async`] |
//! | `content.ReadFromJsonAsAsyncEnumerable<T>()` | [`HttpContentJsonExtensions::read_from_json_as_async_enumerable`] |
//! | `JsonContent.Create(value)` | [`JsonContent::create`] |
//! | `JsonException.Path`, `.LineNumber`, `.BytePositionInLine` | [`JsonExceptionExt`] |
//!
//! `Guid`, `DateTime`, `DateTimeOffset`, `DateOnly`, `TimeOnly`, `TimeSpan`,
//! `Decimal`, `Version`, `Uri` and `DayOfWeek` are written and read as
//! `System.Text.Json` does it.
//!
//! ## Differences from .NET
//!
//! - Property names come from serde attributes. .NET's web defaults write
//!   camelCase and ignore case when reading; use
//!   `#[serde(rename_all = "camelCase")]` for the same names.
//!   The options of `rustnet-text-json` can't be passed here yet.
//! - `null` is only accepted by a type that allows it: read into
//!   `Option<T>` where .NET returns `T?`.
//! - Values are serialized when the content is created, so requests have a
//!   `Content-Length` (.NET sends them chunked) and can be sent again after
//!   a `307` or `308` redirect.
//! - NaN and infinite floats are written as `null`, which is what serde_json
//!   does; .NET fails with `ArgumentException`.
//! - Overloads with a `CancellationToken` end in `_with_token`, before
//!   `_async`.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod array;
mod client;
mod content;
mod enumerable;
mod error;

pub use client::HttpClientJsonExtensions;
pub use content::{HttpContentJsonExtensions, JsonContent};
pub use enumerable::JsonAsyncEnumerable;
pub use rustnet_text_json::JsonExceptionExt;
