//! `IAuthorizationRequirement`, `IAuthorizationHandler` and
//! `AuthorizationHandlerContext`

use parking_lot::Mutex;
use rustnet_security_claims::ClaimsPrincipal;
use rustnet_system::Result;
use std::any::{Any, TypeId};
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

/// The `Task<T>` of the interfaces in this crate.
pub type AuthorizationFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T>> + Send + 'a>>;

/// `IAuthorizationRequirement`: something a policy requires. An
/// [`AuthorizationHandler`] checks it; see the [crate's example](crate).
pub trait IAuthorizationRequirement: Send + Sync + 'static {
    /// For a requirement that needs no handler (one that is its own
    /// `AuthorizationHandler` in .NET): whether it is met. If not, handlers
    /// can still meet it.
    fn check_async<'a>(&'a self, context: &'a AuthorizationHandlerContext) -> AuthorizationFuture<'a, bool> {
        let _ = context;
        Box::pin(std::future::ready(Ok(false)))
    }

    /// `ToString()`: names the requirement in logs. The type's name by default.
    fn describe(&self) -> String {
        std::any::type_name::<Self>().to_owned()
    }
}

/// An [`IAuthorizationRequirement`] of any type, in a policy.
#[derive(Clone)]
pub struct AuthorizationRequirement {
    requirement: Arc<dyn IAuthorizationRequirement>,
    /// The same one.
    any: Arc<dyn Any + Send + Sync>,
}

impl AuthorizationRequirement {
    /// Wraps `requirement`.
    pub fn new<R: IAuthorizationRequirement>(requirement: R) -> Self {
        let requirement = Arc::new(requirement);
        Self { any: requirement.clone(), requirement }
    }

    /// `requirement as R`
    pub fn downcast_ref<R: IAuthorizationRequirement>(&self) -> Option<&R> {
        self.any.downcast_ref()
    }

    pub(crate) fn as_requirement(&self) -> &dyn IAuthorizationRequirement {
        &*self.requirement
    }

    /// Whether `requirement` is this very one, not one like it.
    fn is<R: IAuthorizationRequirement>(&self, requirement: &R) -> bool {
        (*self.any).type_id() == TypeId::of::<R>()
            && std::ptr::eq(Arc::as_ptr(&self.any).cast::<()>(), std::ptr::from_ref(requirement).cast())
    }
}

impl fmt::Debug for AuthorizationRequirement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.requirement.describe())
    }
}

/// `AuthorizationHandler<TRequirement>`: checks requirements of one type.
/// Several handlers can check the same type: it is enough if one succeeds.
///
/// Register it as an [`IAuthorizationHandler`] service; see the
/// [crate's example](crate). With a resource, such as the document the user
/// wants to edit, look at [`AuthorizationHandlerContext::resource`].
pub trait AuthorizationHandler: Send + Sync + 'static {
    /// The type of requirement.
    type Requirement: IAuthorizationRequirement;

    /// `HandleRequirementAsync(context, requirement)`: call
    /// `context.succeed(requirement)` if it is met. Do nothing if not, so
    /// that other handlers can decide.
    fn handle_requirement_async(
        &self,
        context: &AuthorizationHandlerContext,
        requirement: &Self::Requirement,
    ) -> impl Future<Output = Result<()>> + Send;
}

/// `IAuthorizationHandler`: checks any of the requirements. Implemented by
/// every [`AuthorizationHandler`].
pub trait IAuthorizationHandler: Send + Sync {
    /// `HandleAsync(context)`
    fn handle_async<'a>(&'a self, context: &'a AuthorizationHandlerContext) -> AuthorizationFuture<'a, ()>;
}

impl<H: AuthorizationHandler> IAuthorizationHandler for H {
    fn handle_async<'a>(&'a self, context: &'a AuthorizationHandlerContext) -> AuthorizationFuture<'a, ()> {
        Box::pin(async move {
            for requirement in context.requirements().iter().filter_map(AuthorizationRequirement::downcast_ref) {
                self.handle_requirement_async(context, requirement).await?;
            }
            Ok(())
        })
    }
}

/// `AuthorizationHandlerContext`: what is being authorized, and how far that
/// has come.
pub struct AuthorizationHandlerContext {
    requirements: Vec<AuthorizationRequirement>,
    user: ClaimsPrincipal,
    resource: Option<Arc<dyn Any + Send + Sync>>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// By index in `requirements`.
    met: Vec<bool>,
    fail_called: bool,
    reasons: Vec<String>,
}

impl AuthorizationHandlerContext {
    /// `new AuthorizationHandlerContext(requirements, user, resource)`
    pub fn new(
        requirements: Vec<AuthorizationRequirement>,
        user: ClaimsPrincipal,
        resource: Option<Arc<dyn Any + Send + Sync>>,
    ) -> Self {
        let state = State { met: vec![false; requirements.len()], ..State::default() };
        Self { requirements, user, resource, state: Mutex::new(state) }
    }

    /// `User`
    pub fn user(&self) -> &ClaimsPrincipal {
        &self.user
    }

    /// `Resource as T`: what the user wants to use. For an endpoint's policy,
    /// the [`HttpContext`](rustnet_aspnetcore_http::HttpContext).
    pub fn resource<T: Send + Sync + 'static>(&self) -> Option<&T> {
        self.resource.as_deref()?.downcast_ref()
    }

    /// `Requirements`
    pub fn requirements(&self) -> &[AuthorizationRequirement] {
        &self.requirements
    }

    /// `PendingRequirements`: those not met yet.
    pub fn pending_requirements(&self) -> Vec<AuthorizationRequirement> {
        let state = self.state.lock();
        self.requirements.iter().zip(&state.met).filter(|(_, met)| !**met).map(|(r, _)| r.clone()).collect()
    }

    /// `Succeed(requirement)`: `requirement`, which must be the reference the
    /// handler got, is met.
    pub fn succeed<R: IAuthorizationRequirement>(&self, requirement: &R) {
        let mut state = self.state.lock();
        for (index, existing) in self.requirements.iter().enumerate() {
            if existing.is(requirement) {
                state.met[index] = true;
            }
        }
    }

    pub(crate) fn succeed_at(&self, index: usize) {
        self.state.lock().met[index] = true;
    }

    /// `Fail()`: refuses, even if every requirement is met.
    pub fn fail(&self) {
        self.state.lock().fail_called = true;
    }

    /// `Fail(reason)`
    pub fn fail_with_reason(&self, reason: impl Into<String>) {
        let mut state = self.state.lock();
        state.fail_called = true;
        state.reasons.push(reason.into());
    }

    /// `HasFailed`: whether `fail` was called.
    pub fn has_failed(&self) -> bool {
        self.state.lock().fail_called
    }

    /// `HasSucceeded`: whether there are requirements, all are met, and
    /// `fail` wasn't called.
    pub fn has_succeeded(&self) -> bool {
        let state = self.state.lock();
        !state.fail_called && !state.met.is_empty() && state.met.iter().all(|met| *met)
    }

    pub(crate) fn take_reasons(&self) -> Vec<String> {
        std::mem::take(&mut self.state.lock().reasons)
    }
}

impl fmt::Debug for AuthorizationHandlerContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AuthorizationHandlerContext")
            .field("requirements", &self.requirements)
            .field("has_succeeded", &self.has_succeeded())
            .field("has_failed", &self.has_failed())
            .finish_non_exhaustive()
    }
}
