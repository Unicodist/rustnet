//! `AuthenticationHandler<TOptions>`

use crate::{
    AuthenticateResult, AuthenticationHttpContextExtensions, AuthenticationProperties, AuthenticationScheme,
    AuthenticationSchemeOptions,
};
use rustnet_aspnetcore_http::{HttpContext, PathString, StatusCodes};
use rustnet_extensions_dependency_injection_abstractions::{ActivatorUtilities, Injectable, ServiceProviderExt};
use rustnet_extensions_logging_abstractions::{
    ILogger, ILoggerFactory, NullLogger, category_name_of, log_debug, log_information,
};
use rustnet_extensions_options::IOptionsMonitor;
use rustnet_security_claims::ClaimsPrincipal;
use rustnet_system::{Exception, Result};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use tokio::sync::OnceCell;

/// The `Task<T>` of the interfaces in this crate that are used as services.
pub type AuthenticationFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T>> + Send + 'a>>;

/// `AuthenticationHandler<TOptions>`: how one scheme finds out who sent a
/// request. See the [crate's example](crate).
///
/// The container creates it (derive `Injectable`) for each request that needs
/// it, so it can have scoped dependencies.
pub trait AuthenticationHandler: Send + Sync + Sized + 'static {
    /// The scheme's options, configured when it is added.
    type Options: Default + Send + Sync + 'static;

    /// Whether a challenge first authenticates the request, so that
    /// [`authenticate_result`](AuthenticationHandlerContext::authenticate_result)
    /// says what is wrong with it.
    const AUTHENTICATES_BEFORE_CHALLENGE: bool = true;

    /// The part of `options` that every scheme in .NET has: return it to
    /// support forwarding to other schemes. `None` by default.
    fn scheme_options(options: &Self::Options) -> Option<&AuthenticationSchemeOptions> {
        let _ = options;
        None
    }

    /// `HandleAuthenticateAsync()`: runs at most once per request. Return
    /// [`AuthenticateResult::fail`] for bad credentials; an `Err` is an
    /// unexpected failure and ends the request with a 500 response.
    fn handle_authenticate_async(
        &self,
        context: &AuthenticationHandlerContext<Self::Options>,
    ) -> impl Future<Output = Result<AuthenticateResult>> + Send;

    /// `HandleChallengeAsync(properties)`: an anonymous user asks for
    /// something that requires signing in. Responds with 401 by default.
    fn handle_challenge_async(
        &self,
        context: &AuthenticationHandlerContext<Self::Options>,
        properties: &AuthenticationProperties,
    ) -> impl Future<Output = Result<()>> + Send {
        let _ = properties;
        async { context.http_context().response().set_status_code(StatusCodes::STATUS_401_UNAUTHORIZED) }
    }

    /// `HandleForbiddenAsync(properties)`: the user is known but lacks
    /// permission. Responds with 403 by default.
    fn handle_forbidden_async(
        &self,
        context: &AuthenticationHandlerContext<Self::Options>,
        properties: &AuthenticationProperties,
    ) -> impl Future<Output = Result<()>> + Send {
        let _ = properties;
        async { context.http_context().response().set_status_code(StatusCodes::STATUS_403_FORBIDDEN) }
    }

    /// `HandleSignInAsync(user, properties)`: remembers `user` for the
    /// client's next requests. Fails by default: most schemes can't
    /// (`SignInAuthenticationHandler`).
    fn handle_sign_in_async(
        &self,
        context: &AuthenticationHandlerContext<Self::Options>,
        user: ClaimsPrincipal,
        properties: AuthenticationProperties,
    ) -> impl Future<Output = Result<()>> + Send {
        let _ = (user, properties);
        async { Err(cannot::<Self>(context.scheme().name(), "sign_in_async")) }
    }

    /// `HandleSignOutAsync(properties)`: forgets the user. Fails by default
    /// (`SignOutAuthenticationHandler`).
    fn handle_sign_out_async(
        &self,
        context: &AuthenticationHandlerContext<Self::Options>,
        properties: &AuthenticationProperties,
    ) -> impl Future<Output = Result<()>> + Send {
        let _ = properties;
        async { Err(cannot::<Self>(context.scheme().name(), "sign_out_async")) }
    }
}

fn cannot<H>(scheme: &str, method: &str) -> Exception {
    Exception::invalid_operation(format!(
        "The authentication handler registered for scheme '{scheme}' is '{}' which cannot be used for {method}. Did \
         you forget to call add_authentication().add_cookie() and to name the scheme \"Cookies\", either in \
         {method}_with or as the default?",
        category_name_of::<H>()
    ))
}

/// `IAuthenticationFeature`: the path of the request when the authentication
/// middleware saw it, before `map_branch` and the like changed it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthenticationFeature {
    /// `OriginalPath`
    pub original_path: PathString,
    /// `OriginalPathBase`
    pub original_path_base: PathString,
}

/// What an [`AuthenticationHandler`] works with: the properties of its base
/// class in .NET.
pub struct AuthenticationHandlerContext<O> {
    http_context: HttpContext,
    options: Arc<O>,
    scheme: Arc<AuthenticationScheme>,
    logger: Arc<dyn ILogger>,
    result: Option<AuthenticateResult>,
}

impl<O> AuthenticationHandlerContext<O> {
    /// `Context`
    pub fn http_context(&self) -> &HttpContext {
        &self.http_context
    }

    /// `Options`
    pub fn options(&self) -> &Arc<O> {
        &self.options
    }

    /// `Scheme`
    pub fn scheme(&self) -> &AuthenticationScheme {
        &self.scheme
    }

    /// `Logger`
    pub fn logger(&self) -> &Arc<dyn ILogger> {
        &self.logger
    }

    /// `HandleAuthenticateOnceSafeAsync()`: during a challenge, what
    /// authenticating the request came to.
    pub fn authenticate_result(&self) -> Option<&AuthenticateResult> {
        self.result.as_ref()
    }

    /// `OriginalPath`
    pub fn original_path(&self) -> PathString {
        let feature = self.http_context.features().get::<AuthenticationFeature>();
        feature.map_or_else(|| self.http_context.request().path(), |feature| feature.original_path.clone())
    }

    /// `OriginalPathBase`
    pub fn original_path_base(&self) -> PathString {
        let feature = self.http_context.features().get::<AuthenticationFeature>();
        feature.map_or_else(|| self.http_context.request().path_base(), |feature| feature.original_path_base.clone())
    }

    /// `BuildRedirectUri(targetPath)`: the absolute URL of a path, with its
    /// query, of this application.
    pub fn build_redirect_uri(&self, target_path: &str) -> String {
        let request = self.http_context.request();
        let base = self.original_path_base().to_uri_component();
        format!("{}://{}{base}{target_path}", request.scheme(), request.host())
    }
}

/// `IClaimsTransformation`: changes the user after a scheme authenticated
/// them, for example to add roles from a database. Register it as a service,
/// of any lifetime. It runs once per request and scheme, and can't
/// authenticate with that scheme itself, which fails.
///
/// ```
/// use rustnet_aspnetcore_authentication::{AuthenticationFuture, IClaimsTransformation};
/// use rustnet_aspnetcore_http::{Claim, ClaimTypes, ClaimsIdentity, ClaimsPrincipal};
/// use rustnet_extensions_dependency_injection_abstractions::{Injectable, ServiceCollection};
///
/// #[derive(Injectable)]
/// #[injectable(implements(dyn IClaimsTransformation))]
/// struct AddRoles {}
///
/// impl IClaimsTransformation for AddRoles {
///     fn transform_async(&self, mut principal: ClaimsPrincipal) -> AuthenticationFuture<'_, ClaimsPrincipal> {
///         Box::pin(async move {
///             if principal.name() == Some("Ada") {
///                 principal.add_identity(ClaimsIdentity::new([Claim::new(ClaimTypes::ROLE, "admin")], "Roles"));
///             }
///             Ok(principal)
///         })
///     }
/// }
///
/// fn configure(services: &mut ServiceCollection) {
///     services.add_scoped::<dyn IClaimsTransformation, AddRoles>();
/// }
/// ```
pub trait IClaimsTransformation: Send + Sync {
    /// `TransformAsync(principal)`
    fn transform_async(&self, principal: ClaimsPrincipal) -> AuthenticationFuture<'_, ClaimsPrincipal>;
}

/// `IAuthenticationHandler`: a handler of any type. It must not hold the
/// `HttpContext`, which holds it.
pub(crate) trait IAuthenticationHandler: Send + Sync {
    fn authenticate_async<'a>(&'a self, context: &'a HttpContext) -> AuthenticationFuture<'a, AuthenticateResult>;

    fn challenge_async<'a>(
        &'a self,
        context: &'a HttpContext,
        properties: &'a AuthenticationProperties,
    ) -> AuthenticationFuture<'a, ()>;

    fn forbid_async<'a>(
        &'a self,
        context: &'a HttpContext,
        properties: &'a AuthenticationProperties,
    ) -> AuthenticationFuture<'a, ()>;

    fn sign_in_async<'a>(
        &'a self,
        context: &'a HttpContext,
        user: ClaimsPrincipal,
        properties: AuthenticationProperties,
    ) -> AuthenticationFuture<'a, ()>;

    fn sign_out_async<'a>(
        &'a self,
        context: &'a HttpContext,
        properties: &'a AuthenticationProperties,
    ) -> AuthenticationFuture<'a, ()>;
}

pub(crate) type HandlerFactory =
    fn(&HttpContext, &Arc<AuthenticationScheme>) -> Result<Arc<dyn IAuthenticationHandler>>;

pub(crate) struct SchemeHandler<H: AuthenticationHandler> {
    handler: H,
    options: Arc<H::Options>,
    scheme: Arc<AuthenticationScheme>,
    logger: Arc<dyn ILogger>,
    result: OnceCell<AuthenticateResult>,
}

impl<H: AuthenticationHandler + Injectable> SchemeHandler<H> {
    pub fn create(
        context: &HttpContext,
        scheme: &Arc<AuthenticationScheme>,
    ) -> Result<Arc<dyn IAuthenticationHandler>> {
        let services = context.request_services();
        let options = services.get_required_service::<dyn IOptionsMonitor<H::Options>>()?.get(scheme.name())?;
        let logger = match services.get_service::<dyn ILoggerFactory>()? {
            Some(loggers) => loggers.create_logger(category_name_of::<H>()),
            None => NullLogger::instance(),
        };
        let handler = ActivatorUtilities::create_instance::<H>(services)?;
        Ok(Arc::new(Self { handler, options, scheme: scheme.clone(), logger, result: OnceCell::new() }))
    }
}

impl<H: AuthenticationHandler> SchemeHandler<H> {
    fn context(
        &self,
        context: &HttpContext,
        result: Option<AuthenticateResult>,
    ) -> AuthenticationHandlerContext<H::Options> {
        AuthenticationHandlerContext {
            http_context: context.clone(),
            options: self.options.clone(),
            scheme: self.scheme.clone(),
            logger: self.logger.clone(),
            result,
        }
    }

    async fn authenticate(&self, context: &HttpContext) -> Result<AuthenticateResult> {
        let result = self.handler.handle_authenticate_async(&self.context(context, None)).await?;
        let scheme = self.scheme.name();
        let Some(ticket) = result.ticket() else {
            match result.failure() {
                Some(failure) => log_information!(
                    self.logger,
                    event_id = 7,
                    "{AuthenticationScheme} was not authenticated. Failure message: {FailureMessage}",
                    scheme,
                    failure.message()
                ),
                None => log_debug!(
                    self.logger,
                    event_id = 9,
                    "AuthenticationScheme: {AuthenticationScheme} was not authenticated.",
                    scheme
                ),
            }
            return Ok(result);
        };
        log_debug!(
            self.logger,
            event_id = 8,
            "AuthenticationScheme: {AuthenticationScheme} was successfully authenticated.",
            scheme
        );
        let Some(transformation) = context.request_services().get_service::<dyn IClaimsTransformation>()? else {
            return Ok(result);
        };
        let principal = transformation.transform_async(ticket.principal().clone()).await?;
        Ok(AuthenticateResult::success(ticket.clone().replace_principal(principal)))
    }

    /// `HandleAuthenticateOnceAsync()`: with this scheme itself, wherever it
    /// forwards to.
    async fn authenticate_once(&self, context: &HttpContext) -> Result<AuthenticateResult> {
        if let Some(result) = self.result.get() {
            return Ok(result.clone());
        }
        let this = std::ptr::from_ref(self) as usize;
        let mut around = AUTHENTICATING.try_with(Clone::clone).unwrap_or_default();
        if around.contains(&this) {
            // Would wait for itself forever.
            return Err(Exception::invalid_operation(format!(
                "The scheme '{}' can't be asked to authenticate while it is authenticating the same request.",
                self.scheme.name()
            )));
        }
        around.push(this);
        let result = self.result.get_or_try_init(|| AUTHENTICATING.scope(around, self.authenticate(context)));
        result.await.cloned()
    }

    /// The scheme that does `operation` in place of this one.
    fn target(&self, operation: Operation, context: &HttpContext) -> Option<String> {
        H::scheme_options(&self.options)?.resolve_target(operation, self.scheme.name(), context)
    }

    /// Runs `run`, which passes `operation` on to `target`.
    async fn forward<T>(&self, operation: Operation, target: &str, run: impl Future<Output = Result<T>>) -> Result<T> {
        let mut around = FORWARDING.try_with(Clone::clone).unwrap_or_default();
        let this = (operation, std::ptr::from_ref(self) as usize);
        if around.contains(&this) {
            // Would go round in circles forever.
            return Err(Exception::invalid_operation(format!(
                "The scheme '{}' forwards to '{target}', which forwards back to it.",
                self.scheme.name()
            )));
        }
        around.push(this);
        FORWARDING.scope(around, run).await
    }
}

/// What can be forwarded to another scheme.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Operation {
    Authenticate,
    Challenge,
    Forbid,
    SignIn,
    SignOut,
}

tokio::task_local! {
    /// What is being forwarded around the current code, and by which
    /// handlers.
    static FORWARDING: Vec<(Operation, usize)>;

    /// The handlers that are authenticating around the current code, by
    /// address.
    static AUTHENTICATING: Vec<usize>;
}

impl<H: AuthenticationHandler> IAuthenticationHandler for SchemeHandler<H> {
    fn authenticate_async<'a>(&'a self, context: &'a HttpContext) -> AuthenticationFuture<'a, AuthenticateResult> {
        Box::pin(async move {
            if let Some(target) = self.target(Operation::Authenticate, context) {
                let run = context.authenticate_async_with_scheme(&target);
                return self.forward(Operation::Authenticate, &target, run).await;
            }
            self.authenticate_once(context).await
        })
    }

    fn challenge_async<'a>(
        &'a self,
        context: &'a HttpContext,
        properties: &'a AuthenticationProperties,
    ) -> AuthenticationFuture<'a, ()> {
        Box::pin(async move {
            if let Some(target) = self.target(Operation::Challenge, context) {
                let run = context.challenge_async_with(Some(&target), properties);
                return self.forward(Operation::Challenge, &target, run).await;
            }
            let result = if H::AUTHENTICATES_BEFORE_CHALLENGE {
                Some(self.authenticate_once(context).await.unwrap_or_else(AuthenticateResult::fail))
            } else {
                None
            };
            self.handler.handle_challenge_async(&self.context(context, result), properties).await?;
            log_information!(
                self.logger,
                event_id = 12,
                "AuthenticationScheme: {AuthenticationScheme} was challenged.",
                self.scheme.name()
            );
            Ok(())
        })
    }

    fn forbid_async<'a>(
        &'a self,
        context: &'a HttpContext,
        properties: &'a AuthenticationProperties,
    ) -> AuthenticationFuture<'a, ()> {
        Box::pin(async move {
            if let Some(target) = self.target(Operation::Forbid, context) {
                let run = context.forbid_async_with(Some(&target), properties);
                return self.forward(Operation::Forbid, &target, run).await;
            }
            self.handler.handle_forbidden_async(&self.context(context, None), properties).await?;
            log_information!(
                self.logger,
                event_id = 13,
                "AuthenticationScheme: {AuthenticationScheme} was forbidden.",
                self.scheme.name()
            );
            Ok(())
        })
    }

    fn sign_in_async<'a>(
        &'a self,
        context: &'a HttpContext,
        user: ClaimsPrincipal,
        properties: AuthenticationProperties,
    ) -> AuthenticationFuture<'a, ()> {
        Box::pin(async move {
            if let Some(target) = self.target(Operation::SignIn, context) {
                let run = context.sign_in_async_with(Some(&target), user, properties);
                return self.forward(Operation::SignIn, &target, run).await;
            }
            self.handler.handle_sign_in_async(&self.context(context, None), user, properties).await?;
            log_information!(
                self.logger,
                event_id = 10,
                "AuthenticationScheme: {AuthenticationScheme} signed in.",
                self.scheme.name()
            );
            Ok(())
        })
    }

    fn sign_out_async<'a>(
        &'a self,
        context: &'a HttpContext,
        properties: &'a AuthenticationProperties,
    ) -> AuthenticationFuture<'a, ()> {
        Box::pin(async move {
            if let Some(target) = self.target(Operation::SignOut, context) {
                let run = context.sign_out_async_with(Some(&target), properties);
                return self.forward(Operation::SignOut, &target, run).await;
            }
            self.handler.handle_sign_out_async(&self.context(context, None), properties).await?;
            log_information!(
                self.logger,
                event_id = 11,
                "AuthenticationScheme: {AuthenticationScheme} signed out.",
                self.scheme.name()
            );
            Ok(())
        })
    }
}
