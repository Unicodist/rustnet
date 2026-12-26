//! `IResult` and `Results`.

use crate::{
    HttpContext, HttpResponse, HttpTask, HttpValidationProblemDetails, ProblemDetails, StatusCodes, json,
    problem_details,
};
use bytes::Bytes;
use futures_core::Stream;
use http::header::LOCATION;
use rustnet_system::{Exception, Result};
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::any::Any;
use std::fmt;
use std::future::{Future, poll_fn};
use std::pin::Pin;

const TEXT: &str = "text/plain; charset=utf-8";

/// `IResult`: what an endpoint returns, written to the response when the
/// endpoint has run. Implemented for text, [`Json`], `()` (an empty 200
/// response), [`HttpResult`] from the [`Results`] factory, and `Result` of
/// any of them, whose error is thrown. Also for [`ProblemDetails`].
///
/// Implement it for your own response types:
///
/// ```
/// use rustnet_aspnetcore_http::{HttpContext, IResult};
///
/// struct Html(String);
///
/// impl IResult for Html {
///     async fn execute_async(self, context: HttpContext) -> rustnet_system::Result<()> {
///         context.response().set_content_type("text/html; charset=utf-8")?;
///         context.response().write_async(self.0).await
///     }
/// }
/// ```
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not something an endpoint can return",
    label = "not an `IResult`",
    note = "return text, `Json(value)`, a value from `Results` (such as `Results::ok(value)`), or a `Result` of one of them"
)]
pub trait IResult: Send {
    /// Whether this is JSON, which makes the endpoint one for programs: see
    /// [`DisableCookieRedirectMetadata`](crate::DisableCookieRedirectMetadata).
    #[doc(hidden)]
    const IS_JSON: bool = false;

    /// `ExecuteAsync(httpContext)`: writes the response.
    fn execute_async(self, context: HttpContext) -> impl Future<Output = Result<()>> + Send;

    /// `IClientErrorActionResult.StatusCode`: the status code, 400 or above,
    /// of a result that has nothing else to say. An API controller sends
    /// [`ProblemDetails`] in its place.
    fn client_error_status_code(&self) -> Option<u16> {
        None
    }

    /// This result as an [`HttpResult`], which is what filters see and
    /// replace. Fails if this is the error of a `Result`.
    fn into_http_result(self) -> Result<HttpResult>
    where
        Self: Sized + 'static,
    {
        let client_error = self.client_error_status_code();
        let execute: Execute = Box::new(move |context| Box::pin(self.execute_async(context)));
        Ok(HttpResult { content: Content::Execute(execute, client_error), ..Results::empty() })
    }
}

impl IResult for () {
    async fn execute_async(self, _context: HttpContext) -> Result<()> {
        Ok(())
    }

    fn into_http_result(self) -> Result<HttpResult> {
        Ok(Results::empty())
    }
}

impl IResult for String {
    async fn execute_async(self, context: HttpContext) -> Result<()> {
        context.response().write_content(TEXT, self.into(), false).await
    }

    fn into_http_result(self) -> Result<HttpResult> {
        Ok(HttpResult { content: Content::Text(self.into()), ..Results::empty() })
    }
}

impl IResult for &'static str {
    async fn execute_async(self, context: HttpContext) -> Result<()> {
        context.response().write_content(TEXT, Bytes::from_static(self.as_bytes()), false).await
    }

    fn into_http_result(self) -> Result<HttpResult> {
        Ok(HttpResult { content: Content::Text(Bytes::from_static(self.as_bytes())), ..Results::empty() })
    }
}

/// `Results.Problem(problemDetails)`
impl IResult for ProblemDetails {
    const IS_JSON: bool = true;

    async fn execute_async(self, context: HttpContext) -> Result<()> {
        Results::problem_with(self).execute_async(context).await
    }

    fn into_http_result(self) -> Result<HttpResult> {
        Ok(Results::problem_with(self))
    }
}

/// `Results.ValidationProblem(...)`
impl IResult for HttpValidationProblemDetails {
    const IS_JSON: bool = true;

    async fn execute_async(self, context: HttpContext) -> Result<()> {
        Results::validation_problem_with(self).execute_async(context).await
    }

    fn into_http_result(self) -> Result<HttpResult> {
        Ok(Results::validation_problem_with(self))
    }
}

impl<R: IResult> IResult for Result<R> {
    const IS_JSON: bool = R::IS_JSON;

    async fn execute_async(self, context: HttpContext) -> Result<()> {
        self?.execute_async(context).await
    }

    fn client_error_status_code(&self) -> Option<u16> {
        self.as_ref().ok()?.client_error_status_code()
    }

    fn into_http_result(self) -> Result<HttpResult>
    where
        Self: 'static,
    {
        self?.into_http_result()
    }
}

/// A value to send as JSON with status 200. .NET serializes whatever an
/// endpoint returns; in Rust, say so: `Json(orders)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Json<T>(pub T);

impl<T: Serialize + Send> IResult for Json<T> {
    const IS_JSON: bool = true;

    async fn execute_async(self, context: HttpContext) -> Result<()> {
        let body = json::serialize(&self.0)?;
        drop(self);
        context.response().write_content(json::CONTENT_TYPE, body, true).await
    }

    fn into_http_result(self) -> Result<HttpResult> {
        Ok(match json::serialize(&self.0) {
            Ok(body) => HttpResult { content: Content::Json(body), ..Results::empty() },
            Err(error) => HttpResult { error: Some(error), ..Results::empty() },
        })
    }
}

type Execute = Box<dyn FnOnce(HttpContext) -> HttpTask + Send>;
type ByteStream = Pin<Box<dyn Stream<Item = Result<Bytes>> + Send>>;

enum Content {
    None,
    /// The `null` of a controller: 204 instead of 200.
    Null,
    Json(Bytes),
    /// The text of an endpoint, in UTF-8. Leaves a content type that is set.
    Text(Bytes),
    Bytes(Bytes),
    Stream(ByteStream),
    /// Any other `IResult`, with its `client_error_status_code`.
    Execute(Execute, Option<u16>),
    Problem(Box<ProblemDetails>),
}

/// The type every [`Results`] method returns, so that the branches of a
/// handler agree.
pub struct HttpResult {
    status_code: Option<u16>,
    content_type: Option<String>,
    location: Option<String>,
    content: Content,
    /// Creating the result failed; executing it reports why.
    error: Option<Exception>,
}

impl HttpResult {
    /// A result that `execute` writes, for functions that return
    /// `HttpResult` like those of [`Results`]:
    ///
    /// ```
    /// use rustnet_aspnetcore_http::HttpResult;
    ///
    /// fn teapot() -> HttpResult {
    ///     HttpResult::new(|context| async move { context.response().set_status_code(418) })
    /// }
    /// ```
    pub fn new<F, Fut>(execute: F) -> Self
    where
        F: FnOnce(HttpContext) -> Fut + Send + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        Self {
            status_code: None,
            content: Content::Execute(Box::new(move |context| Box::pin(execute(context))), None),
            ..Self::status(StatusCodes::STATUS_200_OK)
        }
    }

    fn status(status_code: u16) -> Self {
        Self { status_code: Some(status_code), content_type: None, location: None, content: Content::None, error: None }
    }

    /// `null` has no body, as in .NET.
    fn with_json<T: Serialize>(mut self, value: &T) -> Self {
        match json::serialize(value) {
            Ok(body) if body == "null"[..] => {}
            Ok(body) => {
                self.content = Content::Json(body);
                self.content_type = Some(json::CONTENT_TYPE.to_owned());
            }
            Err(error) => self.error = Some(error),
        }
        self
    }

    fn with_location(mut self, uri: impl Into<String>) -> Self {
        self.location = Some(uri.into());
        self
    }

    /// `StatusCode`: `None` leaves the response's status alone.
    pub fn status_code(&self) -> Option<u16> {
        self.status_code
    }

    /// `ContentType`, unless the result writes the response in its own way.
    pub fn content_type(&self) -> Option<&str> {
        self.content_type.as_deref().or(match &self.content {
            Content::Json(_) => Some(json::CONTENT_TYPE),
            Content::Text(_) => Some(TEXT),
            Content::Problem(_) => Some(json::PROBLEM_CONTENT_TYPE),
            _ => None,
        })
    }

    /// `ObjectResult.Value`: what the result sends as JSON, or its text. It
    /// is JSON by now, so any type that can read it will do. `None` for a
    /// result without a value, such as [`Results::not_found`], a file or a
    /// stream.
    ///
    /// To pass the value on, as in the example of [`set_value`](Self::set_value),
    /// use `Box<serde_json::value::RawValue>` (feature `raw_value` of
    /// `serde_json`), which keeps the JSON as it is. A `serde_json::Value`
    /// rounds a `Decimal` or a large integer, and sorts the properties.
    ///
    /// ```
    /// use rustnet_aspnetcore_http::Results;
    ///
    /// let result = Results::ok(["a", "b"]);
    /// assert_eq!(result.value::<Vec<String>>()?, Some(vec!["a".to_owned(), "b".to_owned()]));
    /// assert_eq!(Results::not_found().value::<String>()?, None);
    /// # Ok::<(), rustnet_system::Exception>(())
    /// ```
    pub fn value<T: DeserializeOwned>(&self) -> Result<Option<T>> {
        if let Some(error) = &self.error {
            return Err(error.clone());
        }
        match &self.content {
            Content::Json(body) => json::deserialize(body).map(Some),
            Content::Bytes(body) if self.content_type().is_some_and(json::is_json_content_type) => {
                json::deserialize(body).map(Some)
            }
            Content::Text(body) => json::deserialize(&json::serialize(&*String::from_utf8_lossy(body))?).map(Some),
            Content::Problem(problem) => json::deserialize(&json::serialize(problem)?).map(Some),
            _ => Ok(None),
        }
    }

    /// `ObjectResult.Value = value`: sends `value` as JSON instead of what
    /// the result has. The status code and `Location` stay.
    ///
    /// ```
    /// use rustnet_aspnetcore_http::Results;
    ///
    /// #[derive(serde::Serialize)]
    /// struct Envelope<T> { data: T }
    ///
    /// let mut result = Results::created("/todos/1", "milk");
    /// if let Some(data) = result.value::<Box<serde_json::value::RawValue>>()? {
    ///     result.set_value(Envelope { data })?;
    /// }
    /// assert_eq!(result.status_code(), Some(201));
    /// assert_eq!(result.value::<serde_json::Value>()?.unwrap()["data"], "milk");
    /// # Ok::<(), rustnet_system::Exception>(())
    /// ```
    pub fn set_value<T: Serialize>(&mut self, value: T) -> Result<()> {
        self.content = Content::Json(json::serialize(&value)?);
        self.content_type = None;
        self.error = None;
        Ok(())
    }

    async fn write_stream(response: &HttpResponse, mut stream: ByteStream) -> Result<()> {
        while let Some(chunk) = poll_fn(|cx| stream.as_mut().poll_next(cx)).await {
            response.write_bytes_async(chunk?).await?;
        }
        Ok(())
    }
}

impl fmt::Debug for HttpResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpResult")
            .field("status_code", &self.status_code)
            .field("content_type", &self.content_type)
            .finish_non_exhaustive()
    }
}

impl IResult for HttpResult {
    async fn execute_async(self, context: HttpContext) -> Result<()> {
        if let Some(error) = self.error {
            return Err(error);
        }
        let response = context.response();
        if let Some(status_code) = self.status_code {
            response.set_status_code(status_code)?;
        }
        if let Some(location) = &self.location {
            response.headers().set(LOCATION.as_str(), &encode_location(location))?;
        }
        match self.content {
            Content::None => Ok(()),
            Content::Null if response.status_code() == StatusCodes::STATUS_200_OK => {
                response.set_status_code(StatusCodes::STATUS_204_NO_CONTENT)
            }
            Content::Null => Ok(()),
            Content::Execute(execute, _) => execute(context).await,
            Content::Json(body) => {
                response.write_content(self.content_type.as_deref().unwrap_or(json::CONTENT_TYPE), body, true).await
            }
            Content::Text(body) => response.write_content(TEXT, body, false).await,
            Content::Bytes(body) => {
                if !response.has_started() {
                    if let Some(content_type) = &self.content_type {
                        response.set_content_type(content_type)?;
                    }
                    response.set_content_length(Some(body.len() as u64))?;
                }
                response.write_bytes_async(body).await
            }
            Content::Stream(stream) => {
                if let Some(content_type) = &self.content_type {
                    response.set_content_type(content_type)?;
                }
                Self::write_stream(&response, stream).await
            }
            Content::Problem(problem) => problem_details::write_result(context, *problem).await,
        }
    }

    fn client_error_status_code(&self) -> Option<u16> {
        match self.content {
            Content::None if self.error.is_none() => self.status_code.filter(|status_code| *status_code >= 400),
            Content::Execute(_, client_error) => client_error,
            _ => None,
        }
    }

    fn into_http_result(self) -> Result<HttpResult> {
        Ok(self)
    }
}

/// `ActionResult<TValue>`: a value to send as JSON, or any other result.
/// `None` is an empty 204 response. A value leaves the status code that the
/// action set.
///
/// ```
/// use rustnet_aspnetcore_http::{ActionResult, Results};
///
/// #[derive(serde::Serialize)]
/// struct Todo { id: u32 }
///
/// fn get_todo(id: u32) -> ActionResult<Todo> {
///     match id {
///         1 => Todo { id }.into(),
///         _ => Results::not_found().into(),
///     }
/// }
/// ```
#[derive(Debug)]
pub enum ActionResult<T> {
    /// `Value`
    Value(T),
    /// `Result`
    Result(HttpResult),
}

impl<T: Serialize> From<T> for ActionResult<T> {
    fn from(value: T) -> Self {
        Self::Value(value)
    }
}

impl<T> From<HttpResult> for ActionResult<T> {
    fn from(result: HttpResult) -> Self {
        Self::Result(result)
    }
}

impl<T: Serialize + Send + 'static> IResult for ActionResult<T> {
    const IS_JSON: bool = true;

    async fn execute_async(self, context: HttpContext) -> Result<()> {
        self.into_http_result()?.execute_async(context).await
    }

    fn client_error_status_code(&self) -> Option<u16> {
        match self {
            Self::Value(_) => None,
            Self::Result(result) => result.client_error_status_code(),
        }
    }

    fn into_http_result(self) -> Result<HttpResult> {
        Ok(match self {
            Self::Value(value) => object_result(value),
            Self::Result(result) => result,
        })
    }
}

/// `new ObjectResult(value)`: what a controller does with a returned value.
/// The response keeps the status code it has.
#[doc(hidden)]
pub fn object_result<T: Serialize + 'static>(value: T) -> HttpResult {
    let value: Box<dyn Any> = match (Box::new(value) as Box<dyn Any>).downcast::<ProblemDetails>() {
        Ok(problem) => return Results::problem_with(*problem),
        Err(value) => value,
    };
    let value = match value.downcast::<HttpValidationProblemDetails>() {
        Ok(problem) => return Results::validation_problem_with(*problem),
        Err(value) => value,
    };
    let value = value.downcast::<T>().expect("it has been a `T` all along");
    let mut result = Results::empty().with_json(&*value);
    if matches!(result.content, Content::None) {
        result.content = Content::Null;
    }
    result
}

/// `Location` is ASCII: percent-encodes the rest and leaves the URI's own
/// syntax alone.
fn encode_location(location: &str) -> String {
    if location.is_ascii() {
        return location.to_owned();
    }
    let mut encoded = String::with_capacity(location.len() + 16);
    for c in location.chars() {
        // Control characters stay, for the header to refuse.
        if c.is_ascii() {
            encoded.push(c);
        } else {
            encoded.push_str(&crate::path::escape_data_string(c.encode_utf8(&mut [0; 4])));
        }
    }
    encoded
}

/// `Results`: creates the common results.
///
/// ```
/// use rustnet_aspnetcore_http::{HttpResult, Results};
///
/// #[derive(serde::Serialize)]
/// struct Todo { id: u32, title: String }
///
/// async fn get_todo(id: u32) -> HttpResult {
///     match id {
///         1 => Results::ok(Todo { id, title: "Write docs".into() }),
///         _ => Results::not_found(),
///     }
/// }
/// ```
///
/// Where .NET's optional `value` argument is usually omitted, the method
/// without it has the plain name and `_with` adds the value.
#[derive(Debug, Clone, Copy)]
pub struct Results;

macro_rules! status_results {
    ($($name:ident $with:ident $status:ident $dotnet:literal;)*) => {
        $(
            #[doc = concat!("`Results.", $dotnet, "()`")]
            pub fn $name() -> HttpResult {
                HttpResult::status(StatusCodes::$status)
            }

            #[doc = concat!("`Results.", $dotnet, "(value)`: with a JSON body.")]
            pub fn $with<T: Serialize>(value: T) -> HttpResult {
                HttpResult::status(StatusCodes::$status).with_json(&value)
            }
        )*
    };
}

impl Results {
    /// `Results.Ok(value)`: 200 with a JSON body, or without one for `()`.
    pub fn ok<T: Serialize>(value: T) -> HttpResult {
        HttpResult::status(StatusCodes::STATUS_200_OK).with_json(&value)
    }

    status_results! {
        not_found not_found_with STATUS_404_NOT_FOUND "NotFound";
        bad_request bad_request_with STATUS_400_BAD_REQUEST "BadRequest";
        conflict conflict_with STATUS_409_CONFLICT "Conflict";
        unprocessable_entity unprocessable_entity_with STATUS_422_UNPROCESSABLE_ENTITY "UnprocessableEntity";
        internal_server_error internal_server_error_with STATUS_500_INTERNAL_SERVER_ERROR "InternalServerError";
    }

    /// `Results.Created(uri, value)`: 201 with a `Location` header.
    pub fn created<T: Serialize>(uri: impl Into<String>, value: T) -> HttpResult {
        HttpResult::status(StatusCodes::STATUS_201_CREATED).with_location(uri).with_json(&value)
    }

    /// `Results.Accepted(uri, value)`: 202 with a `Location` header.
    pub fn accepted<T: Serialize>(uri: impl Into<String>, value: T) -> HttpResult {
        HttpResult::status(StatusCodes::STATUS_202_ACCEPTED).with_location(uri).with_json(&value)
    }

    /// `Results.Problem()`: a 500 response that says so as
    /// [`ProblemDetails`].
    pub fn problem() -> HttpResult {
        Self::problem_with(ProblemDetails::new())
    }

    /// `Results.Problem(problemDetails)`: a problem as
    /// `application/problem+json`, with status 500 unless it has one. The
    /// title and type default to those of the status.
    ///
    /// ```
    /// use rustnet_aspnetcore_http::{HttpResult, ProblemDetails, Results};
    ///
    /// fn out_of_stock(product: &str) -> HttpResult {
    ///     Results::problem_with(
    ///         ProblemDetails::new().with_status(409).with_detail(format!("{product} is out of stock.")),
    ///     )
    /// }
    /// ```
    pub fn problem_with(problem: impl Into<ProblemDetails>) -> HttpResult {
        let mut problem = problem.into();
        let status_code = problem_details::complete(&mut problem);
        HttpResult { content: Content::Problem(Box::new(problem)), ..HttpResult::status(status_code) }
    }

    /// `Results.ValidationProblem(errors)`: a 400 response that lists what
    /// is wrong with each field.
    ///
    /// ```
    /// use rustnet_aspnetcore_http::Results;
    ///
    /// let result = Results::validation_problem([("title", ["The title is required."])]);
    /// assert_eq!(result.status_code(), Some(400));
    /// ```
    pub fn validation_problem<K, V>(errors: impl IntoIterator<Item = (K, V)>) -> HttpResult
    where
        K: Into<String>,
        V: IntoIterator<Item: Into<String>>,
    {
        Self::validation_problem_with(HttpValidationProblemDetails::new(errors))
    }

    /// `Results.ValidationProblem(errors, detail, instance, statusCode, ...)`:
    /// with status 400 unless the problem has one.
    pub fn validation_problem_with(mut problem: HttpValidationProblemDetails) -> HttpResult {
        problem.status.get_or_insert(StatusCodes::STATUS_400_BAD_REQUEST);
        Self::problem_with(problem)
    }

    /// `Results.NoContent()`: 204.
    pub fn no_content() -> HttpResult {
        HttpResult::status(StatusCodes::STATUS_204_NO_CONTENT)
    }

    /// `Results.Unauthorized()`: 401.
    pub fn unauthorized() -> HttpResult {
        HttpResult::status(StatusCodes::STATUS_401_UNAUTHORIZED)
    }

    /// `Results.StatusCode(statusCode)`
    pub fn status_code(status_code: u16) -> HttpResult {
        HttpResult::status(status_code)
    }

    /// `Results.Empty`: does nothing, for a handler that wrote the response
    /// itself.
    pub fn empty() -> HttpResult {
        HttpResult { status_code: None, ..HttpResult::status(StatusCodes::STATUS_200_OK) }
    }

    /// `Results.Json(value)`: like [`ok`](Self::ok), but `null` is written.
    pub fn json<T: Serialize>(value: T) -> HttpResult {
        Self::json_with_status_code(value, StatusCodes::STATUS_200_OK)
    }

    /// `Results.Json(value, statusCode: statusCode)`
    pub fn json_with_status_code<T: Serialize>(value: T, status_code: u16) -> HttpResult {
        match json::serialize(&value) {
            Ok(body) => HttpResult {
                content: Content::Bytes(body),
                content_type: Some(json::CONTENT_TYPE.to_owned()),
                ..HttpResult::status(status_code)
            },
            Err(error) => HttpResult { error: Some(error), ..HttpResult::status(status_code) },
        }
    }

    /// `Results.Text(content)`: `text/plain`.
    pub fn text(content: impl Into<String>) -> HttpResult {
        Self::content(content, TEXT)
    }

    /// `Results.Content(content, contentType)`: text of any type, as UTF-8.
    pub fn content(content: impl Into<String>, content_type: &str) -> HttpResult {
        let content_type = if content_type.to_ascii_lowercase().contains("charset=") {
            content_type.to_owned()
        } else {
            format!("{content_type}; charset=utf-8")
        };
        HttpResult { status_code: None, ..Self::bytes(content.into(), &content_type) }
    }

    /// `Results.Bytes(contents, contentType)`
    pub fn bytes(contents: impl Into<Bytes>, content_type: &str) -> HttpResult {
        HttpResult {
            content: Content::Bytes(contents.into()),
            content_type: Some(content_type.to_owned()),
            ..HttpResult::status(StatusCodes::STATUS_200_OK)
        }
    }

    /// `Results.Stream(stream, contentType)`: sends each item as it
    /// arrives. An error breaks off the response.
    pub fn stream<S>(stream: S, content_type: &str) -> HttpResult
    where
        S: Stream<Item = Result<Bytes>> + Send + 'static,
    {
        HttpResult {
            content: Content::Stream(Box::pin(stream)),
            content_type: Some(content_type.to_owned()),
            ..HttpResult::status(StatusCodes::STATUS_200_OK)
        }
    }

    /// `Results.LocalRedirect(localUrl)`: 302, but only to this application,
    /// such as to a return URL that the request names. Any other URL is an
    /// error. `~/` stands for the application's base path.
    ///
    /// ```
    /// use rustnet_aspnetcore_http::Results;
    ///
    /// assert!(Results::is_local_url("/orders?page=2"));
    /// assert!(!Results::is_local_url("https://evil.example"));
    /// assert!(!Results::is_local_url("//evil.example"));
    /// ```
    pub fn local_redirect(local_url: impl Into<String>) -> HttpResult {
        Self::local_redirect_with(local_url, false, false)
    }

    /// `Results.LocalRedirect(localUrl, permanent, preserveMethod)`: 301,
    /// 302, 307 or 308.
    pub fn local_redirect_with(local_url: impl Into<String>, permanent: bool, preserve_method: bool) -> HttpResult {
        let url = local_url.into();
        HttpResult::new(move |context| async move {
            if !Self::is_local_url(&url) {
                return Err(Exception::invalid_operation(
                    "The supplied URL is not local. A URL with an absolute path is considered local if it does not \
                     have a host/authority part. URLs using virtual paths ('~/') are also local.",
                ));
            }
            let url = match url.strip_prefix('~') {
                Some(path) => {
                    let base = context.request().path_base().to_uri_component();
                    format!("{}{path}", base.strip_suffix('/').unwrap_or(&base))
                }
                None => url,
            };
            context.response().redirect_with(&url, permanent, preserve_method)
        })
    }

    /// `RedirectHttpResult.IsLocalUrl(url)`: whether `url` is a path of this
    /// application, so that it is safe to send a browser there.
    pub fn is_local_url(url: &str) -> bool {
        let path = url.strip_prefix('~').unwrap_or(url);
        // Browsers read `//host` and `/\host` as another site, and leave out
        // tabs and line breaks in between.
        path.starts_with('/') && !path[1..].starts_with(['/', '\\']) && !path.contains(char::is_control)
    }

    /// `Results.Redirect(url)`: 302.
    pub fn redirect(url: impl Into<String>) -> HttpResult {
        Self::redirect_with(url, false, false)
    }

    /// `Results.Redirect(url, permanent, preserveMethod)`: 301, 302, 307 or 308.
    pub fn redirect_with(url: impl Into<String>, permanent: bool, preserve_method: bool) -> HttpResult {
        HttpResult::status(match (preserve_method, permanent) {
            (false, false) => StatusCodes::STATUS_302_FOUND,
            (false, true) => StatusCodes::STATUS_301_MOVED_PERMANENTLY,
            (true, false) => StatusCodes::STATUS_307_TEMPORARY_REDIRECT,
            (true, true) => StatusCodes::STATUS_308_PERMANENT_REDIRECT,
        })
        .with_location(url)
    }
}
