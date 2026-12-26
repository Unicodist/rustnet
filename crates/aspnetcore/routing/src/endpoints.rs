//! `IEndpointRouteBuilder`, route groups and endpoint conventions.

use crate::binding::{IRouteHandler, NoServices};
use crate::filters::{EndpointBuild, EndpointFilterFactory, RequestDelegateFactory, handler_factory};
use crate::matcher::{Matcher, Route};
use crate::{RouteOptions, RoutePattern};
use parking_lot::Mutex;
use rustnet_aspnetcore_http::{
    AllowCookieRedirectAttribute, CorsMetadata, CorsPolicyMetadata, DisableCookieRedirectMetadata, Endpoint,
    EndpointMetadataCollection, RequestDelegate,
};
use rustnet_extensions_dependency_injection_abstractions::IServiceProvider;
use rustnet_system::{Exception, Result};
use std::collections::HashSet;
use std::fmt;
use std::sync::Arc;

/// The endpoint's route parameters, in the order of its template.
pub(crate) struct RouteParameterNames(pub Vec<Arc<str>>);

/// `IEndpointNameMetadata`: set with
/// [`with_name`](EndpointConventionBuilderExtensions::with_name).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EndpointNameMetadata(pub String);

/// `ITagsMetadata`: set with
/// [`with_tags`](EndpointConventionBuilderExtensions::with_tags).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagsMetadata(pub Vec<String>);

/// `IHttpMethodMetadata`: the methods an endpoint accepts, in upper case.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpMethodMetadata(pub Vec<String>);

/// `EndpointDataSource`: the endpoints an application maps. They can change
/// until the application starts.
#[derive(Default)]
pub struct EndpointDataSource {
    entries: Mutex<Vec<Entry>>,
    /// The controllers mapped so far, each with the prefix it is under.
    controllers: Mutex<HashSet<(String, String)>>,
}

struct Entry {
    prefixes: Vec<Arc<Group>>,
    pattern: String,
    methods: Option<Vec<String>>,
    order: i32,
    /// An error is reported when the application starts.
    request_delegate: Result<RequestDelegateFactory>,
    body_parameters: usize,
    conventions: Arc<Conventions>,
}

struct Group {
    prefix: String,
    conventions: Arc<Conventions>,
}

/// What a convention builder changes.
#[derive(Default)]
pub struct Conventions {
    state: Mutex<ConventionState>,
}

#[derive(Default)]
struct ConventionState {
    metadata: EndpointMetadataCollection,
    display_name: Option<String>,
    order: Option<i32>,
    filters: Vec<EndpointFilterFactory>,
}

impl Conventions {
    pub(crate) fn add_filter(&self, filter: EndpointFilterFactory) {
        self.state.lock().filters.push(filter);
    }
}

impl EndpointDataSource {
    /// A source without endpoints.
    pub fn new() -> Self {
        Self::default()
    }

    /// How many endpoints have been mapped.
    pub fn count(&self) -> usize {
        self.entries.lock().len()
    }

    /// `Endpoints`: builds the endpoints. Fails on a malformed template or
    /// a handler that reads the body twice.
    ///
    /// The application builds its own when it starts. These are for looking
    /// at: filters that need the application's services don't find them.
    pub fn endpoints(&self) -> Result<Vec<Arc<Endpoint>>> {
        Ok(self.routes(&NoServices)?.into_iter().map(|route| route.endpoint).collect())
    }

    fn routes(&self, services: &dyn IServiceProvider) -> Result<Vec<Route>> {
        self.entries.lock().iter().map(|entry| entry.build(services)).collect()
    }

    pub(crate) fn matcher(&self, options: &RouteOptions, services: &dyn IServiceProvider) -> Result<Matcher> {
        Matcher::new(self.routes(services)?, options)
    }
}

impl fmt::Debug for EndpointDataSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EndpointDataSource").field("count", &self.count()).finish()
    }
}

impl Entry {
    fn build(&self, services: &dyn IServiceProvider) -> Result<Route> {
        let mut text = String::new();
        for part in self.prefixes.iter().map(|group| &group.prefix).chain([&self.pattern]) {
            // `RoutePatternFactory.Combine`: one slash between the parts.
            // `~/` also means the root.
            let part = match part.strip_prefix('~') {
                Some(rest) if rest.starts_with('/') => rest,
                Some(_) => {
                    RoutePattern::parse(part)?; // fails
                    part
                }
                None => part,
            };
            let part = part.strip_prefix('/').unwrap_or(part);
            if !part.is_empty() {
                if !text.ends_with('/') {
                    text.push('/');
                }
                text.push_str(part);
            }
        }
        if text.is_empty() {
            text.push('/');
        }
        let pattern = RoutePattern::parse(&text)?;

        // From the outermost group in, so the endpoint's own values win.
        let mut metadata = EndpointMetadataCollection::new();
        metadata.add(pattern.clone());
        metadata.add(RouteParameterNames(pattern.parameters().map(|p| p.name.clone()).collect()));
        if let Some(methods) = &self.methods {
            metadata.add(HttpMethodMetadata(methods.clone()));
        }
        let (mut display_name, mut order) = (None, None);
        let mut filters = Vec::new();
        for conventions in self.prefixes.iter().map(|group| &group.conventions).chain([&self.conventions]) {
            let state = conventions.state.lock();
            metadata.extend(&state.metadata);
            display_name = state.display_name.clone().or(display_name);
            order = state.order.or(order);
            filters.extend(state.filters.iter().cloned());
        }
        if let Some(CorsMetadata::Policy(CorsPolicyMetadata(Err(error)))) = metadata.cors() {
            return Err(error.clone());
        }
        let display_name = display_name.unwrap_or_else(|| match &self.methods {
            Some(methods) => format!("HTTP: {} {text}", methods.join(", ")),
            None => text.clone(),
        });
        if self.body_parameters > 1 {
            return Err(Exception::invalid_operation(format!(
                "The handler of '{display_name}' has more than one parameter that reads the request body."
            )));
        }
        let request_delegate = self.request_delegate.clone()?(&EndpointBuild { services, filters })?;
        let endpoint = Endpoint::new(Some(request_delegate), metadata, display_name);
        Ok(Route {
            pattern,
            methods: self.methods.clone(),
            order: order.unwrap_or(self.order),
            endpoint: Arc::new(endpoint),
        })
    }
}

/// `IEndpointConventionBuilder`: customizes an endpoint, or every endpoint
/// of a group. See [`EndpointConventionBuilderExtensions`].
pub trait IEndpointConventionBuilder {
    /// Where the changes go.
    fn conventions(&self) -> &Conventions;
}

/// `WithName`, `WithTags`, `WithMetadata`, `WithDisplayName`, `WithOrder`.
pub trait EndpointConventionBuilderExtensions: IEndpointConventionBuilder {
    /// `WithMetadata(item)`: attaches a value, for middleware to find with
    /// `endpoint.metadata().get_metadata::<T>()`.
    fn with_metadata<T: Send + Sync + 'static>(&self, metadata: T) -> &Self {
        self.conventions().state.lock().metadata.add(metadata);
        self
    }

    /// `WithName(endpointName)`
    fn with_name(&self, name: impl Into<String>) -> &Self {
        self.with_metadata(EndpointNameMetadata(name.into()))
    }

    /// `WithTags(tags)`
    fn with_tags<S: Into<String>>(&self, tags: impl IntoIterator<Item = S>) -> &Self {
        self.with_metadata(TagsMetadata(tags.into_iter().map(Into::into).collect()))
    }

    /// `DisableCookieRedirect()`: to a request that must sign in first,
    /// cookie authentication answers with 401 (or 403) here, instead of
    /// redirecting to the login page. Endpoints that read or return JSON
    /// have this already.
    fn disable_cookie_redirect(&self) -> &Self {
        self.with_metadata(DisableCookieRedirectMetadata)
    }

    /// `AllowCookieRedirect()`: redirects to the login page, also from an
    /// endpoint that reads or returns JSON.
    fn allow_cookie_redirect(&self) -> &Self {
        self.with_metadata(AllowCookieRedirectAttribute)
    }

    /// `WithDisplayName(displayName)`: the name in logs and errors.
    fn with_display_name(&self, name: impl Into<String>) -> &Self {
        self.conventions().state.lock().display_name = Some(name.into());
        self
    }

    /// `WithOrder(order)`: endpoints with a lower order are tried first.
    /// The default is 0.
    fn with_order(&self, order: i32) -> &Self {
        self.conventions().state.lock().order = Some(order);
        self
    }
}

impl<T: IEndpointConventionBuilder + ?Sized> EndpointConventionBuilderExtensions for T {}

/// `RouteHandlerBuilder`: what the `map_*` methods return, to customize the
/// endpoint with [`EndpointConventionBuilderExtensions`].
#[derive(Clone)]
pub struct RouteHandlerBuilder {
    conventions: Arc<Conventions>,
}

impl IEndpointConventionBuilder for RouteHandlerBuilder {
    fn conventions(&self) -> &Conventions {
        &self.conventions
    }
}

impl fmt::Debug for RouteHandlerBuilder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RouteHandlerBuilder")
    }
}

/// Where endpoints are mapped: the data source, and the enclosing groups.
#[derive(Clone)]
pub struct EndpointRoutes {
    source: Arc<EndpointDataSource>,
    groups: Vec<Arc<Group>>,
}

impl EndpointRoutes {
    /// Maps endpoints into `source`, outside any group.
    pub fn new(source: Arc<EndpointDataSource>) -> Self {
        Self { source, groups: Vec::new() }
    }

    /// The endpoints mapped so far.
    pub fn data_source(&self) -> &Arc<EndpointDataSource> {
        &self.source
    }

    /// Remembers that a controller is mapped here. `false` if it was already.
    #[doc(hidden)]
    pub fn add_controller(&self, type_name: &str) -> bool {
        let prefix = self.groups.iter().map(|group| group.prefix.trim_matches('/')).filter(|prefix| !prefix.is_empty());
        let prefix = prefix.collect::<Vec<_>>().join("/").to_lowercase();
        self.source.controllers.lock().insert((prefix, type_name.to_owned()))
    }

    /// Maps a delegate, or the reason why there is none, which the
    /// application reports when it starts. `None` stands for every method.
    #[doc(hidden)]
    pub fn add_delegate(
        &self,
        pattern: &str,
        methods: Option<Vec<String>>,
        order: i32,
        request_delegate: Result<RequestDelegate>,
    ) -> RouteHandlerBuilder {
        let factory = request_delegate
            .map(|delegate| -> RequestDelegateFactory { Arc::new(move |build| Ok(build.request_delegate(&delegate))) });
        self.add_entry(pattern, methods, order, factory, 0)
    }

    /// Like [`add_delegate`](Self::add_delegate), for a delegate that runs
    /// the endpoint's filters itself.
    #[doc(hidden)]
    pub fn add_delegate_factory(
        &self,
        pattern: &str,
        methods: Option<Vec<String>>,
        order: i32,
        factory: Result<RequestDelegateFactory>,
    ) -> RouteHandlerBuilder {
        self.add_entry(pattern, methods, order, factory, 0)
    }

    fn add<M, H: IRouteHandler<M>>(
        &self,
        pattern: &str,
        methods: Option<Vec<String>>,
        order: i32,
        handler: H,
    ) -> RouteHandlerBuilder {
        let endpoint = self.add_entry(pattern, methods, order, Ok(handler_factory(handler)), H::BODY_PARAMETERS);
        if H::JSON {
            endpoint.disable_cookie_redirect();
        }
        endpoint
    }

    fn add_entry(
        &self,
        pattern: &str,
        methods: Option<Vec<String>>,
        order: i32,
        request_delegate: Result<RequestDelegateFactory>,
        body_parameters: usize,
    ) -> RouteHandlerBuilder {
        let conventions = Arc::<Conventions>::default();
        self.source.entries.lock().push(Entry {
            prefixes: self.groups.clone(),
            pattern: pattern.to_owned(),
            methods,
            order,
            request_delegate,
            body_parameters,
            conventions: conventions.clone(),
        });
        RouteHandlerBuilder { conventions }
    }
}

macro_rules! map_method {
    ($($name:ident $method:literal $dotnet:literal;)*) => {
        $(
            #[doc = concat!("`", $dotnet, "(pattern, handler)`: an endpoint for `", $method, "` requests.")]
            fn $name<M, H: IRouteHandler<M>>(&self, pattern: &str, handler: H) -> RouteHandlerBuilder {
                self.map_methods(pattern, [$method], handler)
            }
        )*
    };
}

/// `IEndpointRouteBuilder`: maps endpoints with route templates to handlers.
///
/// ```
/// use rustnet_aspnetcore_http::{HttpResult, Json, Results};
/// use rustnet_aspnetcore_routing::*;
/// use std::sync::Arc;
///
/// #[derive(serde::Serialize, serde::Deserialize)]
/// struct Todo { id: u32, title: String }
///
/// trait ITodoStore: Send + Sync {
///     fn find(&self, id: u32) -> Option<Todo>;
///     fn add(&self, todo: &Todo);
/// }
///
/// async fn create(todos: Arc<dyn ITodoStore>, FromBody(todo): FromBody<Todo>) -> HttpResult {
///     todos.add(&todo);
///     Results::created(format!("/todos/{}", todo.id), todo)
/// }
///
/// fn configure(app: &impl IEndpointRouteBuilder) {
///     app.map_get("/", || "Hello World!");
///     let todos = app.map_group("/todos");
///     todos.map_get("/{id:int}", |FromRoute(id): FromRoute<u32>, todos: Arc<dyn ITodoStore>| async move {
///         match todos.find(id) {
///             Some(todo) => Results::ok(todo),
///             None => Results::not_found(),
///         }
///     });
///     todos.map_post("/", create).with_name("CreateTodo");
/// }
/// ```
///
/// Handlers are functions or closures, `async` or not. See
/// [`IBindableFromHttpContext`](crate::IBindableFromHttpContext) for their
/// parameters and [`IResult`](rustnet_aspnetcore_http::IResult) for what
/// they return.
///
/// A mistake in a template or handler is reported when the application
/// starts, as an error from `run`.
pub trait IEndpointRouteBuilder {
    /// Where the endpoints go.
    fn routes(&self) -> &EndpointRoutes;

    /// `MapMethods(pattern, httpMethods, handler)`
    fn map_methods<'m, M, H: IRouteHandler<M>>(
        &self,
        pattern: &str,
        methods: impl IntoIterator<Item = &'m str>,
        handler: H,
    ) -> RouteHandlerBuilder {
        let methods = methods.into_iter().map(str::to_ascii_uppercase).collect();
        self.routes().add(pattern, Some(methods), 0, handler)
    }

    map_method! {
        map_get "GET" "MapGet";
        map_post "POST" "MapPost";
        map_put "PUT" "MapPut";
        map_delete "DELETE" "MapDelete";
        map_patch "PATCH" "MapPatch";
    }

    /// `Map(pattern, handler)`: an endpoint for every method.
    fn map<M, H: IRouteHandler<M>>(&self, pattern: &str, handler: H) -> RouteHandlerBuilder {
        self.routes().add(pattern, None, 0, handler)
    }

    /// `MapFallback(handler)`: handles requests no other endpoint matches,
    /// except those that look like files (`/app.js`).
    fn map_fallback<M, H: IRouteHandler<M>>(&self, handler: H) -> RouteHandlerBuilder {
        self.map_fallback_with_pattern("{*path:nonfile}", handler)
    }

    /// `MapFallback(pattern, handler)`
    fn map_fallback_with_pattern<M, H: IRouteHandler<M>>(&self, pattern: &str, handler: H) -> RouteHandlerBuilder {
        let builder = self.routes().add(pattern, None, i32::MAX, handler);
        builder.with_display_name(format!("Fallback {pattern}"));
        builder
    }

    /// `MapGroup(prefix)`: endpoints that share a prefix, whose template may
    /// have parameters. Conventions set on the group apply to all of them.
    fn map_group(&self, prefix: &str) -> RouteGroupBuilder {
        let group = Arc::new(Group { prefix: prefix.to_owned(), conventions: Arc::default() });
        let conventions = group.conventions.clone();
        let mut routes = self.routes().clone();
        routes.groups.push(group);
        RouteGroupBuilder { routes, conventions }
    }
}

impl IEndpointRouteBuilder for EndpointRoutes {
    fn routes(&self) -> &EndpointRoutes {
        self
    }
}

impl fmt::Debug for EndpointRoutes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.source.fmt(f)
    }
}

/// `RouteGroupBuilder`: from [`IEndpointRouteBuilder::map_group`].
#[derive(Clone)]
pub struct RouteGroupBuilder {
    routes: EndpointRoutes,
    conventions: Arc<Conventions>,
}

impl IEndpointRouteBuilder for RouteGroupBuilder {
    fn routes(&self) -> &EndpointRoutes {
        &self.routes
    }
}

impl IEndpointConventionBuilder for RouteGroupBuilder {
    fn conventions(&self) -> &Conventions {
        &self.conventions
    }
}

impl fmt::Debug for RouteGroupBuilder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RouteGroupBuilder")
    }
}
