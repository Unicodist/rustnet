//! `ControllerActionInvoker`: runs an action with its filters.

use crate::MvcOptions;
use crate::action::{ActionDescriptor, ActionParameters, ActionRequest, Bound, map_client_error, respond};
use crate::filters::*;
use rustnet_aspnetcore_http::{HttpContext, HttpResult, IResult, RequestDelegate, Results, catch_panics};
use rustnet_aspnetcore_routing::{
    EndpointArguments, EndpointBuild, EndpointFilterDelegate, EndpointFilterInvocationContext,
};
use rustnet_extensions_dependency_injection_abstractions::{IServiceProvider, ServiceProviderExt};
use rustnet_extensions_logging_abstractions::{ILoggerFactory, log_debug};
use rustnet_extensions_options::IOptions;
use rustnet_system::Result;
use std::fmt;
use std::future::Future;
use std::mem;
use std::pin::Pin;
use std::sync::Arc;

type Task<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// The delegate of an action: `bind` binds its parameters, and `run` creates
/// the controller and calls it. Without filters, this is all it does.
pub(crate) fn request_delegate<A, Bind, BindFuture, Run, RunFuture>(
    build: &EndpointBuild<'_>,
    action: Arc<ActionDescriptor>,
    filters: &[Filter],
    bind: Arc<Bind>,
    run: Arc<Run>,
) -> Result<RequestDelegate>
where
    A: ActionParameters,
    Bind: Fn(ActionRequest) -> BindFuture + Send + Sync + 'static,
    BindFuture: Future<Output = Result<Bound<A>>> + Send + 'static,
    Run: Fn(HttpContext, A) -> RunFuture + Send + Sync + 'static,
    RunFuture: Future<Output = Result<HttpResult>> + Send + 'static,
{
    let filters = Filters::new(build.services, filters)?;
    if filters.is_none() && !build.has_filters() {
        return Ok(RequestDelegate::new(move |context| {
            let bound = bind(ActionRequest::new(context.clone(), action.clone()));
            let run = run.clone();
            async move {
                let result = match bound.await? {
                    Bound::Arguments(arguments) => run(context.clone(), arguments).await?,
                    Bound::Refused(refusal) => refusal.result,
                };
                respond(context, result).await
            }
        }));
    }

    let run = EndpointFilterDelegate::new(move |context| {
        let run = run.clone();
        async move {
            let arguments = A::from_arguments(&mut context.arguments.into_values())?;
            run(context.http_context, arguments).await
        }
    });
    let run = build.filter(&A::describe(), run);
    let bind_action = action.clone();
    let bind = Box::new(move |context| -> Task<'static, _> {
        let bound = bind(ActionRequest::new(context, bind_action.clone()));
        Box::pin(async move {
            Ok(match bound.await? {
                Bound::Arguments(arguments) => Bound::Arguments(arguments.into_arguments()),
                Bound::Refused(refusal) => Bound::Refused(refusal),
            })
        })
    });
    let filters = filters.unwrap_or_else(|| Filters::Shared(Arc::default()));
    let invoker = Arc::new(Invoker { action, filters, bind, run });
    Ok(RequestDelegate::new(move |context| invoker.clone().invoke(context)))
}

/// `BindArgumentsAsync`
type BindArguments = dyn Fn(HttpContext) -> Task<'static, Result<Bound<EndpointArguments>>> + Send + Sync;

struct Invoker {
    action: Arc<ActionDescriptor>,
    filters: Filters,
    bind: Box<BindArguments>,
    /// The endpoint filters, and then the action.
    run: EndpointFilterDelegate,
}

/// The filters of an action, from the outermost in.
enum Filters {
    /// The same objects for each request.
    Shared(Arc<FilterSet>),
    /// Some are created for each request.
    PerRequest(Vec<Filter>),
}

#[derive(Default)]
struct FilterSet {
    action: Vec<Entry<ActionFilter>>,
    exception: Vec<Entry<ExceptionFilter>>,
    result: Vec<Entry<ResultFilter>>,
}

#[derive(Clone)]
struct Entry<F> {
    filter: F,
    name: &'static str,
    order: i32,
    always_runs: bool,
}

impl Filters {
    /// The global filters and those of the action, which start with its
    /// controller's. `None` if there are none.
    fn new(services: &dyn IServiceProvider, filters: &[Filter]) -> Result<Option<Self>> {
        let mut all = match services.get_service::<dyn IOptions<MvcOptions>>()? {
            Some(options) => options.value()?.filters.0.clone(),
            None => Vec::new(),
        };
        all.extend_from_slice(filters);
        if all.is_empty() {
            return Ok(None);
        }
        // The built-in one is outermost in its order.
        all.insert(0, Filter::from_instance(FilterInstance::client_errors()).with_order(CLIENT_ERROR_ORDER));
        all.sort_by_key(|filter| filter.order);
        let is_shared = all.iter().all(|filter| matches!(filter.source, FilterSource::Instance(_)));
        Ok(Some(if is_shared {
            Self::Shared(Arc::new(FilterSet::create(&all, services)?))
        } else {
            Self::PerRequest(all)
        }))
    }

    fn get(&self, context: &HttpContext) -> Result<Arc<FilterSet>> {
        match self {
            Self::Shared(filters) => Ok(filters.clone()),
            Self::PerRequest(filters) => FilterSet::create(filters, context.request_services()).map(Arc::new),
        }
    }
}

/// `ClientErrorResultFilter.FilterOrder`
const CLIENT_ERROR_ORDER: i32 = -2000;

impl FilterSet {
    fn create(filters: &[Filter], services: &dyn IServiceProvider) -> Result<Self> {
        let mut set = Self::default();
        for filter in filters {
            let FilterInstance { name, action, exception, result, always_runs } = match &filter.source {
                FilterSource::Instance(instance) => instance.clone(),
                FilterSource::Factory(create) => create(services)?,
            };
            let order = filter.order;
            set.action.extend(action.map(|filter| Entry { filter, name, order, always_runs }));
            set.exception.extend(exception.map(|filter| Entry { filter, name, order, always_runs }));
            set.result.extend(result.map(|filter| Entry { filter, name, order, always_runs }));
        }
        Ok(set)
    }
}

/// Says at the debug level why something didn't run.
fn log_short_circuit(context: &HttpContext, event_id: i32, stage: &str, name: &str) -> Result<()> {
    if let Some(loggers) = context.request_services().get_service::<dyn ILoggerFactory>()? {
        let logger = loggers.create_logger("Microsoft.AspNetCore.Mvc.Infrastructure.ControllerActionInvoker");
        log_debug!(
            logger,
            event_id = event_id,
            "Request was short circuited at {FilterKind} filter '{Filter}'.",
            stage,
            name
        );
    }
    Ok(())
}

impl Invoker {
    async fn invoke(self: Arc<Self>, context: HttpContext) -> Result<()> {
        let filters = self.filters.get(&context)?;
        let result = if filters.exception.is_empty() {
            self.run_action(&filters, &context).await.map(|result| (result, false))
        } else {
            match catch_panics(Box::pin(self.run_action(&filters, &context))).await {
                Ok(result) => Ok((result, false)),
                Err(exception) => {
                    self.handle_exception(&filters, &context, exception).await.map(|result| (result, true))
                }
            }
        };
        let (result, is_from_exception) = result?;
        self.send_result(&filters, context, result, is_from_exception).await
    }

    /// The parameters, the action filters and the action.
    async fn run_action(&self, filters: &FilterSet, context: &HttpContext) -> Result<HttpResult> {
        let (arguments, refusal) = match (self.bind)(context.clone()).await? {
            Bound::Arguments(arguments) => (arguments, None),
            Bound::Refused(refusal) => (EndpointArguments::default(), Some(refusal)),
        };
        let refused_at = refusal.as_ref().map(|refusal| refusal.order);
        let stage = ActionStage { filters: &filters.action, run: &self.run, refused_at };
        let mut executing = ActionExecutingContext {
            http_context: context.clone(),
            action_descriptor: self.action.clone(),
            action_arguments: ActionArguments::new(self.action.clone(), arguments),
            result: None,
            refusal: refusal.map(|refusal| refusal.result),
        };
        let mut executed = None;
        stage.run(0, &mut executing, &mut executed).await?;
        let Some(executed) = executed else { return Ok(Results::empty()) };
        match executed.exception {
            Some(exception) if !executed.exception_handled => Err(exception),
            _ => Ok(executed.result.unwrap_or_else(Results::empty)),
        }
    }

    /// From the innermost filter out. An exception from a filter takes the
    /// place of the one it got.
    async fn handle_exception(
        &self,
        filters: &FilterSet,
        http_context: &HttpContext,
        exception: rustnet_system::Exception,
    ) -> Result<HttpResult> {
        let new_context = |exception| ExceptionContext {
            http_context: http_context.clone(),
            action_descriptor: self.action.clone(),
            exception,
            exception_handled: false,
            result: None,
        };
        let mut context = new_context(exception);
        for Entry { filter, name, .. } in filters.exception.iter().rev() {
            let task: Task<'_, Result<()>> = match filter {
                ExceptionFilter::Sync(filter) => {
                    let context = &mut context;
                    Box::pin(async move { filter.on_exception(context) })
                }
                ExceptionFilter::Async(filter) => filter.run(&mut context),
            };
            if let Err(exception) = catch_panics(task).await {
                context = new_context(exception);
            } else if context.exception_handled {
                log_short_circuit(http_context, 4, "exception", name)?;
                break;
            }
        }
        match context.result {
            Some(result) => Ok(result),
            None if context.exception_handled => Ok(Results::empty()),
            None => Err(context.exception),
        }
    }

    /// The result filters and the result. After an exception, only the
    /// filters that always run.
    async fn send_result(
        &self,
        filters: &FilterSet,
        http_context: HttpContext,
        result: HttpResult,
        is_from_exception: bool,
    ) -> Result<()> {
        let always_run: Vec<_>;
        let filters = if is_from_exception {
            always_run = filters.result.iter().filter(|filter| filter.always_runs).cloned().collect();
            &always_run
        } else {
            &filters.result
        };
        if filters.is_empty() {
            // Only endpoint filters.
            return respond(http_context, result).await;
        }
        let stage = ResultStage { filters };
        let action_descriptor = self.action.clone();
        let mut executing = ResultExecutingContext { http_context, action_descriptor, result, cancel: false };
        let mut executed = None;
        stage.run(0, &mut executing, &mut executed).await?;
        match executed {
            Some(ResultExecutedContext { exception: Some(exception), exception_handled: false, .. }) => Err(exception),
            _ => Ok(()),
        }
    }
}

/// The action filters and the action. Each filter runs what follows it with
/// [`next`](Self::next), and leaves what became of it in `executed`.
pub(crate) struct ActionStage<'a> {
    filters: &'a [Entry<ActionFilter>],
    run: &'a EndpointFilterDelegate,
    /// The parameters didn't bind: `ModelStateInvalidFilter` with this order
    /// answers instead of the action and the filters after it.
    refused_at: Option<i32>,
}

impl ActionStage<'_> {
    /// Runs the filter at `index`. Fails if it does, or if the action
    /// itself does.
    fn run<'s>(
        &'s self,
        index: usize,
        context: &'s mut ActionExecutingContext,
        executed: &'s mut Option<ActionExecutedContext>,
    ) -> Task<'s, Result<()>> {
        Box::pin(async move {
            let entry = self.filters.get(index);
            if self.refused_at.is_some_and(|order| entry.is_none_or(|entry| entry.order >= order)) {
                context.result = context.refusal.take();
                *executed = Some(canceled(context));
                return Ok(());
            }
            let Some(entry) = entry else {
                let arguments = mem::take(&mut context.action_arguments.values);
                let arguments = EndpointFilterInvocationContext::new(context.http_context.clone(), arguments);
                let result = self.run.invoke(arguments).await?;
                *executed = Some(ActionExecutedContext { result: Some(result), ..ActionExecutedContext::new(context) });
                return Ok(());
            };
            match &entry.filter {
                ActionFilter::Sync(filter) => {
                    filter.on_action_executing(context)?;
                    if context.result.is_none() {
                        return filter.on_action_executed(self.next(index + 1, context, executed).await);
                    }
                }
                ActionFilter::Async(filter) => {
                    let next = ActionExecutionDelegate { stage: self, index: index + 1, executed: &mut *executed };
                    filter.run(context, next).await?;
                    if executed.is_some() {
                        return Ok(());
                    }
                }
            }
            log_short_circuit(&context.http_context, 3, "action", entry.name)?;
            *executed = Some(canceled(context));
            Ok(())
        })
    }

    /// Runs the filters from `index` on. A failure is in the context.
    pub(crate) async fn next<'s>(
        &self,
        index: usize,
        context: &mut ActionExecutingContext,
        executed: &'s mut Option<ActionExecutedContext>,
    ) -> &'s mut ActionExecutedContext {
        let result = catch_panics(self.run(index, context, executed)).await;
        if let Err(exception) = result {
            *executed =
                Some(ActionExecutedContext { exception: Some(exception), ..ActionExecutedContext::new(context) });
        }
        executed.get_or_insert_with(|| canceled(context))
    }
}

fn canceled(context: &mut ActionExecutingContext) -> ActionExecutedContext {
    let result = context.result.take();
    ActionExecutedContext { canceled: true, result, ..ActionExecutedContext::new(context) }
}

impl fmt::Debug for ActionStage<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ActionStage")
    }
}

/// The result filters and the result, like [`ActionStage`].
pub(crate) struct ResultStage<'a> {
    filters: &'a [Entry<ResultFilter>],
}

impl ResultStage<'_> {
    fn run<'s>(
        &'s self,
        index: usize,
        context: &'s mut ResultExecutingContext,
        executed: &'s mut Option<ResultExecutedContext>,
    ) -> Task<'s, Result<()>> {
        Box::pin(async move {
            let Some(entry) = self.filters.get(index) else {
                let result = mem::replace(&mut context.result, Results::empty());
                result.execute_async(context.http_context.clone()).await?;
                *executed = Some(ResultExecutedContext::new(context));
                return Ok(());
            };
            match &entry.filter {
                ResultFilter::ClientErrors => {
                    let result = mem::replace(&mut context.result, Results::empty());
                    context.result = map_client_error(&context.http_context, result)?;
                    return self.run(index + 1, context, executed).await;
                }
                ResultFilter::Sync(filter) => {
                    filter.on_result_executing(context)?;
                    if !context.cancel {
                        return filter.on_result_executed(self.next(index + 1, context, executed).await);
                    }
                }
                ResultFilter::Async(filter) => {
                    let next = ResultExecutionDelegate { stage: self, index: index + 1, executed: &mut *executed };
                    filter.run(context, next).await?;
                    if executed.is_some() && !context.cancel {
                        return Ok(());
                    }
                }
            }
            log_short_circuit(&context.http_context, 5, "result", entry.name)?;
            *executed = Some(ResultExecutedContext { canceled: true, ..ResultExecutedContext::new(context) });
            Ok(())
        })
    }

    pub(crate) async fn next<'s>(
        &self,
        index: usize,
        context: &mut ResultExecutingContext,
        executed: &'s mut Option<ResultExecutedContext>,
    ) -> &'s mut ResultExecutedContext {
        let result = catch_panics(self.run(index, context, executed)).await;
        if let Err(exception) = result {
            *executed =
                Some(ResultExecutedContext { exception: Some(exception), ..ResultExecutedContext::new(context) });
        }
        executed.get_or_insert_with(|| ResultExecutedContext { canceled: true, ..ResultExecutedContext::new(context) })
    }
}

impl fmt::Debug for ResultStage<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ResultStage")
    }
}
