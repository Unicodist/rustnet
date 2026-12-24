//! # rustnet-aspnetcore-diagnostics
//!
//! `Microsoft.AspNetCore.Diagnostics` for Rust: middleware that turns
//! failures into useful responses. `rustnet-aspnetcore` makes it available
//! on `WebApplication`.
//!
//! | .NET | rustnet |
//! |---|---|
//! | `UseExceptionHandler()`, `(path)`, `(options)`, `(app => ...)` | [`ExceptionHandlerExtensions`]: `use_exception_handler`, `_with_path`, `_with_options`, `_with_branch` |
//! | `IExceptionHandler`, `AddExceptionHandler<T>()`, `AddExceptionHandler(options => ...)` | [`IExceptionHandler`], [`ExceptionHandlerServiceCollectionExtensions`] |
//! | `ExceptionHandlerOptions` | [`ExceptionHandlerOptions`] |
//! | `IExceptionHandlerFeature`, `IExceptionHandlerPathFeature` | [`ExceptionHandlerFeature`] |
//! | `UseStatusCodePages()`, `(handler)`, `(contentType, bodyFormat)`, `(options)`, `(app => ...)` | [`StatusCodePagesExtensions`]: `use_status_code_pages`, `_with_handler`, `_with_format`, `_with_options`, `_with_branch` |
//! | `UseStatusCodePagesWithRedirects`, `UseStatusCodePagesWithReExecute` | `use_status_code_pages_with_redirects`, `use_status_code_pages_with_re_execute` |
//! | `IStatusCodePagesFeature`, `IStatusCodeReExecuteFeature`, `[SkipStatusCodePages]` | [`StatusCodePagesFeature`], [`StatusCodeReExecuteFeature`], [`SkipStatusCodePages`] |
//! | `UseDeveloperExceptionPage()` | [`DeveloperExceptionPageExtensions`] |
//!
//! ## An API that explains its errors
//!
//! ```
//! use rustnet_aspnetcore_diagnostics::*;
//! use rustnet_aspnetcore_http::{IApplicationBuilder, ProblemDetailsServiceCollectionExtensions};
//! use rustnet_extensions_dependency_injection_abstractions::ServiceCollection;
//!
//! fn configure(services: &mut ServiceCollection, app: &impl IApplicationBuilder) {
//!     services.add_problem_details();
//!     app.use_exception_handler(); // failures: 500 with a JSON body
//!     app.use_status_code_pages(); // empty 4xx and 5xx responses: the same
//! }
//! ```
//!
//! ## Differences from .NET
//!
//! - A panic counts as an exception.
//! - Exceptions carry no stack trace, so the developer exception page shows
//!   none, nor source code. `IDeveloperPageExceptionFilter` is not ported.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod developer_exception_page;
mod exception_handler;
mod status_code_pages;

pub use developer_exception_page::DeveloperExceptionPageExtensions;
pub use exception_handler::{
    ExceptionHandledType, ExceptionHandlerExtensions, ExceptionHandlerFeature, ExceptionHandlerOptions,
    ExceptionHandlerServiceCollectionExtensions, ExceptionHandlerSuppressDiagnosticsContext, IExceptionHandler,
    StatusCodeSelector, SuppressDiagnosticsCallback,
};
pub use status_code_pages::{
    SkipStatusCodePages, StatusCodeContext, StatusCodePagesExtensions, StatusCodePagesFeature, StatusCodePagesHandler,
    StatusCodePagesOptions, StatusCodeReExecuteFeature,
};

use rustnet_aspnetcore_http::{ApplicationBuilder, BadHttpRequestExceptionExt, HttpContext, StatusCodes};
use rustnet_aspnetcore_routing::{EndpointDataSource, EndpointRoutingApplicationBuilderExtensions};
use rustnet_extensions_dependency_injection_abstractions::{IServiceProvider, ServiceProviderExt};
use rustnet_extensions_logging_abstractions::{ILogger, ILoggerFactory, NullLogger, log_debug};
use rustnet_extensions_options::IOptions;
use rustnet_system::{Exception, ExceptionKind, Result};
use std::sync::Arc;

fn logger(services: &dyn IServiceProvider, category: &str) -> Result<Arc<dyn ILogger>> {
    Ok(match services.get_service::<dyn ILoggerFactory>()? {
        Some(loggers) => loggers.create_logger(category),
        None => NullLogger::instance(),
    })
}

fn options<T: Clone + Default + Send + Sync + 'static>(services: &dyn IServiceProvider) -> Result<T> {
    Ok(match services.get_service::<dyn IOptions<T>>()? {
        Some(options) => (*options.value()?).clone(),
        None => T::default(),
    })
}

/// `RerouteHelper`: a pipeline that starts with routing, so that running the
/// rest of the application for another path finds that path's endpoint. It
/// needs the rest as its end. Without endpoints there is nothing to route.
fn routing_branch(app: &ApplicationBuilder) -> ApplicationBuilder {
    let branch = app.branch();
    if app.property::<EndpointDataSource>().is_some() {
        branch.use_routing();
    }
    branch
}

/// Whether `error` only says that the client disconnected. Then there is
/// nobody to answer: it is logged, and the response becomes a 499.
fn client_left(context: &HttpContext, error: &Exception, logger: &dyn ILogger) -> Result<bool> {
    // A body that ends early is a `BadHttpRequestException`, in .NET a kind of
    // `IOException`.
    let canceled = error.is(&ExceptionKind::OperationCanceledException)
        || error.is(&ExceptionKind::IOException)
        || error.bad_request_status_code().is_some();
    if !canceled || !context.request_aborted().is_cancellation_requested() {
        return Ok(false);
    }
    log_debug!(logger, event_id = 4, "The request was aborted by the client.");
    let response = context.response();
    if !response.has_started() {
        response.set_status_code(StatusCodes::STATUS_499_CLIENT_CLOSED_REQUEST)?;
    }
    Ok(true)
}
