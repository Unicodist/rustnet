//! `ExecuteUpdate` and `ExecuteDelete`: changing rows without reading them.

use std::fmt;
use std::marker::PhantomData;
use std::sync::Arc;

use rustnet_system::{Exception, Result};

use super::conversion::translate_setters;
use super::element::{QueryElement, QueryResult};
use super::expression::MemberExpression;
use super::node::ExpressionNode;
use super::operand::Operand;
use super::queryable::Queryable;
use crate::entity::Entity;
use crate::metadata::EntityType;
use crate::storage::{ExecuteTarget, JoinKind, PropertySetter, Query, QueryOperator, balance};

/// `UpdateSettersBuilder<T>`: what the lambda of
/// [`execute_update_async`](Queryable::execute_update_async) gets, to say which
/// properties change.
#[must_use = "return the builder from the lambda"]
pub struct UpdateSettersBuilder<T> {
    /// The column of the row that is set, its name and the value.
    setters: Vec<(usize, &'static str, ExpressionNode)>,
    _element: PhantomData<fn() -> T>,
}

impl<T: QueryElement> UpdateSettersBuilder<T> {
    /// `SetProperty(b => b.Rating, 5)`: sets a property to a value, the same
    /// one in all rows.
    pub fn set_property<V>(
        self,
        property: impl FnOnce(T::Expressions<T>) -> MemberExpression<T, V>,
        value: impl Operand<T, V>,
    ) -> Self {
        self.set(property, value.into_node())
    }

    /// `SetProperty(b => b.Rating, b => b.Rating + 1)`: sets a property to a
    /// value that the database computes for every row. All values are computed
    /// from the row as it was before.
    pub fn set_property_with<V, O: Operand<T, V>>(
        self,
        property: impl FnOnce(T::Expressions<T>) -> MemberExpression<T, V>,
        value: impl FnOnce(T::Expressions<T>) -> O,
    ) -> Self {
        self.set(property, value(T::expressions(&mut 0)).into_node())
    }

    fn set<V>(
        mut self,
        property: impl FnOnce(T::Expressions<T>) -> MemberExpression<T, V>,
        value: ExpressionNode,
    ) -> Self {
        let property = property(T::expressions(&mut 0));
        self.setters.push((property.index(), property.name(), value));
        self
    }
}

impl<T> fmt::Debug for UpdateSettersBuilder<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.setters.iter().map(|(_, name, _)| name)).finish()
    }
}

impl<T: QueryResult, M> Queryable<T, M> {
    /// `ExecuteUpdateAsync(s => s.SetProperty(...))`: changes the rows of the
    /// query in the database with one statement, without reading them. Returns
    /// how many there were.
    ///
    /// ```
    /// # use rustnet_entity_framework_core::*;
    /// # use rustnet_system::Result;
    /// # #[derive(Entity)]
    /// # struct Blog { blog_id: i32, url: String, rating: Option<i32>, is_visible: bool, views: i32 }
    /// async fn hide(blogs: &DbSet<Blog>) -> Result<usize> {
    ///     blogs
    ///         .where_(|b| b.rating.lt(3))
    ///         .execute_update_async(|s| {
    ///             s.set_property(|b| b.is_visible, false)
    ///                 .set_property(|b| b.rating, None)
    ///                 .set_property_with(|b| b.views, |b| b.views + 1)
    ///         })
    ///         .await
    /// }
    /// ```
    ///
    /// It runs at once, not with `save_changes_async`, and is part of the
    /// current [transaction](crate::DatabaseFacade::begin_transaction_async) if
    /// there is one. The context isn't involved: entities that it tracks keep
    /// their old values, and `#[concurrency_check]` isn't looked at. So it is
    /// best not to use it on rows that the context has read before.
    ///
    /// The query can have a join, to use values of other tables. All properties
    /// that are set must be of the same table:
    ///
    /// ```
    /// # use rustnet_entity_framework_core::*;
    /// # use rustnet_system::Result;
    /// # #[derive(Entity)]
    /// # struct Blog { blog_id: i32, url: String }
    /// # #[derive(Entity)]
    /// # struct Post { post_id: i32, title: String, blog_id: i32 }
    /// async fn prefix(posts: &DbSet<Post>, blogs: &DbSet<Blog>) -> Result<usize> {
    ///     let pairs = posts.join(blogs, |p| p.blog_id, |b| b.blog_id, |p, b| (p, b));
    ///     let update = pairs.execute_update_async(|s| {
    ///         s.set_property_with(|(p, _)| p.title, |(p, b)| b.url + ": " + p.title)
    ///     });
    ///     update.await
    /// }
    /// ```
    ///
    /// If a row has several partners in a join, the database chooses one.
    pub async fn execute_update_async(
        &self,
        set_property_calls: impl FnOnce(UpdateSettersBuilder<T>) -> UpdateSettersBuilder<T>,
    ) -> Result<usize> {
        let setters = set_property_calls(UpdateSettersBuilder { setters: Vec::new(), _element: PhantomData }).setters;
        self.check_context()?;
        let Some((column, name, _)) = setters.first() else {
            // CoreStrings.NoSetPropertyInvocation
            return Err(Exception::invalid_operation(
                "An 'execute_update_async' call must specify at least one 'set_property' invocation, to indicate the \
                 properties to be updated.",
            ));
        };
        let first = origin(&self.query, *column).ok_or_else(|| invalid_property(name))?;
        let mut properties = Vec::with_capacity(setters.len());
        for (column, name, value) in &setters {
            let origin = origin(&self.query, *column).ok_or_else(|| invalid_property(name))?;
            if origin.path != first.path {
                // RelationalStrings.MultipleTablesInExecuteUpdate
                return Err(Exception::invalid_operation(format!(
                    "Multiple 'set_property' invocations refer to different tables ('{}' and '{}'). A single \
                     'execute_update_async' call can only update the columns of a single table.",
                    first.name(),
                    origin.name()
                )));
            }
            let mut value = value.clone();
            balance(&mut value)?;
            properties.push(PropertySetter { property: origin.property, value });
        }
        let (mut query, target) = self.target(*column, &first)?;
        let values = properties.iter_mut().map(|s| (&target.entity_type, s.property, &mut s.value));
        translate_setters(&mut query, values)?;
        self.context
            .execute(&self.token, |database, token| database.execute_update(&query, &target, &properties, token))
            .await
    }

    fn target(&self, column: usize, origin: &Origin<'_>) -> Result<(Query, ExecuteTarget)> {
        let entity_type = origin.entity_type.clone();
        if entity_type.is_view() {
            // RelationalStrings.ExecuteUpdateDeleteOnEntityNotMappedToTable
            return Err(Exception::invalid_operation(format!(
                "'execute_update_async' or 'execute_delete_async' was called on entity type '{}', but that entity type \
                 is not mapped to a table.",
                entity_type.name()
            )));
        }
        let mut query = self.query.balanced()?.into_owned();
        let key = match entity_type.is_keyless() {
            true => None,
            false => Some(add_key(&mut query, column, 0)?),
        };
        Ok((query, ExecuteTarget { entity_type, column, key }))
    }
}

impl<T: Entity, M> Queryable<T, M> {
    /// `ExecuteDeleteAsync()`: deletes the rows of the query in the database
    /// with one statement, without reading them. Returns how many there were.
    ///
    /// ```
    /// # use rustnet_entity_framework_core::*;
    /// # use rustnet_system::Result;
    /// # #[derive(Entity)]
    /// # struct Blog { blog_id: i32, url: String, rating: Option<i32> }
    /// async fn delete_bad_ones(blogs: &DbSet<Blog>) -> Result<usize> {
    ///     blogs.where_(|b| b.rating.lt(3)).execute_delete_async().await
    /// }
    /// ```
    ///
    /// It runs at once, not with `save_changes_async`, and is part of the
    /// current [transaction](crate::DatabaseFacade::begin_transaction_async) if
    /// there is one. The context isn't involved: it goes on tracking entities
    /// whose rows are gone. What happens to rows that refer to the deleted ones
    /// is up to the foreign keys of the database.
    pub async fn execute_delete_async(&self) -> Result<usize> {
        self.check_context()?;
        // All columns are those of the entity.
        let origin = origin(&self.query, 0).ok_or_else(|| invalid_property("0"))?;
        let (mut query, target) = self.target(0, &origin)?;
        translate_setters(&mut query, [])?;
        self.context.execute(&self.token, |database, token| database.execute_delete(&query, &target, token)).await
    }
}

fn invalid_property(name: &str) -> Exception {
    // RelationalStrings.InvalidPropertyInSetProperty
    Exception::invalid_operation(format!(
        "The following lambda argument to 'set_property' does not represent a valid property to be set: '{name}'. It \
         must be a property of an entity, and the query must have a row of the table for each of its results."
    ))
}

/// The property that a column of the rows of a query comes from.
struct Origin<'a> {
    /// Which of the tables in the query: the positions of the joins, from the
    /// outermost one.
    path: Vec<usize>,
    entity_type: &'a Arc<EntityType>,
    property: usize,
}

impl Origin<'_> {
    fn name(&self) -> String {
        format!("{}.{}", self.entity_type.name(), self.entity_type.properties()[self.property].name())
    }
}

/// `None` if the column is computed, or if a row can stand for several ones of
/// the table, or for none.
fn origin(query: &Query, column: usize) -> Option<Origin<'_>> {
    let (mut query, mut column) = (query, column);
    let mut path = Vec::new();
    'query: loop {
        for (position, operator) in query.operators.iter().enumerate().rev() {
            match operator {
                QueryOperator::Select(nodes) => match nodes[column] {
                    ExpressionNode::Property(index) => column = index,
                    _ => return None,
                },
                QueryOperator::GroupBy { .. } => return None,
                QueryOperator::Join { kind, inner, .. } => {
                    let width = width_before(query, position);
                    if column >= width {
                        if *kind == JoinKind::Left {
                            return None;
                        }
                        path.push(position);
                        column -= width;
                        query = inner;
                        continue 'query;
                    }
                }
                _ => {}
            }
        }
        return Some(Origin { path, entity_type: query.source.entity_type()?, property: column });
    }
}

/// How many columns the rows have before the operator at `position`.
fn width_before(query: &Query, position: usize) -> usize {
    let mut width = 0;
    for operator in query.operators[..position].iter().rev() {
        match operator {
            QueryOperator::Select(nodes) => return width + nodes.len(),
            QueryOperator::GroupBy { keys, aggregations } => return width + keys.len() + aggregations.len(),
            QueryOperator::Join { inner, .. } => width += width_before(inner, inner.operators.len()),
            _ => {}
        }
    }
    width + query.source.columns().len()
}

/// More operators that change the columns are an error, because this recurses
/// into them.
const MAX_STEPS: usize = 512;

/// The columns with the primary key of the row that `column` comes from. If a
/// `select` has left them out, they are added after the other columns.
fn add_key(query: &mut Query, column: usize, depth: usize) -> Result<Vec<usize>> {
    if depth > MAX_STEPS {
        return Err(Exception::invalid_operation("The query has too many steps."));
    }
    let position = query.operators.iter().rposition(|operator| {
        matches!(operator, QueryOperator::Select(_) | QueryOperator::Join { .. } | QueryOperator::Distinct)
    });
    let Some(position) = position else {
        let entity_type = query.source.entity_type().ok_or_else(|| invalid_property("0"))?;
        return Ok(entity_type.key_properties().map(|p| p.index()).collect());
    };
    // Those after it don't change the columns.
    let mut rest = query.operators.split_off(position);
    let width = width_before(query, position);
    let mut added = None;
    let keys = match &mut rest[0] {
        QueryOperator::Select(nodes) => {
            let ExpressionNode::Property(source) = nodes[column] else { return Err(invalid_property("0")) };
            let keys = add_key(query, source, depth + 1)?;
            let mut find = |key: usize| {
                let position = nodes.iter().position(|n| *n == ExpressionNode::Property(key));
                position.unwrap_or_else(|| {
                    nodes.push(ExpressionNode::Property(key));
                    nodes.len() - 1
                })
            };
            keys.into_iter().map(&mut find).collect()
        }
        QueryOperator::Join { inner, .. } if column >= width => {
            let keys = add_key(inner, column - width, depth + 1)?;
            keys.into_iter().map(|k| k + width).collect()
        }
        QueryOperator::Join { inner, .. } => {
            let keys = add_key(query, column, depth + 1)?;
            let new_width = width_before(query, query.operators.len());
            if new_width == width {
                keys
            } else {
                // The new columns are before those of the inner query, and
                // belong after them.
                let end = new_width + width_before(inner, inner.operators.len());
                let order = (0..width).chain(new_width..end).chain(width..new_width);
                added = Some(QueryOperator::Select(order.map(ExpressionNode::Property).collect()));
                keys.into_iter().map(|k| if k < width { k } else { k + end - new_width }).collect()
            }
        }
        // More columns would make other rows different.
        _ => {
            let keys = add_key(query, column, depth + 1)?;
            if width_before(query, query.operators.len()) != width {
                return Err(Exception::invalid_operation(
                    "After 'distinct', rows can only be updated or deleted if they have the primary key of the table.",
                ));
            }
            keys
        }
    };
    let mut rest = rest.into_iter();
    query.operators.extend(rest.next());
    query.operators.extend(added);
    query.operators.extend(rest);
    Ok(keys)
}
