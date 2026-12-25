//! Running an action: binding its parameters and answering for it.

// Most of this is for what the macro writes, and hidden from the docs.
#![allow(missing_docs)]
// `bind` has to say that its future is `Send`, because the compiler can't tell
// in the caller's `async` block that one is if a type in it has a lifetime, as
// `&'static str` does (rust-lang/rust#110338).
#![allow(clippy::manual_async_fn)]

use crate::ApiBehaviorOptions;
use crate::shape::{Kind, Shape, shape_of};
use rustnet_aspnetcore_http::values::{BindFailure, ValueSource, from_fields, from_values};
use rustnet_aspnetcore_http::{
    BadHttpRequestExceptionExt, HttpContext, HttpResult, HttpValidationProblemDetails, IResult, ProblemDetails,
    QueryCollection, Results, StatusCodes, object_result,
};
use rustnet_aspnetcore_routing::{
    ArgumentValues, EndpointArguments, EndpointParameter, IBindableFromHttpContext, ParameterBinder,
};
use rustnet_extensions_dependency_injection_abstractions::{FromServiceProvider, ServiceProviderExt};
use rustnet_extensions_logging_abstractions::{ILoggerFactory, log_debug};
use rustnet_extensions_options::IOptions;
use rustnet_system::{Exception, Result};
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::future::Future;
use std::marker::PhantomData;
use std::sync::Arc;

/// `BindingSource`: where the value of a parameter comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum BindingSource {
    /// `Path`: the route.
    Path,
    /// `Query`: the query string.
    Query,
    /// `Header`: the headers.
    Header,
    /// `Body`: the JSON body.
    Body,
    /// `Services`: the container.
    Services,
    /// `Custom`: the type says so itself
    /// ([`IBindableFromHttpContext`]), such as `Arc<T>` and `HttpContext`.
    Custom,
}

/// `ControllerParameterDescriptor`
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ParameterDescriptor {
    /// The name in the request, which `BindingInfo.BinderModelName` or the
    /// parameter's own name gives.
    pub name: &'static str,
    /// `Name`: the parameter's own name, which is its key in
    /// [`ActionArguments`](crate::ActionArguments). Empty for a pattern.
    pub argument_name: &'static str,
    /// `BindingInfo.BindingSource`
    pub binding_source: BindingSource,
    /// Whether the request may leave it out.
    pub is_optional: bool,
    reads_body: bool,
    kind: Kind,
}

/// `ControllerActionDescriptor`: the action behind an endpoint, in its
/// metadata as an `Arc<ActionDescriptor>`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ActionDescriptor {
    /// `ControllerName`: `Todos` for `TodosController`.
    pub controller_name: &'static str,
    /// `ActionName`: `GetAll` for `get_all`, unless `#[action_name]` says
    /// otherwise.
    pub action_name: &'static str,
    /// `ControllerTypeInfo`: the path of the controller's type.
    pub controller_type_name: &'static str,
    /// `MethodInfo.Name`: the function.
    pub method_name: &'static str,
    /// `Parameters`
    pub parameters: Vec<ParameterDescriptor>,
}

impl ActionDescriptor {
    #[doc(hidden)]
    pub fn new<C: crate::IController>(
        action_name: &'static str,
        method_name: &'static str,
        parameters: Vec<ParameterDescriptor>,
    ) -> Self {
        Self {
            controller_name: C::CONTROLLER_NAME,
            action_name,
            controller_type_name: std::any::type_name::<C>(),
            method_name,
            parameters,
        }
    }

    /// `DisplayName`
    pub fn display_name(&self) -> String {
        format!("{}::{}", self.controller_type_name, self.method_name)
    }

    /// Fails if more than one parameter reads the body.
    pub(crate) fn check(&self) -> Result<()> {
        let body: Vec<_> = self.parameters.iter().filter(|p| p.reads_body).map(|p| p.name).collect();
        if body.len() < 2 {
            return Ok(());
        }
        Err(Exception::invalid_operation(format!(
            "Action '{}' has more than one parameter that was specified or inferred as bound from request body. \
             Only one parameter per action may be bound from body. Inspect the following parameters, and use \
             #[from_query] to specify bound from query, #[from_route] to specify bound from route, and #[from_body] \
             for parameters to be bound from body: {}",
            self.display_name(),
            body.join(", ")
        )))
    }
}

/// A type, for the macro to ask how it binds: `(&Parameter::<T>::NEW).via()`
/// prefers a type that binds itself, and otherwise treats it as a value.
#[derive(Debug)]
pub struct Parameter<T>(PhantomData<fn() -> T>);

impl<T> Parameter<T> {
    pub const NEW: Self = Self(PhantomData);
}

pub trait ViaBindable {
    fn via(&self) -> Bindable {
        Bindable
    }
}
impl<T: IBindableFromHttpContext> ViaBindable for Parameter<T> {}

pub trait ViaValue {
    fn via(&self) -> Value {
        Value
    }
}
impl<T> ViaValue for &Parameter<T> {}

/// A value the request sends as text or JSON.
#[diagnostic::on_unimplemented(
    message = "`{Self}` cannot be a parameter of an action",
    label = "not bindable from a request",
    note = "derive `serde::Deserialize` for a value the client sends, use a service (`Arc<T>`), `HttpContext`, or implement `IBindableFromHttpContext`"
)]
pub trait ActionValue: DeserializeOwned + Send {}
impl<T: DeserializeOwned + Send> ActionValue for T {}

/// Binds with [`IBindableFromHttpContext`].
#[derive(Debug, Clone, Copy)]
pub struct Bindable;
/// Binds from the route, query string, headers or body.
#[derive(Debug, Clone, Copy)]
pub struct Value;
/// `[FromServices]`
#[derive(Debug, Clone, Copy)]
pub struct Service;

impl Bindable {
    pub fn describe<T: IBindableFromHttpContext>(
        self,
        name: &'static str,
        argument_name: &'static str,
        _source: Option<BindingSource>,
    ) -> ParameterDescriptor {
        ParameterDescriptor {
            name,
            argument_name,
            binding_source: BindingSource::Custom,
            is_optional: false,
            reads_body: T::READS_BODY,
            kind: Kind::Simple,
        }
    }

    pub fn bind<T: IBindableFromHttpContext>(
        self,
        arguments: &mut Binding<'_>,
        index: usize,
        _default: Option<fn() -> T>,
    ) -> impl Future<Output = Result<Option<T>>> + Send {
        async move {
            let error = match T::bind_async(&mut arguments.binder).await {
                Ok(value) => return Ok(Some(value)),
                Err(error) => error,
            };
            match error.bad_request_status_code() {
                Some(StatusCodes::STATUS_400_BAD_REQUEST) => {
                    arguments.add_error(arguments.action.parameters[index].name, &error.message());
                }
                Some(StatusCodes::STATUS_415_UNSUPPORTED_MEDIA_TYPE) => arguments.unsupported_media_type = true,
                _ => return Err(error),
            }
            Ok(None)
        }
    }
}

impl Value {
    /// `source` is where an attribute or the route says it comes from.
    pub fn describe<T: ActionValue>(
        self,
        name: &'static str,
        argument_name: &'static str,
        source: Option<BindingSource>,
    ) -> ParameterDescriptor {
        let Shape { kind, optional } = shape_of::<T>();
        let binding_source = source.unwrap_or(match kind {
            Kind::Simple => BindingSource::Query,
            Kind::Collection | Kind::Object | Kind::Any => BindingSource::Body,
        });
        ParameterDescriptor {
            name,
            argument_name,
            binding_source,
            is_optional: optional,
            reads_body: binding_source == BindingSource::Body,
            kind,
        }
    }

    pub fn bind<T: ActionValue>(
        self,
        arguments: &mut Binding<'_>,
        index: usize,
        default: Option<fn() -> T>,
    ) -> impl Future<Output = Result<Option<T>>> + Send {
        async move {
            let action = arguments.action;
            let parameter = &action.parameters[index];
            match parameter.binding_source {
                BindingSource::Body => arguments.bind_body(parameter, default).await,
                _ => arguments.bind_value(parameter, default),
            }
        }
    }
}

impl Service {
    pub fn describe<T: FromServiceProvider>(
        self,
        name: &'static str,
        argument_name: &'static str,
        _source: Option<BindingSource>,
    ) -> ParameterDescriptor {
        ParameterDescriptor {
            name,
            argument_name,
            binding_source: BindingSource::Services,
            is_optional: false,
            reads_body: false,
            kind: Kind::Simple,
        }
    }

    pub fn bind<T: FromServiceProvider>(
        self,
        arguments: &mut Binding<'_>,
        _index: usize,
        _default: Option<fn() -> T>,
    ) -> impl Future<Output = Result<Option<T>>> + Send {
        async move { T::from_service_provider(arguments.context.request_services()).map(Some) }
    }
}

/// A request for an action, whose parameters are to be bound.
#[derive(Debug)]
pub struct ActionRequest {
    pub context: HttpContext,
    action: Arc<ActionDescriptor>,
}

impl ActionRequest {
    pub(crate) fn new(context: HttpContext, action: Arc<ActionDescriptor>) -> Self {
        Self { context, action }
    }

    /// Starts to bind the parameters.
    pub fn binding(&self) -> Binding<'_> {
        Binding {
            context: &self.context,
            action: &self.action,
            binder: ParameterBinder::new(&self.context),
            query: None,
            errors: Vec::new(),
            unsupported_media_type: false,
        }
    }
}

/// The parameters of an action while they bind. Like .NET, all of them do, so
/// that the response lists everything that is wrong.
#[doc(hidden)]
pub struct Binding<'a> {
    context: &'a HttpContext,
    action: &'a ActionDescriptor,
    binder: ParameterBinder<'a>,
    query: Option<QueryCollection>,
    errors: Vec<(String, String)>,
    unsupported_media_type: bool,
}

impl<'a> Binding<'a> {
    fn add_error(&mut self, name: &str, message: &str) {
        self.errors.push((name.to_owned(), message.to_owned()));
    }

    fn add_required(&mut self, name: &str) {
        self.add_error(name, &format!("The {name} field is required."));
    }

    fn add_failure(&mut self, parameter: &str, failure: BindFailure) -> Result<()> {
        match failure {
            BindFailure::Missing { name } => self.add_required(&name),
            BindFailure::Invalid { name, value } if value.trim().is_empty() => {
                self.add_error(&name, &format!("The value '{value}' is invalid."));
            }
            BindFailure::Invalid { name, value } => {
                self.add_error(&name, &format!("The value '{value}' is not valid."));
            }
            BindFailure::Refused(message) => self.add_error(parameter, &message),
            BindFailure::Unsupported(error) => return Err(error),
        }
        Ok(())
    }

    fn bind_value<T: ActionValue>(
        &mut self,
        parameter: &ParameterDescriptor,
        default: Option<fn() -> T>,
    ) -> Result<Option<T>> {
        let request = self.context.request();
        let bound = match parameter.binding_source {
            BindingSource::Path if parameter.kind == Kind::Object => {
                request.with_route_values(|values| bind_fields(ValueSource::Route, parameter, default, values.iter()))
            }
            BindingSource::Path => request.with_route_values(|values| {
                bind_named(ValueSource::Route, parameter, values.get(parameter.name).as_slice(), default)
            }),
            BindingSource::Header if parameter.kind == Kind::Object => {
                let headers = request.headers().to_vec();
                bind_fields(
                    ValueSource::Header,
                    parameter,
                    default,
                    headers.iter().map(|(n, v)| (n.as_str(), v.as_str())),
                )
            }
            BindingSource::Header => {
                let headers = request.headers();
                let mut values = headers.get_values(parameter.name);
                if values.is_empty() && parameter.name.contains('_') {
                    values = headers.get_values(&parameter.name.replace('_', "-"));
                }
                let values: Vec<&str> = values.iter().map(String::as_str).collect();
                bind_named(ValueSource::Header, parameter, &values, default)
            }
            _ => {
                let query = self.query.get_or_insert_with(|| request.query());
                if parameter.kind == Kind::Object {
                    bind_fields(ValueSource::Query, parameter, default, query.iter())
                } else {
                    bind_named(ValueSource::Query, parameter, &query.get_values(parameter.name), default)
                }
            }
        };
        match bound {
            Ok(value) => Ok(Some(value)),
            Err(failure) => self.add_failure(parameter.name, failure).map(|()| None),
        }
    }

    async fn bind_body<T: ActionValue>(
        &mut self,
        parameter: &ParameterDescriptor,
        default: Option<fn() -> T>,
    ) -> Result<Option<T>> {
        let request = self.context.request();
        let body = request.body();
        let may_be_empty = parameter.is_optional || default.is_some();
        if !request.has_json_content_type() && (body.can_have_body() || !may_be_empty) {
            self.unsupported_media_type = true;
            return Ok(None);
        }
        let json = if body.can_have_body() { body.read_to_end_async().await? } else { Default::default() };
        let json = json.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&json);
        if json.is_empty() {
            if let Some(default) = default {
                return Ok(Some(default()));
            }
        }
        // Nothing is `null`, which an optional parameter accepts.
        let error = match serde_json::from_slice(if json.is_empty() { b"null" } else { json }) {
            Ok(value) => return Ok(Some(value)),
            Err(error) => error,
        };
        if json.is_empty() || json.trim_ascii() == b"null" {
            self.add_error("", "A non-empty request body is required.");
        } else {
            self.add_error("$", &error.to_string());
        }
        self.add_required(parameter.name);
        Ok(None)
    }

    /// Answers instead of the action, because parameters didn't bind.
    pub fn refuse(self) -> Result<Refusal> {
        let context = self.context;
        if let Some(loggers) = context.request_services().get_service::<dyn ILoggerFactory>()? {
            let logger = loggers.create_logger("Microsoft.AspNetCore.Mvc.Infrastructure.ModelStateInvalidFilter");
            log_debug!(
                logger,
                event_id = 1,
                "The parameters of action '{ActionName}' did not bind: {Errors}",
                self.action.display_name(),
                if self.unsupported_media_type {
                    "unsupported media type".to_owned()
                } else {
                    self.errors.iter().map(|(name, message)| format!("{name}: {message}")).collect::<Vec<_>>().join(" ")
                }
            );
        }
        if self.unsupported_media_type {
            let result = Results::status_code(StatusCodes::STATUS_415_UNSUPPORTED_MEDIA_TYPE);
            return Ok(Refusal { result, order: Refusal::UNSUPPORTED_CONTENT_TYPE });
        }
        let errors = self.errors.into_iter().map(|(name, message)| (name, [message]));
        let mut problem = HttpValidationProblemDetails::new(errors);
        problem.extensions.set("traceId", context.trace_identifier());
        let result = match &api_behavior(context)?.invalid_model_state_response_factory {
            Some(factory) => factory(context, problem),
            None => Results::validation_problem_with(problem),
        };
        Ok(Refusal { result, order: Refusal::MODEL_STATE_INVALID })
    }
}

/// The answer to a request whose parameters didn't bind.
#[derive(Debug)]
pub struct Refusal {
    pub(crate) result: HttpResult,
    /// The order of the filter that answers in .NET.
    pub(crate) order: i32,
}

impl Refusal {
    /// `UnsupportedContentTypeFilter.Order`
    const UNSUPPORTED_CONTENT_TYPE: i32 = -3000;
    /// `ModelStateInvalidFilter.FilterOrder`
    const MODEL_STATE_INVALID: i32 = -2000;
}

/// What came of binding the parameters of an action.
#[derive(Debug)]
pub enum Bound<A> {
    Arguments(A),
    Refused(Refusal),
}

/// The arguments of an action: `(first, (second, ()))`.
pub trait ActionParameters: Sized + Send + 'static {
    const COUNT: usize;

    fn add_to(self, arguments: &mut EndpointArguments);
    fn from_arguments(arguments: &mut ArgumentValues) -> Result<Self>;
    fn add_descriptions(parameters: &mut Vec<EndpointParameter>);

    fn into_arguments(self) -> EndpointArguments {
        let mut arguments = EndpointArguments::with_capacity(Self::COUNT);
        self.add_to(&mut arguments);
        arguments
    }

    fn describe() -> Vec<EndpointParameter> {
        let mut parameters = Vec::with_capacity(Self::COUNT);
        Self::add_descriptions(&mut parameters);
        parameters
    }
}

impl ActionParameters for () {
    const COUNT: usize = 0;

    fn add_to(self, _: &mut EndpointArguments) {}

    fn from_arguments(_: &mut ArgumentValues) -> Result<Self> {
        Ok(())
    }

    fn add_descriptions(_: &mut Vec<EndpointParameter>) {}
}

impl<T: Send + 'static, Rest: ActionParameters> ActionParameters for (T, Rest) {
    const COUNT: usize = 1 + Rest::COUNT;

    fn add_to(self, arguments: &mut EndpointArguments) {
        arguments.push(self.0);
        self.1.add_to(arguments);
    }

    fn from_arguments(arguments: &mut ArgumentValues) -> Result<Self> {
        Ok((arguments.next()?, Rest::from_arguments(arguments)?))
    }

    fn add_descriptions(parameters: &mut Vec<EndpointParameter>) {
        parameters.push(EndpointParameter::of::<T>());
        Rest::add_descriptions(parameters);
    }
}

/// Binds a struct or map. A field without text is missing, as in MVC. If all
/// are, so is the parameter.
fn bind_fields<'v, T: ActionValue>(
    source: ValueSource,
    parameter: &ParameterDescriptor,
    default: Option<fn() -> T>,
    pairs: impl Iterator<Item = (&'v str, &'v str)>,
) -> Result<T, BindFailure> {
    match from_fields(source, pairs.filter(|(_, value)| !value.trim().is_empty()).collect()) {
        (_, false) if default.is_some() || parameter.is_optional => bind_named(source, parameter, &[], default),
        (bound, _) => bound,
    }
}

fn bind_named<T: ActionValue>(
    source: ValueSource,
    parameter: &ParameterDescriptor,
    values: &[&str],
    default: Option<fn() -> T>,
) -> Result<T, BindFailure> {
    match default {
        Some(default) if values.is_empty() => Ok(default()),
        _ => match (from_values(source, parameter.name, values, parameter.kind == Kind::Collection), default) {
            // Text that is blank counts as missing.
            (Err(BindFailure::Missing { .. }), Some(default)) => Ok(default()),
            (bound, _) => bound,
        },
    }
}

fn api_behavior(context: &HttpContext) -> Result<Arc<ApiBehaviorOptions>> {
    match context.request_services().get_service::<dyn IOptions<ApiBehaviorOptions>>()? {
        Some(options) => options.value(),
        None => Ok(Arc::default()),
    }
}

/// The type an action returns, for the macro to ask how to send it. Results
/// come first, then values that `serde` can write.
#[derive(Debug)]
pub struct Returned<T>(PhantomData<fn() -> T>);

impl<T> Returned<T> {
    pub fn by(_action: &T) -> Self {
        Self(PhantomData)
    }
}

/// An [`IResult`].
#[derive(Debug, Clone, Copy)]
pub struct AsResult;
/// `Option<impl IResult>`: `None` is a 204 response.
#[derive(Debug, Clone, Copy)]
pub struct AsOption;
/// `Result<Option<impl IResult>, E>`
#[derive(Debug, Clone, Copy)]
pub struct AsTryOption;
/// `Result<impl IResult, E>`
#[derive(Debug, Clone, Copy)]
pub struct AsTryResult;
/// `Result<T, E>` with a `T` to send as JSON.
#[derive(Debug, Clone, Copy)]
pub struct AsTryValue;
/// A value to send as JSON.
#[derive(Debug, Clone, Copy)]
pub struct AsValue;

macro_rules! returned {
    ($($name:ident [$($generics:tt)*] $t:ty => $via:ident;)*) => {
        $(
            pub trait $name {
                fn via(&self) -> $via {
                    $via
                }
            }
            impl<$($generics)*> $name for $t {}
        )*
    };
}
// Any `Result` is caught here: `serde` could write one, as a success.
returned! {
    ReturnsResult [R: IResult] &&&&&Returned<R> => AsResult;
    ReturnsOption [R: IResult] &&&&Returned<Option<R>> => AsOption;
    ReturnsTryOption [R: IResult, E] &&&Returned<Result<Option<R>, E>> => AsTryOption;
    ReturnsTryResult [R: IResult, E] &&Returned<Result<R, E>> => AsTryResult;
    ReturnsTryValue [T, E] &Returned<Result<T, E>> => AsTryValue;
    ReturnsValue [T] Returned<T> => AsValue;
}

/// A value to send as JSON.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not something an action can return",
    label = "not an `IResult`, and not a value to send as JSON",
    note = "return a value that derives `serde::Serialize`, text, a value from `Results`, an `ActionResult<T>`, or a `Result` of one of them"
)]
pub trait ReturnValue: Serialize + 'static {}
impl<T: Serialize + 'static> ReturnValue for T {}

/// The error of an action, which is thrown.
#[diagnostic::on_unimplemented(
    message = "an action cannot fail with `{Self}`",
    label = "not convertible to `Exception`",
    note = "return a `rustnet_system::Result`, or implement `From<{Self}> for Exception`; for an error the client should see, return a value from `Results`"
)]
pub trait Thrown: Into<Exception> {}
impl<E: Into<Exception>> Thrown for E {}

impl AsResult {
    pub fn into_result<R: IResult + 'static>(self, result: R) -> Result<HttpResult> {
        result.into_http_result()
    }
}

impl AsOption {
    pub fn into_result<R: IResult + 'static>(self, result: Option<R>) -> Result<HttpResult> {
        match result {
            Some(result) => result.into_http_result(),
            None => AsValue.into_result(()),
        }
    }
}

impl AsTryOption {
    pub fn into_result<R: IResult + 'static, E: Thrown>(self, result: Result<Option<R>, E>) -> Result<HttpResult> {
        AsOption.into_result(result.map_err(Into::into)?)
    }
}

impl AsTryResult {
    pub fn into_result<R: IResult + 'static, E: Thrown>(self, result: Result<R, E>) -> Result<HttpResult> {
        result.map_err(Into::into)?.into_http_result()
    }
}

impl AsTryValue {
    pub fn into_result<T: ReturnValue, E: Thrown>(self, value: Result<T, E>) -> Result<HttpResult> {
        AsValue.into_result(value.map_err(Into::into)?)
    }
}

impl AsValue {
    pub fn into_result<T: ReturnValue>(self, value: T) -> Result<HttpResult> {
        Ok(object_result(value))
    }
}

/// `ClientErrorResultFilter`: an error status without anything else becomes
/// `ProblemDetails`.
pub(crate) fn map_client_error(context: &HttpContext, result: HttpResult) -> Result<HttpResult> {
    let Some(status_code) = result.client_error_status_code() else { return Ok(result) };
    if api_behavior(context)?.suppress_map_client_errors {
        return Ok(result);
    }
    let mut problem = ProblemDetails::new().with_status(status_code);
    problem.extensions.set("traceId", context.trace_identifier());
    Ok(Results::problem_with(problem))
}

/// Sends the result of an action without filters.
pub(crate) async fn respond(context: HttpContext, result: HttpResult) -> Result<()> {
    map_client_error(&context, result)?.execute_async(context).await
}
