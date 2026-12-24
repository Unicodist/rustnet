//! What a database provider implements, and what it is given.

use std::any::Any;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use rustnet_system::{Exception, Guid, Result};
use rustnet_threading::CancellationToken;

use crate::change_tracking::EntityState;
use crate::metadata::{EntityType, Model, Property};
use crate::options::CoreOptions;
use crate::property_set::PropertySet;
use crate::value::DbValue;

pub use crate::context::OperationGuard;
pub use crate::errors::{db_update_concurrency_exception, db_update_exception, format_properties, format_values};

/// The future that the methods of [`IDatabase`] return.
pub type DatabaseFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T>> + Send + 'a>>;

/// `IDatabaseProvider`: a kind of database, set with a method such as
/// `options.use_in_memory_database(...)`. Contexts with the same options
/// share it.
pub trait IDatabaseProvider: Send + Sync {
    /// The name of the provider, usually that of its crate.
    fn name(&self) -> &str;

    /// Creates the database access of one context. Connections are opened
    /// later, when they are needed.
    fn create_database(&self, model: &Arc<Model>, options: &CoreOptions) -> Result<Arc<dyn IDatabase>>;
}

/// `IDatabase`: the database access of one context.
///
/// The context runs one operation at a time.
pub trait IDatabase: Send + Sync {
    /// The rows that match `query`, each with the values of all properties
    /// in the order of their indexes. Integers can have another size than
    /// their property.
    fn query<'a>(&'a self, query: &'a Query, token: &'a CancellationToken) -> DatabaseFuture<'a, Vec<Vec<DbValue>>>;

    /// Writes the entries: all of them, or none if one fails.
    ///
    /// Report an entry that doesn't match its row with
    /// [`db_update_concurrency_exception`], and one the database rejects with
    /// [`db_update_exception`].
    fn save_changes<'a>(
        &'a self,
        entries: &'a [UpdateEntry],
        token: &'a CancellationToken,
    ) -> DatabaseFuture<'a, SaveResult>;

    /// The key for an entity that is added without one, for databases that
    /// can hand it out without a round trip. By default there is none:
    /// integers then get a temporary value that [`save_changes`](Self::save_changes)
    /// replaces, and `Guid`s a new version 7 value.
    fn generate_value(&self, entity_type: &EntityType, property: &Property) -> Result<Option<DbValue>> {
        let _ = (entity_type, property);
        Ok(None)
    }

    /// `EnsureCreated()`: creates the database and its tables if it doesn't
    /// exist. Returns whether it was created.
    fn ensure_created<'a>(&'a self, token: &'a CancellationToken) -> DatabaseFuture<'a, bool>;

    /// `EnsureDeleted()`: deletes the database if it exists. Returns whether
    /// it was deleted.
    fn ensure_deleted<'a>(&'a self, token: &'a CancellationToken) -> DatabaseFuture<'a, bool>;

    /// `CanConnect()`: whether the database is available.
    fn can_connect<'a>(&'a self, token: &'a CancellationToken) -> DatabaseFuture<'a, bool>;

    /// `BeginTransaction()`: starts a transaction that the following
    /// operations are part of, until it is committed or rolled back.
    fn begin_transaction<'a>(
        &'a self,
        token: &'a CancellationToken,
    ) -> DatabaseFuture<'a, Arc<dyn IDbContextTransaction>> {
        let _ = token;
        Box::pin(async { Err(Exception::not_supported("The database provider doesn't support transactions.")) })
    }

    /// `CurrentTransaction`: the transaction that was started and hasn't
    /// ended.
    fn current_transaction(&self) -> Option<Arc<dyn IDbContextTransaction>> {
        None
    }

    /// What the provider's extensions of
    /// [`DatabaseFacade`](crate::DatabaseFacade) work with. They get it with
    /// [`DatabaseFacade::provider_services`](crate::DatabaseFacade::provider_services).
    fn provider_services(&self) -> Option<&(dyn Any + Send + Sync)> {
        None
    }
}

/// `IDbContextTransaction`: a transaction of a provider. Applications use it
/// through [`DbContextTransaction`](crate::DbContextTransaction).
///
/// Dropping one that hasn't ended rolls it back.
pub trait IDbContextTransaction: Send + Sync {
    /// `TransactionId`: identifies the transaction in the log.
    fn transaction_id(&self) -> Guid;

    /// `CommitAsync()`. If it fails and the transaction is still open, it can
    /// be repeated.
    fn commit<'a>(&'a self, token: &'a CancellationToken) -> DatabaseFuture<'a, ()>;

    /// `RollbackAsync()`
    fn rollback<'a>(&'a self, token: &'a CancellationToken) -> DatabaseFuture<'a, ()>;

    /// `SupportsSavepoints`
    fn supports_savepoints(&self) -> bool {
        false
    }

    /// `CreateSavepointAsync(name)`
    fn create_savepoint<'a>(&'a self, name: &'a str, token: &'a CancellationToken) -> DatabaseFuture<'a, ()> {
        let _ = (name, token);
        savepoints_not_supported()
    }

    /// `RollbackToSavepointAsync(name)`
    fn rollback_to_savepoint<'a>(&'a self, name: &'a str, token: &'a CancellationToken) -> DatabaseFuture<'a, ()> {
        let _ = (name, token);
        savepoints_not_supported()
    }

    /// `ReleaseSavepointAsync(name)`
    fn release_savepoint<'a>(&'a self, name: &'a str, token: &'a CancellationToken) -> DatabaseFuture<'a, ()> {
        let _ = (name, token);
        savepoints_not_supported()
    }
}

fn savepoints_not_supported<'a>() -> DatabaseFuture<'a, ()> {
    Box::pin(async { Err(Exception::not_supported("Savepoints are not supported by the database provider in use.")) })
}

/// The rows to read.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Query {
    /// The table.
    pub entity_type: Arc<EntityType>,
    /// The primary key of the row to read, in the order of the key's
    /// properties, or `None` for all rows.
    pub key: Option<Vec<DbValue>>,
}

impl Query {
    pub(crate) fn all(entity_type: Arc<EntityType>) -> Self {
        Self { entity_type, key: None }
    }

    pub(crate) fn by_key(entity_type: Arc<EntityType>, key: Vec<DbValue>) -> Self {
        Self { entity_type, key: Some(key) }
    }
}

/// `IUpdateEntry`: a row to insert, update or delete.
#[derive(Debug)]
pub struct UpdateEntry {
    pub(crate) id: u64,
    pub(crate) entity_type: Arc<EntityType>,
    pub(crate) state: EntityState,
    pub(crate) current: Vec<DbValue>,
    pub(crate) original: Vec<DbValue>,
    pub(crate) modified: PropertySet,
    pub(crate) temporary: PropertySet,
    pub(crate) replaced: Option<Vec<DbValue>>,
}

impl UpdateEntry {
    /// The type of the entity.
    pub fn entity_type(&self) -> &Arc<EntityType> {
        &self.entity_type
    }

    /// What to do: `Added` inserts, `Modified` updates, `Deleted` deletes.
    pub fn entity_state(&self) -> EntityState {
        self.state
    }

    /// `GetCurrentValue(property)` for all properties, by index. Of an added
    /// entity, ignore the ones that are [generated](Self::is_store_generated).
    pub fn current_values(&self) -> &[DbValue] {
        &self.current
    }

    /// `GetOriginalValue(property)` for all properties, by index: the values
    /// the row had when it was read. A row matches an entry when its
    /// concurrency tokens still have them.
    pub fn original_values(&self) -> &[DbValue] {
        &self.original
    }

    /// The primary key.
    pub fn key_values(&self) -> Vec<DbValue> {
        self.entity_type.key_values(&self.current)
    }

    /// `IsModified(property)`: whether an update has to write the property.
    pub fn is_modified(&self, property: &Property) -> bool {
        self.modified.contains(property.index)
    }

    /// `HasTemporaryValue(property)`: whether the current value is only a
    /// placeholder, so the database must generate it. That includes a value
    /// from an earlier save that wasn't accepted, as after a rollback.
    pub fn has_temporary_value(&self, property: &Property) -> bool {
        self.temporary.contains(property.index)
    }

    /// `IsStoreGenerated(property)`: whether the database must generate the
    /// value and return it in the [`SaveResult`].
    pub fn is_store_generated(&self, property: &Property) -> bool {
        match self.state {
            EntityState::Added => {
                self.has_temporary_value(property)
                    || property.value_generated.for_update() && property.value_generated.for_add()
                    || property.value_generated.for_add() && property.is_unset(&self.current[property.index])
            }
            EntityState::Modified => property.value_generated.for_update(),
            _ => false,
        }
    }

    /// `SharedIdentityEntry`: the original values of a deleted entity with
    /// the same key that this added entity replaces. The deletion has no
    /// entry of its own.
    pub fn replaced_values(&self) -> Option<&[DbValue]> {
        self.replaced.as_deref()
    }
}

/// What [`IDatabase::save_changes`] did.
#[derive(Debug, Clone, Default)]
pub struct SaveResult {
    /// The number of rows written.
    pub rows_affected: usize,
    /// The values the database generated.
    pub generated_values: Vec<GeneratedValues>,
}

/// The values the database generated for one entry.
#[derive(Debug, Clone)]
pub struct GeneratedValues {
    /// The position of the entry in the list passed to `save_changes`.
    pub entry: usize,
    /// The values, each with the index of its property.
    pub values: Vec<(usize, DbValue)>,
}
