//! Properties of a context that aren't a `DbSet`.

use std::fmt;
use std::sync::Arc;

use parking_lot::RwLock;

/// A property of a context, such as `public int TenantId { get; set; }`: a value
/// that belongs to one instance and starts with the default of its type. A
/// [query filter](crate::metadata::EntityTypeBuilder::has_query_filter_for) can
/// use it.
///
/// ```
/// use rustnet_entity_framework_core::{ContextProperty, DbContext, DbSet, Entity};
///
/// #[derive(Entity)]
/// struct Order { id: i32, tenant_id: i32 }
///
/// #[derive(DbContext)]
/// struct ShopContext {
///     context: DbContext,
///     orders: DbSet<Order>,
///     tenant_id: ContextProperty<Option<i32>>,
/// }
///
/// fn example(db: &ShopContext) {
///     assert_eq!(db.tenant_id.get(), None);
///     db.tenant_id.set(Some(7));
///     assert_eq!(db.tenant_id.get(), Some(7));
/// }
/// ```
///
/// Clones share the value.
pub struct ContextProperty<T>(Arc<RwLock<T>>);

impl<T> ContextProperty<T> {
    pub(crate) fn new(value: T) -> Self {
        Self(Arc::new(RwLock::new(value)))
    }

    /// The value.
    pub fn get(&self) -> T
    where
        T: Clone,
    {
        self.0.read().clone()
    }

    /// Changes the value. Queries that have started already keep the one that
    /// they started with.
    pub fn set(&self, value: T) {
        // The old value is dropped without the lock.
        let _old = std::mem::replace(&mut *self.0.write(), value);
    }
}

impl<T> Clone for ContextProperty<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T: fmt::Debug> fmt::Debug for ContextProperty<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("ContextProperty").field(&*self.0.read()).finish()
    }
}
