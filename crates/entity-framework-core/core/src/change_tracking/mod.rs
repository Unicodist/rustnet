//! `Microsoft.EntityFrameworkCore.ChangeTracking`: what the context knows
//! about the entities it tracks.

mod change_tracker;
mod entity_entry;
mod navigation_entry;
mod property_values;
mod relationships;
pub(crate) mod state_manager;

pub use change_tracker::ChangeTracker;
pub use entity_entry::{AnyEntityEntry, ComplexPropertyEntry, EntityEntry, PropertyEntry};
pub use navigation_entry::NavigationEntry;
pub use property_values::PropertyValues;

/// `EntityState`: what `save_changes_async` will do with an entity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EntityState {
    /// The context doesn't track the entity.
    Detached,
    /// The entity is as it was read.
    Unchanged,
    /// The row will be deleted.
    Deleted,
    /// Some properties have changed and will be written.
    Modified,
    /// The entity is new and will be inserted.
    Added,
}

impl std::fmt::Display for EntityState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(self, f)
    }
}
