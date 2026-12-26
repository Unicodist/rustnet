//! `ExecuteUpdate` and `ExecuteDelete`: changing rows without reading them.

use std::fmt;
use std::marker::PhantomData;
use std::ops::Range;
use std::sync::Arc;

use rustnet_system::{Exception, Result};

use super::complex::{ComplexOperand, ComplexPropertyExpression};
use super::conversion::translate_setters;
use super::element::{QueryElement, QueryResult};
use super::expression::MemberExpression;
use super::node::{ExpressionNode, UnaryOperator};
use super::operand::Operand;
use super::queryable::Queryable;
use crate::complex_type::ComplexField;
use crate::entity::Entity;
use crate::metadata::EntityType;
use crate::storage::{ExecuteTarget, JoinKind, PropertySetter, Query, QueryOperator, balance};
use crate::value::DbValue;

/// `UpdateSettersBuilder<T>`: what the lambda of
/// [`execute_update_async`](Queryable::execute_update_async) gets, to say which
/// properties change.
#[must_use = "return the builder from the lambda"]
pub struct UpdateSettersBuilder<T> {
    setters: Vec<Setter>,
    _element: PhantomData<fn() -> T>,
}

struct Setter {
    /// The column of the row that is set.
    column: usize,
    name: &'static str,
    value: ExpressionNode,
    /// The columns of the complex property that is set, if this is one of them.
    whole: Range<usize>,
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

    /// `SetProperty(o => o.Address, address)`: sets all columns of a
    /// [complex property](trait@crate::ComplexType), except for those that the
    /// database computes.
    ///
    /// ```
    /// # use rustnet_entity_framework_core::*;
    /// # use rustnet_system::Result;
    /// # #[derive(ComplexType)]
    /// # struct Address { street: String, city: String }
    /// # #[derive(Entity)]
    /// # struct Order { id: i32, #[complex_property] ship_to: Address, #[complex_property] bill_to: Option<Address> }
    /// async fn move_all(orders: &DbSet<Order>, address: &Address) -> Result<usize> {
    ///     let update = orders.execute_update_async(|s| {
    ///         s.set_complex_property(|o| o.ship_to, address).set_complex_property(|o| o.bill_to, None)
    ///     });
    ///     update.await
    /// }
    /// ```
    pub fn set_complex_property<F: ComplexPropertyExpression<T>>(
        self,
        property: impl FnOnce(T::Expressions<T>) -> F,
        value: impl ComplexOperand<T, F::Value>,
    ) -> Self {
        self.set_all(property, value.into_nodes())
    }

    /// `SetProperty(o => o.BillingAddress, o => o.ShippingAddress)`: sets a
    /// complex property to another one of the row.
    pub fn set_complex_property_with<F: ComplexPropertyExpression<T>, O: ComplexOperand<T, F::Value>>(
        self,
        property: impl FnOnce(T::Expressions<T>) -> F,
        value: impl FnOnce(T::Expressions<T>) -> O,
    ) -> Self {
        self.set_all(property, value(T::expressions(&mut 0)).into_nodes())
    }

    fn set_all<F: ComplexPropertyExpression<T>>(
        mut self,
        property: impl FnOnce(T::Expressions<T>) -> F,
        values: Option<Vec<ExpressionNode>>,
    ) -> Self {
        let first = property(T::expressions(&mut 0)).first_column();
        let values = values.unwrap_or_else(|| {
            let mut nodes = Vec::new();
            F::Value::append_constants(None, &mut nodes);
            nodes
        });
        let whole = first..first + values.len();
        let setters = values.into_iter().enumerate().map(|(i, value)| Setter {
            column: first + i,
            name: "a complex property",
            value,
            whole: whole.clone(),
        });
        self.setters.extend(setters);
        self
    }

    fn set<V>(
        mut self,
        property: impl FnOnce(T::Expressions<T>) -> MemberExpression<T, V>,
        value: ExpressionNode,
    ) -> Self {
        let property = property(T::expressions(&mut 0));
        self.setters.push(Setter { column: property.index(), name: property.name(), value, whole: 0..0 });
        self
    }
}

impl<T> fmt::Debug for UpdateSettersBuilder<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.setters.iter().map(|setter| setter.name)).finish()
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
    /// A property of an optional [complex property](trait@crate::ComplexType) is
    /// only set in the rows where that isn't null.
    ///
    /// If a row has several partners in a join, the database chooses one.
    pub async fn execute_update_async(
        &self,
        set_property_calls: impl FnOnce(UpdateSettersBuilder<T>) -> UpdateSettersBuilder<T>,
    ) -> Result<usize> {
        let setters = set_property_calls(UpdateSettersBuilder { setters: Vec::new(), _element: PhantomData }).setters;
        self.check_context()?;
        let this = self.filtered()?;
        // CoreStrings.NoSetPropertyInvocation
        let nothing = || {
            Exception::invalid_operation(
                "An 'execute_update_async' call must specify at least one 'set_property' invocation, to indicate the \
                 properties to be updated.",
            )
        };
        let Setter { column, name, .. } = setters.first().ok_or_else(nothing)?;
        let first = origin(&this.query, *column).ok_or_else(|| invalid_property(name))?;
        let mut properties = Vec::with_capacity(setters.len());
        let mut guards = Vec::with_capacity(setters.len());
        for Setter { column, name, value, whole } in &setters {
            let origin = origin(&this.query, *column).ok_or_else(|| invalid_property(name))?;
            if origin.path != first.path {
                // RelationalStrings.MultipleTablesInExecuteUpdate
                return Err(Exception::invalid_operation(format!(
                    "Multiple 'set_property' invocations refer to different tables ('{}' and '{}'). A single \
                     'execute_update_async' call can only update the columns of a single table.",
                    first.name(),
                    origin.name()
                )));
            }
            // The database computes these, such as a row version.
            let property = &origin.entity_type.properties[origin.property];
            if !whole.is_empty() && property.value_generated.for_update() {
                continue;
            }
            // The value of the complex property would say something else about null.
            if setters.iter().filter(|s| s.column == *column).any(|s| s.whole != *whole) {
                return Err(Exception::invalid_operation(format!(
                    "The property '{}' is set twice, by itself and with its complex property. Change the value that \
                     'set_complex_property' gets instead.",
                    origin.name()
                )));
            }
            guards.push(this.null_markers(&origin, *column, whole)?);
            let is_null = |node: &ExpressionNode| matches!(node, ExpressionNode::Constant(value, _) if value.is_null());
            // A null value of the complex property sets its marker to null, too.
            let is_whole_null = || {
                let markers = property.null_markers.iter().filter_map(|m| (m + column).checked_sub(origin.property));
                let mut markers = markers.filter(|marker| whole.contains(marker));
                markers.any(|marker| setters.iter().any(|s| s.column == marker && is_null(&s.value)))
            };
            if property.is_required && !property.null_markers.is_empty() && is_null(value) && !is_whole_null() {
                return Err(Exception::invalid_operation(format!(
                    "The property '{}' is required, so 'execute_update_async' cannot set it to null.",
                    origin.name()
                )));
            }
            let mut value = value.clone();
            balance(&mut value)?;
            properties.push(PropertySetter { property: origin.property, value });
        }
        if properties.is_empty() {
            return Err(nothing());
        }
        let (mut query, target) = this.target(*column, &first)?;
        let values = properties.iter_mut().map(|s| (&target.entity_type, s.property, &mut s.value));
        translate_setters(&mut query, values)?;
        for (setter, markers) in properties.iter_mut().zip(guards) {
            for marker in markers {
                let is_null = ExpressionNode::unary(UnaryOperator::IsNull, ExpressionNode::Property(marker));
                let null =
                    ExpressionNode::Constant(DbValue::Null, target.entity_type.properties[setter.property].db_type());
                setter.value = ExpressionNode::conditional(is_null, null, setter.value.clone());
            }
        }
        self.context
            .execute(&self.token, |database, token| database.execute_update(&query, &target, &properties, token))
            .await
    }

    /// The columns that are null in rows where a complex property around the one
    /// that `column` belongs to is null. It stays so, because one value isn't
    /// enough for it. `whole` are the columns that are set together.
    fn null_markers(&self, origin: &Origin<'_>, column: usize, whole: &Range<usize>) -> Result<Vec<usize>> {
        let width = width_before(&self.query, self.query.operators.len());
        let find = |marker: &usize| {
            // It is where it is in the entity, unless there was a `select`.
            let near = (marker + column).checked_sub(origin.property).filter(|column| *column < width);
            near.into_iter().chain(0..width).find(|candidate| {
                self::origin(&self.query, *candidate).is_some_and(|o| o.path == origin.path && o.property == *marker)
            })
        };
        let property = &origin.entity_type.properties[origin.property];
        let columns = property.null_markers.iter().map(|marker| {
            find(marker).ok_or_else(|| {
                Exception::invalid_operation(format!(
                    "The property '{}' cannot be set, because the query doesn't say whether the complex property that \
                     it belongs to is null. Call 'execute_update_async' before 'select'.",
                    origin.name()
                ))
            })
        });
        Ok(columns.collect::<Result<Vec<_>>>()?.into_iter().filter(|marker| !whole.contains(marker)).collect())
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
        let this = self.filtered()?;
        // All columns are those of the entity.
        let origin = origin(&this.query, 0).ok_or_else(|| invalid_property("0"))?;
        let (mut query, target) = this.target(0, &origin)?;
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
