//! Keeps foreign keys and navigations consistent: `NavigationFixer`,
//! `KeyPropagator`, the navigation part of `ChangeDetector`,
//! `EntityGraphAttacher` and `StateManager.CascadeDelete`.
//!
//! The foreign key values are what counts. A change of a navigation becomes a
//! change of a foreign key, and all navigations then follow from the foreign
//! keys: `post.blog` is the tracked blog with the key `post.blog_id`, and
//! `blog.posts` has the tracked posts with that foreign key.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::{Deref, DerefMut};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use hashbrown::{HashMap, HashSet};
use rustnet_system::{Exception, Result};

use super::state_manager::{Entry, Key, StateManager, being_saved, detect_entry_changes};
use crate::change_tracking::EntityState;
use crate::entity::{BORROW_TIMEOUT, ChangedNavigation, EntityCell, address_of};
use crate::errors::{format_values, identity_conflict, key_read_only};
use crate::metadata::{DeleteBehavior, EntityType, ForeignKey, Model, Navigation};
use crate::navigation::{AnyTracked, LinkChange, Snapshot, break_cycles};
use crate::property_set::PropertySet;
use crate::value::DbValue;

/// How long to wait for a borrowed entity if its navigations can change later.
pub(super) const BRIEFLY: Duration = Duration::from_millis(10);

/// The relationships of an [`Entry`]. Takes no space for an entity that can't
/// have any.
#[derive(Default)]
pub(crate) struct Links(Option<Box<LinkState>>);

impl Deref for Links {
    type Target = LinkState;

    fn deref(&self) -> &LinkState {
        static NONE: LazyLock<LinkState> = LazyLock::new(LinkState::default);
        self.0.as_deref().unwrap_or_else(|| &NONE)
    }
}

impl DerefMut for Links {
    fn deref_mut(&mut self) -> &mut LinkState {
        self.0.get_or_insert_default()
    }
}

#[derive(Default)]
pub(crate) struct LinkState {
    /// The principal's key, or `None` for null, as it was when changes were
    /// last looked for. By the position of the foreign key.
    foreign_keys: Box<[Option<Key>]>,
    /// The relationships that ended although their foreign key can't be null.
    /// .NET calls that a conceptual null.
    severed: PropertySet,
    navigations: Box<[Snapshot]>,
    /// The navigations that were read completely.
    loaded: PropertySet,
    /// Whether the entity is deleted because of a relationship, and not by the
    /// application. Another principal can still take it over.
    pub(super) is_cascaded: bool,
}

impl Links {
    pub(super) fn new(entity_type: &EntityType) -> Self {
        if !entity_type.has_relationships() {
            return Self::default();
        }
        Self(Some(Box::new(LinkState {
            foreign_keys: vec![None; entity_type.foreign_keys.len()].into(),
            navigations: snapshots(entity_type),
            ..LinkState::default()
        })))
    }
}

/// Of an entity whose navigations are empty.
pub(super) fn snapshots(entity_type: &EntityType) -> Box<[Snapshot]> {
    entity_type.navigations.iter().map(|n| Snapshot::new(n.is_collection)).collect()
}

impl LinkState {
    pub(crate) fn is_loaded(&self, navigation: usize) -> bool {
        // A reference that has a value was read.
        self.loaded.contains(navigation)
            || matches!(self.navigations[navigation], Snapshot::Reference(address) if address != 0)
    }

    pub(crate) fn set_loaded(&mut self, navigation: usize, is_loaded: bool) {
        if is_loaded { self.loaded.insert(navigation) } else { self.loaded.remove(navigation) }
    }

    /// The key of the principal, unless the relationship has ended.
    pub(crate) fn foreign_key(&self, foreign_key: &ForeignKey) -> Option<&Key> {
        self.foreign_keys[foreign_key.position].as_ref().filter(|_| !self.severed.contains(foreign_key.position))
    }
}

/// What the state manager knows about relationships as a whole.
#[derive(Default)]
pub(super) struct Relationships {
    /// The entries with a foreign key value, by foreign key: `DependentsMap`.
    /// Ids grow, so they are in the order of tracking.
    dependents: HashMap<(usize, Key), BTreeSet<u64>>,
    /// Changes of navigations that are not made yet. They stay here when an
    /// entity is borrowed.
    waiting: Vec<WaitingChange>,
    /// Entries whose relationship has ended, to see if they must be deleted.
    orphans: Vec<u64>,
}

struct WaitingChange {
    owner: Arc<dyn EntityCell>,
    navigation: usize,
    change: LinkChange,
}

/// The states for new entities that are found in navigations.
#[derive(Clone, Copy)]
pub(crate) struct GraphStates {
    /// For an entity with a key that the application sets.
    pub(crate) target: EntityState,
    /// For an entity that has a key already, although one would be generated.
    pub(crate) generated_key_set: EntityState,
}

impl GraphStates {
    /// `DbContext.Add`, `Attach` and `Update`
    pub(crate) fn all(state: EntityState) -> Self {
        Self { target: state, generated_key_set: state }
    }

    /// `ChangeDetector`: an entity that has a generated key is stored already.
    const DETECTED: Self = Self { target: EntityState::Added, generated_key_set: EntityState::Modified };
}

/// A navigation that the application has changed.
struct NavigationChange {
    owner: u64,
    navigation: usize,
    entities: Vec<Arc<dyn EntityCell>>,
}

/// An entity that isn't tracked yet, and the entry and the navigation that it
/// was found in.
struct Found {
    entity: Arc<dyn EntityCell>,
    entity_type: Arc<EntityType>,
    from: Option<(u64, usize)>,
}

/// The values of key properties that a new entity gets from its principal, and
/// whether they are temporary.
pub(super) type Inherited = Vec<(usize, DbValue, bool)>;

impl Relationships {
    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }
}

impl StateManager {
    // ----- Lookups

    fn type_of(&self, index: usize) -> &Arc<EntityType> {
        &self.model.entity_types()[index]
    }

    /// The type of an entity that was found in a navigation.
    fn type_in(&self, navigation: &Navigation, entity: &Arc<dyn EntityCell>) -> &Arc<EntityType> {
        self.model.type_of(&**entity, self.type_of(navigation.target_entity_type()))
    }

    fn id_of(&self, entity: &Arc<dyn EntityCell>) -> Option<u64> {
        self.by_address.get(&address_of(entity)).copied()
    }

    fn principal(&self, foreign_key: &ForeignKey, key: &Key) -> Option<u64> {
        let id = *self.identity_map.get(&(foreign_key.principal, key.clone()))?;
        // The key can belong to an entity of another type in the hierarchy.
        foreign_key.has_principal(&self.entries[&id].entity_type).then_some(id)
    }

    /// The entry that a tracked entity refers to.
    pub(super) fn principal_of(&self, entry: &Entry, foreign_key: &ForeignKey) -> Option<u64> {
        self.principal(foreign_key, entry.links.foreign_key(foreign_key)?)
    }

    /// `GetDependents`
    fn dependents(&self, foreign_key: &ForeignKey, key: &Key) -> Vec<u64> {
        let ids = self.relationships.dependents.get(&(foreign_key.index, key.clone()));
        ids.map_or_else(Vec::new, |ids| ids.iter().copied().collect())
    }

    /// The value of a foreign key now, with temporary values.
    fn current_foreign_key(entry: &Entry, foreign_key: &ForeignKey) -> Result<Option<Key>> {
        let mut values = Vec::with_capacity(foreign_key.properties.len());
        for index in &foreign_key.properties {
            let value = entry.current_value(*index)?;
            if value.is_null() {
                return Ok(None);
            }
            values.push(value);
        }
        Ok(Some(Key::new(values)))
    }

    // ----- Bookkeeping

    /// Remembers the foreign key value of an entry.
    fn register(&mut self, id: u64, foreign_key: &ForeignKey, key: Option<Key>) {
        self.unregister(id, foreign_key);
        if let Some(key) = &key {
            self.relationships.dependents.entry((foreign_key.index, key.clone())).or_default().insert(id);
        }
        if let Some(entry) = self.entries.get_mut(&id) {
            if let Some(navigation) = foreign_key.dependent_navigation {
                if entry.links.foreign_keys[foreign_key.position] != key {
                    entry.links.set_loaded(navigation, false);
                }
            }
            entry.links.foreign_keys[foreign_key.position] = key;
            entry.links.severed.remove(foreign_key.position);
        }
    }

    fn unregister(&mut self, id: u64, foreign_key: &ForeignKey) {
        let key = self.entries.get(&id).and_then(|e| e.links.foreign_keys[foreign_key.position].clone());
        let Some(key) = key else { return };
        if let hashbrown::hash_map::Entry::Occupied(mut ids) =
            self.relationships.dependents.entry((foreign_key.index, key))
        {
            ids.get_mut().remove(&id);
            if ids.get().is_empty() {
                ids.remove();
            }
        }
    }

    fn change_link(&mut self, owner: u64, navigation: Option<usize>, target: u64, is_added: bool) {
        let (Some(navigation), Some(owner), Some(target)) =
            (navigation, self.entries.get(&owner), self.entries.get(&target))
        else {
            return;
        };
        if !owner.entity_type.has_navigation(&owner.entity_type.navigations[navigation]) {
            return; // it replaces an entity of another type
        }
        let change = LinkChange { target: target.entity.clone(), is_added };
        self.relationships.waiting.push(WaitingChange { owner: owner.entity.clone(), navigation, change });
    }

    /// Sets the navigations of both sides, or removes them.
    fn change_links(&mut self, dependent: u64, foreign_key: &ForeignKey, principal: u64, is_added: bool) {
        self.change_link(dependent, foreign_key.dependent_navigation, principal, is_added);
        self.change_link(principal, foreign_key.principal_navigation, dependent, is_added);
    }

    /// Writes the changes of navigations to the entities. What can't be written
    /// because an entity is borrowed is tried again next time.
    pub(crate) fn flush_links(&mut self) -> Result<()> {
        self.flush_links_within(BORROW_TIMEOUT)
    }

    /// `wait` is for all entities that are borrowed together.
    pub(super) fn flush_links_within(&mut self, mut wait: Duration) -> Result<()> {
        if self.relationships.waiting.is_empty() {
            return Ok(());
        }
        let mut waiting = std::mem::take(&mut self.relationships.waiting);
        // Stable, so the changes of one navigation stay in order.
        waiting.sort_by_key(|w| (address_of(&w.owner), w.navigation));
        let mut outcome = Ok(());
        let mut waiting = waiting.into_iter().peekable();
        while let Some(WaitingChange { owner, navigation, change }) = waiting.next() {
            let mut changes = vec![change];
            while let Some(next) =
                waiting.next_if(|w| w.navigation == navigation && address_of(&w.owner) == address_of(&owner))
            {
                changes.push(next.change);
            }
            let entry = self.by_address.get(&address_of(&owner)).and_then(|id| self.entries.get_mut(id));
            let snapshot = entry.map(|e| &mut e.links.navigations[navigation]);
            if snapshot.is_none() {
                // It only gives up links, so that it isn't part of a circle
                // that nothing frees.
                changes.retain(|c| !c.is_added);
            }
            if let Err(error) = owner.apply_links(navigation, &changes, snapshot, wait) {
                if outcome.is_ok() {
                    outcome = Err(error);
                }
                // Wait once, and not for each of many entities.
                wait = Duration::ZERO;
                let again =
                    changes.into_iter().map(|change| WaitingChange { owner: owner.clone(), navigation, change });
                self.relationships.waiting.extend(again);
            }
        }
        outcome
    }

    /// Takes an entry out of all relationships. It keeps its own navigations,
    /// but tracked entities no longer refer to it: a navigation of a tracked
    /// entity has only tracked entities.
    pub(super) fn leave_relationships(&mut self, id: u64) {
        let Some(entry) = self.entries.get(&id) else { return };
        let entity_type = entry.entity_type.clone();
        if !entity_type.has_relationships() {
            return;
        }
        let key = entry.key.clone();
        for foreign_key in entity_type.own_foreign_keys() {
            if foreign_key.principal_navigation.is_some() {
                let principal = self.entries[&id].links.foreign_keys[foreign_key.position].as_ref();
                let principal = principal.and_then(|key| self.principal(foreign_key, key));
                // A deleted entity and the one that replaces it share a key.
                let replaced = principal.and_then(|p| self.entries[&p].shared);
                for principal in principal.into_iter().chain(replaced) {
                    self.change_link(principal, foreign_key.principal_navigation, id, false);
                }
            }
            self.unregister(id, foreign_key);
        }
        for foreign_key in &entity_type.referencing_foreign_keys {
            if foreign_key.dependent_navigation.is_some() {
                for dependent in self.dependents(foreign_key, &key) {
                    self.change_link(dependent, foreign_key.dependent_navigation, id, false);
                }
            }
        }
    }

    // ----- Tracking

    /// `InitialFixup` for rows that a query has read: their foreign keys say
    /// what they refer to.
    pub(crate) fn link_rows(&mut self, ids: &[u64]) {
        self.link_new_principals(ids);
        for id in ids {
            let Some(entry) = self.entries.get(id) else { continue };
            for foreign_key in entry.entity_type.clone().own_foreign_keys() {
                let original = &self.entries[id].original;
                let values: Vec<_> = foreign_key.properties.iter().map(|p| original[*p].clone()).collect();
                let key = values.iter().all(|v| !v.is_null()).then(|| Key::new(values));
                self.follow_value(*id, foreign_key, key);
            }
        }
        // The rows are read, and the application can still hold a guard of an
        // entity whose key the query has.
        let _ = self.flush_links_within(BRIEFLY);
    }

    /// Links the entities that are tracked already and refer to new ones.
    fn link_new_principals(&mut self, ids: &[u64]) {
        for id in ids {
            let Some(entry) = self.entries.get(id) else { continue };
            let (entity_type, key) = (entry.entity_type.clone(), entry.key.clone());
            for foreign_key in &entity_type.referencing_foreign_keys {
                for dependent in self.dependents(foreign_key, &key) {
                    if self.entries[&dependent].state != EntityState::Deleted {
                        self.change_links(dependent, foreign_key, *id, true);
                    }
                }
            }
        }
    }

    /// The navigations follow a foreign key value that is set already.
    fn follow_value(&mut self, id: u64, foreign_key: &ForeignKey, key: Option<Key>) {
        let old = self.principal_of(&self.entries[&id], foreign_key);
        let new = key.as_ref().and_then(|key| self.principal(foreign_key, key));
        if old != new {
            if let Some(old) = old {
                self.change_links(id, foreign_key, old, false);
            }
        }
        self.register(id, foreign_key, key);
        if let Some(new) = new {
            self.change_links(id, foreign_key, new, true);
        }
    }

    /// `EntityGraphAttacher.AttachGraph`: tracks an entity and all others that
    /// can be reached through navigations and aren't tracked yet. Adds their ids
    /// to `ids`. The relationships are left to
    /// [`detect_relationships`](Self::detect_relationships).
    ///
    /// `from` is the entry and the navigation that the entity was found in. The
    /// `ids` from `first_new` on are those of entities that weren't tracked before.
    pub(super) fn track_graph(
        &mut self,
        entity: Arc<dyn EntityCell>,
        entity_type: &Arc<EntityType>,
        states: GraphStates,
        from: Option<(u64, usize)>,
        ids: &mut Vec<u64>,
        first_new: usize,
    ) -> Result<()> {
        // The last one is next, and principals go before their dependents,
        // because a key can have a foreign key in it.
        let mut stack = vec![Found { entity, entity_type: entity_type.clone(), from }];
        // Entities that wait for their principals.
        let mut visited = HashSet::new();
        while let Some(Found { entity, entity_type, from }) = stack.pop() {
            if self.id_of(&entity).is_some() {
                continue;
            }
            let empty = snapshots(&entity_type);
            let navigations = if empty.is_empty() { Vec::new() } else { entity.changed_navigations(&empty)? };
            if visited.insert(address_of(&entity)) {
                let principals = navigations.iter().filter(|(n, _)| entity_type.navigations[*n].is_on_dependent);
                let principals: Vec<_> =
                    principals.flat_map(|(n, targets)| self.untracked(&entity_type, *n, targets, None)).collect();
                if !principals.is_empty() {
                    stack.push(Found { entity, entity_type, from });
                    stack.extend(principals);
                    continue;
                }
            }
            let inherited = self.inherited_key(&entity_type, &navigations, from);
            let owner = self.owner_in_graph(&entity_type, &navigations, from, ids.get(first_new));
            let state = self.state_in_graph(&entity, &entity_type, states, &inherited, owner)?;
            let id = self.start_tracking(entity, &entity_type, state, &inherited)?;
            ids.push(id);
            for (navigation, targets) in navigations.iter().rev() {
                stack.extend(self.untracked(&entity_type, *navigation, targets, Some((id, *navigation))));
            }
        }
        Ok(())
    }

    /// The entities of a navigation that aren't tracked yet, the first one last.
    fn untracked(
        &self,
        entity_type: &EntityType,
        navigation: usize,
        targets: &[Arc<dyn EntityCell>],
        from: Option<(u64, usize)>,
    ) -> Vec<Found> {
        let navigation = &entity_type.navigations[navigation];
        let new = targets.iter().rev().filter(|t| self.id_of(t).is_none());
        new.map(|t| Found { entity: t.clone(), entity_type: self.type_in(navigation, t).clone(), from }).collect()
    }

    /// The state of the owner of an entity that is about to be tracked, and
    /// whether it was found together with it. `first_new` is the first entry that
    /// was.
    fn owner_in_graph(
        &self,
        entity_type: &EntityType,
        navigations: &[ChangedNavigation],
        from: Option<(u64, usize)>,
        first_new: Option<&u64>,
    ) -> Option<(EntityState, bool)> {
        let owner = self.principal_in_graph(entity_type.ownership()?, navigations, from)?;
        // Ids grow.
        Some((self.entries[&owner].state, first_new.is_some_and(|first| owner >= *first)))
    }

    /// `EntityGraphAttacher.PaintAction` with `IsKeySet`. `owner` is the result
    /// of [`owner_in_graph`](Self::owner_in_graph).
    pub(super) fn state_in_graph(
        &self,
        entity: &Arc<dyn EntityCell>,
        entity_type: &EntityType,
        states: GraphStates,
        inherited: &Inherited,
        owner: Option<(EntityState, bool)>,
    ) -> Result<EntityState> {
        let mut is_generated = false;
        if let Some((EntityState::Added, _)) = owner {
            return Ok(EntityState::Added); // nothing of it is stored
        }
        // The key of a stored owner says nothing about its parts.
        let ownership = entity_type.ownership().filter(|_| owner.is_some());
        let is_of_owner = |index: usize| ownership.is_some_and(|fk| fk.properties.contains(&index));
        if let Some((state, true)) = owner {
            // Without a key of its own, it is what its owner is.
            if entity_type.key_properties().all(|p| is_of_owner(p.index)) {
                return Ok(state);
            }
        }
        for property in entity_type.key_properties().filter(|p| !is_of_owner(p.index)) {
            let index = property.index;
            if property.value_generated.for_add() || property.is_foreign_key {
                let value = entity_type.value_of(&**entity, index)?;
                let gets_another = || inherited.iter().any(|(i, new, _)| *i == index && *new != value);
                if property.is_unset(&value) && (gets_another() || self.generated_key(entity_type, index).is_some()) {
                    return Ok(EntityState::Added);
                }
            }
            is_generated |= property.value_generated.for_add();
        }
        Ok(if is_generated { states.generated_key_set } else { states.target })
    }

    /// The entity type and property that the value of a property is generated
    /// for: its own, or those that it refers to. Without one, zero can be a
    /// real key.
    pub(super) fn generated_key(&self, entity_type: &EntityType, property: usize) -> Option<(usize, usize)> {
        let mut waiting = vec![(entity_type.position, property)];
        let mut visited = HashSet::new();
        while let Some((entity_type, property)) = waiting.pop() {
            if !visited.insert((entity_type, property)) {
                continue;
            }
            let entity_type = self.type_of(entity_type);
            if entity_type.properties[property].value_generated.for_add() {
                return Some((entity_type.root, property));
            }
            for foreign_key in entity_type.own_foreign_keys() {
                let pairs = foreign_key.properties.iter().zip(&foreign_key.principal_properties);
                let targets = pairs.filter(|(p, _)| **p == property);
                waiting.extend(targets.map(|(_, target)| (foreign_key.principal_type, *target)));
            }
        }
        None
    }

    /// `KeyPropagator`: the parts of a new entity's key that are foreign keys.
    pub(super) fn inherited_key(
        &self,
        entity_type: &EntityType,
        navigations: &[ChangedNavigation],
        from: Option<(u64, usize)>,
    ) -> Inherited {
        let mut inherited = Inherited::new();
        for foreign_key in entity_type.own_foreign_keys() {
            if !foreign_key.properties.iter().any(|p| entity_type.key_set.contains(*p)) {
                continue;
            }
            let Some(principal) = self.principal_in_graph(foreign_key, navigations, from) else { continue };
            for (index, value, is_temporary) in self.values_from(foreign_key, principal) {
                if entity_type.key_set.contains(index) && inherited.iter().all(|(i, ..)| *i != index) {
                    inherited.push((index, value, is_temporary));
                }
            }
        }
        inherited
    }

    /// The tracked principal of an entity that isn't tracked yet.
    fn principal_in_graph(
        &self,
        foreign_key: &ForeignKey,
        navigations: &[ChangedNavigation],
        from: Option<(u64, usize)>,
    ) -> Option<u64> {
        let own = navigations.iter().find(|(n, _)| Some(*n) == foreign_key.dependent_navigation);
        let own = own.and_then(|(_, targets)| self.id_of(targets.first()?));
        own.or_else(|| {
            let (principal, navigation) = from?;
            let navigation = &self.entries[&principal].entity_type.navigations[navigation];
            let is_found = !navigation.is_on_dependent && navigation.foreign_key.index == foreign_key.index;
            is_found.then_some(principal)
        })
    }

    /// The foreign key values that refer to a principal, and whether they are
    /// temporary.
    fn values_from(&self, foreign_key: &ForeignKey, principal: u64) -> Inherited {
        let entry = &self.entries[&principal];
        let targets = foreign_key.properties.iter().zip(&foreign_key.principal_properties);
        let values = targets.zip(entry.key.values());
        values.map(|((index, key), value)| (*index, value.clone(), entry.temporary_value(*key).is_some())).collect()
    }

    // ----- Changes

    /// Finds the entities whose relationships have changed among `ids`, and
    /// makes foreign keys and navigations agree again. The first
    /// `tracked_before` of the ids aren't new.
    pub(crate) fn detect_relationships(&mut self, ids: Vec<u64>, tracked_before: usize) -> Result<()> {
        let outcome = self.relate(ids, tracked_before);
        self.flush_links().and(outcome)
    }

    /// Like [`detect_relationships`](Self::detect_relationships), but the changes
    /// of navigations are still waiting then.
    pub(super) fn relate(&mut self, mut ids: Vec<u64>, tracked_before: usize) -> Result<()> {
        // Navigations are compared with their snapshots, so they must be up to
        // date first.
        if let Err(error) = self.flush_links() {
            ids.split_off(tracked_before).into_iter().for_each(|id| self.remove_entry(id));
            return Err(error);
        }
        let (changes, new) = match self.changed_navigations(&mut ids, tracked_before) {
            Ok(changes) => {
                // One that another entity has replaced can be gone.
                let is_tracked = |id: &u64| self.entries.contains_key(id);
                let new: HashSet<u64> = ids[tracked_before..].iter().copied().filter(is_tracked).collect();
                ids.retain(is_tracked);
                (changes.into_iter().filter(|c| is_tracked(&c.owner)).collect::<Vec<_>>(), new)
            }
            Err(error) => {
                // Nothing is linked to the new ones yet.
                for id in ids.split_off(tracked_before) {
                    self.remove_entry(id);
                }
                let _ = self.flush_links();
                return Err(error);
            }
        };

        // What the changes of navigations mean for foreign keys.
        let mut assigned: BTreeMap<(u64, usize), (Arc<ForeignKey>, u64, bool)> = BTreeMap::new();
        let mut ended = Vec::new();
        let mut repeated = Vec::new();
        // The entities that were added to navigations of principals.
        let mut joined = Vec::new();
        for (number, change) in changes.iter().enumerate() {
            let owner = &self.entries[&change.owner];
            let navigation = &owner.entity_type.navigations[change.navigation];
            let foreign_key = &navigation.foreign_key;
            let before = owner.links.navigations[change.navigation].addresses();
            if navigation.is_on_dependent {
                match change.entities.first().and_then(|e| self.id_of(e)) {
                    Some(principal) => {
                        let assignment = (foreign_key.clone(), principal, true);
                        assigned.insert((change.owner, foreign_key.position), assignment);
                    }
                    None => ended.extend(before.iter().filter_map(|address| {
                        Some((number, change.owner, foreign_key.clone(), *self.by_address.get(address)?))
                    })),
                }
                continue;
            }
            let now: HashSet<usize> = change.entities.iter().map(address_of).collect();
            for address in before.iter().filter(|a| !now.contains(*a)) {
                if let Some(dependent) = self.by_address.get(address) {
                    ended.push((number, *dependent, foreign_key.clone(), change.owner));
                }
            }
            if now.len() < change.entities.len() {
                // Adding them again leaves one of each.
                let mut known = HashSet::new();
                let twice = change.entities.iter().filter(|e| !known.insert(address_of(e)));
                repeated.extend(twice.filter_map(|e| Some((change.owner, change.navigation, self.id_of(e)?))));
            }
            let before: HashSet<usize> = before.iter().copied().collect();
            for address in now.iter().filter(|a| !before.contains(*a)) {
                let Some(dependent) = self.by_address.get(address) else { continue };
                let assignment = assigned
                    .entry((*dependent, foreign_key.position))
                    .or_insert_with(|| (foreign_key.clone(), change.owner, false));
                // `post.blog = ...` counts more than being in `blog.posts`.
                if !assignment.2 {
                    assignment.1 = change.owner;
                }
                joined.push((change.owner, change.navigation, *dependent, foreign_key.position));
            }
        }

        let is_new: Vec<u64> = ids.iter().copied().filter(|id| new.contains(id)).collect();
        self.link_new_principals(&is_new);
        let mut outcome = Ok(());
        let mut followed = Vec::new();
        for id in &ids {
            let entry = &self.entries[id];
            if entry.state == EntityState::Deleted && !entry.links.is_cascaded {
                continue;
            }
            for foreign_key in entry.entity_type.own_foreign_keys() {
                // Most entities are as they were. Changes of the values are
                // looked for first, so they are marked as modified.
                let can_differ = new.contains(id)
                    || entry.state != EntityState::Unchanged && entry.state != EntityState::Modified
                    || entry.links.foreign_keys[foreign_key.position].is_none()
                    || foreign_key.properties.iter().any(|p| entry.modified.contains(*p));
                if !can_differ || assigned.contains_key(&(*id, foreign_key.position)) {
                    continue;
                }
                match Self::current_foreign_key(entry, foreign_key) {
                    Ok(key) if key == entry.links.foreign_keys[foreign_key.position] => {}
                    Ok(key) => followed.push((*id, foreign_key.clone(), key)),
                    Err(error) => outcome = Err(error),
                }
            }
        }
        followed.retain(|(id, foreign_key, key)| {
            if self.entries[id].state == EntityState::Deleted {
                // It was deleted with its old principal, but has another one.
                if let Err(error) = self.undelete(*id) {
                    outcome = Err(error);
                    return false;
                }
            }
            if let Err(error) = self.forget_temporary(*id, foreign_key) {
                outcome = Err(error);
            }
            self.follow_value(*id, foreign_key, key.clone());
            true
        });
        // Only now, when all of them have left their old principals.
        for (id, foreign_key, key) in &followed {
            if let Some(key) = key.as_ref().filter(|_| foreign_key.is_unique) {
                let is_moving = |other| assigned.contains_key(&(other, foreign_key.position));
                if let Err(error) = self.release_principal(*id, foreign_key, key, is_moving) {
                    outcome = Err(error);
                }
            }
        }
        // What fails is tried again next time.
        let mut failed_changes = HashSet::new();
        for (change, dependent, foreign_key, principal) in ended {
            let entry = &self.entries[&dependent];
            let refers_to = self.principal_of(entry, &foreign_key);
            if entry.state != EntityState::Deleted
                && refers_to == Some(principal)
                && !assigned.contains_key(&(dependent, foreign_key.position))
            {
                if let Err(error) = self.end_relationship(dependent, &foreign_key) {
                    failed_changes.insert(change);
                    outcome = Err(error);
                }
            }
        }
        let mut failed: HashSet<(u64, usize)> = HashSet::new();
        for ((dependent, position), (foreign_key, principal, _)) in &assigned {
            // An entity whose key can't follow that of its principal is gone.
            if [dependent, principal].iter().any(|id| !self.entries.contains_key(*id)) {
                continue;
            }
            let is_moving = |other| assigned.contains_key(&(other, *position));
            let is_free = self.release_key(*dependent, foreign_key, *principal, is_moving);
            if let Err(error) =
                is_free.and_then(|()| self.assign(*dependent, foreign_key, *principal, new.contains(dependent)))
            {
                failed.insert((*dependent, *position));
                outcome = Err(error);
            }
        }

        // An error stays until the application changes the navigation again.
        for (number, change) in changes.into_iter().enumerate() {
            let Some(owner) = self.entries.get(&change.owner) else { continue };
            let navigation = &owner.entity_type.navigations[change.navigation];
            let position = navigation.foreign_key.position;
            let is_failed = !failed.is_empty()
                && if navigation.is_on_dependent {
                    failed.contains(&(change.owner, position))
                } else {
                    change.entities.iter().filter_map(|e| self.id_of(e)).any(|id| failed.contains(&(id, position)))
                };
            if !is_failed && !failed_changes.contains(&number) {
                let owner = self.entries.get_mut(&change.owner).expect("changes are of tracked entities");
                owner.links.navigations[change.navigation].set(&change.entities);
            }
        }
        for (owner, navigation, dependent, position) in joined {
            // Another principal has got it, or the application has deleted it.
            let is_deleted = self.entries.get(&dependent).is_some_and(|entry| {
                let foreign_key = &entry.entity_type.foreign_keys[position];
                entry.state == EntityState::Deleted && self.principal_of(entry, foreign_key) != Some(owner)
            });
            let has_another = assigned[&(dependent, position)].1 != owner && !failed.contains(&(dependent, position));
            if is_deleted || has_another {
                self.change_link(owner, Some(navigation), dependent, false);
            }
        }
        for (owner, navigation, target) in repeated {
            let (Some(owner), Some(target)) = (self.entries.get(&owner), self.entries.get(&target)) else { continue };
            if owner.links.navigations[navigation].addresses().contains(&address_of(&target.entity)) {
                let owner = owner.entity.clone();
                let change = LinkChange { target: target.entity.clone(), is_added: true };
                self.relationships.waiting.insert(0, WaitingChange { owner, navigation, change });
            }
        }
        // It would stay in the way of everything else.
        for (id, _) in failed.into_iter().filter(|(id, _)| new.contains(id)) {
            self.remove_entry(id);
        }
        self.delete_orphans()?;
        outcome
    }

    /// The navigations of `ids` that the application has changed. Tracks the
    /// new entities in them and adds their ids. The first `tracked_before` of the
    /// ids aren't new.
    fn changed_navigations(&mut self, ids: &mut Vec<u64>, tracked_before: usize) -> Result<Vec<NavigationChange>> {
        let mut changes = Vec::new();
        let mut position = 0;
        while let Some(&owner) = ids.get(position) {
            position += 1;
            let Some(entry) = self.entries.get(&owner) else { continue };
            let is_deleted = entry.state == EntityState::Deleted && !entry.links.is_cascaded;
            if is_deleted || entry.links.navigations.is_empty() {
                continue;
            }
            let entity_type = entry.entity_type.clone();
            for (navigation, entities) in entry.entity.changed_navigations(&entry.links.navigations)? {
                let mut removed = HashSet::new();
                if !entity_type.navigations[navigation].is_on_dependent {
                    let before = self.entries[&owner].links.navigations[navigation].addresses();
                    removed.extend(before.iter().copied());
                    for entity in &entities {
                        removed.remove(&address_of(entity));
                    }
                }
                for entity in &entities {
                    if let Some(id) = self.id_of(entity) {
                        self.check_owner_navigation(id, &entity_type.navigations[navigation])?;
                    } else {
                        if !removed.is_empty() {
                            self.release_replaced(owner, navigation, entity, &removed)?;
                        }
                        let from = Some((owner, navigation));
                        let target = self.type_in(&entity_type.navigations[navigation], entity).clone();
                        self.track_graph(entity.clone(), &target, GraphStates::DETECTED, from, ids, tracked_before)?;
                    }
                }
                changes.push(NavigationChange { owner, navigation, entities });
            }
        }
        Ok(changes)
    }

    /// An owned entity is a row in the table of one navigation, so it can't be in
    /// two of them.
    fn check_owner_navigation(&self, id: u64, navigation: &Navigation) -> Result<()> {
        let entry = &self.entries[&id];
        let Some(ownership) = entry.entity_type.ownership().filter(|_| navigation.is_owned()) else { return Ok(()) };
        if ownership.index == navigation.foreign_key.index {
            return Ok(());
        }
        let describe = |foreign_key: &ForeignKey| {
            let owner = self.type_of(foreign_key.principal_type);
            let navigation = foreign_key.principal_navigation.map_or("", |n| owner.navigations[n].name);
            format!("{}.{navigation}", owner.name)
        };
        Err(Exception::invalid_operation(format!(
            "The same instance of the owned type '{}' cannot be in '{}' and in '{}', because each has a table of its \
             own. Use a new instance with the same values.",
            entry.entity_type.name,
            describe(ownership),
            describe(&navigation.foreign_key)
        )))
    }

    /// Before a new entity takes the place of another one in a navigation: if
    /// they have the same key, the relationship of the other one must end
    /// first, which can delete it.
    fn release_replaced(
        &mut self,
        owner: u64,
        navigation: usize,
        entity: &Arc<dyn EntityCell>,
        removed: &HashSet<usize>,
    ) -> Result<()> {
        let definition = &self.entries[&owner].entity_type.navigations[navigation];
        let foreign_key = definition.foreign_key.clone();
        let entity_type = self.type_in(definition, entity);
        let navigations = entity.changed_navigations(&snapshots(entity_type))?;
        let inherited = self.inherited_key(entity_type, &navigations, Some((owner, navigation)));
        let mut values = entity_type.values_of(&**entity)?;
        let state = self.owner_in_graph(entity_type, &navigations, Some((owner, navigation)), None);
        let state = self.state_in_graph(entity, entity_type, GraphStates::DETECTED, &inherited, state)?;
        // The same as in `start_tracking`.
        let is_inherited = |index: usize| state == EntityState::Added || entity_type.is_of_owner(index);
        for (index, value, _) in inherited.into_iter().filter(|(index, ..)| is_inherited(*index)) {
            values[index] = value;
        }
        let slot = (entity_type.root, Key::of(entity_type, &values));
        let Some(&replaced) = self.identity_map.get(&slot) else { return Ok(()) };
        let entry = &self.entries[&replaced];
        if entry.state != EntityState::Deleted
            && removed.contains(&address_of(&entry.entity))
            && self.principal_of(entry, &foreign_key) == Some(owner)
        {
            self.end_relationship(replaced, &foreign_key)?;
            self.delete_orphans()?;
        }
        Ok(())
    }

    /// Drops temporary values that the application has replaced.
    fn forget_temporary(&mut self, id: u64, foreign_key: &ForeignKey) -> Result<()> {
        let entry = self.entries.get_mut(&id).expect("called with ids of entries");
        for index in &foreign_key.properties {
            let property = &entry.entity_type.properties[*index];
            if entry.temporary_value(*index).is_some() && !property.is_unset(&entry.value(*index)?) {
                entry.temporary.retain(|(i, _)| i != index);
            }
        }
        Ok(())
    }

    /// Ends the relationship that others have with the only principal that an
    /// entity of a one-to-one relationship can have.
    fn release_principal(
        &mut self,
        id: u64,
        foreign_key: &ForeignKey,
        key: &Key,
        is_moving: impl Fn(u64) -> bool,
    ) -> Result<()> {
        if self.principal(foreign_key, key).is_none() {
            return Ok(());
        }
        for other in self.dependents(foreign_key, key) {
            let entry = &self.entries[&other];
            if other == id || entry.state == EntityState::Deleted || is_moving(other) {
                continue;
            }
            // If the application has given it another value, that counts.
            if Self::current_foreign_key(entry, foreign_key)?.as_ref() == Some(key) {
                self.end_relationship(other, foreign_key)?;
            }
        }
        Ok(())
    }

    /// Before a deleted entity comes back to its principal: another one that has
    /// taken its place there, and so its key, has to go if it isn't there
    /// anymore.
    fn release_key(
        &mut self,
        id: u64,
        foreign_key: &ForeignKey,
        principal: u64,
        is_moving: impl Fn(u64) -> bool,
    ) -> Result<()> {
        let entry = &self.entries[&id];
        let Some(other) = entry.shared.filter(|_| entry.state == EntityState::Deleted && entry.links.is_cascaded)
        else {
            return Ok(());
        };
        let has_principal = |state: &Self| state.principal_of(&state.entries[&other], foreign_key) == Some(principal);
        if !foreign_key.has_dependent(&self.entries[&other].entity_type) || is_moving(other) {
            return Ok(());
        }
        if foreign_key.is_unique && has_principal(self) {
            self.end_relationship(other, foreign_key)?;
        }
        let entry = &self.entries[&other];
        let is_severed = entry.links.severed.contains(foreign_key.position);
        if entry.state == EntityState::Added && is_severed && foreign_key.delete_behavior.is_cascade() {
            self.detach_with_dependents(other)?;
        }
        Ok(())
    }

    /// Makes an entity refer to a principal.
    fn assign(&mut self, id: u64, foreign_key: &ForeignKey, principal: u64, is_new: bool) -> Result<()> {
        let entry = &self.entries[&id];
        if self.saving.contains_key(&id) {
            return Err(being_saved(&entry.entity_type));
        }
        if entry.state == EntityState::Deleted {
            if !entry.links.is_cascaded {
                return Ok(());
            }
            // Its old principal is gone, but it has a new one.
            self.undelete(id)?;
        }
        // Two entities that are attached together, as stored ones: then so is
        // their relationship.
        let states = [id, principal].map(|id| self.entries[&id].state);
        let is_stored = is_new && states == [EntityState::Unchanged; 2];
        let old = self.principal_of(&self.entries[&id], foreign_key);
        self.set_foreign_key(id, foreign_key, principal)?;
        if is_stored {
            let entry = self.entries.get_mut(&id).expect("found above");
            for index in &foreign_key.properties {
                entry.original[*index] = entry.value(*index)?;
            }
            entry.modified.clear();
            entry.state = EntityState::Unchanged;
        }
        let key = self.entries[&principal].key.clone();
        if foreign_key.is_unique {
            self.release_principal(id, foreign_key, &key, |_| false)?;
        }
        if let Some(old) = old.filter(|old| *old != principal) {
            self.change_links(id, foreign_key, old, false);
        }
        self.register(id, foreign_key, Some(key));
        self.change_links(id, foreign_key, principal, true);
        self.follow_shared(id, foreign_key, &foreign_key.properties)
    }

    /// After a change of a relationship: others can use the same properties.
    fn follow_shared(&mut self, id: u64, foreign_key: &ForeignKey, changed: &[usize]) -> Result<()> {
        let entity_type = self.entries[&id].entity_type.clone();
        for other in entity_type.own_foreign_keys().filter(|fk| fk.position != foreign_key.position) {
            if !other.properties.iter().any(|p| changed.contains(p)) {
                continue;
            }
            let entry = &self.entries[&id];
            let key = Self::current_foreign_key(entry, other)?;
            if key == entry.links.foreign_keys[other.position] {
                continue;
            }
            self.follow_value(id, other, key.clone());
            if let Some(key) = key.filter(|_| other.is_unique) {
                self.release_principal(id, other, &key, |_| false)?;
            }
        }
        Ok(())
    }

    /// Takes back the deletion of an entity that was deleted because of a
    /// relationship, and of those that were deleted because of it.
    fn undelete(&mut self, id: u64) -> Result<()> {
        let entry = &self.entries[&id];
        if entry.shared.is_some() {
            return Err(identity_conflict(&entry.entity_type, self.sensitive.then(|| entry.key.values())));
        }
        let mut ids = vec![id];
        while let Some(id) = ids.pop() {
            let entry = self.entries.get_mut(&id).expect("called with ids of entries");
            // Another entity can have taken over the key.
            if entry.state != EntityState::Deleted || !entry.links.is_cascaded || entry.shared.is_some() {
                continue;
            }
            entry.links.is_cascaded = false;
            entry.state = if entry.modified.is_empty() { EntityState::Unchanged } else { EntityState::Modified };
            // Changes of a deleted entity don't count.
            detect_entry_changes(entry)?;
            if !entry.links.severed.is_empty() {
                self.relationships.orphans.push(id);
            }
            let (entity_type, key) = (entry.entity_type.clone(), entry.key.clone());
            for foreign_key in &entity_type.referencing_foreign_keys {
                if foreign_key.delete_behavior.is_cascade() {
                    ids.extend(self.dependents(foreign_key, &key));
                }
            }
        }
        Ok(())
    }

    /// Gives an entity the foreign key values of its principal. The entity
    /// never sees temporary ones.
    fn set_foreign_key(&mut self, id: u64, foreign_key: &ForeignKey, principal: u64) -> Result<()> {
        let values = self.values_from(foreign_key, principal);
        let entry = &self.entries[&id];
        let entity_type = entry.entity_type.clone();
        let is_stored = entry.state != EntityState::Added;
        let is_key = |index: usize| entity_type.key_set.contains(index);
        if let Some((index, ..)) =
            values.iter().find(|(index, value, _)| is_stored && is_key(*index) && entry.original[*index] != *value)
        {
            if foreign_key.is_ownership {
                return Err(Exception::invalid_operation(format!(
                    "The instance of the owned type '{}' cannot get another owner, because it is stored as a part of \
                     the one that it had. Add a new instance with the same values to the other owner.",
                    entity_type.name
                )));
            }
            return Err(key_read_only(&entity_type, &entity_type.properties[*index]));
        }
        let mut written = Vec::new();
        for (index, value, is_temporary) in &values {
            let shown = if *is_temporary { entity_type.properties[*index].unset_value() } else { value.clone() };
            if entry.value(*index)? != shown {
                written.push((*index, shown));
            }
        }
        let entry = self.entries.get_mut(&id).expect("found above");
        if !written.is_empty() {
            entry.set_values(written.iter().map(|(i, v)| (*i, v)))?;
        }
        for (index, value, is_temporary) in values {
            entry.temporary.retain(|(i, _)| *i != index);
            if is_stored && entry.original[index] != value && entity_type.updatable.contains(index) {
                entry.modified.insert(index);
                if entry.state == EntityState::Unchanged {
                    entry.state = EntityState::Modified;
                }
            }
            if is_temporary {
                entry.temporary.push((index, value));
            }
        }
        // The caller of a save gives the saved entities their new keys.
        if !is_stored && !self.saving.contains_key(&id) && foreign_key.properties.iter().any(|p| is_key(*p)) {
            self.detect_key_change(id)?;
        }
        Ok(())
    }

    /// The entities that refer to an entity whose key is about to change, and
    /// that [`follow_key`](Self::follow_key) then changes.
    pub(super) fn followers(&self, id: u64) -> Vec<(Arc<ForeignKey>, u64)> {
        let entry = &self.entries[&id];
        let mut followers = Vec::new();
        for foreign_key in &entry.entity_type.referencing_foreign_keys {
            // A deleted entity refers to what was stored.
            let dependents = self.dependents(foreign_key, &entry.key).into_iter();
            let dependents = dependents.filter(|d| self.entries[d].state != EntityState::Deleted);
            followers.extend(dependents.map(|d| (foreign_key.clone(), d)));
        }
        followers
    }

    /// The key of an entity that isn't stored yet has changed: the ones that
    /// refer to it follow.
    pub(super) fn follow_key(&mut self, id: u64, old: &Key, followers: &[(Arc<ForeignKey>, u64)]) -> Result<()> {
        // Those that had the new key as their foreign key before.
        self.link_new_principals(&[id]);
        let key = self.entries[&id].key.clone();
        let mut outcome = Ok(());
        for (foreign_key, dependent) in followers {
            let Some(entry) = self.entries.get(dependent) else { continue };
            let entity_type = entry.entity_type.clone();
            // One that has another value got it from the save, or from the
            // application, which is found later.
            let follow = |state: &mut Self| match Self::current_foreign_key(&state.entries[dependent], foreign_key)? {
                Some(key) if key == *old => state.set_foreign_key(*dependent, foreign_key, id),
                _ => Ok(()),
            };
            match follow(self) {
                Ok(()) => self.register(*dependent, foreign_key, Some(key.clone())),
                Err(error) => {
                    // Its foreign key would refer to nothing.
                    self.remove_entry(*dependent);
                    outcome = Err(Exception::invalid_operation(format!(
                        "An instance of entity type '{}' is no longer tracked, because its foreign key could not follow \
                         the new key of the entity that it refers to. See the inner exception for details.",
                        entity_type.name
                    ))
                    .with_inner(error));
                }
            }
        }
        outcome
    }

    /// The entity that these refer to is no longer tracked, and their foreign
    /// keys have the values that were written.
    pub(super) fn follow_values(&mut self, followers: &[(Arc<ForeignKey>, u64)]) {
        for (foreign_key, dependent) in followers {
            let Some(entry) = self.entries.get(dependent) else { continue };
            if let Ok(key) = Self::current_foreign_key(entry, foreign_key) {
                self.follow_value(*dependent, foreign_key, key);
            }
        }
    }

    /// `ConditionallyNullForeignKeyProperties`: an entity no longer refers to
    /// its principal.
    fn end_relationship(&mut self, id: u64, foreign_key: &ForeignKey) -> Result<()> {
        let entry = &self.entries[&id];
        if self.saving.contains_key(&id) {
            return Err(being_saved(&entry.entity_type));
        }
        let entity_type = entry.entity_type.clone();
        // `GetPropertiesWithMinimalOverlapIfPossible`: rather not a property
        // that another relationship uses too.
        let is_shared = |p: usize| {
            let others = entity_type.own_foreign_keys().filter(|fk| fk.position != foreign_key.position);
            others.into_iter().any(|fk| fk.properties.contains(&p))
        };
        let nullable: Vec<usize> =
            foreign_key.properties.iter().copied().filter(|p| entity_type.properties[*p].is_nullable).collect();
        let own: Vec<usize> = nullable.iter().copied().filter(|p| !is_shared(*p)).collect();
        let cleared = if own.is_empty() { nullable } else { own };
        if !cleared.is_empty() {
            let entry = self.entries.get_mut(&id).expect("found above");
            entry.set_values(cleared.iter().map(|i| (*i, &DbValue::Null)))?;
        }
        if let Some(principal) = self.principal_of(&self.entries[&id], foreign_key) {
            self.change_links(id, foreign_key, principal, false);
        }
        if cleared.is_empty() {
            self.unregister(id, foreign_key);
        } else {
            self.register(id, foreign_key, None);
        }
        let entry = self.entries.get_mut(&id).expect("found above");
        for index in &cleared {
            entry.temporary.retain(|(i, _)| i != index);
            if entry.state != EntityState::Added && !entry.original[*index].is_null() {
                entry.modified.insert(*index);
                if entry.state == EntityState::Unchanged {
                    entry.state = EntityState::Modified;
                }
            }
        }
        if cleared.is_empty() {
            entry.links.severed.insert(foreign_key.position);
            self.relationships.orphans.push(id);
        }
        self.follow_shared(id, foreign_key, &cleared)
    }

    /// `HandleConceptualNulls`: deletes the entities that can't exist without
    /// the principal they have lost.
    fn delete_orphans(&mut self) -> Result<()> {
        while let Some(id) = self.relationships.orphans.pop() {
            let Some(entry) = self.entries.get(&id).filter(|e| e.state != EntityState::Deleted) else { continue };
            let mut foreign_keys = entry.entity_type.foreign_keys.iter();
            let severed = &entry.links.severed;
            if !foreign_keys.any(|fk| severed.contains(fk.position) && fk.delete_behavior.is_cascade()) {
                continue;
            }
            if self.saving.contains_key(&id) {
                return Err(being_saved(&entry.entity_type));
            }
            if entry.state == EntityState::Added {
                self.detach_with_dependents(id)?;
                continue;
            }
            let (entity_type, key) = (entry.entity_type.clone(), entry.key.clone());
            let entry = self.entries.get_mut(&id).expect("found above");
            entry.state = EntityState::Deleted;
            entry.links.is_cascaded = true;
            self.cascade(&entity_type, &key, None, false)?;
        }
        Ok(())
    }

    /// Fails if a relationship has ended and the entity is neither deleted nor
    /// part of another one.
    pub(super) fn check_required_relationships(&self) -> Result<()> {
        let is_severed = |e: &&Entry| e.state != EntityState::Deleted && !e.links.severed.is_empty();
        for entry in self.entries.values().filter(is_severed) {
            let mut foreign_keys = entry.entity_type.foreign_keys.iter();
            let Some(foreign_key) = foreign_keys.find(|fk| entry.links.severed.contains(fk.position)) else {
                continue;
            };
            // CoreStrings.RelationshipConceptualNull
            let (principal, dependent) = (self.type_of(foreign_key.principal_type).name, entry.entity_type.name);
            let (values, hint) = if self.sensitive {
                let values = foreign_key.properties.iter();
                let values = values.map(|p| (&entry.entity_type.properties[*p], &entry.original[*p]));
                (format!(" with the key value '{}'", format_values(values)), "")
            } else {
                let hint = " Consider using 'DbContextOptionsBuilder.enable_sensitive_data_logging' to see the key \
                            values.";
                (String::new(), hint)
            };
            return Err(Exception::invalid_operation(format!(
                "The association between entity types '{principal}' and '{dependent}'{values} has been severed, but the \
                 relationship is either marked as required or is implicitly required because the foreign key is not \
                 nullable. If the dependent/child entity should be deleted when a required relationship is severed, \
                 configure the relationship to use cascade deletes.{hint}"
            )));
        }
        Ok(())
    }

    // ----- Deleting

    /// Stops tracking an entity, with those that are deleted with it.
    pub(super) fn detach_with_dependents(&mut self, id: u64) -> Result<()> {
        let entry = &self.entries[&id];
        let (entity_type, key) = (entry.entity_type.clone(), entry.key.clone());
        let other = self.type_of_shared(entry);
        if entry.state == EntityState::Added {
            for dependent in self.own_new_dependents(id)? {
                self.detach_with_dependents(dependent)?;
            }
            self.release_dependents(&entity_type, &key, other.as_ref())?;
        }
        self.remove_entry(id);
        self.cascade(&entity_type, &key, other, true)
    }

    /// The new entities that came with an added entity, if another one has the
    /// same key: they refer to both, but were never those of the other one.
    fn own_new_dependents(&self, id: u64) -> Result<Vec<u64>> {
        let entry = &self.entries[&id];
        let Some(other) = entry.shared.map(|other| &self.entries[&other]) else { return Ok(Vec::new()) };
        // Unless the application has added them to it meanwhile.
        let of_other = other.entity.changed_navigations(&snapshots(&other.entity_type))?;
        let of_other: HashSet<usize> = of_other.iter().flat_map(|(_, targets)| targets).map(address_of).collect();
        let mut found = Vec::new();
        for navigation in entry.entity_type.navigations.iter().filter(|n| !n.is_on_dependent) {
            if !navigation.foreign_key.delete_behavior.is_cascade() {
                continue;
            }
            let addresses = entry.links.navigations[navigation.index].addresses();
            let ids = addresses.iter().filter(|a| !of_other.contains(*a)).filter_map(|a| self.by_address.get(a));
            found.extend(ids.filter(|id| self.entries[*id].state == EntityState::Added));
        }
        Ok(found)
    }

    /// If two entities stand for one row, the type of the other one. It keeps
    /// the relationships that this type can have.
    fn type_of_shared(&self, entry: &Entry) -> Option<Arc<EntityType>> {
        entry.shared.map(|other| self.entries[&other].entity_type.clone())
    }

    /// Ends the relationships with an entity that is never going to be stored,
    /// except for those that are deleted with it.
    fn release_dependents(
        &mut self,
        entity_type: &EntityType,
        key: &Key,
        other: Option<&Arc<EntityType>>,
    ) -> Result<()> {
        for foreign_key in entity_type.referencing_foreign_keys_without(other) {
            if foreign_key.delete_behavior.is_cascade() {
                continue;
            }
            for dependent in self.dependents(foreign_key, key) {
                if self.entries[&dependent].state != EntityState::Deleted {
                    self.end_relationship(dependent, foreign_key)?;
                }
            }
        }
        Ok(())
    }

    /// `CascadeDelete`: does to the dependents of a deleted or detached entity
    /// what their relationships say. `other` is the type of one that still has
    /// the key.
    pub(super) fn cascade(
        &mut self,
        entity_type: &Arc<EntityType>,
        key: &Key,
        other: Option<Arc<EntityType>>,
        is_detached: bool,
    ) -> Result<()> {
        // Not recursive, because a tree of rows can be deep.
        let mut principals = vec![(entity_type.clone(), key.clone(), other, is_detached)];
        while let Some((entity_type, key, other, is_detached)) = principals.pop() {
            for foreign_key in entity_type.referencing_foreign_keys_without(other.as_ref()) {
                if foreign_key.delete_behavior == DeleteBehavior::ClientNoAction {
                    continue;
                }
                for id in self.dependents(foreign_key, &key) {
                    // One that was reached on another way can be gone.
                    let Some(entry) = self.entries.get_mut(&id).filter(|e| e.state != EntityState::Deleted) else {
                        continue;
                    };
                    if self.saving.contains_key(&id) {
                        return Err(being_saved(&entry.entity_type));
                    }
                    if Self::current_foreign_key(entry, foreign_key)?.as_ref() != Some(&key) {
                        continue; // It has moved, which is found later.
                    }
                    if !foreign_key.delete_behavior.is_cascade() {
                        if !is_detached {
                            self.end_relationship(id, foreign_key)?;
                        }
                        continue;
                    }
                    let (next, key) = (entry.entity_type.clone(), entry.key.clone());
                    if is_detached || entry.state == EntityState::Added {
                        let is_added = entry.state == EntityState::Added;
                        let other = self.type_of_shared(&self.entries[&id]);
                        if is_added {
                            self.release_dependents(&next, &key, other.as_ref())?;
                        }
                        self.remove_entry(id);
                        principals.push((next, key, other, true));
                    } else {
                        entry.state = EntityState::Deleted;
                        entry.links.is_cascaded = true;
                        principals.push((next, key, None, false));
                    }
                }
            }
        }
        Ok(())
    }

    /// Repeats the cascades of all deleted entities, for dependents that were
    /// tracked later: `CascadeChanges`.
    pub(super) fn cascade_all(&mut self) -> Result<()> {
        let deleted: Vec<_> = self
            .entries
            .values()
            .filter(|e| e.state == EntityState::Deleted && !e.entity_type.referencing_foreign_keys.is_empty())
            .map(|e| (e.entity_type.clone(), e.key.clone(), self.type_of_shared(e)))
            .collect();
        for (entity_type, key, other) in deleted {
            self.cascade(&entity_type, &key, other, false)?;
        }
        self.delete_orphans()?;
        self.flush_links()
    }

    /// The application undid the deletion of an entity: its parts are there again,
    /// too.
    pub(super) fn restore_parts(&mut self, id: u64) -> Result<()> {
        let (entity_type, key) = (self.entries[&id].entity_type.clone(), self.entries[&id].key.clone());
        for foreign_key in entity_type.referencing_foreign_keys.iter().filter(|fk| fk.is_ownership) {
            for part in self.dependents(foreign_key, &key) {
                let entry = &self.entries[&part];
                // Another one can have taken its place.
                if entry.state == EntityState::Deleted && entry.links.is_cascaded && entry.shared.is_none() {
                    self.undelete(part)?;
                }
            }
        }
        Ok(())
    }

    /// The application undid the changes of an entity, or its deletion: it
    /// refers to what its foreign keys say again.
    pub(super) fn restore_relationships(&mut self, id: u64) -> Result<()> {
        let entry = self.entries.get_mut(&id).expect("called with ids of entries");
        entry.links.is_cascaded = false;
        for foreign_key in entry.entity_type.clone().own_foreign_keys() {
            // Also if it is the same: the application can have taken a deleted
            // entity out of the navigation of its principal.
            let key = Self::current_foreign_key(&self.entries[&id], foreign_key)?;
            self.follow_value(id, foreign_key, key.clone());
            if let Some(key) = key.filter(|_| foreign_key.is_unique) {
                self.release_principal(id, foreign_key, &key, |_| false)?;
            }
        }
        self.delete_orphans()?;
        self.flush_links()
    }

    /// Before an entity is read again: its references are what the context
    /// knows, whatever the application has done to them.
    pub(crate) fn discard_reference_changes(
        &mut self,
        entity: &Arc<dyn EntityCell>,
        entity_type: &EntityType,
    ) -> Result<()> {
        self.flush_links()?;
        let Some(id) = self.id_of(entity) else {
            for (navigation, _) in entity.changed_navigations(&snapshots(entity_type))? {
                if entity_type.navigations[navigation].is_on_dependent {
                    entity.set_navigation(navigation, Vec::new())?;
                }
            }
            return Ok(());
        };
        let entry = &self.entries[&id];
        let changed = entry.entity.changed_navigations(&entry.links.navigations)?;
        for (navigation, _) in changed {
            let entry = &self.entries[&id];
            let definition = &entry.entity_type.navigations[navigation];
            if !definition.is_on_dependent {
                continue;
            }
            let principal = self.principal_of(entry, &definition.foreign_key);
            let principal: Vec<_> = principal.iter().map(|p| self.entries[p].entity.clone()).collect();
            entry.entity.set_navigation(navigation, principal.iter().cloned().map(AnyTracked).collect())?;
            let entry = self.entries.get_mut(&id).expect("found above");
            entry.links.navigations[navigation].set(&principal);
        }
        Ok(())
    }

    /// An entity that is about to be deleted, its dependents and those that are
    /// deleted with them, to look for their changes first: they can have
    /// another principal by now.
    pub(super) fn with_dependents(&self, id: u64) -> Vec<u64> {
        let mut ids = vec![id];
        let mut known: HashSet<u64> = [id].into_iter().collect();
        let mut deleted: HashSet<u64> = [id].into_iter().collect();
        let mut principals = vec![id];
        while let Some(principal) = principals.pop() {
            let entry = &self.entries[&principal];
            for foreign_key in &entry.entity_type.referencing_foreign_keys {
                if foreign_key.delete_behavior == DeleteBehavior::ClientNoAction {
                    continue;
                }
                for dependent in self.dependents(foreign_key, &entry.key) {
                    if known.insert(dependent) {
                        ids.push(dependent);
                    }
                    // Also one that is known because of another relationship.
                    if foreign_key.delete_behavior.is_cascade() && deleted.insert(dependent) {
                        principals.push(dependent);
                    }
                }
            }
        }
        ids
    }
}

impl Drop for StateManager {
    fn drop(&mut self) {
        self.release_entities();
    }
}

impl StateManager {
    /// Gives up all entries, without leaving circles behind that nothing frees.
    pub(super) fn release_entities(&mut self) {
        self.relationships.clear();
        let entries = std::mem::take(&mut self.entries);
        if has_navigations(&self.model) {
            let is_linked = |e: &Entry| !e.entity_type.navigations.is_empty();
            break_cycles(entries.into_values().filter(is_linked).map(|e| e.entity).collect());
        }
    }
}

fn has_navigations(model: &Model) -> bool {
    model.entity_types().iter().any(|e| !e.navigations.is_empty())
}
