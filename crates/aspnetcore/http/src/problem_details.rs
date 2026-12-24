//! `ProblemDetails`, and the services that write it to a response.

use crate::{EndpointMetadataCollection, HttpContext, ReasonPhrases, StatusCodes, json};
use http::header::ACCEPT;
use rustnet_extensions_dependency_injection_abstractions::{Injectable, ServiceCollection, ServiceDescriptor};
use rustnet_extensions_options::{IOptions, OptionsServiceCollectionExtensions};
use rustnet_system::{Exception, Result};
use serde::de::{MapAccess, Visitor};
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fmt;
use std::future::Future;
use std::ops::{Deref, DerefMut};
use std::pin::Pin;
use std::sync::Arc;

const VALIDATION_TITLE: &str = "One or more validation errors occurred.";

/// `ProblemDetails`: a machine-readable description of an error
/// ([RFC 9457](https://www.rfc-editor.org/rfc/rfc9457)), sent as
/// `application/problem+json`. Members without a value are left out.
///
/// ```
/// use rustnet_aspnetcore_http::ProblemDetails;
///
/// let problem = ProblemDetails::new()
///     .with_status(403)
///     .with_title("You do not have enough credit.")
///     .with_detail("Your balance is 30, but that costs 50.")
///     .with_extension("balance", 30);
/// assert_eq!(
///     serde_json::to_string(&problem).unwrap(),
///     r#"{"title":"You do not have enough credit.","status":403,"detail":"Your balance is 30, but that costs 50.","balance":30}"#
/// );
/// ```
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ProblemDetails {
    /// `Type`: a URI that identifies the kind of problem.
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub type_: Option<String>,
    /// `Title`: a short summary, the same for every occurrence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// `Status`: the HTTP status code.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    /// `Detail`: an explanation of this occurrence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// `Instance`: a URI that identifies this occurrence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance: Option<String>,
    /// `Extensions`: other members of the JSON object.
    #[serde(flatten)]
    pub extensions: ProblemDetailsExtensions,
}

impl ProblemDetails {
    /// `new ProblemDetails()`
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets [`type_`](Self::type_).
    pub fn with_type(mut self, uri: impl Into<String>) -> Self {
        self.type_ = Some(uri.into());
        self
    }

    /// Sets [`title`](Self::title).
    pub fn with_title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// Sets [`status`](Self::status).
    pub fn with_status(mut self, status: u16) -> Self {
        self.status = Some(status);
        self
    }

    /// Sets [`detail`](Self::detail).
    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    /// Sets [`instance`](Self::instance).
    pub fn with_instance(mut self, uri: impl Into<String>) -> Self {
        self.instance = Some(uri.into());
        self
    }

    /// Adds one of the [`extensions`](Self::extensions).
    pub fn with_extension(mut self, name: impl Into<String>, value: impl Into<Value>) -> Self {
        self.extensions.set(name, value);
        self
    }

    /// `ProblemDetailsDefaults.Apply`: fills in the status, and the title
    /// and type that belong to it, where they are missing.
    pub(crate) fn apply_defaults(&mut self, status_code: u16) {
        let status = *self.status.get_or_insert(status_code);
        let (title, uri) = defaults(status);
        if self.title.is_none() && !title.is_empty() {
            self.title = Some(title.to_owned());
        }
        if self.type_.is_none() {
            self.type_ = uri.map(|uri| format!("https://tools.ietf.org/html/{uri}"));
        }
    }
}

/// The title and type of a status code.
fn defaults(status: u16) -> (&'static str, Option<&'static str>) {
    let uri = match status {
        400 => "rfc9110#section-15.5.1",
        401 => "rfc9110#section-15.5.2",
        403 => "rfc9110#section-15.5.4",
        404 => "rfc9110#section-15.5.5",
        405 => "rfc9110#section-15.5.6",
        406 => "rfc9110#section-15.5.7",
        407 => "rfc9110#section-15.5.8",
        408 => "rfc9110#section-15.5.9",
        409 => "rfc9110#section-15.5.10",
        410 => "rfc9110#section-15.5.11",
        411 => "rfc9110#section-15.5.12",
        412 => "rfc9110#section-15.5.13",
        413 => return ("Content Too Large", Some("rfc9110#section-15.5.14")),
        414 => "rfc9110#section-15.5.15",
        415 => "rfc9110#section-15.5.16",
        416 => "rfc9110#section-15.5.17",
        417 => "rfc9110#section-15.5.18",
        421 => "rfc9110#section-15.5.20",
        422 => "rfc4918#section-11.2",
        426 => "rfc9110#section-15.5.22",
        500 => return ("An error occurred while processing your request.", Some("rfc9110#section-15.6.1")),
        501 => "rfc9110#section-15.6.2",
        502 => "rfc9110#section-15.6.3",
        503 => "rfc9110#section-15.6.4",
        504 => "rfc9110#section-15.6.5",
        505 => "rfc9110#section-15.6.6",
        _ => return (ReasonPhrases::get_reason_phrase(status), None),
    };
    (ReasonPhrases::get_reason_phrase(status), Some(uri))
}

/// `ProblemDetails.Extensions`: members by name, in the order added.
#[derive(Clone, Default, PartialEq)]
pub struct ProblemDetailsExtensions {
    items: Vec<(String, Value)>,
}

impl ProblemDetailsExtensions {
    /// `extensions[name]`
    pub fn get(&self, name: &str) -> Option<&Value> {
        self.items.iter().find(|(key, _)| key == name).map(|(_, value)| value)
    }

    /// `extensions[name] = value`. For a type of your own, use
    /// `serde_json::json!(value)`.
    pub fn set(&mut self, name: impl Into<String>, value: impl Into<Value>) {
        let (name, value) = (name.into(), value.into());
        match self.items.iter_mut().find(|(key, _)| *key == name) {
            Some((_, old)) => *old = value,
            None => self.items.push((name, value)),
        }
    }

    /// `Remove(name)`: takes the member out.
    pub fn remove(&mut self, name: &str) -> Option<Value> {
        let index = self.items.iter().position(|(key, _)| key == name)?;
        Some(self.items.remove(index).1)
    }

    /// `ContainsKey(name)`
    pub fn contains_key(&self, name: &str) -> bool {
        self.get(name).is_some()
    }

    /// `Count`
    pub fn count(&self) -> usize {
        self.items.len()
    }

    /// The names and values.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &Value)> + '_ {
        self.items.iter().map(|(name, value)| (name.as_str(), value))
    }
}

impl fmt::Debug for ProblemDetailsExtensions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_map().entries(self.iter()).finish()
    }
}

impl Serialize for ProblemDetailsExtensions {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.items.len()))?;
        for (name, value) in &self.items {
            map.serialize_entry(name, value)?;
        }
        map.end()
    }
}

impl<'de> Deserialize<'de> for ProblemDetailsExtensions {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        struct Members;

        impl<'de> Visitor<'de> for Members {
            type Value = ProblemDetailsExtensions;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("the members of a problem details object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> std::result::Result<Self::Value, A::Error> {
                let mut extensions = ProblemDetailsExtensions::default();
                while let Some((name, value)) = map.next_entry::<String, Value>()? {
                    extensions.set(name, value);
                }
                Ok(extensions)
            }
        }
        deserializer.deserialize_map(Members)
    }
}

/// `HttpValidationProblemDetails`: a [`ProblemDetails`] with an `errors`
/// member, which lists what is wrong with each field.
///
/// ```
/// use rustnet_aspnetcore_http::HttpValidationProblemDetails;
///
/// let problem = HttpValidationProblemDetails::new([("Name", ["The Name field is required."])]);
/// assert_eq!(problem.errors["Name"], ["The Name field is required."]);
/// assert_eq!(problem.title.as_deref(), Some("One or more validation errors occurred."));
/// ```
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(from = "ProblemDetails", into = "ProblemDetails")]
pub struct HttpValidationProblemDetails {
    /// `Errors`: the messages for each field.
    pub errors: BTreeMap<String, Vec<String>>,
    /// The other members.
    pub problem_details: ProblemDetails,
}

impl HttpValidationProblemDetails {
    /// `new HttpValidationProblemDetails(errors)`
    pub fn new<K, V>(errors: impl IntoIterator<Item = (K, V)>) -> Self
    where
        K: Into<String>,
        V: IntoIterator<Item: Into<String>>,
    {
        let mut all: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (name, messages) in errors {
            all.entry(name.into()).or_default().extend(messages.into_iter().map(Into::into));
        }
        Self { errors: all, problem_details: ProblemDetails::new().with_title(VALIDATION_TITLE) }
    }
}

impl Default for HttpValidationProblemDetails {
    fn default() -> Self {
        Self::new::<String, Vec<String>>([])
    }
}

impl Deref for HttpValidationProblemDetails {
    type Target = ProblemDetails;

    fn deref(&self) -> &ProblemDetails {
        &self.problem_details
    }
}

impl DerefMut for HttpValidationProblemDetails {
    fn deref_mut(&mut self) -> &mut ProblemDetails {
        &mut self.problem_details
    }
}

impl From<HttpValidationProblemDetails> for ProblemDetails {
    /// `errors` becomes the first extension.
    fn from(validation: HttpValidationProblemDetails) -> Self {
        let HttpValidationProblemDetails { errors, mut problem_details } = validation;
        let errors = errors.into_iter().map(|(name, messages)| (name, Value::from(messages))).collect();
        problem_details.extensions.remove("errors");
        problem_details.extensions.items.insert(0, ("errors".to_owned(), Value::Object(errors)));
        problem_details
    }
}

impl From<ProblemDetails> for HttpValidationProblemDetails {
    /// Takes `errors` from the extensions, if it has the right shape.
    fn from(mut problem_details: ProblemDetails) -> Self {
        let errors = problem_details.extensions.get("errors").and_then(|errors| BTreeMap::deserialize(errors).ok());
        if errors.is_some() {
            problem_details.extensions.remove("errors");
        }
        Self { errors: errors.unwrap_or_default(), problem_details }
    }
}

/// `ProblemDetailsContext`: a problem to write, and what caused it.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct ProblemDetailsContext {
    /// `HttpContext`
    pub http_context: HttpContext,
    /// `AdditionalMetadata`: of the endpoint that failed.
    pub additional_metadata: Option<EndpointMetadataCollection>,
    /// `ProblemDetails`
    pub problem_details: ProblemDetails,
    /// `Exception`: what the problem describes, if it was thrown.
    pub exception: Option<Exception>,
}

impl ProblemDetailsContext {
    /// `new ProblemDetailsContext { HttpContext = ..., ProblemDetails = ... }`
    pub fn new(http_context: HttpContext, problem_details: ProblemDetails) -> Self {
        Self { http_context, additional_metadata: None, problem_details, exception: None }
    }
}

/// The future that a problem details service returns.
pub type ProblemDetailsTask<'a, T> = Pin<Box<dyn Future<Output = Result<T>> + Send + 'a>>;

/// `IProblemDetailsService`: writes problems with the first registered
/// [`IProblemDetailsWriter`] that can. Added by
/// [`add_problem_details`](ProblemDetailsServiceCollectionExtensions::add_problem_details).
pub trait IProblemDetailsService: Send + Sync {
    /// `TryWriteAsync(context)`: whether a writer could write the problem.
    /// The response's status code is up to the caller.
    fn try_write_async<'a>(&'a self, context: &'a mut ProblemDetailsContext) -> ProblemDetailsTask<'a, bool>;

    /// `WriteAsync(context)`: fails if no writer can write the problem.
    fn write_async<'a>(&'a self, context: &'a mut ProblemDetailsContext) -> ProblemDetailsTask<'a, ()> {
        Box::pin(async move {
            if self.try_write_async(context).await? {
                return Ok(());
            }
            Err(Exception::invalid_operation(
                "Unable to find a registered `IProblemDetailsWriter` that can write to the given context.",
            ))
        })
    }
}

/// `IProblemDetailsWriter`: writes problems in one format. Register your own
/// before calling `add_problem_details`, whose writer produces JSON:
///
/// ```
/// use rustnet_aspnetcore_http::*;
/// use rustnet_extensions_dependency_injection_abstractions::{Injectable, ServiceCollection};
///
/// #[derive(Injectable)]
/// #[injectable(implements(dyn IProblemDetailsWriter))]
/// struct TextWriter;
///
/// impl IProblemDetailsWriter for TextWriter {
///     fn can_write(&self, context: &ProblemDetailsContext) -> bool {
///         context.http_context.request().headers().get("Accept").as_deref() == Some("text/plain")
///     }
///
///     fn write_async<'a>(&'a self, context: &'a mut ProblemDetailsContext) -> ProblemDetailsTask<'a, ()> {
///         Box::pin(async move {
///             let title = context.problem_details.title.take().unwrap_or_default();
///             context.http_context.response().write_async(title).await
///         })
///     }
/// }
///
/// let mut services = ServiceCollection::new();
/// services.add_singleton::<dyn IProblemDetailsWriter, TextWriter>().add_problem_details();
/// ```
pub trait IProblemDetailsWriter: Send + Sync {
    /// `CanWrite(context)`: such as whether the client accepts the format.
    fn can_write(&self, context: &ProblemDetailsContext) -> bool;

    /// `WriteAsync(context)`
    fn write_async<'a>(&'a self, context: &'a mut ProblemDetailsContext) -> ProblemDetailsTask<'a, ()>;
}

type Customize = dyn Fn(&mut ProblemDetailsContext) + Send + Sync;

/// `ProblemDetailsOptions`
#[derive(Clone, Default)]
pub struct ProblemDetailsOptions {
    /// `CustomizeProblemDetails`: changes every problem before it is written.
    pub customize_problem_details: Option<Arc<Customize>>,
}

impl fmt::Debug for ProblemDetailsOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProblemDetailsOptions")
            .field("customize_problem_details", &self.customize_problem_details.is_some())
            .finish()
    }
}

/// `ProblemDetailsServiceCollectionExtensions`
pub trait ProblemDetailsServiceCollectionExtensions {
    /// `AddProblemDetails()`: errors without a body of their own (from the
    /// exception handler, status code pages and the developer exception
    /// page) are sent as [`ProblemDetails`] to clients that accept JSON.
    fn add_problem_details(&mut self) -> &mut Self;

    /// `AddProblemDetails(options => options.CustomizeProblemDetails = customize)`
    ///
    /// ```
    /// use rustnet_aspnetcore_http::ProblemDetailsServiceCollectionExtensions;
    /// use rustnet_extensions_dependency_injection_abstractions::ServiceCollection;
    ///
    /// let mut services = ServiceCollection::new();
    /// services.add_problem_details_with(|context| {
    ///     context.problem_details.extensions.set("node", "web-1");
    /// });
    /// ```
    fn add_problem_details_with<F>(&mut self, customize: F) -> &mut Self
    where
        F: Fn(&mut ProblemDetailsContext) + Send + Sync + 'static;
}

impl ProblemDetailsServiceCollectionExtensions for ServiceCollection {
    fn add_problem_details(&mut self) -> &mut Self {
        self.add_options::<ProblemDetailsOptions>();
        self.try_add_singleton::<dyn IProblemDetailsService, ProblemDetailsService>();
        let writer = ServiceDescriptor::singleton::<dyn IProblemDetailsWriter, DefaultProblemDetailsWriter>();
        self.try_add_enumerable(writer).expect("the descriptor has an implementation type")
    }

    fn add_problem_details_with<F>(&mut self, customize: F) -> &mut Self
    where
        F: Fn(&mut ProblemDetailsContext) + Send + Sync + 'static,
    {
        let customize: Arc<Customize> = Arc::new(customize);
        self.configure::<ProblemDetailsOptions>(move |options| {
            options.customize_problem_details = Some(customize.clone());
        });
        self.add_problem_details()
    }
}

#[derive(Injectable)]
#[injectable(implements(dyn IProblemDetailsService))]
struct ProblemDetailsService {
    writers: Vec<Arc<dyn IProblemDetailsWriter>>,
}

impl IProblemDetailsService for ProblemDetailsService {
    fn try_write_async<'a>(&'a self, context: &'a mut ProblemDetailsContext) -> ProblemDetailsTask<'a, bool> {
        Box::pin(async move {
            let Some(writer) = self.writers.iter().find(|writer| writer.can_write(context)) else { return Ok(false) };
            writer.write_async(context).await.map(|()| true)
        })
    }
}

#[derive(Injectable)]
#[injectable(implements(dyn IProblemDetailsWriter))]
struct DefaultProblemDetailsWriter {
    options: Arc<dyn IOptions<ProblemDetailsOptions>>,
}

impl IProblemDetailsWriter for DefaultProblemDetailsWriter {
    fn can_write(&self, context: &ProblemDetailsContext) -> bool {
        let accepted = accepted_media_types(&context.http_context);
        accepted.is_empty() || accepted.iter().any(|media_type| accepts_problem_json(media_type))
    }

    fn write_async<'a>(&'a self, context: &'a mut ProblemDetailsContext) -> ProblemDetailsTask<'a, ()> {
        Box::pin(async move {
            let response = context.http_context.response();
            context.problem_details.apply_defaults(response.status_code());
            let trace_id = context.http_context.trace_identifier();
            context.problem_details.extensions.set("traceId", trace_id);
            if let Some(customize) = &self.options.value()?.customize_problem_details {
                customize(context);
            }
            let body = json::serialize(&context.problem_details)?;
            response.write_content(json::PROBLEM_CONTENT_TYPE, body, true).await
        })
    }
}

/// Whether a range in lower case covers JSON problems: any, any
/// `application` type, or a JSON one.
fn accepts_problem_json(media_type: &str) -> bool {
    match media_type.split_once('/') {
        Some(("*", "*")) => true,
        Some(("application", subtype)) => subtype == "*" || subtype == "json" || subtype.ends_with("+json"),
        _ => false,
    }
}

/// The media types in the request's `Accept` header, in lower case and
/// without their parameters. Malformed ones are skipped.
#[doc(hidden)]
pub fn accepted_media_types(context: &HttpContext) -> Vec<String> {
    let accept = context.request().headers().get(ACCEPT.as_str()).unwrap_or_default();
    let is_token = |text: &str| !text.is_empty() && !text.contains(|c: char| c.is_whitespace() || c == '"');
    accept
        .split(',')
        .map(|item| item.split(';').next().unwrap_or_default().trim())
        .filter(|item| item.split_once('/').is_some_and(|(kind, subtype)| is_token(kind) && is_token(subtype)))
        .map(str::to_ascii_lowercase)
        .collect()
}

/// `Results.Problem`: writes `problem` through the application's service, or
/// as it is without one or for a client that doesn't accept it.
pub(crate) async fn write_result(context: HttpContext, problem: ProblemDetails) -> Result<()> {
    use rustnet_extensions_dependency_injection_abstractions::ServiceProviderExt;
    let response = context.response();
    let service = context.request_services().get_service::<dyn IProblemDetailsService>()?;
    let mut problem = ProblemDetailsContext::new(context, problem);
    if let Some(service) = service {
        if service.try_write_async(&mut problem).await? {
            return Ok(());
        }
    }
    let body = json::serialize(&problem.problem_details)?;
    response.write_content(json::PROBLEM_CONTENT_TYPE, body, true).await
}

/// Completes the problem of a `Results` method, and gives its status code.
pub(crate) fn complete(problem: &mut ProblemDetails) -> u16 {
    problem.apply_defaults(StatusCodes::STATUS_500_INTERNAL_SERVER_ERROR);
    problem.status.unwrap_or(StatusCodes::STATUS_500_INTERNAL_SERVER_ERROR)
}
