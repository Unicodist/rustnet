//! # rustnet-aspnetcore-routing
//!
//! `Microsoft.AspNetCore.Routing` for Rust: route templates, endpoint
//! routing and minimal-API endpoints. `rustnet-aspnetcore` makes it
//! available on `WebApplication`.
//!
//! | .NET | rustnet |
//! |---|---|
//! | `app.MapGet("/orders/{id}", handler)` and the other `Map*` methods | [`IEndpointRouteBuilder`] |
//! | `MapGroup`, `RouteGroupBuilder` | [`IEndpointRouteBuilder::map_group`], [`RouteGroupBuilder`] |
//! | `WithName`, `WithTags`, `WithMetadata`, `WithOrder` | [`EndpointConventionBuilderExtensions`] |
//! | `AddEndpointFilter`, `AddEndpointFilterFactory`, `IEndpointFilter` | [`EndpointFilterExtensions`], [`IEndpointFilter`] |
//! | `[FromRoute]`, `[FromQuery]`, `[FromHeader]`, `[FromBody]`, `[FromServices]` | [`FromRoute`], [`FromQuery`], [`FromHeader`], [`FromBody`], [`FromServices`] |
//! | `IBindableFromHttpContext<TSelf>` | [`IBindableFromHttpContext`] |
//! | `RouteHandlerOptions.ThrowOnBadRequest` | [`RouteHandlerOptions`] |
//! | `UseRouting`, `UseEndpoints` | [`EndpointRoutingApplicationBuilderExtensions`] |
//! | `RoutePattern`, `IRouteConstraint`, `RouteOptions.ConstraintMap` | [`RoutePattern`], [`IRouteConstraint`], [`RouteOptions`] |
//!
//! ## Route templates
//!
//! Templates and their precedence are .NET's: `/orders/{id}`, optional
//! (`{id?}`), default (`{id=1}`) and catch-all (`{*path}`) parameters, several
//! parts in a segment (`{name}.{extension}`), and the constraints `int`,
//! `long`, `bool`, `datetime`, `decimal`, `double`, `float`, `guid`, `alpha`,
//! `required`, `file`, `nonfile`, `min(n)`, `max(n)`, `range(a,b)`,
//! `length(n)`, `length(a,b)`, `minlength(n)`, `maxlength(n)` and
//! `regex(...)`. Literals ignore case. A path that matches a template but
//! not its method gets a 405 response with an `Allow` header.
//!
//! `regex` uses the `regex` crate, which has no look-around or
//! back-references.
//!
//! ## Differences from .NET
//!
//! - Endpoint filters run once the parameters have bound. .NET also runs them
//!   for some requests whose parameters don't bind, with 0 or `null` in their
//!   place.
//! - What a filter sees as the result of a handler is an
//!   [`HttpResult`](rustnet_aspnetcore_http::HttpResult), and its
//!   [`value`](rustnet_aspnetcore_http::HttpResult::value) is JSON already.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod binding;
mod constraints;
mod endpoints;
mod filters;
mod matcher;
mod middleware;
mod pattern;

pub use binding::{
    AsyncHandler, FromBody, FromHeader, FromQuery, FromRoute, FromServices, IBindableFromHttpContext, IRouteHandler,
    ParameterBinder, RouteHandlerOptions, SyncHandler,
};
pub use constraints::{IRouteConstraint, RouteOptions};
pub use endpoints::{
    Conventions, EndpointConventionBuilderExtensions, EndpointDataSource, EndpointNameMetadata, EndpointRoutes,
    HttpMethodMetadata, IEndpointConventionBuilder, IEndpointRouteBuilder, RouteGroupBuilder, RouteHandlerBuilder,
    TagsMetadata,
};
#[doc(hidden)]
pub use filters::{ArgumentValues, EndpointBuild, RequestDelegateFactory};
pub use filters::{
    EndpointArguments, EndpointFilterDelegate, EndpointFilterExtensions, EndpointFilterFactoryContext,
    EndpointFilterInvocationContext, EndpointFilterTask, EndpointParameter, IEndpointFilter,
};
pub use middleware::{EndpointRoutingApplicationBuilderExtensions, RoutingAdded};
pub use pattern::RoutePattern;
