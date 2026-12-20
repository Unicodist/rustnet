//! # rustnet-net-http
//!
//! `System.Net.Http` for Rust: the message types every HTTP client and
//! handler shares.
//!
//! | .NET | rustnet |
//! |---|---|
//! | `HttpRequestMessage`, `HttpResponseMessage` | [`HttpRequestMessage`], [`HttpResponseMessage`] |
//! | `HttpMethod`, `HttpStatusCode`, `HttpVersion`, `HttpVersionPolicy`, `HttpCompletionOption` | [`HttpMethod`], [`HttpStatusCode`], [`HttpVersion`], [`HttpVersionPolicy`], [`HttpCompletionOption`] |
//! | `HttpContent`, `StringContent`, `ByteArrayContent`, `ReadOnlyMemoryContent`, `StreamContent`, `FormUrlEncodedContent`, `MultipartContent`, `MultipartFormDataContent` | [`HttpContent`] and the types that convert into it |
//! | `HttpRequestOptions`, `HttpRequestOptionsKey<T>` | [`HttpRequestOptions`], [`HttpRequestOptionsKey`] |
//! | `HttpRequestException`, `HttpIOException`, `HttpRequestError` | `ExceptionKind::HttpRequestException`/`HttpIOException`, [`HttpRequestError`], [`HttpRequestExceptionExt`] |
//! | `System.Net.Http.Headers` | [`headers`]: `HttpRequestHeaders`, `MediaTypeHeaderValue`, `AuthenticationHeaderValue`, ... |
//!
//! ```
//! use rustnet_net_http::headers::{AuthenticationHeaderValue, MediaTypeWithQualityHeaderValue};
//! use rustnet_net_http::{HttpMethod, HttpRequestMessage, StringContent};
//!
//! let mut request = HttpRequestMessage::with_uri(HttpMethod::POST, "https://api.example.com/orders")?;
//! request.headers.set_authorization(Some(AuthenticationHeaderValue::with_parameter("Bearer", "s3cr3t")?));
//! request.headers.accept().add(MediaTypeWithQualityHeaderValue::new("application/json")?);
//! request.content = Some(StringContent::with_media_type(r#"{"sku":"A1"}"#, "application/json")?.into());
//! assert_eq!(request.headers.get_values("Authorization")?, ["Bearer s3cr3t"]);
//! # Ok::<(), rustnet_system::Exception>(())
//! ```
//!
//! ## Differences from .NET
//!
//! - Properties are public fields (`request.headers`, `response.status_code`).
//! - Methods that throw return [`rustnet_system::Result`]; async ones are
//!   `async fn`s with a `_with_token` overload taking a `CancellationToken`.
//! - Header names are case-insensitive as always, but custom names are
//!   stored in lower case (known ones print as `Content-Type`).
//! - Request header values may hold UTF-8 (sent as is); .NET only allows
//!   ASCII unless a `RequestHeaderEncodingSelector` is set.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod client;
mod client_handler;
mod content;
mod error;
mod handler;
pub mod headers;
mod method;
mod proxy;
mod request;
mod response;
mod sockets;
mod status;
mod util;
mod version;

pub use client::HttpClient;
pub use client_handler::HttpClientHandler;
pub use content::{
    ByteArrayContent, FormUrlEncodedContent, HttpContent, HttpContentStream, MultipartContent,
    MultipartFormDataContent, ReadOnlyMemoryContent, StreamContent, StringContent,
};
pub use error::{HttpRequestError, HttpRequestExceptionExt, http_io_exception, http_request_exception};
pub use handler::{DelegatingHandler, HttpClientFactory, HttpFuture, HttpMessageHandler, HttpMessageInvoker};
pub use method::HttpMethod;
pub use proxy::{HttpEnvironmentProxy, IWebProxy, NetworkCredential, WebProxy};
pub use request::{HttpRequestMessage, HttpRequestOptions, HttpRequestOptionsKey, IntoRequestUri};
pub use response::HttpResponseMessage;
pub use sockets::{
    DecompressionMethods, RemoteCertificate, RemoteCertificateValidationCallback, SocketsHttpHandler,
    SslClientAuthenticationOptions, SslPolicyErrors,
};
pub use status::HttpStatusCode;
pub use version::{HttpCompletionOption, HttpVersion, HttpVersionPolicy};
