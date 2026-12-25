//! # rustnet-aspnetcore-mvc
//!
//! `Microsoft.AspNetCore.Mvc` for Rust: web APIs with controllers.
//! `rustnet-aspnetcore` makes it available on `WebApplication`.
//!
//! ```
//! use rustnet_aspnetcore_http::{ActionResult, HttpResult, Results};
//! use rustnet_aspnetcore_mvc::*;
//! use rustnet_aspnetcore_routing::IEndpointRouteBuilder;
//! use rustnet_extensions_dependency_injection_abstractions::Injectable;
//! use serde::{Deserialize, Serialize};
//! use std::sync::Arc;
//!
//! #[derive(Serialize, Deserialize, Clone)]
//! struct Todo { id: u32, title: String }
//!
//! trait ITodoStore: Send + Sync {
//!     fn all(&self, search: Option<&str>) -> Vec<Todo>;
//!     fn find(&self, id: u32) -> Option<Todo>;
//!     fn add(&self, todo: &Todo);
//! }
//!
//! #[derive(Injectable)]
//! struct TodosController {
//!     store: Arc<dyn ITodoStore>,
//! }
//!
//! #[api_controller]
//! #[route("api/[controller]")]
//! impl TodosController {
//!     // GET api/todos?search=milk
//!     #[http_get]
//!     async fn get_all(&self, search: Option<String>) -> Vec<Todo> {
//!         self.store.all(search.as_deref())
//!     }
//!
//!     // GET api/todos/5
//!     #[http_get("{id:int}")]
//!     async fn get(&self, id: u32) -> ActionResult<Todo> {
//!         match self.store.find(id) {
//!             Some(todo) => todo.into(),
//!             None => Results::not_found().into(),
//!         }
//!     }
//!
//!     // POST api/todos
//!     #[http_post]
//!     async fn create(&self, todo: Todo) -> HttpResult {
//!         self.store.add(&todo);
//!         Results::created(format!("/api/todos/{}", todo.id), todo)
//!     }
//! }
//!
//! fn configure(app: &impl IEndpointRouteBuilder) {
//!     app.map_controllers();
//! }
//! ```
//!
//! | .NET | rustnet |
//! |---|---|
//! | `[ApiController]` on a class | [`#[api_controller]`](api_controller) on its `impl` block |
//! | `[Route]`, `[HttpGet]`, `[HttpPost]`, ..., `[AcceptVerbs]`, `[ActionName]` | `#[route]`, `#[http_get]`, `#[http_post]`, ..., `#[accept_verbs]`, `#[action_name]` |
//! | `[FromRoute]`, `[FromQuery]`, `[FromHeader]`, `[FromBody]`, `[FromServices]` | `#[from_route]`, `#[from_query]`, `#[from_header]`, `#[from_body]`, `#[from_services]` |
//! | `[EnableCors]`, `[DisableCors]` | `#[enable_cors]`, `#[enable_cors("policy")]`, `#[disable_cors]` |
//! | `[Authorize]`, `[AllowAnonymous]`, `[Tags]`, any other metadata | `#[authorize]`, `#[allow_anonymous]`, `#[tags]`, `#[metadata(value)]` |
//! | `[MyFilter]`, `[TypeFilter]`, `[ServiceFilter]`, `options.Filters.Add(...)` | `#[filter(MyFilter)]`, `#[type_filter(...)]`, `#[service_filter(...)]`, [`MvcOptions::filters`] |
//! | `IActionFilter`, `IExceptionFilter`, `IResultFilter`, `IAlwaysRunResultFilter` and their async versions | [`IActionFilter`], [`IExceptionFilter`], [`IResultFilter`], [`IAlwaysRunResultFilter`], [`IAsyncActionFilter`], ... |
//! | `services.AddControllers()`, `ApiBehaviorOptions` | [`MvcServiceCollectionExtensions::add_controllers`], [`ApiBehaviorOptions`] |
//! | `app.MapControllers()` | [`ControllerEndpointRouteBuilderExtensions::map_controllers`] |
//! | `ActionResult<T>`, `NotFound()`, `Created(...)` | [`ActionResult`](rustnet_aspnetcore_http::ActionResult), [`Results`](rustnet_aspnetcore_http::Results) |
//! | `ControllerActionDescriptor` | [`ActionDescriptor`] |
//!
//! ## Filters
//!
//! Filters run around an action. For a request, in this order:
//!
//! 1. The parameters bind. If they don't, the result is a 400 response.
//! 2. [Action filters](IActionFilter) run around the action. They see its
//!    arguments and its result, and may change them or answer instead.
//! 3. If any of that failed, [exception filters](IExceptionFilter) may
//!    answer.
//! 4. [Result filters](IResultFilter) run around the sending of the result.
//!
//! A filter in [`MvcOptions`] is for every action, and one on a controller or
//! an action for that one. The order is that of .NET; see
//! [`Filter::with_order`].
//!
//! ```
//! use rustnet_aspnetcore_http::Results;
//! use rustnet_aspnetcore_mvc::*;
//! use rustnet_extensions_dependency_injection_abstractions::Injectable;
//! use rustnet_extensions_logging_abstractions::{Logger, log_error};
//!
//! struct ApiVersion(&'static str);
//!
//! impl IResultFilter for ApiVersion {
//!     fn on_result_executing(&self, context: &mut ResultExecutingContext) -> rustnet_system::Result<()> {
//!         context.http_context.response().headers().set("X-Api-Version", self.0)
//!     }
//! }
//!
//! #[derive(Injectable)]
//! struct LogFailures {
//!     logger: Logger<LogFailures>,
//! }
//!
//! impl IExceptionFilter for LogFailures {
//!     fn on_exception(&self, context: &mut ExceptionContext) -> rustnet_system::Result<()> {
//!         log_error!(self.logger, "{Action} failed: {Error}", context.action_descriptor.action_name, &context.exception);
//!         context.result = Some(Results::problem());
//!         Ok(())
//!     }
//! }
//!
//! #[derive(Injectable)]
//! struct OrdersController;
//!
//! #[api_controller]
//! #[route("api/[controller]")]
//! #[filter(ApiVersion("2"))]
//! #[type_filter(LogFailures)]
//! impl OrdersController {
//!     #[http_get("{id}")]
//!     #[filter(ApiVersion("3"), order = 1)]
//!     async fn get(&self, id: u32) -> String {
//!         format!("order {id}")
//!     }
//! }
//! ```
//!
//! ## Differences from .NET
//!
//! - Only methods with a route attribute are actions; others are ordinary
//!   methods.
//! - There is no base class: an action that needs the request takes an
//!   `HttpContext` parameter.
//! - A parameter must be in the request unless its type is `Option` or it has
//!   a `#[default_value(...)]`. .NET uses 0 or `false` for a missing number or
//!   `bool`.
//! - `Results` are for controllers too: an error status without a body
//!   becomes `ProblemDetails`, as with `NotFound()` in .NET.
//! - A controller is created once its parameters have bound.
//! - The messages about malformed JSON are `serde_json`'s.
//! - A filter sees a result as an [`HttpResult`](rustnet_aspnetcore_http::HttpResult),
//!   whose [`value`](rustnet_aspnetcore_http::HttpResult::value) is JSON
//!   already.
//! - The filter contexts have no `Controller`: it is created after the action
//!   filters have started. They have no `ModelState` either.
//! - Exception filters also see panics.
//! - An endpoint filter on a controller refuses a request by returning a
//!   result. Setting an error status and calling `next` runs the action, as in .NET.
//! - Not available yet: authorization and resource filters, validation attributes, forms and files,
//!   content negotiation, and controllers without `[ApiController]`.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

// The macro's paths also work in this crate.
extern crate self as rustnet_aspnetcore_mvc;

mod action;
mod controllers;
#[doc(hidden)]
pub mod filter_kinds;
mod filters;
mod invoker;
mod options;
mod shape;

pub use action::{ActionDescriptor, BindingSource, ParameterDescriptor};
pub use controllers::{
    ControllerActionEndpointConventionBuilder, ControllerEndpointRouteBuilderExtensions, IController,
};
pub use filters::{
    ActionArguments, ActionExecutedContext, ActionExecutingContext, ActionExecutionDelegate, ExceptionContext, Filter,
    FilterCollection, IActionFilter, IAlwaysRunResultFilter, IAsyncActionFilter, IAsyncAlwaysRunResultFilter,
    IAsyncExceptionFilter, IAsyncResultFilter, IExceptionFilter, IResultFilter, IntoFilter, ResultExecutedContext,
    ResultExecutingContext, ResultExecutionDelegate,
};
pub use options::{ApiBehaviorOptions, IMvcBuilder, MvcOptions, MvcServiceCollectionExtensions};
pub use rustnet_aspnetcore_mvc_macros::api_controller;

/// What `#[api_controller]` writes refers to this.
#[doc(hidden)]
#[allow(missing_docs)]
pub mod __mvc {
    pub use crate::action::*;
    pub use crate::controllers::{ActionRoute, ControllerRegistration, ControllerRoutes, IController};
    pub use crate::filter_kinds;
    pub use crate::filters::Filter;
    pub use crate::{filter, service_filter, type_filter};
    pub use inventory;
    pub use rustnet_aspnetcore_http as http;
    pub use rustnet_aspnetcore_routing::{EndpointConventionBuilderExtensions, RouteHandlerBuilder, TagsMetadata};
    pub use rustnet_extensions_dependency_injection_abstractions::Injectable;
    use rustnet_extensions_dependency_injection_abstractions::{IServiceProvider, ServiceProviderExt};
    use std::sync::Arc;

    pub fn required_service<T: Send + Sync + 'static>(
        services: &dyn IServiceProvider,
    ) -> rustnet_system::Result<Arc<T>> {
        services.get_required_service::<T>()
    }
}
