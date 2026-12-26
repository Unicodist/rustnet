//! `CommandBatchPreparer` and `UpdateSqlGenerator`: turns the changes of a
//! context into statements.

use std::sync::Arc;

use rustnet_entity_framework_core::metadata::Property;
use rustnet_entity_framework_core::storage::{
    GeneratedValues, UpdateEntry, db_update_concurrency_exception, db_update_exception,
};
use rustnet_entity_framework_core::{DbType, DbValue, EntityState, PropertySet};
use rustnet_system::{ExceptionKind, Result};

use crate::metadata::{RelationalModel, Table};
use crate::storage::{DbBatchResult, DbCommand, ISqlGenerationHelper};

/// `CommandBatchPreparer.BatchCommands`: the positions of the entries to write,
/// by batch. An entry that needs a key which the database generates for another
/// one goes into a later batch than that one.
pub(crate) fn batches(entries: &[UpdateEntry], max_batch_size: usize) -> Vec<Vec<usize>> {
    let mut batches: Vec<Vec<usize>> = Vec::new();
    for position in (0..entries.len()).filter(|i| has_changes(&entries[*i])) {
        let fits = |batch: &Vec<usize>| {
            let first = batch[0];
            batch.len() < max_batch_size && entries[position].principal_values().iter().all(|v| v.entry < first)
        };
        match batches.last_mut().filter(|b| fits(b)) {
            Some(batch) => batch.push(position),
            None => batches.push(vec![position]),
        }
    }
    batches
}

/// An entity can be marked as modified without anything to write.
fn has_changes(entry: &UpdateEntry) -> bool {
    entry.entity_state() != EntityState::Modified
        || entry.entity_type().properties().iter().any(|p| is_updated(entry, p))
}

/// Whether an `UPDATE` for the entry sets the column.
fn is_updated(entry: &UpdateEntry, property: &Property) -> bool {
    if property.is_primary_key() {
        return false;
    }
    let entity_type = entry.entity_type();
    if !entity_type.has_property(property) {
        // The row belonged to an entity of another type, which had a value for it.
        let is_shared = |other: &&Property| other.column_name() == property.column_name();
        // The database computes some itself.
        return entry.replaced_values().is_some()
            && !property.value_generated().for_update()
            && entry.original_entity_type().has_property(property)
            && !entity_type.properties().iter().filter(|p| entity_type.has_property(p)).any(|p| is_shared(&p));
    }
    if entry.is_store_generated(property) {
        return replaced_default(entry, property).is_some();
    }
    entry.replaced_values().is_some() || entry.is_modified(property)
}

/// The default of the column, for an entity that has no value for it and
/// replaces a row: the row would keep the value it has.
fn replaced_default<'a>(entry: &UpdateEntry, property: &'a Property) -> Option<&'a DbValue> {
    property.default_value().filter(|_| entry.replaced_values().is_some() && entry.is_store_generated(property))
}

/// What the text of a statement depends on.
#[derive(PartialEq)]
struct Shape {
    table: usize,
    kind: Kind,
    /// The columns that are set.
    writes: PropertySet,
    /// The columns that are set to the expression which is their default.
    defaults: PropertySet,
    /// The concurrency tokens that are compared.
    tokens: PropertySet,
    /// Those that must be null.
    null_tokens: PropertySet,
    /// The columns that are read back.
    reads: PropertySet,
}

#[derive(PartialEq, Clone, Copy)]
enum Kind {
    Insert,
    Update,
    Delete,
}

/// Generates the statements for entries. Consecutive entries with the same
/// changes share the text.
pub(crate) struct UpdateSqlGenerator<'a> {
    model: &'a RelationalModel,
    sql: &'a dyn ISqlGenerationHelper,
    last: Option<(Shape, Arc<str>, Arc<[DbType]>)>,
}

impl<'a> UpdateSqlGenerator<'a> {
    pub(crate) fn new(model: &'a RelationalModel, sql: &'a dyn ISqlGenerationHelper) -> Self {
        Self { model, sql, last: None }
    }

    /// The statement for an entry. `current` are its current values, with the
    /// keys that the database has generated.
    pub(crate) fn command(&mut self, entry: &UpdateEntry, current: &[DbValue]) -> DbCommand {
        let entity_type = entry.entity_type();
        let properties = entity_type.properties();
        let kind = match entry.entity_state() {
            EntityState::Deleted => Kind::Delete,
            EntityState::Added if entry.replaced_values().is_none() => Kind::Insert,
            _ => Kind::Update,
        };
        let select = |filter: &dyn Fn(&Property) -> bool| -> PropertySet {
            properties.iter().filter(|p| filter(p)).map(Property::index).collect()
        };
        let original = entry.replaced_values().unwrap_or_else(|| entry.original_values());
        let original_type = entry.original_entity_type();
        let is_token = |p: &Property| {
            kind != Kind::Insert && p.is_concurrency_token() && !p.is_primary_key() && original_type.has_property(p)
        };
        let table = self.model.table(entity_type);
        let is_system_column = |p: &Property| table.system_columns.contains(p.index());
        let shape = Shape {
            table: entity_type.root_type(),
            kind,
            writes: select(&|p| match kind {
                Kind::Insert => entity_type.has_property(p) && !entry.is_store_generated(p),
                Kind::Update => is_updated(entry, p) && !is_system_column(p),
                Kind::Delete => false,
            }),
            defaults: select(&|p| {
                entry.replaced_values().is_some()
                    && entry.is_store_generated(p)
                    && !p.is_primary_key()
                    && !is_system_column(p)
                    && p.default_value_sql().is_some()
            }),
            tokens: select(&is_token),
            null_tokens: select(&|p| is_token(p) && original[p.index()].is_null()),
            reads: select(&|p| entry.is_store_generated(p)),
        };

        let mut parameters: Vec<_> = shape
            .writes
            .iter()
            .map(|i| replaced_default(entry, &properties[i]).unwrap_or(&current[i]).clone())
            .collect();
        if kind != Kind::Insert {
            parameters.extend(entity_type.key_values(original));
            let tokens = shape.tokens.iter().filter(|i| !shape.null_tokens.contains(*i));
            parameters.extend(tokens.map(|i| original[i].clone()));
        }

        let (text, columns) = match &self.last {
            Some((last, text, columns)) if *last == shape => (text.clone(), columns.clone()),
            _ => {
                let text: Arc<str> = self.generate(table, &shape).into();
                let columns: Arc<[DbType]> = shape.reads.iter().map(|i| properties[i].db_type()).collect();
                self.last = Some((shape, text.clone(), columns.clone()));
                (text, columns)
            }
        };
        DbCommand { parameters, columns, ..DbCommand::new(text) }
    }

    fn generate(&self, table: &Table, shape: &Shape) -> String {
        let mut parameters = 0;
        let mut parameter = |sql: &mut String| {
            self.sql.append_parameter(sql, parameters);
            parameters += 1;
        };
        let names = |set: &PropertySet| set.iter().map(|i| table.columns[i].as_str()).collect::<Vec<_>>().join(", ");
        let name = &table.delimited_name;
        let mut sql = match shape.kind {
            Kind::Insert if shape.writes.is_empty() => format!("INSERT INTO {name}\nDEFAULT VALUES"),
            Kind::Insert => {
                // The entity can also have the number already.
                let numbered = table.numbered_by_owner.filter(|p| shape.reads.contains(*p));
                let mut sql = format!("INSERT INTO {name} ({}", names(&shape.writes));
                if let Some(numbered) = numbered {
                    sql.push_str(&format!(", {}", table.columns[numbered]));
                }
                sql.push_str(")\nVALUES (");
                for position in 0..shape.writes.iter().count() {
                    if position > 0 {
                        sql.push_str(", ");
                    }
                    parameter(&mut sql);
                }
                if let Some(numbered) = numbered {
                    self.append_next_number(&mut sql, table, &shape.writes, numbered);
                }
                sql.push(')');
                sql
            }
            Kind::Update => {
                let mut sql = format!("UPDATE {name} SET ");
                for (position, index) in shape.writes.iter().enumerate() {
                    if position > 0 {
                        sql.push_str(", ");
                    }
                    sql.push_str(&table.columns[index]);
                    sql.push_str(" = ");
                    parameter(&mut sql);
                }
                for (position, index) in shape.defaults.iter().enumerate() {
                    if position > 0 || !shape.writes.is_empty() {
                        sql.push_str(", ");
                    }
                    let default = table.entity_type().properties()[index].default_value_sql().unwrap_or("NULL");
                    sql.push_str(&format!("{} = ({default})", table.columns[index]));
                }
                if shape.writes.is_empty() && shape.defaults.is_empty() {
                    // An entity that replaces another one and has no other
                    // columns: the row must exist, but stays as it is.
                    let key = table.entity_type().key_properties().next().expect("entity types have a key");
                    let column = &table.columns[key.index()];
                    sql.push_str(&format!("{column} = {column}"));
                }
                sql
            }
            Kind::Delete => format!("DELETE FROM {name}"),
        };
        if shape.kind != Kind::Insert {
            let key = table.entity_type().key_properties().map(Property::index);
            for (position, index) in key.chain(shape.tokens.iter()).enumerate() {
                sql.push_str(if position == 0 { "\nWHERE " } else { " AND " });
                sql.push_str(&table.columns[index]);
                if shape.null_tokens.contains(index) {
                    sql.push_str(" IS NULL");
                } else {
                    sql.push_str(" = ");
                    parameter(&mut sql);
                }
            }
        }
        if !shape.reads.is_empty() {
            sql.push_str("\nRETURNING ");
            sql.push_str(&names(&shape.reads));
        }
        sql.push(';');
        sql
    }

    /// The number after those that the owner of a new row has. The columns of
    /// the key of the owner are among those that are written.
    fn append_next_number(&self, sql: &mut String, table: &Table, writes: &PropertySet, numbered: usize) {
        let column = &table.columns[numbered];
        // Numbers from 1, also after others that the application has chosen.
        sql.push_str(&format!(
            ", (SELECT COALESCE(MAX({column}), 0) + 1 FROM {} WHERE {column} > 0",
            table.delimited_name
        ));
        let key = table.entity_type().key_properties().map(Property::index);
        for (parameter, index) in writes.iter().enumerate().filter(|(_, index)| key.clone().any(|k| k == *index)) {
            sql.push_str(&format!(" AND {} = ", table.columns[index]));
            self.sql.append_parameter(sql, parameter);
        }
        sql.push(')');
    }
}

/// `AffectedCountModificationCommandBatch.Consume`: checks that every
/// statement changed its row, and collects the generated values. `positions`
/// are the entries of the statements.
pub(crate) fn consume(
    entries: &[UpdateEntry],
    positions: &[usize],
    result: DbBatchResult,
    generated: &mut Vec<GeneratedValues>,
) -> Result<()> {
    let succeeded = result.results.len();
    for (position, mut done) in positions.iter().zip(result.results) {
        let entry = &entries[*position];
        let reads = entry.entity_type().properties().iter().filter(|p| entry.is_store_generated(p));
        let reads: Vec<_> = reads.map(Property::index).collect();
        let actual = if reads.is_empty() { done.rows_affected } else { done.rows.len() };
        if actual != 1 {
            return Err(db_update_concurrency_exception(
                format!(
                    "The database operation was expected to affect 1 row(s), but actually affected {actual} row(s); data \
                     may have been modified or deleted since entities were loaded. See \
                     https://go.microsoft.com/fwlink/?LinkId=527962 for information on understanding and handling \
                     optimistic concurrency exceptions."
                ),
                &[entry],
            ));
        }
        if let Some(row) = done.rows.pop().filter(|_| !reads.is_empty()) {
            generated.push(GeneratedValues { entry: *position, values: reads.into_iter().zip(row).collect() });
        }
    }
    let Some(error) = result.error else { return Ok(()) };
    match positions.get(succeeded) {
        Some(position) if !error.is(&ExceptionKind::OperationCanceledException) => Err(db_update_exception(
            "An error occurred while saving the entity changes. See the inner exception for details.",
            &[&entries[*position]],
        )
        .with_inner(error)),
        _ => Err(error),
    }
}
