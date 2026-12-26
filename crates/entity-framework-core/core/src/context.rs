//! `DbContext`

use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};

use parking_lot::{Mutex, MutexGuard, RwLock};
use rustnet_extensions_logging_abstractions::{ILogger, ILoggerFactory, NullLoggerFactory, log_debug, log_error};
use rustnet_system::{Exception, ExceptionKind, Guid, Result};
use rustnet_threading::CancellationToken;

use crate::change_tracking::state_manager::Key;
use crate::change_tracking::state_manager::{StateManager, owned_without_owner};
use crate::change_tracking::{AnyEntityEntry, ChangeTracker, EntityEntry, EntityState};
use crate::context_property::ContextProperty;
use crate::entity::{Entity, Tracked};
use crate::errors::short_name;
use crate::metadata::{EntityType, Model, ModelBuilder, Navigation};
use crate::options::{CoreOptions, DbContextOptions, DbContextOptionsBuilder};
use crate::query::{
    self, Data, IncludeRoot, QueryFilters, QueryResult, QueryTrackingBehavior, Queryable, Rows, SqlQueryResult,
};
use crate::raw_sql::FormattableSql;
use crate::set::DbSet;
use crate::storage::{DatabaseFuture, IDatabase, IDbContextTransaction, Query, QuerySource, UpdateEntry};
use crate::value::{DbValue, ENTRIES_DATA_KEY, KeyValues};

/// A class that derives from `DbContext`: a struct with
/// `#[derive(DbContext)]`.
///
/// ```
/// use rustnet_entity_framework_core::{DbContext, DbSet, Entity};
///
/// #[derive(Entity)]
/// struct Blog {
///     blog_id: i32,
///     url: String,
/// }
///
/// #[derive(DbContext)]
/// struct BloggingContext {
///     context: DbContext, // the base class
///     blogs: DbSet<Blog>, // the table `blogs`
/// }
/// ```
///
/// Other values that belong to a context, such as the current tenant, are fields
/// of type [`ContextProperty`].
///
/// The derive adds `BloggingContext::new(options)`, and makes the methods of
/// [`DbContext`] available on the struct. Like in C#, a context can override
/// two methods. Write them as functions of the struct, and they are used:
///
/// ```
/// # use rustnet_entity_framework_core::{DbContext, DbSet, Entity};
/// use rustnet_entity_framework_core::{DbContextOptionsBuilder, ModelBuilder};
/// use rustnet_system::Result;
/// # #[derive(Entity)]
/// # struct Blog { blog_id: i32, url: String }
/// # #[derive(DbContext)]
/// # struct BloggingContext { context: DbContext, blogs: DbSet<Blog> }
///
/// impl BloggingContext {
///     /// Configures what attributes can't say. Runs once per context type.
///     fn on_model_creating(model: &mut ModelBuilder) -> Result<()> {
///         model.entity::<Blog>().property(|b| b.url).has_max_length(200);
///         Ok(())
///     }
///
///     /// Changes the options of every new instance.
///     fn on_configuring(options: &mut DbContextOptionsBuilder) -> Result<()> {
///         if !options.is_configured() {
///             // options.use_in_memory_database("blogs");
///         }
///         Ok(())
///     }
/// }
/// ```
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a DbContext",
    note = "add `#[derive(DbContext)]` to `{Self}` and give it a field of type `DbContext`"
)]
pub trait IDbContext: Sized + Send + Sync + 'static {
    /// `new TContext(options)`
    fn from_options(options: DbContextOptions<Self>) -> Result<Self>;

    /// The base class.
    fn context(&self) -> &DbContext;

    /// The struct of a context that exists already, which shares everything with
    /// it. Fails if the context is of another type.
    fn from_context(context: DbContext) -> Result<Self>;
}

pub(crate) struct ContextInner {
    /// The name of the derived type.
    name: &'static str,
    type_id: TypeId,
    /// The values of the `ContextProperty` fields, in their order.
    properties: Mutex<Vec<Arc<dyn Any + Send + Sync>>>,
    options: Arc<CoreOptions>,
    model: Arc<Model>,
    pub(crate) database: Arc<dyn IDatabase>,
    pub(crate) state: Mutex<StateManager>,
    pub(crate) auto_detect_changes: AtomicBool,
    /// Set while a database operation runs.
    busy: AtomicBool,
    update_logger: Arc<dyn ILogger>,
}

/// `ConcurrencyDetector`: marks an operation of a context as running until it
/// is dropped. Providers get one from [`DatabaseFacade::begin_operation`].
#[derive(Debug)]
#[must_use = "the operation ends when the guard is dropped"]
pub struct OperationGuard<'a>(&'a AtomicBool);

impl Drop for OperationGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// An [`OperationGuard`] that keeps the context alive, for a stream of
/// entities.
pub(crate) struct OwnedOperation(pub(crate) Arc<ContextInner>);

impl Drop for OwnedOperation {
    fn drop(&mut self) {
        self.0.busy.store(false, Ordering::Release);
    }
}

/// Ends the save that `entries_to_save` started when it is dropped.
struct Saving<'a>(&'a Mutex<StateManager>);

impl Drop for Saving<'_> {
    fn drop(&mut self) {
        self.0.lock().end_save();
    }
}

impl ContextInner {
    fn enter_critical_section(&self) -> Result<OperationGuard<'_>> {
        if self.busy.swap(true, Ordering::Acquire) {
            return Err(Exception::invalid_operation(
                "A second operation was started on this context instance before a previous operation completed. This is \
                 usually caused by different tasks concurrently using the same instance of DbContext. Give every task a \
                 context of its own, for example with 'add_db_context_factory'.",
            ));
        }
        Ok(OperationGuard(&self.busy))
    }

    pub(crate) fn begin_owned_operation(self: Arc<Self>) -> Result<OwnedOperation> {
        std::mem::forget(self.enter_critical_section()?);
        Ok(OwnedOperation(self))
    }

    /// Runs `ExecuteUpdate` or `ExecuteDelete`.
    pub(crate) async fn execute<'a>(
        &'a self,
        token: &'a CancellationToken,
        operation: impl FnOnce(&'a dyn IDatabase, &'a CancellationToken) -> DatabaseFuture<'a, usize>,
    ) -> Result<usize> {
        token.throw_if_cancellation_requested()?;
        let _section = self.enter_critical_section()?;
        operation(&*self.database, token).await
    }

    pub(crate) async fn query(&self, query: &Query, token: &CancellationToken) -> Result<Vec<Vec<DbValue>>> {
        token.throw_if_cancellation_requested()?;
        let _section = self.enter_critical_section()?;
        self.execute_query(query, token).await
    }

    /// The elements that a query returns, with the entities of its includes.
    pub(crate) async fn read<T: QueryResult, M: QueryTrackingBehavior>(
        &self,
        query: &Query,
        includes: &[IncludeRoot],
        mut filters: QueryFilters<'_>,
        token: &CancellationToken,
    ) -> Result<Vec<M::Result<T>>> {
        token.throw_if_cancellation_requested()?;
        let _section = self.enter_critical_section()?;
        let layout = T::layout(&self.model)?;
        let query = filters.apply(query)?;
        layout.prepare_includes(0, includes, &mut filters)?;
        let rows = self.execute_query(&query, token).await?;
        let mut data = Data::new(&layout, rows)?;
        if !includes.is_empty() || layout.has_owned() {
            let mut entities = Vec::new();
            data.entities(0, &mut entities);
            for (offset, sets) in entities {
                let root = includes.iter().find(|i| i.offset == offset);
                if root.is_some() || sets[0].has_owned() {
                    query::load(self, token, sets, root.map_or(&[], |r| &r.includes), Some(&mut filters)).await?;
                }
            }
        }
        M::read::<T>(Rows { context: self, data })
    }

    /// Reads and tracks the owned entities of a navigation of the tracked entity
    /// with this key.
    pub(crate) async fn load_owned<T: Entity>(
        &self,
        navigation: &Navigation,
        key: &Key,
        token: &CancellationToken,
    ) -> Result<()> {
        token.throw_if_cancellation_requested()?;
        let _section = self.enter_critical_section()?;
        query::load_owned::<T>(self, token, navigation, key).await
    }

    /// The changes to save. The caller has begun the operation.
    async fn entries_to_save(&self, token: &CancellationToken) -> Result<Vec<UpdateEntry>> {
        let mut read = (Vec::new(), Vec::new());
        loop {
            let (ids, rows): (Vec<u64>, Vec<_>) = {
                let mut state = self.lock_detected()?;
                let owners = state.replaced_owners();
                // The application can have changed something while they were read.
                if owners.iter().map(|(id, _)| id).eq(&read.0) {
                    return state.entries_to_save(read.1);
                }
                owners.into_iter().unzip()
            };
            // The row of a replaced entity is updated, so the database doesn't
            // delete what belongs to it.
            read = (ids, query::read_parts(self, token, rows).await?);
        }
    }

    pub(crate) fn model(&self) -> &Arc<Model> {
        &self.model
    }

    /// Without beginning an operation.
    pub(crate) async fn execute_query(&self, query: &Query, token: &CancellationToken) -> Result<Vec<Vec<DbValue>>> {
        if query.has_impossible_key() {
            return Ok(Vec::new());
        }
        let translated = query.translated()?;
        let mut rows = self.database.query(&translated.query, token).await?;
        translated.rows.convert(&mut rows)?;
        // A row with the key can be of another type in the hierarchy.
        if let (Some(_), Some(entity_type)) = (&query.key, query.source.entity_type()) {
            let mut found = Vec::with_capacity(rows.len());
            for mut row in rows {
                if entity_type.is_met_by(&mut row)? {
                    found.push(row);
                }
            }
            return Ok(found);
        }
        Ok(rows)
    }

    /// The state after looking for changes, unless that is turned off.
    pub(crate) fn lock_detected(&self) -> Result<MutexGuard<'_, StateManager>> {
        let mut state = self.state.lock();
        if self.auto_detect_changes.load(Ordering::Relaxed) {
            state.detect_changes()?;
        }
        Ok(state)
    }

    pub(crate) fn entity_type<T: Entity>(&self) -> Result<&Arc<EntityType>> {
        self.model.find_entity_type::<T>().ok_or_else(|| {
            Exception::invalid_operation(format!(
                "Cannot create a DbSet for '{}' because this type is not included in the model for the context.",
                short_name(std::any::type_name::<T>())
            ))
        })
    }
}

/// `DbContext`: a session with the database. It tracks the entities that are
/// read and added, and writes the changes with
/// [`save_changes_async`](Self::save_changes_async).
///
/// A context is meant for one unit of work, such as one web request: create
/// it, use it and drop it. Applications use a struct of their own that has a
/// field of this type and `#[derive(DbContext)]`; see [`IDbContext`].
///
/// All methods take `&self`, so a context works as an `Arc` from the
/// container. It still runs one database operation at a time and reports an
/// error for a second one, like .NET.
#[derive(Clone)]
pub struct DbContext {
    pub(crate) inner: Arc<ContextInner>,
}

type ModelCache = HashMap<(TypeId, String), Arc<Model>>;

/// The models that have been built, by context type and provider.
static MODELS: LazyLock<RwLock<ModelCache>> = LazyLock::new(Default::default);

impl DbContext {
    /// The base constructor, called by the derive.
    #[doc(hidden)]
    pub fn __new<TContext: Any>(
        options: DbContextOptions<TContext>,
        on_configuring: fn(&mut DbContextOptionsBuilder) -> Result<()>,
        create_model: fn(&mut ModelBuilder) -> Result<()>,
    ) -> Result<Self> {
        let mut builder = DbContextOptionsBuilder::from_core((**options.core()).clone());
        on_configuring(&mut builder)?;
        let options = Arc::new(builder.into_core());
        let name = short_name(std::any::type_name::<TContext>());
        let provider = options.provider().ok_or_else(|| {
            Exception::invalid_operation(
                "No database provider has been configured for this DbContext. A provider can be configured by writing an \
                 'on_configuring' function for the context or by using 'add_db_context' on the service collection.",
            )
        })?;

        let model_key = (TypeId::of::<TContext>(), provider.name().to_owned());
        let cached = MODELS.read().get(&model_key).cloned();
        let model = match cached {
            Some(model) => model,
            None => {
                // Not under the lock: this runs code of the application. If
                // two threads get here, the first model stays.
                let mut builder = ModelBuilder::new();
                create_model(&mut builder)?;
                let model = Arc::new(builder.finalize_model()?);
                MODELS.write().entry(model_key).or_insert(model).clone()
            }
        };

        let loggers: &dyn ILoggerFactory = match options.logger_factory() {
            Some(factory) => &**factory,
            None => &NullLoggerFactory,
        };
        let logger = loggers.create_logger("Microsoft.EntityFrameworkCore.Infrastructure");
        log_debug!(
            logger,
            event_id = 10403,
            "Entity Framework Core {Version} initialized '{ContextType}' using provider '{Provider}'",
            env!("CARGO_PKG_VERSION"),
            name,
            provider.name()
        );
        let update_logger = loggers.create_logger("Microsoft.EntityFrameworkCore.Update");
        let database = provider.create_database(&model, &options)?;
        let state =
            Mutex::new(StateManager::new(model.clone(), database.clone(), options.is_sensitive_data_logging_enabled()));
        let context = Self {
            inner: Arc::new(ContextInner {
                name,
                type_id: TypeId::of::<TContext>(),
                properties: Mutex::new(Vec::new()),
                options,
                model,
                database,
                state,
                auto_detect_changes: AtomicBool::new(true),
                busy: AtomicBool::new(false),
                update_logger,
            }),
        };
        #[cfg(feature = "design")]
        crate::design::on_context_created::<TContext>(&context);
        Ok(context)
    }

    /// Fails if this is the context of another struct; called by the derive.
    #[doc(hidden)]
    pub fn __check_type<TContext: Any>(&self) -> Result<()> {
        if self.inner.type_id == TypeId::of::<TContext>() {
            return Ok(());
        }
        Err(Exception::invalid_operation(format!(
            "A '{}' was expected, but the context is a '{}'. A query filter that uses the context must name the type of \
             the context that the model belongs to.",
            short_name(std::any::type_name::<TContext>()),
            self.inner.name
        )))
    }

    /// The value of the field at `index` among those of type `ContextProperty`;
    /// called by the derive, in the order of the fields.
    #[doc(hidden)]
    pub fn __property<T: Default + Send + Sync + 'static>(&self, index: usize) -> ContextProperty<T> {
        let find = || {
            let properties = self.inner.properties.lock();
            properties.get(index).map(|p| p.downcast_ref::<ContextProperty<T>>().expect("the fields stay").clone())
        };
        find().unwrap_or_else(|| {
            // Not under the lock: this runs code of the application.
            let property = ContextProperty::new(T::default());
            self.inner.properties.lock().push(Arc::new(property.clone()));
            property
        })
    }

    /// `Set<T>()`: the entities of a type, which must be part of the model.
    pub fn set<T: Entity>(&self) -> Result<DbSet<T>> {
        // CoreStrings.InvalidSetTypeOwned
        const { assert!(!T::IS_OWNED, "an owned type has no `DbSet`: its entities are read with their owners") };
        DbSet::new(self.inner.clone())
    }

    /// `Model`: the entity types and how they map to tables.
    pub fn model(&self) -> &Arc<Model> {
        &self.inner.model
    }

    /// The options, including what `on_configuring` changed.
    pub fn options(&self) -> &Arc<CoreOptions> {
        &self.inner.options
    }

    /// `ChangeTracker`
    pub fn change_tracker(&self) -> ChangeTracker {
        ChangeTracker { context: self.inner.clone() }
    }

    /// `Database`: creates and deletes the database, and starts transactions.
    pub fn database(&self) -> DatabaseFacade {
        DatabaseFacade { context: self.inner.clone() }
    }

    /// `Entry(entity)`: what the context knows about an entity.
    pub fn entry<T: Entity>(&self, entity: &Tracked<T>) -> Result<EntityEntry<T>> {
        let entry = self.new_entry(entity.clone())?;
        if self.inner.auto_detect_changes.load(Ordering::Relaxed) {
            entry.detect_changes()?;
        }
        Ok(entry)
    }

    fn new_entry<T: Entity>(&self, entity: Tracked<T>) -> Result<EntityEntry<T>> {
        let entity_type = if T::IS_OWNED {
            // It depends on the owner, which says the type and the key. The owner
            // can have got it a moment ago.
            let find = |state: &StateManager| state.find(entity.address()).map(|e| e.entity_type.clone());
            let known = find(&self.inner.state.lock());
            let known = known.map_or_else(|| self.inner.lock_detected().map(|state| find(&state)), |e| Ok(Some(e)))?;
            known.ok_or_else(|| owned_without_owner(short_name(std::any::type_name::<T>())))?
        } else {
            self.inner.model.type_of(&*entity.as_cell(), self.inner.entity_type::<T>()?).clone()
        };
        Ok(EntityEntry { context: self.inner.clone(), entity_type, entity })
    }

    fn track<T: Entity>(&self, entity: Tracked<T>, target: EntityState) -> Result<EntityEntry<T>> {
        let entry = self.new_entry(entity)?;
        self.inner.state.lock().attach(entry.entity.as_cell(), &entry.entity_type, target)?;
        Ok(entry)
    }

    /// `Add(entity)`: tracks a new entity, which
    /// [`save_changes_async`](Self::save_changes_async) inserts. A key that
    /// is generated and isn't set gets a value, now or when it is saved.
    pub fn add<T: Entity>(&self, entity: impl Into<Tracked<T>>) -> Result<EntityEntry<T>> {
        self.track(entity.into(), EntityState::Added)
    }

    /// `Attach(entity)`: tracks an entity that is stored already and hasn't
    /// changed. An entity whose generated key isn't set is added instead.
    pub fn attach<T: Entity>(&self, entity: impl Into<Tracked<T>>) -> Result<EntityEntry<T>> {
        self.track(entity.into(), EntityState::Unchanged)
    }

    /// `Update(entity)`: tracks an entity that is stored already, and writes
    /// all its properties. An entity whose generated key isn't set is added
    /// instead. An entity that this context has read doesn't need it: the
    /// context finds its changes.
    pub fn update<T: Entity>(&self, entity: impl Into<Tracked<T>>) -> Result<EntityEntry<T>> {
        self.track(entity.into(), EntityState::Modified)
    }

    /// `Remove(entity)`: deletes the entity when the changes are saved. An
    /// entity that isn't saved yet is forgotten.
    pub fn remove<T: Entity>(&self, entity: impl Into<Tracked<T>>) -> Result<EntityEntry<T>> {
        let entry = self.new_entry(entity.into())?;
        self.inner.state.lock().remove(entry.entity.as_cell(), &entry.entity_type)?;
        Ok(entry)
    }

    /// `FindAsync<T>(key)`; see [`DbSet::find_async`].
    pub async fn find_async<T: Entity>(&self, key: impl KeyValues) -> Result<Option<Tracked<T>>> {
        let key = key.into_key_values();
        self.set::<T>()?.find(key, &CancellationToken::default()).await
    }

    /// `SaveChangesAsync()`: writes all changes to the database, all of them
    /// or none, and returns the number of rows written.
    ///
    /// Fails with a `DbUpdateConcurrencyException` when a row was changed or
    /// deleted by someone else, and with a `DbUpdateException` when the
    /// database rejects a change. The entities keep their states then, so the
    /// call can be repeated; [`failed_entries`](Self::failed_entries) says
    /// which ones are the cause.
    ///
    /// Entities can change while they are being saved, and the next save
    /// writes those changes. Their [state](EntityEntry::set_state) can't: that
    /// is an error, for example when one is removed.
    pub async fn save_changes_async(&self) -> Result<usize> {
        self.save(true, &CancellationToken::default()).await
    }

    /// `SaveChangesAsync(cancellationToken)`
    pub async fn save_changes_async_with_token(&self, token: &CancellationToken) -> Result<usize> {
        self.save(true, token).await
    }

    /// `SaveChangesAsync(acceptAllChangesOnSuccess)`: with `false`, the
    /// entities keep their states until
    /// [`accept_all_changes`](ChangeTracker::accept_all_changes) is called.
    /// So if the transaction is rolled back, the save can be repeated.
    pub async fn save_changes_async_accepting(&self, accept_all_changes_on_success: bool) -> Result<usize> {
        self.save(accept_all_changes_on_success, &CancellationToken::default()).await
    }

    async fn save(&self, accept: bool, token: &CancellationToken) -> Result<usize> {
        let inner = &*self.inner;
        let logger = &*inner.update_logger;
        log_debug!(logger, event_id = 10004, "SaveChanges starting for '{ContextType}'.", inner.name);
        let result = self.save_entries(accept, token).await;
        match &result {
            Ok(count) => log_debug!(
                logger,
                event_id = 10005,
                "SaveChanges completed for '{ContextType}' with {SavedCount} entities written to the database.",
                inner.name,
                *count
            ),
            Err(error) if error.is(&ExceptionKind::OperationCanceledException) => log_debug!(
                logger,
                event_id = 10007,
                "A cancellation occurred while saving changes for context type '{ContextType}'.",
                inner.name
            ),
            // As in .NET, conflicts are expected and only logged at Debug.
            Err(error) if error.is(&ExceptionKind::DbUpdateConcurrencyException) => {
                log_debug!(logger, exception = error, event_id = 10006, "{Error}", error.message())
            }
            Err(error) => log_error!(
                logger,
                exception = error,
                event_id = 10000,
                "An exception occurred in the database while saving changes for context type '{ContextType}'.",
                inner.name
            ),
        }
        result
    }

    async fn save_entries(&self, accept: bool, token: &CancellationToken) -> Result<usize> {
        let inner = &*self.inner;
        token.throw_if_cancellation_requested()?;
        let _section = inner.enter_critical_section()?;
        let entries: Vec<UpdateEntry> = inner.entries_to_save(token).await?;
        // From here on, also when this future is dropped.
        let _saving = Saving(&inner.state);
        if let Some(entry) = entries.iter().find(|e| e.entity_type().is_view()) {
            // RelationalStrings.ReadonlyEntitySaved
            return Err(Exception::invalid_operation(format!(
                "The entity type '{}' is not mapped to a table, therefore the entities cannot be persisted to the \
                 database. Call 'to_table' in 'on_model_creating' to map it to a table.",
                entry.entity_type().name()
            )));
        }
        if entries.is_empty() {
            return Ok(0);
        }
        let saved = inner.database.save_changes(&entries, token).await?;
        let rows_affected = saved.rows_affected;
        inner.state.lock().complete_save(entries, saved, accept)?;
        Ok(rows_affected)
    }

    /// `DbUpdateException.Entries`: the entities that made
    /// [`save_changes_async`](Self::save_changes_async) fail with a
    /// `DbUpdateException` or `DbUpdateConcurrencyException`. Empty for other
    /// exceptions.
    ///
    /// ```
    /// # use rustnet_entity_framework_core::*;
    /// # use rustnet_system::{ExceptionKind, Result};
    /// # #[derive(Entity, Default)]
    /// # struct Blog { blog_id: i32, url: String, #[concurrency_check] version: i32 }
    /// /// Saves the changes even if someone else has changed the blogs.
    /// async fn save_mine(context: &DbContext) -> Result<usize> {
    ///     loop {
    ///         match context.save_changes_async().await {
    ///             Err(error) if error.is(&ExceptionKind::DbUpdateConcurrencyException) => {
    ///                 for entry in context.failed_entries(&error) {
    ///                     let Some(blog) = entry.downcast::<Blog>() else { return Err(error) };
    ///                     match blog.get_database_values_async().await? {
    ///                         Some(stored) => blog.set_original_values(&stored)?,
    ///                         None => return Err(error), // deleted
    ///                     }
    ///                 }
    ///             }
    ///             result => return result,
    ///         }
    ///     }
    /// }
    /// ```
    pub fn failed_entries(&self, exception: &Exception) -> Vec<AnyEntityEntry> {
        if !exception.is(&ExceptionKind::DbUpdateException) {
            return Vec::new();
        }
        let state = self.inner.state.lock();
        let ids =
            exception.data().iter().filter(|(key, _)| key == ENTRIES_DATA_KEY).flat_map(|(_, ids)| ids.split(','));
        ids.filter_map(|id| state.get(id.parse().ok()?))
            .map(|entry| AnyEntityEntry {
                context: self.inner.clone(),
                entity_type: entry.entity_type.clone(),
                entity: entry.entity.clone(),
            })
            .collect()
    }
}

impl fmt::Debug for DbContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct(self.inner.name).field("options", &self.inner.options).finish_non_exhaustive()
    }
}

/// `DatabaseFacade`: operations on the database as a whole. Returned by
/// `context.database()`.
#[derive(Clone)]
pub struct DatabaseFacade {
    context: Arc<ContextInner>,
}

impl DatabaseFacade {
    /// `ProviderName`
    pub fn provider_name(&self) -> &str {
        self.context.options.provider().map_or("", |p| p.name())
    }

    /// `EnsureCreatedAsync()`: creates the database and its tables if it
    /// doesn't exist. Returns whether it was created.
    pub async fn ensure_created_async(&self) -> Result<bool> {
        self.ensure_created_async_with_token(&CancellationToken::default()).await
    }

    /// `EnsureCreatedAsync(cancellationToken)`
    pub async fn ensure_created_async_with_token(&self, token: &CancellationToken) -> Result<bool> {
        token.throw_if_cancellation_requested()?;
        let _section = self.context.enter_critical_section()?;
        self.context.database.ensure_created(token).await
    }

    /// `EnsureDeletedAsync()`: deletes the database, with all its data, if it
    /// exists. Returns whether it was deleted.
    pub async fn ensure_deleted_async(&self) -> Result<bool> {
        self.ensure_deleted_async_with_token(&CancellationToken::default()).await
    }

    /// `EnsureDeletedAsync(cancellationToken)`
    pub async fn ensure_deleted_async_with_token(&self, token: &CancellationToken) -> Result<bool> {
        token.throw_if_cancellation_requested()?;
        let _section = self.context.enter_critical_section()?;
        self.context.database.ensure_deleted(token).await
    }

    /// `CanConnectAsync()`: whether the database is available.
    pub async fn can_connect_async(&self) -> Result<bool> {
        self.can_connect_async_with_token(&CancellationToken::default()).await
    }

    /// `CanConnectAsync(cancellationToken)`
    pub async fn can_connect_async_with_token(&self, token: &CancellationToken) -> Result<bool> {
        token.throw_if_cancellation_requested()?;
        let _section = self.context.enter_critical_section()?;
        self.context.database.can_connect(token).await
    }

    /// `BeginTransactionAsync()`: starts a transaction. The operations of the
    /// context are part of it until it is committed or rolled back.
    ///
    /// `save_changes_async` needs none: it writes all changes or none. Use one
    /// to combine several saves, or a query and a save.
    ///
    /// ```
    /// # use rustnet_entity_framework_core::*;
    /// # use rustnet_system::Result;
    /// # #[derive(Entity, Default)]
    /// # struct Account { id: i32, balance: i64 }
    /// async fn transfer(db: &DbContext, from: &Tracked<Account>, to: &Tracked<Account>) -> Result<()> {
    ///     let transaction = db.database().begin_transaction_async().await?;
    ///     from.write().balance -= 100;
    ///     db.save_changes_async().await?; // an error here rolls back
    ///     to.write().balance += 100;
    ///     db.save_changes_async().await?;
    ///     transaction.commit_async().await
    /// }
    /// ```
    pub async fn begin_transaction_async(&self) -> Result<DbContextTransaction> {
        self.begin_transaction_async_with_token(&CancellationToken::default()).await
    }

    /// `BeginTransactionAsync(cancellationToken)`
    pub async fn begin_transaction_async_with_token(&self, token: &CancellationToken) -> Result<DbContextTransaction> {
        token.throw_if_cancellation_requested()?;
        let _section = self.context.enter_critical_section()?;
        let transaction = self.context.database.begin_transaction(token).await?;
        Ok(DbContextTransaction { context: self.context.clone(), transaction })
    }

    /// `CurrentTransaction`: the transaction that was started with
    /// [`begin_transaction_async`](Self::begin_transaction_async), or `None`
    /// if there is none or it has ended.
    pub fn current_transaction(&self) -> Option<DbContextTransaction> {
        let transaction = self.context.database.current_transaction()?;
        Some(DbContextTransaction { context: self.context.clone(), transaction })
    }

    /// `CommitTransactionAsync()`: commits the current transaction.
    pub async fn commit_transaction_async(&self) -> Result<()> {
        self.required_transaction()?.commit_async().await
    }

    /// `RollbackTransactionAsync()`: rolls the current transaction back.
    pub async fn rollback_transaction_async(&self) -> Result<()> {
        self.required_transaction()?.rollback_async().await
    }

    fn required_transaction(&self) -> Result<DbContextTransaction> {
        self.current_transaction()
            .ok_or_else(|| Exception::invalid_operation("The connection does not have any active transactions."))
    }

    /// For providers: what [`IDatabase::provider_services`] returns, if it is
    /// a `T`. Their methods on this type are extension traits that start with
    /// this.
    pub fn provider_services<T: Any>(&self) -> Option<&T> {
        self.context.database.provider_services()?.downcast_ref()
    }

    /// For providers: the query of `SqlQuery`.
    #[doc(hidden)]
    pub fn __sql_query<T: SqlQueryResult>(&self, sql: FormattableSql) -> Queryable<T> {
        Queryable::from_source(self.context.clone(), QuerySource::ColumnSql(T::sql_columns().into(), sql))
    }

    /// For providers: marks an operation of the context as running, or fails
    /// if there is one already.
    pub fn begin_operation(&self) -> Result<OperationGuard<'_>> {
        self.context.enter_critical_section()
    }
}

/// `IDbContextTransaction`: a transaction, started with
/// [`begin_transaction_async`](DatabaseFacade::begin_transaction_async).
///
/// It is rolled back when it is dropped without
/// [`commit_async`](Self::commit_async), so an early return with `?` leaves
/// nothing behind in the database. The entities keep their values and states
/// then; a context whose changes were rolled back is best dropped too.
#[derive(Clone)]
#[must_use = "a transaction is rolled back when it is dropped"]
pub struct DbContextTransaction {
    context: Arc<ContextInner>,
    transaction: Arc<dyn IDbContextTransaction>,
}

impl DbContextTransaction {
    /// `TransactionId`: identifies the transaction in the log.
    pub fn transaction_id(&self) -> Guid {
        self.transaction.transaction_id()
    }

    /// `CommitAsync()`
    pub async fn commit_async(&self) -> Result<()> {
        self.commit_async_with_token(&CancellationToken::default()).await
    }

    /// `CommitAsync(cancellationToken)`
    pub async fn commit_async_with_token(&self, token: &CancellationToken) -> Result<()> {
        token.throw_if_cancellation_requested()?;
        let _section = self.context.enter_critical_section()?;
        self.transaction.commit(token).await
    }

    /// `RollbackAsync()`
    pub async fn rollback_async(&self) -> Result<()> {
        self.rollback_async_with_token(&CancellationToken::default()).await
    }

    /// `RollbackAsync(cancellationToken)`
    pub async fn rollback_async_with_token(&self, token: &CancellationToken) -> Result<()> {
        token.throw_if_cancellation_requested()?;
        let _section = self.context.enter_critical_section()?;
        self.transaction.rollback(token).await
    }

    /// `SupportsSavepoints`
    pub fn supports_savepoints(&self) -> bool {
        self.transaction.supports_savepoints()
    }

    /// `CreateSavepointAsync(name)`: marks a point in the transaction that
    /// [`rollback_to_savepoint_async`](Self::rollback_to_savepoint_async)
    /// returns to.
    pub async fn create_savepoint_async(&self, name: &str) -> Result<()> {
        let _section = self.context.enter_critical_section()?;
        self.transaction.create_savepoint(name, &CancellationToken::default()).await
    }

    /// `RollbackToSavepointAsync(name)`: undoes what was done since the
    /// savepoint was created. The transaction goes on.
    pub async fn rollback_to_savepoint_async(&self, name: &str) -> Result<()> {
        let _section = self.context.enter_critical_section()?;
        self.transaction.rollback_to_savepoint(name, &CancellationToken::default()).await
    }

    /// `ReleaseSavepointAsync(name)`: forgets a savepoint and keeps the
    /// changes.
    pub async fn release_savepoint_async(&self, name: &str) -> Result<()> {
        let _section = self.context.enter_critical_section()?;
        self.transaction.release_savepoint(name, &CancellationToken::default()).await
    }
}

impl fmt::Debug for DbContextTransaction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DbContextTransaction").field("transaction_id", &self.transaction_id()).finish()
    }
}

impl fmt::Debug for DatabaseFacade {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DatabaseFacade").field("provider_name", &self.provider_name()).finish()
    }
}

/// The functions a context has when it doesn't declare its own. Functions of
/// the struct itself win over these, which makes them work like overrides.
#[doc(hidden)]
pub trait DbContextDefaults {
    fn on_configuring(_options: &mut DbContextOptionsBuilder) -> Result<()> {
        Ok(())
    }

    fn on_model_creating(_model: &mut ModelBuilder) -> Result<()> {
        Ok(())
    }
}

impl<T: IDbContext> DbContextDefaults for T {}

/// Adds the type of a `DbSet` field to the model; used by the derive.
#[doc(hidden)]
pub fn __add_set<T: Entity>(model: &mut ModelBuilder, set_name: &'static str) {
    model.add_set::<T>(set_name);
}
