//! `UseRouting` and `UseEndpoints`.

use crate::matcher::{Match, Matcher};
use crate::{EndpointDataSource, RouteOptions};
use rustnet_aspnetcore_http::{
    AuthorizationInvoked, CorsInvoked, Endpoint, EndpointMetadataCollection, HttpContext, HttpRequest,
    IApplicationBuilder, Method, RequestDelegate, StatusCodes,
};
use rustnet_extensions_dependency_injection_abstractions::{IServiceProvider, ServiceProviderExt};
use rustnet_extensions_logging_abstractions::{ILogger, ILoggerFactory, NullLogger, log_debug, log_information};
use rustnet_extensions_options::IOptions;
use rustnet_system::{Exception, Result};
use std::sync::Arc;

fn logger(services: &dyn IServiceProvider, category: &str) -> Result<Arc<dyn ILogger>> {
    Ok(match services.get_service::<dyn ILoggerFactory>()? {
        Some(loggers) => loggers.create_logger(category),
        None => NullLogger::instance(),
    })
}

/// `EndpointRoutingApplicationBuilderExtensions`
pub trait EndpointRoutingApplicationBuilderExtensions: IApplicationBuilder {
    /// `UseRouting()`: selects the endpoint for each request, so that later
    /// middleware can see it (`context.get_endpoint()`) before
    /// [`use_endpoints`](Self::use_endpoints) runs it.
    ///
    /// `WebApplication` adds both by itself, routing first and endpoints
    /// last. Call this to choose where routing happens, for example after
    /// middleware that rewrites the path.
    fn use_routing(&self) -> &Self {
        let builder = self.application_builder();
        let source = builder.property::<EndpointDataSource>();
        builder.set_property(Arc::new(RoutingAdded));
        builder.add(Box::new(move |next, services| {
            let source = source.ok_or_else(|| {
                Exception::invalid_operation("use_routing() needs an application that maps endpoints.")
            })?;
            let options = match services.get_service::<dyn IOptions<RouteOptions>>()? {
                Some(options) => options.value()?,
                None => Arc::default(),
            };
            let matcher = Arc::new(source.matcher(&options, services)?);
            let logger = logger(services, "Microsoft.AspNetCore.Routing.EndpointRoutingMiddleware")?;
            Ok(RequestDelegate::from_boxed(move |context| match select(&matcher, &*logger, &context) {
                Ok(()) => next.invoke(context),
                Err(error) => Box::pin(std::future::ready(Err(error))),
            }))
        }));
        self
    }

    /// `UseEndpoints(...)`: runs the endpoint that
    /// [`use_routing`](Self::use_routing) selected, or the rest of the
    /// pipeline if there is none.
    fn use_endpoints(&self) -> &Self {
        self.application_builder().add(Box::new(|next, services| {
            let logger = logger(services, "Microsoft.AspNetCore.Routing.EndpointMiddleware")?;
            Ok(RequestDelegate::from_boxed(move |context| {
                let Some(endpoint) = context.get_endpoint() else { return next.invoke(context) };
                let Some(delegate) = endpoint.request_delegate().cloned() else { return next.invoke(context) };
                if let Err(error) =
                    check_authorization(&context, &endpoint).and_then(|()| check_cors(&context, &endpoint))
                {
                    return Box::pin(std::future::ready(Err(error)));
                }
                let logger = logger.clone();
                if !logger.is_enabled(rustnet_extensions_logging_abstractions::LogLevel::Information) {
                    return delegate.invoke(context);
                }
                Box::pin(async move {
                    log_information!(
                        logger,
                        event_id = 0,
                        "Executing endpoint '{EndpointName}'",
                        endpoint.display_name()
                    );
                    let result = delegate.invoke(context).await;
                    log_information!(
                        logger,
                        event_id = 1,
                        "Executed endpoint '{EndpointName}'",
                        endpoint.display_name()
                    );
                    result
                })
            }))
        }));
        self
    }
}

impl<T: IApplicationBuilder + ?Sized> EndpointRoutingApplicationBuilderExtensions for T {}

/// The builder property that says `use_routing` was called.
#[doc(hidden)]
#[derive(Debug)]
pub struct RoutingAdded;

/// Never runs an endpoint that requires authorization unless the middleware
/// that checks it has seen this very endpoint.
fn check_authorization(context: &HttpContext, endpoint: &Arc<Endpoint>) -> Result<()> {
    if !endpoint.metadata().requires_authorization()
        || context.features().get::<AuthorizationInvoked>().is_some_and(|invoked| Arc::ptr_eq(&invoked.0, endpoint))
    {
        return Ok(());
    }
    Err(Exception::invalid_operation(format!(
        "Endpoint {endpoint} contains authorization metadata, but a middleware was not found that supports \
         authorization. Register the services with 'services.add_authorization()'. If the application calls \
         'use_routing()', call 'use_authorization()' after it."
    )))
}

/// Never runs an endpoint with CORS metadata unless CORS middleware has run:
/// other origins would be refused, and preflight requests, which routing
/// takes to the endpoint, would run it.
fn check_cors(context: &HttpContext, endpoint: &Endpoint) -> Result<()> {
    if endpoint.metadata().cors().is_none() || context.features().get::<CorsInvoked>().is_some() {
        return Ok(());
    }
    Err(Exception::invalid_operation(format!(
        "Endpoint {endpoint} contains CORS metadata, but a middleware was not found that supports CORS. Register the \
         services with 'services.add_cors()' and call 'use_cors()'. If the application calls 'use_routing()', call \
         'use_cors()' after it."
    )))
}

/// The method a CORS preflight request asks for.
fn preflight_method(request: &HttpRequest, method: &Method) -> Option<String> {
    if *method != Method::OPTIONS || !request.headers().contains_key("Origin") {
        return None;
    }
    request.headers().get("Access-Control-Request-Method").filter(|method| !method.is_empty())
}

/// Sets the request's endpoint and route values.
fn select(matcher: &Matcher, logger: &dyn ILogger, context: &HttpContext) -> Result<()> {
    if context.get_endpoint().is_some() {
        return Ok(()); // chosen by earlier middleware
    }
    let request = context.request();
    let (path, method) = (request.path(), request.method());
    match matcher.find(&path, method.as_str(), || preflight_method(&request, &method))? {
        Match::Endpoint(endpoint, values) => {
            log_debug!(logger, event_id = 1, "Request matched endpoint '{EndpointName}'", endpoint.display_name());
            context.set_endpoint(Some(endpoint.clone()));
            request.set_route_values(values);
        }
        Match::MethodNotAllowed { allow } => context.set_endpoint(Some(method_not_allowed(allow))),
        Match::None => log_debug!(logger, event_id = 2, "Request did not match any endpoints"),
    }
    Ok(())
}

/// `HttpMethodMatcherPolicy.CreateRejectionEndpoint`
fn method_not_allowed(allow: String) -> Arc<Endpoint> {
    let delegate = RequestDelegate::new(move |context: HttpContext| {
        let allow = allow.clone();
        async move {
            let response = context.response();
            response.set_status_code(StatusCodes::STATUS_405_METHOD_NOT_ALLOWED)?;
            // Prevent a middleware's own Allow header from being duplicated.
            response.headers().set("Allow", &allow)
        }
    });
    Arc::new(Endpoint::new(Some(delegate), EndpointMetadataCollection::new(), "405 HTTP Method Not Supported"))
}
