//! `AddControllers` and `ApiBehaviorOptions`.

use crate::FilterCollection;
use rustnet_aspnetcore_http::{HttpContext, HttpResult, HttpValidationProblemDetails};
use rustnet_extensions_dependency_injection_abstractions::ServiceCollection;
use rustnet_extensions_options::OptionsServiceCollectionExtensions;
use std::fmt;
use std::sync::Arc;

type InvalidModelStateResponseFactory = dyn Fn(&HttpContext, HttpValidationProblemDetails) -> HttpResult + Send + Sync;

/// `ApiBehaviorOptions`: what API controllers do with requests that aren't
/// right. Set them with [`IMvcBuilder::configure_api_behavior_options`].
#[derive(Clone, Default)]
pub struct ApiBehaviorOptions {
    /// `SuppressMapClientErrors`: whether a result such as
    /// `Results::not_found()` keeps its empty body instead of becoming
    /// `ProblemDetails`.
    pub suppress_map_client_errors: bool,
    /// `InvalidModelStateResponseFactory`: makes the response to a request
    /// whose parameters don't bind, from the messages for each of them.
    pub invalid_model_state_response_factory: Option<Arc<InvalidModelStateResponseFactory>>,
}

impl fmt::Debug for ApiBehaviorOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ApiBehaviorOptions")
            .field("suppress_map_client_errors", &self.suppress_map_client_errors)
            .field("invalid_model_state_response_factory", &self.invalid_model_state_response_factory.is_some())
            .finish()
    }
}

/// `MvcOptions`: what applies to every controller. Set them with
/// [`add_controllers_with`](MvcServiceCollectionExtensions::add_controllers_with).
#[derive(Debug, Clone, Default)]
pub struct MvcOptions {
    /// `Filters`: the filters of every action.
    pub filters: FilterCollection,
}

/// `MvcServiceCollectionExtensions`
pub trait MvcServiceCollectionExtensions {
    /// `AddControllers()`: the services of API controllers, and a builder to
    /// configure them with.
    fn add_controllers(&mut self) -> IMvcBuilder<'_>;

    /// `AddControllers(options => ...)`
    ///
    /// ```
    /// use rustnet_aspnetcore_mvc::*;
    /// use rustnet_extensions_dependency_injection_abstractions::ServiceCollection;
    ///
    /// struct NoStore;
    ///
    /// impl IResultFilter for NoStore {
    ///     fn on_result_executing(&self, context: &mut ResultExecutingContext) -> rustnet_system::Result<()> {
    ///         context.http_context.response().headers().set("Cache-Control", "no-store")
    ///     }
    /// }
    ///
    /// let mut services = ServiceCollection::new();
    /// services.add_controllers_with(|options| {
    ///     options.filters.add(NoStore);
    /// });
    /// ```
    fn add_controllers_with<F>(&mut self, configure: F) -> IMvcBuilder<'_>
    where
        F: Fn(&mut MvcOptions) + Send + Sync + 'static;
}

impl MvcServiceCollectionExtensions for ServiceCollection {
    fn add_controllers(&mut self) -> IMvcBuilder<'_> {
        self.add_options::<ApiBehaviorOptions>();
        self.add_options::<MvcOptions>();
        IMvcBuilder { services: self }
    }

    fn add_controllers_with<F>(&mut self, configure: F) -> IMvcBuilder<'_>
    where
        F: Fn(&mut MvcOptions) + Send + Sync + 'static,
    {
        self.configure::<MvcOptions>(configure);
        self.add_controllers()
    }
}

/// `IMvcBuilder`, from
/// [`add_controllers`](MvcServiceCollectionExtensions::add_controllers).
#[derive(Debug)]
pub struct IMvcBuilder<'a> {
    /// `Services`
    pub services: &'a mut ServiceCollection,
}

impl IMvcBuilder<'_> {
    /// `ConfigureApiBehaviorOptions(options => ...)`
    ///
    /// ```
    /// use rustnet_aspnetcore_http::Results;
    /// use rustnet_aspnetcore_mvc::MvcServiceCollectionExtensions;
    /// use rustnet_extensions_dependency_injection_abstractions::ServiceCollection;
    /// use std::sync::Arc;
    ///
    /// let mut services = ServiceCollection::new();
    /// services.add_controllers().configure_api_behavior_options(|options| {
    ///     options.invalid_model_state_response_factory =
    ///         Some(Arc::new(|_context, problem| Results::unprocessable_entity_with(problem.errors)));
    /// });
    /// ```
    pub fn configure_api_behavior_options<F>(self, configure: F) -> Self
    where
        F: Fn(&mut ApiBehaviorOptions) + Send + Sync + 'static,
    {
        self.services.configure::<ApiBehaviorOptions>(configure);
        self
    }
}
