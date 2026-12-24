//! `Endpoint` and `EndpointMetadataCollection`.

use crate::RequestDelegate;
use std::any::Any;
use std::fmt;
use std::sync::Arc;

/// `EndpointMetadataCollection`: values attached to an endpoint, such as its
/// name or authorization policies, looked up by type.
#[derive(Clone, Default)]
pub struct EndpointMetadataCollection {
    items: Vec<Arc<dyn Any + Send + Sync>>,
}

impl EndpointMetadataCollection {
    /// `EndpointMetadataCollection.Empty`
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a value. Later values win in [`get_metadata`](Self::get_metadata).
    pub fn add<T: Send + Sync + 'static>(&mut self, metadata: T) {
        self.items.push(Arc::new(metadata));
    }

    /// Adds the values of `other` after these.
    pub fn extend(&mut self, other: &EndpointMetadataCollection) {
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

/// `Endpoint`: something routing can select for a request, with the
/// delegate that handles it and its metadata.
#[derive(Debug)]
pub struct Endpoint {
    request_delegate: Option<RequestDelegate>,
    metadata: EndpointMetadataCollection,
    display_name: String,
}

impl Endpoint {
    /// `new Endpoint(requestDelegate, metadata, displayName)`
    pub fn new(
        request_delegate: Option<RequestDelegate>,
        metadata: EndpointMetadataCollection,
        display_name: impl Into<String>,
    ) -> Self {
        Self { request_delegate, metadata, display_name: display_name.into() }
    }

    /// `RequestDelegate`
    pub fn request_delegate(&self) -> Option<&RequestDelegate> {
        self.request_delegate.as_ref()
    }

    /// `Metadata`
    pub fn metadata(&self) -> &EndpointMetadataCollection {
        &self.metadata
    }

    /// `DisplayName`
    pub fn display_name(&self) -> &str {
        &self.display_name
    }
}

impl fmt::Display for Endpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.display_name)
    }
}
