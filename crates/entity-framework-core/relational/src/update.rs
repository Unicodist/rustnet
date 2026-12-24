//! `CommandBatchPreparer` and `UpdateSqlGenerator`: turns the changes of a
//! context into statements.

use std::cmp::Ordering;
use std::sync::Arc;

use rustnet_entity_framework_core::metadata::Property;
use rustnet_entity_framework_core::storage::{
    GeneratedValues, UpdateEntry, db_update_concurrency_exception, db_update_exception,
};
use rustnet_entity_framework_core::{DbType, DbValue, EntityState, PropertySet};
use rustnet_system::{ExceptionKind, Result};

use crate::metadata::{RelationalModel, Table};
use crate::storage::{DbBatchResult, DbCommand, ISqlGenerationHelper};

/// The entries to write, by position, in the order to write them in.
///
/// `ModificationCommandComparer`: by table, deletions first so that an added
/// entity can take over a unique value, and by key, so that two contexts
/// lock rows in the same order.
pub(crate) fn sort_entries(entries: &[UpdateEntry]) -> Vec<usize> {
    let rank = |entry: &UpdateEntry| match entry.entity_state() {
        EntityState::Deleted => 0,
        // An entity that replaces a deleted one updates its row.
        EntityState::Added if entry.replaced_values().is_none() => 2,
        _ => 1,
    };
    let mut order: Vec<_> = (0..entries.len()).filter(|i| has_changes(&entries[*i])).collect();
    order.sort_by(|a, b| {
        let (x, y) = (&entries[*a], &entries[*b]);
        x.entity_type()
            .index()
            .cmp(&y.entity_type().index())
            .then_with(|| rank(x).cmp(&rank(y)))
            .then_with(|| if rank(x) == 2 { Ordering::Equal } else { compare_keys(x, y) })
            .then_with(|| a.cmp(b))
    });
    order
}

/// An entity can be marked as modified without anything to write.
fn has_changes(entry: &UpdateEntry) -> bool {
    entry.entity_state() != EntityState::Modified
        || entry.entity_type().properties().iter().any(|p| is_updated(entry, p))
}

fn compare_keys(a: &UpdateEntry, b: &UpdateEntry) -> Ordering {
    let compare = |property: &Property| {
        let index = property.index();
        compare_values(&a.current_values()[index], &b.current_values()[index])
    };
    a.entity_type().key_properties().map(compare).find(|o| o.is_ne()).unwrap_or(Ordering::Equal)
}

/// An order for key values of the same type.
fn compare_values(a: &DbValue, b: &DbValue) -> Ordering {
    match (a, b) {
        (DbValue::Boolean(a), DbValue::Boolean(b)) => a.cmp(b),
        (DbValue::Single(a), DbValue::Single(b)) => a.total_cmp(b),
        (DbValue::Double(a), DbValue::Double(b)) => a.total_cmp(b),
        (DbValue::String(a), DbValue::String(b)) => a.cmp(b),
        (DbValue::Binary(a), DbValue::Binary(b)) => a.cmp(b),
        (DbValue::Guid(a), DbValue::Guid(b)) => a.to_be_bytes().cmp(&b.to_be_bytes()),
        (DbValue::DateTime(a), DbValue::DateTime(b)) => a.ticks().cmp(&b.ticks()),
        (DbValue::DateTimeOffset(a), DbValue::DateTimeOffset(b)) => a.utc_ticks().cmp(&b.utc_ticks()),
        (DbValue::Date(a), DbValue::Date(b)) => a.day_number().cmp(&b.day_number()),
        (DbValue::Time(a), DbValue::Time(b)) => a.ticks().cmp(&b.ticks()),
        (DbValue::TimeSpan(a), DbValue::TimeSpan(b)) => a.ticks().cmp(&b.ticks()),
        _ => a.as_integer().cmp(&b.as_integer()),
    }
}

/// Whether an `UPDATE` for the entry sets the column.
fn is_updated(entry: &UpdateEntry, property: &Property) -> bool {
    !property.is_primary_key()
        && !entry.is_store_generated(property)
        && (entry.replaced_values().is_some() || entry.is_modified(property))
}

/// What the text of a statement depends on.
#[derive(PartialEq)]
struct Shape {
    table: usize,
    kind: Kind,
    /// The columns that are set.
    writes: PropertySet,
    /// The concurrency tokens that must be null.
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

    pub(crate) fn command(&mut self, entry: &UpdateEntry) -> DbCommand {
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
        let is_token = |p: &Property| kind != Kind::Insert && p.is_concurrency_token() && !p.is_primary_key();
        let shape = Shape {
            table: entity_type.index(),
            kind,
            writes: select(&|p| match kind {
                Kind::Insert => !entry.is_store_generated(p),
                Kind::Update => is_updated(entry, p),
                Kind::Delete => false,
            }),
            null_tokens: select(&|p| is_token(p) && original[p.index()].is_null()),
            reads: select(&|p| entry.is_store_generated(p)),
        };

        let mut parameters: Vec<_> = shape.writes.iter().map(|i| entry.current_values()[i].clone()).collect();
        if kind != Kind::Insert {
            parameters.extend(entity_type.key_values(original));
            let tokens = properties.iter().filter(|p| is_token(p) && !shape.null_tokens.contains(p.index()));
            parameters.extend(tokens.map(|p| original[p.index()].clone()));
        }

        let (text, columns) = match &self.last {
            Some((last, text, columns)) if *last == shape => (text.clone(), columns.clone()),
            _ => {
                let table = self.model.table(entity_type);
                let text: Arc<str> = self.generate(table, &shape).into();
                let columns: Arc<[DbType]> = shape.reads.iter().map(|i| properties[i].db_type()).collect();
                self.last = Some((shape, text.clone(), columns.clone()));
                (text, columns)
            }
        };
        DbCommand { text, parameters, columns }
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
                let mut sql = format!("INSERT INTO {name} ({})\nVALUES (", names(&shape.writes));
                for position in 0..shape.writes.iter().count() {
                    if position > 0 {
                        sql.push_str(", ");
                    }
                    parameter(&mut sql);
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
                if shape.writes.is_empty() {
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
            let properties = table.entity_type().properties();
            let key = table.entity_type().key_properties();
            let tokens = properties.iter().filter(|p| p.is_concurrency_token() && !p.is_primary_key());
            for (position, property) in key.chain(tokens).enumerate() {
                sql.push_str(if position == 0 { "\nWHERE " } else { " AND " });
                sql.push_str(&table.columns[property.index()]);
                if shape.null_tokens.contains(property.index()) {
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
