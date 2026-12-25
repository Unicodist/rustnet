//! `Microsoft.AspNetCore.Mvc.Filters`: the filters, what they see, and
//! where they are registered.

use crate::ActionDescriptor;
use crate::invoker::{ActionStage, ResultStage};
use rustnet_aspnetcore_http::{HttpContext, HttpResult};
use rustnet_aspnetcore_routing::EndpointArguments;
use rustnet_extensions_dependency_injection_abstractions::IServiceProvider;
use rustnet_system::{Exception, Result};
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

/// `ActionArguments`: what the parameters of an action have bound to, by
/// name.
pub struct ActionArguments {
    action: Arc<ActionDescriptor>,
    pub(crate) values: EndpointArguments,
}

impl ActionArguments {
    pub(crate) fn new(action: Arc<ActionDescriptor>, values: EndpointArguments) -> Self {
        Self { action, values }
    }

    fn index(&self, name: &str) -> Option<usize> {
        // Empty if the parameters didn't bind, and once the action has them.
        (0..self.values.count()).find(|&index| self.action.parameters[index].argument_name == name)
    }

    fn require(&self, name: &str) -> Result<usize> {
        self.index(name).ok_or_else(|| {
            let action = self.action.display_name();
            Exception::argument_out_of_range(
                "name",
                match self.action.parameters.iter().any(|parameter| parameter.argument_name == name) {
                    true => format!("The argument '{name}' of action '{action}' isn't bound, or the action has it."),
                    false => format!("The action '{action}' has no parameter '{name}'."),
                },
            )
        })
    }

    /// `(T)ActionArguments[name]`: the argument for the parameter `name`,
    /// whose type is `T`. Fails if there is none, or if it has another type.
    /// A parameter that may be missing is an `Option`.
    pub fn get<T: 'static>(&self, name: &str) -> Result<&T> {
        self.values.get(self.require(name)?)
    }

    /// `ActionArguments[name] = value`: like [`get`](Self::get), to change
    /// the argument.
    pub fn get_mut<T: 'static>(&mut self, name: &str) -> Result<&mut T> {
        self.values.get_mut(self.require(name)?)
    }

    /// `ContainsKey(name)`
    pub fn contains_key(&self, name: &str) -> bool {
        self.index(name).is_some()
    }

    /// `Values.OfType<T>()`
    pub fn of_type<T: 'static>(&self) -> impl Iterator<Item = &T> + '_ {
        self.values.of_type()
    }

    /// `Count`
    pub fn count(&self) -> usize {
        self.values.count()
    }
}

impl fmt::Debug for ActionArguments {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.values.fmt(f)
    }
}

/// `ActionExecutingContext`: before an action runs.
#[derive(Debug)]
#[non_exhaustive]
pub struct ActionExecutingContext {
    /// `HttpContext`
    pub http_context: HttpContext,
    /// `ActionDescriptor`
    pub action_descriptor: Arc<ActionDescriptor>,
    /// `ActionArguments`. The action takes them when it runs.
    pub action_arguments: ActionArguments,
    /// `Result`: set it to answer instead of the action and the filters
    /// after this one.
    pub result: Option<HttpResult>,
    /// The answer to a request whose parameters didn't bind.
    pub(crate) refusal: Option<HttpResult>,
}

/// `ActionExecutedContext`: after an action, or the filters around it, ran.
#[derive(Debug)]
#[non_exhaustive]
pub struct ActionExecutedContext {
    /// `HttpContext`
    pub http_context: HttpContext,
    /// `ActionDescriptor`
    pub action_descriptor: Arc<ActionDescriptor>,
    /// `Canceled`: a filter answered instead of the action.
    pub canceled: bool,
    /// `Exception`: what the action or a filter failed with. It is thrown
    /// again unless [`exception_handled`](Self::exception_handled) is set.
    pub exception: Option<Exception>,
    /// `ExceptionHandled`: set it to answer with [`result`](Self::result)
    /// although there is an exception.
    pub exception_handled: bool,
    /// `Result`: what the action returned.
    pub result: Option<HttpResult>,
}

impl ActionExecutedContext {
    pub(crate) fn new(context: &ActionExecutingContext) -> Self {
        Self {
            http_context: context.http_context.clone(),
            action_descriptor: context.action_descriptor.clone(),
            canceled: false,
            exception: None,
            exception_handled: false,
            result: None,
        }
    }
}

/// `ExceptionContext`: an action, its action filters or the creation of its
/// controller failed.
#[derive(Debug)]
#[non_exhaustive]
pub struct ExceptionContext {
    /// `HttpContext`
    pub http_context: HttpContext,
    /// `ActionDescriptor`
    pub action_descriptor: Arc<ActionDescriptor>,
    /// `Exception`. A panic is one too.
    pub exception: Exception,
    /// `ExceptionHandled`: set it to end the search for a filter that
    /// handles the exception. The answer is [`result`](Self::result), or
    /// empty.
    pub exception_handled: bool,
    /// `Result`: set it to answer with it. Filters further out still see the
    /// exception, unless [`exception_handled`](Self::exception_handled) is
    /// set too.
    pub result: Option<HttpResult>,
}

/// `ResultExecutingContext`: before a result is sent.
#[derive(Debug)]
#[non_exhaustive]
pub struct ResultExecutingContext {
    /// `HttpContext`: the place to add headers.
    pub http_context: HttpContext,
    /// `ActionDescriptor`
    pub action_descriptor: Arc<ActionDescriptor>,
    /// `Result`: what will be sent.
    pub result: HttpResult,
    /// `Cancel`: set it to send nothing, because the filter wrote the
    /// response itself.
    pub cancel: bool,
}

/// `ResultExecutedContext`: after a result was sent.
#[derive(Debug)]
#[non_exhaustive]
pub struct ResultExecutedContext {
    /// `HttpContext`
    pub http_context: HttpContext,
    /// `ActionDescriptor`
    pub action_descriptor: Arc<ActionDescriptor>,
    /// `Canceled`: a filter set
    /// [`cancel`](ResultExecutingContext::cancel).
    pub canceled: bool,
    /// `Exception`: what the result or a filter failed with. It is thrown
    /// again unless [`exception_handled`](Self::exception_handled) is set.
    pub exception: Option<Exception>,
    /// `ExceptionHandled`
    pub exception_handled: bool,
}

impl ResultExecutedContext {
    pub(crate) fn new(context: &ResultExecutingContext) -> Self {
        Self {
            http_context: context.http_context.clone(),
            action_descriptor: context.action_descriptor.clone(),
            canceled: false,
            exception: None,
            exception_handled: false,
        }
    }
}

/// `ActionExecutionDelegate`: the filters after an [`IAsyncActionFilter`],
/// and then the action.
#[derive(Debug)]
pub struct ActionExecutionDelegate<'a> {
    pub(crate) stage: &'a ActionStage<'a>,
    pub(crate) index: usize,
    pub(crate) executed: &'a mut Option<ActionExecutedContext>,
}

impl<'a> ActionExecutionDelegate<'a> {
    /// `await next()`: runs them. An exception is in the returned context,
    /// and thrown again after the filter unless it handles it. Fails only if
    /// the filter has set [`result`](ActionExecutingContext::result).
    pub async fn invoke(self, context: &mut ActionExecutingContext) -> Result<&'a mut ActionExecutedContext> {
        if context.result.is_some() {
            return Err(Exception::invalid_operation(
                "If an IAsyncActionFilter provides a result by setting `result` of ActionExecutingContext, then it \
                 cannot call the next filter by invoking ActionExecutionDelegate.",
            ));
        }
        // Ours only once all of it ran: the filter may stop waiting, and what
        // an inner filter had got by then isn't the outcome.
        let mut executed = None;
        self.stage.next(self.index, context, &mut executed).await;
        Ok(self.executed.insert(executed.expect("`next` sets it")))
    }
}

/// `ResultExecutionDelegate`: the filters after an [`IAsyncResultFilter`],
/// and then the result.
#[derive(Debug)]
pub struct ResultExecutionDelegate<'a> {
    pub(crate) stage: &'a ResultStage<'a>,
    pub(crate) index: usize,
    pub(crate) executed: &'a mut Option<ResultExecutedContext>,
}

impl<'a> ResultExecutionDelegate<'a> {
    /// `await next()`: runs them. An exception is in the returned context,
    /// and thrown again after the filter unless it handles it. Fails only if
    /// the filter has set [`cancel`](ResultExecutingContext::cancel).
    pub async fn invoke(self, context: &mut ResultExecutingContext) -> Result<&'a mut ResultExecutedContext> {
        if context.cancel {
            return Err(Exception::invalid_operation(
                "If an IAsyncResultFilter cancels execution by setting `cancel` of ResultExecutingContext, then it \
                 cannot call the next filter by invoking ResultExecutionDelegate.",
            ));
        }
        // Ours only once all of it ran: the filter may stop waiting, and what
        // an inner filter had got by then isn't the outcome.
        let mut executed = None;
        self.stage.next(self.index, context, &mut executed).await;
        Ok(self.executed.insert(executed.expect("`next` sets it")))
    }
}

/// `IActionFilter`: runs before and after an action, once its parameters
/// have bound.
///
/// ```
/// use rustnet_aspnetcore_http::Results;
/// use rustnet_aspnetcore_mvc::*;
/// use rustnet_extensions_dependency_injection_abstractions::Injectable;
///
/// struct PositiveId;
///
/// impl IActionFilter for PositiveId {
///     fn on_action_executing(&self, context: &mut ActionExecutingContext) -> rustnet_system::Result<()> {
///         if *context.action_arguments.get::<u32>("id")? == 0 {
///             context.result = Some(Results::bad_request());
///         }
///         Ok(())
///     }
/// }
///
/// #[derive(Injectable)]
/// struct TodosController;
///
/// #[api_controller]
/// #[route("api/[controller]")]
/// impl TodosController {
///     #[http_get("{id}")]
///     #[filter(PositiveId)]
///     async fn get(&self, id: u32) -> String {
///         format!("todo {id}")
///     }
/// }
/// ```
pub trait IActionFilter: Send + Sync + 'static {
    /// `OnActionExecuting(context)`
    fn on_action_executing(&self, context: &mut ActionExecutingContext) -> Result<()> {
        let _ = context;
        Ok(())
    }

    /// `OnActionExecuted(context)`: not called if this filter answered
    /// itself.
    fn on_action_executed(&self, context: &mut ActionExecutedContext) -> Result<()> {
        let _ = context;
        Ok(())
    }
}

/// `IAsyncActionFilter`: runs around an action, once its parameters have
/// bound.
///
/// ```
/// use rustnet_aspnetcore_mvc::*;
/// use std::collections::HashMap;
///
/// struct Envelope;
///
/// impl IAsyncActionFilter for Envelope {
///     async fn on_action_execution_async(
///         &self,
///         context: &mut ActionExecutingContext,
///         next: ActionExecutionDelegate<'_>,
///     ) -> rustnet_system::Result<()> {
///         // before the action
///         let executed = next.invoke(context).await?;
///         // after it
///         if let Some(result) = &mut executed.result {
///             // The JSON as it is; a `serde_json::Value` would round numbers.
///             if let Some(data) = result.value::<Box<serde_json::value::RawValue>>()? {
///                 result.set_value(HashMap::from([("data", data)]))?;
///             }
///         }
///         Ok(())
///     }
/// }
/// ```
pub trait IAsyncActionFilter: Send + Sync + 'static {
    /// `OnActionExecutionAsync(context, next)`: call `next.invoke(context)`
    /// to run the action, or set `context.result` to answer instead.
    fn on_action_execution_async(
        &self,
        context: &mut ActionExecutingContext,
        next: ActionExecutionDelegate<'_>,
    ) -> impl Future<Output = Result<()>> + Send;
}

/// `IExceptionFilter`: runs when an action, its action filters or the
/// creation of its controller fail. The filters closest to the action run
/// first. For failures anywhere else, such as in a result, use the exception
/// handler middleware.
///
/// ```
/// use rustnet_aspnetcore_http::Results;
/// use rustnet_aspnetcore_mvc::*;
/// use rustnet_system::ExceptionKind;
///
/// struct MissingIsNotFound;
///
/// impl IExceptionFilter for MissingIsNotFound {
///     fn on_exception(&self, context: &mut ExceptionContext) -> rustnet_system::Result<()> {
///         if *context.exception.kind() == ExceptionKind::KeyNotFoundException {
///             context.result = Some(Results::not_found());
///         }
///         Ok(())
///     }
/// }
/// ```
pub trait IExceptionFilter: Send + Sync + 'static {
    /// `OnException(context)`: handle the exception by setting
    /// `context.result` or `context.exception_handled`.
    fn on_exception(&self, context: &mut ExceptionContext) -> Result<()>;
}

/// `IAsyncExceptionFilter`: an [`IExceptionFilter`] that waits for something.
pub trait IAsyncExceptionFilter: Send + Sync + 'static {
    /// `OnExceptionAsync(context)`
    fn on_exception_async(&self, context: &mut ExceptionContext) -> impl Future<Output = Result<()>> + Send;
}

/// `IResultFilter`: runs before and after the result of an action is sent,
/// also if an action filter gave it or the parameters didn't bind, but not if
/// an exception filter did.
///
/// ```
/// use rustnet_aspnetcore_mvc::*;
///
/// struct ResponseHeader(&'static str, &'static str);
///
/// impl IResultFilter for ResponseHeader {
///     fn on_result_executing(&self, context: &mut ResultExecutingContext) -> rustnet_system::Result<()> {
///         context.http_context.response().headers().set(self.0, self.1)
///     }
/// }
/// ```
pub trait IResultFilter: Send + Sync + 'static {
    /// `OnResultExecuting(context)`
    fn on_result_executing(&self, context: &mut ResultExecutingContext) -> Result<()> {
        let _ = context;
        Ok(())
    }

    /// `OnResultExecuted(context)`: the response has usually started, so it
    /// is too late to change it. Not called if this filter canceled the
    /// result.
    fn on_result_executed(&self, context: &mut ResultExecutedContext) -> Result<()> {
        let _ = context;
        Ok(())
    }
}

/// `IAsyncResultFilter`: runs around the sending of a result, when
/// [`IResultFilter`] does.
pub trait IAsyncResultFilter: Send + Sync + 'static {
    /// `OnResultExecutionAsync(context, next)`: call `next.invoke(context)`
    /// to send the result, or don't if the filter wrote the response itself.
    fn on_result_execution_async(
        &self,
        context: &mut ResultExecutingContext,
        next: ResultExecutionDelegate<'_>,
    ) -> impl Future<Output = Result<()>> + Send;
}

/// `IAlwaysRunResultFilter`: an [`IResultFilter`] that also runs for the
/// result of an exception filter. It has no methods of its own.
pub trait IAlwaysRunResultFilter: IResultFilter {}

/// `IAsyncAlwaysRunResultFilter`: an [`IAsyncResultFilter`] that also runs
/// for the result of an exception filter. It has no methods of its own.
pub trait IAsyncAlwaysRunResultFilter: IAsyncResultFilter {}

type FilterTask<'a> = Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>>;

/// The async filters as trait objects.
pub(crate) trait DynAsyncActionFilter: Send + Sync {
    fn run<'a>(&'a self, context: &'a mut ActionExecutingContext, next: ActionExecutionDelegate<'a>) -> FilterTask<'a>;
}

impl<F: IAsyncActionFilter> DynAsyncActionFilter for F {
    fn run<'a>(&'a self, context: &'a mut ActionExecutingContext, next: ActionExecutionDelegate<'a>) -> FilterTask<'a> {
        Box::pin(self.on_action_execution_async(context, next))
    }
}

pub(crate) trait DynAsyncExceptionFilter: Send + Sync {
    fn run<'a>(&'a self, context: &'a mut ExceptionContext) -> FilterTask<'a>;
}

impl<F: IAsyncExceptionFilter> DynAsyncExceptionFilter for F {
    fn run<'a>(&'a self, context: &'a mut ExceptionContext) -> FilterTask<'a> {
        Box::pin(self.on_exception_async(context))
    }
}

pub(crate) trait DynAsyncResultFilter: Send + Sync {
    fn run<'a>(&'a self, context: &'a mut ResultExecutingContext, next: ResultExecutionDelegate<'a>) -> FilterTask<'a>;
}

impl<F: IAsyncResultFilter> DynAsyncResultFilter for F {
    fn run<'a>(&'a self, context: &'a mut ResultExecutingContext, next: ResultExecutionDelegate<'a>) -> FilterTask<'a> {
        Box::pin(self.on_result_execution_async(context, next))
    }
}

#[derive(Clone)]
pub(crate) enum ActionFilter {
    Sync(Arc<dyn IActionFilter>),
    Async(Arc<dyn DynAsyncActionFilter>),
}

#[derive(Clone)]
pub(crate) enum ExceptionFilter {
    Sync(Arc<dyn IExceptionFilter>),
    Async(Arc<dyn DynAsyncExceptionFilter>),
}

#[derive(Clone)]
pub(crate) enum ResultFilter {
    /// `ClientErrorResultFilter`
    ClientErrors,
    Sync(Arc<dyn IResultFilter>),
    Async(Arc<dyn DynAsyncResultFilter>),
}

/// A filter object, as each kind of filter it is.
#[doc(hidden)]
#[derive(Clone)]
pub struct FilterInstance {
    pub(crate) name: &'static str,
    pub(crate) action: Option<ActionFilter>,
    pub(crate) exception: Option<ExceptionFilter>,
    pub(crate) result: Option<ResultFilter>,
    pub(crate) always_runs: bool,
}

impl FilterInstance {
    pub(crate) fn empty(name: &'static str) -> Self {
        Self { name, action: None, exception: None, result: None, always_runs: false }
    }

    /// `ClientErrorResultFilter`
    pub(crate) fn client_errors() -> Self {
        Self { result: Some(ResultFilter::ClientErrors), always_runs: true, ..Self::empty("ClientErrorResultFilter") }
    }
}

pub(crate) type FilterFactory = dyn Fn(&dyn IServiceProvider) -> Result<FilterInstance> + Send + Sync;

#[derive(Clone)]
pub(crate) enum FilterSource {
    Instance(FilterInstance),
    /// `IFilterFactory`: makes one for each request.
    Factory(Arc<FilterFactory>),
}

/// `FilterDescriptor`: a filter object with its order. Made by [`filter!`],
/// [`type_filter!`], [`service_filter!`] and the attributes of the same
/// names, which find out which kinds of filter it is.
///
/// [`filter!`]: crate::filter!
/// [`type_filter!`]: crate::type_filter!
/// [`service_filter!`]: crate::service_filter!
#[derive(Clone)]
pub struct Filter {
    pub(crate) order: i32,
    pub(crate) source: FilterSource,
}

impl Filter {
    #[doc(hidden)]
    pub fn from_instance(instance: FilterInstance) -> Self {
        Self { order: 0, source: FilterSource::Instance(instance) }
    }

    #[doc(hidden)]
    pub fn from_factory(
        factory: impl Fn(&dyn IServiceProvider) -> Result<FilterInstance> + Send + Sync + 'static,
    ) -> Self {
        Self { order: 0, source: FilterSource::Factory(Arc::new(factory)) }
    }

    /// `Order`: filters with a lower order run further out, wherever they
    /// are registered. The default is 0; among equals, those in
    /// [`MvcOptions`](crate::MvcOptions) are outermost, then the
    /// controller's, then the action's.
    ///
    /// Two things happen at −2000 and matter to a filter with a lower order:
    /// it also sees requests whose parameters didn't bind, and a result such
    /// as `Results::not_found()` isn't `ProblemDetails` yet.
    pub fn with_order(mut self, order: i32) -> Self {
        self.order = order;
        self
    }
}

impl fmt::Debug for Filter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match &self.source {
            FilterSource::Instance(instance) => instance.name,
            FilterSource::Factory(_) => "(created for each request)",
        };
        f.debug_struct("Filter").field("filter", &name).field("order", &self.order).finish()
    }
}

/// A value [`FilterCollection::add`] takes: an object that is one kind of
/// filter, or a [`Filter`]. `Kind` only tells them apart; the compiler
/// infers it.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a filter",
    label = "not a filter",
    note = "implement `IActionFilter`, `IExceptionFilter`, `IResultFilter` or one of their async versions"
)]
pub trait IntoFilter<Kind> {
    #[doc(hidden)]
    fn into_filter(self) -> Filter;
}

impl IntoFilter<Filter> for Filter {
    fn into_filter(self) -> Filter {
        self
    }
}

/// `FilterCollection`: the filters of every controller, in
/// [`MvcOptions`](crate::MvcOptions).
#[derive(Debug, Clone, Default)]
pub struct FilterCollection(pub(crate) Vec<Filter>);

impl FilterCollection {
    /// `Add(filter)`: one instance, for every request. An object that is
    /// more than one kind of filter, or that has dependencies to inject,
    /// needs a macro:
    ///
    /// ```
    /// use rustnet_aspnetcore_mvc::*;
    /// use rustnet_extensions_dependency_injection_abstractions::{Injectable, ServiceCollection};
    ///
    /// struct Audit;
    /// impl IActionFilter for Audit {}
    ///
    /// #[derive(Injectable)]
    /// struct Timing;
    /// impl IActionFilter for Timing {}
    /// impl IResultFilter for Timing {}
    ///
    /// let mut services = ServiceCollection::new();
    /// services.add_controllers_with(|options| {
    ///     options.filters.add(Audit);
    ///     options.filters.add(filter!(Timing));
    ///     options.filters.add(type_filter!(Timing));
    /// });
    /// ```
    pub fn add<Kind>(&mut self, filter: impl IntoFilter<Kind>) -> &mut Self {
        self.0.push(filter.into_filter());
        self
    }

    /// `Add(filter, order)`: see [`Filter::with_order`].
    pub fn add_with_order<Kind>(&mut self, filter: impl IntoFilter<Kind>, order: i32) -> &mut Self {
        self.add(filter.into_filter().with_order(order))
    }

    /// `Count`
    pub fn count(&self) -> usize {
        self.0.len()
    }

    /// `Clear()`
    pub fn clear(&mut self) {
        self.0.clear();
    }
}
