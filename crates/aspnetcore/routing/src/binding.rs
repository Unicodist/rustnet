//! Endpoint handlers and the binding of their parameters.

use rustnet_aspnetcore_http::values::from_route;
use rustnet_aspnetcore_http::{
    BadHttpRequestExceptionExt, ClaimsPrincipal, ConnectionInfo, HttpContext, HttpRequest, HttpResponse, IResult,
    QueryCollection, RequestBody, RequestDelegate, Results, RouteValueDictionary, StatusCodes,
    bad_http_request_exception,
};
use rustnet_extensions_dependency_injection_abstractions::{
    FromServiceProvider, IServiceProvider, ServiceIdentifier, ServiceInstance, ServiceProviderExt,
};
use rustnet_extensions_logging_abstractions::{ILoggerFactory, Logger, log_debug};
use rustnet_extensions_options::IOptions;
use rustnet_system::{Exception, Result};
use rustnet_threading::CancellationToken;
use serde::de::DeserializeOwned;
use std::borrow::Cow;
use std::future::Future;
use std::ops::{Deref, DerefMut};
use std::sync::Arc;

use crate::endpoints::RouteParameterNames;
use crate::filters::{self, EndpointArguments, EndpointBuild, EndpointFilterDelegate, EndpointParameter};

/// `RouteHandlerOptions`: configure it with
/// `services.configure::<RouteHandlerOptions>(...)`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RouteHandlerOptions {
    /// `ThrowOnBadRequest`: whether a request whose parameters don't bind
    /// throws a `BadHttpRequestException`, for the exception handler or the
    /// developer exception page to show, instead of getting an empty 400
    /// response. `WebApplication` turns it on in Development.
    ///
    /// The exception handler answers with status 500 unless its
    /// `status_code_selector` says otherwise.
    pub throw_on_bad_request: bool,
}

/// What a handler's parameters are bound from: the request, and how far
/// binding has come.
pub struct ParameterBinder<'a> {
    context: &'a HttpContext,
    next_route_parameter: usize,
    /// The body has a content type no parameter accepts, which .NET finds
    /// out while routing: always a 415 response, never an exception.
    unsupported_media_type: bool,
}

impl<'a> ParameterBinder<'a> {
    #[doc(hidden)]
    pub fn new(context: &'a HttpContext) -> Self {
        Self { context, next_route_parameter: 0, unsupported_media_type: false }
    }

    /// The request.
    pub fn http_context(&self) -> &'a HttpContext {
        self.context
    }

    fn route<T: DeserializeOwned>(&mut self) -> Result<T> {
        let endpoint = self.context.get_endpoint();
        let names = endpoint.as_ref().and_then(|endpoint| endpoint.metadata().get_metadata::<RouteParameterNames>());
        let next = &mut self.next_route_parameter;
        self.context.request().with_route_values(|values| {
            let parameters: Vec<_> = match names {
                Some(names) => names.0.iter().map(|name| (&**name, values.get(name))).collect(),
                None => values.iter().map(|(name, value)| (name, Some(value))).collect(),
            };
            from_route(&parameters, next)
        })
    }
}

/// `IBindableFromHttpContext<TSelf>`: a type that can be a parameter of an
/// endpoint handler.
///
/// | Parameter | .NET |
/// |---|---|
/// | [`FromRoute<T>`] | a parameter named in the route, `[FromRoute]` |
/// | [`FromQuery<T>`] | `[FromQuery]` parameters |
/// | [`FromHeader<T>`] | `[FromHeader]` parameters |
/// | [`FromBody<T>`], `Option<FromBody<T>>` | a JSON body, `[FromBody]` |
/// | `Arc<T>`, `Option<Arc<T>>`, `Vec<Arc<T>>`, [`Logger<T>`] | services from the container |
/// | [`FromServices<T>`] | anything else the container can inject, `[FromServices]` |
/// | [`HttpContext`], [`HttpRequest`], [`HttpResponse`], [`CancellationToken`] (`RequestAborted`), [`RequestBody`] | the same |
/// | [`ClaimsPrincipal`] | the same: `HttpContext.User` |
/// | [`QueryCollection`], [`RouteValueDictionary`], [`ConnectionInfo`] | properties of the request |
///
/// Implement it for your own types. Fail with
/// [`bad_http_request_exception`] to answer with a 400 response instead of
/// running the handler:
///
/// ```
/// use rustnet_aspnetcore_http::bad_http_request_exception;
/// use rustnet_aspnetcore_routing::{IBindableFromHttpContext, ParameterBinder};
///
/// struct TenantId(String);
///
/// impl IBindableFromHttpContext for TenantId {
///     async fn bind_async(binder: &mut ParameterBinder<'_>) -> rustnet_system::Result<Self> {
///         match binder.http_context().request().headers().get("X-Tenant") {
///             Some(tenant) => Ok(Self(tenant)),
///             None => Err(bad_http_request_exception("X-Tenant is required.", 400)),
///         }
///     }
/// }
/// ```
#[diagnostic::on_unimplemented(
    message = "`{Self}` cannot be a parameter of an endpoint handler",
    label = "not bindable from a request",
    note = "use FromRoute<T>, FromQuery<T>, FromHeader<T>, FromBody<T>, a service (Arc<T>), HttpContext, or implement IBindableFromHttpContext"
)]
pub trait IBindableFromHttpContext: Sized + Send {
    /// Whether binding reads the request body, which only one parameter can.
    const READS_BODY: bool = false;

    /// Whether the body is JSON.
    #[doc(hidden)]
    const READS_JSON: bool = false;

    /// `BindAsync(context, parameter)`
    fn bind_async(binder: &mut ParameterBinder<'_>) -> impl Future<Output = Result<Self>> + Send;
}

macro_rules! wrapper {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
        pub struct $name<T>(pub T);

        impl<T> Deref for $name<T> {
            type Target = T;
            fn deref(&self) -> &T {
                &self.0
            }
        }

        impl<T> DerefMut for $name<T> {
            fn deref_mut(&mut self) -> &mut T {
                &mut self.0
            }
        }
    };
}

wrapper! {
    /// `[FromRoute]`: route values.
    ///
    /// Rust can't see the names of a handler's parameters, so simple types
    /// take the route's parameters **in order**; a `serde` struct takes them
    /// by name.
    ///
    /// ```
    /// use rustnet_aspnetcore_routing::*;
    ///
    /// #[derive(serde::Deserialize)]
    /// struct Line { order: u32, line: u32 }
    ///
    /// fn configure(app: &impl IEndpointRouteBuilder) {
    ///     app.map_get("/orders/{order}", |FromRoute(order): FromRoute<u32>| format!("order {order}"));
    ///     app.map_get(
    ///         "/orders/{order}/{line}",
    ///         |FromRoute(order): FromRoute<u32>, FromRoute(line): FromRoute<u32>| format!("{order}, {line}"),
    ///     );
    ///     app.map_get("/v2/orders/{order}/{line}", |FromRoute(Line { order, line })| format!("{order}, {line}"));
    /// }
    /// ```
    ///
    /// `Option<T>` is `None` for an optional parameter (`{format?}`) that
    /// is missing. A value that doesn't parse is a 400 response; use a
    /// constraint (`{order:int}`) to make it a 404.
    FromRoute
}

wrapper! {
    /// `[FromQuery]`: the query string as a `serde` struct, whose fields are
    /// the parameters (as with `[AsParameters]`). Names ignore case.
    ///
    /// ```
    /// use rustnet_aspnetcore_routing::*;
    ///
    /// #[derive(serde::Deserialize)]
    /// struct Paging {
    ///     page: Option<u32>,
    ///     #[serde(default)]
    ///     tag: Vec<String>,
    /// }
    ///
    /// fn configure(app: &impl IEndpointRouteBuilder) {
    ///     // GET /todos?page=2&tag=home&tag=garden
    ///     app.map_get("/todos", |FromQuery(paging): FromQuery<Paging>| {
    ///         format!("page {} of {}", paging.page.unwrap_or(1), paging.tag.join(" and "))
    ///     });
    /// }
    /// ```
    FromQuery
}

wrapper! {
    /// `[FromHeader]`: the headers as a `serde` struct, whose field
    /// `user_agent` is the `User-Agent` header.
    FromHeader
}

wrapper! {
    /// `[FromBody]`: the JSON body. The response is 415 when the content
    /// type isn't JSON and 400 when the body is missing or isn't a valid
    /// `T`. `Option<FromBody<T>>` is `None` when there is no body.
    FromBody
}

wrapper! {
    /// `[FromServices]`: a value the container injects, for types without a
    /// binding of their own.
    FromServices
}

impl<T: DeserializeOwned + Send> IBindableFromHttpContext for FromRoute<T> {
    async fn bind_async(binder: &mut ParameterBinder<'_>) -> Result<Self> {
        binder.route().map(Self)
    }
}

impl<T: DeserializeOwned + Send> IBindableFromHttpContext for FromQuery<T> {
    async fn bind_async(binder: &mut ParameterBinder<'_>) -> Result<Self> {
        binder.context.request().query().bind().map(Self)
    }
}

impl<T: DeserializeOwned + Send> IBindableFromHttpContext for FromHeader<T> {
    async fn bind_async(binder: &mut ParameterBinder<'_>) -> Result<Self> {
        binder.context.request().bind_headers().map(Self)
    }
}

async fn read_body<T: DeserializeOwned>(binder: &mut ParameterBinder<'_>) -> Result<Option<T>> {
    let request = binder.context.request();
    let body = request.body();
    let content_type = request.content_type();
    // Without a content type, only a body needs one.
    if !request.has_json_content_type() && (content_type.is_some() || body.can_have_body()) {
        binder.unsupported_media_type = content_type.is_some();
        return Err(bad_http_request_exception(
            format!("Expected a supported JSON media type but got \"{}\".", content_type.unwrap_or_default()),
            StatusCodes::STATUS_415_UNSUPPORTED_MEDIA_TYPE,
        ));
    }
    if !body.can_have_body() {
        return Ok(None);
    }
    let json = body.read_to_end_async().await?;
    if json.is_empty() {
        return Ok(None);
    }
    serde_json::from_slice(json.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&json)).map(Some).map_err(|error| {
        bad_http_request_exception(
            format!(
                "Failed to read parameter \"{}\" from the request body as JSON: {error}",
                std::any::type_name::<T>()
            ),
            StatusCodes::STATUS_400_BAD_REQUEST,
        )
    })
}

impl<T: DeserializeOwned + Send> IBindableFromHttpContext for FromBody<T> {
    const READS_BODY: bool = true;
    const READS_JSON: bool = true;

    async fn bind_async(binder: &mut ParameterBinder<'_>) -> Result<Self> {
        read_body(binder).await?.map(Self).ok_or_else(|| {
            bad_http_request_exception(
                format!("The parameter \"{}\" needs a body but no body was provided.", std::any::type_name::<T>()),
                StatusCodes::STATUS_400_BAD_REQUEST,
            )
        })
    }
}

impl<T: DeserializeOwned + Send> IBindableFromHttpContext for Option<FromBody<T>> {
    const READS_BODY: bool = true;
    const READS_JSON: bool = true;

    async fn bind_async(binder: &mut ParameterBinder<'_>) -> Result<Self> {
        Ok(read_body(binder).await?.map(FromBody))
    }
}

impl IBindableFromHttpContext for RequestBody {
    const READS_BODY: bool = true;

    async fn bind_async(binder: &mut ParameterBinder<'_>) -> Result<Self> {
        Ok(binder.context.request().body())
    }
}

impl<T: FromServiceProvider> IBindableFromHttpContext for FromServices<T> {
    async fn bind_async(binder: &mut ParameterBinder<'_>) -> Result<Self> {
        T::from_service_provider(binder.context.request_services()).map(Self)
    }
}

macro_rules! services {
    ($($service:ty),*) => {
        $(impl<T: ?Sized + Send + Sync + 'static> IBindableFromHttpContext for $service {
            async fn bind_async(binder: &mut ParameterBinder<'_>) -> Result<Self> {
                Self::from_service_provider(binder.context.request_services())
            }
        })*
    };
}
services!(Arc<T>, Option<Arc<T>>, Vec<Arc<T>>, Logger<T>);

macro_rules! from_context {
    ($($t:ty => |$context:ident| $value:expr;)*) => {
        $(impl IBindableFromHttpContext for $t {
            async fn bind_async(binder: &mut ParameterBinder<'_>) -> Result<Self> {
                let $context = binder.context;
                Ok($value)
            }
        })*
    };
}
from_context! {
    HttpContext => |context| context.clone();
    HttpRequest => |context| context.request();
    HttpResponse => |context| context.response();
    CancellationToken => |context| context.request_aborted();
    QueryCollection => |context| context.request().query();
    ClaimsPrincipal => |context| context.user();
    RouteValueDictionary => |context| context.request().route_values();
    ConnectionInfo => |context| ConnectionInfo::clone(&context.connection());
}

/// A function that can handle an endpoint: up to twelve parameters that
/// [bind](IBindableFromHttpContext) from the request, returning an
/// [`IResult`], either directly or from an `async` function.
///
/// `Marker` only tells the kinds of function apart; the compiler infers it.
#[diagnostic::on_unimplemented(
    message = "this function cannot handle an endpoint",
    label = "not an endpoint handler",
    note = "a handler takes up to 12 parameters (FromRoute<T>, FromQuery<T>, FromBody<T>, Arc<T> services, HttpContext, ...), each with its type written out, and returns text, `Json(value)`, a value from `Results`, or a `Result` of one of them",
    note = "an async handler's future must be `Send`: don't hold an `Rc` or a lock guard across an `.await`"
)]
pub trait IRouteHandler<Marker>: Send + Sync + 'static {
    /// How many parameters read the request body.
    #[doc(hidden)]
    const BODY_PARAMETERS: usize;

    /// Whether the endpoint reads or returns JSON.
    #[doc(hidden)]
    const JSON: bool;

    /// `RequestDelegateFactory.Create(handler)`
    fn into_request_delegate(self) -> RequestDelegate
    where
        Self: Sized,
    {
        Arc::new(self).create_request_delegate(&EndpointBuild { services: &NoServices, filters: Vec::new() })
    }

    /// The delegate with the endpoint's filters.
    #[doc(hidden)]
    fn create_request_delegate(self: Arc<Self>, build: &EndpointBuild<'_>) -> RequestDelegate;
}

/// Marks functions that return their result directly.
pub struct SyncHandler;
/// Marks `async` functions.
pub struct AsyncHandler;

/// The container of an endpoint that is built without an application.
pub(crate) struct NoServices;

impl IServiceProvider for NoServices {
    fn resolve(&self, _: &ServiceIdentifier) -> Result<Option<Cow<'_, ServiceInstance>>> {
        Ok(None)
    }

    fn resolve_all(&self, _: &ServiceIdentifier) -> Result<Vec<ServiceInstance>> {
        Ok(Vec::new())
    }

    fn is_service(&self, _: &ServiceIdentifier) -> bool {
        false
    }
}

/// The delegate of the handler `$handler`. `$call` is its result.
macro_rules! request_delegate {
    ($handler:ident, $build:ident, [$($parameter:ident)*], $call:expr) => {{
        if $build.has_filters() {
            let handler = EndpointFilterDelegate::new(move |context| {
                let $handler = $handler.clone();
                async move {
                    if context.is_refused() {
                        return Ok(Results::empty());
                    }
                    let mut arguments = context.arguments.into_values();
                    $(let $parameter = arguments.next::<$parameter>()?;)*
                    $call.into_http_result()
                }
            });
            let filters = $build.filter(&[$(EndpointParameter::of::<$parameter>()),*], handler);
            return RequestDelegate::new(move |context| {
                let filters = filters.clone();
                async move {
                    let mut arguments = EndpointArguments::with_capacity(0 $(+ { stringify!($parameter); 1 })*);
                    let mut binder = ParameterBinder::new(&context);
                    $(match $parameter::bind_async(&mut binder).await {
                        Ok(value) => arguments.push(value),
                        Err(error) => return refuse(&binder, error),
                    })*
                    filters::run(filters, context, arguments).await
                }
            });
        }
        RequestDelegate::new(move |context| {
            let $handler = $handler.clone();
            async move {
                let mut binder = ParameterBinder::new(&context);
                $(let $parameter = match $parameter::bind_async(&mut binder).await {
                    Ok(value) => value,
                    Err(error) => return refuse(&binder, error),
                };)*
                let result = $call;
                result.execute_async(context).await
            }
        })
    }};
}

macro_rules! handlers {
    ($($parameter:ident)*) => {
        #[allow(non_snake_case, unused_mut, unused_variables)]
        impl<Handler, Returned, $($parameter,)*> IRouteHandler<(SyncHandler, $($parameter,)*)> for Handler
        where
            Handler: Fn($($parameter,)*) -> Returned + Send + Sync + 'static,
            Returned: IResult + 'static,
            $($parameter: IBindableFromHttpContext + 'static,)*
        {
            const BODY_PARAMETERS: usize = 0 $(+ $parameter::READS_BODY as usize)*;
            const JSON: bool = Returned::IS_JSON $(|| $parameter::READS_JSON)*;

            fn create_request_delegate(self: Arc<Self>, build: &EndpointBuild<'_>) -> RequestDelegate {
                let handler = self;
                request_delegate!(handler, build, [$($parameter)*], handler($($parameter,)*))
            }
        }

        #[allow(non_snake_case, unused_mut, unused_variables)]
        impl<Handler, Returned, $($parameter,)*> IRouteHandler<(AsyncHandler, $($parameter,)*)> for Handler
        where
            Handler: Fn($($parameter,)*) -> Returned + Send + Sync + 'static,
            Returned: Future<Output: IResult + 'static> + Send + 'static,
            $($parameter: IBindableFromHttpContext + 'static,)*
        {
            const BODY_PARAMETERS: usize = 0 $(+ $parameter::READS_BODY as usize)*;
            const JSON: bool = <Returned::Output as IResult>::IS_JSON $(|| $parameter::READS_JSON)*;

            fn create_request_delegate(self: Arc<Self>, build: &EndpointBuild<'_>) -> RequestDelegate {
                let handler = self;
                request_delegate!(handler, build, [$($parameter)*], handler($($parameter,)*).await)
            }
        }
    };
}

handlers!();
handlers!(A);
handlers!(A B);
handlers!(A B C);
handlers!(A B C D);
handlers!(A B C D E);
handlers!(A B C D E F);
handlers!(A B C D E F G);
handlers!(A B C D E F G H);
handlers!(A B C D E F G H I);
handlers!(A B C D E F G H I J);
handlers!(A B C D E F G H I J K);
handlers!(A B C D E F G H I J K L);

/// Answers a request whose parameters didn't bind: the client's mistake
/// gets its status code, anything else is thrown.
/// With `ThrowOnBadRequest`, everything is.
fn refuse(binder: &ParameterBinder<'_>, error: Exception) -> Result<()> {
    let Some(status_code) = error.bad_request_status_code() else { return Err(error) };
    let context = binder.context;
    if !binder.unsupported_media_type {
        let options = context.request_services().get_service::<dyn IOptions<RouteHandlerOptions>>()?;
        if options.map(|options| options.value()).transpose()?.is_some_and(|options| options.throw_on_bad_request) {
            return Err(error);
        }
    }
    if let Ok(Some(loggers)) = context.request_services().get_service::<dyn ILoggerFactory>() {
        let logger = loggers.create_logger("Microsoft.AspNetCore.Http.RequestDelegateFactory");
        log_debug!(logger, event_id = 3, "{Message}", error.message());
    }
    context.response().set_status_code(status_code)
}
