//! The tables.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::sync::{Arc, LazyLock};

use parking_lot::Mutex;
use rustnet_entity_framework_core::metadata::{EntityType, Model, Property};
use rustnet_entity_framework_core::storage::{
    ExecuteTarget, GeneratedValues, KeyPropagator, PropertySetter, Query, QuerySource, SaveResult, UpdateEntry,
    db_update_concurrency_exception, db_update_exception, format_properties, format_values,
};
use rustnet_entity_framework_core::{DbType, DbValue, EntityState};
use rustnet_system::{Exception, Guid, Result};

use crate::query;

pub(crate) type Row = Vec<DbValue>;
type Key = Vec<DbValue>;

/// `InMemoryDatabaseRoot`: a place for databases. Contexts share a database
/// when their options have the same root and the same name.
#[derive(Clone, Default)]
pub struct InMemoryDatabaseRoot {
    stores: Arc<Mutex<HashMap<String, Arc<Mutex<Store>>>>>,
}

impl InMemoryDatabaseRoot {
    /// `new InMemoryDatabaseRoot()`: without any databases.
    pub fn new() -> Self {
        Self::default()
    }

    /// The root that is used when the options don't have one.
    pub(crate) fn shared() -> Self {
        static SHARED: LazyLock<InMemoryDatabaseRoot> = LazyLock::new(InMemoryDatabaseRoot::new);
        SHARED.clone()
    }

    pub(crate) fn store(&self, name: String) -> Arc<Mutex<Store>> {
        self.stores.lock().entry(name).or_default().clone()
    }
}

impl fmt::Debug for InMemoryDatabaseRoot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_set().entries(self.stores.lock().keys()).finish()
    }
}

/// `InMemoryStore`: a database.
#[derive(Default)]
pub(crate) struct Store {
    /// By the full name of the entity type at the top of the hierarchy.
    tables: HashMap<String, Table>,
    is_created: bool,
    /// The last row version, for the whole database like in SQL Server.
    row_version: u64,
}

#[derive(Default)]
struct Table {
    /// By insertion number, so that rows are read in the order they were
    /// added.
    rows: BTreeMap<u64, Row>,
    by_key: HashMap<Key, u64>,
    next_row: u64,
    /// The largest integer handed out or stored, by property.
    last_integers: HashMap<usize, i128>,
}

/// How to take back a change.
enum Undo {
    Insert(u64),
    Restore(u64, Row),
}

/// What [`Store::save`] needs to know about the options.
#[derive(Clone, Copy)]
pub(crate) struct SaveOptions {
    pub(crate) null_checks: bool,
    pub(crate) sensitive: bool,
}

impl Store {
    pub(crate) fn ensure_created(&mut self) -> bool {
        !std::mem::replace(&mut self.is_created, true)
    }

    /// `Clear()`
    pub(crate) fn clear(&mut self) -> bool {
        let existed = self.is_created || !self.tables.is_empty();
        *self = Self::default();
        existed
    }

    pub(crate) fn query(&self, query: &Query) -> Result<Vec<Row>> {
        match (&query.key, &query.source) {
            (Some(key), QuerySource::Table(entity_type)) => {
                let table = self.tables.get(entity_type.root_type_name());
                let row = table.and_then(|t| Some(t.rows[t.by_key.get(key)?].clone()));
                Ok(row.into_iter().collect())
            }
            _ => query::run(query, self),
        }
    }

    /// The rows of a table, in the order they were added.
    pub(crate) fn rows(&self, entity_type: &EntityType) -> impl Iterator<Item = &Row> {
        self.tables.get(entity_type.root_type_name()).into_iter().flat_map(|t| t.rows.values())
    }

    /// `InMemoryIntegerValueGenerator.Next`
    pub(crate) fn next_integer(&mut self, entity_type: &EntityType, property: &Property) -> Result<DbValue> {
        let table = self.table(entity_type);
        let next = table.last_integer(property.index()) + 1;
        let value = DbValue::from_integer(next, property.db_type()).ok_or_else(|| {
            Exception::overflow_with_message(format!(
                "There are no values of type '{}' left for the property '{}.{}'.",
                property.db_type().type_name(),
                entity_type.name(),
                property.name()
            ))
        })?;
        table.last_integers.insert(property.index(), next);
        Ok(value)
    }

    fn table(&mut self, entity_type: &EntityType) -> &mut Table {
        if !self.tables.contains_key(entity_type.root_type_name()) {
            self.tables.insert(entity_type.root_type_name().to_owned(), Table::default());
        }
        self.tables.get_mut(entity_type.root_type_name()).expect("inserted above")
    }

    /// `ExecuteTransaction`: applies all entries, or none.
    pub(crate) fn save(&mut self, entries: &[UpdateEntry], model: &Model, options: SaveOptions) -> Result<SaveResult> {
        self.is_created = true;
        let mut undo: Vec<(&EntityType, Undo)> = Vec::new();
        let mut generated_values = Vec::new();
        let mut keys = KeyPropagator::new(entries);
        for (position, entry) in entries.iter().enumerate() {
            let result = keys.current_values(position).and_then(|current| {
                let values = self.generate_values(entry)?;
                let mut add = |change| undo.push((entry.entity_type(), change));
                self.table(entry.entity_type()).apply(entry, &current, &values, options, &mut add)?;
                if entry.entity_state() == EntityState::Deleted {
                    // Those that the context tracks are gone already.
                    self.delete_parts(entry.entity_type(), &[entry.original_values().to_vec()], model, &mut undo);
                }
                Ok(values)
            });
            match result {
                Ok(values) if values.is_empty() => {}
                Ok(values) => {
                    let values = GeneratedValues { entry: position, values };
                    keys.add_generated(&values);
                    generated_values.push(values);
                }
                Err(error) => {
                    for (entity_type, change) in undo.into_iter().rev() {
                        self.table(entity_type).undo(entity_type, change);
                    }
                    return Err(error);
                }
            }
        }
        Ok(SaveResult { rows_affected: entries.len(), generated_values })
    }

    /// `ExecuteDelete`
    pub(crate) fn execute_delete(&mut self, query: &Query, target: &ExecuteTarget, model: &Model) -> Result<usize> {
        // Only a table without rows has no key.
        let Some(key) = &target.key else { return Ok(0) };
        let rows = query::run_update(query, key, &[], self)?;
        let table = self.table(&target.entity_type);
        let deleted = rows.iter().filter_map(|(key, _)| table.rows.remove(&table.by_key.remove(key)?));
        let deleted: Vec<Row> = deleted.collect();
        self.delete_parts(&target.entity_type, &deleted, model, &mut Vec::new());
        Ok(rows.len())
    }

    /// Deletes the rows of owned types that belong to deleted rows, as a cascade
    /// does in SQL databases. Other dependents stay, as in .NET.
    fn delete_parts<'m>(
        &mut self,
        owner: &EntityType,
        rows: &[Row],
        model: &'m Model,
        undo: &mut Vec<(&'m EntityType, Undo)>,
    ) {
        for foreign_key in model.foreign_keys().iter().filter(|fk| fk.is_ownership()) {
            let entity_type = |position: usize| &*model.entity_types()[position];
            if entity_type(foreign_key.principal_entity_type()).root_type() != owner.root_type() {
                continue;
            }
            let part = entity_type(foreign_key.declaring_entity_type());
            let key = |row: &Row, properties: &[usize]| -> Key { properties.iter().map(|p| row[*p].clone()).collect() };
            let owners: HashSet<Key> = rows.iter().map(|row| key(row, foreign_key.principal_properties())).collect();
            let table = self.table(part);
            let is_part = |(_, row): &(&u64, &Row)| owners.contains(&key(row, foreign_key.properties()));
            let found: Vec<u64> = table.rows.iter().filter(is_part).map(|(id, _)| *id).collect();
            if found.is_empty() {
                continue;
            }
            let mut deleted = Vec::with_capacity(found.len());
            for id in found {
                let row = table.rows.remove(&id).expect("found above");
                table.by_key.remove(&part.key_values(&row));
                undo.push((part, Undo::Restore(id, row.clone())));
                deleted.push(row);
            }
            self.delete_parts(part, &deleted, model, undo);
        }
    }

    /// `ExecuteUpdate`: changes all rows, or none.
    pub(crate) fn execute_update(
        &mut self,
        query: &Query,
        target: &ExecuteTarget,
        setters: &[PropertySetter],
        options: SaveOptions,
    ) -> Result<usize> {
        let Some(key) = &target.key else { return Ok(0) };
        let entity_type = &target.entity_type;
        let properties = entity_type.properties();
        let updates = query::run_update(query, key, setters, self)?;
        let versions = properties.iter().filter(|p| {
            p.value_generated().for_update()
                && p.is_concurrency_token()
                && setters.iter().all(|s| s.property != p.index())
        });
        let versions: Vec<_> = versions.collect();
        let mut rows = Vec::with_capacity(updates.len());
        let mut keys = HashMap::with_capacity(updates.len());
        for (key, values) in updates {
            let table = self.table(entity_type);
            let id = table.by_key[&key];
            let mut row = table.rows[&id].clone();
            for (setter, value) in setters.iter().zip(values) {
                row[setter.property] = query::convert(value, properties[setter.property].db_type())?;
            }
            for property in &versions {
                if row[property.index()].is_null() && !entity_type.has_property(property) {
                    continue; // of another type in the hierarchy
                }
                if let Some(version) = self.next_generated(entity_type, property)? {
                    row[property.index()] = version;
                }
            }
            let missing = properties.iter().filter(|p| !p.is_nullable() && row[p.index()].is_null());
            let missing: Vec<_> = missing.collect();
            if options.null_checks && !missing.is_empty() {
                return Err(Exception::invalid_operation(format!(
                    "Required properties '{}' are missing for the instance of entity type '{}'.",
                    format_properties(missing),
                    entity_type.name()
                )));
            }
            if keys.insert(entity_type.key_values(&row), id).is_some() {
                return Err(duplicate_key(entity_type, &row, options));
            }
            rows.push((id, key, row));
        }
        let table = self.table(entity_type);
        let changed: HashSet<u64> = rows.iter().map(|(id, ..)| *id).collect();
        for (_, _, row) in &rows {
            let other = table.by_key.get(&entity_type.key_values(row));
            if other.is_some_and(|id| !changed.contains(id)) {
                return Err(duplicate_key(entity_type, row, options));
            }
        }
        // Nothing fails from here on.
        for (_, key, _) in &rows {
            table.by_key.remove(key);
        }
        table.by_key.extend(keys);
        let count = rows.len();
        for (id, _, row) in rows {
            table.bump(&row);
            table.rows.insert(id, row);
        }
        Ok(count)
    }

    /// A new value for a column that the database generates, or `None` if the type isn't one of which there are new values.
    fn next_generated(&mut self, entity_type: &EntityType, property: &Property) -> Result<Option<DbValue>> {
        let value = match model_type(property) {
            db_type if db_type.is_integer() => {
                // The database counts what is stored.
                return property.db_type().is_integer().then(|| self.next_integer(entity_type, property)).transpose();
            }
            DbType::Binary => {
                self.row_version += 1;
                Some(DbValue::Binary(self.row_version.to_be_bytes().to_vec()))
            }
            DbType::Guid => Some(DbValue::Guid(Guid::create_version7())),
            // Calculated by an expression that only a database knows.
            DbType::String if property.is_primary_key() && property.default_value_sql().is_some() => {
                Some(DbValue::String(Guid::new_guid().to_string()))
            }
            _ => None,
        };
        match (value, property.value_converter()) {
            (Some(value), Some(converter)) => converter.convert_to_provider(value).map(Some),
            (value, _) => Ok(value),
        }
    }

    /// The values that a database would generate for an entry: numbers and
    /// `Guid`s for identity columns, and new versions for concurrency tokens.
    /// There are no expressions to compute other values, so the entity's stay.
    fn generate_values(&mut self, entry: &UpdateEntry) -> Result<Vec<(usize, DbValue)>> {
        let mut values = Vec::new();
        for property in entry.entity_type().properties().iter().filter(|p| entry.is_store_generated(p)) {
            let default = property.default_value().filter(|_| entry.entity_state() == EntityState::Added);
            if let Some(value) = default {
                values.push((property.index(), value.clone()));
                continue;
            }
            let is_version = property.value_generated().for_update();
            // Only a database can calculate it. A key needs some value.
            if property.default_value_sql().is_some() && !is_version && !property.is_primary_key() {
                continue;
            }
            if is_version && !property.is_concurrency_token() {
                continue;
            }
            if model_type(property) == DbType::Binary && !is_version {
                continue;
            }
            if let Some(value) = self.next_generated(entry.entity_type(), property)? {
                values.push((property.index(), value));
            }
        }
        Ok(values)
    }
}

/// The type of the property, and not of what is stored.
fn model_type(property: &Property) -> DbType {
    property.value_converter().map_or(property.db_type(), |converter| converter.model_type())
}

impl Table {
    /// Starts at the largest stored value, for tables whose rows were added
    /// with explicit keys.
    fn last_integer(&mut self, property: usize) -> i128 {
        *self.last_integers.entry(property).or_insert_with(|| {
            self.rows.values().filter_map(|row| row[property].as_integer()).max().unwrap_or(0).max(0)
        })
    }

    /// `Bump`: generated keys continue after explicit ones.
    fn bump(&mut self, row: &Row) {
        for (property, last) in &mut self.last_integers {
            if let Some(value) = row[*property].as_integer() {
                *last = (*last).max(value);
            }
        }
    }

    fn apply(
        &mut self,
        entry: &UpdateEntry,
        current: &[DbValue],
        generated: &[(usize, DbValue)],
        options: SaveOptions,
        undo: &mut dyn FnMut(Undo),
    ) -> Result<()> {
        match entry.entity_state() {
            EntityState::Added => {
                if let Some(replaced) = entry.replaced_values() {
                    let (id, row) = self.delete(entry, replaced, options)?;
                    undo(Undo::Restore(id, row));
                }
                undo(Undo::Insert(self.insert(entry, current, generated, options)?));
            }
            EntityState::Modified => {
                let (id, row) = self.update(entry, current, generated, options)?;
                undo(Undo::Restore(id, row));
            }
            EntityState::Deleted => {
                let (id, row) = self.delete(entry, entry.original_values(), options)?;
                undo(Undo::Restore(id, row));
            }
            // The context doesn't pass other entries.
            _ => {}
        }
        Ok(())
    }

    fn undo(&mut self, entity_type: &EntityType, change: Undo) {
        match change {
            Undo::Insert(id) => {
                if let Some(row) = self.rows.remove(&id) {
                    self.by_key.remove(&entity_type.key_values(&row));
                }
            }
            Undo::Restore(id, row) => {
                self.by_key.insert(entity_type.key_values(&row), id);
                self.rows.insert(id, row);
            }
        }
    }

    fn insert(
        &mut self,
        entry: &UpdateEntry,
        current: &[DbValue],
        generated: &[(usize, DbValue)],
        options: SaveOptions,
    ) -> Result<u64> {
        let mut row = current.to_vec();
        set_values(&mut row, generated);
        check_nulls(entry, &row, options)?;
        let key = entry.entity_type().key_values(&row);
        if self.by_key.contains_key(&key) {
            return Err(db_update_exception(
                "An error occurred while saving the entity changes. See the inner exception for details.",
                &[entry],
            )
            .with_inner(duplicate_key(entry.entity_type(), &row, options)));
        }
        let id = self.next_row;
        self.next_row += 1;
        self.bump(&row);
        self.by_key.insert(key, id);
        self.rows.insert(id, row);
        Ok(id)
    }

    fn update(
        &mut self,
        entry: &UpdateEntry,
        current: &[DbValue],
        generated: &[(usize, DbValue)],
        options: SaveOptions,
    ) -> Result<(u64, Row)> {
        let id = self.find(entry, entry.original_values(), options)?;
        let stored = self.rows.get_mut(&id).expect("by_key refers to rows");
        let mut row = stored.clone();
        for property in entry.entity_type().properties().iter().filter(|p| entry.is_modified(p)) {
            row[property.index()].clone_from(&current[property.index()]);
        }
        set_values(&mut row, generated);
        check_nulls(entry, &row, options)?;
        Ok((id, std::mem::replace(stored, row)))
    }

    fn delete(&mut self, entry: &UpdateEntry, original: &[DbValue], options: SaveOptions) -> Result<(u64, Row)> {
        let id = self.find(entry, original, options)?;
        let row = self.rows.remove(&id).expect("by_key refers to rows");
        self.by_key.remove(&entry.entity_type().key_values(&row));
        Ok((id, row))
    }

    /// The row an entry is about, if its concurrency tokens still have the
    /// original values.
    fn find(&self, entry: &UpdateEntry, original: &[DbValue], options: SaveOptions) -> Result<u64> {
        let entity_type = entry.entity_type();
        let key = entity_type.key_values(original);
        let Some(&id) = self.by_key.get(&key) else {
            return Err(db_update_concurrency_exception(
                "Attempted to update or delete an entity that does not exist in the store.",
                &[entry],
            ));
        };
        let row = &self.rows[&id];
        let conflicts: Vec<_> = entity_type
            .properties()
            .iter()
            .filter(|p| p.is_concurrency_token() && entry.original_entity_type().has_property(p))
            .filter(|p| row[p.index()] != original[p.index()])
            .collect();
        if conflicts.is_empty() {
            return Ok(id);
        }
        let name = entity_type.name();
        let message = if options.sensitive {
            let values = |values: &[DbValue]| format_values(conflicts.iter().map(|p| (*p, &values[p.index()])));
            format!(
                "Conflicts were detected for instance of entity type '{name}' with the key value '{}' on the \
                 concurrency token property values {}, with corresponding database values {}.",
                format_values(entity_type.key_properties().zip(&key)),
                values(original),
                values(row)
            )
        } else {
            format!(
                "Conflicts were detected for instance of entity type '{name}' on the concurrency token properties {}. \
                 Consider using 'DbContextOptionsBuilder.enable_sensitive_data_logging' to see the conflicting values.",
                format_properties(conflicts.iter().copied())
            )
        };
        Err(db_update_concurrency_exception(message, &[entry]))
    }
}

/// `Dictionary.Add`'s error.
fn duplicate_key(entity_type: &EntityType, row: &Row, options: SaveOptions) -> Exception {
    let mut message = "An item with the same key has already been added.".to_owned();
    if options.sensitive {
        let key = entity_type.key_values(row);
        message += &format!(" Key: {}", format_values(entity_type.key_properties().zip(&key)));
    }
    Exception::argument("key", message)
}

fn set_values(row: &mut Row, values: &[(usize, DbValue)]) {
    for (index, value) in values {
        row[*index].clone_from(value);
    }
}

fn check_nulls(entry: &UpdateEntry, row: &Row, options: SaveOptions) -> Result<()> {
    if !options.null_checks {
        return Ok(());
    }
    let entity_type = entry.entity_type();
    let missing: Vec<_> =
        entity_type.properties().iter().filter(|p| !p.is_nullable() && row[p.index()].is_null()).collect();
    if missing.is_empty() {
        return Ok(());
    }
    let missing = format_properties(missing);
    let name = entity_type.name();
    let message = if options.sensitive {
        let key = entry.key_values();
        format!(
            "Required properties '{missing}' are missing for the instance of entity type '{name}' with the key value \
             '{}'.",
            format_values(entity_type.key_properties().zip(&key))
        )
    } else {
        format!(
            "Required properties '{missing}' are missing for the instance of entity type '{name}'. Consider using \
             'DbContextOptionsBuilder.enable_sensitive_data_logging' to see the entity key values."
        )
    };
    Err(db_update_exception(message, &[entry]))
}
