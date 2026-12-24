//! `ChangeTracker`

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use rustnet_collections::List;
use rustnet_system::Result;

use crate::change_tracking::state_manager::{Entry, StateManager};
use crate::change_tracking::{AnyEntityEntry, EntityEntry};
use crate::context::ContextInner;
use crate::entity::{Entity, Tracked};

/// `ChangeTracker`: the entities a context tracks. Returned by
/// `context.change_tracker()`.
#[derive(Clone)]
pub struct ChangeTracker {
    pub(crate) context: Arc<ContextInner>,
}

impl ChangeTracker {
    /// `AutoDetectChangesEnabled`
    pub fn auto_detect_changes_enabled(&self) -> bool {
        self.context.auto_detect_changes.load(Ordering::Relaxed)
    }

    /// `AutoDetectChangesEnabled = enabled`: whether the context looks for
    /// changes when it needs to know them. When it is off, call
    /// [`detect_changes`](Self::detect_changes) before saving.
    pub fn set_auto_detect_changes_enabled(&self, enabled: bool) {
        self.context.auto_detect_changes.store(enabled, Ordering::Relaxed);
    }

    /// `DetectChanges()`: compares every tracked entity with its original
    /// values, and marks the ones that differ as modified.
    pub fn detect_changes(&self) -> Result<()> {
        self.context.state.lock().detect_changes()
    }

    /// `HasChanges()`: whether there is anything to save.
    pub fn has_changes(&self) -> Result<bool> {
        Ok(self.context.lock_detected()?.has_changes())
    }

    /// `Entries()`: every tracked entity, in the order they were first
    /// tracked.
    pub fn entries(&self) -> Result<List<AnyEntityEntry>> {
        self.collect(|entry| {
            Some(AnyEntityEntry {
                context: self.context.clone(),
                entity_type: entry.entity_type.clone(),
                entity: entry.entity.clone(),
            })
        })
    }

    /// `Entries<T>()`: the tracked entities of one type.
    pub fn entries_of<T: Entity>(&self) -> Result<List<EntityEntry<T>>> {
        self.collect(|entry| {
            Some(EntityEntry {
                context: self.context.clone(),
                entity_type: entry.entity_type.clone(),
                entity: Tracked::from_cell(&entry.entity)?,
            })
        })
    }

    fn collect<E>(&self, select: impl FnMut(&Entry) -> Option<E>) -> Result<List<E>> {
        let state: parking_lot::MutexGuard<'_, StateManager> = self.context.lock_detected()?;
        Ok(state.entries().filter_map(select).collect())
    }

    /// `AcceptAllChanges()`: treats every change as saved. Call it after
    /// `save_changes_async_accepting(false)`.
    pub fn accept_all_changes(&self) -> Result<()> {
        self.context.lock_detected()?.accept_all_changes()
    }

    /// `Clear()`: stops tracking all entities. Changes that aren't saved are
    /// not written.
    pub fn clear(&self) {
        self.context.state.lock().clear();
    }
}

impl fmt::Debug for ChangeTracker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChangeTracker").field("entries", &self.context.state.lock().entries().count()).finish()
    }
}
