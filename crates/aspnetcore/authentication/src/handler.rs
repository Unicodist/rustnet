//! `AuthenticationHandler<TOptions>`

use crate::{AuthenticateResult, AuthenticationProperties, AuthenticationScheme};
use rustnet_aspnetcore_http::{HttpContext, StatusCodes};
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
}

tokio::task_local! {
    /// The handlers that are authenticating around the current code, by
    /// address.
    static AUTHENTICATING: Vec<usize>;
}

impl<H: AuthenticationHandler> IAuthenticationHandler for SchemeHandler<H> {
    fn authenticate_async<'a>(&'a self, context: &'a HttpContext) -> AuthenticationFuture<'a, AuthenticateResult> {
        Box::pin(async move {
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
        })
    }

    fn challenge_async<'a>(
        &'a self,
        context: &'a HttpContext,
        properties: &'a AuthenticationProperties,
    ) -> AuthenticationFuture<'a, ()> {
        Box::pin(async move {
            let result = self.authenticate_async(context).await.unwrap_or_else(AuthenticateResult::fail);
            self.handler.handle_challenge_async(&self.context(context, Some(result)), properties).await?;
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
}
