//! `Endpoint` and `EndpointMetadataCollection`.

use crate::RequestDelegate;
use parking_lot::Mutex;
use std::any::{Any, TypeId};
use std::fmt;
use std::sync::{Arc, OnceLock};

/// `EndpointMetadataCollection`: values attached to an endpoint, such as its
/// name or authorization policies, looked up by type.
#[derive(Clone, Default)]
pub struct EndpointMetadataCollection {
    items: Vec<Arc<dyn Any + Send + Sync>>,
    requires_authorization: bool,
}

impl EndpointMetadataCollection {
    /// `EndpointMetadataCollection.Empty`
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a value. Later values win in [`get_metadata`](Self::get_metadata).
    pub fn add<T: Send + Sync + 'static>(&mut self, metadata: T) {
        let added = TypeId::of::<T>();
        self.requires_authorization |=
            added == TypeId::of::<AuthorizeAttribute>() || POLICY_TYPES.lock().contains(&added);
        self.items.push(Arc::new(metadata));
    }

    /// Adds the values of `other` after these.
    pub fn extend(&mut self, other: &EndpointMetadataCollection) {
        self.requires_authorization |= other.requires_authorization;
        self.items.extend(other.items.iter().cloned());
    }

    /// `GetMetadata<T>()`: the most significant (last added) value of type `T`.
    pub fn get_metadata<T: Send + Sync + 'static>(&self) -> Option<&T> {
        self.items.iter().rev().find_map(|item| item.downcast_ref())
    }

    /// `GetOrderedMetadata<T>()`: every value of type `T`, in the order added.
    pub fn get_ordered_metadata<T: Send + Sync + 'static>(&self) -> impl Iterator<Item = &T> + '_ {
        self.items.iter().filter_map(|item| item.downcast_ref())
    }

    /// Whether anything here requires authorization, so that the endpoint
    /// must not run before it was checked.
    #[doc(hidden)]
    pub fn requires_authorization(&self) -> bool {
        self.requires_authorization
    }

    /// `Count`
    pub fn count(&self) -> usize {
        self.items.len()
    }
}

impl fmt::Debug for EndpointMetadataCollection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "EndpointMetadataCollection({} items)", self.items.len())
    }
}

/// `AuthorizeAttribute`: metadata that makes an endpoint require
/// authorization, normally set with `require_authorization`. Without a policy
/// or roles, the default policy applies.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AuthorizeAttribute {
    /// `Policy`: the name of a policy the user must satisfy.
    pub policy: Option<String>,
    /// `Roles`: comma-separated roles, one of which the user must have.
    pub roles: Option<String>,
    /// `AuthenticationSchemes`: comma-separated schemes that say who the
    /// user is, instead of the default one.
    pub authentication_schemes: Option<String>,
}

impl AuthorizeAttribute {
    /// `[Authorize]`
    pub fn new() -> Self {
        Self::default()
    }

    /// `[Authorize(policy)]`
    pub fn with_policy(policy: impl Into<String>) -> Self {
        Self { policy: Some(policy.into()), ..Self::default() }
    }

    /// `[Authorize(Roles = roles)]`
    pub fn with_roles(roles: impl Into<String>) -> Self {
        Self { roles: Some(roles.into()), ..Self::default() }
    }
}

/// `AllowAnonymousAttribute`: metadata that lets everyone use an endpoint,
/// whatever else its metadata requires. Normally set with `allow_anonymous`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AllowAnonymousAttribute;

/// The types that hold authorization policies, which another crate defines.
/// It adds them before there can be a value of one.
static POLICY_TYPES: Mutex<Vec<TypeId>> = Mutex::new(Vec::new());

/// Makes endpoints with metadata of type `T` require authorization.
#[doc(hidden)]
pub fn add_authorization_policy_type<T: Send + Sync + 'static>() {
    let mut types = POLICY_TYPES.lock();
    if !types.contains(&TypeId::of::<T>()) {
        types.push(TypeId::of::<T>());
    }
}

/// The feature that says authorization middleware has run for this endpoint.
#[doc(hidden)]
#[derive(Debug)]
pub struct AuthorizationInvoked(pub Arc<Endpoint>);

/// `Endpoint`: something routing can select for a request, with the
/// delegate that handles it and its metadata.
pub struct Endpoint {
    request_delegate: Option<RequestDelegate>,
    metadata: EndpointMetadataCollection,
    display_name: String,
    authorization: OnceLock<Arc<dyn Any + Send + Sync>>,
}

impl Endpoint {
    /// `new Endpoint(requestDelegate, metadata, displayName)`
    pub fn new(
        request_delegate: Option<RequestDelegate>,
        metadata: EndpointMetadataCollection,
        display_name: impl Into<String>,
    ) -> Self {
        Self { request_delegate, metadata, display_name: display_name.into(), authorization: OnceLock::new() }
    }

    /// `RequestDelegate`
    pub fn request_delegate(&self) -> Option<&RequestDelegate> {
        self.request_delegate.as_ref()
    }

    /// `Metadata`
    pub fn metadata(&self) -> &EndpointMetadataCollection {
        &self.metadata
    }

    /// Where the authorization middleware keeps the endpoint's policy.
    #[doc(hidden)]
    pub fn authorization_cache(&self) -> &OnceLock<Arc<dyn Any + Send + Sync>> {
        &self.authorization
    }

    /// `DisplayName`
    pub fn display_name(&self) -> &str {
        &self.display_name
    }
}

impl fmt::Debug for Endpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Endpoint")
            .field("display_name", &self.display_name)
            .field("metadata", &self.metadata)
            .finish_non_exhaustive()
    }
}

impl fmt::Display for Endpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.display_name)
    }
}
