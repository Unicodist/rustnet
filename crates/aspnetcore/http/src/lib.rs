//! # rustnet-aspnetcore-http
//!
//! `Microsoft.AspNetCore.Http` for Rust: the request and response an
//! application sees, the middleware pipeline, and the interface between an
//! application and the server that hosts it. Applications normally use it
//! through `rustnet-aspnetcore`, which adds `WebApplication`.
//!
//! | .NET | rustnet |
//! |---|---|
//! | `HttpContext`, `HttpRequest`, `HttpResponse`, `ConnectionInfo` | [`HttpContext`], [`HttpRequest`], [`HttpResponse`], [`ConnectionInfo`] |
//! | `RequestDelegate`, `IApplicationBuilder`, `ApplicationBuilder`, `IMiddleware` | [`RequestDelegate`], [`IApplicationBuilder`], [`ApplicationBuilder`], [`IMiddleware`] |
//! | `IHeaderDictionary`, `IQueryCollection`, `RouteValueDictionary` | [`HeaderDictionary`], [`QueryCollection`], [`RouteValueDictionary`] |
//! | `Request.Cookies`, `Response.Cookies`, `CookieOptions` | [`HttpRequest::cookies`], [`HttpResponse::cookies`], [`CookieOptions`] |
//! | `PathString`, `QueryString`, `HostString` | [`PathString`], [`QueryString`], [`HostString`] |
//! | `HttpRequest.Body` | [`RequestBody`] |
//! | `HttpResponse.Body = stream`, `IHttpsCompressionFeature` | [`HttpResponse::set_body_filter`], [`HttpsCompressionMode`] |
//! | `Endpoint`, `EndpointMetadataCollection` | [`Endpoint`], [`EndpointMetadataCollection`] |
//! | `HttpContext.User`, `ClaimsPrincipal` | [`HttpContext::user`], [`ClaimsPrincipal`] |
//! | `[Authorize]`, `[AllowAnonymous]` | [`AuthorizeAttribute`], [`AllowAnonymousAttribute`] |
//! | `[EnableCors]`, `[DisableCors]` | [`EnableCorsAttribute`], [`DisableCorsAttribute`] |
//! | `IResult`, `Results`, `ActionResult<T>` | [`IResult`], [`Results`], [`Json`], [`ActionResult`] |
//! | `ProblemDetails`, `HttpValidationProblemDetails`, `AddProblemDetails`, `IProblemDetailsService`, `IProblemDetailsWriter` | [`ProblemDetails`], [`HttpValidationProblemDetails`], [`ProblemDetailsServiceCollectionExtensions`], [`IProblemDetailsService`], [`IProblemDetailsWriter`] |
//! | `ReasonPhrases` | [`ReasonPhrases`] |
//! | `StatusCodes`, `BadHttpRequestException` | [`StatusCodes`], [`bad_http_request_exception`] |
//! | `IServer`, `IHttpApplication<TContext>` | [`IServer`], [`HostingApplication`] |
//!
//! ## Differences from .NET
//!
//! - Properties are methods on `&self` (`context.response().set_status_code(404)?`),
//!   so a context can be shared freely; setters fail once the response has
//!   started.
//! - `Method` is `http::Method` and versions of `http`'s types appear where
//!   a server hands over a request.
//! - A header, query or route value is a `String`; repeated ones are read
//!   with `get_values` instead of `StringValues`.
//! - A cookie's `domain` and `path` can't contain `;`, which in .NET adds
//!   attributes to the cookie.
//! - A problem's `traceId` is the request's `TraceIdentifier`: there is no
//!   `System.Diagnostics.Activity` to take a W3C trace id from.
//! - The names in JSON come from `serde` attributes
//!   (`#[serde(rename_all = "camelCase")]` gives .NET's web defaults). The
//!   values of `System` types (`Guid`, `DateTime`, `DateOnly`, `Decimal`, ...)
//!   look as `System.Text.Json` writes them.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod application;
mod body;
mod builder;
mod collections;
mod compression;
mod context;
mod cookies;
mod endpoint;
mod error;
mod headers;
mod json;
mod path;
mod problem_details;
mod results;
mod server;
mod status_codes;
#[doc(hidden)]
pub mod values;

pub use application::{HostingApplication, ProcessRequest, ResponseAborted, ResponseBody, catch_panics};
pub use body::RequestBody;
pub use builder::{ApplicationBuilder, HttpTask, IApplicationBuilder, IMiddleware, MiddlewareFactory, RequestDelegate};
pub use collections::{QueryCollection, RouteValueDictionary};
pub use compression::{HttpsCompressionMode, ResponseBodyFilter};
#[doc(hidden)]
pub use compression::{forget_https_compression, select_encoding, vary_by_accept_encoding};
pub use context::{
    ConnectionInfo, FeatureCollection, HttpContext, HttpRequest, HttpResponse, ItemsDictionary, RequestServicesScope,
};
pub use cookies::{
    CookieBuilder, CookieOptions, CookieSecurePolicy, RequestCookieCollection, ResponseCookies, SameSiteMode,
};
#[doc(hidden)]
pub use cookies::{IResponseCookiesPolicy, ResponseCookiesPolicyFeature};
pub use endpoint::{
    AllowAnonymousAttribute, AllowCookieRedirectAttribute, AuthorizeAttribute, DisableCookieRedirectMetadata,
    DisableCorsAttribute, EnableCorsAttribute, Endpoint, EndpointMetadataCollection,
};
#[doc(hidden)]
pub use endpoint::{
    AuthorizationInvoked, CorsInvoked, CorsMetadata, CorsPolicyMetadata, add_authorization_policy_type,
};
pub use error::{BadHttpRequestExceptionExt, bad_http_request_exception};
pub use headers::HeaderDictionary;
/// The request method, `HttpMethods` in .NET.
pub use http::Method;
pub use path::{HostString, PathString, QueryString};
pub use problem_details::{
    HttpValidationProblemDetails, IProblemDetailsService, IProblemDetailsWriter, ProblemDetails, ProblemDetailsContext,
    ProblemDetailsExtensions, ProblemDetailsOptions, ProblemDetailsServiceCollectionExtensions, ProblemDetailsTask,
    accepted_media_types,
};
#[doc(hidden)]
pub use results::object_result;
pub use results::{ActionResult, HttpResult, IResult, Json, Results};
pub use rustnet_security_claims::{Claim, ClaimTypes, ClaimValueTypes, ClaimsIdentity, ClaimsPrincipal};
pub use server::IServer;
pub use status_codes::{ReasonPhrases, StatusCodes};
