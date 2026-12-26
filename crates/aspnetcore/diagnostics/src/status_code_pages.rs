//! `UseStatusCodePages`

use crate::{options, routing_branch};
use rustnet_aspnetcore_http::{
    ApplicationBuilder, Endpoint, HttpContext, HttpTask, IApplicationBuilder, IProblemDetailsService, PathString,
    ProblemDetails, ProblemDetailsContext, QueryString, ReasonPhrases, RequestDelegate, RouteValueDictionary,
    forget_https_compression,
};
use rustnet_extensions_dependency_injection_abstractions::ServiceProviderExt;
use rustnet_system::{Result, string_format};
use std::fmt;
use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// `StatusCodeContext`: a response that has an error status and no body.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct StatusCodeContext {
    /// `HttpContext`
    pub http_context: HttpContext,
    /// `Options`
    pub options: Arc<StatusCodePagesOptions>,
    /// `Next`: the rest of the pipeline.
    pub next: RequestDelegate,
}

/// Writes the body of an error response.
pub type StatusCodePagesHandler = Arc<dyn Fn(StatusCodeContext) -> HttpTask + Send + Sync>;

/// `StatusCodePagesOptions`: configure it with
/// `services.configure::<StatusCodePagesOptions>(...)`.
#[derive(Clone)]
pub struct StatusCodePagesOptions {
    /// `HandleAsync`: writes the body. By default a [`ProblemDetails`] if
    /// `add_problem_details` was called and the client accepts it, else
    /// a line of text.
    pub handle_async: StatusCodePagesHandler,
    /// `CreateScopeForStatusCodePages`: whether the handler gets scoped
    /// services of its own.
    pub create_scope_for_status_code_pages: bool,
}

impl StatusCodePagesOptions {
    /// `new StatusCodePagesOptions { HandleAsync = handler }`
    pub fn new<F, Fut>(handler: F) -> Self
    where
        F: Fn(StatusCodeContext) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        Self {
            handle_async: Arc::new(move |context| Box::pin(handler(context))),
            create_scope_for_status_code_pages: false,
        }
    }
}

impl Default for StatusCodePagesOptions {
    fn default() -> Self {
        Self::new(write_default)
    }
}

impl fmt::Debug for StatusCodePagesOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StatusCodePagesOptions")
            .field("create_scope_for_status_code_pages", &self.create_scope_for_status_code_pages)
            .finish_non_exhaustive()
    }
}

async fn write_default(context: StatusCodeContext) -> Result<()> {
    let context = context.http_context;
    let response = context.response();
    let status_code = response.status_code();
    if let Some(service) = context.request_services().get_service::<dyn IProblemDetailsService>()? {
        let problem = ProblemDetails::new().with_status(status_code);
        if service.try_write_async(&mut ProblemDetailsContext::new(context, problem)).await? {
            return Ok(());
        }
    }
    let phrase = ReasonPhrases::get_reason_phrase(status_code);
    let separator = if phrase.is_empty() { "" } else { "; " };
    response.set_content_type("text/plain")?;
    // .NET's padding, which stops browsers from replacing short error pages.
    response.write_async(format!("Status Code: {status_code}{separator}{phrase}{:500}", "")).await
}

/// `IStatusCodePagesFeature`: turns status code pages off for one request.
///
/// ```
/// use rustnet_aspnetcore_diagnostics::StatusCodePagesFeature;
/// use rustnet_aspnetcore_http::HttpContext;
///
/// async fn bare_404(context: HttpContext) -> rustnet_system::Result<()> {
///     if let Some(pages) = context.features().get::<StatusCodePagesFeature>() {
///         pages.set_enabled(false);
///     }
///     context.response().set_status_code(404)
/// }
/// ```
#[derive(Debug)]
pub struct StatusCodePagesFeature {
    enabled: AtomicBool,
}

impl StatusCodePagesFeature {
    /// `Enabled`
    pub fn enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    /// `Enabled = value`
    pub fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::Relaxed);
    }
}

/// `[SkipStatusCodePages]`: leaves the responses of an endpoint alone:
/// `app.map_get(...).with_metadata(SkipStatusCodePages)`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SkipStatusCodePages;

fn skips(endpoint: Option<&Arc<Endpoint>>) -> bool {
    endpoint.is_some_and(|endpoint| endpoint.metadata().get_metadata::<SkipStatusCodePages>().is_some())
}

/// `IStatusCodeReExecuteFeature`: the original request, while
/// `use_status_code_pages_with_re_execute` runs the application again. Get
/// it with `context.features().get::<StatusCodeReExecuteFeature>()`.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct StatusCodeReExecuteFeature {
    /// `OriginalPathBase`
    pub original_path_base: String,
    /// `OriginalPath`
    pub original_path: String,
    /// `OriginalQueryString`: with its `?`, or `None` without a query.
    pub original_query_string: Option<String>,
    /// `OriginalStatusCode`
    pub original_status_code: u16,
    /// `Endpoint`: the original endpoint, if one was selected.
    pub endpoint: Option<Arc<Endpoint>>,
    /// `RouteValues`: the original route values.
    pub route_values: RouteValueDictionary,
}

/// `StatusCodePagesExtensions`: gives responses with a status code from 400
/// to 599 a body if they have none. Formats have `{0}` where the status code
/// goes.
pub trait StatusCodePagesExtensions: IApplicationBuilder {
    /// `UseStatusCodePages()`: with the options configured in the services,
    /// see [`StatusCodePagesOptions::handle_async`].
    fn use_status_code_pages(&self) -> &Self {
        add(self.application_builder(), None);
        self
    }

    /// `UseStatusCodePages(options)`
    fn use_status_code_pages_with_options(&self, options: StatusCodePagesOptions) -> &Self {
        add(self.application_builder(), Some(options));
        self
    }

    /// `UseStatusCodePages(async context => ...)`
    ///
    /// ```
    /// use rustnet_aspnetcore_diagnostics::*;
    /// use rustnet_aspnetcore_http::IApplicationBuilder;
    ///
    /// fn configure(app: &impl IApplicationBuilder) {
    ///     app.use_status_code_pages_with_handler(|context| async move {
    ///         let response = context.http_context.response();
    ///         response.write_async(format!("Error {}", response.status_code())).await
    ///     });
    /// }
    /// ```
    fn use_status_code_pages_with_handler<F, Fut>(&self, handler: F) -> &Self
    where
        F: Fn(StatusCodeContext) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        self.use_status_code_pages_with_options(StatusCodePagesOptions::new(handler))
    }

    /// `UseStatusCodePages(contentType, bodyFormat)`
    fn use_status_code_pages_with_format(
        &self,
        content_type: impl Into<String>,
        body_format: impl Into<String>,
    ) -> &Self {
        let (content_type, format): (Arc<str>, Arc<str>) = (content_type.into().into(), body_format.into().into());
        self.use_status_code_pages_with_handler(move |context| {
            let (content_type, format) = (content_type.clone(), format.clone());
            async move {
                let response = context.http_context.response();
                let body = string_format!(&format, response.status_code())?;
                response.set_content_type(&content_type)?;
                response.write_async(body).await
            }
        })
    }

    /// `UseStatusCodePages(app => ...)`: writes the body with a pipeline of
    /// its own.
    fn use_status_code_pages_with_branch(&self, configure: impl FnOnce(&ApplicationBuilder)) -> &Self {
        let app = self.application_builder();
        let branch = app.branch();
        configure(&branch);
        app.add(Box::new(move |next, services| {
            let branch = branch.build(services)?;
            let options = StatusCodePagesOptions::new(move |context| branch.invoke(context.http_context));
            Ok(middleware(next.clone(), next, options))
        }));
        self
    }

    /// `UseStatusCodePagesWithRedirects(locationFormat)`: redirects to
    /// another page. A location that starts with `~` is relative to the
    /// application's `PathBase`.
    fn use_status_code_pages_with_redirects(&self, location_format: impl Into<String>) -> &Self {
        let format: Arc<str> = location_format.into().into();
        self.use_status_code_pages_with_handler(move |context| {
            let context = context.http_context;
            let redirect = || {
                let response = context.response();
                let mut location = string_format!(&format, response.status_code())?;
                if let Some(rest) = location.strip_prefix('~') {
                    location = context.request().path_base().to_uri_component() + rest;
                }
                response.redirect(&location)
            };
            std::future::ready(redirect())
        })
    }

    /// `UseStatusCodePagesWithReExecute(pathFormat, queryFormat)`: writes the
    /// body by running the application again for another path. The status
    /// code stays unless the endpoint there sets one.
    ///
    /// ```
    /// use rustnet_aspnetcore_diagnostics::*;
    /// use rustnet_aspnetcore_http::IApplicationBuilder;
    ///
    /// fn configure(app: &impl IApplicationBuilder) {
    ///     app.use_status_code_pages_with_re_execute("/errors/{0}", None);
    /// }
    /// ```
    ///
    /// The endpoint should accept every method, because the request keeps
    /// its own. See also [`StatusCodeReExecuteFeature`].
    fn use_status_code_pages_with_re_execute(&self, path_format: &str, query_format: Option<&str>) -> &Self {
        add_re_execute(self.application_builder(), path_format, query_format, false);
        self
    }

    /// `UseStatusCodePagesWithReExecute(pathFormat, queryFormat,
    /// createScopeForStatusCodePages: true)`: the second run gets scoped
    /// services of its own.
    fn use_status_code_pages_with_re_execute_in_new_scope(
        &self,
        path_format: &str,
        query_format: Option<&str>,
    ) -> &Self {
        add_re_execute(self.application_builder(), path_format, query_format, true);
        self
    }
}

impl<T: IApplicationBuilder + ?Sized> StatusCodePagesExtensions for T {}

fn add(app: &ApplicationBuilder, given: Option<StatusCodePagesOptions>) {
    app.add(Box::new(move |next, services| {
        let options = given.map_or_else(|| options(services), Ok)?;
        Ok(middleware(next.clone(), next, options))
    }));
}

fn add_re_execute(app: &ApplicationBuilder, path_format: &str, query_format: Option<&str>, create_scope: bool) {
    let (path_format, query_format) = (Arc::<str>::from(path_format), query_format.map(Arc::<str>::from));
    let rerouted = routing_branch(app);
    app.add(Box::new(move |next, services| {
        let options = StatusCodePagesOptions {
            create_scope_for_status_code_pages: create_scope,
            ..StatusCodePagesOptions::new(move |context| re_execute(context, path_format.clone(), query_format.clone()))
        };
        let again = rerouted.build_with(services, next.clone())?;
        Ok(middleware(next, again, options))
    }));
}

async fn re_execute(context: StatusCodeContext, path_format: Arc<str>, query_format: Option<Arc<str>>) -> Result<()> {
    let StatusCodeContext { http_context: context, next, .. } = context;
    let request = context.request();
    let status_code = context.response().status_code();
    let path = string_format!(&path_format, status_code)?;
    let query = match query_format {
        Some(format) => string_format!(&format, status_code)?,
        None => String::new(),
    };
    let (original_path, original_query) = (request.path(), request.query_string());
    context.features().set(StatusCodeReExecuteFeature {
        original_path_base: request.path_base().value().to_owned(),
        original_path: original_path.value().to_owned(),
        original_query_string: original_query.has_value().then(|| original_query.value().to_owned()),
        original_status_code: status_code,
        endpoint: context.get_endpoint(),
        route_values: request.route_values(),
    });
    // The request must be routed again.
    context.set_endpoint(None);
    request.set_route_values(RouteValueDictionary::new());
    request.set_path(PathString::new(&path));
    request.set_query_string(&QueryString::new(&query));
    let result = next.invoke_catching_panics(context.clone()).await;
    request.set_query_string(&original_query);
    request.set_path(original_path);
    context.features().remove::<StatusCodeReExecuteFeature>();
    result
}

/// `StatusCodePagesMiddleware`: `next` handles the request, and `again` is
/// what the options' handler sees as the rest of the pipeline.
fn middleware(next: RequestDelegate, again: RequestDelegate, options: StatusCodePagesOptions) -> RequestDelegate {
    let options = Arc::new(options);
    RequestDelegate::new(move |context: HttpContext| {
        let (next, again, options) = (next.clone(), again.clone(), options.clone());
        async move {
            let endpoint = context.get_endpoint();
            let feature = StatusCodePagesFeature { enabled: AtomicBool::new(!skips(endpoint.as_ref())) };
            context.features().set(feature);
            // Middleware that runs its own pages inside this one replaces it.
            let feature = context.features().get::<StatusCodePagesFeature>();
            next.invoke(context.clone()).await?;
            if !needs_body(&context) || feature.is_some_and(|feature| !feature.enabled()) {
                return Ok(());
            }
            if endpoint.is_none() && skips(context.get_endpoint().as_ref()) {
                return Ok(());
            }
            forget_https_compression(&context);
            let _services = options.create_scope_for_status_code_pages.then(|| context.use_new_request_services());
            let handler = options.handle_async.clone();
            handler(StatusCodeContext { http_context: context, options, next: again }).await
        }
    })
}

fn needs_body(context: &HttpContext) -> bool {
    let response = context.response();
    (400..600).contains(&response.status_code())
        && !response.has_started()
        && response.content_length().is_none()
        && response.content_type().is_none_or(|content_type| content_type.is_empty())
}
