//! Messages from `CoreStrings.resx`.

use rustnet_system::{Exception, ExceptionKind, Result};

use crate::metadata::{EntityType, Property};
use crate::value::{DbValue, update_exception};

/// A type name without its modules: `my_app::Blog` is `Blog`. A tuple stays as
/// it is.
pub(crate) fn short_name(type_name: &str) -> &str {
    if type_name.starts_with('(') {
        return type_name;
    }
    let end = type_name.find('<').unwrap_or(type_name.len());
    &type_name[type_name[..end].rfind("::").map_or(0, |i| i + 2)..]
}

/// `{'blog_id', 'post_id'}`
pub fn format_properties<'a>(properties: impl IntoIterator<Item = &'a Property>) -> String {
    let names: Vec<_> = properties.into_iter().map(|p| format!("'{}'", p.name())).collect();
    format!("{{{}}}", names.join(", "))
}

/// `{blog_id: 1, post_id: 2}`, for messages when sensitive data logging is on.
pub fn format_values<'a>(values: impl IntoIterator<Item = (&'a Property, &'a DbValue)>) -> String {
    let values: Vec<_> = values.into_iter().map(|(p, v)| format!("{}: {v}", p.name())).collect();
    format!("{{{}}}", values.join(", "))
}

pub(crate) fn identity_conflict(entity_type: &EntityType, key: Option<&[DbValue]>) -> Exception {
    let name = entity_type.name();
    let properties = entity_type.key_properties();
    Exception::invalid_operation(match key {
        Some(key) => format!(
            "The instance of entity type '{name}' cannot be tracked because another instance with the key value '{}' is \
             already being tracked. When attaching existing entities, ensure that only one entity instance with a given \
             key value is attached.",
            format_values(properties.zip(key))
        ),
        None => format!(
            "The instance of entity type '{name}' cannot be tracked because another instance with the same key value \
             for {} is already being tracked. When attaching existing entities, ensure that only one entity instance \
             with a given key value is attached. Consider using \
             'DbContextOptionsBuilder.enable_sensitive_data_logging' to see the conflicting key values.",
            format_properties(properties)
        ),
    })
}

/// Fails for operations that need a primary key.
pub(crate) fn check_has_key(entity_type: &EntityType) -> Result<()> {
    if !entity_type.is_keyless() {
        return Ok(());
    }
    // CoreStrings.InvalidSetKeylessOperation
    Err(Exception::invalid_operation(format!(
        "The invoked method cannot be used for the entity type '{}' because it does not have a primary key. For more \
         information on keyless entity types, see https://go.microsoft.com/fwlink/?linkid=2141943.",
        entity_type.name()
    )))
}

pub(crate) fn key_read_only(entity_type: &EntityType, property: &Property) -> Exception {
    Exception::invalid_operation(format!(
        "The property '{}.{}' is part of a key and so cannot be modified or marked as modified. To change the \
         principal of an existing entity with an identifying foreign key, first delete the dependent and invoke \
         'save_changes_async', and then associate the dependent with the new principal.",
        entity_type.name(),
        property.name()
    ))
}

pub(crate) fn property_not_found(entity_type: &EntityType, name: &str) -> Exception {
    Exception::invalid_operation(format!(
        "The property '{}.{name}' could not be found. Ensure that the property exists and has been included in the \
         model.",
        entity_type.name()
    ))
}

/// Creates a `DbUpdateException`; providers use it to report entries that
/// could not be saved. `context.failed_entries(&exception)` returns them.
pub fn db_update_exception(message: impl Into<String>, entries: &[&crate::UpdateEntry]) -> Exception {
    update_exception(
        ExceptionKind::DbUpdateException,
        message.into(),
        &entries.iter().map(|e| e.id).collect::<Vec<_>>(),
    )
}

/// Creates a `DbUpdateConcurrencyException`, for rows that are not in the
/// state the entries expect. `context.failed_entries(&exception)` returns the
/// entries.
pub fn db_update_concurrency_exception(message: impl Into<String>, entries: &[&crate::UpdateEntry]) -> Exception {
    update_exception(
        ExceptionKind::DbUpdateConcurrencyException,
        message.into(),
        &entries.iter().map(|e| e.id).collect::<Vec<_>>(),
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn short_names() {
        assert_eq!(super::short_name("app::models::Blog"), "Blog");
        assert_eq!(super::short_name("app::Row<core::Item>"), "Row<core::Item>");
        assert_eq!(super::short_name("Blog"), "Blog");
        assert_eq!(super::short_name("(app::Blog, i32)"), "(app::Blog, i32)");
    }
}
