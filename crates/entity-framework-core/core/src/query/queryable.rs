//! `IQueryable`

use std::any::TypeId;
use std::fmt;
use std::marker::PhantomData;
use std::sync::Arc;

use rustnet_collections::List;
use rustnet_system::{Exception, Result};
use rustnet_threading::CancellationToken;

use super::element::{NoTracking, Projection, QueryElement, QueryResult, QueryTrackingBehavior, TrackAll, is_type};
use super::enumerable::AsyncEnumerable;
use super::expression::Expression;
use super::filters::{IgnoredFilters, QueryFilters};
use super::grouping::Grouping;
use super::include::IncludeRoot;
use super::node::{ExpressionNode, UnaryOperator};
use super::values::{OrderedValue, SummableValue};
use crate::context::ContextInner;
use crate::entity::Entity;
use crate::metadata::EntityType;
use crate::storage::{Aggregate, Ordering, Query, QueryOperator, QueryResultKind, QuerySource};
use crate::value::{DbType, DbValue, PropertyValue};

/// `IQueryable<T>`: a query for entities, or for what
/// [`select`](Self::select), [`join`](Self::join) and
/// [`group_by`](Self::group_by) make of them. The database runs it when one of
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
/// saved. That is why they are [`Tracked<T>`](crate::Tracked). After
/// [`as_no_tracking`](Self::as_no_tracking), a query returns plain `T`s, which
/// is faster; `M` is [`NoTracking`] then.
#[must_use = "a query does nothing until one of its `_async` methods is called"]
pub struct Queryable<T, M = TrackAll> {
    pub(crate) context: Arc<ContextInner>,
    pub(super) query: Query,
    pub(super) includes: Vec<IncludeRoot>,
    pub(super) ignored_filters: IgnoredFilters,
    pub(super) token: CancellationToken,
    /// A mistake in a part of the query, which is an error when it runs.
    pub(super) mistake: Option<Mistake>,
    _types: PhantomData<fn() -> (T, M)>,
}

/// What makes a query invalid, although its types are right.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Mistake {
    /// A part of it belongs to another context.
    OtherContext,
    /// `distinct` for entities of an owned type.
    DistinctParts,
}

fn no_elements() -> Exception {
    Exception::invalid_operation("Sequence contains no elements")
}

impl<T: Entity, M> Queryable<T, M> {
    pub(crate) fn all(context: Arc<ContextInner>, entity_type: Arc<EntityType>) -> Self {
        Self::from_source(context, QuerySource::Table(entity_type))
    }

    /// Leaves out the columns of the shadow properties of an owned type, which
    /// the elements don't have.
    pub(crate) fn without_shadow_properties(mut self) -> Self {
        if T::IS_OWNED {
            let columns = (0..T::TOTAL.properties).map(ExpressionNode::Property).collect();
            self.query.operators.push(QueryOperator::Select(columns));
        }
        self
    }
}

impl<T: Entity, M> Queryable<T, M> {
    /// `OfType<Cat>()`: the entities of one type, or of a type that derives from
    /// it, in a query for the type that it derives from.
    ///
    /// ```
    /// # use rustnet_entity_framework_core::*;
    /// # #[derive(Entity, Default)]
    /// # #[derived(Cat, Dog)]
    /// # struct Animal { id: i32, name: String }
    /// # #[derive(Entity, Default)]
    /// # struct Cat { #[base] animal: Animal, lives: i32 }
    /// # #[derive(Entity, Default)]
    /// # struct Dog { #[base] animal: Animal, breed: String }
    /// fn careful(animals: &Queryable<Animal>) -> Queryable<Cat> {
    ///     animals.where_(|a| a.name.starts_with("M")).of_type::<Cat>().where_(|c| c.lives.gt(1))
    /// }
    /// ```
    ///
    /// See [inheritance](trait@Entity#inheritance).
    pub fn of_type<D: Entity<Root = T::Root>>(&self) -> Queryable<D, M> {
        const {
            let (base, derived) = (T::START.types, D::START.types);
            assert!(base <= derived && derived < base + T::SUBTREE.types, "the type doesn't derive from the other one");
        }
        if TypeId::of::<D>() == TypeId::of::<T>() {
            return self.with_types();
        }
        self.filter(is_type::<T, D>(0).into_node()).with_types()
    }
}

impl<T, M> Queryable<T, M> {
    /// The rows of the source must be `T`s.
    pub(crate) fn from_source(context: Arc<ContextInner>, source: QuerySource) -> Self {
        Self {
            context,
            query: Query::from_source(source),
            includes: Vec::new(),
            ignored_filters: IgnoredFilters::None,
            token: CancellationToken::default(),
            mistake: None,
            _types: PhantomData,
        }
    }
}

impl<T: QueryElement, M> Queryable<T, M> {
    /// `AsQueryable()`: the query itself. Turns a `DbSet` into a variable that
    /// can be extended.
    pub fn as_queryable(&self) -> Self {
        self.clone()
    }

    fn with(&self, query: Query) -> Self {
        Self { query, ..self.clone() }
    }

    /// The same query, seen as one for other elements.
    pub(super) fn with_types<U, N>(&self) -> Queryable<U, N> {
        Queryable {
            context: self.context.clone(),
            query: self.query.clone(),
            includes: self.includes.clone(),
            ignored_filters: self.ignored_filters.clone(),
            token: self.token.clone(),
            mistake: self.mistake,
            _types: PhantomData,
        }
    }

    /// `Select(b => new { b.Url, b.Rating })`: something else for every
    /// element, which the database computes. Only the columns that are needed
    /// are read.
    ///
    /// ```
    /// # use rustnet_entity_framework_core::*;
    /// # use rustnet_system::Result;
    /// # #[derive(Entity)]
    /// # struct Blog { blog_id: i32, url: String, rating: Option<i32> }
    /// async fn urls(blogs: &DbSet<Blog>) -> Result<()> {
    ///     // One value.
    ///     let urls: Vec<String> = blogs.select(|b| b.url).to_array_async().await?;
    ///
    ///     // Several, as a tuple. What follows is about the tuple.
    ///     let best = blogs
    ///         .select(|b| (b.url, b.rating.get_value_or_default(0) * 2))
    ///         .where_(|(_, score)| score.gt(6))
    ///         .order_by(|(url, _)| url);
    ///     for (url, score) in &best.to_list_async().await? {
    ///         println!("{url}: {score}");
    ///     }
    ///     Ok(())
    /// }
    /// ```
    ///
    /// For a struct of your own, use `#[derive(Projection)]`. It adds a struct
    /// `...Projection` with the same fields, to say how each one is computed:
    ///
    /// ```
    /// # use rustnet_entity_framework_core::*;
    /// # #[derive(Entity)]
    /// # struct Blog { blog_id: i32, url: String, rating: Option<i32> }
    /// #[derive(Projection)]
    /// struct BlogSummary {
    ///     url: String,
    ///     is_good: bool,
    /// }
    ///
    /// fn summaries(blogs: &DbSet<Blog>) -> Queryable<BlogSummary> {
    ///     blogs.select(|b| BlogSummaryProjection { url: b.url, is_good: b.rating.gt(3) })
    /// }
    /// ```
    ///
    /// Entities that are part of the result are tracked, and nothing else is.
    pub fn select<P: Projection<T>>(&self, selector: impl FnOnce(T::Expressions<T>) -> P) -> Queryable<P::Element, M> {
        self.clone().project(selector(T::expressions(&mut 0)))
    }

    /// Goes on with the result of a lambda. `S` is `T`, or a pair in a join.
    pub(super) fn project<S, P: Projection<S>>(mut self, projection: P) -> Queryable<P::Element, M> {
        let mut nodes = Vec::new();
        projection.append_nodes(&mut nodes);
        let nodes: Vec<_> = nodes.into_iter().map(|n| self.query.hoist_aggregates(n)).collect();
        self.includes = IncludeRoot::project(&self.includes, &nodes);
        self.query.operators.push(QueryOperator::Select(nodes));
        self.with_types()
    }

    /// `GroupBy(p => p.BlogId)`: a [`Grouping`] for every key. Go on with
    /// [`select`](Self::select) for the key and aggregates of the elements:
    ///
    /// ```
    /// # use rustnet_entity_framework_core::*;
    /// # use rustnet_system::Result;
    /// # #[derive(Entity)]
    /// # struct Post { post_id: i32, title: String, blog_id: i32, likes: i32, is_draft: bool }
    /// async fn print(posts: &DbSet<Post>) -> Result<()> {
    ///     let blogs = posts
    ///         .group_by(|p| p.blog_id)
    ///         .where_(|g| g.count().gt(10)) // HAVING
    ///         .order_by_descending(|g| g.sum(|p| p.likes))
    ///         .select(|g| (g.key, g.count_where(|p| p.is_draft), g.max(|p| p.likes)));
    ///     for (blog_id, drafts, most_likes) in &blogs.to_list_async().await? {
    ///         println!("{blog_id}: {drafts} drafts, at most {most_likes} likes");
    ///     }
    ///     Ok(())
    /// }
    /// ```
    ///
    /// The key can also be a tuple, or a value that is computed, such as
    /// `(p.blog_id, p.created.year())`. Null is a key like others. The groups
    /// have no order until you sort them.
    pub fn group_by<K: Projection<T>>(
        &self,
        key: impl FnOnce(T::Expressions<T>) -> K,
    ) -> Queryable<Grouping<K::Element, T>, M>
    where
        T: QueryResult,
    {
        let mut keys = Vec::new();
        key(T::expressions(&mut 0)).append_nodes(&mut keys);
        let mut grouped = self.with_types();
        grouped.query.operators.push(QueryOperator::GroupBy { keys, aggregations: Vec::new() });
        grouped.includes.clear();
        grouped
    }

    /// `AsNoTracking()`: returns the entities without tracking them. Use it
    /// when they are only read.
    pub fn as_no_tracking(&self) -> Queryable<T, NoTracking> {
        self.with_types()
    }

    /// `AsTracking()`: takes back [`as_no_tracking`](Self::as_no_tracking).
    pub fn as_tracking(&self) -> Queryable<T> {
        self.with_types()
    }

    /// `IgnoreQueryFilters()`: leaves out the
    /// [filters](crate::metadata::EntityTypeBuilder::has_query_filter) that the
    /// model has for entity types. It is about the whole query, so also about
    /// entities that are joined or included, wherever it is called.
    pub fn ignore_query_filters(&self) -> Self {
        Self { ignored_filters: IgnoredFilters::All, ..self.clone() }
    }

    /// `IgnoreQueryFilters(["SoftDelete"])`: leaves out the
    /// [filters with these names](crate::metadata::EntityTypeBuilder::has_named_query_filter),
    /// and those of earlier calls. As in .NET, a name that no filter has makes no
    /// difference.
    ///
    /// ```
    /// use rustnet_entity_framework_core::{DbSet, Entity, ModelBuilder, Queryable};
    ///
    /// #[derive(Entity)]
    /// struct Post { id: i32, is_deleted: bool, is_draft: bool }
    ///
    /// fn configure(model: &mut ModelBuilder) {
    ///     model
    ///         .entity::<Post>()
    ///         .has_named_query_filter("soft_delete", |p| !p.is_deleted)
    ///         .has_named_query_filter("drafts", |p| !p.is_draft);
    /// }
    ///
    /// fn with_deleted(posts: &DbSet<Post>) -> Queryable<Post> {
    ///     posts.ignore_named_query_filters(["soft_delete"]) // still without drafts
    /// }
    /// ```
    pub fn ignore_named_query_filters<S: AsRef<str>>(&self, names: impl IntoIterator<Item = S>) -> Self {
        let mut query = self.clone();
        let names = names.into_iter().map(|name| Arc::from(name.as_ref())).collect();
        query.ignored_filters.extend(IgnoredFilters::Named(names));
        query
    }

    /// `WithCancellation(cancellationToken)`: the token that all methods of the
    /// query look at. In .NET they have a parameter for it.
    pub fn with_cancellation(&self, token: &CancellationToken) -> Self {
        Self { token: token.clone(), ..self.clone() }
    }

    /// `Where(b => ...)`: only the entities for which the condition is true.
    pub fn where_<N: Into<ExpressionNode>>(
        &self,
        predicate: impl FnOnce(T::Expressions<T>) -> Expression<T, bool, N>,
    ) -> Self {
        self.filter(predicate(T::expressions(&mut 0)).into_node())
    }

    pub(crate) fn filter(&self, predicate: ExpressionNode) -> Self {
        let mut query = self.query.clone();
        let predicate = query.hoist_aggregates(predicate);
        query.filter(predicate);
        self.with(query)
    }

    /// `OrderBy(b => b.Key)`: sorts by a value, nulls first (the database
    /// decides that). It replaces an earlier order.
    pub fn order_by<K, N: Into<ExpressionNode>>(
        &self,
        key: impl FnOnce(T::Expressions<T>) -> Expression<T, K, N>,
    ) -> Self {
        self.sort(key(T::expressions(&mut 0)).into_node(), false, false)
    }

    /// `OrderByDescending(b => b.Key)`
    pub fn order_by_descending<K, N: Into<ExpressionNode>>(
        &self,
        key: impl FnOnce(T::Expressions<T>) -> Expression<T, K, N>,
    ) -> Self {
        self.sort(key(T::expressions(&mut 0)).into_node(), true, false)
    }

    /// `ThenBy(b => b.Key)`: the order of entities that are equal in the order
    /// so far. If there is none, it is the same as
    /// [`order_by`](Self::order_by).
    pub fn then_by<K, N: Into<ExpressionNode>>(
        &self,
        key: impl FnOnce(T::Expressions<T>) -> Expression<T, K, N>,
    ) -> Self {
        self.sort(key(T::expressions(&mut 0)).into_node(), false, true)
    }

    /// `ThenByDescending(b => b.Key)`
    pub fn then_by_descending<K, N: Into<ExpressionNode>>(
        &self,
        key: impl FnOnce(T::Expressions<T>) -> Expression<T, K, N>,
    ) -> Self {
        self.sort(key(T::expressions(&mut 0)).into_node(), true, true)
    }

    fn sort(&self, key: ExpressionNode, is_descending: bool, is_additional: bool) -> Self {
        let mut query = self.query.clone();
        let ordering = Ordering { key: query.hoist_aggregates(key), is_descending };
        match query.operators.last_mut() {
            Some(QueryOperator::OrderBy(orderings) | QueryOperator::ThenBy(orderings)) if is_additional => {
                orderings.push(ordering);
            }
            _ if is_additional => query.operators.push(QueryOperator::ThenBy(vec![ordering])),
            last => {
                // The new order replaces it.
                if let Some(QueryOperator::OrderBy(_) | QueryOperator::ThenBy(_)) = last {
                    query.operators.pop();
                }
                query.operators.push(QueryOperator::OrderBy(vec![ordering]));
            }
        }
        self.with(query)
    }

    /// `Distinct()`: each element only once. The order is lost, so sort
    /// afterwards.
    ///
    /// ```
    /// # use rustnet_entity_framework_core::*;
    /// # #[derive(Entity)]
    /// # struct Post { post_id: i32, author: String }
    /// # fn example(posts: &DbSet<Post>) {
    /// let authors: Queryable<String> = posts.select(|p| p.author).distinct().order_by(|author| author);
    /// # }
    /// ```
    pub fn distinct(&self) -> Self
    where
        T: QueryResult,
    {
        let mut query = self.query.clone();
        query.operators.push(QueryOperator::Distinct);
        let mut distinct = self.with(query);
        // An error in the model is one of the query, too.
        if T::layout(self.context.model()).is_ok_and(|layout| layout.has_part()) {
            distinct.mistake.get_or_insert(Mistake::DistinctParts);
        }
        distinct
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
        self.check_context()?;
        let query = self.filters().apply(&self.query)?;
        self.context.database.query_string(&query.translated()?.query)
    }

    /// The filters of the model, for one run of the query.
    pub(crate) fn filters(&self) -> QueryFilters<'_> {
        QueryFilters::new(&self.context, &self.ignored_filters)
    }

    /// The query with these filters.
    pub(super) fn filtered(&self) -> Result<Self> {
        Ok(self.with(self.filters().apply(&self.query)?.into_owned()))
    }

    pub(super) fn check_context(&self) -> Result<()> {
        Err(Exception::invalid_operation(match self.mistake {
            None => return Ok(()),
            // CoreStrings.ErrorInvalidQueryable
            Some(Mistake::OtherContext) => {
                "Cannot use multiple context instances within a single query execution. Ensure the query uses a single \
                 context instance."
            }
            Some(Mistake::DistinctParts) => {
                "'distinct' cannot compare entities of an owned type, because a query for them doesn't have the key of \
                 their owner. Select the values to compare first."
            }
        }))
    }

    async fn value(&self, result: QueryResultKind) -> Result<DbValue> {
        self.check_context()?;
        let query = Query { result, ..self.filters().apply(&self.query)?.into_owned() };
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
        predicate: impl FnOnce(T::Expressions<T>) -> Expression<T, bool, N>,
    ) -> Result<bool> {
        let query = self.where_(predicate);
        query.has_any_async().await
    }

    /// `AllAsync(b => ...)`: whether the condition is true for all entities.
    pub async fn all_async<N: Into<ExpressionNode>>(
        &self,
        predicate: impl FnOnce(T::Expressions<T>) -> Expression<T, bool, N>,
    ) -> Result<bool> {
        let predicate = predicate(T::expressions(&mut 0)).into_node();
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
        predicate: impl FnOnce(T::Expressions<T>) -> Expression<T, bool, N>,
    ) -> Result<usize> {
        let query = self.where_(predicate);
        query.count_async().await
    }

    async fn aggregate<A: PropertyValue>(&self, aggregate: Aggregate, selector: ExpressionNode) -> Result<A> {
        let mut query = self.query.clone();
        let selector = query.hoist_aggregates(selector);
        let result = QueryResultKind::Aggregate { aggregate, selector, db_type: A::DB_TYPE };
        let value = self.with(query).value(result).await?;
        if value.is_null() && !A::IS_NULLABLE { Err(no_elements()) } else { A::from_db_value(&value) }
    }

    /// `MinAsync(b => b.Value)`: the smallest value, ignoring nulls. An error
    /// if there are no entities, or `None` if the value is an `Option`; see
    /// [`to_nullable`](Expression::to_nullable).
    pub async fn min_async<V: OrderedValue, N: Into<ExpressionNode>>(
        &self,
        selector: impl FnOnce(T::Expressions<T>) -> Expression<T, V, N>,
    ) -> Result<V> {
        let selector = selector(T::expressions(&mut 0)).into_node();
        self.aggregate(Aggregate::Min, selector).await
    }

    /// `MaxAsync(b => b.Value)`: the largest value, ignoring nulls. An error if
    /// there are no entities, or `None` if the value is an `Option`; see
    /// [`to_nullable`](Expression::to_nullable).
    pub async fn max_async<V: OrderedValue, N: Into<ExpressionNode>>(
        &self,
        selector: impl FnOnce(T::Expressions<T>) -> Expression<T, V, N>,
    ) -> Result<V> {
        let selector = selector(T::expressions(&mut 0)).into_node();
        self.aggregate(Aggregate::Max, selector).await
    }

    /// `SumAsync(b => b.Value)`: the sum, ignoring nulls. 0 if there are no
    /// entities.
    pub async fn sum_async<V: SummableValue, N: Into<ExpressionNode>>(
        &self,
        selector: impl FnOnce(T::Expressions<T>) -> Expression<T, V, N>,
    ) -> Result<V::Sum> {
        let selector = selector(T::expressions(&mut 0)).into_node();
        self.aggregate(Aggregate::Sum, selector).await
    }

    /// `AverageAsync(b => b.Value)`: the average, ignoring nulls. An error if
    /// there are no entities, or `None` if the value is an `Option`.
    pub async fn average_async<V: SummableValue, N: Into<ExpressionNode>>(
        &self,
        selector: impl FnOnce(T::Expressions<T>) -> Expression<T, V, N>,
    ) -> Result<V::Average> {
        let selector = selector(T::expressions(&mut 0)).into_node();
        self.aggregate(Aggregate::Average, selector).await
    }
}

impl<T: QueryResult, M: QueryTrackingBehavior> Queryable<T, M> {
    async fn read(&self, token: &CancellationToken) -> Result<List<M::Result<T>>> {
        self.check_context()?;
        let elements = self.context.read::<T, M>(&self.query, &self.includes, self.filters(), token).await?;
        Ok(elements.into_iter().collect())
    }

    /// `ToListAsync()`: reads the entities. The ones that the context tracks
    /// already are returned as they are, with their changes.
    pub async fn to_list_async(&self) -> Result<List<M::Result<T>>> {
        self.read(&self.token).await
    }

    /// `ToListAsync(cancellationToken)`; see also
    /// [`with_cancellation`](Self::with_cancellation).
    pub async fn to_list_async_with_token(&self, token: &CancellationToken) -> Result<List<M::Result<T>>> {
        self.read(token).await
    }

    /// `ToArrayAsync()`: like [`to_list_async`](Self::to_list_async), as a
    /// `Vec`.
    pub async fn to_array_async(&self) -> Result<Vec<M::Result<T>>> {
        Ok(self.to_list_async().await?.into_iter().collect())
    }

    /// `AsAsyncEnumerable()`: reads the entities one after the other, while the
    /// database still looks for more. Use it for results that are too large to
    /// have all of them in memory.
    ///
    /// ```
    /// # use rustnet_entity_framework_core::*;
    /// # use rustnet_system::Result;
    /// # #[derive(Entity)]
    /// # struct Post { post_id: i32, title: String, content: String }
    /// async fn export(posts: &DbSet<Post>) -> Result<()> {
    ///     // await foreach (var post in posts.AsNoTracking().AsAsyncEnumerable())
    ///     let mut posts = posts.as_no_tracking().as_async_enumerable();
    ///     while let Some(post) = posts.next_async().await {
    ///         println!("{}", post?.title);
    ///     }
    ///     Ok(())
    /// }
    /// ```
    ///
    /// The context is busy until the end is reached or the stream is dropped:
    /// other operations, such as `save_changes_async`, fail meanwhile. The
    /// context remembers the entities it tracks, so usually the query should
    /// have [`as_no_tracking`](Self::as_no_tracking).
    ///
    /// SQL of your own that also changes data, such as `INSERT ... RETURNING`,
    /// should be read to its end. If the stream is dropped before it, it
    /// depends on the database and the time whether the changes are kept.
    ///
    /// A query with an [`include`](Queryable::include) reads all entities
    /// before the first one is returned, because the next query needs them. The
    /// same goes for entities with [owned types](crate::Entity#owned-types). To
    /// read many of those, [`select`](Self::select) the values that you need, or
    /// read a page at a time with [`skip`](Self::skip) and [`take`](Self::take).
    ///
    /// The result is a [`Stream`](futures_core::Stream), so it also has the
    /// methods of `IAsyncEnumerable` in `rustnet-linq-async`.
    pub fn as_async_enumerable(&self) -> AsyncEnumerable<M::Result<T>> {
        AsyncEnumerable::new(self.clone())
    }

    /// `ForEachAsync(b => ...)`: calls a function for every entity, as they are
    /// read. See [`as_async_enumerable`](Self::as_async_enumerable).
    pub async fn for_each_async(&self, mut action: impl FnMut(M::Result<T>)) -> Result<()> {
        let mut elements = self.as_async_enumerable();
        while let Some(element) = elements.next_async().await {
            action(element?);
        }
        Ok(())
    }

    /// `FirstAsync()`: the first entity. An error if there is none.
    pub async fn first_async(&self) -> Result<M::Result<T>> {
        self.first_or_default_async().await?.ok_or_else(no_elements)
    }

    /// `FirstAsync(b => ...)`: the first entity for which the condition is
    /// true. An error if there is none.
    pub async fn first_where_async<N: Into<ExpressionNode>>(
        &self,
        predicate: impl FnOnce(T::Expressions<T>) -> Expression<T, bool, N>,
    ) -> Result<M::Result<T>> {
        let query = self.where_(predicate);
        query.first_async().await
    }

    /// `FirstOrDefaultAsync()`: the first entity, or `None`.
    pub async fn first_or_default_async(&self) -> Result<Option<M::Result<T>>> {
        let query = self.take(1);
        Ok(query.to_list_async().await?.into_iter().next())
    }

    /// `FirstOrDefaultAsync(b => ...)`: the first entity for which the
    /// condition is true, or `None`.
    pub async fn first_or_default_where_async<N: Into<ExpressionNode>>(
        &self,
        predicate: impl FnOnce(T::Expressions<T>) -> Expression<T, bool, N>,
    ) -> Result<Option<M::Result<T>>> {
        let query = self.where_(predicate);
        query.first_or_default_async().await
    }

    /// `LastAsync()`: the last entity of a query that is sorted. An error if
    /// there is none.
    pub async fn last_async(&self) -> Result<M::Result<T>> {
        self.reverse("last_async")?.first_async().await
    }

    /// `LastAsync(b => ...)`: the last entity for which the condition is true.
    /// An error if there is none.
    pub async fn last_where_async<N: Into<ExpressionNode>>(
        &self,
        predicate: impl FnOnce(T::Expressions<T>) -> Expression<T, bool, N>,
    ) -> Result<M::Result<T>> {
        let query = self.where_(predicate).reverse("last_where_async")?;
        query.first_async().await
    }

    /// `LastOrDefaultAsync()`: the last entity of a query that is sorted, or
    /// `None`.
    pub async fn last_or_default_async(&self) -> Result<Option<M::Result<T>>> {
        self.reverse("last_or_default_async")?.first_or_default_async().await
    }

    /// `LastOrDefaultAsync(b => ...)`: the last entity for which the condition
    /// is true, or `None`.
    pub async fn last_or_default_where_async<N: Into<ExpressionNode>>(
        &self,
        predicate: impl FnOnce(T::Expressions<T>) -> Expression<T, bool, N>,
    ) -> Result<Option<M::Result<T>>> {
        let query = self.where_(predicate).reverse("last_or_default_where_async")?;
        query.first_or_default_async().await
    }

    fn reverse(&self, method: &str) -> Result<Self> {
        if !self.query.is_ordered() {
            // CoreStrings.LastUsedWithoutOrderBy
            return Err(Exception::invalid_operation(format!(
                "Queries performing '{method}' operation must have a deterministic sort order. Rewrite the query to \
                 apply an 'order_by' operation on the sequence before calling '{method}'."
            )));
        }
        let mut query = self.query.clone();
        query.operators.push(QueryOperator::Reverse);
        Ok(self.with(query))
    }

    /// `SingleAsync()`: the only entity. An error if there is none, or more
    /// than one.
    pub async fn single_async(&self) -> Result<M::Result<T>> {
        self.single_or_default_async().await?.ok_or_else(no_elements)
    }

    /// `SingleAsync(b => ...)`: the only entity for which the condition is
    /// true. An error if there is none, or more than one.
    pub async fn single_where_async<N: Into<ExpressionNode>>(
        &self,
        predicate: impl FnOnce(T::Expressions<T>) -> Expression<T, bool, N>,
    ) -> Result<M::Result<T>> {
        let query = self.where_(predicate);
        query.single_async().await
    }

    /// `SingleOrDefaultAsync()`: the only entity, or `None`. An error if there
    /// is more than one.
    pub async fn single_or_default_async(&self) -> Result<Option<M::Result<T>>> {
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
        predicate: impl FnOnce(T::Expressions<T>) -> Expression<T, bool, N>,
    ) -> Result<Option<M::Result<T>>> {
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

impl<T, M> Clone for Queryable<T, M> {
    fn clone(&self) -> Self {
        Self {
            context: self.context.clone(),
            query: self.query.clone(),
            includes: self.includes.clone(),
            ignored_filters: self.ignored_filters.clone(),
            token: self.token.clone(),
            mistake: self.mistake,
            _types: PhantomData,
        }
    }
}

impl<T, M> fmt::Debug for Queryable<T, M> {
    /// Without the values, which can be confidential.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Queryable<{}>", crate::errors::short_name(std::any::type_name::<T>()))
    }
}

impl QueryResultKind {
    /// The type of the one value that is returned, or `None` for the rows.
    pub fn db_type(&self) -> Option<DbType> {
        match self {
            Self::Rows => None,
            Self::Any => Some(DbType::Boolean),
            Self::Count => Some(DbType::Int64),
            Self::Aggregate { db_type, .. } => Some(*db_type),
        }
    }
}
