//! `CommandBatchPreparer.TopologicalSort`: the order in which the entries of a
//! save are written, so that every foreign key refers to a row that exists.

use std::cmp::{Ordering, Reverse};

use hashbrown::HashMap;
use rustnet_system::{Exception, Result};

use crate::change_tracking::EntityState;
use crate::change_tracking::state_manager::Key;
use crate::metadata::{ForeignKey, Property};
use crate::storage::{PrincipalValue, UpdateEntry};
use crate::value::DbValue;

/// The entries that must be written before others.
struct Graph {
    successors: Vec<Vec<usize>>,
    predecessors: Vec<Vec<usize>>,
}

impl Graph {
    fn add(&mut self, first: usize, second: usize) {
        if first != second {
            self.successors[first].push(second);
            self.predecessors[second].push(first);
        }
    }
}

/// The value of a foreign key, or `None` if a part of it is null.
fn foreign_key_of(foreign_key: &ForeignKey, values: &[DbValue]) -> Option<Key> {
    let values: Vec<_> = foreign_key.properties.iter().map(|p| values[*p].clone()).collect();
    values.iter().all(|v| !v.is_null()).then(|| Key::new(values))
}

/// Sorts the entries: principals are added before their dependents, and deleted
/// after them. Entries that don't depend on each other are sorted by type and
/// key, so that contexts lock rows in the same order, and deletions come first,
/// so that an added entity can take over a unique value.
///
/// Fills in the [principal values](UpdateEntry::principal_values).
pub(crate) fn sort_entries(mut entries: Vec<UpdateEntry>) -> Result<Vec<UpdateEntry>> {
    let mut places = vec![(0, 0); entries.len()];
    // The dependent, the foreign key and the principal that is added too.
    let mut added_principals = Vec::new();
    if entries.iter().any(|e| !e.entity_type.foreign_keys.is_empty()) {
        let graph = dependencies(&entries, &mut added_principals);
        places = arrange(&entries, &graph)?;
    }

    // Deleting a row can delete others that depend on it, also through rows that
    // aren't tracked, so all entities of dependent types go first.
    let place = |entry: usize| {
        let (phase, depth) = places[entry];
        (phase, if phase == 0 { Reverse(entries[entry].entity_type.principal_count) } else { Reverse(0) }, depth)
    };
    let mut order: Vec<usize> = (0..entries.len()).collect();
    order.sort_by(|a, b| {
        let (x, y) = (&entries[*a], &entries[*b]);
        place(*a)
            .cmp(&place(*b))
            .then_with(|| x.entity_type.root.cmp(&y.entity_type.root))
            .then_with(|| rank(x).cmp(&rank(y)))
            .then_with(|| if rank(x) == INSERT { Ordering::Equal } else { compare_keys(x, y) })
            .then_with(|| a.cmp(b))
    });

    let mut positions = vec![0; entries.len()];
    order.iter().enumerate().for_each(|(position, entry)| positions[*entry] = position);
    if !order.is_sorted() {
        let mut unsorted: Vec<_> = entries.into_iter().map(Some).collect();
        entries = order.iter().filter_map(|i| unsorted[*i].take()).collect();
    }

    // Principals come first, so theirs are known.
    added_principals.sort_by_key(|(dependent, ..)| positions[*dependent]);
    for (dependent, foreign_key, principal) in added_principals {
        let (dependent, principal) = (positions[dependent], positions[principal]);
        for (property, principal_property) in foreign_key.properties.iter().zip(&foreign_key.principal_properties) {
            let entry = &entries[principal];
            let source = if entry.is_store_generated(&entry.entity_type.properties[*principal_property]) {
                Some((principal, *principal_property))
            } else {
                let inherited = entry.principals.iter().find(|v| v.property == *principal_property);
                inherited.map(|v| (v.entry, v.principal_property))
            };
            let Some((source, principal_property)) = source else { continue };
            if source == dependent {
                return Err(circular_dependency(&[&entries[dependent], &entries[dependent]]));
            }
            let entry = &mut entries[dependent];
            entry.temporary.remove(*property);
            if entry.principals.iter().all(|v| v.property != *property) {
                entry.principals.push(PrincipalValue { property: *property, entry: source, principal_property });
            }
        }
    }
    for entry in entries.iter().filter(|e| !e.temporary.is_empty()) {
        let is_unknown = |p: &&Property| {
            p.is_foreign_key && p.is_primary_key() && !p.value_generated.for_add() && entry.temporary.contains(p.index)
        };
        if let Some(property) = entry.entity_type.properties.iter().find(is_unknown) {
            // CoreStrings.UnknownKeyValue
            return Err(Exception::invalid_operation(format!(
                "The value of '{}.{}' is unknown when attempting to save changes. This is because the property is also \
                 part of a foreign key for which the principal entity in the relationship is not known.",
                entry.entity_type.name, property.name
            )));
        }
    }
    Ok(entries)
}

const INSERT: u8 = 2;

fn rank(entry: &UpdateEntry) -> u8 {
    match entry.state {
        EntityState::Deleted => 0,
        // An entity that replaces a deleted one updates its row.
        EntityState::Added if entry.replaced.is_none() => INSERT,
        _ => 1,
    }
}

fn compare_keys(a: &UpdateEntry, b: &UpdateEntry) -> Ordering {
    let keys = a.entity_type.key.iter().map(|i| a.current[*i].compare_to(&b.current[*i]));
    keys.into_iter().find(|o| o.is_ne()).unwrap_or(Ordering::Equal)
}

fn dependencies(
    entries: &[UpdateEntry],
    added_principals: &mut Vec<(usize, std::sync::Arc<ForeignKey>, usize)>,
) -> Graph {
    let mut graph =
        Graph { successors: vec![Vec::new(); entries.len()], predecessors: vec![Vec::new(); entries.len()] };
    let mut added = HashMap::new();
    let mut deleted = HashMap::new();
    for (position, entry) in entries.iter().enumerate() {
        if entry.entity_type.referencing_foreign_keys.is_empty() {
            continue;
        }
        match entry.state {
            EntityState::Added => {
                added.insert((entry.entity_type.root, Key::of(&entry.entity_type, &entry.current)), position)
            }
            EntityState::Deleted => {
                deleted.insert((entry.entity_type.root, Key::of(&entry.entity_type, &entry.original)), position)
            }
            _ => None,
        };
    }
    // Who gives up the value of a foreign key that can exist only once, and
    // who takes it.
    let mut released = HashMap::new();
    let mut taken = Vec::new();
    for (position, entry) in entries.iter().enumerate() {
        for foreign_key in &entry.entity_type.foreign_keys {
            let is_changed = entry.state != EntityState::Modified
                || foreign_key.properties.iter().any(|p| entry.modified.contains(*p));
            if !is_changed {
                continue;
            }
            if entry.state != EntityState::Deleted {
                if let Some(key) = foreign_key_of(foreign_key, &entry.current) {
                    if let Some(&principal) = added.get(&(foreign_key.principal, key.clone())) {
                        graph.add(principal, position);
                        added_principals.push((position, foreign_key.clone(), principal));
                    }
                    if foreign_key.is_unique {
                        taken.push(((foreign_key.index, key), position));
                    }
                }
            }
            let stored = if entry.state == EntityState::Added {
                entry.replaced.as_ref().map(|(_, r)| r)
            } else {
                Some(&entry.original)
            };
            if let Some(key) = stored.and_then(|values| foreign_key_of(foreign_key, values)) {
                if let Some(&principal) = deleted.get(&(foreign_key.principal, key.clone())) {
                    graph.add(position, principal);
                }
                if foreign_key.is_unique {
                    released.insert((foreign_key.index, key), position);
                }
            }
        }
    }
    for (key, position) in taken {
        if let Some(&earlier) = released.get(&key) {
            graph.add(earlier, position);
        }
    }
    graph
}

/// Whether an entry is written after the deletions at the start, and the length
/// of the longest chain of entries before it.
fn arrange(entries: &[UpdateEntry], graph: &Graph) -> Result<Vec<(usize, usize)>> {
    let mut places: Vec<(usize, usize)> =
        entries.iter().map(|e| (usize::from(e.state != EntityState::Deleted), 0)).collect();
    let mut waits_for: Vec<usize> = graph.predecessors.iter().map(Vec::len).collect();
    let mut ready: Vec<usize> = (0..entries.len()).filter(|i| waits_for[*i] == 0).collect();
    let mut count = 0;
    while let Some(entry) = ready.pop() {
        count += 1;
        let (phase, depth) = places[entry];
        for next in &graph.successors[entry] {
            let place = &mut places[*next];
            *place = (place.0.max(phase), place.1.max(depth + 1));
            waits_for[*next] -= 1;
            if waits_for[*next] == 0 {
                ready.push(*next);
            }
        }
    }
    if count == entries.len() {
        return Ok(places);
    }
    // Every entry that is left waits for another one of them, so going back
    // leads into a circle.
    let mut path = Vec::new();
    let mut visited = vec![None; entries.len()];
    let mut next = (0..entries.len()).find(|i| waits_for[*i] > 0);
    while let Some(entry) = next {
        if let Some(start) = visited[entry].replace(path.len()) {
            path.drain(..start);
            path.push(entry);
            break;
        }
        path.push(entry);
        next = graph.predecessors[entry].iter().copied().find(|p| waits_for[*p] > 0);
    }
    path.reverse();
    Err(circular_dependency(&path.into_iter().map(|i| &entries[i]).collect::<Vec<_>>()))
}

/// `RelationalStrings.CircularDependency`
fn circular_dependency(entries: &[&UpdateEntry]) -> Exception {
    let entries: Vec<_> = entries.iter().map(|e| format!("{} [{}]", e.entity_type.name, e.state)).collect();
    Exception::invalid_operation(format!(
        "Unable to save changes because a circular dependency was detected in the data to be saved: '{}'.",
        entries.join(" <- ")
    ))
}
