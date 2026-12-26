//! `Join`, `LeftJoin`, `RightJoin` and `SelectMany`.

use std::marker::PhantomData;
use std::sync::Arc;

use super::element::{Marker, OptionalExpressions, Projection, QueryElement, QueryResult};
use super::expression::Expression;
use super::filters::IgnoredFilters;
use super::include::{IncludeRoot, sides};
use super::node::ExpressionNode;
use super::queryable::{Mistake, Queryable};
use super::values::Nullability;
use crate::context::ContextInner;
use crate::entity::Entity;
use crate::navigation::{Collection, NavigationExpression};
use crate::set::DbSet;
use crate::storage::{JoinKind, Query, QueryColumn, QueryOperator};
use crate::value::{DbType, DbValue};

/// The element that the result lambda of a join is about: a pair that has no
/// name yet.
pub struct Joined<T, I>(PhantomData<fn() -> (T, I)>);

/// The element that the first lambda of
/// [`select_many`](Queryable::select_many) is about. It is another type than
/// `T`, so that a query in the lambda can't use the element by mistake: the
/// query is the same for every element.
///
/// ```compile_fail
/// # use rustnet_entity_framework_core::*;
/// # #[derive(Entity)]
/// # struct Node { id: i32, parent_id: Option<i32> }
/// # fn example(nodes: &DbSet<Node>) {
/// // error: use `join`, or a navigation
/// nodes.select_many(|parent| nodes.where_(|child| child.parent_id.eq(parent.id)));
/// # }
/// ```
pub struct Outer<T>(PhantomData<fn() -> T>);

/// The key that a join compares, for elements of type `S`: an expression, or a
/// tuple of up to 6.
///
/// The keys of both sides need the same [`Key`](Self::Key). A type and its
/// `Option` have the same, so a foreign key that can be null needs no
/// conversion.
#[diagnostic::on_unimplemented(message = "`{Self}` can't be the key of a join")]
pub trait JoinKey<S> {
    /// The type of the key, without `Option`.
    type Key;

    #[doc(hidden)]
    fn append_nodes(self, nodes: &mut Vec<ExpressionNode>);
}

impl<S, T: Nullability, N: Into<ExpressionNode>> JoinKey<S> for Expression<S, T, N> {
    type Key = T::NonNull;

    fn append_nodes(self, nodes: &mut Vec<ExpressionNode>) {
        nodes.push(self.into_node());
    }
}

macro_rules! tuple {
    ($($name:ident $value:ident)+) => {
        impl<Scope, $($name: JoinKey<Scope>),+> JoinKey<Scope> for ($($name,)+) {
            type Key = ($($name::Key,)+);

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

fn key_nodes<S, K: JoinKey<S>>(key: K) -> Vec<ExpressionNode> {
    let mut nodes = Vec::new();
    key.append_nodes(&mut nodes);
    nodes
}

/// What the lambda of [`select_many`](Queryable::select_many) returns for the
/// elements of the scope `S`: a collection navigation such as `b.posts`, or a query.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is neither a collection navigation of the element nor a query",
    note = "for a navigation of an entity that is a part of the element, `select` the entity first"
)]
pub trait CollectionSelector<S> {
    /// The elements of the collection.
    type Element: QueryResult;

    #[doc(hidden)]
    fn into_join(self, context: JoinContext<'_>) -> JoinSource;
}

/// The context of the query that is joined, and what the query is.
#[doc(hidden)]
pub struct JoinContext<'a>(&'a ContextInner, &'a Query);

/// The other side of a join.
#[doc(hidden)]
pub struct JoinSource {
    query: Query,
    keys: Vec<(ExpressionNode, ExpressionNode)>,
    includes: Vec<IncludeRoot>,
    ignored_filters: IgnoredFilters,
    /// None for the context of the query itself.
    context: Option<Arc<ContextInner>>,
    mistake: Option<Mistake>,
}

impl<S: Entity, T: Entity> CollectionSelector<Outer<S>> for NavigationExpression<Outer<S>, Collection<T>> {
    type Element = T;

    fn into_join(self, JoinContext(context, outer): JoinContext<'_>) -> JoinSource {
        const {
            assert!(
                !S::IS_OWNED,
                "a query for an owned type doesn't have the key of its owner, which its own collections need"
            );
            assert!(T::TOTAL.properties > 0, "an owned type without properties can only be read with its owner");
        };
        let entity_types = context.model().entity_types();
        let Some(entity_type) = context.model().find_entity_type::<S>() else {
            // The entity is from a query of another context, which is an error
            // when the query runs. Until then, the other query doesn't matter.
            return JoinSource {
                query: Query::from_source(outer.source.clone()),
                keys: Vec::new(),
                includes: Vec::new(),
                ignored_filters: IgnoredFilters::None,
                context: None,
                mistake: Some(Mistake::OtherContext),
            };
        };
        let navigation = &entity_type.navigations[self.index()];
        let (local, remote) = sides(navigation);
        let keys = local.iter().zip(remote);
        JoinSource {
            query: Query::all(entity_types[navigation.target_entity_type()].clone()),
            keys: keys.map(|(l, r)| (ExpressionNode::Property(*l), ExpressionNode::Property(*r))).collect(),
            includes: Vec::new(),
            ignored_filters: IgnoredFilters::None,
            context: None,
            mistake: None,
        }
    }
}

impl<S, T: QueryResult, M> CollectionSelector<S> for Queryable<T, M> {
    type Element = T;

    fn into_join(self, _: JoinContext<'_>) -> JoinSource {
        JoinSource {
            query: self.query,
            keys: Vec::new(),
            includes: self.includes,
            ignored_filters: self.ignored_filters,
            context: Some(self.context),
            mistake: self.mistake,
        }
    }
}

impl<S, T: QueryResult, M> CollectionSelector<S> for &Queryable<T, M> {
    type Element = T;

    fn into_join(self, context: JoinContext<'_>) -> JoinSource {
        CollectionSelector::<S>::into_join(self.clone(), context)
    }
}

impl<S, T: Entity> CollectionSelector<S> for &DbSet<T> {
    type Element = T;

    fn into_join(self, context: JoinContext<'_>) -> JoinSource {
        CollectionSelector::<S>::into_join(self.as_queryable(), context)
    }
}

/// The number of columns of an element.
pub(super) fn width<T: QueryElement>() -> usize {
    let mut width = 0;
    T::expressions::<T>(&mut width);
    width
}

/// Joins. The queries must belong to the same context. As in SQL, null
/// matches nothing, not even null.
///
/// The order of the elements stays; an order of the inner query is ignored.
impl<T: QueryResult, M> Queryable<T, M> {
    fn join_with<P: Projection<Joined<T, I>>, I: QueryResult>(
        &self,
        kind: JoinKind,
        inner: JoinSource,
        result: P,
    ) -> Queryable<P::Element, M> {
        let offset = width::<T>();
        let mut query = self.clone();
        let is_other = inner.context.is_some_and(|c| !Arc::ptr_eq(&c, &self.context));
        let mistake = is_other.then_some(Mistake::OtherContext);
        query.mistake = mistake.or(query.mistake).or(inner.mistake);
        query.query.operators.push(QueryOperator::Join { kind, inner: Box::new(inner.query), keys: inner.keys });
        query.ignored_filters.extend(inner.ignored_filters);
        query.includes.extend(inner.includes.into_iter().map(|i| i.moved_by(offset)));
        query.project(result)
    }

    /// `Join(inner, b => b.BlogId, p => p.BlogId, (b, p) => ...)`: the pairs
    /// of elements with equal keys, as `INNER JOIN` in SQL. The last lambda
    /// says what to return for a pair, as in [`select`](Self::select).
    ///
    /// ```
    /// # use rustnet_entity_framework_core::*;
    /// # use rustnet_system::Result;
    /// # #[derive(Entity)]
    /// # struct Blog { blog_id: i32, url: String }
    /// # #[derive(Entity)]
    /// # struct Post { post_id: i32, title: String, blog_id: i32 }
    /// async fn titles(blogs: &DbSet<Blog>, posts: &DbSet<Post>) -> Result<()> {
    ///     let titles = blogs.join(posts, |b| b.blog_id, |p| p.blog_id, |b, p| (b.url, p.title));
    ///     for (url, title) in &titles.order_by(|(url, _)| url).to_list_async().await? {
    ///         println!("{url}: {title}");
    ///     }
    ///
    ///     // Entities can be returned too.
    ///     let pairs = blogs.join(posts, |b| b.blog_id, |p| p.blog_id, |b, p| (b, p));
    ///     for (blog, post) in &pairs.to_list_async().await? {
    ///         println!("{}: {}", blog.read().url, post.read().title);
    ///     }
    ///     Ok(())
    /// }
    /// ```
    ///
    /// Return tuples of keys to compare several values.
    pub fn join<I, IM, OK, IK, P>(
        &self,
        inner: &Queryable<I, IM>,
        outer_key: impl FnOnce(T::Expressions<T>) -> OK,
        inner_key: impl FnOnce(I::Expressions<I>) -> IK,
        result: impl FnOnce(T::Expressions<Joined<T, I>>, I::Expressions<Joined<T, I>>) -> P,
    ) -> Queryable<P::Element, M>
    where
        I: QueryResult,
        OK: JoinKey<T>,
        IK: JoinKey<I, Key = OK::Key>,
        P: Projection<Joined<T, I>>,
    {
        let source = inner.inner_source(key_nodes(outer_key(T::expressions(&mut 0))), inner_key);
        let mut offset = 0;
        let result = result(T::expressions(&mut offset), I::expressions(&mut offset));
        self.join_with::<_, I>(JoinKind::Inner, source, result)
    }

    /// This query as the inner one of a join.
    fn inner_source<K: JoinKey<T>>(
        &self,
        outer: Vec<ExpressionNode>,
        key: impl FnOnce(T::Expressions<T>) -> K,
    ) -> JoinSource {
        JoinSource {
            query: self.query.clone(),
            keys: outer.into_iter().zip(key_nodes(key(T::expressions(&mut 0)))).collect(),
            includes: self.includes.clone(),
            ignored_filters: self.ignored_filters.clone(),
            context: Some(self.context.clone()),
            mistake: self.mistake,
        }
    }

    /// `LeftJoin(inner, b => b.BlogId, p => p.BlogId, (b, p) => ...)`: like
    /// [`join`](Self::join), but an element that has no partner is there too,
    /// once and without one. The lambda gets the partner as an
    /// [`Optional`](super::Optional): use [`map`](OptionalExpressions::map) for its properties.
    ///
    /// ```
    /// # use rustnet_entity_framework_core::*;
    /// # #[derive(Entity)]
    /// # struct Blog { blog_id: i32, url: String }
    /// # #[derive(Entity)]
    /// # struct Post { post_id: i32, title: String, blog_id: i32 }
    /// # fn example(blogs: &DbSet<Blog>, posts: &DbSet<Post>) {
    /// let titles: Queryable<(String, Option<String>)> =
    ///     blogs.left_join(posts, |b| b.blog_id, |p| p.blog_id, |b, p| (b.url, p.map(|p| p.title)));
    ///
    /// // The blogs without posts.
    /// let empty: Queryable<Blog> = blogs
    ///     .left_join(posts, |b| b.blog_id, |p| p.blog_id, |b, p| (b, p))
    ///     .where_(|(_, p)| p.is_null())
    ///     .select(|(b, _)| b);
    /// # }
    /// ```
    pub fn left_join<I, IM, OK, IK, P>(
        &self,
        inner: &Queryable<I, IM>,
        outer_key: impl FnOnce(T::Expressions<T>) -> OK,
        inner_key: impl FnOnce(I::Expressions<I>) -> IK,
        result: impl FnOnce(T::Expressions<Joined<T, I>>, OptionalExpressions<Joined<T, I>, I>) -> P,
    ) -> Queryable<P::Element, M>
    where
        I: QueryResult,
        OK: JoinKey<T>,
        IK: JoinKey<I, Key = OK::Key>,
        P: Projection<Joined<T, I>>,
    {
        let mut source = inner.inner_source(key_nodes(outer_key(T::expressions(&mut 0))), inner_key);
        let marker = source.add_marker(width::<I>());
        let mut offset = 0;
        let outer = T::expressions(&mut offset);
        let result = result(outer, OptionalExpressions::new(Marker::NotNull(offset + marker), &mut offset));
        self.join_with::<_, I>(JoinKind::Left, source, result)
    }

    /// `RightJoin(inner, b => b.BlogId, p => p.BlogId, (b, p) => ...)`: like
    /// [`join`](Self::join), but an element of `inner` that has no partner is
    /// there too. It is the [`left_join`](Self::left_join) of `inner` with
    /// this query, so the order of `inner` stays, and not the one of this query.
    pub fn right_join<I, IM, OK, IK, P>(
        &self,
        inner: &Queryable<I, IM>,
        outer_key: impl FnOnce(T::Expressions<T>) -> OK,
        inner_key: impl FnOnce(I::Expressions<I>) -> IK,
        result: impl FnOnce(OptionalExpressions<Joined<I, T>, T>, I::Expressions<Joined<I, T>>) -> P,
    ) -> Queryable<P::Element, M>
    where
        I: QueryResult,
        OK: JoinKey<T>,
        IK: JoinKey<I, Key = OK::Key>,
        P: Projection<Joined<I, T>>,
    {
        let mut source = self.inner_source(key_nodes(inner_key(I::expressions(&mut 0))), outer_key);
        let marker = source.add_marker(width::<T>());
        let mut offset = 0;
        let outer = I::expressions(&mut offset);
        let result = result(OptionalExpressions::new(Marker::NotNull(offset + marker), &mut offset), outer);
        let outer: Queryable<I, M> = inner.with_types();
        // The token and the context are those of this query.
        let outer = outer.with_cancellation(&self.token);
        outer.join_with::<_, T>(JoinKind::Left, source, result)
    }

    /// `SelectMany(b => b.Posts)`: the elements of the collections of all
    /// elements. The lambda returns a [`Collection`] navigation, or a query,
    /// which is then repeated for every element. The query can't use the
    /// element; that is what [`join`](Self::join) is for.
    ///
    /// ```
    /// # use rustnet_entity_framework_core::*;
    /// # #[derive(Entity, Default)]
    /// # struct Blog { blog_id: i32, url: String, posts: Collection<Post> }
    /// # #[derive(Entity, Default)]
    /// # struct Post { post_id: i32, title: String, blog_id: i32 }
    /// # fn example(blogs: &DbSet<Blog>) {
    /// let posts: Queryable<Post> = blogs.where_(|b| b.url.contains("dotnet")).select_many(|b| b.posts);
    /// # }
    /// ```
    pub fn select_many<C: CollectionSelector<Outer<T>>>(
        &self,
        collection: impl FnOnce(T::Expressions<Outer<T>>) -> C,
    ) -> Queryable<C::Element, M>
    where
        <C::Element as QueryElement>::Expressions<Joined<T, C::Element>>:
            Projection<Joined<T, C::Element>, Element = C::Element>,
    {
        self.select_many_with(collection, |_, element| element)
    }

    /// `SelectMany(b => b.Posts, (b, p) => ...)`: like
    /// [`select_many`](Self::select_many), with a lambda that says what to
    /// return for a pair.
    pub fn select_many_with<C, P>(
        &self,
        collection: impl FnOnce(T::Expressions<Outer<T>>) -> C,
        result: impl FnOnce(
            T::Expressions<Joined<T, C::Element>>,
            <C::Element as QueryElement>::Expressions<Joined<T, C::Element>>,
        ) -> P,
    ) -> Queryable<P::Element, M>
    where
        C: CollectionSelector<Outer<T>>,
        P: Projection<Joined<T, C::Element>>,
    {
        let source = collection(T::expressions(&mut 0)).into_join(JoinContext(&self.context, &self.query));
        let kind = if source.keys.is_empty() { JoinKind::Cross } else { JoinKind::Inner };
        let mut offset = 0;
        let result = result(T::expressions(&mut offset), C::Element::expressions(&mut offset));
        self.join_with::<_, C::Element>(kind, source, result)
    }
}

impl JoinSource {
    /// A column that is only null for a row that a left join didn't find. Adds
    /// one after the `width` columns if there is none.
    fn add_marker(&mut self, width: usize) -> usize {
        // Looking at the columns is only safe for a query that can run.
        let columns = if self.mistake.is_some() || !self.query.is_simple() { Vec::new() } else { self.query.columns() };
        let is_marker = |column: &QueryColumn| {
            // A view can have nulls that the model doesn't know of.
            let is_stored = column.property.as_ref().is_some_and(|(entity_type, _)| !entity_type.is_view());
            is_stored && !column.is_nullable
        };
        columns.iter().position(is_marker).unwrap_or_else(|| {
            let mut nodes: Vec<_> = (0..width).map(ExpressionNode::Property).collect();
            nodes.push(ExpressionNode::Constant(DbValue::Boolean(true), DbType::Boolean));
            self.query.operators.push(QueryOperator::Select(nodes));
            width
        })
    }
}
