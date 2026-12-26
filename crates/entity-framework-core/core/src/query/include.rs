//! `Include` and `ThenInclude`: reading related entities with a query.

use std::fmt;
use std::marker::PhantomData;
use std::ops::Deref;
use std::sync::Arc;

use hashbrown::{HashMap, HashSet};
use rustnet_system::{Exception, Result};
use rustnet_threading::CancellationToken;

use super::filters::QueryFilters;
use super::join::width;
use super::node::{BinaryOperator, ExpressionNode, NodeRef};
use super::queryable::Queryable;
use crate::change_tracking::state_manager::{Key, TypedRow};
use crate::context::ContextInner;
use crate::entity::{Entity, EntityCell, Tracked, address_of};
use crate::errors::short_name;
use crate::metadata::{EntityType, Navigation};
use crate::navigation::{AnyTracked, NavigationExpression, NavigationField};
use crate::storage::Query;
use crate::value::DbValue;

/// `IIncludableQueryable<T, P>`: a query after
/// [`include`](Queryable::include), which has [`then_include`](Self::then_include)
/// and everything that a [`Queryable`] has.
#[must_use = "a query does nothing until one of its `_async` methods is called"]
pub struct IncludableQueryable<T, M, P> {
    query: Queryable<T, M>,
    /// The navigations from the entities of the query to `P`.
    path: Vec<usize>,
    _target: PhantomData<fn() -> P>,
}

impl<T: Entity, M> Queryable<T, M> {
    /// `Include(b => b.Posts)`: also reads the entities of a navigation.
    ///
    /// ```
    /// # use rustnet_entity_framework_core::*;
    /// # use rustnet_system::Result;
    /// # #[derive(Entity, Default)]
    /// # struct Blog { blog_id: i32, url: String, owner_id: Option<i32>, owner: Reference<Person>, posts: Collection<Post> }
    /// # #[derive(Entity, Default)]
    /// # struct Post { post_id: i32, title: String, blog_id: i32, author_id: Option<i32>, author: Reference<Person> }
    /// # #[derive(Entity, Default)]
    /// # struct Person { person_id: i32, name: String }
    /// async fn print(blogs: &Queryable<Blog>) -> Result<()> {
    ///     let blogs = blogs.include(|b| b.owner).include(|b| b.posts).then_include(|p| p.author);
    ///     for blog in &blogs.to_list_async().await? {
    ///         for post in &blog.read().posts {
    ///             println!("{}", post.read().title);
    ///         }
    ///     }
    ///     Ok(())
    /// }
    /// ```
    ///
    /// Each navigation is read with a query of its own, as with `AsSplitQuery()`
    /// in .NET. If others can write to the database at the same time and the
    /// results must fit together, use a
    /// [transaction](crate::DatabaseFacade::begin_transaction_async).
    ///
    /// Without tracking, the entities that are included don't refer back: the
    /// posts have no blog, unless that is included too.
    pub fn include<N: NavigationField>(
        &self,
        navigation: impl FnOnce(T::Properties) -> NavigationExpression<T, N>,
    ) -> IncludableQueryable<T, M, N::Target> {
        IncludableQueryable::new(self, vec![navigation(T::properties()).index()])
    }
}

impl<T: Entity, M, P> IncludableQueryable<T, M, P> {
    fn new(query: &Queryable<T, M>, path: Vec<usize>) -> Self {
        let mut query = query.clone();
        Include::add(IncludeRoot::entity(&mut query.includes, width::<T>()), &path);
        Self { query, path, _target: PhantomData }
    }
}

impl<T: Entity, M, P: Entity> IncludableQueryable<T, M, P> {
    /// `ThenInclude(p => p.Author)`: also reads the entities of a navigation of
    /// the included ones.
    pub fn then_include<N: NavigationField>(
        &self,
        navigation: impl FnOnce(P::Properties) -> NavigationExpression<P, N>,
    ) -> IncludableQueryable<T, M, N::Target> {
        let mut path = self.path.clone();
        path.push(navigation(P::properties()).index());
        IncludableQueryable::new(&self.query, path)
    }
}

impl<T, M, P> Deref for IncludableQueryable<T, M, P> {
    type Target = Queryable<T, M>;

    fn deref(&self) -> &Queryable<T, M> {
        &self.query
    }
}

impl<T, M, P> From<IncludableQueryable<T, M, P>> for Queryable<T, M> {
    fn from(query: IncludableQueryable<T, M, P>) -> Self {
        query.query
    }
}

impl<T, M, P> Clone for IncludableQueryable<T, M, P> {
    fn clone(&self) -> Self {
        Self { query: self.query.clone(), path: self.path.clone(), _target: PhantomData }
    }
}

impl<T, M, P> fmt::Debug for IncludableQueryable<T, M, P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.query.fmt(f)
    }
}

/// `IncludeTreeNode`: a navigation to read, and those of its entities.
#[derive(Debug, Clone)]
pub(crate) struct Include {
    pub(super) navigation: usize,
    pub(super) children: Vec<Include>,
}

impl Include {
    fn add(mut includes: &mut Vec<Self>, path: &[usize]) {
        for navigation in path {
            let position = includes.iter().position(|i| i.navigation == *navigation).unwrap_or_else(|| {
                includes.push(Self { navigation: *navigation, children: Vec::new() });
                includes.len() - 1
            });
            includes = &mut includes[position].children;
        }
    }
}

/// The navigations to read of an entity, which can be a part of the element.
#[derive(Debug, Clone)]
pub(crate) struct IncludeRoot {
    /// The first column of the entity.
    pub(crate) offset: usize,
    /// The number of its columns.
    width: usize,
    pub(crate) includes: Vec<Include>,
}

impl IncludeRoot {
    /// The navigations of a query for entities.
    fn entity(roots: &mut Vec<Self>, width: usize) -> &mut Vec<Include> {
        if roots.is_empty() {
            roots.push(Self { offset: 0, width, includes: Vec::new() });
        }
        &mut roots[0].includes
    }

    pub(super) fn moved_by(self, columns: usize) -> Self {
        Self { offset: self.offset + columns, ..self }
    }

    /// What is left of `roots` after a `select`: the entities that are still
    /// there.
    pub(super) fn project(roots: &[Self], nodes: &[ExpressionNode]) -> Vec<Self> {
        let mut projected = Vec::new();
        for root in roots {
            for (offset, columns) in nodes.windows(root.width).enumerate() {
                let is_column = |(index, node): (usize, &ExpressionNode)| matches!(node, ExpressionNode::Property(p) if *p == root.offset + index);
                if columns.iter().enumerate().all(is_column) {
                    projected.push(Self { offset, ..root.clone() });
                }
            }
        }
        projected
    }
}

/// The rows of a query, or those that belong to a navigation of them.
pub(crate) struct RowSet {
    entity_type: Arc<EntityType>,
    rows: Vec<Vec<DbValue>>,
    /// Whether the rows have no shadow properties, because the query is for an
    /// owned type and not for its owner.
    is_partial: bool,
    /// The positions of their types in the hierarchy, if the entity type has
    /// one.
    ordinals: Vec<usize>,
    /// The position of the rows that these belong to, and how.
    parent: Option<(usize, Navigation)>,
}

impl RowSet {
    /// The rows of entities, as the database returned them.
    pub(super) fn new(entity_type: &Arc<EntityType>, rows: Vec<Vec<DbValue>>) -> Result<Self> {
        let mut set = Self { rows, is_partial: false, ..Self::empty(entity_type, 0) };
        for row in &mut set.rows {
            let ordinal = entity_type.normalize_row(row)?;
            if entity_type.hierarchy.is_some() {
                set.ordinals.push(ordinal);
            }
        }
        Ok(set)
    }

    pub(super) fn empty(entity_type: &Arc<EntityType>, capacity: usize) -> Self {
        let rows = Vec::with_capacity(capacity);
        let is_partial = entity_type.is_owned();
        Self { entity_type: entity_type.clone(), rows, is_partial, ordinals: Vec::new(), parent: None }
    }

    /// Adds a row with the next values.
    pub(super) fn push(&mut self, values: &mut std::vec::IntoIter<DbValue>) -> Result<()> {
        let mut row: Vec<_> = values.by_ref().take(self.width()).collect();
        let ordinal = self.entity_type.normalize_row(&mut row)?;
        if self.entity_type.hierarchy.is_some() {
            self.ordinals.push(ordinal);
        }
        self.rows.push(row);
        Ok(())
    }

    /// The rows, each with the position of its type in the hierarchy.
    fn rows(&self) -> impl Iterator<Item = (&Vec<DbValue>, usize)> {
        self.rows.iter().zip(self.ordinals.iter().copied().chain(std::iter::repeat(0)))
    }

    pub(super) fn width(&self) -> usize {
        if self.is_partial { self.entity_type.declared_count } else { self.entity_type.properties().len() }
    }

    /// Marks the rows of a query for owned entities.
    pub(super) fn without_owner(mut self) -> Self {
        self.is_partial = self.entity_type.is_owned();
        self
    }

    /// Whether the entities are owned ones without their owners.
    pub(super) fn is_partial(&self) -> bool {
        self.is_partial
    }

    /// Whether entities belong to the rows that are read with them.
    pub(crate) fn has_owned(&self) -> bool {
        self.entity_type.has_owned
    }

    pub(super) fn is_keyless(&self) -> bool {
        self.entity_type.is_keyless()
    }
}

/// How many keys one query asks for. More of them make the text of the SQL and
/// the plan too large.
const KEYS_PER_QUERY: usize = 1000;
const COMPOSITE_KEYS_PER_QUERY: usize = 100;

/// Reads the entities of navigations. `sets` has the rows that they belong to,
/// and gets a set for each navigation; rows come after those that they belong
/// to. Owned entities are always read; they have no filters.
///
/// The caller has begun the operation.
pub(crate) async fn load(
    context: &ContextInner,
    token: &CancellationToken,
    sets: &mut Vec<RowSet>,
    includes: &[Include],
    mut filters: Option<&mut QueryFilters<'_>>,
) -> Result<()> {
    let mut waiting = vec![(0, includes)];
    while let Some((parent, includes)) = waiting.pop() {
        let entity_type = sets[parent].entity_type.clone();
        let is_included = |navigation: usize| includes.iter().any(|i| i.navigation == navigation);
        let owned = entity_type.owned_navigations().filter(|n| !is_included(n.index)).map(|n| (n, &[][..]));
        let included = includes.iter().map(|i| (&entity_type.navigations[i.navigation], &i.children[..]));
        for (navigation, children) in included.chain(owned) {
            let target = context.model().entity_types()[navigation.target_entity_type()].clone();
            let (local, remote) = sides(navigation);
            // The rows can be those of another entity type of the same struct,
            // whose navigation can have another table or foreign key.
            let is_other = |other: &Arc<EntityType>| {
                other.type_id == entity_type.type_id
                    && other.navigations.iter().find(|n| n.index == navigation.index).is_none_or(|n| {
                        n.target_entity_type() != navigation.target_entity_type() || sides(n) != (local, remote)
                    })
            };
            if sets[parent].is_partial
                && (local.iter().any(|p| entity_type.is_shadow(*p))
                    || context.model().entity_types().iter().any(is_other))
            {
                return Err(Exception::not_supported(format!(
                    "The entities of the navigation '{}.{}' cannot be read, because the query is for the owned type \
                     '{0}' and not for its owner. Query for the owner, or select only the values that you need.",
                    entity_type.name(),
                    navigation.name()
                )));
            }
            // Entities of other types in the hierarchy don't have it.
            let owners = sets[parent].rows().filter(|(_, ordinal)| navigation.owners().contains(ordinal));
            let all: Vec<Key> = owners.filter_map(|(row, _)| key_of(row, local)).collect();
            let mut known = HashSet::with_capacity(all.len());
            let keys: Vec<&Key> = all.iter().filter(|key| known.insert(*key)).collect();
            let size = if remote.len() == 1 { KEYS_PER_QUERY } else { COMPOSITE_KEYS_PER_QUERY };
            let mut related = Vec::new();
            let filter = match &mut filters {
                Some(filters) => filters.condition(&target)?,
                None => None,
            };
            for keys in keys.chunks(size) {
                let mut query = related_query(&target, navigation, keys);
                if let Some(filter) = &filter {
                    query.filter_source(filter.clone());
                }
                related.extend(context.execute_query(&query, token).await?);
            }
            sort_owned(&mut related, &target, navigation);
            sets.push(RowSet { parent: Some((parent, navigation.clone())), ..RowSet::new(&target, related)? });
            waiting.push((sets.len() - 1, children));
        }
    }
    Ok(())
}

/// The properties that a navigation compares: those of its own type, and those
/// of its target.
pub(crate) fn sides(navigation: &Navigation) -> (&[usize], &[usize]) {
    let foreign_key = &navigation.foreign_key;
    if navigation.is_on_dependent {
        (&foreign_key.properties, &foreign_key.principal_properties)
    } else {
        (&foreign_key.principal_properties, &foreign_key.properties)
    }
}

fn key_of(row: &[DbValue], properties: &[usize]) -> Option<Key> {
    let values: Vec<_> = properties.iter().map(|p| row[*p].clone()).collect();
    values.iter().all(|v| !v.is_null()).then(|| Key::new(values))
}

/// The condition that properties have one of the keys.
pub(crate) fn has_key(entity_type: &EntityType, properties: &[usize], keys: &[&Key]) -> ExpressionNode {
    if let [property] = properties {
        let values = keys.iter().flat_map(|key| key.values().iter().cloned()).collect();
        return ExpressionNode::In(NodeRef::new(ExpressionNode::Property(*property)), values);
    }
    let conditions = keys.iter().map(|key| key_equals(entity_type, properties, key.values()));
    conditions
        .reduce(|a, b| ExpressionNode::binary(BinaryOperator::OrElse, a, b))
        .unwrap_or_else(|| has_key(entity_type, &properties[..1], &[]))
}

/// The condition that properties have these values.
pub(crate) fn key_equals(entity_type: &EntityType, properties: &[usize], values: &[DbValue]) -> ExpressionNode {
    let parts = properties.iter().zip(values).map(|(property, value)| {
        let value = ExpressionNode::Constant(value.clone(), entity_type.properties[*property].model_type);
        ExpressionNode::binary(BinaryOperator::Equal, ExpressionNode::Property(*property), value)
    });
    let all = parts.reduce(|a, b| ExpressionNode::binary(BinaryOperator::AndAlso, a, b));
    all.expect("keys have properties")
}

/// Reads the entities of an ownership whose owner has this key, and tracks them.
/// Their owner is tracked already.
///
/// The caller has begun the operation.
pub(crate) async fn load_owned<T: Entity>(
    context: &ContextInner,
    token: &CancellationToken,
    navigation: &Navigation,
    key: &Key,
) -> Result<()> {
    let target = &context.model().entity_types()[navigation.target_entity_type()];
    let query = related_query(target, navigation, &[key]);
    let mut rows = context.execute_query(&query, token).await?;
    sort_owned(&mut rows, target, navigation);
    let mut sets = vec![RowSet::new(target, rows)?];
    load(context, token, &mut sets, &[], None).await?;
    track::<T>(context, sets)?;
    Ok(())
}

/// The query for the entities of a navigation of the entities with these keys.
fn related_query(target: &Arc<EntityType>, navigation: &Navigation, keys: &[&Key]) -> Query {
    let mut query = Query::all(target.clone());
    query.filter(has_key(target, sides(navigation).1, keys));
    query
}

/// Puts the elements of owned collections in the order of their keys, which is
/// usually that of adding. Not every database can sort by every type.
fn sort_owned(rows: &mut [Vec<DbValue>], target: &EntityType, navigation: &Navigation) {
    if !navigation.is_owned() || !navigation.is_collection {
        return;
    }
    // Those of one owner only differ in the rest of the key.
    let is_own = |property: &usize| !navigation.foreign_key.properties.contains(property);
    let key: Vec<usize> = target.key.iter().copied().filter(is_own).collect();
    rows.sort_by(|a, b| {
        let different = key.iter().map(|p| a[*p].compare_to(&b[*p])).find(|o| o.is_ne());
        different.unwrap_or(std::cmp::Ordering::Equal)
    });
}

/// The rows of the entities that belong to these rows of owners, and of those
/// that belong to them.
///
/// The caller has begun the operation.
pub(crate) async fn read_parts(
    context: &ContextInner,
    token: &CancellationToken,
    owners: Vec<TypedRow>,
) -> Result<Vec<TypedRow>> {
    let mut by_type: Vec<(Arc<EntityType>, Vec<Vec<DbValue>>)> = Vec::new();
    for (entity_type, row) in owners {
        match by_type.iter_mut().find(|(other, _)| Arc::ptr_eq(other, &entity_type)) {
            Some((_, rows)) => rows.push(row),
            None => by_type.push((entity_type, vec![row])),
        }
    }
    let mut parts = Vec::new();
    for (entity_type, rows) in by_type {
        let mut sets = vec![RowSet { is_partial: false, ..RowSet::new(&entity_type, rows)? }];
        load(context, token, &mut sets, &[], None).await?;
        for RowSet { entity_type, rows, .. } in sets.into_iter().skip(1).filter(|s| !s.entity_type.is_view()) {
            parts.extend(rows.into_iter().map(|row| (entity_type.clone(), row)));
        }
    }
    Ok(parts)
}

/// The entities of rows, tracked by the context. They refer to each other.
pub(crate) fn track<T: Entity>(context: &ContextInner, sets: Vec<RowSet>) -> Result<Vec<Tracked<T>>> {
    let parents: Vec<_> = sets.iter().map(|s| s.parent.clone()).collect();
    let mut entities = Vec::with_capacity(sets[0].rows.len());
    // The entities whose navigations were read, and the key that they had.
    let mut loaded = vec![Vec::new(); sets.len()];
    let mut ids = Vec::new();
    let mut state = context.state.lock();
    let track = || -> Result<()> {
        for (position, RowSet { entity_type, rows, ordinals, .. }) in sets.into_iter().enumerate() {
            let children: Vec<_> = parents
                .iter()
                .enumerate()
                .filter_map(|(child, parent)| {
                    parent.as_ref().filter(|(parent, _)| *parent == position).map(|(_, navigation)| (child, navigation))
                })
                .collect();
            let hierarchy = entity_type.hierarchy.as_ref();
            for (row, ordinal) in rows.into_iter().zip(ordinals.into_iter().chain(std::iter::repeat(0))) {
                let entity_type = match hierarchy {
                    Some(hierarchy) => &context.model().entity_types()[hierarchy.types[ordinal].position],
                    None => &entity_type,
                };
                let keys: Vec<_> = children
                    .iter()
                    .filter(|(_, navigation)| navigation.owners().contains(&ordinal))
                    .map(|(child, navigation)| {
                        let key = navigation.is_on_dependent.then(|| key_of(&row, &navigation.foreign_key.properties));
                        (*child, key.flatten())
                    })
                    .collect();
                let cell = state.track_row(entity_type, row, &mut ids, |values| Ok((entity_type.create)(values)?.0))?;
                for (child, key) in keys {
                    loaded[child].push((address_of(&cell), key));
                }
                if position == 0 {
                    entities.push(Tracked::from_cell(&cell).ok_or_else(|| other_type::<T>(&*cell))?);
                }
            }
        }
        Ok(())
    };
    let tracked = track();
    // Also those that were tracked before an error.
    state.link_rows(&ids);
    tracked?;
    for ((_, navigation), loaded) in parents.iter().zip(loaded).filter_map(|(p, loaded)| Some((p.as_ref()?, loaded))) {
        for (address, key) in loaded {
            let Some(entry) = state.find_mut(address) else { continue };
            // The application can have changed the foreign key.
            if !navigation.is_on_dependent || entry.links.foreign_key(&navigation.foreign_key) == key.as_ref() {
                entry.links.set_loaded(navigation.index, true);
            }
        }
    }
    Ok(entities)
}

fn other_type<T>(tracked: &dyn EntityCell) -> Exception {
    Exception::invalid_operation(format!(
        "The query has read a row of the entity type '{}', but the context already tracks an instance of the entity \
         type '{}' with the same key.",
        short_name(std::any::type_name::<T>()),
        tracked.entity_type_name()
    ))
}

/// The entities of rows without a key, which nobody tracks. They are of the type
/// that the row says.
pub(crate) fn create_keyless<T: Entity>(sets: Vec<RowSet>) -> Result<Vec<Tracked<T>>> {
    let set = &sets[0];
    let Some(hierarchy) = &set.entity_type.hierarchy else {
        return Ok(create(sets)?.into_iter().map(Tracked::new).collect());
    };
    let entities = set.rows().map(|(row, ordinal)| {
        let entity = (hierarchy.types[ordinal].create)(row)?.0;
        Ok(Tracked::from_cell(&entity).expect("the row is of a type that derives from this one"))
    });
    entities.collect()
}

/// The entities of rows, which the context doesn't track.
pub(crate) fn create<T: Entity>(sets: Vec<RowSet>) -> Result<Vec<T>> {
    /// The entities of a navigation, by the key of those that they belong to.
    type Related = (Navigation, HashMap<Key, Vec<AnyTracked>>);
    let mut related: Vec<Vec<Related>> = sets.iter().map(|_| Vec::new()).collect();
    let mut entities = Vec::new();
    // From the last navigations to the entities of the query.
    for (position, mut set) in sets.into_iter().enumerate().rev() {
        let navigations = std::mem::take(&mut related[position]);
        let targets = |row: &[DbValue], ordinal: usize, (navigation, related): &Related| {
            if !navigation.owners().contains(&ordinal) {
                return Vec::new();
            }
            let key = key_of(row, sides(navigation).0);
            key.and_then(|key| related.get(&key)).cloned().unwrap_or_default()
        };
        let Some((parent, navigation)) = set.parent.take() else {
            entities.reserve(set.rows.len());
            for (row, ordinal) in set.rows() {
                let mut entity = T::from_values(row)?;
                for related in &navigations {
                    entity.navigation_mut(related.0.index).set_entities(targets(row, ordinal, related));
                }
                entities.push(entity);
            }
            continue;
        };
        let mut by_key: HashMap<Key, Vec<AnyTracked>> = HashMap::new();
        for (row, ordinal) in set.rows() {
            let create = set.entity_type.hierarchy.as_ref().map_or(set.entity_type.create, |h| h.types[ordinal].create);
            let entity = create(row)?;
            for related in &navigations {
                entity.0.set_navigation(related.0.index, targets(row, ordinal, related))?;
            }
            if let Some(key) = key_of(row, sides(&navigation).1) {
                by_key.entry(key).or_default().push(entity);
            }
        }
        related[parent].push((navigation, by_key));
    }
    Ok(entities)
}
