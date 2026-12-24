//! `StateManager`: the tracked entities of a context and their states.
//! Follows `InternalEntityEntry`, `IdentityMap` and `ChangeDetector`.

use std::collections::BTreeMap;
use std::sync::Arc;

use hashbrown::HashMap;
use rustnet_system::{Exception, ExceptionKind, Guid, Result};

use crate::change_tracking::EntityState;
use crate::entity::{EntityCell, address_of};
use crate::errors::{identity_conflict, key_read_only};
use crate::metadata::{EntityType, Property};
use crate::property_set::PropertySet;
use crate::storage::{GeneratedValues, IDatabase, SaveResult, UpdateEntry};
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

    fn of(entity_type: &EntityType, values: &[DbValue]) -> Self {
        match entity_type.key[..] {
            [index] => Self::One(values[index].clone()),
            _ => Self::Many(entity_type.key_values(values)),
        }
    }

    /// Whether this is the key among the values of all properties.
    fn is_of(&self, entity_type: &EntityType, values: &[DbValue]) -> bool {
        entity_type.key.iter().map(|i| &values[*i]).eq(self.values())
    }

    fn values(&self) -> &[DbValue] {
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
    pub(crate) state: EntityState,
    pub(crate) original: Vec<DbValue>,
    pub(crate) modified: PropertySet,
    /// Values of key properties that the database will replace. The entity
    /// itself keeps the default value.
    temporary: Vec<(usize, DbValue)>,
    /// Values of an added entity that the database generated in a save that
    /// isn't accepted yet. If that save is repeated, it generates new ones.
    not_accepted: Vec<(usize, DbValue)>,
    key: Key,
    /// The entry with the same key when one is deleted and the other isn't.
    shared: Option<u64>,
}

impl Entry {
    pub(crate) fn temporary_value(&self, property: usize) -> Option<&DbValue> {
        self.temporary.iter().find(|(i, _)| *i == property).map(|(_, v)| v)
    }

    pub(crate) fn current_values(&self) -> Result<Vec<DbValue>> {
        let mut values = self.entity.values(self.entity_type.properties.len())?;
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

pub(crate) struct StateManager {
    /// By id; ids grow, so this is the order in which tracking started.
    entries: BTreeMap<u64, Entry>,
    by_address: HashMap<usize, u64>,
    /// By entity type and key. When two entries share a key, this has the one
    /// that isn't deleted.
    identity_map: HashMap<(usize, Key), u64>,
    /// The entries that the database is writing at the moment, and whether
    /// changes were looked for meanwhile.
    saving: HashMap<u64, bool>,
    next_id: u64,
    /// How many temporary values there were, by entity type and property.
    temporary_values: HashMap<(usize, usize), u64>,
    sensitive: bool,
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
    pub(crate) fn new(sensitive: bool) -> Self {
        Self {
            entries: BTreeMap::new(),
            by_address: HashMap::new(),
            identity_map: HashMap::new(),
            saving: HashMap::new(),
            next_id: 1,
            temporary_values: HashMap::new(),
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

    /// The tracked entity with a key.
    pub(crate) fn find_by_key(&self, entity_type: &EntityType, key: Key) -> Option<&Entry> {
        self.entries.get(self.identity_map.get(&(entity_type.index, key))?)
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
        self.entries.clear();
        self.by_address.clear();
        self.identity_map.clear();
    }

    /// `DbContext.Add`, `Attach` and `Update`: tracks the entity in `target`
    /// state, or as `Added` if its generated key isn't set.
    pub(crate) fn attach(
        &mut self,
        entity: Arc<dyn EntityCell>,
        entity_type: &Arc<EntityType>,
        target: EntityState,
        database: &dyn IDatabase,
    ) -> Result<()> {
        let mut target = target;
        if self.state_of(address_of(&entity)) == EntityState::Detached && target != EntityState::Added {
            for property in entity_type.key_properties().filter(|p| p.value_generated.for_add()) {
                if property.is_unset(&entity.value(property.index)?) {
                    target = EntityState::Added;
                }
            }
        }
        self.set_state(entity, entity_type, target, CurrentValues::Accept, database)
    }

    /// `DbContext.Remove`: an entity that was only added is forgotten.
    pub(crate) fn remove(
        &mut self,
        entity: Arc<dyn EntityCell>,
        entity_type: &Arc<EntityType>,
        database: &dyn IDatabase,
    ) -> Result<()> {
        let initial = self.state_of(address_of(&entity));
        if initial == EntityState::Detached {
            for property in entity_type.key_properties().filter(|p| p.value_generated.for_add()) {
                if property.is_unset(&entity.value(property.index)?) {
                    return Err(Exception::invalid_operation(format!(
                        "The entity of type '{}' cannot be deleted because its key property '{}' has no value, so it \
                         was never saved.",
                        entity_type.name, property.name
                    )));
                }
            }
            self.set_state(entity.clone(), entity_type, EntityState::Unchanged, CurrentValues::Accept, database)?;
        }
        let target = if initial == EntityState::Added { EntityState::Detached } else { EntityState::Deleted };
        self.set_state(entity, entity_type, target, CurrentValues::Reject, database)
    }

    /// `InternalEntityEntry.SetEntityState`
    pub(crate) fn set_state(
        &mut self,
        entity: Arc<dyn EntityCell>,
        entity_type: &Arc<EntityType>,
        state: EntityState,
        current: CurrentValues,
        database: &dyn IDatabase,
    ) -> Result<()> {
        let address = address_of(&entity);
        let Some(&id) = self.by_address.get(&address) else {
            return match state {
                EntityState::Detached => Ok(()),
                _ => self.start_tracking(entity, entity_type, state, database),
            };
        };
        self.check_not_saving(address)?;
        if state == EntityState::Detached {
            self.detach(address);
            return Ok(());
        }

        if self.entries[&id].state == EntityState::Added {
            self.detect_key_change(id)?;
        }
        let entry = self.entries.get_mut(&id).expect("by_address refers to entries");
        if state != EntityState::Added && entry.shared.is_some_and(|other| self.saving.contains_key(&other)) {
            return Err(being_saved(entity_type)); // the deletion that it would undo
        }
        let old = entry.state;
        if old == EntityState::Added && state != EntityState::Added && !entry.temporary.is_empty() {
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
            return Ok(());
        }
        match state {
            EntityState::Unchanged => {
                match (current, old) {
                    // An added entity has no other original values.
                    (CurrentValues::Accept, _) | (_, EntityState::Added) => entry.original = entry.values_with_key()?,
                    (CurrentValues::Reject, EntityState::Modified) => {
                        entry.entity.set_values(&mut entry.original.iter().enumerate())?;
                    }
                    _ => {}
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
        Ok(())
    }

    fn start_tracking(
        &mut self,
        entity: Arc<dyn EntityCell>,
        entity_type: &Arc<EntityType>,
        state: EntityState,
        database: &dyn IDatabase,
    ) -> Result<()> {
        if entity_type.is_keyless() {
            // CoreStrings.KeylessTypeTracked
            return Err(Exception::invalid_operation(format!(
                "Unable to track an instance of type '{}' because it does not have a primary key. Only entity types \
                 with a primary key may be tracked.",
                entity_type.name
            )));
        }
        let mut original = entity.values(entity_type.properties.len())?;
        let mut temporary = Vec::new();
        let mut generated = Vec::new();
        for property in entity_type.key_properties() {
            let index = property.index;
            if state == EntityState::Added && property.value_generated.for_add() && property.is_unset(&original[index])
            {
                let (value, is_temporary) = self.generate(entity_type, property, database)?;
                original[index] = value.clone();
                if is_temporary { &mut temporary } else { &mut generated }.push((index, value));
            } else if original[index].is_null() {
                return Err(null_key(entity_type, property));
            }
        }
        let key = Key::of(entity_type, &original);
        self.check_identity(entity_type, &key, state)?;
        if !generated.is_empty() {
            entity.set_values(&mut generated.iter().map(|(i, v)| (*i, v)))?;
        }
        let modified =
            if state == EntityState::Modified { entity_type.updatable.clone() } else { PropertySet::default() };
        self.insert(Entry {
            entity,
            entity_type: entity_type.clone(),
            state,
            original,
            modified,
            temporary,
            not_accepted: Vec::new(),
            key,
            shared: None,
        });
        Ok(())
    }

    /// Tracks a row that was read from the database, unless its key is
    /// tracked already: `new_entity` isn't called then, and the tracked
    /// instance keeps its values.
    pub(crate) fn track_row(
        &mut self,
        entity_type: &Arc<EntityType>,
        row: Vec<DbValue>,
        new_entity: impl FnOnce(&[DbValue]) -> Result<Arc<dyn EntityCell>>,
    ) -> Result<Arc<dyn EntityCell>> {
        // A view can have rows without a key, which would all be one entity.
        if let Some(property) = entity_type.key_properties().find(|p| row[p.index()].is_null()) {
            return Err(null_key(entity_type, property));
        }
        let key = Key::of(entity_type, &row);
        if let Some(id) = self.identity_map.get(&(entity_type.index, key.clone())) {
            return Ok(self.entries[id].entity.clone());
        }
        let entity = new_entity(&row)?;
        self.insert(Entry {
            entity: entity.clone(),
            entity_type: entity_type.clone(),
            state: EntityState::Unchanged,
            original: row,
            modified: PropertySet::default(),
            temporary: Vec::new(),
            not_accepted: Vec::new(),
            key,
            shared: None,
        });
        Ok(entity)
    }

    /// Fails if the key belongs to another entity. A deleted entity and an
    /// added one can have the same key: the row is replaced. Any other entity
    /// stands for the row itself, so it can only take the place of a deleted
    /// one.
    fn check_identity(&self, entity_type: &EntityType, key: &Key, state: EntityState) -> Result<()> {
        if let Some(id) = self.identity_map.get(&(entity_type.index, key.clone())) {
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
    fn insert(&mut self, mut entry: Entry) {
        let id = self.next_id;
        self.next_id += 1;
        self.by_address.insert(address_of(&entry.entity), id);
        let slot = (entry.entity_type.index, entry.key.clone());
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
    }

    /// The value for a key property that isn't set, and whether it is
    /// temporary.
    fn generate(
        &mut self,
        entity_type: &EntityType,
        property: &Property,
        database: &dyn IDatabase,
    ) -> Result<(DbValue, bool)> {
        if let Some(value) = database.generate_value(entity_type, property)? {
            return Ok((value, false));
        }
        if property.db_type == DbType::Guid {
            return Ok((DbValue::Guid(Guid::create_version7()), false));
        }
        if !property.db_type.is_integer() {
            return Err(Exception::not_supported(format!(
                "The property '{}.{}' does not have a value set and no value generator is available for properties of \
                 type '{}'. Set a value for the property before adding the entity.",
                entity_type.name,
                property.name,
                property.db_type.type_name()
            )));
        }
        let count = self.temporary_values.entry((entity_type.index, property.index)).or_default();
        let value = property.db_type.temporary_value(*count + 1).ok_or_else(|| {
            Exception::of_kind(
                ExceptionKind::OverflowException,
                format!(
                    "There are no temporary values of type '{}' left for the property '{}.{}'. Save the changes in \
                     smaller batches, with a new context for each.",
                    property.db_type.type_name(),
                    entity_type.name,
                    property.name
                ),
            )
        })?;
        *count += 1;
        Ok((value, true))
    }

    pub(crate) fn detach(&mut self, entity: usize) {
        if let Some(&id) = self.by_address.get(&entity) {
            self.remove_entry(id);
        }
    }

    fn remove_entry(&mut self, id: u64) {
        let Some(entry) = self.entries.remove(&id) else { return };
        self.by_address.remove(&address_of(&entry.entity));
        let slot = (entry.entity_type.index, entry.key);
        if let Some(other) = entry.shared {
            self.entries.get_mut(&other).expect("shared refers to entries").shared = None;
            self.identity_map.insert(slot, other);
        } else if self.identity_map.get(&slot) == Some(&id) {
            self.identity_map.remove(&slot);
        }
    }

    /// `ChangeDetector.DetectChanges`: compares every entity with its original
    /// values.
    pub(crate) fn detect_changes(&mut self) -> Result<()> {
        self.saving.values_mut().for_each(|detected| *detected = true);
        let mut added = Vec::new();
        for (id, entry) in &mut self.entries {
            match entry.state {
                EntityState::Added => added.push(*id),
                _ => detect_entry_changes(entry)?,
            }
        }
        added.into_iter().try_for_each(|id| self.detect_key_change(id))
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
        let entry = &self.entries[&id];
        entity.set_values(&mut values.iter().copied().filter(|(i, v)| entry.temporary_value(*i) != Some(*v)))?;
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
        if let Some(detected) = self.by_address.get(&entity).and_then(|id| self.saving.get_mut(id)) {
            *detected = true;
        }
        match self.by_address.get(&entity) {
            Some(&id) if self.entries[&id].state == EntityState::Added => self.detect_key_change(id),
            Some(id) => detect_entry_changes(self.entries.get_mut(id).expect("by_address refers to entries")),
            None => Ok(()),
        }
    }

    /// The key of an added entity can still change, because it isn't stored
    /// yet. That also replaces a temporary value.
    fn detect_key_change(&mut self, id: u64) -> Result<()> {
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
                None => entry.entity.value(property.index)?,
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
        if self.check_new_key(id, &key)? {
            self.leave_key(id);
            self.enter_key(id, key);
        }
        Ok(())
    }

    /// Takes an entry out of the identity map; [`enter_key`](Self::enter_key)
    /// must follow. The id stays.
    fn leave_key(&mut self, id: u64) {
        let entry = self.entries.get_mut(&id).expect("called with ids of entries");
        let slot = (entry.entity_type.index, entry.key.clone());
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
            let position = entry.entity_type.key.iter().position(|i| i == index).expect("temporary values are keys");
            key.values()[position] == *value
        });
        for (position, index) in entry.entity_type.key.iter().enumerate() {
            entry.original[*index] = key.values()[position].clone();
        }
        entry.key = key.clone();
        if let Some(other) = self.identity_map.insert((entry.entity_type.index, key), id) {
            entry.shared = Some(other);
            self.entries.get_mut(&other).expect("identity_map refers to entries").shared = Some(id);
        }
    }

    /// `GetEntriesToSave`. The entries count as being saved until
    /// [`end_save`](Self::end_save).
    pub(crate) fn entries_to_save(&mut self) -> Result<Vec<UpdateEntry>> {
        // Read every entity once: it can change at any time, and the key, the
        // values that are written and the new baseline must agree.
        let mut changed = Vec::new();
        for (id, entry) in &self.entries {
            changed.push(match entry.state {
                EntityState::Unchanged => continue,
                // A deleted entity is identified by what was read; its
                // current values don't matter.
                EntityState::Deleted => (*id, entry.original.clone()),
                EntityState::Added => (*id, entry.current_values()?),
                _ => (*id, entry.values_with_key()?),
            });
        }
        for (id, current) in &changed {
            // Usually detected already, unless that is turned off.
            let entry = &self.entries[id];
            if !entry.key.is_of(&entry.entity_type, current) {
                let key = Key::of(&entry.entity_type, current);
                self.set_key(*id, key)?;
            }
        }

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
                replaced: entry.shared.map(|other| self.entries[&other].original.clone()),
                current,
            };
            if entry.entity_type.properties.iter().any(|p| update.is_store_generated(p)) {
                // Find out now, and not when the row is written, that the
                // generated values can't be copied to the entity.
                entry.entity.check_writable()?;
            }
            entries.push(update);
        }
        self.saving.reserve(entries.len());
        for update in &entries {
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
        // An entry is missing if `ChangeTracker.Clear()` was called meanwhile.
        let mut outcome = Ok(());
        let mut lost = Vec::new();
        for GeneratedValues { entry: position, mut values } in result.generated_values {
            let Some(update) = saved.get_mut(position) else { continue };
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
            for (index, value) in values {
                // It is part of the new baseline too.
                update.modified.insert(index);
                update.current[index] = value.clone();
                if update.state == EntityState::Added {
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
        lost.into_iter().for_each(|id| self.remove_entry(id));

        let new_keys: Vec<_> = saved
            .iter()
            .filter(|update| {
                let is_new = |entry: &Entry| !entry.key.is_of(&update.entity_type, &update.current);
                update.state == EntityState::Added && self.entries.get(&update.id).is_some_and(is_new)
            })
            .map(|update| (update.id, Key::of(&update.entity_type, &update.current)))
            .collect();
        // A new key can be one that another of these entries still has, so
        // they all give up their old ones first.
        for (id, _) in &new_keys {
            self.leave_key(*id);
        }
        for (id, key) in new_keys {
            let entity_type = self.entries[&id].entity_type.clone();
            let occupant = self.identity_map.get(&(entity_type.index, key.clone()));
            if occupant.is_some_and(|other| self.entries[other].state != EntityState::Deleted) {
                let conflict = identity_conflict(&entity_type, self.sensitive.then(|| key.values()));
                outcome = Err(Exception::invalid_operation(format!(
                    "The changes were saved, but an instance of entity type '{}' is no longer tracked, because the \
                     database generated a key for it that another instance has. See the inner exception for details.",
                    entity_type.name
                ))
                .with_inner(conflict));
                self.remove_entry(id);
                continue;
            }
            self.enter_key(id, key);
        }
        if !accept_all_changes {
            return outcome;
        }

        for update in saved {
            let Some(entry) = self.entries.get_mut(&update.id) else { continue };
            if let Some((index, _)) = entry.temporary.first() {
                outcome = Err(Exception::invalid_operation(format!(
                    "The database didn't return the value it generated for the property '{}.{}'.",
                    update.entity_type.name, update.entity_type.properties[*index].name
                )));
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
        outcome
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
        Ok(())
    }
}

/// Copies values that the database generated to the entity.
fn copy_generated(entry: &Entry, update: &UpdateEntry, values: &mut [(usize, DbValue)]) -> Result<()> {
    let entity_type = &update.entity_type;
    let mut copied = Vec::with_capacity(values.len());
    for (index, value) in values {
        entity_type.normalize(*index, value)?;
        // A value that the application has set since the save started stays.
        // It is a change that the next save writes.
        if !entity_type.updatable.contains(*index) || entry.entity.value(*index)? == update.current[*index] {
            copied.push((*index, &*value));
        }
    }
    entry.entity.set_values(&mut copied.into_iter())
}

fn null_key(entity_type: &EntityType, property: &Property) -> Exception {
    Exception::invalid_operation(format!(
        "Unable to track an entity of type '{}' because its primary key property '{}' is null.",
        entity_type.name, property.name
    ))
}

fn being_saved(entity_type: &EntityType) -> Exception {
    Exception::invalid_operation(format!(
        "The state of an entity of type '{}' can't change while it is being saved. Wait until 'save_changes_async' has \
         finished.",
        entity_type.name
    ))
}

/// `LocalDetectChanges` for an entity that is stored.
fn detect_entry_changes(entry: &mut Entry) -> Result<()> {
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
