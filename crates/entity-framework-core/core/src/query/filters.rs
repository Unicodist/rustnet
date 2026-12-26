//! `ApplyQueryFilter`: adds the filters of the model to a query when it runs.

use std::borrow::Cow;
use std::sync::Arc;

use rustnet_system::{Exception, Result};

use super::include::Include;
use super::node::{BinaryOperator, ExpressionNode};
use crate::context::{ContextInner, DbContext};
use crate::metadata::EntityType;
use crate::storage::{Query, QueryOperator};

/// `IgnoreQueryFilters`: the filters that a query doesn't use.
#[derive(Debug, Clone, Default)]
pub(crate) enum IgnoredFilters {
    #[default]
    None,
    Named(Vec<Arc<str>>),
    All,
}

impl IgnoredFilters {
    /// Ignores these as well.
    pub(super) fn extend(&mut self, other: Self) {
        match (&mut *self, other) {
            (Self::All, _) | (_, Self::None) => {}
            (Self::Named(names), Self::Named(others)) => names.extend(others),
            (_, other) => *self = other,
        }
    }

    fn contains(&self, name: Option<&str>) -> bool {
        match self {
            Self::None => false,
            Self::Named(names) => name.is_some_and(|name| names.iter().any(|n| **n == *name)),
            Self::All => true,
        }
    }
}

/// The filters for one run of a query. Every filter is asked once, before the
/// query starts, so that all parts of the query see the same tenant even if
/// another thread changes it.
pub(crate) struct QueryFilters<'a> {
    context: &'a Arc<ContextInner>,
    ignored: &'a IgnoredFilters,
    /// By the position of the root of the hierarchy.
    conditions: Vec<(usize, Option<ExpressionNode>)>,
}

impl<'a> QueryFilters<'a> {
    pub(crate) fn new(context: &'a Arc<ContextInner>, ignored: &'a IgnoredFilters) -> Self {
        Self { context, ignored, conditions: Vec::new() }
    }

    fn is_empty(&self) -> bool {
        matches!(self.ignored, IgnoredFilters::All) || !self.context.model().has_query_filters()
    }

    /// The condition for the rows of an entity type.
    pub(crate) fn condition(&mut self, entity_type: &EntityType) -> Result<Option<ExpressionNode>> {
        if entity_type.query_filters.is_empty() || self.is_empty() {
            return Ok(None);
        }
        if let Some((_, condition)) = self.conditions.iter().find(|(root, _)| *root == entity_type.root) {
            return Ok(condition.clone());
        }
        let context = DbContext { inner: self.context.clone() };
        let filters = entity_type.query_filters.iter().filter(|f| !self.ignored.contains(f.name()));
        let mut condition: Option<ExpressionNode> = None;
        for filter in filters {
            let predicate = filter.predicate(&context)?;
            condition = Some(match condition {
                Some(others) => ExpressionNode::binary(BinaryOperator::AndAlso, others, predicate),
                None => predicate,
            });
        }
        self.conditions.push((entity_type.root, condition.clone()));
        Ok(condition)
    }

    /// Asks the filters of the entities that are read with those of a type.
    pub(crate) fn prepare(&mut self, entity_type: &EntityType, includes: &[Include]) -> Result<()> {
        if self.is_empty() {
            return Ok(());
        }
        let context = self.context;
        let entity_types = context.model().entity_types();
        let mut waiting = vec![(entity_type, includes)];
        while let Some((entity_type, includes)) = waiting.pop() {
            for include in includes {
                let target = &entity_types[entity_type.navigations[include.navigation].target_entity_type()];
                self.condition(target)?;
                waiting.push((target, &include.children));
            }
        }
        Ok(())
    }

    /// The query with the filters of all entity types that it reads.
    pub(crate) fn apply<'q>(&mut self, query: &'q Query) -> Result<Cow<'q, Query>> {
        if self.is_empty() {
            return Ok(Cow::Borrowed(query));
        }
        // Recursing into it is safe then.
        query.check_nesting()?;
        let mut query = query.clone();
        self.add_to(&mut query)?;
        Ok(Cow::Owned(query))
    }

    fn add_to(&mut self, query: &mut Query) -> Result<()> {
        for operator in &mut query.operators {
            if let QueryOperator::Join { inner, .. } = operator {
                self.add_to(inner)?;
            }
        }
        let Some(entity_type) = query.source.entity_type() else { return Ok(()) };
        if let Some(condition) = self.condition(entity_type)? {
            if query.key.is_some() {
                return Err(Exception::invalid_operation("A query for a key can't have a filter."));
            }
            query.filter_source(condition);
        }
        Ok(())
    }
}
