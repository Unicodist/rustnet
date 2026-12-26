//! `StateManager`: the tracked entities of a context and their states.
//! Follows `InternalEntityEntry`, `IdentityMap` and `ChangeDetector`.

use std::collections::BTreeMap;
use std::sync::Arc;

use hashbrown::{HashMap, HashSet};
use rustnet_system::{Exception, ExceptionKind, Guid, Result};

use crate::change_tracking::EntityState;
use crate::change_tracking::relationships::{BRIEFLY, GraphStates, Inherited, Links, Relationships, snapshots};
use crate::entity::{EntityCell, address_of};
use crate::errors::{identity_conflict, key_read_only};
use crate::metadata::{EntityType, Model, Property};
use crate::ordering::sort_entries;
use crate::property_set::PropertySet;
use crate::storage::{GeneratedValues, IDatabase, KeyPropagator, SaveResult, UpdateEntry, not_returned};
use crate::value::{DbType, DbValue};

/// A primary key; most have one property and don't need a list.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum Key {
    One(DbValue),
    Many(Vec<DbValue>),
}

impl Key {
    pub(crate) fn new(mut values: Vec<DbValue>) -> Self {
        if values.len() == 1 { Self::One(values.remove(0)) } else { Self::Many(values) }
    }

    pub(crate) fn of(entity_type: &EntityType, values: &[DbValue]) -> Self {
        match entity_type.key[..] {
            [index] => Self::One(values[index].clone()),
            _ => Self::Many(entity_type.key_values(values)),
        }
    }

    /// Whether this is the key among the values of all properties.
    fn is_of(&self, entity_type: &EntityType, values: &[DbValue]) -> bool {
        entity_type.key.iter().map(|i| &values[*i]).eq(self.values())
    }

    pub(crate) fn values(&self) -> &[DbValue] {
        match self {
            Self::One(value) => std::slice::from_ref(value),
            Self::Many(values) => values,
        }
    }
}

/// `InternalEntityEntry`
pub(crate) struct Entry {
    pub(crate) entity: Arc<dyn EntityCell>,
    pub(crate) entity_type: Arc<EntityType>,
    /// The values of the properties that the entity has no field for.
    shadow: Vec<DbValue>,
    pub(crate) state: EntityState,
    pub(crate) original: Vec<DbValue>,
    pub(crate) modified: PropertySet,
    /// Values of key and foreign key properties that the database will replace.
    /// The entity itself keeps the default value.
    pub(super) temporary: Vec<(usize, DbValue)>,
    /// Values of an added entity that the database generated in a save that
    /// isn't accepted yet. If that save is repeated, it generates new ones.
    not_accepted: Vec<(usize, DbValue)>,
    pub(super) key: Key,
    /// The entry with the same key when one is deleted and the other isn't.
    pub(super) shared: Option<u64>,
    pub(crate) links: Links,
}

impl Entry {
    pub(crate) fn temporary_value(&self, property: usize) -> Option<&DbValue> {
        self.temporary.iter().find(|(i, _)| *i == property).map(|(_, v)| v)
    }

    /// The value of the entity, or of a shadow property.
    pub(crate) fn value(&self, property: usize) -> Result<DbValue> {
        match property.checked_sub(self.entity_type.declared_count) {
            Some(position) => Ok(self.shadow[position].clone()),
            None => self.entity.value(property),
        }
    }

    pub(crate) fn set_values<'a>(&mut self, values: impl IntoIterator<Item = (usize, &'a DbValue)>) -> Result<()> {
        write_values(&*self.entity, self.entity_type.declared_count, &mut self.shadow, values)
    }

    /// The value of the entity, or the temporary one if it isn't set.
    pub(super) fn current_value(&self, property: usize) -> Result<DbValue> {
        let value = self.value(property)?;
        let is_unset = self.entity_type.properties[property].is_unset(&value);
        Ok(self.temporary_value(property).filter(|_| is_unset).cloned().unwrap_or(value))
    }

    pub(crate) fn current_values(&self) -> Result<Vec<DbValue>> {
        let mut values = self.entity_type.values_of(&*self.entity)?;
        values[self.entity_type.declared_count..].clone_from_slice(&self.shadow);
        for (index, value) in &self.temporary {
            // Unless the application has set one.
            if self.entity_type.properties[*index].is_unset(&values[*index]) {
                values[*index] = value.clone();
            }
        }
        Ok(values)
    }

    /// The current values of an entity whose key must be the one it is
    /// tracked with.
    fn values_with_key(&self) -> Result<Vec<DbValue>> {
        let current = self.current_values()?;
        let keys = self.entity_type.key_properties().zip(self.key.values());
        match keys.into_iter().find(|(p, key)| current[p.index] != **key) {
            Some((property, _)) => Err(key_read_only(&self.entity_type, property)),
            None => Ok(current),
        }
    }
}

/// Sets values of an entity, and those of its shadow properties. If it is
/// borrowed, nothing changes.
fn write_values<'a>(
    entity: &dyn EntityCell,
    declared_count: usize,
    shadow: &mut [DbValue],
    values: impl IntoIterator<Item = (usize, &'a DbValue)>,
) -> Result<()> {
    entity.set_values(&mut values.into_iter().filter(|(index, value)| match index.checked_sub(declared_count) {
        Some(position) => {
            shadow[position].clone_from(value);
            false
        }
        None => true,
    }))
}

/// The values of a row, and the type of its entity.
pub(crate) type TypedRow = (Arc<EntityType>, Vec<DbValue>);

/// The id of an [`UpdateEntry`] for a row that isn't tracked.
const UNTRACKED: u64 = 0;

pub(crate) struct StateManager {
    /// By id; ids grow, so this is the order in which tracking started.
    pub(super) entries: BTreeMap<u64, Entry>,
    pub(super) by_address: HashMap<usize, u64>,
    /// By entity type and key. When two entries share a key, this has the one
    /// that isn't deleted.
    pub(super) identity_map: HashMap<(usize, Key), u64>,
    pub(super) relationships: Relationships,
    /// The entries that the database is writing at the moment, and whether
    /// changes were looked for meanwhile.
    pub(super) saving: HashMap<u64, bool>,
    next_id: u64,
    /// How many temporary values there were, by entity type and property.
    temporary_values: HashMap<(usize, usize), u64>,
    pub(super) model: Arc<Model>,
    database: Arc<dyn IDatabase>,
    pub(super) sensitive: bool,
}

/// How [`StateManager::set_state`] treats the current values.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum CurrentValues {
    /// Changes become part of the original values.
    Accept,
    /// Going from `Modified` to `Unchanged` undoes the changes.
    Reject,
}

impl StateManager {
    pub(crate) fn new(model: Arc<Model>, database: Arc<dyn IDatabase>, sensitive: bool) -> Self {
        Self {
            entries: BTreeMap::new(),
            by_address: HashMap::new(),
            identity_map: HashMap::new(),
            relationships: Relationships::default(),
            saving: HashMap::new(),
            next_id: 1,
            temporary_values: HashMap::new(),
            model,
            database,
            sensitive,
        }
    }

    pub(crate) fn find(&self, entity: usize) -> Option<&Entry> {
        self.entries.get(self.by_address.get(&entity)?)
    }

    pub(crate) fn find_mut(&mut self, entity: usize) -> Option<&mut Entry> {
        self.entries.get_mut(self.by_address.get(&entity)?)
    }

    pub(crate) fn state_of(&self, entity: usize) -> EntityState {
        self.find(entity).map_or(EntityState::Detached, |e| e.state)
    }

    pub(crate) fn get(&self, id: u64) -> Option<&Entry> {
        self.entries.get(&id)
    }

    /// The tracked entity with a key. It can be of another type of the hierarchy.
    pub(crate) fn find_by_key(&self, entity_type: &EntityType, key: Key) -> Option<&Entry> {
        self.entries.get(self.identity_map.get(&(entity_type.root, key))?)
    }

    /// Everything that is tracked. As in .NET, a deleted entry whose key an
    /// added entity has taken over is not included.
    pub(crate) fn entries(&self) -> impl Iterator<Item = &Entry> {
        self.entries.values().filter(|e| !(e.state == EntityState::Deleted && e.shared.is_some()))
    }

    pub(crate) fn has_changes(&self) -> bool {
        self.entries.values().any(|e| e.state != EntityState::Unchanged)
    }

    pub(crate) fn clear(&mut self) {
        self.release_entities();
        self.by_address.clear();
        self.identity_map.clear();
    }

    /// `DbContext.Add`, `Attach` and `Update`: tracks the entity in `target`
    /// state, or as `Added` if its generated key isn't set. The same goes for
    /// the entities that it refers to and that aren't tracked yet.
    pub(crate) fn attach(
        &mut self,
        entity: Arc<dyn EntityCell>,
        entity_type: &Arc<EntityType>,
        target: EntityState,
    ) -> Result<()> {
        if self.by_address.contains_key(&address_of(&entity)) {
            return self.set_state(entity, entity_type, target, CurrentValues::Accept);
        }
        if entity_type.is_owned() {
            return Err(owned_without_owner(entity_type.name));
        }
        if !entity_type.has_relationships() {
            let state = self.state_in_graph(&entity, entity_type, GraphStates::all(target), &Inherited::new(), None)?;
            return self.start_tracking(entity, entity_type, state, &Inherited::new()).map(drop);
        }
        let mut ids = Vec::new();
        if let Err(error) = self.track_graph(entity, entity_type, GraphStates::all(target), None, &mut ids, 0) {
            ids.into_iter().for_each(|id| self.remove_entry(id));
            let _ = self.flush_links();
            return Err(error);
        }
        self.relate(ids, 0)?;
        // Everything is tracked. Navigations of entities that are borrowed
        // change when changes are looked for next.
        let _ = self.flush_links_within(BRIEFLY);
        Ok(())
    }

    /// `DbContext.Remove`: an entity that was only added is forgotten.
    pub(crate) fn remove(&mut self, entity: Arc<dyn EntityCell>, entity_type: &Arc<EntityType>) -> Result<()> {
        let initial = self.state_of(address_of(&entity));
        if initial == EntityState::Detached {
            for property in entity_type.key_properties().filter(|p| p.value_generated.for_add()) {
                if property.is_unset(&entity_type.value_of(&*entity, property.index)?) {
                    return Err(Exception::invalid_operation(format!(
                        "The entity of type '{}' cannot be deleted because its key property '{}' has no value, so it \
                         was never saved.",
                        entity_type.name, property.name
                    )));
                }
            }
            self.attach(entity.clone(), entity_type, EntityState::Unchanged)?;
        }
        let target = if initial == EntityState::Added { EntityState::Detached } else { EntityState::Deleted };
        let outcome = self.set_state(entity.clone(), entity_type, target, CurrentValues::Reject);
        if let (Err(_), EntityState::Detached, Some(&id)) =
            (&outcome, initial, self.by_address.get(&address_of(&entity)))
        {
            // It wasn't tracked before, so it can't stay.
            self.remove_entry(id);
            let _ = self.flush_links_within(BRIEFLY);
        }
        outcome
    }

    /// `InternalEntityEntry.SetEntityState`
    pub(crate) fn set_state(
        &mut self,
        entity: Arc<dyn EntityCell>,
        entity_type: &Arc<EntityType>,
        state: EntityState,
        current: CurrentValues,
    ) -> Result<()> {
        let address = address_of(&entity);
        let Some(&id) = self.by_address.get(&address) else {
            return match state {
                EntityState::Detached => Ok(()),
                _ => self.track_one(entity, entity_type, state),
            };
        };
        self.check_not_saving(address)?;
        let is_removed = matches!(state, EntityState::Detached | EntityState::Deleted);
        let is_unchanged = state == EntityState::Unchanged;
        if entity_type.has_relationships() && (is_removed || is_unchanged) {
            // What the application has done to the relationships counts first:
            // it can have moved the dependents to another principal.
            let ids = if is_removed { self.with_dependents(id) } else { vec![id] };
            if let Some(dependent) = ids.iter().find(|id| self.saving.contains_key(*id)) {
                return Err(being_saved(&self.entries[dependent].entity_type));
            }
            self.detect(ids)?;
            // That can have removed the entity.
            if !self.entries.contains_key(&id) {
                return Ok(());
            }
            if is_removed {
                // Rather now than when the state has changed.
                for dependent in self.with_dependents(id).into_iter().skip(1) {
                    self.entries[&dependent].entity.check_writable()?;
                }
            }
        }
        if state == EntityState::Detached {
            self.detach_with_dependents(id)?;
            return self.flush_links();
        }

        if self.entries[&id].state == EntityState::Added {
            self.detect_key_change(id)?;
        }
        let entry = self.entries.get_mut(&id).expect("by_address refers to entries");
        if state != EntityState::Added && entry.shared.is_some_and(|other| self.saving.contains_key(&other)) {
            return Err(being_saved(entity_type)); // the deletion that it would undo
        }
        let old = entry.state;
        let is_fixed = match old {
            EntityState::Added => state != EntityState::Added,
            // They would become the original values.
            _ => is_unchanged && current == CurrentValues::Accept,
        };
        if is_fixed && !entry.temporary.is_empty() {
            let property = &entity_type.properties[entry.temporary[0].0];
            return Err(Exception::invalid_operation(format!(
                "The property '{}.{}' has a temporary value while attempting to change the entity's state to '{state}'. \
                 Either set a permanent value explicitly, or ensure that the database is configured to generate values \
                 for this property.",
                entity_type.name, property.name
            )));
        }
        // Two live entries can't share a key. The other one can be `Added`
        // or `Modified` only if this one is deleted.
        if matches!(state, EntityState::Added | EntityState::Modified | EntityState::Unchanged)
            && old == EntityState::Deleted
            && entry.shared.is_some()
        {
            let key = self.sensitive.then(|| entry.key.values().to_vec());
            return Err(identity_conflict(entity_type, key.as_deref()));
        }
        if state == EntityState::Modified {
            entry.modified = entity_type.updatable.clone();
        }
        if old == state {
            if !entity_type.has_relationships() {
                return Ok(());
            }
            entry.links.is_cascaded = false;
            // Ending a required relationship doesn't change the state.
            return if is_unchanged { self.restore_relationships(id) } else { self.flush_links() };
        }
        match state {
            EntityState::Unchanged => {
                match (current, old) {
                    // An added entity has no other original values.
                    (CurrentValues::Accept, _) | (_, EntityState::Added) => entry.original = entry.values_with_key()?,
                    (CurrentValues::Reject, EntityState::Modified) => {
                        write_values(
                            &*entry.entity,
                            entity_type.declared_count,
                            &mut entry.shadow,
                            entry.original.iter().enumerate(),
                        )?;
                        entry.temporary.clear();
                    }
                    _ => {}
                }
                // It refers to an unsaved entity, which isn't a value that the
                // row can have, so it refers to its old one again.
                let is_unsaved = |index: &usize| !entity_type.key_set.contains(*index);
                let unsaved: Vec<_> = entry.temporary.iter().map(|(index, _)| *index).filter(is_unsaved).collect();
                if !unsaved.is_empty() {
                    let stored = unsaved.iter().map(|index| (*index, &entry.original[*index]));
                    write_values(&*entry.entity, entity_type.declared_count, &mut entry.shadow, stored)?;
                    entry.temporary.retain(|(index, _)| !is_unsaved(index));
                }
                entry.modified.clear();
            }
            EntityState::Added => entry.modified.clear(),
            _ if old == EntityState::Added => entry.original = entry.values_with_key()?,
            _ => {}
        }
        entry.state = state;
        entry.not_accepted.clear();
        // Only an added entity can replace a deleted one. In every other state
        // this entity stands for the row, so the deleted one is forgotten.
        if state != EntityState::Added {
            if let Some(other) = entry.shared {
                self.remove_entry(other);
            }
        }
        if !entity_type.has_relationships() {
            return Ok(());
        }
        if state == EntityState::Deleted {
            let entry = self.entries.get_mut(&id).expect("by_address refers to entries");
            entry.links.is_cascaded = false;
            let key = entry.key.clone();
            let outcome = self.cascade(entity_type, &key, None, false);
            return self.flush_links().and(outcome);
        }
        if is_unchanged || old == EntityState::Deleted {
            if old == EntityState::Deleted && state != EntityState::Added {
                self.restore_parts(id)?;
            }
            return self.restore_relationships(id);
        }
        self.flush_links()
    }

    /// `EntityEntry.State = state` for an entity that isn't tracked yet. The
    /// ones that it refers to get the states that they get when they are found.
    fn track_one(
        &mut self,
        entity: Arc<dyn EntityCell>,
        entity_type: &Arc<EntityType>,
        state: EntityState,
    ) -> Result<()> {
        if !entity_type.has_relationships() {
            return self.start_tracking(entity, entity_type, state, &Inherited::new()).map(drop);
        }
        if entity_type.is_owned() {
            return Err(owned_without_owner(entity_type.name));
        }
        let navigations = entity.changed_navigations(&snapshots(entity_type))?;
        let inherited = self.inherited_key(entity_type, &navigations, None);
        let id = self.start_tracking(entity, entity_type, state, &inherited)?;
        self.detect_relationships(vec![id], 0)
    }

    pub(super) fn start_tracking(
        &mut self,
        entity: Arc<dyn EntityCell>,
        entity_type: &Arc<EntityType>,
        state: EntityState,
        inherited: &Inherited,
    ) -> Result<u64> {
        if entity_type.is_keyless() {
            // CoreStrings.KeylessTypeTracked
            return Err(Exception::invalid_operation(format!(
                "Unable to track an instance of type '{}' because it does not have a primary key. Only entity types \
                 with a primary key may be tracked.",
                entity_type.name
            )));
        }
        if entity_type.is_abstract() {
            return Err(Exception::invalid_operation(format!(
                "Unable to track an instance of type '{}' because the type is abstract. Only entities of the types that \
                 derive from it can be saved.",
                entity_type.name
            )));
        }
        let mut original = entity_type.values_of(&*entity)?;
        let mut temporary = Vec::new();
        let mut generated = Vec::new();
        if let Some((index, value)) = entity_type.mapped_discriminator() {
            if entity_type.properties[index].is_unset(&original[index]) && original[index] != *value {
                original[index] = value.clone();
                generated.push((index, value.clone()));
            }
            entity_type.check_discriminator(&original)?;
        }
        for property in entity_type.key_properties() {
            let index = property.index;
            // An owned entity that is stored has the key of its owner, too.
            let is_inherited = state == EntityState::Added || entity_type.is_of_owner(index);
            let from_principal = inherited.iter().find(|(i, ..)| is_inherited && *i == index);
            if let Some((_, value, is_temporary)) = from_principal {
                let current = std::mem::replace(&mut original[index], value.clone());
                let shown = if *is_temporary { property.unset_value() } else { value.clone() };
                if current != shown {
                    generated.push((index, shown));
                }
                if *is_temporary {
                    temporary.push((index, value.clone()));
                }
            } else if state == EntityState::Added
                && property.value_generated.for_add()
                && property.is_unset(&original[index])
            {
                let (value, is_temporary) = self.generate(entity_type, property)?;
                original[index] = value.clone();
                if is_temporary { &mut temporary } else { &mut generated }.push((index, value));
            } else if let Some(value) = self.unknown_key(entity_type, property, state, &original[index])? {
                original[index] = value.clone();
                temporary.push((index, value));
            } else if original[index].is_null() {
                return Err(null_key(entity_type, property));
            }
        }
        let key = Key::of(entity_type, &original);
        self.check_identity(entity_type, &key, state)?;
        let mut shadow: Vec<_> = entity_type.unset_shadow_values().collect();
        if !generated.is_empty() {
            let generated = generated.iter().map(|(i, v)| (*i, v));
            write_values(&*entity, entity_type.declared_count, &mut shadow, generated)?;
        }
        let modified =
            if state == EntityState::Modified { entity_type.updatable.clone() } else { PropertySet::default() };
        Ok(self.insert(Entry {
            entity,
            entity_type: entity_type.clone(),
            shadow,
            state,
            original,
            modified,
            temporary,
            not_accepted: Vec::new(),
            key,
            shared: None,
            links: Links::new(entity_type),
        }))
    }

    /// Tracks a row that was read from the database, unless its key is
    /// tracked already: `new_entity` isn't called then, and the tracked
    /// instance keeps its values. Adds the ids of new entries that
    /// [`link_rows`](Self::link_rows) must link to `ids`.
    pub(crate) fn track_row(
        &mut self,
        entity_type: &Arc<EntityType>,
        row: Vec<DbValue>,
        ids: &mut Vec<u64>,
        new_entity: impl FnOnce(&[DbValue]) -> Result<Arc<dyn EntityCell>>,
    ) -> Result<Arc<dyn EntityCell>> {
        // A view can have rows without a key, which would all be one entity.
        if let Some(property) = entity_type.key_properties().find(|p| row[p.index()].is_null()) {
            return Err(null_key(entity_type, property));
        }
        let key = Key::of(entity_type, &row);
        if let Some(id) = self.identity_map.get(&(entity_type.root, key.clone())) {
            return Ok(self.entries[id].entity.clone());
        }
        let entity = new_entity(&row)?;
        let id = self.insert(Entry {
            entity: entity.clone(),
            entity_type: entity_type.clone(),
            shadow: row[entity_type.declared_count..].to_vec(),
            state: EntityState::Unchanged,
            original: row,
            modified: PropertySet::default(),
            temporary: Vec::new(),
            not_accepted: Vec::new(),
            key,
            shared: None,
            links: Links::new(entity_type),
        });
        if entity_type.has_relationships() {
            ids.push(id);
        }
        Ok(entity)
    }

    /// Fails if the key belongs to another entity. A deleted entity and an
    /// added one can have the same key: the row is replaced. Any other entity
    /// stands for the row itself, so it can only take the place of a deleted
    /// one.
    fn check_identity(&self, entity_type: &EntityType, key: &Key, state: EntityState) -> Result<()> {
        if let Some(id) = self.identity_map.get(&(entity_type.root, key.clone())) {
            let existing = &self.entries[id];
            let is_free = match state {
                EntityState::Added => existing.state == EntityState::Deleted,
                EntityState::Deleted => existing.state == EntityState::Added && !self.saving.contains_key(id),
                _ => existing.state == EntityState::Deleted && !self.saving.contains_key(id),
            };
            if !is_free || existing.shared.is_some() {
                return Err(identity_conflict(entity_type, self.sensitive.then(|| key.values())));
            }
        }
        Ok(())
    }

    /// Adds an entry whose identity is checked.
    fn insert(&mut self, mut entry: Entry) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.by_address.insert(address_of(&entry.entity), id);
        let slot = (entry.entity_type.root, entry.key.clone());
        if matches!(entry.state, EntityState::Unchanged | EntityState::Modified) {
            // The entity stands for the row, so a deleted one is forgotten.
            if let Some(&deleted) = self.identity_map.get(&slot) {
                self.remove_entry(deleted);
            }
        }
        if let Some(&other) = self.identity_map.get(&slot) {
            entry.shared = Some(other);
            self.entries.get_mut(&other).expect("identity_map refers to entries").shared = Some(id);
        }
        if entry.shared.is_none() || entry.state != EntityState::Deleted {
            self.identity_map.insert(slot, id);
        }
        self.entries.insert(id, entry);
        id
    }

    /// The value for a key property that isn't set, and whether it is
    /// temporary.
    fn generate(&mut self, entity_type: &EntityType, property: &Property) -> Result<(DbValue, bool)> {
        if let Some(mut value) = self.database.generate_value(entity_type, property)? {
            entity_type.convert_from_provider(property.index, &mut value)?;
            return Ok((value, false));
        }
        // The database generates the value if the column has a default, and it
        // needs only a placeholder.
        let has_default = property.has_default_value();
        if property.model_type == DbType::Guid {
            return Ok((DbValue::Guid(Guid::create_version7()), has_default));
        }
        if has_default && property.model_type == DbType::String {
            return Ok((DbValue::String(Guid::new_guid().to_string()), true));
        }
        if !property.model_type.is_integer() {
            return Err(Exception::not_supported(format!(
                "The property '{}.{}' does not have a value set and no value generator is available for properties of \
                 type '{}'. Set a value for the property before adding the entity.",
                entity_type.name,
                property.name,
                property.model_type.type_name()
            )));
        }
        Ok((self.temporary_value(entity_type, property, (entity_type.root, property.index))?, true))
    }

    /// The value for a part of a key that refers to an entity which isn't known
    /// yet, if it isn't set: `KeyPropagator` generates one in that case.
    fn unknown_key(
        &mut self,
        entity_type: &EntityType,
        property: &Property,
        state: EntityState,
        value: &DbValue,
    ) -> Result<Option<DbValue>> {
        if state != EntityState::Added || !property.is_foreign_key || !property.is_unset(value) {
            return Ok(None);
        }
        match self.generated_key(entity_type, property.index) {
            Some(_) if property.model_type == DbType::Guid => Ok(Some(DbValue::Guid(Guid::create_version7()))),
            // Counted together, so that it isn't the key of another entity.
            Some(source) if property.model_type.is_integer() => {
                self.temporary_value(entity_type, property, source).map(Some)
            }
            _ => Ok(None),
        }
    }

    fn temporary_value(
        &mut self,
        entity_type: &EntityType,
        property: &Property,
        source: (usize, usize),
    ) -> Result<DbValue> {
        let count = self.temporary_values.entry(source).or_default();
        let value = property.model_type.temporary_value(*count + 1).ok_or_else(|| {
            Exception::of_kind(
                ExceptionKind::OverflowException,
                format!(
                    "There are no temporary values of type '{}' left for the property '{}.{}'. Save the changes in \
                     smaller batches, with a new context for each.",
                    property.model_type.type_name(),
                    entity_type.name,
                    property.name
                ),
            )
        })?;
        *count += 1;
        Ok(value)
    }

    /// The row of an entity is gone, and so are those that were deleted with
    /// it.
    pub(crate) fn detach(&mut self, entity: usize) -> Result<()> {
        let Some(&id) = self.by_address.get(&entity) else { return Ok(()) };
        if self.entries[&id].entity_type.has_relationships() {
            // Some of them can have moved to another principal.
            self.detect(self.with_dependents(id))?;
            if !self.entries.contains_key(&id) {
                return Ok(());
            }
        }
        self.detach_with_dependents(id)?;
        self.flush_links()
    }

    pub(super) fn remove_entry(&mut self, id: u64) {
        self.leave_relationships(id);
        let Some(entry) = self.entries.remove(&id) else { return };
        self.by_address.remove(&address_of(&entry.entity));
        let slot = (entry.entity_type.root, entry.key);
        if let Some(other) = entry.shared {
            self.entries.get_mut(&other).expect("shared refers to entries").shared = None;
            self.identity_map.insert(slot, other);
        } else if self.identity_map.get(&slot) == Some(&id) {
            self.identity_map.remove(&slot);
        }
    }

    /// `ChangeDetector.DetectChanges`: compares every entity with its original
    /// values, and its navigations with what they were.
    pub(crate) fn detect_changes(&mut self) -> Result<()> {
        self.saving.values_mut().for_each(|detected| *detected = true);
        let mut added = Vec::new();
        let mut related = Vec::new();
        for (id, entry) in &mut self.entries {
            match entry.state {
                EntityState::Added => added.push(*id),
                _ => detect_entry_changes(entry)?,
            }
            if entry.entity_type.has_relationships() {
                related.push(*id);
            }
        }
        added.into_iter().try_for_each(|id| self.detect_key_change(id))?;
        // Relationships of entities that are being saved can't change; what is
        // different is found after the save.
        if related.is_empty() || !self.saving.is_empty() {
            return Ok(());
        }
        let count = related.len();
        self.detect_relationships(related, count)
    }

    /// Looks for changes of some entries.
    fn detect(&mut self, ids: Vec<u64>) -> Result<()> {
        for id in &ids {
            if let Some(detected) = self.saving.get_mut(id) {
                *detected = true;
            }
            match self.entries.get_mut(id) {
                Some(entry) if entry.state == EntityState::Added => self.detect_key_change(*id)?,
                Some(entry) => detect_entry_changes(entry)?,
                None => {}
            }
        }
        let is_related = |id: &u64| self.entries[id].entity_type.has_relationships() && !self.saving.contains_key(id);
        let related: Vec<_> = ids.into_iter().filter(is_related).collect();
        let count = related.len();
        if count == 0 { Ok(()) } else { self.detect_relationships(related, count) }
    }

    /// `CurrentValues.SetValues`: changes the entity, unless that would give
    /// it a key that it can't have.
    pub(crate) fn set_current_values(
        &mut self,
        entity: &Arc<dyn EntityCell>,
        values: &[(usize, &DbValue)],
    ) -> Result<()> {
        let address = address_of(entity);
        let Some(&id) = self.by_address.get(&address) else { return entity.set_values(&mut values.iter().copied()) };
        if self.entries[&id].state == EntityState::Added {
            let key = self.key_with(id, |index| values.iter().find(|(i, _)| *i == index).map(|(_, v)| *v))?;
            self.check_new_key(id, &key)?;
        } else {
            self.check_original_key(address, values.iter().copied())?;
        }
        // The entity never sees a temporary value, which would look like a
        // real one later.
        let entry = self.entries.get_mut(&id).expect("found above");
        let is_temporary =
            |(index, value): &(usize, &DbValue)| entry.temporary.iter().any(|(i, v)| i == index && v == *value);
        let shown = values.iter().copied().filter(|v| !is_temporary(v));
        write_values(&*entry.entity, entry.entity_type.declared_count, &mut entry.shadow, shown)?;
        // Other values replace a temporary foreign key, also null, which the
        // entity shows until the principal is saved.
        let is_key = |index: &usize| entry.entity_type.key_set.contains(*index);
        entry.temporary.retain(|(i, old)| is_key(i) || values.iter().all(|(index, v)| index != i || *v == old));
        self.detect_changes_of(address)
    }

    /// Fails if `values` would change the key of a stored entity.
    pub(crate) fn check_original_key<'a>(
        &self,
        entity: usize,
        values: impl IntoIterator<Item = (usize, &'a DbValue)>,
    ) -> Result<()> {
        let Some(entry) = self.find(entity).filter(|e| e.state != EntityState::Added) else { return Ok(()) };
        for (index, value) in values {
            if entry.entity_type.key_set.contains(index) && entry.original[index] != *value {
                return Err(key_read_only(&entry.entity_type, &entry.entity_type.properties[index]));
            }
        }
        Ok(())
    }

    /// `EntityEntry.DetectChanges`
    pub(crate) fn detect_changes_of(&mut self, entity: usize) -> Result<()> {
        self.by_address.get(&entity).copied().map_or(Ok(()), |id| self.detect(vec![id]))
    }

    /// The application has put back values of an entity, so its foreign keys
    /// can refer to other entities.
    pub(crate) fn restored(&mut self, entity: usize) -> Result<()> {
        self.by_address.get(&entity).copied().map_or(Ok(()), |id| self.restore_relationships(id))
    }

    /// The key of an added entity can still change, because it isn't stored
    /// yet. That also replaces a temporary value.
    pub(super) fn detect_key_change(&mut self, id: u64) -> Result<()> {
        let key = self.key_with(id, |_| None)?;
        self.set_key(id, key)
    }

    /// The key an added entity has after `changes` to its properties.
    fn key_with<'a>(&self, id: u64, changes: impl Fn(usize) -> Option<&'a DbValue>) -> Result<Key> {
        let entry = &self.entries[&id];
        let mut key = Vec::with_capacity(entry.entity_type.key.len());
        for property in entry.entity_type.key_properties() {
            let value = match changes(property.index) {
                Some(value) => value.clone(),
                None => entry.value(property.index)?,
            };
            key.push(match entry.temporary_value(property.index) {
                Some(temporary) if property.is_unset(&value) => temporary.clone(),
                _ => value,
            });
        }
        Ok(Key::new(key))
    }

    /// Whether `key` differs from the key of an added entity, or an error if
    /// the entity can't have it.
    fn check_new_key(&self, id: u64, key: &Key) -> Result<bool> {
        let entry = &self.entries[&id];
        if *key == entry.key {
            return Ok(false);
        }
        let entity_type = &entry.entity_type;
        if self.saving.contains_key(&id) {
            // The row has the old key already, or soon.
            let changed = entity_type.key_properties().zip(key.values().iter().zip(entry.key.values()));
            let (property, _) = changed.into_iter().find(|(_, (new, old))| new != old).expect("the keys differ");
            return Err(key_read_only(entity_type, property));
        }
        if let Some((property, _)) = entity_type.key_properties().zip(key.values()).find(|(_, v)| v.is_null()) {
            return Err(null_key(entity_type, property));
        }
        self.check_identity(entity_type, key, EntityState::Added)?;
        Ok(true)
    }

    fn set_key(&mut self, id: u64, key: Key) -> Result<()> {
        if !self.check_new_key(id, &key)? {
            return Ok(());
        }
        let followers = self.followers(id);
        let old = self.entries[&id].key.clone();
        for (_, dependent) in &followers {
            self.entries[dependent].entity.check_writable()?;
        }
        self.leave_key(id);
        self.enter_key(id, key);
        self.follow_key(id, &old, &followers)
    }

    /// Takes an entry out of the identity map; [`enter_key`](Self::enter_key)
    /// must follow. The id stays.
    fn leave_key(&mut self, id: u64) {
        let entry = self.entries.get_mut(&id).expect("called with ids of entries");
        let slot = (entry.entity_type.root, entry.key.clone());
        if let Some(other) = entry.shared.take() {
            self.entries.get_mut(&other).expect("shared refers to entries").shared = None;
            self.identity_map.insert(slot, other);
        } else if self.identity_map.get(&slot) == Some(&id) {
            self.identity_map.remove(&slot);
        }
    }

    /// Puts an entry into the identity map under a new key, which replaces
    /// its temporary values.
    fn enter_key(&mut self, id: u64, key: Key) {
        let entry = self.entries.get_mut(&id).expect("called with ids of entries");
        entry.temporary.retain(|(index, value)| {
            let position = entry.entity_type.key.iter().position(|i| i == index);
            position.is_none_or(|p| key.values()[p] == *value)
        });
        for (position, index) in entry.entity_type.key.iter().enumerate() {
            entry.original[*index] = key.values()[position].clone();
        }
        entry.key = key.clone();
        if let Some(other) = self.identity_map.insert((entry.entity_type.root, key), id) {
            entry.shared = Some(other);
            self.entries.get_mut(&other).expect("identity_map refers to entries").shared = Some(id);
        }
    }

    /// The rows of deleted entities whose place another one takes, and that
    /// can have owned entities which nobody has read. With their ids, in the same
    /// order every time.
    pub(crate) fn replaced_owners(&self) -> Vec<(u64, TypedRow)> {
        let is_unread = |entry: &Entry| {
            entry.state == EntityState::Deleted
                && entry.shared.is_some()
                && entry.entity_type.owned_navigations().any(|n| !entry.links.is_loaded(n.index))
        };
        let owners = self.entries.iter().filter(|(_, e)| is_unread(e));
        owners.map(|(id, e)| (*id, (e.entity_type.clone(), e.original.clone()))).collect()
    }

    /// `GetEntriesToSave`. The entries count as being saved until
    /// [`end_save`](Self::end_save).
    ///
    /// `parts` are the rows of the owned entities of
    /// [`replaced_owners`](Self::replaced_owners), which are deleted too.
    pub(crate) fn entries_to_save(&mut self, parts: Vec<TypedRow>) -> Result<Vec<UpdateEntry>> {
        self.cascade_all()?;
        self.check_required_relationships()?;
        let changed = loop {
            // Read every entity once: it can change at any time, and the key,
            // the values that are written and the new baseline must agree.
            let mut changed = Vec::new();
            for (id, entry) in &self.entries {
                changed.push(match entry.state {
                    EntityState::Unchanged => continue,
                    // A deleted entity is identified by what was read; its
                    // current values don't matter.
                    EntityState::Deleted => (*id, entry.original.clone()),
                    EntityState::Added => {
                        let current = entry.current_values()?;
                        entry.entity_type.check_discriminator(&current)?;
                        (*id, current)
                    }
                    _ => (*id, entry.values_with_key()?),
                });
            }
            let mut has_new_keys = false;
            for (id, current) in &changed {
                // Usually detected already, unless that is turned off.
                let Some(entry) = self.entries.get(id) else { continue };
                if !entry.key.is_of(&entry.entity_type, current) {
                    has_new_keys = true;
                    self.set_key(*id, Key::of(&entry.entity_type, current))?;
                }
            }
            // The foreign keys that refer to a new key have changed with it.
            if !has_new_keys {
                break changed;
            }
        };

        let mut entries = Vec::with_capacity(changed.len());
        for (id, current) in changed {
            let entry = &self.entries[&id];
            if entry.state == EntityState::Deleted && entry.shared.is_some() {
                continue; // replaced
            }
            let temporary = entry.temporary.iter().map(|(i, _)| *i);
            let not_accepted = entry.not_accepted.iter().filter(|(i, v)| current[*i] == *v).map(|(i, _)| *i);
            let update = UpdateEntry {
                id,
                entity_type: entry.entity_type.clone(),
                state: entry.state,
                original: entry.original.clone(),
                modified: entry.modified.clone(),
                temporary: temporary.chain(not_accepted).collect(),
                replaced: entry.shared.map(|other| {
                    let other = &self.entries[&other];
                    (other.entity_type.clone(), other.original.clone())
                }),
                current,
                principals: Vec::new(),
                stored: None,
            };
            entries.push(update);
        }
        let mut known = HashSet::with_capacity(parts.len());
        for (entity_type, row) in parts {
            let slot = (entity_type.root, Key::of(&entity_type, &row));
            let tracked = self.identity_map.get(&slot);
            // An owner and a part of it can both be replaced.
            if !known.insert(slot) {
                continue;
            }
            match tracked {
                None => entries.push(UpdateEntry {
                    id: UNTRACKED,
                    state: EntityState::Deleted,
                    current: row.clone(),
                    original: row,
                    modified: PropertySet::default(),
                    temporary: PropertySet::default(),
                    replaced: None,
                    principals: Vec::new(),
                    stored: None,
                    entity_type,
                }),
                // One of the new owner takes its place.
                Some(id) if self.entries[id].state == EntityState::Added && self.entries[id].shared.is_none() => {
                    if let Some(update) = entries.iter_mut().find(|e| e.id == *id) {
                        update.replaced = Some((entity_type, row));
                    }
                }
                Some(_) => {}
            }
        }
        let mut entries = sort_entries(entries)?;
        for update in &mut entries {
            update.check_required()?;
            update.convert_values()?;
            if update.id == UNTRACKED {
                continue;
            }
            let has_generated = || update.entity_type.properties.iter().any(|p| update.is_store_generated(p));
            if !update.principals.is_empty() || has_generated() {
                // Find out now, and not when the row is written, that the
                // generated values can't be copied to the entity.
                self.entries[&update.id].entity.check_writable()?;
            }
        }
        self.saving.reserve(entries.len());
        for update in entries.iter().filter(|e| e.id != UNTRACKED) {
            // A deleted entity that is replaced is part of the save too.
            let replaced = self.entries[&update.id].shared;
            self.saving.extend(replaced.into_iter().chain([update.id]).map(|id| (id, false)));
        }
        Ok(entries)
    }

    /// The save that [`entries_to_save`](Self::entries_to_save) started has
    /// ended, in whatever way.
    pub(crate) fn end_save(&mut self) {
        self.saving.clear();
    }

    /// Fails while the entity is being saved: its row is about to have the
    /// state that was found when the save started.
    pub(crate) fn check_not_saving(&self, entity: usize) -> Result<()> {
        match self.by_address.get(&entity) {
            Some(id) if self.saving.contains_key(id) => Err(being_saved(&self.entries[id].entity_type)),
            _ => Ok(()),
        }
    }

    /// Copies the values that the database generated to the entities, and
    /// `AcceptAllChanges` for the saved entries.
    ///
    /// The rows are written at this point, so this goes on when an entity
    /// can't be updated and returns the error at the end.
    pub(crate) fn complete_save(
        &mut self,
        mut saved: Vec<UpdateEntry>,
        result: SaveResult,
        accept_all_changes: bool,
    ) -> Result<()> {
        let mut outcome = Ok(());
        let mut generated = result.generated_values;
        let mut propagator = KeyPropagator::new(&saved);
        generated.retain(|g| g.entry < saved.len());
        generated.iter().for_each(|g| propagator.add_generated(g));
        for (position, update) in saved.iter().enumerate().filter(|(_, u)| !u.principals.is_empty()) {
            let values = update.principals.iter().map(|v| Ok((v.property, propagator.principal_value(update, v)?)));
            match values.collect() {
                Ok(values) => generated.push(GeneratedValues { entry: position, values }),
                Err(error) => outcome = Err(error),
            }
        }

        // An entry is missing if `ChangeTracker.Clear()` was called meanwhile.
        let mut lost = Vec::new();
        for GeneratedValues { entry: position, mut values } in generated {
            let update = &mut saved[position];
            let Some(entry) = self.entries.get_mut(&update.id) else { continue };
            if let Err(error) = copy_generated(entry, update, &mut values) {
                outcome = Err(Exception::invalid_operation(format!(
                    "The changes were saved, but the values that the database generated could not be copied to an \
                     instance of entity type '{}', so it is no longer tracked. See the inner exception for details.",
                    update.entity_type.name
                ))
                .with_inner(error));
                lost.push(update.id);
                continue;
            }
            entry
                .temporary
                .retain(|(i, _)| entry.entity_type.key_set.contains(*i) || values.iter().all(|(index, _)| index != i));
            for (index, value) in values {
                // It is part of the new baseline too.
                update.modified.insert(index);
                update.current[index] = value.clone();
                let is_inherited = update.principals.iter().any(|v| v.property == index);
                if update.state == EntityState::Added && !is_inherited {
                    entry.not_accepted.retain(|(i, _)| *i != index);
                    entry.not_accepted.push((index, value));
                }
            }
        }
        if accept_all_changes {
            for update in &saved {
                if update.state == EntityState::Deleted {
                    self.remove_entry(update.id);
                } else if let Some(replaced) = self.entries.get(&update.id).and_then(|e| e.shared) {
                    self.remove_entry(replaced);
                }
            }
        }
        lost.into_iter().for_each(|id| self.lose_entry(id));

        let new_keys: Vec<_> = saved
            .iter()
            .filter(|update| {
                let is_new = |entry: &Entry| !entry.key.is_of(&update.entity_type, &update.current);
                update.state == EntityState::Added && self.entries.get(&update.id).is_some_and(is_new)
            })
            .map(|update| {
                let key = Key::of(&update.entity_type, &update.current);
                (update.id, key, self.entries[&update.id].key.clone(), self.followers(update.id))
            })
            .collect();
        // A new key can be one that another of these entries still has, so
        // they all give up their old ones first.
        for (id, ..) in &new_keys {
            self.leave_key(*id);
        }
        for (id, key, old, followers) in new_keys {
            // One whose key couldn't follow that of its principal is gone.
            let Some(entry) = self.entries.get(&id) else { continue };
            let entity_type = entry.entity_type.clone();
            let occupant = self.identity_map.get(&(entity_type.root, key.clone()));
            if occupant.is_some_and(|other| self.entries[other].state != EntityState::Deleted) {
                let conflict = identity_conflict(&entity_type, self.sensitive.then(|| key.values()));
                outcome = Err(Exception::invalid_operation(format!(
                    "The changes were saved, but an instance of entity type '{}' is no longer tracked, because the \
                     database generated a key for it that another instance has. See the inner exception for details.",
                    entity_type.name
                ))
                .with_inner(conflict));
                self.remove_entry(id);
                self.follow_values(&followers);
                continue;
            }
            self.enter_key(id, key);
            if let Err(error) = self.follow_key(id, &old, &followers) {
                outcome = Err(error);
            }
        }
        if !accept_all_changes {
            let _ = self.flush_links();
            return outcome;
        }

        for update in saved {
            let Some(entry) = self.entries.get_mut(&update.id) else { continue };
            if let Some((index, _)) = entry.temporary.first() {
                outcome = Err(not_returned(&update.entity_type, *index));
                continue;
            }
            // What was written is the new baseline, and nothing else: the
            // entity can have changed since, which the next save finds.
            if update.state == EntityState::Added {
                entry.original = update.current;
                entry.modified.clear();
            } else {
                for (index, value) in update.current.into_iter().enumerate() {
                    if update.modified.contains(index) {
                        entry.original[index] = value;
                        entry.modified.remove(index);
                    }
                }
            }
            // The application looked for changes meanwhile, but compared with
            // the old baseline. If the entity is borrowed, assume any change.
            if self.saving.get(&update.id) == Some(&true) {
                let updatable = &entry.entity_type.updatable;
                let mut changed = PropertySet::new();
                if entry.entity.detect_changes(&entry.original, &mut changed).is_err() {
                    changed.clone_from(updatable);
                }
                changed.iter().filter(|i| updatable.contains(*i)).for_each(|i| entry.modified.insert(i));
            }
            entry.not_accepted.clear();
            entry.state = if entry.modified.is_empty() { EntityState::Unchanged } else { EntityState::Modified };
            if let Some(other) = entry.shared {
                self.remove_entry(other);
            }
        }
        // The rows are written, so a borrowed entity is no reason to fail: its
        // navigations change when changes are looked for next.
        let _ = self.flush_links();
        outcome
    }

    /// Stops tracking an entity whose values are not known anymore.
    fn lose_entry(&mut self, id: u64) {
        if self.entries.contains_key(&id) {
            let followers = self.followers(id);
            self.remove_entry(id);
            self.follow_values(&followers);
        }
    }

    /// `ChangeTracker.AcceptAllChanges()`
    pub(crate) fn accept_all_changes(&mut self) -> Result<()> {
        if let Some(entry) = self.saving.keys().find_map(|id| self.entries.get(id)) {
            return Err(being_saved(&entry.entity_type));
        }
        let ids: Vec<_> = self.entries.keys().copied().collect();
        for id in ids {
            let Some(entry) = self.entries.get(&id) else { continue };
            match entry.state {
                EntityState::Deleted => self.remove_entry(id),
                EntityState::Added | EntityState::Modified => {
                    let current = if entry.state == EntityState::Added {
                        let current = entry.current_values()?;
                        let key = Key::of(&entry.entity_type, &current);
                        self.set_key(id, key)?;
                        current
                    } else {
                        entry.values_with_key()?
                    };
                    let entry = self.entries.get_mut(&id).expect("found above");
                    if let Some((index, _)) = entry.temporary.first() {
                        return Err(Exception::invalid_operation(format!(
                            "The property '{}.{}' has a temporary value while attempting to change the entity's state \
                             to 'Unchanged'. Either set a permanent value explicitly, or ensure that the database is \
                             configured to generate values for this property.",
                            entry.entity_type.name, entry.entity_type.properties[*index].name
                        )));
                    }
                    entry.original = current;
                    entry.modified.clear();
                    entry.not_accepted.clear();
                    entry.state = EntityState::Unchanged;
                    if let Some(other) = entry.shared {
                        self.remove_entry(other);
                    }
                }
                _ => {}
            }
        }
        self.flush_links()
    }
}

/// Copies values that the database generated to the entity.
fn copy_generated(entry: &mut Entry, update: &UpdateEntry, values: &mut [(usize, DbValue)]) -> Result<()> {
    let entity_type = &update.entity_type;
    let mut copied = Vec::with_capacity(values.len());
    for (index, value) in values {
        entity_type.convert_from_provider(*index, value)?;
        // A value that the application has set since the save started stays.
        // It is a change that the next save writes.
        if !entity_type.updatable.contains(*index) || entry.current_value(*index)? == update.current[*index] {
            copied.push((*index, &*value));
        }
    }
    entry.set_values(copied)
}

/// Owned entities are tracked with their owners, which have their keys.
pub(crate) fn owned_without_owner(name: &str) -> Exception {
    Exception::invalid_operation(format!(
        "The instance of the owned type '{name}' cannot be tracked, because no tracked entity owns it. Set it in the \
         navigation of its owner, and add the owner or let the context find the change."
    ))
}

fn null_key(entity_type: &EntityType, property: &Property) -> Exception {
    Exception::invalid_operation(format!(
        "Unable to track an entity of type '{}' because its primary key property '{}' is null.",
        entity_type.name, property.name
    ))
}

pub(super) fn being_saved(entity_type: &EntityType) -> Exception {
    Exception::invalid_operation(format!(
        "The state of an entity of type '{}' can't change while it is being saved. Wait until 'save_changes_async' has \
         finished.",
        entity_type.name
    ))
}

/// `LocalDetectChanges` for an entity that is stored.
pub(super) fn detect_entry_changes(entry: &mut Entry) -> Result<()> {
    if entry.state == EntityState::Deleted && entry.shared.is_some() {
        return Ok(());
    }
    let mut changed = PropertySet::new();
    entry.entity.detect_changes(&entry.original, &mut changed)?;
    if changed.is_empty() {
        return Ok(());
    }
    for index in changed.iter() {
        if entry.entity_type.key_set.contains(index) {
            return Err(key_read_only(&entry.entity_type, &entry.entity_type.properties[index]));
        }
        if entry.entity_type.mapped_discriminator().is_some_and(|(discriminator, _)| discriminator == index) {
            // CoreStrings.PropertyReadOnlyAfterSave
            return Err(Exception::invalid_operation(format!(
                "The property '{}.{}' is defined as read-only after it has been saved, but its value has been modified \
                 or marked as modified.",
                entry.entity_type.name, entry.entity_type.properties[index].name
            )));
        }
        // Values that the database computes aren't written.
        if entry.state != EntityState::Deleted && entry.entity_type.updatable.contains(index) {
            entry.modified.insert(index);
        }
    }
    if entry.state == EntityState::Unchanged && !entry.modified.is_empty() {
        entry.state = EntityState::Modified;
    }
    Ok(())
}
