//! `DbSet`

use std::fmt;
use std::ops::Deref;
use std::sync::Arc;

use rustnet_collections::List;
use rustnet_system::{Exception, Result};
use rustnet_threading::CancellationToken;

use crate::change_tracking::EntityEntry;
use crate::change_tracking::state_manager::Key;
use crate::context::{ContextInner, DbContext};
use crate::entity::{Entity, IntoTracked, Tracked};
use crate::errors::check_has_key;
use crate::metadata::EntityType;
use crate::query::{Queryable, TrackAll, key_equals};
use crate::raw_sql::FormattableSql;
use crate::storage::{Query, QuerySource};
use crate::value::{DbType, DbValue, KeyValues, convert_key};

/// `DbSet<TEntity>`: the entities of one type in a context, usually a field
/// of the context.
///
/// It is also the [query](Queryable) for all of them, so it has the methods of
/// [`Queryable`]: `db.blogs.where_(|b| b.rating.gt(3)).to_list_async()`.
pub struct DbSet<T: Entity> {
    context: DbContext,
    entity_type: Arc<EntityType>,
    query: Queryable<T>,
}

impl<T: Entity> DbSet<T> {
    pub(crate) fn new(context: Arc<ContextInner>) -> Result<Self> {
        let entity_type = context.entity_type::<T>()?.clone();
        let query = Queryable::all(context.clone(), entity_type.clone());
        Ok(Self { context: DbContext { inner: context }, entity_type, query })
    }

    /// `EntityType`: the type and how it maps to its table.
    pub fn entity_type(&self) -> &Arc<EntityType> {
        &self.entity_type
    }

    /// `Add(entity)`; see [`DbContext::add`].
    pub fn add(&self, entity: impl IntoTracked<T>) -> Result<EntityEntry<T>> {
        self.context.add(entity.into_tracked())
    }

    /// `AddRange(entities)`. If one can't be added, the ones before it stay
    /// added.
    pub fn add_range(&self, entities: impl IntoIterator<Item = impl IntoTracked<T>>) -> Result<()> {
        entities.into_iter().try_for_each(|e| self.add(e).map(drop))
    }

    /// `Attach(entity)`; see [`DbContext::attach`].
    pub fn attach(&self, entity: impl IntoTracked<T>) -> Result<EntityEntry<T>> {
        self.context.attach(entity.into_tracked())
    }

    /// `AttachRange(entities)`
    pub fn attach_range(&self, entities: impl IntoIterator<Item = impl IntoTracked<T>>) -> Result<()> {
        entities.into_iter().try_for_each(|e| self.attach(e).map(drop))
    }

    /// `Update(entity)`; see [`DbContext::update`].
    pub fn update(&self, entity: impl IntoTracked<T>) -> Result<EntityEntry<T>> {
        self.context.update(entity.into_tracked())
    }

    /// `UpdateRange(entities)`
    pub fn update_range(&self, entities: impl IntoIterator<Item = impl IntoTracked<T>>) -> Result<()> {
        entities.into_iter().try_for_each(|e| self.update(e).map(drop))
    }

    /// `Remove(entity)`; see [`DbContext::remove`].
    pub fn remove(&self, entity: impl IntoTracked<T>) -> Result<EntityEntry<T>> {
        self.context.remove(entity.into_tracked())
    }

    /// `RemoveRange(entities)`
    pub fn remove_range(&self, entities: impl IntoIterator<Item = impl IntoTracked<T>>) -> Result<()> {
        entities.into_iter().try_for_each(|e| self.remove(e).map(drop))
    }

    /// `Entry(entity)`; see [`DbContext::entry`].
    pub fn entry(&self, entity: &Tracked<T>) -> Result<EntityEntry<T>> {
        self.context.entry(entity)
    }

    /// `Local`: the tracked entities that aren't deleted, including the ones
    /// that are only added.
    pub fn local(&self) -> Result<List<Tracked<T>>> {
        let state = self.context.inner.lock_detected()?;
        Ok(state
            .entries()
            .filter(|e| e.state != crate::EntityState::Deleted)
            .filter_map(|e| Tracked::from_cell(&e.entity))
            .collect())
    }

    /// `FindAsync(key)`: the entity with a primary key, or `None`. An entity
    /// that the context tracks already is returned without asking the
    /// database.
    ///
    /// Pass a tuple for a composite key: `find_async((order_id, line_number))`.
    pub async fn find_async(&self, key: impl KeyValues) -> Result<Option<Tracked<T>>> {
        let key = key.into_key_values();
        self.find(key, &CancellationToken::default()).await
    }

    /// `FindAsync(key, cancellationToken)`
    pub async fn find_async_with_token(
        &self,
        key: impl KeyValues,
        token: &CancellationToken,
    ) -> Result<Option<Tracked<T>>> {
        let key = key.into_key_values();
        self.find(key, token).await
    }

    pub(crate) async fn find(&self, key: Vec<DbValue>, token: &CancellationToken) -> Result<Option<Tracked<T>>> {
        check_has_key(&self.entity_type)?;
        // A key with a null, or a number that its type can't hold, matches no row.
        let Some(key) = self.convert_key(key)? else { return Ok(None) };
        let lookup = Key::new(key.clone());
        let tracked = self
            .context
            .inner
            .state
            .lock()
            .find_by_key(&self.entity_type, lookup)
            .and_then(|e| Tracked::from_cell(&e.entity));
        if tracked.is_some() {
            return Ok(tracked);
        }
        let mut filters = self.query.filters();
        let query = match filters.condition(&self.entity_type)? {
            Some(_) => {
                let mut query = Query::all(self.entity_type.clone());
                query.filter(key_equals(&self.entity_type, &self.entity_type.key, &key));
                query
            }
            None => Query::by_key(self.entity_type.clone(), key),
        };
        let entities = self.context.inner.read::<T, TrackAll>(&query, &[], filters, token).await?;
        Ok(entities.into_iter().next())
    }

    /// For providers: the query of `FromSql`.
    #[doc(hidden)]
    pub fn __from_sql(&self, sql: FormattableSql) -> Queryable<T> {
        Queryable::from_source(self.context.inner.clone(), QuerySource::EntitySql(self.entity_type.clone(), sql))
    }

    fn convert_key(&self, key: Vec<DbValue>) -> Result<Option<Vec<DbValue>>> {
        let entity = self.entity_type.name();
        let properties = self.entity_type.key_properties();
        if properties.len() != key.len() {
            return Err(Exception::argument(
                "key",
                if properties.len() == 1 {
                    format!(
                        "Entity type '{entity}' is defined with a single key property, but {} values were passed to the \
                         'find_async' method.",
                        key.len()
                    )
                } else {
                    format!(
                        "Entity type '{entity}' is defined with a {}-part composite key, but {} values were passed to \
                         the 'find_async' method.",
                        properties.len(),
                        key.len()
                    )
                },
            ));
        }
        let mut converted = Vec::with_capacity(key.len());
        let mut exists = true;
        for (index, (property, value)) in properties.zip(key).enumerate() {
            if value.is_null() {
                exists = false;
                continue;
            }
            match convert_key(value, property.model_type) {
                Ok(value) => converted.push(value),
                Err(value) if value.as_integer().is_some() && property.model_type.is_integer() => exists = false,
                Err(value) => {
                    return Err(Exception::argument(
                        "key",
                        format!(
                            "The key value at position {index} of the call to 'DbSet<{entity}>.find_async' was of type \
                             '{}', which does not match the property type of '{}'.",
                            value.db_type().map_or("null", DbType::type_name),
                            property.type_name()
                        ),
                    ));
                }
            }
        }
        Ok(exists.then_some(converted))
    }
}

impl<T: Entity> Deref for DbSet<T> {
    type Target = Queryable<T>;

    fn deref(&self) -> &Queryable<T> {
        &self.query
    }
}

impl<T: Entity> Clone for DbSet<T> {
    fn clone(&self) -> Self {
        Self { context: self.context.clone(), entity_type: self.entity_type.clone(), query: self.query.clone() }
    }
}

impl<T: Entity> fmt::Debug for DbSet<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "DbSet<{}>", self.entity_type.name())
    }
}
