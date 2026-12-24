//! `JwtBearerEvents` and its contexts

use crate::{JsonWebToken, JwtBearerOptions};
use parking_lot::Mutex;
use rustnet_aspnetcore_authentication::{
    AuthenticateResult, AuthenticationFuture, AuthenticationHandlerContext, AuthenticationTicket,
};
use rustnet_aspnetcore_http::HttpContext;
use rustnet_security_claims::ClaimsPrincipal;
use rustnet_system::{Exception, Result};
use std::fmt;
use std::future::Future;
use std::sync::Arc;

type Event<C> = Option<Arc<dyn Fn(C) -> AuthenticationFuture<'static, ()> + Send + Sync>>;

/// `JwtBearerEvents`: functions called while a request is authenticated.
/// Setting one replaces the one before.
///
/// While the token is being checked, an event can't ask the `HttpContext` to
/// authenticate or for the token with the same scheme, which fails: use
/// [`TokenValidatedContext::security_token`].
///
/// ```
/// use rustnet_aspnetcore_authentication_jwt_bearer::JwtBearerOptions;
///
/// let mut options = JwtBearerOptions::default();
/// // Browsers can't set headers on WebSocket requests.
/// options.events.on_message_received(|context| async move {
///     let request = context.http_context().request();
///     if request.path().starts_with_segments("/live").is_some() {
///         if let Some(token) = request.query().get("access_token") {
///             context.set_token(token);
///         }
///     }
///     Ok(())
/// });
/// options.events.on_token_validated(|context| async move {
///     if context.principal().has_claim("banned", "true") {
///         context.fail("The user is banned.");
///     }
///     Ok(())
/// });
/// ```
#[derive(Clone, Default)]
pub struct JwtBearerEvents {
    pub(crate) message_received: Event<MessageReceivedContext>,
    pub(crate) token_validated: Event<TokenValidatedContext>,
    pub(crate) authentication_failed: Event<AuthenticationFailedContext>,
    pub(crate) challenge: Event<JwtBearerChallengeContext>,
    pub(crate) forbidden: Event<ForbiddenContext>,
}

macro_rules! events {
    ($($(#[$doc:meta])* $name:ident => $field:ident($context:ty);)*) => {
        impl JwtBearerEvents {
            $($(#[$doc])*
            pub fn $name<F, Fut>(&mut self, event: F) -> &mut Self
            where
                F: Fn($context) -> Fut + Send + Sync + 'static,
                Fut: Future<Output = Result<()>> + Send + 'static,
            {
                self.$field = Some(Arc::new(move |context| Box::pin(event(context))));
                self
            })*
        }

        impl fmt::Debug for JwtBearerEvents {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_struct("JwtBearerEvents")$(.field(stringify!($field), &self.$field.is_some()))*.finish()
            }
        }
    };
}

events! {
    /// `OnMessageReceived`: before the `Authorization` header is read, to
    /// take the token from somewhere else.
    on_message_received => message_received(MessageReceivedContext);
    /// `OnTokenValidated`: the token is valid. Can still refuse it, or
    /// change the user.
    on_token_validated => token_validated(TokenValidatedContext);
    /// `OnAuthenticationFailed`: the token is not valid.
    on_authentication_failed => authentication_failed(AuthenticationFailedContext);
    /// `OnChallenge`: before the 401 response is written.
    on_challenge => challenge(JwtBearerChallengeContext);
    /// `OnForbidden`: before the 403 response is sent, which can still be
    /// given a body.
    on_forbidden => forbidden(ForbiddenContext);
}

pub(crate) async fn raise<C>(event: &Event<C>, context: C) -> Result<()> {
    match event {
        Some(event) => event(context).await,
        None => Ok(()),
    }
}

/// `BaseContext<JwtBearerOptions>`
#[derive(Clone)]
struct Base {
    http_context: HttpContext,
    options: Arc<JwtBearerOptions>,
    scheme: Arc<str>,
}

impl Base {
    fn new(context: &AuthenticationHandlerContext<JwtBearerOptions>) -> Self {
        Self {
            http_context: context.http_context().clone(),
            options: context.options().clone(),
            scheme: context.scheme().name().into(),
        }
    }
}

/// The members all contexts have.
macro_rules! base_context {
    ($context:ident) => {
        impl $context {
            /// `HttpContext`
            pub fn http_context(&self) -> &HttpContext {
                &self.base.http_context
            }

            /// `Options`
            pub fn options(&self) -> &JwtBearerOptions {
                &self.base.options
            }

            /// `Scheme.Name`
            pub fn scheme_name(&self) -> &str {
                &self.base.scheme
            }
        }

        impl fmt::Debug for $context {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_struct(stringify!($context)).field("scheme", &self.base.scheme).finish_non_exhaustive()
            }
        }
    };
}

/// `ResultContext`: the members of contexts that can decide the result.
macro_rules! result_context {
    ($context:ident) => {
        base_context!($context);

        impl $context {
            /// `NoResult()`: treats the request as one without a token.
            pub fn no_result(&self) {
                *self.result.lock() = Some(AuthenticateResult::no_result());
            }

            /// `Fail(failureMessage)`: refuses the request's credentials.
            pub fn fail(&self, message: impl Into<String>) {
                *self.result.lock() = Some(AuthenticateResult::fail_with_message(message));
            }

            /// `Principal = principal; Success();`: the request is from this
            /// user, whatever its token says.
            pub fn success(&self, principal: ClaimsPrincipal) {
                let ticket = AuthenticationTicket::new(principal, &self.base.scheme);
                *self.result.lock() = Some(AuthenticateResult::success(ticket));
            }

            pub(crate) fn take_result(&self) -> Option<AuthenticateResult> {
                self.result.lock().take()
            }
        }
    };
}

type SharedResult = Arc<Mutex<Option<AuthenticateResult>>>;

/// `MessageReceivedContext`
#[derive(Clone)]
pub struct MessageReceivedContext {
    base: Base,
    result: SharedResult,
    token: Arc<Mutex<Option<String>>>,
}

result_context!(MessageReceivedContext);

impl MessageReceivedContext {
    pub(crate) fn new(context: &AuthenticationHandlerContext<JwtBearerOptions>) -> Self {
        Self { base: Base::new(context), result: Arc::default(), token: Arc::default() }
    }

    /// `Token`: the one set by [`set_token`](Self::set_token).
    pub fn token(&self) -> Option<String> {
        self.token.lock().clone()
    }

    /// `Token = token`: uses this token instead of the one in the
    /// `Authorization` header.
    pub fn set_token(&self, token: impl Into<String>) {
        *self.token.lock() = Some(token.into());
    }
}

/// `TokenValidatedContext`
#[derive(Clone)]
pub struct TokenValidatedContext {
    base: Base,
    result: SharedResult,
    principal: Arc<Mutex<ClaimsPrincipal>>,
    security_token: Arc<JsonWebToken>,
}

result_context!(TokenValidatedContext);

impl TokenValidatedContext {
    pub(crate) fn new(
        context: &AuthenticationHandlerContext<JwtBearerOptions>,
        principal: ClaimsPrincipal,
        security_token: JsonWebToken,
    ) -> Self {
        Self {
            base: Base::new(context),
            result: Arc::default(),
            principal: Arc::new(Mutex::new(principal)),
            security_token: Arc::new(security_token),
        }
    }

    /// `Principal`: the user the token is about.
    pub fn principal(&self) -> ClaimsPrincipal {
        self.principal.lock().clone()
    }

    /// `Principal = principal`
    pub fn set_principal(&self, principal: ClaimsPrincipal) {
        *self.principal.lock() = principal;
    }

    /// `SecurityToken`
    pub fn security_token(&self) -> &JsonWebToken {
        &self.security_token
    }
}

/// `AuthenticationFailedContext`
#[derive(Clone)]
pub struct AuthenticationFailedContext {
    base: Base,
    result: SharedResult,
    exception: Exception,
}

result_context!(AuthenticationFailedContext);

impl AuthenticationFailedContext {
    pub(crate) fn new(context: &AuthenticationHandlerContext<JwtBearerOptions>, exception: Exception) -> Self {
        Self { base: Base::new(context), result: Arc::default(), exception }
    }

    /// `Exception`: why the token was refused; see
    /// [`SecurityTokenExceptionExt`](crate::SecurityTokenExceptionExt).
    pub fn exception(&self) -> &Exception {
        &self.exception
    }
}

/// `JwtBearerChallengeContext`: what the 401 response is going to say.
#[derive(Clone)]
pub struct JwtBearerChallengeContext {
    base: Base,
    authenticate_failure: Option<Exception>,
    details: Arc<Mutex<ChallengeDetails>>,
}

#[derive(Clone, Default)]
pub(crate) struct ChallengeDetails {
    pub error: Option<String>,
    pub error_description: Option<String>,
    pub error_uri: Option<String>,
    pub handled: bool,
}

base_context!(JwtBearerChallengeContext);

impl JwtBearerChallengeContext {
    pub(crate) fn new(
        context: &AuthenticationHandlerContext<JwtBearerOptions>,
        authenticate_failure: Option<Exception>,
        details: ChallengeDetails,
    ) -> Self {
        Self { base: Base::new(context), authenticate_failure, details: Arc::new(Mutex::new(details)) }
    }

    pub(crate) fn details(&self) -> ChallengeDetails {
        self.details.lock().clone()
    }

    /// `AuthenticateFailure`: why the token was refused, if there was one.
    pub fn authenticate_failure(&self) -> Option<&Exception> {
        self.authenticate_failure.as_ref()
    }

    /// `Error`: `invalid_token`, or `None` without a token.
    pub fn error(&self) -> Option<String> {
        self.details.lock().error.clone()
    }

    /// `Error = error`
    pub fn set_error(&self, error: Option<String>) {
        self.details.lock().error = error;
    }

    /// `ErrorDescription`
    pub fn error_description(&self) -> Option<String> {
        self.details.lock().error_description.clone()
    }

    /// `ErrorDescription = errorDescription`
    pub fn set_error_description(&self, error_description: Option<String>) {
        self.details.lock().error_description = error_description;
    }

    /// `ErrorUri`
    pub fn error_uri(&self) -> Option<String> {
        self.details.lock().error_uri.clone()
    }

    /// `ErrorUri = errorUri`: a page about the error.
    pub fn set_error_uri(&self, error_uri: Option<String>) {
        self.details.lock().error_uri = error_uri;
    }

    /// `HandleResponse()`: the event has written the response, status code
    /// included.
    pub fn handle_response(&self) {
        self.details.lock().handled = true;
    }
}

/// `ForbiddenContext`
#[derive(Clone)]
pub struct ForbiddenContext {
    base: Base,
}

base_context!(ForbiddenContext);

impl ForbiddenContext {
    pub(crate) fn new(context: &AuthenticationHandlerContext<JwtBearerOptions>) -> Self {
        Self { base: Base::new(context) }
    }
}
