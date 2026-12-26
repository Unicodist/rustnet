//! Controllers, and how an application finds and maps them.

use crate::action::{ActionDescriptor, ActionParameters, ActionRequest, Bound};
use crate::filters::Filter;
use crate::invoker;
use rustnet_aspnetcore_http::{HttpContext, HttpResult};
use rustnet_aspnetcore_routing::{
    EndpointConventionBuilderExtensions, IEndpointRouteBuilder, RequestDelegateFactory, RouteGroupBuilder,
    RouteHandlerBuilder,
};
use rustnet_extensions_dependency_injection_abstractions::Injectable;
use rustnet_system::{Exception, Result};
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
    /// The controller's `filters` come before the action's.
    pub fn map_action<A, Bind, BindFuture, Run, RunFuture>(
        &self,
        action: ActionDescriptor,
        routes: &[ActionRoute],
        filters: Vec<Filter>,
        configure: impl Fn(&RouteHandlerBuilder),
        bind: Bind,
        run: Run,
    ) where
        A: ActionParameters,
        Bind: Fn(ActionRequest) -> BindFuture + Send + Sync + 'static,
        BindFuture: Future<Output = Result<Bound<A>>> + Send + 'static,
        Run: Fn(HttpContext, A) -> RunFuture + Send + Sync + 'static,
        RunFuture: Future<Output = Result<HttpResult>> + Send + 'static,
    {
        let action = Arc::new(action);
        let delegate = action.check().map(|()| -> RequestDelegateFactory {
            let (action, bind, run) = (action.clone(), Arc::new(bind), Arc::new(run));
            Arc::new(move |build| invoker::request_delegate(build, action.clone(), &filters, bind.clone(), run.clone()))
        });
        for route in routes {
            let methods = route.methods.map(|methods| methods.iter().map(|&method| method.to_owned()).collect());
            let endpoint = self.0.routes().add_delegate_factory(
                route.template,
                methods,
                route.order.unwrap_or(0),
                delegate.clone(),
            );
            endpoint.with_display_name(action.display_name());
            endpoint.with_metadata(action.clone());
            // Controllers are for programs, which can't use a login page.
            endpoint.disable_cookie_redirect();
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

fn map(group: &RouteGroupBuilder, type_name: &str, map_actions: fn(&ControllerRoutes<'_>)) {
    if group.routes().add_controller(type_name) {
        return map_actions(&ControllerRoutes(group));
    }
    // Two endpoints for each route could answer no request at all.
    let error = Exception::invalid_operation(format!(
        "The controller '{type_name}' is mapped twice. Call map_controllers() once, or map_controller() for each \
         controller, but not both."
    ));
    group.routes().add_delegate("", None, 0, Err(error));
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
            map(&group, (controller.type_name)(), controller.map);
        }
        group
    }

    /// Maps the actions of one controller: a generic one, or, instead of
    /// calling [`map_controllers`](Self::map_controllers), any other. A
    /// controller can be mapped once under each prefix.
    fn map_controller<C: IController>(&self) -> ControllerActionEndpointConventionBuilder {
        let group = self.map_group("");
        map(&group, std::any::type_name::<C>(), C::map_actions);
        group
    }
}

impl<T: IEndpointRouteBuilder + ?Sized> ControllerEndpointRouteBuilderExtensions for T {}

/// `ControllerActionEndpointConventionBuilder`: customizes the endpoints of
/// controllers.
pub type ControllerActionEndpointConventionBuilder = RouteGroupBuilder;
