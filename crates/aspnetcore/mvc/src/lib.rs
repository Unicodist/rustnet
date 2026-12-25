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
//! | `services.AddControllers()`, `ApiBehaviorOptions` | [`MvcServiceCollectionExtensions::add_controllers`], [`ApiBehaviorOptions`] |
//! | `app.MapControllers()` | [`ControllerEndpointRouteBuilderExtensions::map_controllers`] |
//! | `ActionResult<T>`, `NotFound()`, `Created(...)` | [`ActionResult`](rustnet_aspnetcore_http::ActionResult), [`Results`](rustnet_aspnetcore_http::Results) |
//! | `ControllerActionDescriptor` | [`ActionDescriptor`] |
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
//! - Not available yet: filters, validation attributes, forms and files,
//!   content negotiation, and controllers without `[ApiController]`.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

// The macro's paths also work in this crate.
extern crate self as rustnet_aspnetcore_mvc;

mod action;
mod controllers;
mod options;
mod shape;

pub use action::{ActionDescriptor, BindingSource, ParameterDescriptor};
pub use controllers::{
    ControllerActionEndpointConventionBuilder, ControllerEndpointRouteBuilderExtensions, IController,
};
pub use options::{ApiBehaviorOptions, IMvcBuilder, MvcServiceCollectionExtensions};
pub use rustnet_aspnetcore_mvc_macros::api_controller;

/// What `#[api_controller]` writes refers to this.
#[doc(hidden)]
#[allow(missing_docs)]
pub mod __mvc {
    pub use crate::action::*;
    pub use crate::controllers::{ActionRoute, ControllerRegistration, ControllerRoutes, IController};
    pub use inventory;
    pub use rustnet_aspnetcore_http as http;
    pub use rustnet_aspnetcore_routing::{EndpointConventionBuilderExtensions, RouteHandlerBuilder, TagsMetadata};
    pub use rustnet_extensions_dependency_injection_abstractions::Injectable;
}
