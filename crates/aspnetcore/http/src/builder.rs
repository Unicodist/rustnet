//! The middleware pipeline: `RequestDelegate`, `IApplicationBuilder` and
//! `IMiddleware`.

use crate::application::CatchUnwind;
use crate::{HttpContext, HttpRequest, PathString, StatusCodes};
use parking_lot::Mutex;
use rustnet_extensions_dependency_injection_abstractions::{
    ActivatorUtilities, IServiceProvider, Injectable, ServiceProviderExt,
};
use rustnet_system::{Exception, Result};
use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

/// The `Task` a [`RequestDelegate`] returns.
pub type HttpTask = Pin<Box<dyn Future<Output = Result<()>> + Send>>;

/// `RequestDelegate`: a function that processes a request. Cheap to clone.
#[derive(Clone)]
pub struct RequestDelegate(Arc<dyn Fn(HttpContext) -> HttpTask + Send + Sync>);

impl RequestDelegate {
    /// Wraps an async function: `RequestDelegate app = async context => ...`.
    pub fn new<F, Fut>(function: F) -> Self
    where
        F: Fn(HttpContext) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        Self(Arc::new(move |context| Box::pin(function(context))))
    }

    /// Wraps a function that boxes its own future.
    pub fn from_boxed(function: impl Fn(HttpContext) -> HttpTask + Send + Sync + 'static) -> Self {
        Self(Arc::new(function))
    }

    /// `requestDelegate(context)`
    pub fn invoke(&self, context: HttpContext) -> HttpTask {
        (self.0)(context)
    }

    /// Like [`invoke`](Self::invoke), but a panic becomes an exception: for
    /// middleware that handles the failures of what follows it.
    pub fn invoke_catching_panics(&self, context: HttpContext) -> impl Future<Output = Result<()>> + Send + 'static {
        CatchUnwind::new(self.clone(), context)
    }
}

impl fmt::Debug for RequestDelegate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RequestDelegate")
    }
}

/// `IMiddleware`: middleware written as a class, with its dependencies
/// injected.
///
/// ```
/// use rustnet_aspnetcore_http::*;
/// use rustnet_extensions_dependency_injection_abstractions::Injectable;
/// use rustnet_extensions_logging_abstractions::{Logger, log_information};
/// use std::sync::Arc;
///
/// #[derive(Injectable)]
/// struct RequestTiming {
///     logger: Logger<RequestTiming>,
/// }
///
/// impl IMiddleware for RequestTiming {
///     async fn invoke_async(self: Arc<Self>, context: HttpContext, next: RequestDelegate) -> rustnet_system::Result<()> {
///         let started = std::time::Instant::now();
///         let result = next.invoke(context).await;
///         log_information!(self.logger, "Took {Elapsed} ms", started.elapsed().as_millis() as u64);
///         result
///     }
/// }
///
/// fn configure(app: &impl IApplicationBuilder) {
///     app.use_middleware::<RequestTiming>();
/// }
/// ```
pub trait IMiddleware: Send + Sync + 'static {
    /// `InvokeAsync(context, next)`
    fn invoke_async(
        self: Arc<Self>,
        context: HttpContext,
        next: RequestDelegate,
    ) -> impl Future<Output = Result<()>> + Send + 'static;
}

/// One step of the pipeline: makes a delegate that wraps the next one. Runs
/// once, when the application starts, with the application's services.
pub type MiddlewareFactory = Box<dyn FnOnce(RequestDelegate, &dyn IServiceProvider) -> Result<RequestDelegate> + Send>;

/// `ApplicationBuilder`: collects middleware and builds the pipeline.
#[derive(Default)]
pub struct ApplicationBuilder {
    components: Mutex<Vec<MiddlewareFactory>>,
    properties: Mutex<HashMap<TypeId, Arc<dyn Any + Send + Sync>>>,
}

impl ApplicationBuilder {
    /// `new ApplicationBuilder(services)`
    pub fn new() -> Self {
        Self::default()
    }

    /// `New()`: an empty builder that starts with this one's properties, for
    /// a branch of the pipeline.
    pub fn branch(&self) -> Self {
        Self { components: Mutex::default(), properties: Mutex::new(self.properties.lock().clone()) }
    }

    /// `Use(Func<RequestDelegate, RequestDelegate>)`
    pub fn add(&self, middleware: MiddlewareFactory) {
        self.components.lock().push(middleware);
    }

    /// How many components were added.
    pub fn count(&self) -> usize {
        self.components.lock().len()
    }

    /// `Properties[key]`, keyed by type.
    pub fn property<T: Send + Sync + 'static>(&self) -> Option<Arc<T>> {
        self.properties.lock().get(&TypeId::of::<T>()).cloned()?.downcast().ok()
    }

    /// `Properties[key] = value`
    pub fn set_property<T: Send + Sync + 'static>(&self, value: Arc<T>) {
        self.properties.lock().insert(TypeId::of::<T>(), value);
    }

    /// `Build()`: the pipeline, ending in a 404 response. It takes the
    /// components, so it works once.
    pub fn build(&self, services: &dyn IServiceProvider) -> Result<RequestDelegate> {
        self.build_with(services, RequestDelegate::new(not_found))
    }

    /// Builds the pipeline with `last` at its end.
    pub fn build_with(&self, services: &dyn IServiceProvider, last: RequestDelegate) -> Result<RequestDelegate> {
        let components = std::mem::take(&mut *self.components.lock());
        components.into_iter().rev().try_fold(last, |next, component| component(next, services))
    }
}

impl fmt::Debug for ApplicationBuilder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ApplicationBuilder").field("components", &self.count()).finish()
    }
}

/// The end of the pipeline: nothing handled the request.
async fn not_found(context: HttpContext) -> Result<()> {
    if let Some(endpoint) = context.get_endpoint().filter(|endpoint| endpoint.request_delegate().is_some()) {
        return Err(Exception::invalid_operation(format!(
            "The request reached the end of the pipeline without executing the endpoint: '{endpoint}'. Please register \
             the EndpointMiddleware using 'use_endpoints()' if using routing."
        )));
    }
    let response = context.response();
    if !response.has_started() {
        response.set_status_code(StatusCodes::STATUS_404_NOT_FOUND)?;
    }
    Ok(())
}

/// `IApplicationBuilder`: configures an application's request pipeline.
/// Middleware runs in the order it is added.
///
/// ```
/// use rustnet_aspnetcore_http::*;
///
/// fn configure(app: &impl IApplicationBuilder) {
///     app.use_(|context, next| async move {
///         // before the rest of the pipeline
///         next.invoke(context.clone()).await?;
///         // after it
///         Ok(())
///     });
///     app.map_branch("/ping", |ping| {
///         ping.run_terminal(|context| async move { context.response().write_async("pong").await });
///     });
/// }
/// # configure(&ApplicationBuilder::new());
/// ```
pub trait IApplicationBuilder {
    /// The builder that holds this application's middleware.
    fn application_builder(&self) -> &ApplicationBuilder;

    /// `Use(async (context, next) => ...)`: call `next.invoke(context)` to
    /// run the rest of the pipeline, or don't to end the request here.
    fn use_<F, Fut>(&self, middleware: F) -> &Self
    where
        F: Fn(HttpContext, RequestDelegate) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        self.application_builder()
            .add(Box::new(move |next, _| Ok(RequestDelegate::new(move |context| middleware(context, next.clone())))));
        self
    }

    /// `UseMiddleware<T>()` for conventional middleware: one instance,
    /// created with its dependencies when the application starts. Resolve
    /// scoped services from `context.request_services()`.
    fn use_middleware<T: IMiddleware + Injectable>(&self) -> &Self {
        self.application_builder().add(Box::new(|next, services| {
            let middleware = Arc::new(ActivatorUtilities::create_instance::<T>(services)?);
            Ok(RequestDelegate::new(move |context| middleware.clone().invoke_async(context, next.clone())))
        }));
        self
    }

    /// `UseMiddleware<T>()` for factory-activated middleware: `T` is
    /// registered as a service and resolved for each request, so it can be
    /// scoped.
    fn use_middleware_from_services<T: IMiddleware>(&self) -> &Self {
        self.application_builder().add(Box::new(|next, _| {
            Ok(RequestDelegate::new(move |context: HttpContext| {
                let next = next.clone();
                async move {
                    let middleware = context.request_services().get_required_service::<T>()?;
                    middleware.invoke_async(context, next).await
                }
            }))
        }));
        self
    }

    /// `app.Run(async context => ...)`: middleware that ends the pipeline.
    fn run_terminal<F, Fut>(&self, handler: F) -> &Self
    where
        F: Fn(HttpContext) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        self.application_builder().add(Box::new(move |_, _| Ok(RequestDelegate::new(handler))));
        self
    }

    /// `app.Map(path, branch => ...)`: requests under `path` go to their
    /// own pipeline, with `path` moved from `Path` to `PathBase`.
    fn map_branch(&self, path: &str, configure: impl FnOnce(&ApplicationBuilder)) -> &Self {
        let path = PathString::new(path.trim_end_matches('/'));
        let branch = self.application_builder().branch();
        configure(&branch);
        self.application_builder().add(Box::new(move |next, services| {
            let branch = branch.build(services)?;
            Ok(RequestDelegate::new(move |context| {
                under_path_base(context, path.clone(), branch.clone(), next.clone())
            }))
        }));
        self
    }

    /// `MapWhen(predicate, branch => ...)`: requests that satisfy
    /// `predicate` go to their own pipeline and don't come back.
    fn map_when<P>(&self, predicate: P, configure: impl FnOnce(&ApplicationBuilder)) -> &Self
    where
        P: Fn(&HttpContext) -> bool + Send + Sync + 'static,
    {
        let branch = self.application_builder().branch();
        configure(&branch);
        self.application_builder().add(Box::new(move |next, services| {
            let branch = branch.build(services)?;
            Ok(choose(predicate, branch, next))
        }));
        self
    }

    /// `UseWhen(predicate, branch => ...)`: requests that satisfy
    /// `predicate` also run the branch's middleware, then rejoin.
    fn use_when<P>(&self, predicate: P, configure: impl FnOnce(&ApplicationBuilder)) -> &Self
    where
        P: Fn(&HttpContext) -> bool + Send + Sync + 'static,
    {
        let branch = self.application_builder().branch();
        configure(&branch);
        self.application_builder().add(Box::new(move |next, services| {
            let branch = branch.build_with(services, next.clone())?;
            Ok(choose(predicate, branch, next))
        }));
        self
    }

    /// `UsePathBase(pathBase)`: moves `path_base` from `Path` to `PathBase`
    /// for requests that start with it, and passes on the others unchanged.
    fn use_path_base(&self, path_base: &str) -> &Self {
        let path = PathString::new(path_base.trim_end_matches('/'));
        self.application_builder().add(Box::new(move |next, _| {
            if !path.has_value() {
                return Ok(next);
            }
            Ok(RequestDelegate::new(move |context| under_path_base(context, path.clone(), next.clone(), next.clone())))
        }));
        self
    }
}

impl IApplicationBuilder for ApplicationBuilder {
    fn application_builder(&self) -> &ApplicationBuilder {
        self
    }
}

fn choose<P>(predicate: P, yes: RequestDelegate, no: RequestDelegate) -> RequestDelegate
where
    P: Fn(&HttpContext) -> bool + Send + Sync + 'static,
{
    RequestDelegate::from_boxed(
        move |context| if predicate(&context) { yes.invoke(context) } else { no.invoke(context) },
    )
}

/// Runs `inside` with `prefix` moved to `PathBase` if the path starts with
/// it, else `outside`. Puts the path back afterwards.
async fn under_path_base(
    context: HttpContext,
    prefix: PathString,
    inside: RequestDelegate,
    outside: RequestDelegate,
) -> Result<()> {
    let request = context.request();
    let (path, path_base) = (request.path(), request.path_base());
    let Some((matched, rest)) = path.split_segments(&prefix) else { return outside.invoke(context).await };
    request.set_path_base(path_base.add(matched));
    request.set_path(rest);
    // Also after a panic, which earlier middleware may handle.
    let _restore = RestorePath(&request, &path_base, &path);
    inside.invoke(context).await
}

/// Puts the request's path back when dropped.
struct RestorePath<'a>(&'a HttpRequest, &'a PathString, &'a PathString);

impl Drop for RestorePath<'_> {
    fn drop(&mut self) {
        self.0.set_path_base(self.1.clone());
        self.0.set_path(self.2.clone());
    }
}
