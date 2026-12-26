//! `HasQueryFilter`

use std::fmt;
use std::sync::Arc;

use rustnet_system::Result;

use crate::context::DbContext;
use crate::query::ExpressionNode;

/// `IQueryFilter`: a condition for all queries of an entity type. See
/// [`has_query_filter`](super::EntityTypeBuilder::has_query_filter).
#[derive(Clone)]
pub struct QueryFilter {
    name: Option<Arc<str>>,
    predicate: Arc<Predicate>,
}

/// It is asked for every query, because the values in it can be other ones then.
type Predicate = dyn Fn(&DbContext) -> Result<ExpressionNode> + Send + Sync;

impl QueryFilter {
    pub(super) fn new(
        name: Option<String>,
        predicate: impl Fn(&DbContext) -> Result<ExpressionNode> + Send + Sync + 'static,
    ) -> Self {
        Self { name: name.map(Arc::from), predicate: Arc::new(predicate) }
    }

    /// `Key`: the name, if the filter has one.
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    /// `IsAnonymous`: whether the filter has no name.
    pub fn is_anonymous(&self) -> bool {
        self.name.is_none()
    }

    /// The condition for a query of this context.
    pub(crate) fn predicate(&self, context: &DbContext) -> Result<ExpressionNode> {
        (self.predicate)(context)
    }

    /// Adds a filter, or replaces the one with the same name.
    pub(super) fn set(self, filters: &mut Vec<Self>) -> Result<(), &'static str> {
        if filters.iter().any(|f| f.is_anonymous() != self.is_anonymous()) {
            // CoreStrings.AnonymousAndNamedFiltersCombined
            return Err("Both anonymous and named query filters cannot be applied simultaneously. Specify either an \
                        anonymous filter or one or more named filters.");
        }
        match filters.iter_mut().find(|f| f.name == self.name) {
            Some(filter) => *filter = self,
            None => filters.push(self),
        }
        Ok(())
    }
}

impl fmt::Debug for QueryFilter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("QueryFilter").field("name", &self.name).finish_non_exhaustive()
    }
}
