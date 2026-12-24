//! `RelationalModel`: the tables of a model, and the SQL that doesn't change.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use rustnet_entity_framework_core::DbType;
use rustnet_entity_framework_core::metadata::{EntityType, Model, Property};
use rustnet_system::{Exception, Result};

use crate::storage::IRelationalProvider;

/// `IRelationalModel`: the tables that the entity types map to.
#[derive(Debug)]
pub struct RelationalModel {
    tables: Vec<Table>,
}

/// `ITable`: the table of an entity type.
#[derive(Debug)]
pub struct Table {
    entity_type: Arc<EntityType>,
    /// Quoted, with the schema.
    pub(crate) delimited_name: String,
    /// Quoted, by the index of the property.
    pub(crate) columns: Vec<String>,
    pub(crate) column_types: Arc<[DbType]>,
    /// Has no meaning for a keyless type, which nothing is found in by key.
    pub(crate) select_by_key: Arc<str>,
}

impl RelationalModel {
    pub(crate) fn new(model: &Model, provider: &dyn IRelationalProvider) -> Result<Self> {
        let sql = provider.sql_generation_helper();
        let normalize =
            |name: &str| if sql.are_identifiers_case_sensitive() { name.to_owned() } else { name.to_ascii_lowercase() };
        let mut by_name: HashMap<String, &EntityType> = HashMap::new();
        let mut tables = Vec::with_capacity(model.entity_types().len());
        for entity_type in model.entity_types() {
            let table = Table::new(entity_type, provider);
            // Several types can read from one view, or with `to_view` from the
            // table of another type.
            let is_table = !entity_type.is_view();
            let other = is_table.then(|| by_name.insert(normalize(&table.delimited_name), entity_type)).flatten();
            if let Some(other) = other {
                // RelationalStrings.IncompatibleTableNoRelationship
                return Err(Exception::invalid_operation(format!(
                    "The table '{}' cannot be used for entity type '{}' since it is being used for entity type '{}' and \
                     potentially other entity types, but there is no linking relationship. Map the entity types to \
                     different tables.",
                    entity_type.table_name(),
                    entity_type.name(),
                    other.name()
                )));
            }
            let mut columns: HashMap<String, &Property> = HashMap::new();
            for property in entity_type.properties() {
                if let Some(other) = columns.insert(normalize(provider.column_name(entity_type, property)), property) {
                    // RelationalStrings.DuplicateColumnNameSameHierarchy
                    let name = entity_type.name();
                    return Err(Exception::invalid_operation(format!(
                        "'{name}.{}' and '{name}.{}' are both mapped to column '{}' in '{}', but the properties are \
                         contained within the same hierarchy. All properties on an entity type must be mapped to \
                         different columns.",
                        other.name(),
                        property.name(),
                        provider.column_name(entity_type, property),
                        entity_type.table_name()
                    )));
                }
            }
            tables.push(table);
        }
        Ok(Self { tables })
    }

    /// `Tables`, in the order of the entity types.
    pub fn tables(&self) -> &[Table] {
        &self.tables
    }

    /// `GetTableMappings()`: the table of an entity type.
    pub(crate) fn table(&self, entity_type: &EntityType) -> &Table {
        &self.tables[entity_type.index()]
    }

    /// The `CREATE` statements for the schemas and tables of the whole model,
    /// without its views.
    pub(crate) fn create_statements(&self, provider: &dyn IRelationalProvider) -> Vec<String> {
        let tables = || self.tables.iter().filter(|t| !t.entity_type.is_view());
        let schemas: BTreeSet<_> = tables().filter_map(|t| t.entity_type.schema()).collect();
        let schemas = schemas.into_iter().filter_map(|name| provider.create_schema_statement(name));
        schemas.chain(tables().map(|t| t.create_statement(provider))).collect()
    }
}

impl Table {
    fn new(entity_type: &Arc<EntityType>, provider: &dyn IRelationalProvider) -> Self {
        let sql = provider.sql_generation_helper();
        let delimited_name = sql.delimit_table(entity_type.table_name(), entity_type.schema());
        let columns: Vec<_> = entity_type
            .properties()
            .iter()
            .map(|p| sql.delimit_identifier(provider.column_name(entity_type, p)))
            .collect();
        let mut select_by_key = format!("SELECT {}\nFROM {delimited_name}\nWHERE ", columns.join(", "));
        for (i, property) in entity_type.key_properties().enumerate() {
            if i > 0 {
                select_by_key.push_str(" AND ");
            }
            select_by_key.push_str(&columns[property.index()]);
            select_by_key.push_str(" = ");
            sql.append_parameter(&mut select_by_key, i);
        }
        Self {
            entity_type: entity_type.clone(),
            column_types: entity_type.properties().iter().map(Property::db_type).collect(),
            select_by_key: (select_by_key + ";").into(),
            delimited_name,
            columns,
        }
    }

    /// The entity type that maps to the table.
    pub fn entity_type(&self) -> &Arc<EntityType> {
        &self.entity_type
    }

    /// `Name`
    pub fn name(&self) -> &str {
        self.entity_type.table_name()
    }

    /// `PrimaryKey.Name`: `PK_` and the name of the table.
    pub fn primary_key_name(&self) -> String {
        format!("PK_{}", self.name())
    }

    fn create_statement(&self, provider: &dyn IRelationalProvider) -> String {
        let helper = provider.sql_generation_helper();
        let entity_type = &*self.entity_type;
        let key = entity_type.key_properties();
        let constraint = helper.delimit_identifier(&self.primary_key_name());
        let is_inline = key.len() == 1 && provider.is_primary_key_inline();

        // The columns of the key come first, as in .NET.
        let others = entity_type.properties().iter().filter(|p| !p.is_primary_key());
        let mut lines: Vec<String> = key
            .clone()
            .chain(others)
            .filter(|p| !provider.is_system_column(p))
            .map(|property| {
                let store_type = property.column_type().map_or_else(|| provider.store_type(property), str::to_owned);
                let nullability = if provider.is_column_nullable(property) { "NULL" } else { "NOT NULL" };
                let mut line = format!("    {} {store_type} {nullability}", self.columns[property.index()]);
                if is_inline && property.is_primary_key() {
                    line.push_str(&format!(" CONSTRAINT {constraint} PRIMARY KEY"));
                }
                line.push_str(provider.identity_clause(self, property));
                line
            })
            .collect();
        if !is_inline && !entity_type.is_keyless() {
            let columns: Vec<_> = key.map(|p| self.columns[p.index()].as_str()).collect();
            lines.push(format!("    CONSTRAINT {constraint} PRIMARY KEY ({})", columns.join(", ")));
        }
        format!("CREATE TABLE {} (\n{}\n);", self.delimited_name, lines.join(",\n"))
    }
}
