//! `ModelBuilder`: the fluent API used in `on_model_creating`.

use std::any::TypeId;
use std::marker::PhantomData;
use std::sync::Arc;

use rustnet_system::{Exception, Result};

use crate::complex_type::{ComplexField, ComplexType};
use crate::context::{DbContext, IDbContext};
use crate::entity::{Entity, MemberSelection, OwnedEntity};
use crate::metadata::hierarchy::{self, DiscriminatorBuilder, DiscriminatorDraft, TypeDraft};
use crate::metadata::index::{self, IndexBuilder, IndexDraft};
use crate::metadata::ownership::{self, Ownership};
use crate::metadata::relationships::{self, Relationship, RelationshipDraft};
use crate::metadata::{
    CollectionNavigationBuilder, DeleteBehavior, EntityDefinition, EntityType, ForeignKey, Model, Navigation,
    OwnedNavigationBuilder, Property, PropertyDefinition, QueryFilter, ReferenceNavigationBuilder, ValueGenerated,
};
use crate::navigation::{Collection, NavigationExpression, Reference};
use crate::property_set::PropertySet;
use crate::query::{ComplexPropertyExpression, Expression, ExpressionNode, MemberExpression, NonNullable, Nullability};
use crate::value::{DbType, DbValue, IntoPropertyValue, PropertyValue};
use crate::value_conversion::{AnyValueConverter, ConvertTo, ValueConverter};

const IS_OWNED: &str = "an owned type is a part of its owner: it has no `DbSet`, and `owns_one` or `owns_many` of the \
                        owner configures it";

/// `ModelBuilder`: configures the entity types of a context. The context's
/// `on_model_creating` gets it after the attributes of the types are applied,
/// and what it says wins over them.
///
/// ```
/// use rustnet_entity_framework_core::{DbContext, DbSet, Entity, ModelBuilder};
/// use rustnet_system::Result;
///
/// #[derive(Entity)]
/// struct OrderLine {
///     order_id: i32,
///     line_number: i32,
///     product: Option<String>,
/// }
///
/// #[derive(DbContext)]
/// struct ShopContext {
///     context: DbContext,
///     order_lines: DbSet<OrderLine>,
/// }
///
/// impl ShopContext {
///     fn on_model_creating(model: &mut ModelBuilder) -> Result<()> {
///         model.entity_with::<OrderLine>(|line| {
///             line.to_table("lines").has_key(|l| (l.order_id, l.line_number));
///             line.property(|l| l.product).has_column_name("product_name").is_required(true);
///         });
///         Ok(())
///     }
/// }
/// ```
#[derive(Debug, Default)]
pub struct ModelBuilder {
    pub(super) entities: Vec<EntityDraft>,
    pub(super) relationships: Vec<RelationshipDraft>,
    /// What applies to all properties of a type.
    types: TypeDrafts,
    /// The first mistake that a method couldn't report.
    error: Option<String>,
}

/// What is configured for all properties of a type.
#[derive(Debug, Default)]
pub(super) struct TypeDrafts(Vec<(TypeId, PropertyDraft)>);

impl TypeDrafts {
    fn get_or_add(&mut self, type_id: TypeId) -> &mut PropertyDraft {
        let index = self.0.iter().position(|(id, _)| *id == type_id).unwrap_or_else(|| {
            self.0.push((type_id, PropertyDraft::default()));
            self.0.len() - 1
        });
        &mut self.0[index].1
    }

    /// Gives a property what it doesn't say itself.
    pub(super) fn configure(&self, definition: &PropertyDefinition, draft: &mut PropertyDraft) {
        if let Some((_, of_type)) = self.0.iter().find(|(id, _)| *id == definition.value_type) {
            draft.inherit(of_type);
        }
    }
}

/// An entity type with those that derive from it.
#[derive(Debug)]
pub(super) struct EntityDraft {
    /// The type itself and the derived ones.
    pub(super) types: Vec<TypeDraft>,
    pub(super) discriminator: Option<DiscriminatorDraft>,
    /// What all types declare.
    pub(super) definition: EntityDefinition,
    /// The name of the context's `DbSet`.
    set_name: Option<&'static str>,
    table: Option<String>,
    schema: Option<String>,
    is_view: bool,
    /// Empty for no key.
    key: Option<Vec<usize>>,
    pub(super) properties: Vec<PropertyDraft>,
    indexes: Vec<IndexDraft>,
    query_filters: Vec<QueryFilter>,
    pub(super) ownership: Option<Ownership>,
}

#[derive(Debug, Default, Clone)]
pub(super) struct PropertyDraft {
    is_required: Option<bool>,
    pub(super) max_length: Option<usize>,
    precision: Option<u32>,
    scale: Option<u32>,
    pub(super) column_name: Option<String>,
    column_type: Option<String>,
    value_generated: Option<ValueGenerated>,
    is_concurrency_token: Option<bool>,
    default_value: Option<DbValue>,
    default_value_sql: Option<String>,
    sentinel: Option<DbValue>,
    pub(super) converter: Option<AnyValueConverter>,
    /// Whether the converter is the one of the type, so that a foreign key can
    /// still take that of its key.
    is_converter_of_type: bool,
    is_column_type_of_type: bool,
}

impl PropertyDraft {
    /// The configuration of a foreign key property that isn't declared.
    pub(super) fn for_foreign_key(&self) -> Self {
        let column_type = self.column_type.clone().filter(|t| !ownership::is_serial(t));
        Self {
            max_length: self.max_length,
            precision: self.precision,
            scale: self.scale,
            column_type,
            converter: self.converter.clone(),
            is_converter_of_type: self.is_converter_of_type,
            is_column_type_of_type: self.is_column_type_of_type,
            ..Self::default()
        }
    }

    /// Takes what isn't set from the configuration of the type.
    fn inherit(&mut self, other: &Self) {
        // The column type would win over what the property says itself.
        let has_own_type = self.column_type.is_some()
            || self.converter.is_some()
            || self.precision.is_some()
            || self.max_length.is_some();
        if !has_own_type {
            self.column_type.clone_from(&other.column_type);
            self.is_column_type_of_type = true;
        }
        if self.precision.is_none() {
            (self.precision, self.scale) = (other.precision, other.scale);
        }
        self.max_length = self.max_length.or(other.max_length);
        if self.converter.is_none() {
            self.converter.clone_from(&other.converter);
            self.is_converter_of_type = true;
        }
    }
}

impl ModelBuilder {
    /// `new ModelBuilder()`
    pub fn new() -> Self {
        Self::default()
    }

    /// `Entity<T>()`: adds `T` to the model if it isn't part of it yet, and
    /// returns its configuration.
    pub fn entity<T: Entity>(&mut self) -> EntityTypeBuilder<'_, T> {
        const { assert!(!T::IS_OWNED, "{}", IS_OWNED) };
        let (index, _) = self.entity_index::<T>();
        EntityTypeBuilder::new(self, index)
    }

    /// `Entity<T>(entity => ...)`
    pub fn entity_with<T: Entity>(&mut self, configure: impl FnOnce(&mut EntityTypeBuilder<'_, T>)) -> &mut Self {
        configure(&mut self.entity::<T>());
        self
    }

    /// `configurationBuilder.Properties<P>()` in `ConfigureConventions`:
    /// configures all properties of a type, also those that are an `Option` of
    /// it, in all entities. What is said about a single property with
    /// [`property`](EntityTypeBuilder::property) wins over it, and it wins over
    /// attributes that say the same thing. A property with its own conversion, length or precision
    /// doesn't take the column type.
    ///
    /// ```
    /// use rustnet_entity_framework_core::{DbType, Entity, ModelBuilder, PropertyValue};
    /// use rustnet_system::Decimal;
    ///
    /// #[derive(PropertyValue)]
    /// enum Status { Open, Closed }
    ///
    /// #[derive(Entity)]
    /// struct Order { id: i32, status: Status, total: Decimal }
    ///
    /// let mut model = ModelBuilder::new();
    /// model.entity::<Order>();
    /// model.properties::<Status>().have_conversion::<String>().have_max_length(20);
    /// model.properties::<Decimal>().have_precision_and_scale(18, 2);
    /// let model = model.finalize_model()?;
    /// let order = model.find_entity_type::<Order>().unwrap();
    /// assert_eq!(order.find_property("status").unwrap().db_type(), DbType::String);
    /// # assert_eq!(order.find_property("status").unwrap().max_length(), Some(20));
    /// # assert_eq!(order.find_property("total").unwrap().scale(), Some(2));
    /// # Ok::<(), rustnet_system::Exception>(())
    /// ```
    pub fn properties<P: NonNullable>(&mut self) -> PropertiesConfigurationBuilder<'_, P> {
        PropertiesConfigurationBuilder { draft: self.types.get_or_add(TypeId::of::<P>()), _property: PhantomData }
    }

    /// Adds the type of a `DbSet`, which gives the table its name.
    pub(crate) fn add_set<T: Entity>(&mut self, set_name: &'static str) {
        const { assert!(!T::IS_OWNED, "{}", IS_OWNED) };
        let (index, ordinal) = self.entity_index::<T>();
        // The table is that of the root.
        if ordinal == 0 {
            self.entities[index].set_name.get_or_insert(set_name);
        }
    }

    /// Reports a mistake when the model is finished.
    pub(super) fn fail(&mut self, message: String) {
        self.error.get_or_insert(message);
    }

    /// The position of the type's hierarchy, and that of the type in it. It is
    /// added with the types that its navigations refer to.
    pub(super) fn entity_index<T: Entity>(&mut self) -> (usize, usize) {
        let ordinal = T::START.types;
        let type_id = TypeId::of::<T::Root>();
        if let Some(index) = self.entities.iter().position(|e| e.types[0].type_id == type_id && e.ownership.is_none()) {
            return (index, ordinal);
        }
        (self.add_draft::<T::Root>(None, true), ordinal)
    }

    /// Adds an entity type, and the ones that its navigations refer to.
    pub(super) fn add_draft<T: Entity>(&mut self, ownership: Option<Ownership>, has_targets: bool) -> usize {
        let (definition, types, discriminator) = hierarchy::merge::<T>();
        let targets: Vec<_> = definition.navigations.iter().map(|n| n.add_target).collect();
        self.entities.push(EntityDraft {
            types,
            discriminator,
            set_name: None,
            table: None,
            schema: None,
            is_view: false,
            key: None,
            properties: vec![PropertyDraft::default(); definition.properties.len()],
            indexes: definition.indexes.iter().map(IndexDraft::from).collect(),
            query_filters: Vec::new(),
            definition,
            ownership,
        });
        let index = self.entities.len() - 1;
        if has_targets {
            targets.into_iter().enumerate().for_each(|(navigation, add)| add(self, (index, navigation)));
        }
        index
    }

    /// `FinalizeModel()`: applies the conventions, checks the configuration
    /// and returns the model.
    pub fn finalize_model(mut self) -> Result<Model> {
        if let Some(error) = self.error {
            return Err(Exception::invalid_operation(error));
        }
        for entity in &mut self.entities {
            for (definition, draft) in entity.definition.properties.iter().zip(&mut entity.properties) {
                self.types.configure(definition, draft);
            }
            entity.configure_discriminator()?;
        }
        let (keys, ownerships) = ownership::find_keys(&mut self.entities, &self.relationships)?;
        let relationships = relationships::discover(&self.entities, &keys, self.relationships, ownerships)?;
        let mut is_foreign_key: Vec<_> =
            self.entities.iter().map(|e| vec![false; e.definition.properties.len()]).collect();
        for relationship in &relationships {
            let entity = relationship.dependent.entity();
            for property in &relationship.properties {
                if self.entities[entity].definition.properties[*property].is_in_complex_type {
                    return Err(in_complex_type(&self.entities[entity], *property, "a foreign key"));
                }
                is_foreign_key[entity][*property] = true;
            }
            configure_nullability(&mut self.entities[entity], &keys[entity], relationship)?;
        }
        inherit_converters(&mut self.entities, &keys, &relationships)?;
        // The roots first, in the order in which they were added.
        let mut next_position = self.entities.len();
        let positions: Vec<Vec<usize>> = self
            .entities
            .iter()
            .enumerate()
            .map(|(index, draft)| {
                let derived = next_position..next_position + draft.types.len() - 1;
                next_position = derived.end;
                std::iter::once(index).chain(derived).collect()
            })
            .collect();
        let mut entity_types: Vec<EntityType> = Vec::with_capacity(self.entities.len());
        let mut hierarchies = Vec::with_capacity(self.entities.len());
        let drafts = self.entities.into_iter().zip(keys).zip(is_foreign_key);
        let mut navigations = Vec::with_capacity(drafts.len());
        let mut uniqueness = Vec::with_capacity(drafts.len());
        for (index, ((mut draft, key), is_foreign_key)) in drafts.enumerate() {
            navigations.push(draft.definition.navigations.clone());
            uniqueness.push(draft.indexes.iter().map(IndexDraft::uniqueness).collect::<Vec<_>>());
            let discriminator = draft.discriminator.take();
            draft.configure_owned_table(&entity_types)?;
            let (entity_type, types) = draft.finish(index, key, &is_foreign_key)?;
            entity_types.push(entity_type);
            hierarchies.push((types, discriminator));
        }
        let foreign_keys = relationships.into_iter().enumerate().map(|(index, relationship)| {
            let dependent = &mut entity_types[relationship.dependent.entity()];
            let is_required = !relationship.properties.iter().any(|p| dependent.properties[*p].is_nullable);
            let default_behavior = if is_required { DeleteBehavior::Cascade } else { DeleteBehavior::ClientSetNull };
            let position = dependent.foreign_keys.len();
            let principal = relationship.principal.entity();
            let types = |end: relationships::End| {
                let (entity, ordinal) = (end.entity(), end.ordinal());
                (positions[entity][ordinal], ordinal..hierarchies[entity].0[ordinal].end)
            };
            let (dependent_type, dependent_types) = types(relationship.dependent);
            let (principal_type, principal_types) = types(relationship.principal);
            let foreign_key = Arc::new(ForeignKey {
                index,
                position,
                dependent: relationship.dependent.entity(),
                principal,
                dependent_type,
                principal_type,
                dependent_types,
                principal_types,
                properties: relationship.properties,
                principal_properties: entity_types[principal].key.clone(),
                is_unique: relationship.is_unique,
                is_required,
                is_ownership: relationship.is_ownership,
                delete_behavior: relationship.delete_behavior.unwrap_or(default_behavior),
                dependent_navigation: relationship.dependent.navigation(),
                principal_navigation: relationship.principal.navigation(),
                constraint_name: relationship.constraint_name,
            });
            entity_types[foreign_key.dependent].foreign_keys.push(foreign_key.clone());
            entity_types[principal].referencing_foreign_keys.push(foreign_key.clone());
            if foreign_key.is_ownership {
                entity_types[foreign_key.dependent].ownership = Some(foreign_key.clone());
                entity_types[principal].has_owned = true;
            }
            foreign_key
        });
        let foreign_keys: Vec<_> = foreign_keys.collect();
        for entity in 0..entity_types.len() {
            let mut principals = vec![false; entity_types.len()];
            let mut waiting = vec![entity];
            while let Some(dependent) = waiting.pop() {
                for foreign_key in &entity_types[dependent].foreign_keys {
                    if !std::mem::replace(&mut principals[foreign_key.principal], true) {
                        waiting.push(foreign_key.principal);
                    }
                }
            }
            entity_types[entity].principal_count = principals.into_iter().filter(|p| *p).count();
        }
        for (entity_type, uniqueness) in entity_types.iter_mut().zip(&uniqueness) {
            entity_type.has_relationships =
                !entity_type.foreign_keys.is_empty() || !entity_type.referencing_foreign_keys.is_empty();
            index::add_foreign_key_indexes(entity_type, uniqueness);
        }
        for (entity, definitions) in navigations.into_iter().enumerate() {
            let finished = definitions.into_iter().enumerate().map(|(index, definition)| {
                let find = |is_on_dependent: bool| {
                    foreign_keys.iter().find(|fk| {
                        let (type_index, navigation) = match is_on_dependent {
                            true => (fk.dependent, fk.dependent_navigation),
                            false => (fk.principal, fk.principal_navigation),
                        };
                        (type_index, navigation) == (entity, Some(index))
                    })
                };
                let is_on_dependent = find(true).is_some();
                let foreign_key = find(is_on_dependent).expect("every navigation has a relationship").clone();
                Navigation {
                    name: definition.name,
                    index,
                    is_collection: definition.is_collection,
                    is_on_dependent,
                    foreign_key,
                }
            });
            entity_types[entity].navigations = finished.collect();
        }
        let count = entity_types.len();
        let mut all = Vec::with_capacity(next_position);
        let mut derived = Vec::with_capacity(next_position - count);
        for ((entity_type, (types, discriminator)), positions) in
            entity_types.into_iter().zip(hierarchies).zip(&positions)
        {
            let mut types = hierarchy::expand(entity_type, &types, discriminator, positions)?.into_iter();
            all.extend(types.next());
            derived.extend(types);
        }
        all.extend(derived);
        Ok(Model::new(all, foreign_keys))
    }
}

/// `GetValueConverter()` of a foreign key is the one of the key that it refers
/// to, unless it has its own.
fn inherit_converters(entities: &mut [EntityDraft], keys: &[Vec<usize>], relationships: &[Relationship]) -> Result<()> {
    let pairs: Vec<_> = relationships
        .iter()
        .flat_map(|relationship| {
            let (dependent, principal) = (relationship.dependent.entity(), relationship.principal.entity());
            let properties = relationship.properties.iter().zip(&keys[principal]);
            properties.map(move |(property, key)| ((dependent, *property), (principal, *key)))
        })
        .collect();
    // A key can be a foreign key itself, so go on while something changes.
    let mut is_changed = true;
    while std::mem::take(&mut is_changed) {
        for ((dependent, property), (principal, key)) in &pairs {
            let types = |entity: usize, property: usize| entities[entity].definition.properties[property].value_type;
            let converter = entities[*principal].properties[*key].converter.clone();
            let has_column_type = entities[*principal].properties[*key].column_type.is_some();
            let has_same_type = types(*dependent, *property) == types(*principal, *key);
            let draft = &mut entities[*dependent].properties[*property];
            let has_own = draft.converter.is_some() && !draft.is_converter_of_type;
            // The number that the database generates for owned entities has
            // nothing of its type.
            if has_same_type && !has_own && !has_column_type && draft.is_column_type_of_type {
                draft.is_column_type_of_type = false;
                draft.column_type = None;
                is_changed = true;
            }
            if has_own || !has_same_type || draft.converter == converter {
                continue;
            }
            draft.converter = converter;
            // Not again, so that this ends if it refers to several keys.
            draft.is_converter_of_type = false;
            // It is for the values of the other converter.
            if std::mem::take(&mut draft.is_column_type_of_type) {
                draft.column_type = None;
            }
            is_changed = true;
        }
    }
    for ((dependent, property), (principal, key)) in pairs {
        let converter = |entity: usize, property: usize| &entities[entity].properties[property].converter;
        // With the same stored type, the rows would be written, but not found.
        let is_same = converter(dependent, property) == converter(principal, key)
            && entities[dependent].stored_type(property) == entities[principal].stored_type(key);
        if !is_same {
            let name = |entity: usize, property: usize| entities[entity].describe_property(property);
            let describe = |entity: usize, property: usize| match converter(entity, property) {
                Some(converter) => format!("with the {converter:?}"),
                None => "without a converter".to_owned(),
            };
            return Err(Exception::invalid_operation(format!(
                "The foreign key property '{}' is stored {}, but the key property '{}' that it refers to is stored \
                 {}. Give both the same type and configure only the conversion of the key, or use the same \
                 `ValueConverter` for both.",
                name(dependent, property),
                describe(dependent, property),
                name(principal, key),
                describe(principal, key)
            )));
        }
    }
    Ok(())
}

fn in_complex_type(entity: &EntityDraft, property: usize, what: &str) -> Exception {
    Exception::invalid_operation(format!(
        "The property '{}' cannot be part of {what}, because it belongs to a complex property. Add a property to the \
         entity type itself.",
        entity.describe_property(property)
    ))
}

/// `IsRequired` of a relationship is about its properties.
fn configure_nullability(entity: &mut EntityDraft, key: &[usize], relationship: &Relationship) -> Result<()> {
    let Some(is_required) = relationship.is_required else { return Ok(()) };
    let definitions = &entity.definition.properties;
    let can_be_null = |p: &&usize| definitions[**p].type_is_nullable && !key.contains(p);
    if !is_required && !relationship.properties.iter().any(|p| can_be_null(&p)) {
        // CoreStrings.ForeignKeyCannotBeOptional
        let names: Vec<_> = relationship.properties.iter().map(|p| format!("'{}'", definitions[*p].name)).collect();
        return Err(Exception::invalid_operation(format!(
            "The foreign key {{{}}} on entity type '{}' cannot be marked as optional because it does not contain any \
             property of a nullable type which is not part of a key. Any foreign key can be marked as required, but only \
             foreign keys with at least one property of a nullable type can be marked as optional.",
            names.join(", "),
            entity.types[relationship.dependent.ordinal()].name
        )));
    }
    let nullable: Vec<_> = relationship.properties.iter().filter(can_be_null).copied().collect();
    for property in nullable {
        entity.properties[property].is_required = Some(is_required);
    }
    Ok(())
}

impl EntityDraft {
    /// The type of the column.
    fn stored_type(&self, property: usize) -> DbType {
        let converter = &self.properties[property].converter;
        converter.as_ref().map_or(self.definition.properties[property].db_type, AnyValueConverter::provider_type)
    }

    /// The root of the hierarchy, still with the members of all types.
    fn finish(self, index: usize, key: Vec<usize>, is_foreign_key: &[bool]) -> Result<(EntityType, Vec<TypeDraft>)> {
        let name = self.definition.name;
        let declared_count = match self.ownership {
            Some(_) => self.types[0].properties.end,
            None => self.properties.len(),
        };
        let mut properties = Vec::with_capacity(self.properties.len());
        let types: Vec<_> = (0..self.properties.len()).map(|p| self.types[self.declaring_type(p)].name).collect();
        let columns = self.column_names();
        // `ValueGenerationConvention.ShouldHaveGeneratedProperty`
        let is_generated_key = |index: usize| match self.ownership {
            Some(_) => !is_foreign_key[index] && key.iter().filter(|p| !is_foreign_key[**p]).count() == 1,
            None => !is_foreign_key[index] && key.len() == 1,
        };
        let drafts = self.definition.properties.iter().zip(self.properties).zip(types.iter().zip(columns));
        for (index, ((definition, mut draft), (name, column))) in drafts.enumerate() {
            draft.column_name = Some(column);
            properties.push(draft.finish(
                name,
                index,
                definition,
                &key,
                is_generated_key(index),
                is_foreign_key[index],
            )?);
        }
        check_optional_values(&properties, &types)?;
        let indexes = self.indexes.into_iter().map(|i| i.finish(name, &properties)).collect::<Result<_>>()?;
        let all: PropertySet = (0..properties.len()).collect();
        let root = &self.types[0];
        let entity_type = EntityType {
            name,
            full_name: root.full_name.clone(),
            type_id: root.type_id,
            create: root.create,
            root: index,
            position: index,
            hierarchy: None,
            ordinal: 0,
            base_type: None,
            members: all.clone(),
            readable: all,
            has_relationships: false,
            table_name: self
                .table
                .or_else(|| self.definition.table.map(str::to_owned))
                .unwrap_or_else(|| self.set_name.unwrap_or(name).to_owned()),
            schema: self.schema.or_else(|| self.definition.schema.map(str::to_owned)),
            is_view: self.is_view,
            key_set: key.iter().copied().collect(),
            updatable: properties
                .iter()
                .filter(|p| !p.is_key && !p.value_generated.for_update())
                .map(|p| p.index)
                .collect(),
            has_converters: properties.iter().any(|p| p.converter.is_some()),
            properties,
            key,
            foreign_keys: Vec::new(),
            referencing_foreign_keys: Vec::new(),
            principal_count: 0,
            navigations: Vec::new(),
            indexes,
            query_filters: self.query_filters,
            declared_count,
            ownership: None,
            has_owned: false,
        };
        Ok((entity_type, self.types))
    }

    /// The table of an owned type, if it isn't configured. The owner is one of
    /// the types that are finished.
    fn configure_owned_table(&mut self, finished: &[EntityType]) -> Result<()> {
        let Some(ownership) = &self.ownership else { return Ok(()) };
        let owner = &finished[ownership.owner()];
        if self.schema.is_none() && self.definition.schema.is_none() {
            self.schema.clone_from(&owner.schema);
        }
        if self.table.is_some() || self.definition.table.is_some() {
            return Ok(());
        }
        let (navigation, is_collection) = ownership.navigation();
        if !is_collection {
            return Err(Exception::invalid_operation(format!(
                "The owned type '{0}' of the navigation '{1}.{navigation}' has no table. Add '#[table(\"...\")]' to \
                 '{0}', or call 'owns_one(|o| o.{navigation}).to_table(...)' in 'on_model_creating'. To store it in \
                 columns of the table '{2}', make it a complex type: derive 'ComplexType' for '{0}', and use a field \
                 with '#[complex_property]'.",
                self.definition.name, owner.name, owner.table_name
            )));
        }
        self.table = Some(format!("{}_{navigation}", owner.table_name));
        Ok(())
    }

    pub(super) fn find_key(&self) -> Result<Vec<usize>> {
        if let Some(key) = self.configured_key()? {
            return Ok(key);
        }
        self.find_id().map(|id| vec![id]).ok_or_else(|| {
            Exception::invalid_operation(format!(
                "The entity type '{}' requires a primary key to be defined. Name a property 'id' or add '#[key]' to \
                 it, or call 'has_key' in 'on_model_creating'. If you intended to use a keyless entity type, add \
                 '#[keyless]' or call 'has_no_key'. For more information on keyless entity types, see \
                 https://go.microsoft.com/fwlink/?linkid=2141943.",
                self.definition.name
            ))
        })
    }

    /// The key that the attributes and `on_model_creating` say. Empty for a
    /// keyless type.
    pub(super) fn configured_key(&self) -> Result<Option<Vec<usize>>> {
        // Only the root of a hierarchy has a key.
        let properties = &self.definition.properties[self.types[0].properties.clone()];
        if let Some(key) = &self.key {
            if let Some(property) = key.iter().find(|p| properties[**p].is_in_complex_type) {
                return Err(in_complex_type(self, *property, "a key"));
            }
            if let Some((i, _)) = key.iter().enumerate().find(|(i, p)| key[..*i].contains(p)) {
                let names: Vec<_> = key.iter().map(|p| format!("'{}'", properties[*p].name)).collect();
                return Err(Exception::invalid_operation(format!(
                    "The properties {{{}}} cannot be used for a key, because they contain a duplicate: '{}'.",
                    names.join(", "),
                    properties[key[i]].name
                )));
            }
            return Ok(Some(key.clone()));
        }
        if self.definition.is_keyless {
            return Ok(Some(Vec::new()));
        }
        let attributes: Vec<_> = (0..properties.len()).filter(|i| properties[*i].is_key).collect();
        Ok((!attributes.is_empty()).then_some(attributes))
    }

    /// `KeyDiscoveryConvention`: `id`, or else the name of the type and `id`.
    /// Case and underscores don't matter, as `Blog.BlogId` is `blog_id`.
    pub(super) fn find_id(&self) -> Option<usize> {
        let properties = &self.definition.properties[self.types[0].properties.clone()];
        let normalize = |name: &str| name.replace('_', "").to_lowercase();
        let type_id_name = normalize(self.definition.name) + "id";
        let find = |wanted: &str| properties.iter().position(|p| normalize(&p.name) == wanted);
        find("id").or_else(|| find(&type_id_name))
    }
}

/// Finds properties of optional complex properties that the database can't
/// generate, because there must be null if there is no value.
fn check_optional_values(properties: &[Property], types: &[&str]) -> Result<()> {
    for (property, entity) in properties.iter().zip(types).filter(|(p, _)| !p.null_markers.is_empty()) {
        let (name, generated) = (&property.name, property.value_generated);
        if generated == ValueGenerated::OnAdd && !property.has_default_value() {
            return Err(Exception::invalid_operation(format!(
                "The value of the property '{entity}.{name}' cannot be generated, because it belongs to a complex \
                 property that can be null. Give it a default value with 'has_default_value' or \
                 'has_default_value_sql', or configure it with 'value_generated_never' and set its value."
            )));
        }
        if generated.for_update() {
            return Err(Exception::invalid_operation(format!(
                "The value of the property '{entity}.{name}' cannot be generated, because it belongs to a complex \
                 property that can be null, and every row would have one. Move it to the entity type itself."
            )));
        }
    }
    Ok(())
}

impl PropertyDraft {
    fn finish(
        self,
        entity: &str,
        index: usize,
        definition: &PropertyDefinition,
        key: &[usize],
        is_generated_key: bool,
        is_foreign_key: bool,
    ) -> Result<Property> {
        let is_key = key.contains(&index);
        let name = &definition.name;
        let stored_type = self.converter.as_ref().map_or(definition.db_type, AnyValueConverter::provider_type);
        if self.is_required == Some(false) {
            if !definition.type_is_nullable {
                return Err(Exception::invalid_operation(format!(
                    "The property '{entity}.{name}' cannot be marked as nullable/optional because the type of the \
                     property is '{}' which is not a nullable type. Any property can be marked as \
                     non-nullable/required, but only properties of nullable types can be marked as nullable/optional.",
                    definition.db_type.type_name()
                )));
            }
            if is_key {
                return Err(Exception::invalid_operation(format!(
                    "The property '{entity}.{name}' cannot be marked as nullable/optional because the property is a \
                     part of a key. Any property can be marked as non-nullable/required, but only properties of \
                     nullable types and which are not part of a key can be marked as nullable/optional."
                )));
            }
        }
        // ValueGenerationConvention: integers and Guids that are the whole key.
        // A foreign key gets the value of the entity it refers to.
        let generated_by_convention = is_key
            && is_generated_key
            && !definition.is_enum
            && match definition.db_type {
                // The context generates it.
                DbType::Guid => true,
                DbType::Byte => false,
                // The database does.
                db_type => db_type.is_integer() && stored_type.is_integer(),
            };
        // RelationalValueGenerationConvention: the database has a value.
        let has_default = self.default_value.is_some() || self.default_value_sql.is_some();
        let is_generated = generated_by_convention || has_default;
        let default_generation = if is_generated { ValueGenerated::OnAdd } else { ValueGenerated::Never };
        let is_required = self.is_required.unwrap_or(definition.is_required);
        // With `true` as the default, `false` is the value that someone has set.
        let is_true = self.default_value == Some(DbValue::Boolean(true)) && !definition.type_is_nullable;
        let sentinel =
            self.sentinel.or_else(|| is_true.then_some(DbValue::Boolean(true))).or_else(|| definition.sentinel.clone());
        let mut property = Property {
            name: name.clone(),
            index,
            model_type: definition.db_type,
            converter: self.converter,
            type_is_nullable: definition.type_is_nullable,
            null_markers: definition.null_markers.clone(),
            is_required: definition.type_is_nullable && (is_required || is_key),
            is_nullable: !definition.null_markers.is_empty() || definition.type_is_nullable && !is_required && !is_key,
            is_key,
            is_foreign_key,
            value_generated: self.value_generated.or(definition.value_generated).unwrap_or(default_generation),
            is_concurrency_token: self.is_concurrency_token.unwrap_or(definition.is_concurrency_token),
            max_length: self.max_length.or(definition.max_length),
            // A precision without a scale also replaces the scale.
            precision: self.precision.or(definition.precision),
            scale: if self.precision.is_some() { self.scale } else { definition.scale },
            column_name: self.column_name.unwrap_or_else(|| definition.column.unwrap_or(name).to_owned()),
            column_type: self.column_type.or_else(|| definition.column_type.map(str::to_owned)),
            default_value: None,
            default_value_sql: self.default_value_sql,
            sentinel,
            unset_value: definition.unset_value,
            value_of_rows: None,
        };
        if let Some(value) = self.default_value {
            property.default_value = Some(property.convert_to_provider(entity, value)?);
        }
        Ok(property)
    }
}

/// `EntityTypeBuilder<T>`: configures one entity type.
#[derive(Debug)]
pub struct EntityTypeBuilder<'a, T> {
    model: &'a mut ModelBuilder,
    index: usize,
    _entity: PhantomData<fn() -> T>,
}

impl<'a, T> EntityTypeBuilder<'a, T> {
    pub(super) fn new(model: &'a mut ModelBuilder, index: usize) -> Self {
        Self { model, index, _entity: PhantomData }
    }

    pub(super) fn draft(&mut self) -> &mut EntityDraft {
        &mut self.model.entities[self.index]
    }
}

impl<T: Entity> EntityTypeBuilder<'_, T> {
    /// Whether `T` is the root of its hierarchy. If not, the model gets an error,
    /// whose text the function returns for the names of the type and the root.
    fn check_root(&mut self, message: impl FnOnce(&str, &str) -> String) -> bool {
        let types = &self.model.entities[self.index].types;
        if T::START.types == 0 {
            return true;
        }
        let message = message(types[T::START.types].name, types[0].name);
        self.model.fail(message);
        false
    }

    fn check_key_type(&mut self) -> bool {
        // CoreStrings.DerivedEntityTypeKey
        self.check_root(|derived, root| {
            format!(
                "A key cannot be configured on '{derived}' because it is a derived type. The key must be configured on \
                 the root type '{root}'. If you did not intend for '{root}' to be included in the model, ensure that it \
                 is not referenced by a 'DbSet' field on your context, referenced in a configuration call to \
                 'ModelBuilder' in 'on_model_creating', or referenced from a navigation on a type that is included in \
                 the model."
            )
        })
    }

    fn check_table_type(&mut self) -> bool {
        self.check_root(|derived, root| {
            format!(
                "The entity type '{derived}' cannot have a table of its own, because it is in the table of '{root}' \
                 (TPH). The mapping strategies TPT and TPC are not supported yet."
            )
        })
    }

    /// `HasKey(b => b.Id)`: sets the primary key. Return a tuple for a
    /// composite key: `|l| (l.order_id, l.line_number)`.
    pub fn has_key<S: MemberSelection<T>>(&mut self, key: impl FnOnce(T::Properties) -> S) -> &mut Self {
        if self.check_key_type() {
            self.draft().key = Some(key(T::properties()).indexes());
        }
        self
    }

    /// `HasNoKey()`: the entities can be queried, but not tracked or saved.
    /// For views and tables without a key.
    pub fn has_no_key(&mut self) -> &mut Self {
        if T::IS_OWNED {
            let message = format!(
                "The entity type '{}' cannot be keyless, because it is owned. Its key has the key of the owner.",
                self.draft().definition.name
            );
            self.model.fail(message);
        } else if self.check_key_type() {
            self.draft().key = Some(Vec::new());
        }
        self
    }

    /// `ToView(name)`: the entities are read from a view. They can't be saved,
    /// and `ensure_created_async` doesn't create the view.
    pub fn to_view(&mut self, name: impl Into<String>) -> &mut Self {
        if self.check_table_type() {
            self.draft().is_view = true;
            self.draft().table = Some(name.into());
        }
        self
    }

    /// `ToTable(name)`. Without it, the table has the name of the context's
    /// `DbSet` field, or that of the type if there is none.
    pub fn to_table(&mut self, name: impl Into<String>) -> &mut Self {
        if self.check_table_type() {
            self.draft().is_view = false;
            self.draft().table = Some(name.into());
        }
        self
    }

    /// `ToTable(name, schema)`
    pub fn to_table_with_schema(&mut self, name: impl Into<String>, schema: impl Into<String>) -> &mut Self {
        if T::START.types == 0 {
            self.draft().schema = Some(schema.into());
        }
        self.to_table(name)
    }

    /// `Property(b => b.Url)`: configures one property.
    pub fn property<P: PropertyValue>(
        &mut self,
        property: impl FnOnce(T::Properties) -> MemberExpression<T, P>,
    ) -> PropertyBuilder<'_, P> {
        PropertyBuilder::new(&mut self.draft().properties[property(T::properties()).index()])
    }

    /// `ComplexProperty(o => o.Address)`: configures a field with
    /// `#[complex_property]`; see [`ComplexType`](trait@crate::ComplexType).
    ///
    /// ```
    /// use rustnet_entity_framework_core::{ComplexType, Entity, ModelBuilder};
    ///
    /// #[derive(ComplexType)]
    /// struct Address { street: String, city: String }
    ///
    /// #[derive(Entity)]
    /// struct Order { id: i32, #[complex_property] address: Address }
    ///
    /// let mut model = ModelBuilder::new();
    /// model.entity_with::<Order>(|order| {
    ///     order.complex_property_with(|o| o.address, |address| {
    ///         address.property(|a| a.street).has_max_length(200);
    ///         address.property(|a| a.city).has_column_name("town");
    ///     });
    ///     // The same for a single property, and an index.
    ///     order.property(|o| o.address.city).has_max_length(50);
    ///     order.has_index(|o| o.address.city);
    /// });
    /// let model = model.finalize_model()?;
    /// let city = model.find_entity_type::<Order>().unwrap().find_property("address.city").unwrap();
    /// assert_eq!((city.column_name(), city.max_length()), ("town", Some(50)));
    /// # Ok::<(), rustnet_system::Exception>(())
    /// ```
    pub fn complex_property<F: ComplexPropertyExpression<T>>(
        &mut self,
        property: impl FnOnce(T::Properties) -> F,
    ) -> ComplexPropertyBuilder<'_, <F::Value as ComplexField>::Type> {
        let first = property(T::properties()).first_column();
        ComplexPropertyBuilder::new(&mut self.draft().properties, first)
    }

    /// `ComplexProperty(o => o.Address, address => ...)`
    pub fn complex_property_with<F: ComplexPropertyExpression<T>>(
        &mut self,
        property: impl FnOnce(T::Properties) -> F,
        configure: impl FnOnce(&mut ComplexPropertyBuilder<'_, <F::Value as ComplexField>::Type>),
    ) -> &mut Self {
        configure(&mut self.complex_property(property));
        self
    }

    /// `HasDiscriminator<P>(name)`: the column that says of which type of an
    /// [inheritance](trait@Entity#inheritance) hierarchy a row is. Without this,
    /// it is `discriminator`, and has the name of the type.
    ///
    /// ```
    /// use rustnet_entity_framework_core::{Entity, ModelBuilder};
    ///
    /// #[derive(Entity)]
    /// #[derived(RssBlog)]
    /// struct Blog { blog_id: i32, url: String }
    ///
    /// #[derive(Entity)]
    /// struct RssBlog { #[base] blog: Blog, rss_url: String }
    ///
    /// let mut model = ModelBuilder::new();
    /// model
    ///     .entity::<Blog>()
    ///     .has_discriminator::<String>("blog_type")
    ///     .has_value::<Blog>("blog_base")
    ///     .has_value::<RssBlog>("blog_rss")
    ///     .property()
    ///     .has_max_length(200);
    /// # let model = model.finalize_model()?;
    /// # let blog = model.find_entity_type::<Blog>().unwrap().discriminator_property().unwrap();
    /// # assert_eq!((blog.column_name(), blog.max_length()), ("blog_type", Some(200)));
    /// # Ok::<(), rustnet_system::Exception>(())
    /// ```
    ///
    /// `P` can also be a number or an enum with `#[derive(PropertyValue)]`; then
    /// every type that isn't abstract needs a value.
    pub fn has_discriminator<P: NonNullable>(&mut self, name: &'static str) -> DiscriminatorBuilder<'_, P> {
        DiscriminatorBuilder::with_column(self.model, self.index, name)
    }

    /// `HasDiscriminator(b => b.BlogType)`: like
    /// [`has_discriminator`](Self::has_discriminator), for a property of the root
    /// type. The context sets it when an entity is added, and it can't change
    /// afterwards.
    pub fn has_discriminator_property<P: NonNullable>(
        &mut self,
        property: impl FnOnce(T::Properties) -> MemberExpression<T, P>,
    ) -> DiscriminatorBuilder<'_, P> {
        let property = property(T::properties()).index();
        DiscriminatorBuilder::with_property(self.model, self.index, property)
    }

    /// `HasIndex(b => b.Url)`: configures an index. Return a tuple for an index
    /// of several columns: `|p| (p.blog_id, p.published)`. Every foreign key has
    /// one without this.
    ///
    /// ```
    /// use rustnet_entity_framework_core::{Entity, ModelBuilder};
    ///
    /// #[derive(Entity)]
    /// struct Blog {
    ///     blog_id: i32,
    ///     url: String,
    ///     rating: i32,
    /// }
    ///
    /// let mut model = ModelBuilder::new();
    /// model.entity_with::<Blog>(|blog| {
    ///     blog.has_index(|b| b.url).is_unique(true);
    ///     blog.has_index(|b| (b.rating, b.url)).is_descending([true, false]);
    /// });
    /// # assert_eq!(model.finalize_model()?.find_entity_type::<Blog>().unwrap().indexes().len(), 2);
    /// # Ok::<(), rustnet_system::Exception>(())
    /// ```
    ///
    /// Calling it again for the same columns goes on with the same index. The
    /// attribute `#[index(url, is_unique = true)]` on the struct does the same.
    pub fn has_index<S: MemberSelection<T>>(&mut self, columns: impl FnOnce(T::Properties) -> S) -> IndexBuilder<'_> {
        let columns = columns(T::properties()).indexes();
        IndexBuilder::new(&mut self.draft().indexes, columns, None)
    }

    /// `HasIndex(b => b.Url, name)`: configures an index with this name, so that
    /// there can be several for the same columns.
    pub fn has_index_with_name<S: MemberSelection<T>>(
        &mut self,
        columns: impl FnOnce(T::Properties) -> S,
        name: impl Into<String>,
    ) -> IndexBuilder<'_> {
        let columns = columns(T::properties()).indexes();
        IndexBuilder::new(&mut self.draft().indexes, columns, Some(name.into()))
    }

    /// `HasQueryFilter(p => !p.IsDeleted)`: a condition that is added to all
    /// queries for the entities. Usually it hides rows that are only marked as
    /// deleted, or those of other [tenants](Self::has_query_filter_for).
    ///
    /// ```
    /// use rustnet_entity_framework_core::{DbContext, DbSet, Entity, ModelBuilder};
    /// use rustnet_system::Result;
    ///
    /// #[derive(Entity)]
    /// struct Post { id: i32, title: String, is_deleted: bool }
    ///
    /// #[derive(DbContext)]
    /// struct BlogContext { context: DbContext, posts: DbSet<Post> }
    ///
    /// impl BlogContext {
    ///     fn on_model_creating(model: &mut ModelBuilder) -> Result<()> {
    ///         model.entity::<Post>().has_query_filter(|p| !p.is_deleted);
    ///         Ok(())
    ///     }
    /// }
    ///
    /// async fn example(db: &BlogContext) -> Result<()> {
    ///     let visible = db.posts.count_async().await?;
    ///     let all = db.posts.ignore_query_filters().count_async().await?;
    ///     assert!(visible <= all);
    ///     Ok(())
    /// }
    /// ```
    ///
    /// - It applies wherever a query reads the type: also in joins, `include`,
    ///   `find_async`, `from_sql`, `execute_update_async` and
    ///   `execute_delete_async`. Only [`ignore_query_filters`] leaves it out.
    ///   SQL that can't be a subquery, such as `INSERT ... RETURNING`, needs that.
    /// - It is about reading. An entity that the context tracks already can be
    ///   returned by `find_async` and be in navigations, and saving checks nothing: a new row can have
    ///   values that hide it.
    /// - The lambda is called for every query, so a value such as
    ///   `DateTime::utc_now()` in it is always the current one.
    /// - An `include` of an entity that is filtered out leaves the navigation
    ///   empty. In .NET, the entity that needs it disappears as well.
    /// - Only the root of a hierarchy can have filters, and an owned type can't.
    ///   They can't use navigations.
    ///
    /// Calling it again replaces the filter. For several of them, use
    /// [`has_named_query_filter`](Self::has_named_query_filter).
    ///
    /// [`ignore_query_filters`]: crate::Queryable::ignore_query_filters
    pub fn has_query_filter<N: Into<ExpressionNode>>(
        &mut self,
        filter: impl Fn(T::Properties) -> Expression<T, bool, N> + Send + Sync + 'static,
    ) -> &mut Self {
        self.add_query_filter(None, move |_| Ok(filter(T::properties()).into_node()))
    }

    /// `HasQueryFilter(o => o.TenantId == TenantId)`: like
    /// [`has_query_filter`](Self::has_query_filter), with a condition that uses
    /// the context that runs the query. In C#, that is `this`.
    ///
    /// ```
    /// use rustnet_entity_framework_core::{ContextProperty, DbContext, DbSet, Entity, ModelBuilder};
    /// use rustnet_system::Result;
    ///
    /// #[derive(Entity)]
    /// struct Order { id: i32, tenant_id: i32 }
    ///
    /// #[derive(DbContext)]
    /// struct ShopContext {
    ///     context: DbContext,
    ///     orders: DbSet<Order>,
    ///     tenant_id: ContextProperty<Option<i32>>,
    /// }
    ///
    /// impl ShopContext {
    ///     fn on_model_creating(model: &mut ModelBuilder) -> Result<()> {
    ///         // No rows until `db.tenant_id.set(Some(7))`.
    ///         model.entity::<Order>().has_query_filter_for(|db: &ShopContext, o| o.tenant_id.eq(db.tenant_id.get()));
    ///         Ok(())
    ///     }
    /// }
    /// ```
    ///
    /// The model is made once for all instances of the context, so
    /// `on_model_creating` itself has no context and no tenant.
    pub fn has_query_filter_for<C: IDbContext, N: Into<ExpressionNode>>(
        &mut self,
        filter: impl Fn(&C, T::Properties) -> Expression<T, bool, N> + Send + Sync + 'static,
    ) -> &mut Self {
        self.add_query_filter(None, for_context(filter))
    }

    /// `HasQueryFilter("SoftDelete", p => !p.IsDeleted)`: a
    /// [filter](Self::has_query_filter) with a name. A type can have several of
    /// them, and a query can ignore some with
    /// [`ignore_named_query_filters`](crate::Queryable::ignore_named_query_filters).
    ///
    /// Calling it again with the same name replaces the filter. A type can't have
    /// filters with and without names.
    pub fn has_named_query_filter<N: Into<ExpressionNode>>(
        &mut self,
        name: impl Into<String>,
        filter: impl Fn(T::Properties) -> Expression<T, bool, N> + Send + Sync + 'static,
    ) -> &mut Self {
        self.add_query_filter(Some(name.into()), move |_| Ok(filter(T::properties()).into_node()))
    }

    /// `HasQueryFilter("Tenant", o => o.TenantId == TenantId)`: a
    /// [filter that uses the context](Self::has_query_filter_for), with a
    /// [name](Self::has_named_query_filter).
    pub fn has_named_query_filter_for<C: IDbContext, N: Into<ExpressionNode>>(
        &mut self,
        name: impl Into<String>,
        filter: impl Fn(&C, T::Properties) -> Expression<T, bool, N> + Send + Sync + 'static,
    ) -> &mut Self {
        self.add_query_filter(Some(name.into()), for_context(filter))
    }

    fn add_query_filter(
        &mut self,
        name: Option<String>,
        predicate: impl Fn(&DbContext) -> Result<ExpressionNode> + Send + Sync + 'static,
    ) -> &mut Self {
        if T::IS_OWNED {
            // CoreStrings.BadFilterOwnedType
            let message = format!(
                "A query filter cannot be specified for owned entity type '{}'. A filter may only be applied to an \
                 entity type that is not owned. See https://aka.ms/efcore-docs-owned for more information and examples.",
                self.draft().definition.name
            );
            self.model.fail(message);
            return self;
        }
        // CoreStrings.BadFilterDerivedType
        let is_root = self.check_root(|derived, root| {
            format!(
                "A query filter cannot be specified for entity type '{derived}'. A filter may only be applied to the \
                 root entity type '{root}'."
            )
        });
        if is_root {
            let result = QueryFilter::new(name, predicate).set(&mut self.draft().query_filters);
            if let Err(message) = result {
                let message = format!("The entity type '{}': {message}", self.draft().definition.name);
                self.model.fail(message);
            }
        }
        self
    }

    /// `HasOne(p => p.Blog)`: configures the relationship of a
    /// [`Reference`]. Conventions and attributes are enough for most:
    /// a [`Reference<Blog>`](Reference) named `blog` uses the property
    /// `blog_id`, and the [`Collection`] of the other type is found by its type.
    ///
    /// ```
    /// use rustnet_entity_framework_core::metadata::DeleteBehavior;
    /// use rustnet_entity_framework_core::{Collection, Entity, ModelBuilder, Reference};
    ///
    /// #[derive(Entity)]
    /// struct Person {
    ///     id: i32,
    ///     written: Collection<Article>,
    ///     reviewed: Collection<Article>,
    /// }
    ///
    /// #[derive(Entity)]
    /// struct Article {
    ///     id: i32,
    ///     author_id: i32,
    ///     author: Reference<Person>,
    ///     reviewed_by: Option<i32>,
    ///     reviewer: Reference<Person>,
    /// }
    ///
    /// let mut model = ModelBuilder::new();
    /// model.entity_with::<Article>(|article| {
    ///     article.has_one(|a| a.author).with_many(|p| p.written);
    ///     article
    ///         .has_one(|a| a.reviewer)
    ///         .with_many(|p| p.reviewed)
    ///         .has_foreign_key(|a| a.reviewed_by)
    ///         .on_delete(DeleteBehavior::SetNull);
    /// });
    /// let model = model.finalize_model()?;
    /// assert_eq!(model.foreign_keys().len(), 2);
    /// # Ok::<(), rustnet_system::Exception>(())
    /// ```
    pub fn has_one<P: Entity>(
        &mut self,
        navigation: impl FnOnce(T::Properties) -> NavigationExpression<T, Reference<P>>,
    ) -> ReferenceNavigationBuilder<'_, T, P> {
        let navigation = navigation(T::properties()).index();
        ReferenceNavigationBuilder::new(self.model, (self.index, T::START.types), Some(navigation))
    }

    /// `HasOne<P>()`: a relationship to `P` without a navigation in this type.
    pub fn has_one_of<P: Entity>(&mut self) -> ReferenceNavigationBuilder<'_, T, P> {
        ReferenceNavigationBuilder::new(self.model, (self.index, T::START.types), None)
    }

    /// `HasMany(b => b.Posts)`: configures the relationship of a
    /// [`Collection`].
    pub fn has_many<D: Entity>(
        &mut self,
        navigation: impl FnOnce(T::Properties) -> NavigationExpression<T, Collection<D>>,
    ) -> CollectionNavigationBuilder<'_, T, D> {
        let navigation = navigation(T::properties()).index();
        CollectionNavigationBuilder::new(self.model, (self.index, T::START.types), Some(navigation))
    }

    /// `OwnsOne(o => o.ShippingAddress)`: configures the
    /// [owned type](trait@Entity#owned-types) of a [`Reference`]. It needs a table
    /// of its own: with `to_table`, or `#[table]` on the type.
    ///
    /// ```
    /// use rustnet_entity_framework_core::{Entity, ModelBuilder, Reference};
    ///
    /// #[derive(Entity)]
    /// #[owned]
    /// struct Address { street: String, city: String }
    ///
    /// #[derive(Entity)]
    /// struct Order { id: i32, shipping: Reference<Address>, billing: Reference<Address> }
    ///
    /// let mut model = ModelBuilder::new();
    /// model.entity_with::<Order>(|order| {
    ///     order.owns_one(|o| o.shipping).to_table("shipping_addresses");
    ///     order.owns_one_with(|o| o.billing, |address| {
    ///         address.to_table("billing_addresses");
    ///         address.property(|a| a.street).has_max_length(200);
    ///     });
    /// });
    /// # let model = model.finalize_model()?;
    /// # let tables: Vec<_> = model.entity_types().iter().map(|e| e.table_name()).collect();
    /// # assert_eq!(tables, ["Order", "shipping_addresses", "billing_addresses"]);
    /// # Ok::<(), rustnet_system::Exception>(())
    /// ```
    ///
    /// For columns in the table of the owner, use a
    /// [complex property](Self::complex_property).
    pub fn owns_one<D: OwnedEntity>(
        &mut self,
        navigation: impl FnOnce(T::Properties) -> NavigationExpression<T, Reference<D>>,
    ) -> OwnedNavigationBuilder<'_, T, D> {
        let navigation = navigation(T::properties()).index();
        OwnedNavigationBuilder::new(self.model, (self.index, navigation))
    }

    /// `OwnsOne(o => o.ShippingAddress, address => ...)`
    pub fn owns_one_with<D: OwnedEntity>(
        &mut self,
        navigation: impl FnOnce(T::Properties) -> NavigationExpression<T, Reference<D>>,
        configure: impl FnOnce(&mut OwnedNavigationBuilder<'_, T, D>),
    ) -> &mut Self {
        configure(&mut self.owns_one(navigation));
        self
    }

    /// `OwnsMany(o => o.Lines)`: configures the
    /// [owned type](trait@Entity#owned-types) of a [`Collection`]. Without
    /// `to_table`, its table has the name of the owner's table and that of the
    /// navigation: `orders_lines`.
    ///
    /// ```
    /// use rustnet_entity_framework_core::{Collection, Entity, ModelBuilder};
    ///
    /// #[derive(Entity)]
    /// #[owned]
    /// struct OrderLine { product: String, quantity: i32 }
    ///
    /// #[derive(Entity)]
    /// struct Order { id: i32, lines: Collection<OrderLine> }
    ///
    /// let mut model = ModelBuilder::new();
    /// model.entity::<Order>().owns_many_with(|o| o.lines, |line| {
    ///     line.to_table("order_lines");
    ///     line.with_owner().has_foreign_key_names(["order"]);
    ///     line.property(|l| l.product).has_max_length(100);
    /// });
    /// let model = model.finalize_model()?;
    /// let key = model.entity_types()[1].key_properties().map(|p| p.name().to_owned());
    /// assert_eq!(key.collect::<Vec<_>>(), ["order", "id"]);
    /// # Ok::<(), rustnet_system::Exception>(())
    /// ```
    pub fn owns_many<D: OwnedEntity>(
        &mut self,
        navigation: impl FnOnce(T::Properties) -> NavigationExpression<T, Collection<D>>,
    ) -> OwnedNavigationBuilder<'_, T, D> {
        let navigation = navigation(T::properties()).index();
        OwnedNavigationBuilder::new(self.model, (self.index, navigation))
    }

    /// `OwnsMany(o => o.Lines, line => ...)`
    pub fn owns_many_with<D: OwnedEntity>(
        &mut self,
        navigation: impl FnOnce(T::Properties) -> NavigationExpression<T, Collection<D>>,
        configure: impl FnOnce(&mut OwnedNavigationBuilder<'_, T, D>),
    ) -> &mut Self {
        configure(&mut self.owns_many(navigation));
        self
    }
}

/// The predicate of a filter that uses the context.
fn for_context<C: IDbContext, T: Entity, N: Into<ExpressionNode>>(
    filter: impl Fn(&C, T::Properties) -> Expression<T, bool, N> + Send + Sync + 'static,
) -> impl Fn(&DbContext) -> Result<ExpressionNode> + Send + Sync + 'static {
    move |context| Ok(filter(&C::from_context(context.clone())?, T::properties()).into_node())
}

/// `ComplexPropertyBuilder<C>`: configures the properties of a complex type, for
/// one of the fields that have it. See
/// [`complex_property`](EntityTypeBuilder::complex_property).
#[derive(Debug)]
pub struct ComplexPropertyBuilder<'a, C> {
    drafts: &'a mut [PropertyDraft],
    _type: PhantomData<fn() -> C>,
}

impl<'a, C: ComplexType> ComplexPropertyBuilder<'a, C> {
    fn new(drafts: &'a mut [PropertyDraft], first: usize) -> Self {
        Self { drafts: &mut drafts[first..first + C::COUNT], _type: PhantomData }
    }

    /// `Property(a => a.City)`: configures one property.
    pub fn property<P: PropertyValue>(
        &mut self,
        property: impl FnOnce(C::Expressions<C>) -> MemberExpression<C, P>,
    ) -> PropertyBuilder<'_, P> {
        PropertyBuilder::new(&mut self.drafts[property(C::expressions(&mut 0)).index()])
    }

    /// `ComplexProperty(a => a.Country)`: configures a complex property in this
    /// one.
    pub fn complex_property<F: ComplexPropertyExpression<C>>(
        &mut self,
        property: impl FnOnce(C::Expressions<C>) -> F,
    ) -> ComplexPropertyBuilder<'_, <F::Value as ComplexField>::Type> {
        let first = property(C::expressions(&mut 0)).first_column();
        ComplexPropertyBuilder::new(self.drafts, first)
    }
}

/// `PropertyBuilder<T>`: configures one property.
#[derive(Debug)]
pub struct PropertyBuilder<'a, P> {
    draft: &'a mut PropertyDraft,
    _property: PhantomData<fn() -> P>,
}

impl<'a, P: PropertyValue> PropertyBuilder<'a, P> {
    pub(super) fn new(draft: &'a mut PropertyDraft) -> Self {
        Self { draft, _property: PhantomData }
    }

    /// `IsRequired(required)`: whether the column rejects null. `Option`
    /// properties accept it by default, others never do.
    pub fn is_required(&mut self, required: bool) -> &mut Self {
        self.draft.is_required = Some(required);
        self
    }

    /// `HasMaxLength(length)`: the length of the column. It is a hint for the
    /// database; rustnet doesn't check it, like .NET.
    pub fn has_max_length(&mut self, length: usize) -> &mut Self {
        self.draft.max_length = Some(length);
        self
    }

    /// `HasPrecision(precision)`: how many digits a `Decimal` has, or how many
    /// digits the seconds of a time have after the point. The database rounds
    /// to it; the entity keeps its value.
    pub fn has_precision(&mut self, precision: u32) -> &mut Self {
        self.draft.precision = Some(precision);
        self.draft.scale = None;
        self
    }

    /// `HasPrecision(precision, scale)`: how many digits a `Decimal` has, and
    /// how many of them come after the point. `(18, 2)` is common for money.
    pub fn has_precision_and_scale(&mut self, precision: u32, scale: u32) -> &mut Self {
        self.has_precision(precision);
        self.draft.scale = Some(scale);
        self
    }

    /// `HasColumnName(name)`
    pub fn has_column_name(&mut self, name: impl Into<String>) -> &mut Self {
        self.draft.column_name = Some(name.into());
        self
    }

    /// `HasColumnType(name)`, for example `varchar(200)`
    pub fn has_column_type(&mut self, name: impl Into<String>) -> &mut Self {
        self.draft.column_type = Some(name.into());
        self
    }

    /// `HasDefaultValue(value)`: the value that the database gives to the column
    /// of a new row if the entity has none: if the property is still `None`, or
    /// for other types their default, such as `0`. After it is saved, the entity
    /// has the value.
    ///
    /// ```
    /// # use rustnet_entity_framework_core::{Entity, ModelBuilder};
    /// # #[derive(Entity)]
    /// # struct Blog { blog_id: i32, rating: i32, is_public: bool }
    /// # let mut model = ModelBuilder::new();
    /// model.entity_with::<Blog>(|blog| {
    ///     blog.property(|b| b.rating).has_default_value(3); // instead of 0
    ///     blog.property(|b| b.is_public).has_default_value(true); // see below
    /// });
    /// ```
    ///
    /// So nobody can save the default of the type: a `rating` of 0 becomes 3.
    /// Use an `Option`, or [`has_sentinel`](Self::has_sentinel), if it has a
    /// meaning. For a `bool` whose default is `true` there is no such problem:
    /// `false` is saved.
    pub fn has_default_value(&mut self, value: impl IntoPropertyValue<P>) -> &mut Self {
        self.draft.default_value = Some(value.into_property_value());
        self.draft.default_value_sql = None;
        self
    }

    /// `HasDefaultValueSql(sql)`: like
    /// [`has_default_value`](Self::has_default_value) with an expression that
    /// the database calculates for every row, for example `CURRENT_TIMESTAMP`.
    ///
    /// The text is part of the SQL, so it must never contain input of users. The
    /// in-memory database ignores it.
    pub fn has_default_value_sql(&mut self, sql: impl Into<String>) -> &mut Self {
        self.draft.default_value_sql = Some(sql.into());
        self.draft.default_value = None;
        self
    }

    /// `HasSentinel(value)`: the value that means that the property isn't set,
    /// so that the database generates one, instead of the default of the type.
    pub fn has_sentinel(&mut self, value: impl IntoPropertyValue<P>) -> &mut Self {
        self.draft.sentinel = Some(value.into_property_value());
        self
    }

    /// `IsConcurrencyToken(token)`: whether saving a changed or deleted
    /// entity fails when someone else changed this column since it was read.
    pub fn is_concurrency_token(&mut self, token: bool) -> &mut Self {
        self.draft.is_concurrency_token = Some(token);
        self
    }

    /// `ValueGeneratedNever()`: the entity always has the value, also when it
    /// is an integer or `Guid` key.
    pub fn value_generated_never(&mut self) -> &mut Self {
        self.value_generated(ValueGenerated::Never)
    }

    /// `ValueGeneratedOnAdd()`
    pub fn value_generated_on_add(&mut self) -> &mut Self {
        self.value_generated(ValueGenerated::OnAdd)
    }

    /// `ValueGeneratedOnUpdate()`
    pub fn value_generated_on_update(&mut self) -> &mut Self {
        self.value_generated(ValueGenerated::OnUpdate)
    }

    /// `ValueGeneratedOnAddOrUpdate()`
    pub fn value_generated_on_add_or_update(&mut self) -> &mut Self {
        self.value_generated(ValueGenerated::OnAddOrUpdate)
    }

    fn value_generated(&mut self, value: ValueGenerated) -> &mut Self {
        self.draft.value_generated = Some(value);
        self
    }
}

/// Another type for the stored values.
impl<P: Nullability> PropertyBuilder<'_, P> {
    /// `HasConversion<S>()`: stores the values as another type, in the way that
    /// is usual for the two types; [`ConvertTo`] lists them.
    ///
    /// ```
    /// use rustnet_entity_framework_core::{Entity, ModelBuilder, PropertyValue};
    ///
    /// #[derive(PropertyValue)]
    /// enum Status { Draft, Published }
    ///
    /// #[derive(Entity)]
    /// struct Post { id: i32, status: Status }
    ///
    /// let mut model = ModelBuilder::new();
    /// // The column has the texts `Draft` and `Published`, not 0 and 1.
    /// model.entity::<Post>().property(|p| p.status).has_conversion::<String>();
    /// # model.finalize_model()?;
    /// # Ok::<(), rustnet_system::Exception>(())
    /// ```
    ///
    /// The database compares and sorts what is stored: `lt`, `gt`, `order_by`
    /// and `max_async` use the order of the texts then, as in .NET. Calculating
    /// with the property in a query, or calling methods such as `contains`,
    /// isn't possible. SQL of your own works with the stored values. No row
    /// equals a value that can't be stored, such as 1000 as an `u8`; `lt` and
    /// `gt` with it are errors.
    ///
    /// A foreign key is stored like the key that it refers to, without a call
    /// of its own.
    pub fn has_conversion<S: NonNullable>(&mut self) -> &mut Self
    where
        P::NonNull: ConvertTo<S>,
    {
        self.has_converter(<P::NonNull as ConvertTo<S>>::converter())
    }

    /// `HasConversion(v => ..., v => ...)`: stores the values as another type,
    /// with a function for each direction. For an `Option`, they get the value
    /// in it, and null stays null.
    ///
    /// ```
    /// # use rustnet_entity_framework_core::{Entity, ModelBuilder};
    /// use rustnet_system::Exception;
    ///
    /// # #[derive(Entity)]
    /// # struct Person { id: i32, nickname: Option<String>, height: f64 }
    /// # let mut model = ModelBuilder::new();
    /// model.entity_with::<Person>(|person| {
    ///     person.property(|p| p.nickname).has_conversion_with(
    ///         |name| name.to_lowercase().into_bytes(),
    ///         |bytes| String::from_utf8(bytes).map_err(|e| Exception::format(e.to_string())),
    ///     );
    ///     // Millimeters
    ///     person.property(|p| p.height).has_conversion_with(|h| (h * 1000.0) as i32, |mm| Ok(f64::from(mm) / 1000.0));
    /// });
    /// # model.finalize_model()?;
    /// # Ok::<(), rustnet_system::Exception>(())
    /// ```
    ///
    /// The context compares the values of the property to find changes, not
    /// the stored ones. For the same conversion in several properties, make a
    /// [`ValueConverter`]: a query can only compare two properties with each
    /// other if they have the same one.
    pub fn has_conversion_with<S: NonNullable>(
        &mut self,
        convert_to_provider: impl Fn(&P::NonNull) -> S + Send + Sync + 'static,
        convert_from_provider: impl Fn(S) -> Result<P::NonNull> + Send + Sync + 'static,
    ) -> &mut Self {
        self.has_converter(ValueConverter::new(convert_to_provider, convert_from_provider))
    }

    /// `HasConversion(converter)`
    pub fn has_converter<S: NonNullable>(&mut self, converter: impl Into<ValueConverter<P::NonNull, S>>) -> &mut Self {
        self.draft.converter = Some(converter.into().as_any().clone());
        self
    }
}

/// `PropertiesConfigurationBuilder<P>`: configures all properties of a type;
/// see [`ModelBuilder::properties`].
#[derive(Debug)]
pub struct PropertiesConfigurationBuilder<'a, P> {
    draft: &'a mut PropertyDraft,
    _property: PhantomData<fn() -> P>,
}

impl<P: NonNullable> PropertiesConfigurationBuilder<'_, P> {
    /// `HaveConversion<S>()`; see
    /// [`has_conversion`](PropertyBuilder::has_conversion).
    pub fn have_conversion<S: NonNullable>(&mut self) -> &mut Self
    where
        P: ConvertTo<S>,
    {
        self.have_converter(P::converter())
    }

    /// `HaveConversion` with a function for each direction; see
    /// [`has_conversion_with`](PropertyBuilder::has_conversion_with).
    pub fn have_conversion_with<S: NonNullable>(
        &mut self,
        convert_to_provider: impl Fn(&P) -> S + Send + Sync + 'static,
        convert_from_provider: impl Fn(S) -> Result<P> + Send + Sync + 'static,
    ) -> &mut Self {
        self.have_converter(ValueConverter::new(convert_to_provider, convert_from_provider))
    }

    /// `HaveConversion<TConverter>()`
    pub fn have_converter<S: NonNullable>(&mut self, converter: impl Into<ValueConverter<P, S>>) -> &mut Self {
        self.draft.converter = Some(converter.into().as_any().clone());
        self
    }

    /// `HaveMaxLength(length)`
    pub fn have_max_length(&mut self, length: usize) -> &mut Self {
        self.draft.max_length = Some(length);
        self
    }

    /// `HavePrecision(precision)`
    pub fn have_precision(&mut self, precision: u32) -> &mut Self {
        self.draft.precision = Some(precision);
        self.draft.scale = None;
        self
    }

    /// `HavePrecision(precision, scale)`
    pub fn have_precision_and_scale(&mut self, precision: u32, scale: u32) -> &mut Self {
        self.have_precision(precision);
        self.draft.scale = Some(scale);
        self
    }

    /// `HaveColumnType(name)`
    pub fn have_column_type(&mut self, name: impl Into<String>) -> &mut Self {
        self.draft.column_type = Some(name.into());
        self
    }
}
