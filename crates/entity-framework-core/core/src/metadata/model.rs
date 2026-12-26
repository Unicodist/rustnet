//! The finished model.

use std::any::{Any, TypeId};
use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt;
use std::panic::AssertUnwindSafe;
use std::sync::Arc;

use parking_lot::RwLock;
use rustnet_system::{Exception, Result};

use crate::entity::{Entity, EntityCell, conversion_error};
use crate::metadata::{ForeignKey, Hierarchy, Index, Navigation, QueryFilter};
use crate::navigation::AnyTracked;
use crate::property_set::PropertySet;
use crate::query::ExpressionNode;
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
    has_query_filters: bool,
    annotations: RwLock<HashMap<TypeId, Arc<dyn Any + Send + Sync>>>,
}

impl fmt::Debug for Model {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Model").field("entity_types", &self.entity_types).finish_non_exhaustive()
    }
}

impl Model {
    pub(crate) fn new(entity_types: Vec<EntityType>, foreign_keys: Vec<Arc<ForeignKey>>) -> Self {
        // An owned type can be there several times.
        let by_type = entity_types.iter().enumerate().filter(|(_, e)| !e.is_owned());
        let by_type = by_type.map(|(i, e)| (e.type_id, i)).collect();
        Self {
            has_query_filters: entity_types.iter().any(|e| !e.query_filters.is_empty()),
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

    /// `GetEntityTypes()`. Types that derive from others come after all that
    /// don't.
    pub fn entity_types(&self) -> &[Arc<EntityType>] {
        &self.entity_types
    }

    /// The relationships of all entity types.
    pub fn foreign_keys(&self) -> &[Arc<ForeignKey>] {
        &self.foreign_keys
    }

    /// Whether an entity type has a [query filter](EntityType::query_filters).
    pub(crate) fn has_query_filters(&self) -> bool {
        self.has_query_filters
    }

    /// `FindEntityType(typeof(T))`. An [owned type](trait@Entity#owned-types) is
    /// found through its owner: the navigation says the position of its
    /// [entity type](Navigation::target_entity_type).
    pub fn find_entity_type<T: Entity>(&self) -> Option<&Arc<EntityType>> {
        self.by_type_id(TypeId::of::<T>())
    }

    fn by_type_id(&self, type_id: TypeId) -> Option<&Arc<EntityType>> {
        self.by_type.get(&type_id).map(|i| &self.entity_types[*i])
    }

    /// The type of an entity that is known to be of `entity_type`, or of a type
    /// that derives from it.
    pub(crate) fn type_of<'a>(
        &'a self,
        entity: &dyn EntityCell,
        entity_type: &'a Arc<EntityType>,
    ) -> &'a Arc<EntityType> {
        if entity_type.hierarchy.is_none() || entity_type.type_id == entity.entity_type_id() {
            return entity_type;
        }
        self.by_type_id(entity.entity_type_id()).expect("a model has all types of a hierarchy")
    }
}

/// `IEntityType`: an entity type and its mapping.
///
/// All types of an [inheritance](trait@Entity#inheritance) hierarchy have the
/// same table and the same lists of [properties](Self::properties),
/// [navigations](Self::navigations) and [foreign keys](Self::foreign_keys), so
/// that one row fits all of them. [`has_property`](Self::has_property) says which
/// properties belong to the type itself.
#[derive(Debug, Clone)]
pub struct EntityType {
    pub(crate) name: &'static str,
    pub(crate) full_name: Cow<'static, str>,
    pub(crate) type_id: TypeId,
    /// The position in the model of the type at the top of the hierarchy, which
    /// has the key and the table.
    pub(crate) root: usize,
    /// The position in the model.
    pub(crate) position: usize,
    /// None for a type without inheritance.
    pub(crate) hierarchy: Option<Arc<Hierarchy>>,
    /// The position in the hierarchy.
    pub(crate) ordinal: usize,
    pub(crate) base_type: Option<usize>,
    /// The properties that the type declares or inherits.
    pub(crate) members: PropertySet,
    /// Those with the ones of all types that derive from it.
    pub(crate) readable: PropertySet,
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
    /// The same for all types of a hierarchy.
    pub(crate) query_filters: Vec<QueryFilter>,
    /// Whether a property is stored as another type.
    pub(crate) has_converters: bool,
    /// Whether a type of the hierarchy is part of a relationship.
    pub(crate) has_relationships: bool,
    /// How many of the properties the Rust type has. The others are those of the
    /// key of an owned type, whose values only the context has.
    pub(crate) declared_count: usize,
    pub(crate) ownership: Option<Arc<ForeignKey>>,
    /// Whether a type of the hierarchy owns others.
    pub(crate) has_owned: bool,
}

impl EntityType {
    /// `DisplayName()`: the name of the Rust type, without modules.
    pub fn name(&self) -> &str {
        self.name
    }

    /// `Name`: the name of the Rust type with its modules. For an
    /// [owned type](trait@Entity#owned-types), it is that of the owner and its
    /// navigation as well: `shop::Order.lines#OrderLine`.
    pub fn full_name(&self) -> &str {
        &self.full_name
    }

    /// The position in [`Model::entity_types`].
    pub fn index(&self) -> usize {
        self.position
    }

    /// `BaseType`: the position of the type that this one derives from in
    /// [`Model::entity_types`].
    pub fn base_type(&self) -> Option<usize> {
        self.base_type
    }

    /// `GetRootType()`: the position of the type at the top of the hierarchy, or
    /// of this type. Its table has the entities of all types of the hierarchy.
    pub fn root_type(&self) -> usize {
        self.root
    }

    /// `GetRootType().Name`: the [full name](Self::full_name) of the type at the
    /// top of the hierarchy, or of this type.
    pub fn root_type_name(&self) -> &str {
        self.hierarchy.as_ref().map_or(&self.full_name, |h| &h.root_name)
    }

    /// `GetDerivedTypes()`: the positions of the types that derive from this
    /// one, directly or not.
    pub fn derived_types(&self) -> impl Iterator<Item = usize> + '_ {
        let derived = self.hierarchy.iter().flat_map(|h| &h.types[h.derived_inclusive(self.ordinal)]);
        derived.skip(1).map(|t| t.position)
    }

    /// `IsAbstract()`: whether all entities are of a type that derives from this
    /// one.
    pub fn is_abstract(&self) -> bool {
        self.hierarchy.as_ref().is_some_and(|h| h.types[self.ordinal].value.is_none())
    }

    /// `FindDiscriminatorProperty()`: the property that says of which type of the
    /// hierarchy a row is.
    pub fn discriminator_property(&self) -> Option<&Property> {
        self.hierarchy.as_ref().map(|h| &self.properties[h.discriminator])
    }

    /// `GetDiscriminatorValue()`: what the discriminator is for entities of this
    /// type, as the property has it.
    pub fn discriminator_value(&self) -> Option<&DbValue> {
        self.hierarchy.as_ref()?.types[self.ordinal].value.as_ref()
    }

    /// Whether the property belongs to the type, or to one that it derives from.
    /// The other ones are those of other types in the same hierarchy; entities of
    /// this type have no value for them, and their columns are null.
    pub fn has_property(&self, property: &Property) -> bool {
        self.members.contains(property.index)
    }

    /// Whether a query for the type needs the column: it belongs to the type
    /// itself, or to one that derives from it.
    pub fn is_read(&self, property: &Property) -> bool {
        self.readable.contains(property.index)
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

    /// `IsOwned()`: whether the entities are a part of others; see
    /// [owned types](trait@Entity#owned-types).
    pub fn is_owned(&self) -> bool {
        self.ownership.is_some()
    }

    /// `FindOwnership()`: the relationship between an owned type and its owner.
    pub fn ownership(&self) -> Option<&Arc<ForeignKey>> {
        self.ownership.as_ref()
    }

    /// Whether the Rust type has no field for the property: `IsShadowProperty()`.
    pub(crate) fn is_shadow(&self, property: usize) -> bool {
        property >= self.declared_count
    }

    /// Whether a property has the key of the owner, or a part of it.
    pub(crate) fn is_of_owner(&self, property: usize) -> bool {
        self.ownership.as_ref().is_some_and(|fk| fk.properties.contains(&property))
    }

    /// The navigations to entities that are a part of this one.
    pub(crate) fn owned_navigations(&self) -> impl Iterator<Item = &Navigation> {
        self.navigations.iter().filter(|n| self.has_owned && n.is_owned())
    }

    /// `GetSchema()`
    pub fn schema(&self) -> Option<&str> {
        self.schema.as_deref()
    }

    /// `GetProperties()`, in the order of their indexes. Rows and value lists
    /// have the same order. In a hierarchy, these are the properties of all types;
    /// see [`has_property`](Self::has_property).
    pub fn properties(&self) -> &[Property] {
        &self.properties
    }

    /// `FindProperty(name)`: a property that the type declares or inherits.
    pub fn find_property(&self, name: &str) -> Option<&Property> {
        self.properties.iter().find(|p| p.name == name && self.has_property(p))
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
    /// type, or another one of its hierarchy.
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

    /// `FindNavigation(name)`: a navigation that the type declares or inherits.
    pub fn find_navigation(&self, name: &str) -> Option<&Navigation> {
        self.navigations.iter().find(|n| n.name == name && self.has_navigation(n))
    }

    /// Whether the navigation belongs to the type, and not to another one of the
    /// hierarchy.
    pub(crate) fn has_navigation(&self, navigation: &Navigation) -> bool {
        navigation.owners().contains(&self.ordinal)
    }

    /// The foreign keys that refer to this type, but not to `other`, which has
    /// the same key.
    pub(crate) fn referencing_foreign_keys_without(
        &self,
        other: Option<&Arc<EntityType>>,
    ) -> impl Iterator<Item = &Arc<ForeignKey>> {
        self.referencing_foreign_keys.iter().filter(move |fk| !other.is_some_and(|other| fk.has_principal(other)))
    }

    /// The foreign keys that entities of this type have. Another type of the
    /// hierarchy can have more.
    pub(crate) fn own_foreign_keys(&self) -> impl Iterator<Item = &Arc<ForeignKey>> {
        self.foreign_keys.iter().filter(|fk| fk.has_dependent(self))
    }

    /// The value of an entity that isn't tracked. A shadow property isn't set.
    pub(crate) fn value_of(&self, entity: &dyn EntityCell, property: usize) -> Result<DbValue> {
        if self.is_shadow(property) { Ok(self.properties[property].unset_value()) } else { entity.value(property) }
    }

    /// Those of all shadow properties, while they aren't set.
    pub(crate) fn unset_shadow_values(&self) -> impl Iterator<Item = DbValue> {
        self.properties[self.declared_count..].iter().map(Property::unset_value)
    }

    /// The values of an entity, in the order of the properties. Shadow properties
    /// aren't set.
    pub(crate) fn values_of(&self, entity: &dyn EntityCell) -> Result<Vec<DbValue>> {
        let mut values = entity.values(self.declared_count)?;
        values.extend(self.unset_shadow_values());
        // The one that says of which type it is, if no field has it.
        if let Some(hierarchy) = self.hierarchy.as_ref().filter(|h| !h.is_mapped) {
            if let Some(value) = &hierarchy.types[self.ordinal].value {
                values[hierarchy.discriminator] = value.clone();
            }
        }
        Ok(values)
    }

    /// If an entity has its discriminator in a field: the position and the only
    /// value that it can have.
    pub(crate) fn mapped_discriminator(&self) -> Option<(usize, &DbValue)> {
        let hierarchy = self.hierarchy.as_ref().filter(|h| h.is_mapped)?;
        Some((hierarchy.discriminator, hierarchy.types[self.ordinal].value.as_ref()?))
    }

    /// Fails if a new entity says that it is of another type.
    pub(crate) fn check_discriminator(&self, values: &[DbValue]) -> Result<()> {
        match self.mapped_discriminator() {
            Some((index, expected)) if values[index] != *expected => Err(Exception::invalid_operation(format!(
                "The discriminator property '{0}.{1}' of an entity of type '{0}' has the value '{2}', but it must be \
                 '{expected}'. Leave it at its default value to have it set when the entity is added.",
                self.name, self.properties[index].name, values[index]
            ))),
            _ => Ok(()),
        }
    }

    /// `GetIndexes()`: those that were configured, and one for every foreign key
    /// that none of them nor the key is good for.
    pub fn indexes(&self) -> &[Index] {
        &self.indexes
    }

    /// `GetDeclaredQueryFilters()`: the conditions that
    /// [`has_query_filter`](super::EntityTypeBuilder::has_query_filter) added to
    /// all queries. Types that derive from others have those of the root.
    pub fn query_filters(&self) -> &[QueryFilter] {
        &self.query_filters
    }

    /// Whether the type is part of a relationship.
    pub(crate) fn has_relationships(&self) -> bool {
        self.has_relationships
    }

    /// The condition that a row of the table is an entity of this type, or of one
    /// that derives from it. `None` if all are.
    pub(crate) fn condition(&self) -> Option<ExpressionNode> {
        let hierarchy = self.hierarchy.as_ref().filter(|h| h.has_other_rows(self.ordinal))?;
        let discriminator = &self.properties[hierarchy.discriminator];
        Some(hierarchy.is_type(self.ordinal, discriminator.index, discriminator.model_type))
    }

    /// Whether [`condition`](Self::condition) is true for a row.
    pub(crate) fn is_met_by(&self, row: &mut [DbValue]) -> Result<bool> {
        match self.hierarchy.as_ref().filter(|h| h.has_other_rows(self.ordinal)) {
            Some(hierarchy) => Ok(self.ordinal_of(hierarchy, row)?.is_some()),
            None => Ok(true),
        }
    }

    fn ordinal_of(&self, hierarchy: &Hierarchy, row: &mut [DbValue]) -> Result<Option<usize>> {
        let discriminator = &mut row[hierarchy.discriminator];
        if discriminator.is_null() {
            return Ok(None);
        }
        self.normalize(hierarchy.discriminator, discriminator)?;
        Ok(hierarchy.find(self.ordinal, discriminator))
    }

    /// Whether the entity in a row has the property. The discriminator must have
    /// its own value already, and not the stored one.
    pub(crate) fn is_property_of_row(&self, property: usize, row: &mut [DbValue]) -> Result<bool> {
        let Some(hierarchy) = &self.hierarchy else { return Ok(true) };
        let ordinal = self.ordinal_of(hierarchy, row)?;
        Ok(ordinal.is_some_and(|o| hierarchy.types[o].members.contains(property)))
    }

    /// Normalizes the values of a row, and returns the position in the hierarchy
    /// of the type that it is of.
    pub(crate) fn normalize_row(&self, row: &mut [DbValue]) -> Result<usize> {
        let Some(hierarchy) = &self.hierarchy else {
            row.iter_mut().enumerate().try_for_each(|(index, value)| self.normalize(index, value))?;
            return Ok(0);
        };
        let Some(ordinal) = self.ordinal_of(hierarchy, row)? else {
            return Err(hierarchy.unknown_type(self.ordinal, &row[hierarchy.discriminator]));
        };
        let members = &hierarchy.types[ordinal].members;
        for (index, value) in row.iter_mut().enumerate() {
            match members.contains(index) {
                true => self.normalize(index, value)?,
                // Another type can use the same column.
                false => *value = DbValue::Null,
            }
        }
        Ok(ordinal)
    }

    /// The condition that the entity whose discriminator would be in the last
    /// one of its columns, at `column`, is of a type of the same hierarchy.
    pub(crate) fn is_type(&self, type_id: TypeId, column: usize) -> Option<ExpressionNode> {
        let hierarchy = self.hierarchy.as_ref()?;
        let ordinal = hierarchy.types.iter().position(|t| t.type_id == type_id)?;
        let discriminator = &self.properties[hierarchy.discriminator];
        let column = column + 1 + discriminator.index - self.properties.len();
        Some(hierarchy.is_type(ordinal, column, discriminator.model_type))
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
        let is_valid = match value.is_null() {
            true => property.type_is_nullable || !property.null_markers.is_empty(),
            false => value::normalize(value, db_type),
        };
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
                .map_err(|e| conversion_error(e, self.name, &self.properties[index].name))?;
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
    pub(crate) name: Cow<'static, str>,
    pub(crate) index: usize,
    /// The type of the values that entities have.
    pub(crate) model_type: DbType,
    /// How they are stored, if not as they are.
    pub(crate) converter: Option<AnyValueConverter>,
    pub(crate) type_is_nullable: bool,
    /// For each complex property around this one that can be null, the property
    /// that is null if it is; the outermost first. Then this one is null as well,
    /// whatever its type is.
    pub(crate) null_markers: Vec<usize>,
    /// Whether an entity can have null here, but not save it. The column can still
    /// be nullable, because of a complex property that can be null.
    pub(crate) is_required: bool,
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
    /// What a discriminator is for rows that are older than the column, as it is
    /// stored.
    pub(crate) value_of_rows: Option<DbValue>,
}

impl Property {
    /// `Name`: the name of the field. For a property of a
    /// [complex type](trait@crate::ComplexType), it has the names of all fields on
    /// the way to it: `address.city`.
    pub fn name(&self) -> &str {
        &self.name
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
            Some(converter) => converter.convert_to_provider(value).map_err(|e| storing_error(e, entity, &self.name)),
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

    /// Whether an entity can't have null here, unless a complex property around
    /// this one is null.
    #[doc(hidden)]
    pub fn needs_value(&self) -> bool {
        self.is_required || !self.type_is_nullable
    }

    /// For each complex property around this one that can be null, the index of
    /// the property that is null if it is. The outermost is the first.
    #[doc(hidden)]
    pub fn null_markers(&self) -> &[usize] {
        &self.null_markers
    }

    /// Whether a complex property around this one is null in the row.
    pub(crate) fn is_in_null(&self, values: &[DbValue]) -> bool {
        self.null_markers.iter().any(|marker| values[*marker].is_null())
    }

    /// What rows that exist already can get, as it is stored, when the column is
    /// added: the default of the type, such as `0` or the first variant of an
    /// enum. For a discriminator, it is the value of the first type that isn't
    /// abstract. `None` if it can't be stored, or not be read again.
    ///
    /// It calls the functions of the converter, which may not expect a value that
    /// the application doesn't use. So a panic in them means `None`, too.
    pub fn default_for_rows(&self) -> Option<DbValue> {
        if self.value_of_rows.is_some() {
            return self.value_of_rows.clone();
        }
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
