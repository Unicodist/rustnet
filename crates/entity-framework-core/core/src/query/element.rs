//! What a query returns: the `T` of `IQueryable<T>`, what lambdas get for it
//! and how it is read.

use std::any::TypeId;
use std::fmt;
use std::marker::PhantomData;
use std::sync::Arc;
use std::vec;

use rustnet_system::{Exception, Result};

use super::expression::{Expression, MemberExpression};
use super::filters::QueryFilters;
use super::include::{self, IncludeRoot, RowSet};
use super::node::{ExpressionNode, UnaryOperator};
use super::values::Nullability;
use crate::complex_type::ComplexType;
use crate::context::ContextInner;
use crate::entity::{Entity, Tracked, convert_property_owned};
use crate::metadata::{EntityType, Model};
use crate::storage::SqlColumn;
use crate::value::{DbValue, PropertyValue};

/// The `T` of a [`Queryable<T>`](super::Queryable): an entity, a value such as
/// `String` or `Option<i32>`, a tuple of them, a struct with
/// `#[derive(Projection)]`, an [`Optional`], or a
/// [`Grouping`](super::Grouping).
#[diagnostic::on_unimplemented(
    message = "a query can't have elements of type `{Self}`",
    note = "add `#[derive(Entity)]` for a table, or `#[derive(Projection)]` for the result of `select`"
)]
pub trait QueryElement: Sized + 'static {
    /// What lambdas get for an element: an [`Expression`] for a value, and for
    /// an entity or a struct one per field. `S` is the element of the query
    /// that the lambda belongs to.
    type Expressions<S>: Copy;

    /// The expressions for the columns from `offset`, which moves past them.
    #[doc(hidden)]
    fn expressions<S>(offset: &mut usize) -> Self::Expressions<S>;
}

/// An element that a query can return. All are, except for a
/// [`Grouping`](super::Grouping).
#[diagnostic::on_unimplemented(
    message = "a query can't return elements of type `{Self}`",
    note = "after `group_by`, use `select` to get the key and the aggregates of each group"
)]
pub trait QueryResult: QueryElement {
    /// What a query returns if it tracks entities: they are [`Tracked`].
    type TrackedResult: Send + 'static;
    /// What it returns after `as_no_tracking()`.
    type UntrackedResult: Send + 'static;

    #[doc(hidden)]
    fn layout(model: &Model) -> Result<Layout>;
    #[doc(hidden)]
    fn read_tracked(rows: Rows<'_>) -> Result<Vec<Self::TrackedResult>>;
    #[doc(hidden)]
    fn read_untracked(rows: Rows<'_>) -> Result<Vec<Self::UntrackedResult>>;
}

/// What `sql_query` can return: a value such as `i32`, or a struct with
/// `#[derive(Projection)]`, which has a column for each field.
#[diagnostic::on_unimplemented(
    message = "`sql_query` can't return elements of type `{Self}`",
    note = "use a type that a property can have, or a struct with `#[derive(Projection)]`"
)]
pub trait SqlQueryResult: QueryResult {
    /// The columns that the SQL must return.
    #[doc(hidden)]
    fn sql_columns() -> Vec<SqlColumn>;
}

impl<T: PropertyValue> SqlQueryResult for T {
    fn sql_columns() -> Vec<SqlColumn> {
        vec![SqlColumn::new::<T>("value")]
    }
}

/// `QueryTrackingBehavior`: whether the context tracks the entities that a
/// query returns. It is [`TrackAll`] or [`NoTracking`].
pub trait QueryTrackingBehavior: 'static {
    /// What the query returns for an element.
    type Result<T: QueryResult>: Send + 'static;

    #[doc(hidden)]
    fn read<T: QueryResult>(rows: Rows<'_>) -> Result<Vec<Self::Result<T>>>;
}

/// `QueryTrackingBehavior.TrackAll`: a query returns [`Tracked`] entities, and
/// the context saves their changes.
#[derive(Debug, Clone, Copy)]
pub enum TrackAll {}

/// `QueryTrackingBehavior.NoTracking`: a query returns entities as they are.
#[derive(Debug, Clone, Copy)]
pub enum NoTracking {}

impl QueryTrackingBehavior for TrackAll {
    type Result<T: QueryResult> = T::TrackedResult;

    fn read<T: QueryResult>(rows: Rows<'_>) -> Result<Vec<T::TrackedResult>> {
        T::read_tracked(rows)
    }
}

impl QueryTrackingBehavior for NoTracking {
    type Result<T: QueryResult> = T::UntrackedResult;

    fn read<T: QueryResult>(rows: Rows<'_>) -> Result<Vec<T::UntrackedResult>> {
        T::read_untracked(rows)
    }
}

/// What the lambda of [`select`](super::Queryable::select) returns for the
/// elements `S` of a query: an [`Expression`], what the lambda got for an
/// entity, a tuple of up to 12 of them, or the `...Projection` of a struct with
/// `#[derive(Projection)]`.
#[diagnostic::on_unimplemented(
    message = "`{Self}` can't be selected in a query for `{S}`",
    note = "for a value that is the same in every row, use `Expression::constant`"
)]
pub trait Projection<S> {
    /// The elements of the query after `select`.
    type Element: QueryElement;

    /// Adds an expression for each column.
    #[doc(hidden)]
    fn append_nodes(self, nodes: &mut Vec<ExpressionNode>);
}

/// How the columns of a row belong together.
#[doc(hidden)]
#[derive(Debug)]
pub enum Layout {
    Value,
    Entity(Arc<EntityType>),
    Group(Vec<Layout>),
    /// Has a column before the others that says whether there are values.
    Optional(Box<Layout>),
}

/// The columns of all rows, by element.
pub(crate) enum Data {
    Values(Vec<DbValue>),
    /// The first set has the rows, and the others those of navigations.
    Entities(Vec<RowSet>),
    Group(Vec<Data>),
    /// Only has the values of rows for which it is true.
    Optional(Vec<bool>, Box<Data>),
}

impl Layout {
    /// Whether there are entities of an owned type.
    pub(super) fn has_part(&self) -> bool {
        match self {
            Self::Value => false,
            Self::Entity(entity_type) => entity_type.is_owned(),
            Self::Group(parts) => parts.iter().any(Self::has_part),
            Self::Optional(inner) => inner.has_part(),
        }
    }

    /// Whether entities have others that are read with them.
    pub(crate) fn has_owned(&self) -> bool {
        match self {
            Self::Value => false,
            Self::Entity(entity_type) => entity_type.has_owned,
            Self::Group(parts) => parts.iter().any(Self::has_owned),
            Self::Optional(inner) => inner.has_owned(),
        }
    }

    /// The number of columns.
    fn width(&self) -> usize {
        match self {
            Self::Value => 1,
            Self::Entity(entity_type) if entity_type.is_owned() => entity_type.declared_count,
            Self::Entity(entity_type) => entity_type.properties().len(),
            Self::Group(parts) => parts.iter().map(Self::width).sum(),
            Self::Optional(inner) => 1 + inner.width(),
        }
    }

    /// Asks the filters of all entities that will be included.
    pub(crate) fn prepare_includes(
        &self,
        offset: usize,
        includes: &[IncludeRoot],
        filters: &mut QueryFilters<'_>,
    ) -> Result<()> {
        if includes.is_empty() {
            return Ok(());
        }
        match self {
            Self::Value => Ok(()),
            Self::Entity(entity_type) => match includes.iter().find(|i| i.offset == offset) {
                Some(root) => filters.prepare(entity_type, &root.includes),
                None => Ok(()),
            },
            Self::Group(parts) => {
                let mut offset = offset;
                for part in parts {
                    part.prepare_includes(offset, includes, filters)?;
                    offset += part.width();
                }
                Ok(())
            }
            Self::Optional(inner) => inner.prepare_includes(offset + 1, includes, filters),
        }
    }
}

impl Data {
    /// Takes the rows apart.
    pub(crate) fn new(layout: &Layout, rows: Vec<Vec<DbValue>>) -> Result<Self> {
        if let Layout::Entity(entity_type) = layout {
            return Ok(Self::Entities(vec![RowSet::new(entity_type, rows)?.without_owner()]));
        }
        let mut data = Self::empty(layout, rows.len());
        for row in rows {
            data.push(&mut row.into_iter())?;
        }
        Ok(data)
    }

    fn empty(layout: &Layout, count: usize) -> Self {
        match layout {
            Layout::Value => Self::Values(Vec::with_capacity(count)),
            Layout::Entity(entity_type) => Self::Entities(vec![RowSet::empty(entity_type, count)]),
            Layout::Group(parts) => Self::Group(parts.iter().map(|p| Self::empty(p, count)).collect()),
            Layout::Optional(inner) => Self::Optional(Vec::with_capacity(count), Box::new(Self::empty(inner, count))),
        }
    }

    fn width(&self) -> usize {
        match self {
            Self::Values(_) => 1,
            Self::Entities(sets) => sets[0].width(),
            Self::Group(parts) => parts.iter().map(Self::width).sum(),
            Self::Optional(_, inner) => 1 + inner.width(),
        }
    }

    fn push(&mut self, row: &mut vec::IntoIter<DbValue>) -> Result<()> {
        match self {
            Self::Values(values) => values.push(row.next().ok_or_else(missing_column)?),
            Self::Entities(sets) => sets[0].push(row)?,
            Self::Group(parts) => parts.iter_mut().try_for_each(|p| p.push(row))?,
            Self::Optional(exists, inner) => {
                let has_value = bool::from_db_value(&row.next().ok_or_else(missing_column)?)?;
                exists.push(has_value);
                if has_value {
                    inner.push(row)?;
                } else {
                    row.by_ref().take(inner.width()).for_each(drop);
                }
            }
        }
        Ok(())
    }

    /// The entities, and the column at which each of them starts.
    pub(crate) fn entities<'a>(&'a mut self, offset: usize, found: &mut Vec<(usize, &'a mut Vec<RowSet>)>) {
        match self {
            Self::Values(_) => {}
            Self::Entities(sets) => found.push((offset, sets)),
            Self::Group(parts) => {
                let mut offset = offset;
                for part in parts {
                    let width = part.width();
                    part.entities(offset, found);
                    offset += width;
                }
            }
            Self::Optional(_, inner) => inner.entities(offset + 1, found),
        }
    }
}

fn missing_column() -> Exception {
    Exception::invalid_operation("The database provider returned a row with too few columns.")
}

/// The rows that a query has read.
#[doc(hidden)]
pub struct Rows<'a> {
    pub(crate) context: &'a ContextInner,
    pub(crate) data: Data,
}

impl<'a> Rows<'a> {
    fn unexpected() -> ! {
        unreachable!("the rows have the layout of the element")
    }

    /// The parts of a tuple or a struct.
    pub fn into_parts(self) -> vec::IntoIter<Self> {
        let context = self.context;
        match self.data {
            Data::Group(parts) => {
                parts.into_iter().map(|data| Self { context, data }).collect::<Vec<Rows<'a>>>().into_iter()
            }
            _ => Self::unexpected(),
        }
    }

    /// The values of one column.
    pub fn values<T: PropertyValue>(self) -> Result<Vec<T>> {
        let Data::Values(values) = self.data else { Self::unexpected() };
        let read = values.into_iter().map(|value| {
            T::from_owned_db_value(value).map_err(|e| {
                // RelationalStrings.ErrorMaterializingValue
                Exception::invalid_operation(
                    "An error occurred while reading a database value. See the inner exception for more information.",
                )
                .with_inner(e)
            })
        });
        read.collect()
    }

    /// The values of a field.
    pub fn field_values<T: PropertyValue>(self, name: &str, field: &str) -> Result<vec::IntoIter<T>> {
        let Data::Values(values) = self.data else { Self::unexpected() };
        let read = values.into_iter().map(|value| convert_property_owned(value, name, field));
        Ok(read.collect::<Result<Vec<_>>>()?.into_iter())
    }

    /// The values of a complex type.
    pub fn complex_values<T: ComplexType>(self) -> Result<Vec<T>> {
        let Data::Group(columns) = self.data else { Self::unexpected() };
        let mut columns: Vec<_> = columns
            .into_iter()
            .map(|column| match column {
                Data::Values(values) => values.into_iter(),
                _ => Self::unexpected(),
            })
            .collect();
        let mut row = Vec::with_capacity(columns.len());
        let mut read = Vec::with_capacity(columns.first().map_or(0, ExactSizeIterator::len));
        loop {
            row.clear();
            row.extend(columns.iter_mut().map_while(Iterator::next));
            if row.len() < columns.len() || row.is_empty() {
                return Ok(read);
            }
            read.push(T::from_values(&row)?);
        }
    }

    /// Entities that the context tracks from now on.
    pub fn tracked_entities<T: Entity>(self) -> Result<Vec<Tracked<T>>> {
        let Data::Entities(sets) = self.data else { Self::unexpected() };
        if sets[0].is_keyless() {
            return include::create_keyless(sets);
        }
        if sets[0].is_partial() {
            // CoreStrings.OwnedEntitiesCannotBeTrackedWithoutTheirOwner
            return Err(Exception::invalid_operation(
                "A tracking query is attempting to project an owned entity without a corresponding owner in its \
                 result, but owned entities cannot be tracked without their owner. Either query for the owner, or make \
                 the query non-tracking using 'as_no_tracking'.",
            ));
        }
        include::track(self.context, sets)
    }

    /// Entities that it doesn't track.
    pub fn entities<T: Entity>(self) -> Result<Vec<T>> {
        let Data::Entities(sets) = self.data else { Self::unexpected() };
        include::create(sets)
    }

    fn optional<T>(self, read: impl FnOnce(Self) -> Result<Vec<T>>) -> Result<Vec<Option<T>>> {
        let Data::Optional(exists, data) = self.data else { Self::unexpected() };
        let mut values = read(Self { context: self.context, data: *data })?.into_iter();
        Ok(exists.into_iter().map(|exists| if exists { values.next() } else { None }).collect())
    }
}

/// The layout of a complex type; used by the derive.
#[doc(hidden)]
pub fn complex_layout<T: ComplexType>() -> Layout {
    Layout::Group((0..T::COUNT).map(|_| Layout::Value).collect())
}

/// The layout of an entity; used by the derive.
#[doc(hidden)]
pub fn entity_layout<T: Entity>(model: &Model) -> Result<Layout> {
    // Every entity type of an owned type has the same properties, except for
    // shadow properties, which such a query doesn't read.
    let is_owned = |e: &&Arc<EntityType>| T::IS_OWNED && e.type_id == TypeId::of::<T>();
    let entity_type = model.find_entity_type::<T>().or_else(|| model.entity_types().iter().find(is_owned));
    let entity_type = entity_type.ok_or_else(|| {
        // CoreStrings.EntityTypeNotFound
        Exception::invalid_operation(format!(
            "The entity type '{}' was not found. Ensure that the entity type has been added to the model.",
            crate::errors::short_name(std::any::type_name::<T>())
        ))
    })?;
    Ok(Layout::Entity(entity_type.clone()))
}

impl<T: PropertyValue> QueryElement for T {
    type Expressions<S> = MemberExpression<S, T>;

    fn expressions<S>(offset: &mut usize) -> MemberExpression<S, T> {
        *offset += 1;
        MemberExpression::new(*offset - 1, "")
    }
}

impl<T: PropertyValue> QueryResult for T {
    type TrackedResult = T;
    type UntrackedResult = T;

    fn layout(_: &Model) -> Result<Layout> {
        Ok(Layout::Value)
    }

    fn read_tracked(rows: Rows<'_>) -> Result<Vec<T>> {
        rows.values()
    }

    fn read_untracked(rows: Rows<'_>) -> Result<Vec<T>> {
        rows.values()
    }
}

impl<S, T: PropertyValue, N: Into<ExpressionNode>> Projection<S> for Expression<S, T, N> {
    type Element = T;

    fn append_nodes(self, nodes: &mut Vec<ExpressionNode>) {
        nodes.push(self.into_node());
    }
}

macro_rules! tuple {
    ($($name:ident $value:ident)+) => {
        impl<$($name: QueryElement),+> QueryElement for ($($name,)+) {
            type Expressions<Scope> = ($($name::Expressions<Scope>,)+);

            fn expressions<Scope>(offset: &mut usize) -> Self::Expressions<Scope> {
                ($($name::expressions(offset),)+)
            }
        }

        impl<$($name: QueryResult),+> QueryResult for ($($name,)+) {
            type TrackedResult = ($($name::TrackedResult,)+);
            type UntrackedResult = ($($name::UntrackedResult,)+);

            fn layout(model: &Model) -> Result<Layout> {
                Ok(Layout::Group(vec![$($name::layout(model)?),+]))
            }

            fn read_tracked(rows: Rows<'_>) -> Result<Vec<Self::TrackedResult>> {
                let mut parts = rows.into_parts();
                let mut next = || parts.next().expect("the layout has all parts");
                $(let mut $value = $name::read_tracked(next())?.into_iter();)+
                Ok(std::iter::from_fn(|| Some(($($value.next()?,)+))).collect())
            }

            fn read_untracked(rows: Rows<'_>) -> Result<Vec<Self::UntrackedResult>> {
                let mut parts = rows.into_parts();
                let mut next = || parts.next().expect("the layout has all parts");
                $(let mut $value = $name::read_untracked(next())?.into_iter();)+
                Ok(std::iter::from_fn(|| Some(($($value.next()?,)+))).collect())
            }
        }

        impl<Scope, $($name: Projection<Scope>),+> Projection<Scope> for ($($name,)+) {
            type Element = ($($name::Element,)+);

            fn append_nodes(self, nodes: &mut Vec<ExpressionNode>) {
                let ($($value,)+) = self;
                $($value.append_nodes(nodes);)+
            }
        }
    };
}
tuple!(A a B b);
tuple!(A a B b C c);
tuple!(A a B b C c D d);
tuple!(A a B b C c D d E e);
tuple!(A a B b C c D d E e F f);
tuple!(A a B b C c D d E e F f G g);
tuple!(A a B b C c D d E e F f G g H h);
tuple!(A a B b C c D d E e F f G g H h I i);
tuple!(A a B b C c D d E e F f G g H h I i J j);
tuple!(A a B b C c D d E e F f G g H h I i J j K k);
tuple!(A a B b C c D d E e F f G g H h I i J j K k L l);

/// An element that a row may not have: the inner one of a
/// [`left_join`](super::Queryable::left_join). The query returns an `Option`.
pub struct Optional<T>(PhantomData<fn() -> T>);

/// Where the row says whether an [`Optional`] exists.
#[derive(Debug, Clone, Copy)]
pub(super) enum Marker {
    /// The column is null if it doesn't.
    NotNull(usize),
    /// The column is a boolean.
    Column(usize),
    /// The column is the discriminator, which has a value for the type.
    IsType(usize, TypeId),
}

impl Marker {
    fn node(self) -> ExpressionNode {
        match self {
            Self::NotNull(index) => {
                let is_null = ExpressionNode::unary(UnaryOperator::IsNull, ExpressionNode::Property(index));
                ExpressionNode::unary(UnaryOperator::Not, is_null)
            }
            Self::Column(index) => ExpressionNode::Property(index),
            Self::IsType(index, type_id) => {
                ExpressionNode::unary(UnaryOperator::IsType(type_id), ExpressionNode::Property(index))
            }
        }
    }
}

/// The last column of an entity in a hierarchy, for its type.
fn type_marker<D: Entity>(offset: usize) -> Marker {
    Marker::IsType(offset + D::TOTAL.properties - 1, TypeId::of::<D>())
}

/// `a is D`, for an entity whose columns start at `offset`; used by the derive.
#[doc(hidden)]
pub fn is_type<S, D: Entity>(offset: usize) -> Expression<S, bool> {
    Expression::from_node(type_marker::<D>(offset).node())
}

/// `a as D`, for an entity whose columns start at `offset`; used by the derive.
#[doc(hidden)]
pub fn as_type<S, D: Entity>(mut offset: usize) -> OptionalExpressions<S, D> {
    OptionalExpressions::new(type_marker::<D>(offset), &mut offset)
}

/// What lambdas get for an [`Optional`]: something that can be null, such as
/// the post in a left join of blogs with their posts.
pub struct OptionalExpressions<S, T: QueryElement> {
    marker: Marker,
    /// The first column, and the one after the last.
    columns: (usize, usize),
    inner: T::Expressions<S>,
}

impl<S, T: QueryElement> OptionalExpressions<S, T> {
    /// Its columns start at `offset`, which moves past them.
    pub(super) fn new(marker: Marker, offset: &mut usize) -> Self {
        let start = *offset;
        let inner = T::expressions(offset);
        Self { marker, columns: (start, *offset), inner }
    }

    pub(super) fn inner(&self) -> &T::Expressions<S> {
        &self.inner
    }

    /// `p?.Title`: an expression about the element, or null if there is none.
    ///
    /// The type is an `Option`; an expression that is one already keeps its
    /// type. A type of your own needs to implement
    /// [`NonNullable`](super::NonNullable) for this.
    pub fn map<V: Nullability, N: Into<ExpressionNode>>(
        self,
        selector: impl FnOnce(T::Expressions<S>) -> Expression<S, V, N>,
    ) -> Expression<S, V::Nullable> {
        let node = selector(self.inner).into_node();
        if self.is_null_without_row(&node) {
            return Expression::from_node(node);
        }
        let null = ExpressionNode::Constant(DbValue::Null, V::DB_TYPE);
        Expression::from_node(ExpressionNode::conditional(self.marker.node(), node, null))
    }

    /// `p != null`
    pub fn has_value(self) -> Expression<S, bool> {
        Expression::from_node(self.marker.node())
    }

    /// `p == null`
    pub fn is_null(self) -> Expression<S, bool> {
        !self.has_value()
    }

    /// Whether an expression is null by itself when all columns of the element
    /// are.
    fn is_null_without_row(&self, node: &ExpressionNode) -> bool {
        if let Marker::IsType(..) = self.marker {
            return false; // the row has the values of another type
        }
        let mut nodes = vec![node];
        while let Some(node) = nodes.pop() {
            match node {
                ExpressionNode::Property(index) if (self.columns.0..self.columns.1).contains(index) => return true,
                ExpressionNode::Unary(UnaryOperator::Negate, operand) | ExpressionNode::Cast(operand, _) => {
                    nodes.push(operand);
                }
                ExpressionNode::Binary(operator, left, right) if operator.is_arithmetic() => {
                    nodes.extend([&**left, &**right]);
                }
                ExpressionNode::Call(method, arguments) if !method.is_condition() => {
                    nodes.extend(arguments.iter().map(|a| &**a));
                }
                _ => {}
            }
        }
        false
    }
}

impl<S, T: QueryElement> Clone for OptionalExpressions<S, T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<S, T: QueryElement> Copy for OptionalExpressions<S, T> {}

impl<S, T: QueryElement> fmt::Debug for OptionalExpressions<S, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "OptionalExpressions({:?})", self.columns)
    }
}

impl<T: QueryElement> QueryElement for Optional<T> {
    type Expressions<S> = OptionalExpressions<S, T>;

    fn expressions<S>(offset: &mut usize) -> OptionalExpressions<S, T> {
        *offset += 1;
        OptionalExpressions::new(Marker::Column(*offset - 1), offset)
    }
}

impl<T: QueryResult> QueryResult for Optional<T> {
    type TrackedResult = Option<T::TrackedResult>;
    type UntrackedResult = Option<T::UntrackedResult>;

    fn layout(model: &Model) -> Result<Layout> {
        Ok(Layout::Optional(Box::new(T::layout(model)?)))
    }

    fn read_tracked(rows: Rows<'_>) -> Result<Vec<Self::TrackedResult>> {
        rows.optional(T::read_tracked)
    }

    fn read_untracked(rows: Rows<'_>) -> Result<Vec<Self::UntrackedResult>> {
        rows.optional(T::read_untracked)
    }
}

impl<S, T: QueryElement> Projection<S> for OptionalExpressions<S, T> {
    type Element = Optional<T>;

    fn append_nodes(self, nodes: &mut Vec<ExpressionNode>) {
        nodes.push(self.marker.node());
        nodes.extend((self.columns.0..self.columns.1).map(ExpressionNode::Property));
    }
}
