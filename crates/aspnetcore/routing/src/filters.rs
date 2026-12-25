//! Endpoint filters.

use crate::{IEndpointConventionBuilder, IRouteHandler};
use rustnet_aspnetcore_http::{HttpContext, HttpResult, IResult, RequestDelegate, Results, StatusCodes};
use rustnet_extensions_dependency_injection_abstractions::{IServiceProvider, Injectable};
use rustnet_system::{Exception, Result};
use std::any::{Any, TypeId};
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

/// The `ValueTask<object?>` an [`EndpointFilterDelegate`] returns.
pub type EndpointFilterTask = Pin<Box<dyn Future<Output = Result<HttpResult>> + Send>>;

/// `IEndpointFilter`: runs around the handler of an endpoint, after its
/// parameters have bound. It sees and may change them and the result, or
/// answers without the handler.
///
/// This is a filter written as a class, with its dependencies injected. A
/// closure needs only
/// [`add_endpoint_filter`](EndpointFilterExtensions::add_endpoint_filter).
///
/// ```
/// use rustnet_aspnetcore_http::HttpResult;
/// use rustnet_aspnetcore_routing::*;
/// use rustnet_extensions_dependency_injection_abstractions::Injectable;
/// use rustnet_extensions_logging_abstractions::{Logger, log_information};
/// use std::sync::Arc;
///
/// #[derive(Injectable)]
/// struct TimingFilter {
///     logger: Logger<TimingFilter>,
/// }
///
/// impl IEndpointFilter for TimingFilter {
///     async fn invoke_async(
///         self: Arc<Self>,
///         context: EndpointFilterInvocationContext,
///         next: EndpointFilterDelegate,
///     ) -> rustnet_system::Result<HttpResult> {
///         let started = std::time::Instant::now();
///         let result = next.invoke(context).await;
///         log_information!(self.logger, "Took {Elapsed} ms", started.elapsed().as_millis() as u64);
///         result
///     }
/// }
///
/// fn configure(app: &impl IEndpointRouteBuilder) {
///     app.map_get("/", || "Hello World!").add_endpoint_filter_type::<TimingFilter>();
/// }
/// ```
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not an endpoint filter",
    label = "not an endpoint filter",
    note = "implement `IEndpointFilter`, or use `add_endpoint_filter(|context, next| async move {{ ... }})`"
)]
pub trait IEndpointFilter: Send + Sync + 'static {
    /// `InvokeAsync(context, next)`: call `next.invoke(context)` for the
    /// result of the handler and the filters after this one, or don't, to
    /// answer in their place.
    fn invoke_async(
        self: Arc<Self>,
        context: EndpointFilterInvocationContext,
        next: EndpointFilterDelegate,
    ) -> impl Future<Output = Result<HttpResult>> + Send + 'static;
}

/// `EndpointFilterDelegate`: the rest of an endpoint's filters, then its
/// handler. Cheap to clone.
#[derive(Clone)]
pub struct EndpointFilterDelegate(Arc<dyn Fn(EndpointFilterInvocationContext) -> EndpointFilterTask + Send + Sync>);

impl EndpointFilterDelegate {
    /// Wraps an async function.
    pub fn new<F, Fut>(function: F) -> Self
    where
        F: Fn(EndpointFilterInvocationContext) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<HttpResult>> + Send + 'static,
    {
        Self(Arc::new(move |context| Box::pin(function(context))))
    }

    /// `next(context)`
    pub fn invoke(&self, context: EndpointFilterInvocationContext) -> EndpointFilterTask {
        (self.0)(context)
    }
}

impl fmt::Debug for EndpointFilterDelegate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("EndpointFilterDelegate")
    }
}

/// `EndpointFilterInvocationContext`: the request and what the parameters
/// of the handler have bound to.
#[derive(Debug)]
#[non_exhaustive]
pub struct EndpointFilterInvocationContext {
    /// `HttpContext`
    pub http_context: HttpContext,
    /// `Arguments`
    pub arguments: EndpointArguments,
    /// The status code before any filter ran.
    status_code: u16,
}

impl EndpointFilterInvocationContext {
    #[doc(hidden)]
    pub fn new(http_context: HttpContext, arguments: EndpointArguments) -> Self {
        let status_code = http_context.response().status_code();
        Self { http_context, arguments, status_code }
    }

    /// A filter that sets an error status and still calls `next` doesn't run
    /// the handler. The page for an error starts with one, and does run.
    pub(crate) fn is_refused(&self) -> bool {
        let status_code = self.http_context.response().status_code();
        status_code >= StatusCodes::STATUS_400_BAD_REQUEST && status_code != self.status_code
    }

    /// `GetArgument<T>(index)`: the parameter at `index`. `T` is its whole
    /// type, such as `FromRoute<u32>`. Fails if it has another one.
    pub fn get_argument<T: 'static>(&self, index: usize) -> Result<&T> {
        self.arguments.get(index)
    }

    /// `Arguments[index] = value`: like [`get_argument`](Self::get_argument),
    /// to change it.
    pub fn get_argument_mut<T: 'static>(&mut self, index: usize) -> Result<&mut T> {
        self.arguments.get_mut(index)
    }
}

/// The arguments of a handler, in the order of its parameters.
#[derive(Default)]
pub struct EndpointArguments(Vec<Argument>);

struct Argument {
    value: Box<dyn Any + Send>,
    type_name: &'static str,
}

impl EndpointArguments {
    #[doc(hidden)]
    pub fn with_capacity(capacity: usize) -> Self {
        Self(Vec::with_capacity(capacity))
    }

    #[doc(hidden)]
    pub fn push<T: Send + 'static>(&mut self, value: T) {
        self.0.push(Argument { value: Box::new(value), type_name: std::any::type_name::<T>() });
    }

    #[doc(hidden)]
    pub fn into_values(self) -> ArgumentValues {
        ArgumentValues(self.0.into_iter())
    }

    /// `Count`
    pub fn count(&self) -> usize {
        self.0.len()
    }

    /// `(T)Arguments[index]`. Fails if there is no such argument, or if it
    /// has another type.
    pub fn get<T: 'static>(&self, index: usize) -> Result<&T> {
        let argument = self.0.get(index).ok_or_else(|| out_of_range(index, self.0.len()))?;
        argument.value.downcast_ref().ok_or_else(|| wrong_type::<T>(index, argument.type_name))
    }

    /// Like [`get`](Self::get), to change the argument.
    pub fn get_mut<T: 'static>(&mut self, index: usize) -> Result<&mut T> {
        let count = self.0.len();
        let argument = self.0.get_mut(index).ok_or_else(|| out_of_range(index, count))?;
        argument.value.downcast_mut().ok_or_else(|| wrong_type::<T>(index, argument.type_name))
    }

    /// `Arguments.OfType<T>()`
    pub fn of_type<T: 'static>(&self) -> impl Iterator<Item = &T> + '_ {
        self.0.iter().filter_map(|argument| argument.value.downcast_ref())
    }
}

impl fmt::Debug for EndpointArguments {
    /// Only the types: the values may be secrets.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.0.iter().map(|argument| argument.type_name)).finish()
    }
}

/// The arguments on their way to the handler.
#[doc(hidden)]
#[allow(missing_debug_implementations, missing_docs)]
pub struct ArgumentValues(std::vec::IntoIter<Argument>);

impl ArgumentValues {
    #[allow(clippy::should_implement_trait)]
    pub fn next<T: 'static>(&mut self) -> Result<T> {
        let argument = self.0.next().ok_or_else(|| out_of_range(0, 0))?;
        let type_name = argument.type_name;
        argument.value.downcast().map(|value| *value).map_err(|_| wrong_type::<T>(0, type_name))
    }
}

fn out_of_range(index: usize, count: usize) -> Exception {
    Exception::argument_out_of_range("index", format!("There is no argument {index}: the handler has {count}."))
}

fn wrong_type<T>(index: usize, actual: &str) -> Exception {
    Exception::invalid_cast(format!("Argument {index} is a `{actual}`, not a `{}`.", std::any::type_name::<T>()))
}

/// A parameter of a handler, as an [endpoint filter
/// factory](EndpointFilterExtensions::add_endpoint_filter_factory) sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct EndpointParameter {
    /// `ParameterInfo.ParameterType`
    pub type_id: TypeId,
    /// The type's name.
    pub type_name: &'static str,
}

impl EndpointParameter {
    #[doc(hidden)]
    pub fn of<T: 'static>() -> Self {
        Self { type_id: TypeId::of::<T>(), type_name: std::any::type_name::<T>() }
    }

    /// `ParameterType == typeof(T)`
    pub fn is<T: 'static>(&self) -> bool {
        self.type_id == TypeId::of::<T>()
    }
}

/// `EndpointFilterFactoryContext`: the endpoint a filter is made for.
#[non_exhaustive]
pub struct EndpointFilterFactoryContext<'a> {
    /// `MethodInfo.GetParameters()`: the parameters of the handler.
    pub parameters: &'a [EndpointParameter],
    /// `ApplicationServices`
    pub application_services: &'a dyn IServiceProvider,
}

impl fmt::Debug for EndpointFilterFactoryContext<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EndpointFilterFactoryContext").field("parameters", &self.parameters).finish_non_exhaustive()
    }
}

pub(crate) type EndpointFilterFactory =
    Arc<dyn Fn(&EndpointFilterFactoryContext<'_>, EndpointFilterDelegate) -> EndpointFilterDelegate + Send + Sync>;

/// `EndpointFilterExtensions`: adds filters to an endpoint, or to every
/// endpoint of a group. Those of the outermost group run first, and then in
/// the order they were added.
///
/// ```
/// use rustnet_aspnetcore_http::{Json, Results};
/// use rustnet_aspnetcore_routing::*;
///
/// #[derive(serde::Serialize, serde::Deserialize)]
/// struct Todo { title: String }
///
/// fn configure(app: &impl IEndpointRouteBuilder) {
///     let todos = app.map_group("/todos");
///     todos.add_endpoint_filter(|context, next| async move {
///         if context.http_context.request().headers().get("X-Api-Key").is_none() {
///             return Ok(Results::unauthorized());
///         }
///         next.invoke(context).await
///     });
///     todos.map_post("/", |FromBody(todo): FromBody<Todo>| Json(todo)).add_endpoint_filter(
///         |context, next| async move {
///             if context.get_argument::<FromBody<Todo>>(0)?.title.is_empty() {
///                 return Ok(Results::validation_problem([("title", ["The title is required."])]));
///             }
///             next.invoke(context).await
///         },
///     );
/// }
/// ```
///
/// To refuse a request, return a result, as above. A filter that only sets an
/// error status and calls `next` stops the handler of a minimal API, but not
/// the action of a controller, as in .NET.
///
/// Filters on controllers run right around the action, inside its action
/// filters.
pub trait EndpointFilterExtensions: IEndpointConventionBuilder {
    /// `AddEndpointFilter(async (context, next) => ...)`: call
    /// `next.invoke(context)` for the result of the handler, or don't, to
    /// answer in its place.
    fn add_endpoint_filter<F, Fut>(&self, filter: F) -> &Self
    where
        F: Fn(EndpointFilterInvocationContext, EndpointFilterDelegate) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<HttpResult>> + Send + 'static,
    {
        let filter = Arc::new(filter);
        self.add_endpoint_filter_factory(move |_, next| {
            let filter = filter.clone();
            EndpointFilterDelegate::new(move |context| filter(context, next.clone()))
        })
    }

    /// `AddEndpointFilter(filter)`: one instance, for every request.
    fn add_endpoint_filter_instance<F: IEndpointFilter>(&self, filter: F) -> &Self {
        let filter = Arc::new(filter);
        self.add_endpoint_filter(move |context, next| filter.clone().invoke_async(context, next))
    }

    /// `AddEndpointFilter<TFilterType>()`: creates the filter for each
    /// request, with the request's services.
    fn add_endpoint_filter_type<F: IEndpointFilter + Injectable>(&self) -> &Self {
        self.add_endpoint_filter_factory(|_, next| {
            EndpointFilterDelegate::new(move |context: EndpointFilterInvocationContext| {
                let next = next.clone();
                async move {
                    let filter = Arc::new(F::create(context.http_context.request_services())?);
                    filter.invoke_async(context, next).await
                }
            })
        })
    }

    /// `AddEndpointFilterFactory(filterFactory)`: makes the filter for each
    /// endpoint when the application starts, so that it can look at the
    /// handler's parameters only once. Return `next` to add none.
    ///
    /// ```
    /// use rustnet_aspnetcore_http::Results;
    /// use rustnet_aspnetcore_routing::*;
    ///
    /// fn configure(app: &impl IEndpointRouteBuilder) {
    ///     app.map_group("/orders").add_endpoint_filter_factory(|factory, next| {
    ///         let Some(index) = factory.parameters.iter().position(|parameter| parameter.is::<FromRoute<u32>>()) else {
    ///             return next;
    ///         };
    ///         EndpointFilterDelegate::new(move |context| {
    ///             let next = next.clone();
    ///             async move {
    ///                 match context.get_argument::<FromRoute<u32>>(index)?.0 {
    ///                     0 => Ok(Results::bad_request()),
    ///                     _ => next.invoke(context).await,
    ///                 }
    ///             }
    ///         })
    ///     });
    /// }
    /// ```
    fn add_endpoint_filter_factory<F>(&self, factory: F) -> &Self
    where
        F: Fn(&EndpointFilterFactoryContext<'_>, EndpointFilterDelegate) -> EndpointFilterDelegate
            + Send
            + Sync
            + 'static,
    {
        self.conventions().add_filter(Arc::new(factory));
        self
    }
}

impl<T: IEndpointConventionBuilder + ?Sized> EndpointFilterExtensions for T {}

/// What an endpoint is built with, when the application starts.
#[doc(hidden)]
#[allow(missing_debug_implementations, missing_docs)]
pub struct EndpointBuild<'a> {
    pub services: &'a dyn IServiceProvider,
    pub(crate) filters: Vec<EndpointFilterFactory>,
}

impl EndpointBuild<'_> {
    pub fn has_filters(&self) -> bool {
        !self.filters.is_empty()
    }

    /// The filters, and then `handler`.
    pub fn filter(&self, parameters: &[EndpointParameter], handler: EndpointFilterDelegate) -> EndpointFilterDelegate {
        let context = EndpointFilterFactoryContext { parameters, application_services: self.services };
        self.filters.iter().rev().fold(handler, |next, factory| factory(&context, next))
    }

    pub(crate) fn request_delegate(&self, delegate: &RequestDelegate) -> RequestDelegate {
        if !self.has_filters() {
            return delegate.clone();
        }
        let delegate = delegate.clone();
        let handler = EndpointFilterDelegate::new(move |context| {
            let delegate = delegate.clone();
            async move {
                if !context.is_refused() {
                    delegate.invoke(context.http_context).await?;
                }
                Ok(Results::empty())
            }
        });
        let filters = self.filter(&[EndpointParameter::of::<HttpContext>()], handler);
        RequestDelegate::new(move |context| {
            let mut arguments = EndpointArguments::with_capacity(1);
            arguments.push(context.clone());
            run(filters.clone(), context, arguments)
        })
    }
}

/// Runs the filters and sends their result.
pub(crate) async fn run(
    filters: EndpointFilterDelegate,
    context: HttpContext,
    arguments: EndpointArguments,
) -> Result<()> {
    let result = filters.invoke(EndpointFilterInvocationContext::new(context.clone(), arguments)).await?;
    result.execute_async(context).await
}

/// Makes the delegate of an endpoint when the application starts.
#[doc(hidden)]
pub type RequestDelegateFactory = Arc<dyn Fn(&EndpointBuild<'_>) -> Result<RequestDelegate> + Send + Sync>;

pub(crate) fn handler_factory<M, H: IRouteHandler<M>>(handler: H) -> RequestDelegateFactory {
    let handler = Arc::new(handler);
    Arc::new(move |build| Ok(handler.clone().create_request_delegate(build)))
}
