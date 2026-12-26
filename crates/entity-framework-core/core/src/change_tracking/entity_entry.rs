//! `EntityEntry`: the tracking information of one entity.

use std::fmt;
use std::marker::PhantomData;
use std::ops::Range;
use std::sync::Arc;

use rustnet_system::{Exception, Result};
use rustnet_threading::CancellationToken;

use crate::change_tracking::state_manager::CurrentValues;
use crate::change_tracking::{EntityState, PropertyValues};
use crate::complex_type::{ComplexField, ComplexType};
use crate::context::ContextInner;
use crate::entity::{Entity, EntityCell, Tracked, address_of};
use crate::errors::{check_has_key, key_read_only};
use crate::metadata::{EntityType, Property};
use crate::query::{ComplexPropertyExpression, MemberExpression};
use crate::storage::Query;
use crate::value::{DbValue, PropertyValue};

/// `EntityEntry<TEntity>`: an entity and what the context knows about it.
/// Returned by `context.entry(&entity)` and by `add`, `attach`, `update` and
/// `remove`.
pub struct EntityEntry<T> {
    pub(crate) context: Arc<ContextInner>,
    pub(crate) entity_type: Arc<EntityType>,
    pub(crate) entity: Tracked<T>,
}

impl<T: Entity> EntityEntry<T> {
    /// `Entity`: the entity.
    pub fn entity(&self) -> Tracked<T> {
        self.entity.clone()
    }

    /// `Metadata`: the type of the entity.
    pub fn metadata(&self) -> &Arc<EntityType> {
        &self.entity_type
    }

    /// `State`
    pub fn state(&self) -> EntityState {
        self.context.state.lock().state_of(self.entity.address())
    }

    /// `State = state`. Setting `Modified` marks every property as changed.
    /// Setting a modified entity to `Unchanged` puts the original values back.
    pub fn set_state(&self, state: EntityState) -> Result<()> {
        let mut manager = self.context.state.lock();
        manager.set_state(self.entity.as_cell(), &self.entity_type, state, CurrentValues::Reject)
    }

    /// `DetectChanges()`: compares this entity with its original values.
    pub fn detect_changes(&self) -> Result<()> {
        self.context.state.lock().detect_changes_of(self.entity.address())
    }

    /// `Property(b => b.Url)`: the tracking information of one property.
    pub fn property<P: PropertyValue>(
        &self,
        property: impl FnOnce(T::Properties) -> MemberExpression<T, P>,
    ) -> PropertyEntry<'_, T, P> {
        PropertyEntry { entry: self, index: property(T::properties()).index(), _property: PhantomData }
    }

    /// `ComplexProperty(o => o.Address)`: the tracking information of a
    /// [complex property](trait@crate::ComplexType). For one of its properties, use
    /// [`property(|o| o.address.city)`](Self::property).
    pub fn complex_property<F: ComplexPropertyExpression<T>>(
        &self,
        property: impl FnOnce(T::Properties) -> F,
    ) -> ComplexPropertyEntry<'_, T, F::Value> {
        ComplexPropertyEntry { entry: self, first: property(T::properties()).first_column(), _property: PhantomData }
    }

    fn set_property_modified(&self, index: usize, modified: bool) -> Result<()> {
        let context = &self.context;
        let address = self.entity.address();
        let property = &self.entity_type.properties[index];
        let mut state = context.state.lock();
        if modified && property.is_key {
            return Err(key_read_only(&self.entity_type, property));
        }
        if modified && state.state_of(address) == EntityState::Detached {
            state.attach(self.entity.as_cell(), &self.entity_type, EntityState::Unchanged)?;
        }
        state.detect_changes_of(address)?;
        let Some(entry) = state.find_mut(address) else { return Ok(()) };
        if !matches!(entry.state, EntityState::Unchanged | EntityState::Modified) {
            return Ok(());
        }
        if modified {
            if !entry.entity_type.updatable.contains(index) {
                return Ok(());
            }
            entry.modified.insert(index);
            entry.state = EntityState::Modified;
        } else {
            // One value of a complex property isn't enough if that was null, or is.
            let mut restored = vec![index];
            for marker in &property.null_markers {
                if entry.value(*marker)?.is_null() != entry.original[*marker].is_null() {
                    let properties = entry.entity_type.properties.iter();
                    restored = properties.filter(|p| p.null_markers.contains(marker)).map(|p| p.index).collect();
                    break;
                }
            }
            let original: Vec<_> = restored.iter().map(|i| (*i, entry.original[*i].clone())).collect();
            entry.set_values(original.iter().map(|(i, v)| (*i, v)))?;
            restored.iter().for_each(|i| entry.modified.remove(*i));
            entry.temporary.retain(|(i, _)| !restored.contains(i));
            if entry.modified.is_empty() {
                entry.state = EntityState::Unchanged;
            }
            if property.is_foreign_key {
                state.restored(address)?;
            }
        }
        Ok(())
    }

    /// `CurrentValues`
    pub fn current_values(&self) -> Result<PropertyValues<T>> {
        let state = self.context.state.lock();
        let values = match state.find(self.entity.address()) {
            Some(entry) => entry.current_values()?,
            None => self.entity_type.values_of(&*self.entity.as_cell())?,
        };
        Ok(PropertyValues::new(self.entity_type.clone(), values))
    }

    /// `CurrentValues.SetValues(values)`: copies the values to the entity.
    pub fn set_current_values(&self, values: &PropertyValues<T>) -> Result<()> {
        // The entity has no place for them. Other values can be there because a row
        // had them, and mean nothing.
        let is_lost = |p: &&Property| {
            values.changed.contains(p.index) && p.is_in_null(&values.values) && !values.values[p.index].is_null()
        };
        if let Some(property) = self.entity_type.properties.iter().find(is_lost) {
            return Err(null_complex_property(&self.entity_type, property));
        }
        let mut state = self.context.state.lock();
        let is_tracked = state.find(self.entity.address()).is_some();
        let count = if is_tracked { self.common_values(values) } else { self.entity_type.declared_count };
        state.set_current_values(
            &self.entity.as_cell(),
            &values.values.iter().enumerate().take(count).collect::<Vec<_>>(),
        )
    }

    /// `OriginalValues`: the values the entity had when it was read. Those of
    /// an entity that isn't tracked are the current ones.
    pub fn original_values(&self) -> Result<PropertyValues<T>> {
        let original = self.context.state.lock().find(self.entity.address()).map(|e| e.original.clone());
        match original {
            Some(values) => Ok(PropertyValues::new(self.entity_type.clone(), values)),
            None => self.current_values(),
        }
    }

    /// `OriginalValues.SetValues(values)`: what the row is assumed to have.
    /// Pass the [database values](Self::get_database_values_async) to save an
    /// entity in spite of a concurrency conflict.
    ///
    /// The properties that differ from the new values are marked as modified.
    pub fn set_original_values(&self, values: &PropertyValues<T>) -> Result<()> {
        let count = self.common_values(values);
        let mut state = self.context.state.lock();
        state.check_original_key(self.entity.address(), values.values.iter().enumerate().take(count))?;
        if let Some(entry) = state.find_mut(self.entity.address()) {
            for index in entry.entity_type.members.iter().filter(|index| *index < count) {
                entry.original[index].clone_from(&values.values[index]);
            }
        }
        state.detect_changes_of(self.entity.address())
    }

    /// How many of the values belong to this entity's type. The parts of different
    /// owners have only the properties in common that their struct declares.
    fn common_values(&self, values: &PropertyValues<T>) -> usize {
        let is_same = self.entity_type.root == values.entity_type.root;
        if is_same { values.values.len() } else { self.entity_type.declared_count }
    }

    /// `GetDatabaseValuesAsync()`: the values that the database has now, or
    /// `None` if the row is gone.
    pub async fn get_database_values_async(&self) -> Result<Option<PropertyValues<T>>> {
        self.get_database_values_async_with_token(&CancellationToken::default()).await
    }

    /// `GetDatabaseValuesAsync(cancellationToken)`
    pub async fn get_database_values_async_with_token(
        &self,
        token: &CancellationToken,
    ) -> Result<Option<PropertyValues<T>>> {
        check_has_key(&self.entity_type)?;
        let key = self.entity_type.key_values(&self.original_values()?.values);
        let query = Query::by_key(self.entity_type.clone(), key);
        let Some(mut values) = self.context.query(&query, token).await?.pop() else { return Ok(None) };
        self.entity_type.normalize_row(&mut values)?;
        Ok(Some(PropertyValues::new(self.entity_type.clone(), values)))
    }

    /// `ReloadAsync()`: reads the entity again, which discards its changes.
    /// If the row is gone, the entity becomes `Detached`.
    pub async fn reload_async(&self) -> Result<()> {
        self.reload_async_with_token(&CancellationToken::default()).await
    }

    /// `ReloadAsync(cancellationToken)`
    pub async fn reload_async_with_token(&self, token: &CancellationToken) -> Result<()> {
        let values = self.get_database_values_async_with_token(token).await?;
        let mut state = self.context.state.lock();
        let address = self.entity.address();
        state.check_not_saving(address)?;
        let Some(values) = values else {
            return if state.state_of(address) == EntityState::Added { Ok(()) } else { state.detach(address) };
        };
        match state.find_mut(address) {
            Some(entry) => entry.set_values(values.values.iter().enumerate())?,
            None => {
                let values = values.values.iter().enumerate().take(self.entity_type.declared_count);
                self.entity.as_cell().set_values(&mut values.into_iter())?;
            }
        }
        state.discard_reference_changes(&self.entity.as_cell(), &self.entity_type)?;
        if let Some(entry) = state.find_mut(address) {
            // Foreign keys to entities that aren't stored yet.
            entry.temporary.retain(|(index, _)| self.entity_type.key_set.contains(*index));
        }
        let entity = self.entity.as_cell();
        state.set_state(entity, &self.entity_type, EntityState::Unchanged, CurrentValues::Accept)?;
        if let Some(entry) = state.find_mut(address) {
            entry.original = values.values;
        }
        state.restored(address)
    }
}

impl<T> Clone for EntityEntry<T> {
    fn clone(&self) -> Self {
        Self { context: self.context.clone(), entity_type: self.entity_type.clone(), entity: self.entity.clone() }
    }
}

impl<T: Entity> fmt::Debug for EntityEntry<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.entity_type.name, self.state())
    }
}

/// `PropertyEntry<TEntity, TProperty>`: what the context knows about one
/// property of an entity.
pub struct PropertyEntry<'a, T, P> {
    entry: &'a EntityEntry<T>,
    index: usize,
    _property: PhantomData<fn() -> P>,
}

impl<T: Entity, P: PropertyValue> PropertyEntry<'_, T, P> {
    /// `Metadata`: the property.
    pub fn metadata(&self) -> &Property {
        &self.entry.entity_type.properties[self.index]
    }

    /// `CurrentValue`. For the key of an added entity, this can be a
    /// [temporary](Self::is_temporary) value that the entity doesn't show.
    pub fn current_value(&self) -> Result<P> {
        let state = self.entry.context.state.lock();
        let value = self.entry.entity.as_cell().value(self.index)?;
        match state.find(self.entry.entity.address()).and_then(|e| e.temporary_value(self.index)) {
            Some(temporary) if self.metadata().is_unset(&value) => P::from_db_value(temporary),
            _ => P::from_db_value(&value),
        }
    }

    /// `CurrentValue = value`
    pub fn set_current_value(&self, value: P) -> Result<()> {
        let mut state = self.entry.context.state.lock();
        let (property, cell, value) = (self.metadata(), self.entry.entity.as_cell(), value.to_db_value());
        for marker in &property.null_markers {
            if !value.is_null() && cell.value(*marker)?.is_null() {
                return Err(null_complex_property(&self.entry.entity_type, property));
            }
        }
        state.set_current_values(&cell, &[(self.index, &value)])
    }

    /// `OriginalValue`: the value when the entity was read.
    pub fn original_value(&self) -> Result<P> {
        let original =
            self.entry.context.state.lock().find(self.entry.entity.address()).map(|e| e.original[self.index].clone());
        match original {
            Some(value) => P::from_db_value(&value),
            None => self.current_value(),
        }
    }

    /// `OriginalValue = value`: what the row is assumed to have. Use it to
    /// check a concurrency token that the client sent back.
    pub fn set_original_value(&self, value: P) -> Result<()> {
        let mut state = self.entry.context.state.lock();
        let value = value.to_db_value();
        state.check_original_key(self.entry.entity.address(), [(self.index, &value)])?;
        if let Some(entry) = state.find_mut(self.entry.entity.address()) {
            entry.original[self.index] = value;
        }
        state.detect_changes_of(self.entry.entity.address())
    }

    /// `IsModified`: whether saving will write the property. Looks for
    /// changes first.
    pub fn is_modified(&self) -> Result<bool> {
        let mut state = self.entry.context.state.lock();
        let address = self.entry.entity.address();
        state.detect_changes_of(address)?;
        Ok(state.find(address).is_some_and(|e| e.state == EntityState::Modified && e.modified.contains(self.index)))
    }

    /// `IsModified = modified`: writes the property even if it hasn't
    /// changed, or puts its original value back. This tracks an entity that
    /// isn't tracked yet, so an update can write a single column without
    /// reading the row first:
    ///
    /// ```
    /// # use rustnet_entity_framework_core::*;
    /// # use rustnet_system::Result;
    /// # #[derive(Entity, Default)]
    /// # struct Blog { blog_id: i32, url: String, rating: i32 }
    /// # fn example(context: &DbContext) -> Result<()> {
    /// let blog = context.attach(Blog { blog_id: 7, rating: 5, ..Default::default() })?;
    /// blog.property(|b| b.rating).set_is_modified(true)?;
    /// # Ok(()) }
    /// ```
    ///
    /// This has no effect on a property that the database computes, such as a
    /// `#[timestamp]`, because it is never written.
    pub fn set_is_modified(&self, modified: bool) -> Result<()> {
        self.entry.set_property_modified(self.index, modified)
    }

    /// `IsTemporary`: whether the current value is a placeholder that the
    /// database will replace.
    pub fn is_temporary(&self) -> bool {
        let state = self.entry.context.state.lock();
        state.find(self.entry.entity.address()).is_some_and(|e| e.temporary_value(self.index).is_some())
    }
}

fn null_complex_property(entity_type: &EntityType, property: &Property) -> Exception {
    Exception::invalid_operation(format!(
        "The value for the property '{}.{}' cannot be set, because the complex property that it belongs to is null. Set \
         the whole value with 'write()'.",
        entity_type.name, property.name
    ))
}

/// `ComplexPropertyEntry<TEntity, TComplexProperty>`: what the context knows
/// about a complex property of an entity.
pub struct ComplexPropertyEntry<'a, T, F> {
    entry: &'a EntityEntry<T>,
    first: usize,
    _property: PhantomData<fn() -> F>,
}

impl<T: Entity, F: ComplexField> ComplexPropertyEntry<'_, T, F> {
    fn columns(&self) -> Range<usize> {
        self.first..self.first + F::Type::COUNT
    }

    /// `CurrentValue`: a copy of the value.
    pub fn current_value(&self) -> Result<F> {
        F::from_values(&self.entry.current_values()?.values[self.columns()])
    }

    /// `CurrentValue = value`
    pub fn set_current_value(&self, value: F) -> Result<()> {
        let values: Vec<_> = self.columns().zip(0..).map(|(column, i)| (column, value.get_value(i))).collect();
        let mut state = self.entry.context.state.lock();
        let values: Vec<_> = values.iter().map(|(column, value)| (*column, value)).collect();
        state.set_current_values(&self.entry.entity.as_cell(), &values)
    }

    /// `OriginalValue`: the value when the entity was read.
    pub fn original_value(&self) -> Result<F> {
        F::from_values(&self.entry.original_values()?.values[self.columns()])
    }

    /// `IsModified`: whether saving will write one of its properties. Looks for
    /// changes first.
    pub fn is_modified(&self) -> Result<bool> {
        let mut state = self.entry.context.state.lock();
        let address = self.entry.entity.address();
        state.detect_changes_of(address)?;
        let entry = state.find(address).filter(|e| e.state == EntityState::Modified);
        Ok(entry.is_some_and(|e| self.columns().any(|i| e.modified.contains(i))))
    }

    /// `IsModified = modified`: writes all of its properties even if they haven't
    /// changed, or puts the original value back. See
    /// [`PropertyEntry::set_is_modified`].
    pub fn set_is_modified(&self, modified: bool) -> Result<()> {
        self.columns().try_for_each(|index| self.entry.set_property_modified(index, modified))
    }
}

/// `EntityEntry`: like [`EntityEntry<T>`](EntityEntry), for an entity whose
/// type isn't known at compile time.
#[derive(Clone)]
pub struct AnyEntityEntry {
    pub(crate) context: Arc<ContextInner>,
    pub(crate) entity_type: Arc<EntityType>,
    pub(crate) entity: Arc<dyn EntityCell>,
}

impl AnyEntityEntry {
    /// `entry.Entity as T`: the entity, if it is a `T`.
    pub fn entity<T: Entity>(&self) -> Option<Tracked<T>> {
        Tracked::from_cell(&self.entity)
    }

    /// The typed entry, if the entity is a `T`.
    pub fn downcast<T: Entity>(&self) -> Option<EntityEntry<T>> {
        Some(EntityEntry {
            context: self.context.clone(),
            entity_type: self.entity_type.clone(),
            entity: self.entity()?,
        })
    }

    /// `Metadata`: the type of the entity.
    pub fn metadata(&self) -> &Arc<EntityType> {
        &self.entity_type
    }

    /// `State`
    pub fn state(&self) -> EntityState {
        self.context.state.lock().state_of(address_of(&self.entity))
    }

    /// `State = state`; see [`EntityEntry::set_state`].
    pub fn set_state(&self, state: EntityState) -> Result<()> {
        let mut manager = self.context.state.lock();
        manager.set_state(self.entity.clone(), &self.entity_type, state, CurrentValues::Reject)
    }

    /// The current values, in the order of [`EntityType::properties`].
    pub fn current_values(&self) -> Result<Vec<DbValue>> {
        match self.context.state.lock().find(address_of(&self.entity)) {
            Some(entry) => entry.current_values(),
            None => self.entity_type.values_of(&*self.entity),
        }
    }
}

impl fmt::Debug for AnyEntityEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.entity_type.name, self.state())
    }
}
