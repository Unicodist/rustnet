//! # rustnet-net-http
//!
//! `System.Net.Http` for Rust: `HttpClient`, its handler pipeline, the
//! `SocketsHttpHandler` transport (HTTP/1.1 and HTTP/2, TLS, proxies,
//! redirects, decompression, connection pooling) and the message types.
//!
//! ```no_run
//! use rustnet_net_http::{HttpClient, StringContent};
//!
//! # async fn run() -> rustnet_system::Result<()> {
//! let client = HttpClient::new();
//! let page = client.get_string_async("https://example.com/").await?;
//! let response = client
//!     .post_async("https://api.example.com/orders", StringContent::with_media_type(r#"{"sku":"A1"}"#, "application/json")?)
//!     .await?;
//! response.ensure_success_status_code()?;
//! # Ok(()) }
//! ```
//!
//! | .NET | rustnet |
//! |---|---|
//! | `HttpClient`, `HttpMessageInvoker` | [`HttpClient`], [`HttpMessageInvoker`] |
//! | `HttpMessageHandler`, `DelegatingHandler`, `HttpClientFactory.CreatePipeline` | [`HttpMessageHandler`], [`DelegatingHandler`], [`HttpClientFactory`] |
//! | `SocketsHttpHandler`, `HttpClientHandler` | [`SocketsHttpHandler`], [`HttpClientHandler`] |
//! | `IWebProxy`, `WebProxy`, `NetworkCredential`, `DecompressionMethods` | [`IWebProxy`], [`WebProxy`], [`NetworkCredential`], [`DecompressionMethods`] |
//! | `CookieContainer`, `CookieCollection`, `Cookie` | [`CookieContainer`], [`CookieCollection`], [`Cookie`] |
//! | `SslClientAuthenticationOptions`, `RemoteCertificateValidationCallback`, `SslPolicyErrors` | [`SslClientAuthenticationOptions`], [`RemoteCertificateValidationCallback`], [`SslPolicyErrors`] |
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
//! - A handler is a trait object returning a boxed future
//!   ([`HttpFuture`]); a [`DelegatingHandler`] gets the next handler as an
//!   argument instead of an `InnerHandler` property.
//! - TLS is rustls with the operating system's trusted roots. The
//!   validation callback sees the certificate as DER bytes instead of an
//!   `X509Certificate2`. Client certificates are not supported yet.
//! - HTTP/3 is not supported: requests that need it fail with
//!   `HttpRequestException`, as on a .NET platform without QUIC.
//! - Proxy credentials are sent with Basic authentication only (no
//!   NTLM/Negotiate); server authentication goes through headers.
//! - [`CookieContainer`] returns copies of its cookies, so setting
//!   `Expired` on one doesn't delete it; [`CookieContainer::remove`] does.
//! - A `Set-Cookie` line holds one cookie, whose value may have commas, as
//!   in browsers. .NET splits it there and loses the attributes that follow.
//! - After a redirect to another host, a `Cookie` header set on the request
//!   is not sent again.
//! - Requests run on the caller's Tokio runtime, or on rustnet's thread
//!   pool when there is none.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod client;
mod client_handler;
mod content;
mod cookies;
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
pub use cookies::{Cookie, CookieCollection, CookieContainer};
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
