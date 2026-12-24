//! Controllers, and how an application finds and maps them.

use crate::action::{ActionArguments, ActionDescriptor};
use rustnet_aspnetcore_http::RequestDelegate;
use rustnet_aspnetcore_routing::{
    EndpointConventionBuilderExtensions, IEndpointRouteBuilder, RouteGroupBuilder, RouteHandlerBuilder,
};
use rustnet_extensions_dependency_injection_abstractions::Injectable;
use rustnet_system::Result;
use std::future::Future;
use std::sync::Arc;

/// A controller, implemented by [`#[api_controller]`](crate::api_controller).
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a controller",
    label = "not a controller",
    note = "put `#[api_controller]` on its `impl` block"
)]
pub trait IController: Injectable {
    /// `ControllerName`: the type's name without `Controller`.
    const CONTROLLER_NAME: &'static str;

    /// Maps an endpoint for every route of every action.
    #[doc(hidden)]
    fn map_actions(routes: &ControllerRoutes<'_>);
}

/// Where a controller maps its actions.
#[doc(hidden)]
#[derive(Debug)]
pub struct ControllerRoutes<'a>(&'a RouteGroupBuilder);

/// One route of an action.
#[doc(hidden)]
#[derive(Debug)]
pub struct ActionRoute {
    pub template: &'static str,
    /// `None` stands for every method.
    pub methods: Option<&'static [&'static str]>,
    pub name: Option<&'static str>,
    pub order: Option<i32>,
}

impl ControllerRoutes<'_> {
    /// Maps `action` with each of `routes`. `configure` adds the metadata.
    pub fn map_action<F, Fut>(
        &self,
        action: ActionDescriptor,
        routes: &[ActionRoute],
        configure: impl Fn(&RouteHandlerBuilder),
        run: F,
    ) where
        F: Fn(ActionArguments) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        let action = Arc::new(action);
        let delegate = action.check().map(|()| {
            let action = action.clone();
            RequestDelegate::new(move |context| run(ActionArguments::new(context, action.clone())))
        });
        for route in routes {
            let methods = route.methods.map(|methods| methods.iter().map(|&method| method.to_owned()).collect());
            let endpoint =
                self.0.routes().add_delegate(route.template, methods, route.order.unwrap_or(0), delegate.clone());
            endpoint.with_display_name(action.display_name());
            endpoint.with_metadata(action.clone());
            configure(&endpoint);
            if let Some(name) = route.name {
                endpoint.with_name(name);
            }
        }
    }
}

/// A controller that `map_controllers` finds.
#[doc(hidden)]
#[derive(Debug)]
pub struct ControllerRegistration {
    type_name: fn() -> &'static str,
    map: fn(&ControllerRoutes<'_>),
}

inventory::collect!(ControllerRegistration);

impl ControllerRegistration {
    pub const fn of<C: IController>() -> Self {
        Self { type_name: std::any::type_name::<C>, map: C::map_actions }
    }
}

/// `ControllerEndpointRouteBuilderExtensions`
pub trait ControllerEndpointRouteBuilderExtensions: IEndpointRouteBuilder {
    /// `MapControllers()`: maps the actions of every controller in the
    /// program and the libraries it uses. Conventions set on the result apply
    /// to all of them.
    ///
    /// A library whose items the program never mentions isn't linked, and its
    /// controllers aren't found; `use the_library as _;` is enough. A generic
    /// controller needs [`map_controller`](Self::map_controller).
    fn map_controllers(&self) -> ControllerActionEndpointConventionBuilder {
        let group = self.map_group("");
        let mut controllers: Vec<_> = inventory::iter::<ControllerRegistration>.into_iter().collect();
        // The linker decides on their order.
        controllers.sort_by_key(|controller| (controller.type_name)());
        for controller in controllers {
            (controller.map)(&ControllerRoutes(&group));
        }
        group
    }

    /// Maps the actions of one controller, instead of all of them with
    /// [`map_controllers`](Self::map_controllers).
    fn map_controller<C: IController>(&self) -> ControllerActionEndpointConventionBuilder {
        let group = self.map_group("");
        C::map_actions(&ControllerRoutes(&group));
        group
    }
}

impl<T: IEndpointRouteBuilder + ?Sized> ControllerEndpointRouteBuilderExtensions for T {}

/// `ControllerActionEndpointConventionBuilder`: customizes the endpoints of
/// controllers.
pub type ControllerActionEndpointConventionBuilder = RouteGroupBuilder;
