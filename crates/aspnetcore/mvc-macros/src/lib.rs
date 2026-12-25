//! `#[api_controller]`.
//!
//! Use it through `rustnet-aspnetcore-mvc`, `rustnet-aspnetcore` or
//! `rustnet`, which re-export it.

use proc_macro::TokenStream;

mod controller;
mod template;

/// `[ApiController]`: makes the methods of an `impl` block that have a route
/// into the endpoints of a web API. `map_controllers` finds the type by
/// itself; it needs `#[derive(Injectable)]`, and is created for every request
/// with its services.
///
/// The other attributes go below this one.
///
/// ## Routes
///
/// | Attribute | On |
/// |---|---|
/// | `#[route("template", name = "...", order = 1)]` | the controller or an action, more than once if needed |
/// | `#[http_get]`, `#[http_get("template", name = "...", order = 1)]`, and `http_post`, `http_put`, `http_delete`, `http_patch`, `http_head`, `http_options` | an action |
/// | `#[accept_verbs("GET", "HEAD", route = "template")]` | an action |
/// | `#[action_name("Name")]` | an action |
///
/// An action's template continues the controller's, unless it starts with `/`
/// or `~/`. `[controller]` stands for the type's name without `Controller`,
/// and `[action]` for the method's name as .NET would write it: `GetAll` for
/// `get_all` or `get_all_async`. `[[` and `]]` are brackets.
///
/// ## Parameters
///
/// The type and name of a parameter say where it comes from:
///
/// - Types that bind themselves (`IBindableFromHttpContext`), such as
///   `Arc<T>` services, `Logger<T>`, `HttpContext`, `CancellationToken` and
///   `FromQuery<T>`, do so.
/// - A name in the route's template is a route parameter.
/// - Text, numbers, enums without data, `Guid`, `DateTime` and the like come
///   from the query string.
/// - Anything else is the JSON body: structs, enums with data, maps and
///   lists.
///
/// An attribute says otherwise:
///
/// | Attribute | |
/// |---|---|
/// | `#[from_route]`, `#[from_query]`, `#[from_header]`, optionally with `(name = "...")` | A struct takes its fields from all the values. A header's default name is the parameter's, with `-` for `_`. |
/// | `#[from_body]`, `#[from_services]` | |
/// | `#[default_value(expression)]` | what a missing value is |
///
/// A parameter that is an `Option` may be missing. When others are, or don't
/// parse, the response is a 400 `ValidationProblemDetails` that lists them
/// all, and the action doesn't run.
///
/// ## What an action returns
///
/// An `IResult`, or a value that `serde` can write, which is sent as JSON;
/// also as a `Result`, whose error becomes an `Exception` and is thrown. `None` is an empty 204
/// response. An error status without a body becomes `ProblemDetails`.
///
/// ## Filters
///
/// `#[filter(expression)]`, `#[type_filter(Type)]` and
/// `#[service_filter(Type)]`, optionally with `order = 1`, add a filter to
/// the controller or an action. The expression makes one object for the
/// application; of the type, one is created for each request with its
/// dependencies injected, or found in the container.
///
/// ## Metadata
///
/// `#[authorize]`, `#[authorize("policy")]`,
/// `#[authorize(policy = "...", roles = "...", authentication_schemes = "...")]`,
/// `#[allow_anonymous]`, `#[enable_cors]`, `#[enable_cors("policy")]`,
/// `#[disable_cors]`, `#[tags("...")]` and `#[metadata(expression)]` work on
/// the controller and on actions.
///
/// `#[api_controller(crate = path)]` sets the path to
/// `rustnet-aspnetcore-mvc` when it isn't a direct dependency.
#[proc_macro_attribute]
pub fn api_controller(arguments: TokenStream, item: TokenStream) -> TokenStream {
    controller::expand(arguments.into(), item.into()).into()
}
