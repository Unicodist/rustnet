//! `UseExceptionHandler` and `IExceptionHandler`.

use crate::{client_left, logger, options, routing_branch};
use rustnet_aspnetcore_http::{
    ApplicationBuilder, Endpoint, HttpContext, HttpResponse, IApplicationBuilder, IProblemDetailsService, PathString,
    ProblemDetails, ProblemDetailsContext, RequestDelegate, RouteValueDictionary, StatusCodes, catch_panics,
    forget_https_compression,
};
use rustnet_extensions_dependency_injection_abstractions::{
    ActivatorUtilities, Injectable, ServiceCollection, ServiceProviderExt,
};
use rustnet_extensions_logging_abstractions::{ILogger, log_error, log_warning};
use rustnet_extensions_options::OptionsServiceCollectionExtensions;
use rustnet_system::{Exception, Result};
use rustnet_threading::CancellationToken;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

/// `IExceptionHandler`: answers requests that failed. Add it with
/// [`add_exception_handler`](ExceptionHandlerServiceCollectionExtensions::add_exception_handler).
///
/// ```
/// use rustnet_aspnetcore_diagnostics::*;
/// use rustnet_aspnetcore_http::HttpContext;
/// use rustnet_extensions_dependency_injection_abstractions::{Injectable, ServiceCollection};
/// use rustnet_system::{Exception, ExceptionKind, Result};
/// use rustnet_threading::CancellationToken;
///
/// #[derive(Injectable)]
/// struct TimeoutHandler;
///
/// impl IExceptionHandler for TimeoutHandler {
///     async fn try_handle_async(&self, context: HttpContext, exception: &Exception, _: CancellationToken) -> Result<bool> {
///         if !exception.is(&ExceptionKind::TimeoutException) {
///             return Ok(false); // up to the next handler
///         }
///         context.response().set_status_code(503)?;
///         context.response().write_async("Try again later.").await?;
///         Ok(true)
///     }
/// }
///
/// let mut services = ServiceCollection::new();
/// services.add_exception_handler::<TimeoutHandler>();
/// ```
pub trait IExceptionHandler: Send + Sync + 'static {
    /// `TryHandleAsync(httpContext, exception, cancellationToken)`: whether
    /// this handler answered the request. The response is empty, with the
    /// status code the options select (500 by default).
    fn try_handle_async(
        &self,
        context: HttpContext,
        exception: &Exception,
        cancellation_token: CancellationToken,
    ) -> impl Future<Output = Result<bool>> + Send;
}

/// [`IExceptionHandler`] as a trait object, which is how it is registered.
trait ExceptionHandler: Send + Sync {
    fn try_handle<'a>(
        &'a self,
        context: HttpContext,
        exception: &'a Exception,
        cancellation_token: CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<bool>> + Send + 'a>>;
}

impl<T: IExceptionHandler> ExceptionHandler for T {
    fn try_handle<'a>(
        &'a self,
        context: HttpContext,
        exception: &'a Exception,
        cancellation_token: CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<bool>> + Send + 'a>> {
        Box::pin(self.try_handle_async(context, exception, cancellation_token))
    }
}

/// `ExceptionHandlerServiceCollectionExtensions`
pub trait ExceptionHandlerServiceCollectionExtensions {
    /// `AddExceptionHandler<T>()`: `T` is tried before the response that
    /// `use_exception_handler` is set up with. Handlers run in the order
    /// they are added. They are singletons.
    fn add_exception_handler<T: IExceptionHandler + Injectable>(&mut self) -> &mut Self;

    /// `AddExceptionHandler(options => ...)`: configures the options
    /// `use_exception_handler` uses when it is given none.
    fn add_exception_handler_options<F>(&mut self, configure: F) -> &mut Self
    where
        F: Fn(&mut ExceptionHandlerOptions) + Send + Sync + 'static;
}

impl ExceptionHandlerServiceCollectionExtensions for ServiceCollection {
    fn add_exception_handler<T: IExceptionHandler + Injectable>(&mut self) -> &mut Self {
        self.add_singleton_factory::<dyn ExceptionHandler, _>(|services| {
            let handler: Arc<dyn ExceptionHandler> = Arc::new(ActivatorUtilities::create_instance::<T>(services)?);
            Ok(handler)
        })
    }

    fn add_exception_handler_options<F>(&mut self, configure: F) -> &mut Self
    where
        F: Fn(&mut ExceptionHandlerOptions) + Send + Sync + 'static,
    {
        self.configure::<ExceptionHandlerOptions>(configure)
    }
}

/// Chooses the status code for an exception.
pub type StatusCodeSelector = Arc<dyn Fn(&Exception) -> u16 + Send + Sync>;

/// Decides whether an exception stays out of the log.
pub type SuppressDiagnosticsCallback =
    Arc<dyn Fn(&ExceptionHandlerSuppressDiagnosticsContext<'_>) -> bool + Send + Sync>;

/// `ExceptionHandlerOptions`
///
/// ```
/// use rustnet_aspnetcore_diagnostics::ExceptionHandlerOptions;
/// use rustnet_aspnetcore_http::BadHttpRequestExceptionExt;
/// use rustnet_system::ExceptionKind;
///
/// let mut options = ExceptionHandlerOptions::default();
/// options.select_status_code(|exception| match exception.bad_request_status_code() {
///     Some(status_code) => status_code,
///     None if exception.is(&ExceptionKind::TimeoutException) => 503,
///     None => 500,
/// });
/// ```
#[derive(Clone, Default)]
pub struct ExceptionHandlerOptions {
    /// `ExceptionHandlingPath`: the path the error is handled under. Without
    /// an [`exception_handler`](Self::exception_handler), the application
    /// itself handles it, as if this path had been requested.
    pub exception_handling_path: Option<String>,
    /// `ExceptionHandler`: writes the response.
    pub exception_handler: Option<RequestDelegate>,
    /// `CreateScopeForErrors`: whether the handler gets scoped services of
    /// its own rather than those of the code that failed.
    pub create_scope_for_errors: bool,
    /// `AllowStatusCode404Response`: whether a 404 from the handler is meant.
    /// Otherwise it is taken for a wrong
    /// [`exception_handling_path`](Self::exception_handling_path).
    pub allow_status_code_404_response: bool,
    /// `StatusCodeSelector`: the status code for an exception. 500 without
    /// one, also for a `BadHttpRequestException`.
    pub status_code_selector: Option<StatusCodeSelector>,
    /// `SuppressDiagnosticsCallback`: whether not to log an exception.
    /// Without one, those an [`IExceptionHandler`] handled aren't logged.
    pub suppress_diagnostics_callback: Option<SuppressDiagnosticsCallback>,
}

impl ExceptionHandlerOptions {
    /// Sets [`status_code_selector`](Self::status_code_selector).
    pub fn select_status_code(&mut self, selector: impl Fn(&Exception) -> u16 + Send + Sync + 'static) -> &mut Self {
        self.status_code_selector = Some(Arc::new(selector));
        self
    }

    /// Sets [`suppress_diagnostics_callback`](Self::suppress_diagnostics_callback).
    pub fn suppress_diagnostics<F>(&mut self, callback: F) -> &mut Self
    where
        F: Fn(&ExceptionHandlerSuppressDiagnosticsContext<'_>) -> bool + Send + Sync + 'static,
    {
        self.suppress_diagnostics_callback = Some(Arc::new(callback));
        self
    }
}

impl fmt::Debug for ExceptionHandlerOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ExceptionHandlerOptions")
            .field("exception_handling_path", &self.exception_handling_path)
            .field("exception_handler", &self.exception_handler)
            .field("create_scope_for_errors", &self.create_scope_for_errors)
            .field("allow_status_code_404_response", &self.allow_status_code_404_response)
            .finish_non_exhaustive()
    }
}

/// `ExceptionHandledType`: what answered a failed request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExceptionHandledType {
    /// `Unhandled`: nothing wrote a response.
    Unhandled,
    /// `ExceptionHandlerService`: an [`IExceptionHandler`].
    ExceptionHandlerService,
    /// `ProblemDetailsService`: the service `add_problem_details` adds.
    ProblemDetailsService,
    /// `ExceptionHandlerDelegate`: the handler or path in the options.
    ExceptionHandlerDelegate,
}

/// `ExceptionHandlerSuppressDiagnosticsContext`
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct ExceptionHandlerSuppressDiagnosticsContext<'a> {
    /// `HttpContext`
    pub http_context: &'a HttpContext,
    /// `Exception`
    pub exception: &'a Exception,
    /// `ExceptionHandledBy`
    pub exception_handled_by: ExceptionHandledType,
}

/// `IExceptionHandlerFeature` and `IExceptionHandlerPathFeature`: what went
/// wrong, for the code that answers. Get it with
/// `context.features().get::<ExceptionHandlerFeature>()`.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct ExceptionHandlerFeature {
    /// `Error`
    pub error: Exception,
    /// `Path`: the path that was requested.
    pub path: String,
    /// `Endpoint`: the endpoint that failed, if one was selected.
    pub endpoint: Option<Arc<Endpoint>>,
    /// `RouteValues`: the route values of the original request.
    pub route_values: RouteValueDictionary,
}

/// `ExceptionHandlerExtensions`
///
/// Add the handler first, so that it covers the middleware after it.
pub trait ExceptionHandlerExtensions: IApplicationBuilder {
    /// `UseExceptionHandler()`: logs exceptions and answers with what
    /// `add_exception_handler_options` configured, or as
    /// [`ProblemDetails`] if `add_problem_details` was called. The
    /// application doesn't start without one of them.
    fn use_exception_handler(&self) -> &Self {
        add(self.application_builder(), None, None);
        self
    }

    /// `UseExceptionHandler(errorHandlingPath)`: logs exceptions and answers
    /// with the endpoint at `path`, which can look up the
    /// [`ExceptionHandlerFeature`]. It should accept every method, because
    /// the request keeps its own.
    fn use_exception_handler_with_path(&self, path: impl Into<String>) -> &Self {
        self.use_exception_handler_with_options(ExceptionHandlerOptions {
            exception_handling_path: Some(path.into()),
            ..Default::default()
        })
    }

    /// `UseExceptionHandler(options)`
    fn use_exception_handler_with_options(&self, options: ExceptionHandlerOptions) -> &Self {
        add(self.application_builder(), Some(options), None);
        self
    }

    /// `UseExceptionHandler(app => ...)`: logs exceptions and answers with a
    /// pipeline of its own.
    ///
    /// ```
    /// use rustnet_aspnetcore_diagnostics::*;
    /// use rustnet_aspnetcore_http::*;
    ///
    /// fn configure(app: &impl IApplicationBuilder) {
    ///     app.use_exception_handler_with_branch(|error_app| {
    ///         error_app.run_terminal(|context| async move {
    ///             let failure = context.features().get::<ExceptionHandlerFeature>();
    ///             let path = failure.map(|failure| failure.path.clone()).unwrap_or_default();
    ///             context.response().write_async(format!("Sorry, {path} failed.")).await
    ///         });
    ///     });
    /// }
    /// ```
    fn use_exception_handler_with_branch(&self, configure: impl FnOnce(&ApplicationBuilder)) -> &Self {
        let branch = self.application_builder().branch();
        configure(&branch);
        add(self.application_builder(), Some(ExceptionHandlerOptions::default()), Some(branch));
        self
    }
}

impl<T: IApplicationBuilder + ?Sized> ExceptionHandlerExtensions for T {}

fn add(app: &ApplicationBuilder, given: Option<ExceptionHandlerOptions>, branch: Option<ApplicationBuilder>) {
    let rerouted = routing_branch(app);
    app.add(Box::new(move |next, services| {
        let mut options = given.map_or_else(|| options(services), Ok)?;
        if let Some(branch) = branch {
            options.exception_handler = Some(branch.build(services)?);
        }
        let path = options.exception_handling_path.as_deref().filter(|path| !path.is_empty()).map(PathString::new);
        if options.exception_handler.is_none() && path.is_some() {
            options.exception_handler = Some(rerouted.build_with(services, next.clone())?);
        }
        let problem_details = services.get_service::<dyn IProblemDetailsService>()?;
        if options.exception_handler.is_none() && problem_details.is_none() {
            return Err(Exception::invalid_operation(
                "An error occurred when configuring the exception handler middleware. Either the \
                 'exception_handling_path' or the 'exception_handler' option must be set for 'use_exception_handler()'. \
                 Alternatively, set one of them with 'services.add_exception_handler_options(|options| ...)' or generate \
                 'ProblemDetails' responses with 'services.add_problem_details()'.",
            ));
        }
        let middleware = Arc::new(Middleware {
            next,
            path,
            options,
            handlers: services.get_services()?,
            problem_details,
            logger: logger(services, "Microsoft.AspNetCore.Diagnostics.ExceptionHandlerMiddleware")?,
        });
        Ok(RequestDelegate::new(move |context: HttpContext| {
            let middleware = middleware.clone();
            async move {
                match middleware.next.invoke_catching_panics(context.clone()).await {
                    Ok(()) => Ok(()),
                    // Boxed to keep the future of successful requests small.
                    Err(error) => Box::pin(middleware.handle(context, error)).await,
                }
            }
        }))
    }));
}

/// `ExceptionHandlerMiddleware`
struct Middleware {
    next: RequestDelegate,
    path: Option<PathString>,
    options: ExceptionHandlerOptions,
    handlers: Vec<Arc<dyn ExceptionHandler>>,
    problem_details: Option<Arc<dyn IProblemDetailsService>>,
    logger: Arc<dyn ILogger>,
}

impl Middleware {
    async fn handle(&self, context: HttpContext, error: Exception) -> Result<()> {
        if client_left(&context, &error, &*self.logger)? {
            return Ok(());
        }
        if context.response().has_started() {
            log_warning!(
                self.logger,
                event_id = 2,
                "The response has already started, the error handler will not be executed."
            );
            self.log(&error);
            return Err(error);
        }

        let request = context.request();
        let original_path = request.path();
        if let Some(path) = &self.path {
            request.set_path(path.clone());
        }
        let handled = {
            let _services = self.options.create_scope_for_errors.then(|| context.use_new_request_services());
            catch_panics(Box::pin(self.respond(&context, &error, &original_path))).await
        };
        request.set_path(original_path);

        let handled_by = match handled {
            Ok(handled_by) => handled_by,
            Err(second) => {
                // The original exception matters more.
                log_error!(
                    self.logger,
                    exception = &second,
                    event_id = 3,
                    "An exception was thrown attempting to execute the error handler."
                );
                self.log(&error);
                return Err(error);
            }
        };
        let suppress = match &self.options.suppress_diagnostics_callback {
            Some(callback) => callback(&ExceptionHandlerSuppressDiagnosticsContext {
                http_context: &context,
                exception: &error,
                exception_handled_by: handled_by,
            }),
            None => handled_by == ExceptionHandledType::ExceptionHandlerService,
        };
        if !suppress {
            self.log(&error);
        }
        if handled_by != ExceptionHandledType::Unhandled
            || self.options.status_code_selector.is_some()
            || self.options.allow_status_code_404_response
            || context.response().status_code() != StatusCodes::STATUS_404_NOT_FOUND
        {
            return Ok(());
        }
        Err(Exception::invalid_operation(
            "The exception handler configured on ExceptionHandlerOptions produced a 404 status response. This \
             InvalidOperationException containing the original exception was thrown since this is often due to a \
             misconfigured exception_handling_path. If the exception handler is expected to return 404 status responses \
             then set allow_status_code_404_response to true.",
        )
        .with_inner(error))
    }

    async fn respond(
        &self,
        context: &HttpContext,
        error: &Exception,
        path: &PathString,
    ) -> Result<ExceptionHandledType> {
        let (request, response) = (context.request(), context.response());
        let endpoint = context.get_endpoint();
        let metadata = endpoint.as_ref().map(|endpoint| endpoint.metadata().clone());
        let feature = ExceptionHandlerFeature {
            error: error.clone(),
            path: path.value().to_owned(),
            endpoint,
            route_values: request.route_values(),
        };
        // An endpoint may have been selected already: start over.
        response.clear()?;
        forget_https_compression(context);
        context.set_endpoint(None);
        request.set_route_values(RouteValueDictionary::new());
        context.features().set(feature);
        response.set_status_code(
            self.options
                .status_code_selector
                .as_ref()
                .map_or(StatusCodes::STATUS_500_INTERNAL_SERVER_ERROR, |selector| selector(error)),
        )?;
        let starting = response.clone();
        response.on_starting(move || async move { clear_cache_headers(&starting) })?;

        for handler in &self.handlers {
            if handler.try_handle(context.clone(), error, context.request_aborted()).await? {
                return Ok(ExceptionHandledType::ExceptionHandlerService);
            }
        }
        if let Some(handler) = &self.options.exception_handler {
            handler.invoke(context.clone()).await?;
            // An empty response may come from a path that doesn't exist.
            if response.has_started() {
                return Ok(ExceptionHandledType::ExceptionHandlerDelegate);
            }
        } else if let Some(service) = &self.problem_details {
            let problem = ProblemDetails::new().with_status(response.status_code());
            let mut problem = ProblemDetailsContext::new(context.clone(), problem);
            problem.additional_metadata = metadata;
            problem.exception = Some(error.clone());
            if service.try_write_async(&mut problem).await? {
                return Ok(ExceptionHandledType::ProblemDetailsService);
            }
        }
        Ok(ExceptionHandledType::Unhandled)
    }

    fn log(&self, error: &Exception) {
        log_error!(
            self.logger,
            exception = error,
            event_id = 1,
            "An unhandled exception has occurred while executing the request."
        );
    }
}

/// An error must not be cached under the URL of the page that failed.
fn clear_cache_headers(response: &HttpResponse) -> Result<()> {
    let headers = response.headers();
    headers.set("Cache-Control", "no-cache,no-store")?;
    headers.set("Pragma", "no-cache")?;
    headers.set("Expires", "-1")?;
    headers.remove("ETag").map(drop)
}
