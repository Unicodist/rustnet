//! What a database provider implements, and what it is given.

use std::any::Any;
use std::borrow::Cow;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use hashbrown::HashMap;
use rustnet_system::{Exception, Guid, Result};
use rustnet_threading::CancellationToken;

use crate::change_tracking::EntityState;
use crate::metadata::{EntityType, Model, Property};
use crate::options::CoreOptions;
use crate::property_set::PropertySet;
use crate::query::ExpressionNode;
use crate::value::{DbType, DbValue};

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
    /// The rows of `query`: for entities, each has the values of all
    /// properties in the order of their indexes. Integers can have another
    /// size than their property.
    fn query<'a>(&'a self, query: &'a Query, token: &'a CancellationToken) -> DatabaseFuture<'a, Vec<Vec<DbValue>>>;

    /// `ToQueryString()`: the text that is sent to the database.
    fn query_string(&self, query: &Query) -> Result<String> {
        let _ = query;
        Err(Exception::not_supported(
            "There is no query string because the database provider in use does not have a query language.",
        ))
    }

    /// Writes the entries: all of them, or none if one fails.
    ///
    /// Write them in the order of the list: every foreign key then refers to a
    /// row that exists. If the database generates keys, a [`KeyPropagator`]
    /// passes them on to the entries that refer to them.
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
    /// properties, or `None` for all rows. With a key, there are no operators
    /// and the result is the row.
    pub key: Option<Vec<DbValue>>,
    /// What to do with the rows, step by step. Each operator gets the rows
    /// that the one before it returns.
    pub operators: Vec<QueryOperator>,
    /// What to return.
    pub result: QueryResultKind,
}

/// A step of a [`Query`].
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum QueryOperator {
    /// `Where(predicate)`: keeps the rows for which this is true.
    Where(ExpressionNode),
    /// `OrderBy(key).ThenBy(key)`: sorts the rows. There is at least one key.
    OrderBy(Vec<Ordering>),
    /// `Skip(offset).Take(limit)`: leaves out rows at the start, and then all
    /// after the limit.
    Limit {
        /// How many rows to leave out.
        offset: u64,
        /// How many rows to keep, or `None` for all.
        limit: Option<u64>,
    },
}

/// A key to sort by.
#[derive(Debug, Clone)]
pub struct Ordering {
    /// The value to compare.
    pub key: ExpressionNode,
    /// From the largest value to the smallest.
    pub is_descending: bool,
}

/// What a [`Query`] returns.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum QueryResultKind {
    /// The rows, each with the values of all properties.
    Entities,
    /// One row with one value: whether there are rows.
    Any,
    /// One row with one value: the number of rows.
    Count,
    /// One row with one value that is computed from all rows. Null is ignored.
    Aggregate {
        /// How to compute it.
        aggregate: Aggregate,
        /// The value of each row.
        selector: ExpressionNode,
        /// The type of the result.
        db_type: DbType,
    },
}

/// The functions of [`QueryResultKind::Aggregate`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Aggregate {
    /// The smallest value, or null if there is none.
    Min,
    /// The largest value, or null if there is none.
    Max,
    /// The sum, or 0 if there are no values.
    Sum,
    /// The average, or null if there are no values.
    Average,
}

impl Query {
    pub(crate) fn all(entity_type: Arc<EntityType>) -> Self {
        Self { entity_type, key: None, operators: Vec::new(), result: QueryResultKind::Entities }
    }

    pub(crate) fn by_key(entity_type: Arc<EntityType>, key: Vec<DbValue>) -> Self {
        Self { key: Some(key), ..Self::all(entity_type) }
    }

    /// The same query, with expressions that providers can recurse into.
    pub(crate) fn balanced(&self) -> Result<Cow<'_, Self>> {
        let is_shallow = |operator: &QueryOperator| match operator {
            QueryOperator::Where(predicate) => predicate.is_shallow(),
            QueryOperator::OrderBy(orderings) => orderings.iter().all(|o| o.key.is_shallow()),
            QueryOperator::Limit { .. } => true,
        };
        let is_result_shallow = match &self.result {
            QueryResultKind::Aggregate { selector, .. } => selector.is_shallow(),
            _ => true,
        };
        if is_result_shallow && self.operators.iter().all(is_shallow) {
            return Ok(Cow::Borrowed(self));
        }
        let balance = |node: &mut ExpressionNode| -> Result<()> {
            *node = node.balance().ok_or_else(|| {
                Exception::invalid_operation(
                    "The query contains an expression with too many nested operations. Compute a part of it before the \
                     query, or use 'is_in' to compare with many values.",
                )
            })?;
            Ok(())
        };
        let mut query = self.clone();
        for operator in &mut query.operators {
            match operator {
                QueryOperator::Where(predicate) => balance(predicate)?,
                QueryOperator::OrderBy(orderings) => orderings.iter_mut().try_for_each(|o| balance(&mut o.key))?,
                QueryOperator::Limit { .. } => {}
            }
        }
        if let QueryResultKind::Aggregate { selector, .. } = &mut query.result {
            balance(selector)?;
        }
        Ok(Cow::Owned(query))
    }

    /// The order of the rows, or nothing if they have none.
    pub(crate) fn orderings(&self) -> &[Ordering] {
        let orderings = self.operators.iter().rev().find_map(|o| match o {
            QueryOperator::OrderBy(orderings) => Some(&orderings[..]),
            _ => None,
        });
        orderings.unwrap_or_default()
    }

    /// The limit at the end, to change it.
    fn last_limit(&mut self) -> (&mut u64, &mut Option<u64>) {
        if !matches!(self.operators.last(), Some(QueryOperator::Limit { .. })) {
            self.operators.push(QueryOperator::Limit { offset: 0, limit: None });
        }
        match self.operators.last_mut() {
            Some(QueryOperator::Limit { offset, limit }) => (offset, limit),
            _ => unreachable!("added above"),
        }
    }

    pub(crate) fn skip(&mut self, count: u64) {
        let (offset, limit) = self.last_limit();
        *offset = offset.saturating_add(count);
        *limit = limit.map(|l| l.saturating_sub(count));
    }

    pub(crate) fn take(&mut self, count: u64) {
        let (_, limit) = self.last_limit();
        *limit = Some(limit.map_or(count, |l| l.min(count)));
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
    pub(crate) principals: Vec<PrincipalValue>,
}

/// A value that an entry gets from another one that is written before it: a
/// foreign key to a row whose key the database generates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct PrincipalValue {
    /// The index of the property that gets the value.
    pub property: usize,
    /// The position of the other entry in the list passed to
    /// [`IDatabase::save_changes`].
    pub entry: usize,
    /// The index of the property of the other entry that is generated.
    pub principal_property: usize,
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
    /// A [`KeyPropagator`] replaces those that come from
    /// [other entries](Self::principal_values).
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
        if self.principals.iter().any(|v| v.property == property.index) {
            return false;
        }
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

    /// The values that the database generates for entries before this one. The
    /// [current values](Self::current_values) only have placeholders for them,
    /// which a [`KeyPropagator`] replaces.
    pub fn principal_values(&self) -> &[PrincipalValue] {
        &self.principals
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

/// Passes the keys that the database generates in a save on to the foreign
/// keys that refer to them.
#[derive(Debug)]
pub struct KeyPropagator<'a> {
    entries: &'a [UpdateEntry],
    /// By entry and property.
    generated: HashMap<(usize, usize), DbValue>,
}

impl<'a> KeyPropagator<'a> {
    /// For the entries of one save.
    pub fn new(entries: &'a [UpdateEntry]) -> Self {
        Self { entries, generated: HashMap::new() }
    }

    /// Call this with the values that the database has generated for an entry,
    /// before the values of the entries after it are needed.
    pub fn add_generated(&mut self, generated: &GeneratedValues) {
        let entity_type = &self.entries[generated.entry].entity_type;
        if entity_type.referencing_foreign_keys.is_empty() {
            return;
        }
        // The others are not needed again.
        let key = &entity_type.key_set;
        let values = generated.values.iter().filter(|(property, _)| key.contains(*property));
        self.generated.extend(values.map(|(property, value)| ((generated.entry, *property), value.clone())));
    }

    /// The [current values](UpdateEntry::current_values) of an entry, with
    /// those that come from other entries.
    pub fn current_values(&self, entry: usize) -> Result<Cow<'a, [DbValue]>> {
        let update = &self.entries[entry];
        if update.principals.is_empty() {
            return Ok(Cow::Borrowed(&update.current));
        }
        let mut values = update.current.clone();
        for value in &update.principals {
            values[value.property] = self.principal_value(update, value)?;
        }
        Ok(Cow::Owned(values))
    }

    pub(crate) fn principal_value(&self, entry: &UpdateEntry, value: &PrincipalValue) -> Result<DbValue> {
        let Some(generated) = self.generated.get(&(value.entry, value.principal_property)) else {
            return Err(not_returned(&self.entries[value.entry].entity_type, value.principal_property));
        };
        let mut generated = generated.clone();
        entry.entity_type.normalize(value.property, &mut generated)?;
        Ok(generated)
    }
}

pub(crate) fn not_returned(entity_type: &EntityType, property: usize) -> Exception {
    Exception::invalid_operation(format!(
        "The database didn't return the value it generated for the property '{}.{}'.",
        entity_type.name, entity_type.properties[property].name
    ))
}
