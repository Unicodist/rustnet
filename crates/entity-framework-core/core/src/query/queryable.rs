//! `IQueryable`

use std::fmt;
use std::marker::PhantomData;
use std::sync::Arc;

use rustnet_collections::List;
use rustnet_system::{Exception, Result};
use rustnet_threading::CancellationToken;

use super::expression::Expression;
use super::node::{BinaryOperator, ExpressionNode, UnaryOperator};
use super::values::{OrderedValue, SummableValue};
use crate::context::ContextInner;
use crate::entity::{Entity, Tracked};
use crate::metadata::EntityType;
use crate::storage::{Aggregate, Ordering, Query, QueryOperator, QueryResultKind};
use crate::value::{DbType, DbValue, PropertyValue};

/// `IQueryable<T>`: a query for entities, which the database runs when one of
/// the `_async` methods is called.
///
/// A [`DbSet`](crate::DbSet) is the query for all entities of its type, so all
/// methods are available on it.
///
/// ```
/// # use rustnet_entity_framework_core::*;
/// # use rustnet_system::Result;
/// # #[derive(Entity)]
/// # struct Blog { blog_id: i32, url: String, rating: Option<i32> }
/// # #[derive(DbContext)]
/// # struct BloggingContext { context: DbContext, blogs: DbSet<Blog> }
/// async fn best_blogs(db: &BloggingContext, page: usize) -> Result<()> {
///     let good = db.blogs.where_(|b| b.rating.gt(3).and(b.url.contains("dotnet")));
///     println!("{} good blogs", good.count_async().await?);
///
///     let blogs = good.order_by_descending(|b| b.rating).then_by(|b| b.url).skip(page * 10).take(10);
///     for blog in &blogs.to_list_async().await? {
///         println!("{}", blog.read().url);
///     }
///     Ok(())
/// }
/// ```
///
/// The methods don't change the query but return a new one, so a query can be
/// used several times and extended step by step:
///
/// ```
/// # use rustnet_entity_framework_core::*;
/// # #[derive(Entity)]
/// # struct Blog { blog_id: i32, url: String, rating: Option<i32> }
/// fn search(blogs: &Queryable<Blog>, text: Option<&str>, by_rating: bool) -> Queryable<Blog> {
///     let mut query = blogs.clone();
///     if let Some(text) = text {
///         query = query.where_(|b| b.url.contains(text));
///     }
///     if by_rating { query.order_by_descending(|b| b.rating) } else { query.order_by(|b| b.url) }
/// }
/// // search(&db.blogs, Some("dotnet"), true).to_list_async().await?
/// ```
///
/// Values such as `text` are sent as parameters (or quoted, if there are more
/// than the database allows). They never become part of
/// the SQL.
///
/// ## Tracking
///
/// The context tracks the entities it returns, so that changes to them are
/// saved. That is why they are [`Tracked<T>`](Tracked), the default of `R`.
/// After [`as_no_tracking`](Self::as_no_tracking), a query returns plain `T`s,
/// which is faster.
#[must_use = "a query does nothing until one of its `_async` methods is called"]
pub struct Queryable<T, R = Tracked<T>> {
    pub(crate) context: Arc<ContextInner>,
    query: Query,
    token: CancellationToken,
    _types: PhantomData<fn() -> (T, R)>,
}

/// What a query returns for an entity: a [`Tracked`] one, or the entity itself.
pub trait QueryResult<T: Entity>: Sized + Send + 'static {
    #[doc(hidden)]
    fn from_rows(rows: Rows<'_>) -> Result<List<Self>>;
}

/// The rows that a query has read.
#[doc(hidden)]
pub struct Rows<'a> {
    pub(crate) context: &'a ContextInner,
    pub(crate) entity_type: &'a Arc<EntityType>,
    pub(crate) rows: Vec<Vec<DbValue>>,
}

impl<T: Entity> QueryResult<T> for Tracked<T> {
    fn from_rows(rows: Rows<'_>) -> Result<List<Self>> {
        let Rows { context, entity_type, rows } = rows;
        if entity_type.is_keyless() {
            return rows.into_iter().map(|row| T::from_values(&row).map(Tracked::new)).collect();
        }
        let mut state = context.state.lock();
        rows.into_iter()
            .map(|row| {
                let cell = state.track_row(entity_type, row, |v| Ok(Tracked::new(T::from_values(v)?).as_cell()))?;
                Ok(Tracked::from_cell(&cell).expect("the entity type determines the type of its entities"))
            })
            .collect()
    }
}

impl<T: Entity> QueryResult<T> for T {
    fn from_rows(rows: Rows<'_>) -> Result<List<Self>> {
        rows.rows.iter().map(|row| T::from_values(row)).collect()
    }
}

fn no_elements() -> Exception {
    Exception::invalid_operation("Sequence contains no elements")
}

impl<T: Entity, R> Queryable<T, R> {
    pub(crate) fn all(context: Arc<ContextInner>, entity_type: Arc<EntityType>) -> Self {
        Self { context, query: Query::all(entity_type), token: CancellationToken::default(), _types: PhantomData }
    }

    /// `AsQueryable()`: the query itself. Turns a `DbSet` into a variable that
    /// can be extended.
    pub fn as_queryable(&self) -> Self {
        self.clone()
    }

    fn with(&self, query: Query) -> Self {
        Self { context: self.context.clone(), query, token: self.token.clone(), _types: PhantomData }
    }

    fn with_result<S>(&self) -> Queryable<T, S> {
        Queryable {
            context: self.context.clone(),
            query: self.query.clone(),
            token: self.token.clone(),
            _types: PhantomData,
        }
    }

    /// `AsNoTracking()`: returns the entities without tracking them. Use it
    /// when they are only read.
    pub fn as_no_tracking(&self) -> Queryable<T, T> {
        self.with_result()
    }

    /// `AsTracking()`: takes back [`as_no_tracking`](Self::as_no_tracking).
    pub fn as_tracking(&self) -> Queryable<T> {
        self.with_result()
    }

    /// `WithCancellation(cancellationToken)`: the token that all methods of the
    /// query look at. In .NET they have a parameter for it.
    pub fn with_cancellation(&self, token: &CancellationToken) -> Self {
        Self { token: token.clone(), ..self.clone() }
    }

    /// `Where(b => ...)`: only the entities for which the condition is true.
    pub fn where_<N: Into<ExpressionNode>>(
        &self,
        predicate: impl FnOnce(T::Properties) -> Expression<T, bool, N>,
    ) -> Self {
        self.filter(predicate(T::properties()).into_node())
    }

    fn filter(&self, predicate: ExpressionNode) -> Self {
        let mut query = self.query.clone();
        // One condition, however many calls it comes from.
        if let Some(QueryOperator::Where(earlier)) = query.operators.last_mut() {
            *earlier = ExpressionNode::binary(BinaryOperator::AndAlso, earlier.clone(), predicate);
        } else {
            query.operators.push(QueryOperator::Where(predicate));
        }
        self.with(query)
    }

    /// `OrderBy(b => b.Key)`: sorts by a value, nulls first (the database
    /// decides that). It replaces an earlier order.
    pub fn order_by<K, N: Into<ExpressionNode>>(&self, key: impl FnOnce(T::Properties) -> Expression<T, K, N>) -> Self {
        self.sort(key(T::properties()).into_node(), false, false)
    }

    /// `OrderByDescending(b => b.Key)`
    pub fn order_by_descending<K, N: Into<ExpressionNode>>(
        &self,
        key: impl FnOnce(T::Properties) -> Expression<T, K, N>,
    ) -> Self {
        self.sort(key(T::properties()).into_node(), true, false)
    }

    /// `ThenBy(b => b.Key)`: the order of entities that are equal in the order
    /// so far. If there is none, it is the same as
    /// [`order_by`](Self::order_by).
    pub fn then_by<K, N: Into<ExpressionNode>>(&self, key: impl FnOnce(T::Properties) -> Expression<T, K, N>) -> Self {
        self.sort(key(T::properties()).into_node(), false, true)
    }

    /// `ThenByDescending(b => b.Key)`
    pub fn then_by_descending<K, N: Into<ExpressionNode>>(
        &self,
        key: impl FnOnce(T::Properties) -> Expression<T, K, N>,
    ) -> Self {
        self.sort(key(T::properties()).into_node(), true, true)
    }

    fn sort(&self, key: ExpressionNode, is_descending: bool, is_additional: bool) -> Self {
        let mut orderings = if is_additional { self.query.orderings().to_vec() } else { Vec::new() };
        orderings.push(Ordering { key, is_descending });
        self.with_orderings(orderings)
    }

    fn with_orderings(&self, orderings: Vec<Ordering>) -> Self {
        let mut query = self.query.clone();
        if let Some(QueryOperator::OrderBy(_)) = query.operators.last() {
            query.operators.pop();
        }
        query.operators.push(QueryOperator::OrderBy(orderings));
        self.with(query)
    }

    /// `Skip(count)`: leaves out the first entities. Sort the query first:
    /// otherwise the database can return the entities in any order.
    pub fn skip(&self, count: usize) -> Self {
        let mut query = self.query.clone();
        query.skip(count as u64);
        self.with(query)
    }

    /// `Take(count)`: at most this many entities. Sort the query first:
    /// otherwise the database can return any of them.
    pub fn take(&self, count: usize) -> Self {
        let mut query = self.query.clone();
        query.take(count as u64);
        self.with(query)
    }

    /// `ToQueryString()`: the SQL of the query with its parameters, for
    /// debugging. The parameters are only shown when sensitive data logging is
    /// on.
    pub fn to_query_string(&self) -> Result<String> {
        self.context.database.query_string(&*self.query.balanced()?)
    }

    async fn value(&self, result: QueryResultKind) -> Result<DbValue> {
        let query = Query { result, ..self.query.clone() };
        let rows = self.context.query(&query, &self.token).await?;
        rows.into_iter().next().and_then(|row| row.into_iter().next()).ok_or_else(no_elements)
    }

    /// `AnyAsync()`: whether there are any entities.
    pub async fn has_any_async(&self) -> Result<bool> {
        bool::from_db_value(&self.value(QueryResultKind::Any).await?)
    }

    /// `AnyAsync(b => ...)`: whether the condition is true for any entity.
    pub async fn any_async<N: Into<ExpressionNode>>(
        &self,
        predicate: impl FnOnce(T::Properties) -> Expression<T, bool, N>,
    ) -> Result<bool> {
        let query = self.where_(predicate);
        query.has_any_async().await
    }

    /// `AllAsync(b => ...)`: whether the condition is true for all entities.
    pub async fn all_async<N: Into<ExpressionNode>>(
        &self,
        predicate: impl FnOnce(T::Properties) -> Expression<T, bool, N>,
    ) -> Result<bool> {
        let predicate = predicate(T::properties()).into_node();
        let exceptions = self.filter(ExpressionNode::unary(UnaryOperator::Not, predicate));
        Ok(!exceptions.has_any_async().await?)
    }

    /// `CountAsync()`: the number of entities.
    pub async fn count_async(&self) -> Result<usize> {
        let count = self.value(QueryResultKind::Count).await?;
        let count = count.as_integer().and_then(|c| usize::try_from(c).ok());
        count.ok_or_else(|| Exception::invalid_operation("The database returned an invalid number of rows."))
    }

    /// `CountAsync(b => ...)`: the number of entities for which the condition
    /// is true.
    pub async fn count_where_async<N: Into<ExpressionNode>>(
        &self,
        predicate: impl FnOnce(T::Properties) -> Expression<T, bool, N>,
    ) -> Result<usize> {
        let query = self.where_(predicate);
        query.count_async().await
    }

    async fn aggregate<A: PropertyValue>(&self, aggregate: Aggregate, selector: ExpressionNode) -> Result<A> {
        let result = QueryResultKind::Aggregate { aggregate, selector, db_type: A::DB_TYPE };
        let value = self.value(result).await?;
        if value.is_null() && !A::IS_NULLABLE { Err(no_elements()) } else { A::from_db_value(&value) }
    }

    /// `MinAsync(b => b.Value)`: the smallest value, ignoring nulls. An error
    /// if there are no entities, or `None` if the value is an `Option`; see
    /// [`to_nullable`](Expression::to_nullable).
    pub async fn min_async<V: OrderedValue, N: Into<ExpressionNode>>(
        &self,
        selector: impl FnOnce(T::Properties) -> Expression<T, V, N>,
    ) -> Result<V> {
        let selector = selector(T::properties()).into_node();
        self.aggregate(Aggregate::Min, selector).await
    }

    /// `MaxAsync(b => b.Value)`: the largest value, ignoring nulls. An error if
    /// there are no entities, or `None` if the value is an `Option`; see
    /// [`to_nullable`](Expression::to_nullable).
    pub async fn max_async<V: OrderedValue, N: Into<ExpressionNode>>(
        &self,
        selector: impl FnOnce(T::Properties) -> Expression<T, V, N>,
    ) -> Result<V> {
        let selector = selector(T::properties()).into_node();
        self.aggregate(Aggregate::Max, selector).await
    }

    /// `SumAsync(b => b.Value)`: the sum, ignoring nulls. 0 if there are no
    /// entities.
    pub async fn sum_async<V: SummableValue, N: Into<ExpressionNode>>(
        &self,
        selector: impl FnOnce(T::Properties) -> Expression<T, V, N>,
    ) -> Result<V::Sum> {
        let selector = selector(T::properties()).into_node();
        self.aggregate(Aggregate::Sum, selector).await
    }

    /// `AverageAsync(b => b.Value)`: the average, ignoring nulls. An error if
    /// there are no entities, or `None` if the value is an `Option`.
    pub async fn average_async<V: SummableValue, N: Into<ExpressionNode>>(
        &self,
        selector: impl FnOnce(T::Properties) -> Expression<T, V, N>,
    ) -> Result<V::Average> {
        let selector = selector(T::properties()).into_node();
        self.aggregate(Aggregate::Average, selector).await
    }
}

impl<T: Entity, R: QueryResult<T>> Queryable<T, R> {
    async fn read(&self, token: &CancellationToken) -> Result<List<R>> {
        let rows = self.context.query(&self.query, token).await?;
        R::from_rows(Rows { context: &self.context, entity_type: &self.query.entity_type, rows })
    }

    /// `ToListAsync()`: reads the entities. The ones that the context tracks
    /// already are returned as they are, with their changes.
    pub async fn to_list_async(&self) -> Result<List<R>> {
        self.read(&self.token).await
    }

    /// `ToListAsync(cancellationToken)`; see also
    /// [`with_cancellation`](Self::with_cancellation).
    pub async fn to_list_async_with_token(&self, token: &CancellationToken) -> Result<List<R>> {
        self.read(token).await
    }

    /// `ToArrayAsync()`: like [`to_list_async`](Self::to_list_async), as a
    /// `Vec`.
    pub async fn to_array_async(&self) -> Result<Vec<R>> {
        Ok(self.to_list_async().await?.into_iter().collect())
    }

    /// `FirstAsync()`: the first entity. An error if there is none.
    pub async fn first_async(&self) -> Result<R> {
        self.first_or_default_async().await?.ok_or_else(no_elements)
    }

    /// `FirstAsync(b => ...)`: the first entity for which the condition is
    /// true. An error if there is none.
    pub async fn first_where_async<N: Into<ExpressionNode>>(
        &self,
        predicate: impl FnOnce(T::Properties) -> Expression<T, bool, N>,
    ) -> Result<R> {
        let query = self.where_(predicate);
        query.first_async().await
    }

    /// `FirstOrDefaultAsync()`: the first entity, or `None`.
    pub async fn first_or_default_async(&self) -> Result<Option<R>> {
        let query = self.take(1);
        Ok(query.to_list_async().await?.into_iter().next())
    }

    /// `FirstOrDefaultAsync(b => ...)`: the first entity for which the
    /// condition is true, or `None`.
    pub async fn first_or_default_where_async<N: Into<ExpressionNode>>(
        &self,
        predicate: impl FnOnce(T::Properties) -> Expression<T, bool, N>,
    ) -> Result<Option<R>> {
        let query = self.where_(predicate);
        query.first_or_default_async().await
    }

    /// `LastAsync()`: the last entity of a query that is sorted. An error if
    /// there is none.
    pub async fn last_async(&self) -> Result<R> {
        self.reverse("last_async")?.first_async().await
    }

    /// `LastAsync(b => ...)`: the last entity for which the condition is true.
    /// An error if there is none.
    pub async fn last_where_async<N: Into<ExpressionNode>>(
        &self,
        predicate: impl FnOnce(T::Properties) -> Expression<T, bool, N>,
    ) -> Result<R> {
        let query = self.where_(predicate).reverse("last_where_async")?;
        query.first_async().await
    }

    /// `LastOrDefaultAsync()`: the last entity of a query that is sorted, or
    /// `None`.
    pub async fn last_or_default_async(&self) -> Result<Option<R>> {
        self.reverse("last_or_default_async")?.first_or_default_async().await
    }

    /// `LastOrDefaultAsync(b => ...)`: the last entity for which the condition
    /// is true, or `None`.
    pub async fn last_or_default_where_async<N: Into<ExpressionNode>>(
        &self,
        predicate: impl FnOnce(T::Properties) -> Expression<T, bool, N>,
    ) -> Result<Option<R>> {
        let query = self.where_(predicate).reverse("last_or_default_where_async")?;
        query.first_or_default_async().await
    }

    fn reverse(&self, method: &str) -> Result<Self> {
        let mut orderings = self.query.orderings().to_vec();
        if orderings.is_empty() {
            // CoreStrings.LastUsedWithoutOrderBy
            return Err(Exception::invalid_operation(format!(
                "Queries performing '{method}' operation must have a deterministic sort order. Rewrite the query to \
                 apply an 'order_by' operation on the sequence before calling '{method}'."
            )));
        }
        orderings.iter_mut().for_each(|o| o.is_descending = !o.is_descending);
        Ok(self.with_orderings(orderings))
    }

    /// `SingleAsync()`: the only entity. An error if there is none, or more
    /// than one.
    pub async fn single_async(&self) -> Result<R> {
        self.single_or_default_async().await?.ok_or_else(no_elements)
    }

    /// `SingleAsync(b => ...)`: the only entity for which the condition is
    /// true. An error if there is none, or more than one.
    pub async fn single_where_async<N: Into<ExpressionNode>>(
        &self,
        predicate: impl FnOnce(T::Properties) -> Expression<T, bool, N>,
    ) -> Result<R> {
        let query = self.where_(predicate);
        query.single_async().await
    }

    /// `SingleOrDefaultAsync()`: the only entity, or `None`. An error if there
    /// is more than one.
    pub async fn single_or_default_async(&self) -> Result<Option<R>> {
        let query = self.take(2);
        let mut entities = query.to_list_async().await?.into_iter();
        match (entities.next(), entities.next()) {
            (_, Some(_)) => Err(Exception::invalid_operation("Sequence contains more than one element")),
            (first, None) => Ok(first),
        }
    }

    /// `SingleOrDefaultAsync(b => ...)`: the only entity for which the
    /// condition is true, or `None`. An error if there is more than one.
    pub async fn single_or_default_where_async<N: Into<ExpressionNode>>(
        &self,
        predicate: impl FnOnce(T::Properties) -> Expression<T, bool, N>,
    ) -> Result<Option<R>> {
        let query = self.where_(predicate);
        query.single_or_default_async().await
    }
}

impl<T: Entity> Queryable<T> {
    /// `LoadAsync()`: reads the entities into the context, for
    /// [`DbSet::local`](crate::DbSet::local) and `find_async`.
    pub async fn load_async(&self) -> Result<()> {
        self.to_list_async().await.map(drop)
    }
}

impl<T, R> Clone for Queryable<T, R> {
    fn clone(&self) -> Self {
        Self {
            context: self.context.clone(),
            query: self.query.clone(),
            token: self.token.clone(),
            _types: PhantomData,
        }
    }
}

impl<T, R> fmt::Debug for Queryable<T, R> {
    /// Without the values, which can be confidential.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Queryable<{}>", self.query.entity_type.name())
    }
}

impl QueryResultKind {
    /// The type of the one value that is returned, or `None` for entities.
    pub fn db_type(&self) -> Option<DbType> {
        match self {
            Self::Entities => None,
            Self::Any => Some(DbType::Boolean),
            Self::Count => Some(DbType::Int64),
            Self::Aggregate { db_type, .. } => Some(*db_type),
        }
    }
}
