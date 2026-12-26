//! The finished model.

use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::fmt;
use std::panic::AssertUnwindSafe;
use std::sync::Arc;

use parking_lot::RwLock;
use rustnet_system::{Exception, Result};

use crate::entity::{Entity, conversion_error};
use crate::metadata::{ForeignKey, Index, Navigation};
use crate::navigation::AnyTracked;
use crate::property_set::PropertySet;
use crate::value::{self, DbType, DbValue};
use crate::value_conversion::AnyValueConverter;

/// `ValueGenerated`: when the value of a property comes from a value
/// generator or the database instead of the entity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ValueGenerated {
    /// Never: the entity always has the value.
    #[default]
    Never,
    /// When the entity is added.
    OnAdd,
    /// When the entity is updated.
    OnUpdate,
    /// When the entity is added or updated.
    OnAddOrUpdate,
}

impl ValueGenerated {
    /// `ForAdd()`: whether the value is generated when the entity is added.
    pub fn for_add(self) -> bool {
        matches!(self, Self::OnAdd | Self::OnAddOrUpdate)
    }

    /// `ForUpdate()`: whether the value is generated when the entity is
    /// updated.
    pub fn for_update(self) -> bool {
        matches!(self, Self::OnUpdate | Self::OnAddOrUpdate)
    }
}

/// `IModel`: the entity types of a context.
pub struct Model {
    entity_types: Vec<Arc<EntityType>>,
    by_type: HashMap<TypeId, usize>,
    foreign_keys: Vec<Arc<ForeignKey>>,
    annotations: RwLock<HashMap<TypeId, Arc<dyn Any + Send + Sync>>>,
}

impl fmt::Debug for Model {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Model").field("entity_types", &self.entity_types).finish_non_exhaustive()
    }
}

impl Model {
    pub(crate) fn new(entity_types: Vec<EntityType>, foreign_keys: Vec<Arc<ForeignKey>>) -> Self {
        let by_type = entity_types.iter().enumerate().map(|(i, e)| (e.type_id, i)).collect();
        Self {
            entity_types: entity_types.into_iter().map(Arc::new).collect(),
            by_type,
            foreign_keys,
            annotations: Default::default(),
        }
    }

    /// `GetOrAddRuntimeAnnotationValue`: what a provider derives from the
    /// model, such as the tables, so that it does so once and not for every
    /// context. There is one value of each type. A model belongs to one
    /// provider.
    pub fn get_or_add_runtime_annotation<T: Any + Send + Sync>(
        &self,
        create: impl FnOnce() -> Result<T>,
    ) -> Result<Arc<T>> {
        let downcast = |value: &Arc<dyn Any + Send + Sync>| {
            value.clone().downcast::<T>().unwrap_or_else(|_| unreachable!("the key is the type"))
        };
        if let Some(value) = self.annotations.read().get(&TypeId::of::<T>()) {
            return Ok(downcast(value));
        }
        // Not under the lock. If two threads get here, the first value stays.
        let value: Arc<dyn Any + Send + Sync> = Arc::new(create()?);
        Ok(downcast(self.annotations.write().entry(TypeId::of::<T>()).or_insert(value)))
    }

    /// `GetEntityTypes()`
    pub fn entity_types(&self) -> &[Arc<EntityType>] {
        &self.entity_types
    }

    /// The relationships of all entity types.
    pub fn foreign_keys(&self) -> &[Arc<ForeignKey>] {
        &self.foreign_keys
    }

    /// `FindEntityType(typeof(T))`
    pub fn find_entity_type<T: Entity>(&self) -> Option<&Arc<EntityType>> {
        self.by_type.get(&TypeId::of::<T>()).map(|i| &self.entity_types[*i])
    }
}

/// `IEntityType`: an entity type and its mapping.
#[derive(Debug)]
pub struct EntityType {
    pub(crate) name: &'static str,
    pub(crate) full_name: &'static str,
    pub(crate) type_id: TypeId,
    /// The position in the model.
    pub(crate) index: usize,
    /// Creates an entity from the values of its properties.
    pub(crate) create: fn(&[DbValue]) -> Result<AnyTracked>,
    pub(crate) table_name: String,
    pub(crate) schema: Option<String>,
    pub(crate) is_view: bool,
    pub(crate) properties: Vec<Property>,
    pub(crate) key: Vec<usize>,
    pub(crate) key_set: PropertySet,
    /// The properties an update can write.
    pub(crate) updatable: PropertySet,
    pub(crate) foreign_keys: Vec<Arc<ForeignKey>>,
    pub(crate) referencing_foreign_keys: Vec<Arc<ForeignKey>>,
    /// How many entity types this one depends on, also through others. A type
    /// has more of them than those that it depends on, except in a circle.
    pub(crate) principal_count: usize,
    pub(crate) navigations: Vec<Navigation>,
    pub(crate) indexes: Vec<Index>,
    /// Whether a property is stored as another type.
    pub(crate) has_converters: bool,
}

impl EntityType {
    /// `DisplayName()`: the name of the Rust type, without modules.
    pub fn name(&self) -> &str {
        self.name
    }

    /// `Name`: the name of the Rust type with its modules.
    pub fn full_name(&self) -> &str {
        self.full_name
    }

    /// The position in [`Model::entity_types`].
    pub fn index(&self) -> usize {
        self.index
    }

    /// `GetTableName()`, or `GetViewName()` for a [view](Self::is_view).
    pub fn table_name(&self) -> &str {
        &self.table_name
    }

    /// Whether the entities are read from a view that isn't created with the
    /// tables: `to_view` was called. They can't be saved.
    pub fn is_view(&self) -> bool {
        self.is_view
    }

    /// `GetSchema()`
    pub fn schema(&self) -> Option<&str> {
        self.schema.as_deref()
    }

    /// `GetProperties()`, in the order of their indexes. Rows and value lists
    /// have the same order.
    pub fn properties(&self) -> &[Property] {
        &self.properties
    }

    /// `FindProperty(name)`
    pub fn find_property(&self, name: &str) -> Option<&Property> {
        self.properties.iter().find(|p| p.name == name)
    }

    /// `FindPrimaryKey() == null`: whether the type has no key, so that its
    /// entities can be read but not tracked.
    pub fn is_keyless(&self) -> bool {
        self.key.is_empty()
    }

    /// `FindPrimaryKey().Properties`. Empty for a [keyless](Self::is_keyless)
    /// type.
    pub fn key_properties(&self) -> impl ExactSizeIterator<Item = &Property> + Clone {
        self.key.iter().map(|i| &self.properties[*i])
    }

    /// `GetForeignKeys()`: the relationships in which this is the dependent
    /// type.
    pub fn foreign_keys(&self) -> &[Arc<ForeignKey>] {
        &self.foreign_keys
    }

    /// `GetReferencingForeignKeys()`: the relationships in which this is the
    /// principal type.
    pub fn referencing_foreign_keys(&self) -> &[Arc<ForeignKey>] {
        &self.referencing_foreign_keys
    }

    /// `GetNavigations()`, in the order of their indexes.
    pub fn navigations(&self) -> &[Navigation] {
        &self.navigations
    }

    /// `FindNavigation(name)`
    pub fn find_navigation(&self, name: &str) -> Option<&Navigation> {
        self.navigations.iter().find(|n| n.name == name)
    }

    /// `GetIndexes()`: those that were configured, and one for every foreign key
    /// that none of them nor the key is good for.
    pub fn indexes(&self) -> &[Index] {
        &self.indexes
    }

    /// Whether the type is part of a relationship.
    pub(crate) fn has_relationships(&self) -> bool {
        !self.foreign_keys.is_empty() || !self.referencing_foreign_keys.is_empty()
    }

    /// Checks that a value has the type of its property. Databases with fewer
    /// integer types than Rust return wider ones, which are converted.
    pub(crate) fn normalize(&self, index: usize, value: &mut DbValue) -> Result<()> {
        self.normalize_to(self.properties[index].model_type, index, value)
    }

    /// The same for a value as it is stored.
    pub(crate) fn normalize_stored(&self, index: usize, value: &mut DbValue) -> Result<()> {
        self.normalize_to(self.properties[index].db_type(), index, value)
    }

    fn normalize_to(&self, db_type: DbType, index: usize, value: &mut DbValue) -> Result<()> {
        let property = &self.properties[index];
        let is_valid = if value.is_null() { property.type_is_nullable } else { value::normalize(value, db_type) };
        if is_valid {
            return Ok(());
        }
        Err(Exception::invalid_cast(format!(
            "The database value of type '{}' for the property '{}.{}' can't be converted to type '{}'.",
            value.db_type().map_or("null", DbType::type_name),
            self.name,
            property.name,
            db_type.type_name()
        )))
    }

    /// Turns a stored value into the one of the property.
    pub(crate) fn convert_from_provider(&self, index: usize, value: &mut DbValue) -> Result<()> {
        if let Some(converter) = &self.properties[index].converter {
            let stored = std::mem::replace(value, DbValue::Null);
            *value = converter
                .convert_from_provider(stored)
                .map_err(|e| conversion_error(e, self.name, self.properties[index].name))?;
        }
        self.normalize(index, value)
    }

    /// The value to store for one of the property.
    pub(crate) fn convert_to_provider(&self, index: usize, value: DbValue) -> Result<DbValue> {
        self.properties[index].convert_to_provider(self.name, value)
    }

    /// The primary key among the values of all properties.
    pub fn key_values(&self, values: &[DbValue]) -> Vec<DbValue> {
        self.key.iter().map(|i| values[*i].clone()).collect()
    }
}

pub(crate) fn storing_error(error: Exception, entity: &str, property: &str) -> Exception {
    Exception::invalid_operation(format!(
        "An error occurred while converting a value of the property '{entity}.{property}' to the type that is stored. \
         See the inner exception for more information."
    ))
    .with_inner(error)
}

/// `IProperty`: a property and its mapping.
#[derive(Debug, Clone)]
pub struct Property {
    pub(crate) name: &'static str,
    pub(crate) index: usize,
    /// The type of the values that entities have.
    pub(crate) model_type: DbType,
    /// How they are stored, if not as they are.
    pub(crate) converter: Option<AnyValueConverter>,
    pub(crate) type_is_nullable: bool,
    pub(crate) is_nullable: bool,
    pub(crate) is_key: bool,
    pub(crate) is_foreign_key: bool,
    pub(crate) value_generated: ValueGenerated,
    pub(crate) is_concurrency_token: bool,
    pub(crate) max_length: Option<usize>,
    pub(crate) precision: Option<u32>,
    pub(crate) scale: Option<u32>,
    pub(crate) column_name: String,
    pub(crate) column_type: Option<String>,
    /// As it is stored.
    pub(crate) default_value: Option<DbValue>,
    pub(crate) default_value_sql: Option<String>,
    pub(crate) sentinel: Option<DbValue>,
    /// `PropertyValue::unset_value`
    pub(crate) unset_value: fn() -> Option<DbValue>,
}

impl Property {
    /// `Name`: the name of the field.
    pub fn name(&self) -> &str {
        self.name
    }

    /// `GetIndex()`: the position in rows and value lists.
    pub fn index(&self) -> usize {
        self.index
    }

    /// The type of the stored value: the `ProviderClrType` of the converter if
    /// there is one.
    pub fn db_type(&self) -> DbType {
        self.converter.as_ref().map_or(self.model_type, AnyValueConverter::provider_type)
    }

    /// `GetValueConverter()`: how the values of the property are stored, if
    /// `has_conversion` was used. The context converts them, so a database
    /// provider only gets stored values.
    pub fn value_converter(&self) -> Option<&AnyValueConverter> {
        self.converter.as_ref()
    }

    pub(crate) fn convert_to_provider(&self, entity: &str, value: DbValue) -> Result<DbValue> {
        match &self.converter {
            Some(converter) => converter.convert_to_provider(value).map_err(|e| storing_error(e, entity, self.name)),
            None => Ok(value),
        }
    }

    /// `IsNullable`: whether the column accepts null.
    pub fn is_nullable(&self) -> bool {
        self.is_nullable
    }

    /// `IsPrimaryKey()`: whether the property is part of the key.
    pub fn is_primary_key(&self) -> bool {
        self.is_key
    }

    /// `IsForeignKey()`: whether the property is part of a foreign key.
    pub fn is_foreign_key(&self) -> bool {
        self.is_foreign_key
    }

    /// `ValueGenerated`
    pub fn value_generated(&self) -> ValueGenerated {
        self.value_generated
    }

    /// `IsConcurrencyToken`: whether an update checks that the stored value
    /// is still the one that was read.
    pub fn is_concurrency_token(&self) -> bool {
        self.is_concurrency_token
    }

    /// `GetMaxLength()`
    pub fn max_length(&self) -> Option<usize> {
        self.max_length
    }

    /// `GetPrecision()`: how many digits a `Decimal` has in the database, or
    /// how many digits the seconds of a time have after the point.
    pub fn precision(&self) -> Option<u32> {
        self.precision
    }

    /// `GetScale()`: how many of the digits of a `Decimal` come after the
    /// point.
    pub fn scale(&self) -> Option<u32> {
        self.scale
    }

    /// `GetColumnName()`
    pub fn column_name(&self) -> &str {
        &self.column_name
    }

    /// The column type set with `has_column_type`; otherwise the provider
    /// chooses one.
    pub fn column_type(&self) -> Option<&str> {
        self.column_type.as_deref()
    }

    /// `GetDefaultValue()`: the default of the column as it is stored, if it is
    /// a constant.
    pub fn default_value(&self) -> Option<&DbValue> {
        self.default_value.as_ref()
    }

    /// `GetDefaultValueSql()`: the default of the column, if it is an
    /// expression.
    pub fn default_value_sql(&self) -> Option<&str> {
        self.default_value_sql.as_deref()
    }

    /// Whether the column has a default, a constant or an expression.
    pub fn has_default_value(&self) -> bool {
        self.default_value.is_some() || self.default_value_sql.is_some()
    }

    /// `Sentinel`, if it isn't the default of the type.
    pub fn sentinel(&self) -> Option<&DbValue> {
        self.sentinel.as_ref()
    }

    /// Whether a value counts as not set, so that one is generated: null for
    /// an `Option`, and the default of any other type, such as `0`.
    /// `has_sentinel` changes it.
    pub fn is_unset(&self, value: &DbValue) -> bool {
        match &self.sentinel {
            Some(sentinel) => value == sentinel,
            None if self.type_is_nullable => value.is_null(),
            None => value.is_default(),
        }
    }

    /// What rows that exist already can get, as it is stored, when the column is
    /// added: the default of the type, such as `0` or the first variant of an
    /// enum. `None` if it can't be stored, or not be read again.
    ///
    /// It calls the functions of the converter, which may not expect a value that
    /// the application doesn't use. So a panic in them means `None`, too.
    pub fn default_for_rows(&self) -> Option<DbValue> {
        let value = (self.unset_value)()?;
        let Some(converter) = &self.converter else { return Some(value) };
        let convert = || {
            let stored = converter.convert_to_provider(value).ok()?;
            converter.convert_from_provider(stored.clone()).is_ok().then_some(stored)
        };
        std::panic::catch_unwind(AssertUnwindSafe(convert)).ok().flatten()
    }

    /// The value of a property that isn't set.
    pub(crate) fn unset_value(&self) -> DbValue {
        if let Some(sentinel) = &self.sentinel {
            sentinel.clone()
        } else if self.type_is_nullable {
            DbValue::Null
        } else {
            self.model_type.default_value()
        }
    }

    /// The type as written in Rust, for messages.
    pub(crate) fn type_name(&self) -> String {
        let name = self.model_type.type_name();
        if self.type_is_nullable { format!("Option<{name}>") } else { name.to_owned() }
    }
}
