//! The provider.

use std::sync::Arc;

use parking_lot::Mutex;
use rustnet_entity_framework_core::metadata::{EntityType, Model, Property};
use rustnet_entity_framework_core::storage::{
    DatabaseFuture, ExecuteTarget, IDatabase, IDatabaseProvider, IDbContextTransaction, PropertySetter, Query,
    SaveResult, UpdateEntry,
};
use rustnet_entity_framework_core::{CoreOptions, DbValue};
use rustnet_system::{Exception, Result};
use rustnet_threading::CancellationToken;

use crate::store::{SaveOptions, Store};

/// `InMemoryOptionsExtension`
pub(crate) struct InMemoryDatabaseProvider {
    pub(crate) store: Arc<Mutex<Store>>,
    pub(crate) null_checks: bool,
}

impl IDatabaseProvider for InMemoryDatabaseProvider {
    fn name(&self) -> &str {
        env!("CARGO_PKG_NAME")
    }

    fn create_database(&self, model: &Arc<Model>, options: &CoreOptions) -> Result<Arc<dyn IDatabase>> {
        let options =
            SaveOptions { null_checks: self.null_checks, sensitive: options.is_sensitive_data_logging_enabled() };
        Ok(Arc::new(InMemoryDatabase { store: self.store.clone(), model: model.clone(), options }))
    }
}

struct InMemoryDatabase {
    store: Arc<Mutex<Store>>,
    model: Arc<Model>,
    options: SaveOptions,
}

impl IDatabase for InMemoryDatabase {
    fn query<'a>(&'a self, query: &'a Query, _token: &'a CancellationToken) -> DatabaseFuture<'a, Vec<Vec<DbValue>>> {
        Box::pin(async move { self.store.lock().query(query) })
    }

    fn execute_delete<'a>(
        &'a self,
        query: &'a Query,
        target: &'a ExecuteTarget,
        _token: &'a CancellationToken,
    ) -> DatabaseFuture<'a, usize> {
        Box::pin(async move { self.store.lock().execute_delete(query, target, &self.model) })
    }

    fn execute_update<'a>(
        &'a self,
        query: &'a Query,
        target: &'a ExecuteTarget,
        setters: &'a [PropertySetter],
        _token: &'a CancellationToken,
    ) -> DatabaseFuture<'a, usize> {
        Box::pin(async move { self.store.lock().execute_update(query, target, setters, self.options) })
    }

    fn query_string(&self, _query: &Query) -> Result<String> {
        // InMemoryStrings.NoQueryStrings
        Err(Exception::not_supported(
            "There is no query string because the in-memory provider does not use a string-based query language.",
        ))
    }

    fn save_changes<'a>(
        &'a self,
        entries: &'a [UpdateEntry],
        _token: &'a CancellationToken,
    ) -> DatabaseFuture<'a, SaveResult> {
        Box::pin(async move { self.store.lock().save(entries, &self.model, self.options) })
    }

    fn generate_value(&self, entity_type: &EntityType, property: &Property) -> Result<Option<DbValue>> {
        if !property.db_type().is_integer() {
            return Ok(None);
        }
        if let Some(default) = property.default_value() {
            return Ok(Some(default.clone()));
        }
        self.store.lock().next_integer(entity_type, property).map(Some)
    }

    fn ensure_created<'a>(&'a self, _token: &'a CancellationToken) -> DatabaseFuture<'a, bool> {
        Box::pin(async move { Ok(self.store.lock().ensure_created()) })
    }

    fn ensure_deleted<'a>(&'a self, _token: &'a CancellationToken) -> DatabaseFuture<'a, bool> {
        Box::pin(async move { Ok(self.store.lock().clear()) })
    }

    fn can_connect<'a>(&'a self, _token: &'a CancellationToken) -> DatabaseFuture<'a, bool> {
        Box::pin(async move { Ok(true) })
    }

    fn begin_transaction<'a>(
        &'a self,
        _token: &'a CancellationToken,
    ) -> DatabaseFuture<'a, Arc<dyn IDbContextTransaction>> {
        // InMemoryEventId.TransactionIgnoredWarning, which is an error by default.
        Box::pin(async {
            Err(Exception::invalid_operation(
                "Transactions are not supported by the in-memory store. \
                 See https://go.microsoft.com/fwlink/?LinkId=800142",
            ))
        })
    }
}
