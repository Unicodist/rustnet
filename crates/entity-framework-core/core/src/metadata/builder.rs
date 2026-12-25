//! `ModelBuilder`: the fluent API used in `on_model_creating`.

use std::any::TypeId;
use std::marker::PhantomData;
use std::sync::Arc;

use rustnet_system::{Exception, Result};

use crate::entity::{Entity, MemberSelection, Tracked};
use crate::metadata::relationships::{self, Relationship, RelationshipDraft};
use crate::metadata::{
    CollectionNavigationBuilder, DeleteBehavior, EntityDefinition, EntityType, ForeignKey, Model, Navigation, Property,
    PropertyDefinition, ReferenceNavigationBuilder, ValueGenerated,
};
use crate::navigation::{AnyTracked, Collection, NavigationExpression, Reference};
use crate::query::MemberExpression;
use crate::value::{DbType, DbValue, PropertyValue};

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
    entities: Vec<EntityDraft>,
    pub(super) relationships: Vec<RelationshipDraft>,
}

#[derive(Debug)]
pub(super) struct EntityDraft {
    pub(super) type_id: TypeId,
    create: fn(&[DbValue]) -> Result<AnyTracked>,
    full_name: &'static str,
    pub(super) definition: EntityDefinition,
    /// The name of the context's `DbSet`.
    set_name: Option<&'static str>,
    table: Option<String>,
    schema: Option<String>,
    is_view: bool,
    /// Empty for no key.
    key: Option<Vec<usize>>,
    properties: Vec<PropertyDraft>,
}

#[derive(Debug, Default, Clone)]
struct PropertyDraft {
    is_required: Option<bool>,
    max_length: Option<usize>,
    precision: Option<u32>,
    scale: Option<u32>,
    column_name: Option<String>,
    column_type: Option<String>,
    value_generated: Option<ValueGenerated>,
    is_concurrency_token: Option<bool>,
}

impl ModelBuilder {
    /// `new ModelBuilder()`
    pub fn new() -> Self {
        Self::default()
    }

    /// `Entity<T>()`: adds `T` to the model if it isn't part of it yet, and
    /// returns its configuration.
    pub fn entity<T: Entity>(&mut self) -> EntityTypeBuilder<'_, T> {
        let index = self.entity_index::<T>();
        EntityTypeBuilder { model: self, index, _entity: PhantomData }
    }

    /// `Entity<T>(entity => ...)`
    pub fn entity_with<T: Entity>(&mut self, configure: impl FnOnce(&mut EntityTypeBuilder<'_, T>)) -> &mut Self {
        configure(&mut self.entity::<T>());
        self
    }

    /// Adds the type of a `DbSet`, which gives the table its name.
    pub(crate) fn add_set<T: Entity>(&mut self, set_name: &'static str) {
        let index = self.entity_index::<T>();
        self.entities[index].set_name.get_or_insert(set_name);
    }

    /// The position of the type, which is added with the types that its
    /// navigations refer to.
    pub(super) fn entity_index<T: Entity>(&mut self) -> usize {
        let type_id = TypeId::of::<T>();
        if let Some(index) = self.entities.iter().position(|e| e.type_id == type_id) {
            return index;
        }
        let definition = T::definition();
        let targets: Vec<_> = definition.navigations.iter().map(|n| n.add_target).collect();
        self.entities.push(EntityDraft {
            type_id,
            create: |values| Ok(AnyTracked(Tracked::new(T::from_values(values)?).as_cell())),
            full_name: std::any::type_name::<T>(),
            set_name: None,
            table: None,
            schema: None,
            is_view: false,
            key: None,
            properties: vec![PropertyDraft::default(); definition.properties.len()],
            definition,
        });
        let index = self.entities.len() - 1;
        targets.into_iter().for_each(|add| add(self));
        index
    }

    /// `FinalizeModel()`: applies the conventions, checks the configuration
    /// and returns the model.
    pub fn finalize_model(mut self) -> Result<Model> {
        let keys = self.entities.iter().map(EntityDraft::find_key).collect::<Result<Vec<_>>>()?;
        let relationships = relationships::discover(&self.entities, &keys, self.relationships)?;
        let mut is_foreign_key: Vec<_> =
            self.entities.iter().map(|e| vec![false; e.definition.properties.len()]).collect();
        for relationship in &relationships {
            let entity = relationship.dependent.entity();
            for property in &relationship.properties {
                is_foreign_key[entity][*property] = true;
            }
            configure_nullability(&mut self.entities[entity], &keys[entity], relationship)?;
        }
        let mut entity_types = Vec::with_capacity(self.entities.len());
        let drafts = self.entities.into_iter().zip(keys).zip(is_foreign_key);
        let mut navigations = Vec::with_capacity(drafts.len());
        for (index, ((draft, key), is_foreign_key)) in drafts.enumerate() {
            navigations.push(draft.definition.navigations.clone());
            entity_types.push(draft.finish(index, key, &is_foreign_key)?);
        }
        let foreign_keys = relationships.into_iter().enumerate().map(|(index, relationship)| {
            let dependent = &mut entity_types[relationship.dependent.entity()];
            let is_required = !relationship.properties.iter().any(|p| dependent.properties[*p].is_nullable);
            let default_behavior = if is_required { DeleteBehavior::Cascade } else { DeleteBehavior::ClientSetNull };
            let position = dependent.foreign_keys.len();
            let principal = relationship.principal.entity();
            let foreign_key = Arc::new(ForeignKey {
                index,
                position,
                dependent: relationship.dependent.entity(),
                principal,
                properties: relationship.properties,
                principal_properties: entity_types[principal].key.clone(),
                is_unique: relationship.is_unique,
                is_required,
                delete_behavior: relationship.delete_behavior.unwrap_or(default_behavior),
                dependent_navigation: relationship.dependent.navigation(),
                principal_navigation: relationship.principal.navigation(),
                constraint_name: relationship.constraint_name,
            });
            entity_types[foreign_key.dependent].foreign_keys.push(foreign_key.clone());
            entity_types[principal].referencing_foreign_keys.push(foreign_key.clone());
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
        Ok(Model::new(entity_types, foreign_keys))
    }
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
            entity.definition.name
        )));
    }
    let nullable: Vec<_> = relationship.properties.iter().filter(can_be_null).copied().collect();
    for property in nullable {
        entity.properties[property].is_required = Some(is_required);
    }
    Ok(())
}

impl EntityDraft {
    fn finish(self, index: usize, key: Vec<usize>, is_foreign_key: &[bool]) -> Result<EntityType> {
        let name = self.definition.name;
        let mut properties = Vec::with_capacity(self.properties.len());
        for (index, (definition, draft)) in self.definition.properties.iter().zip(self.properties).enumerate() {
            properties.push(draft.finish(name, index, definition, &key, is_foreign_key[index])?);
        }
        Ok(EntityType {
            name,
            full_name: self.full_name,
            type_id: self.type_id,
            create: self.create,
            index,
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
            properties,
            key,
            foreign_keys: Vec::new(),
            referencing_foreign_keys: Vec::new(),
            principal_count: 0,
            navigations: Vec::new(),
        })
    }

    fn find_key(&self) -> Result<Vec<usize>> {
        let properties = &self.definition.properties;
        if let Some(key) = &self.key {
            if let Some((i, _)) = key.iter().enumerate().find(|(i, p)| key[..*i].contains(p)) {
                let names: Vec<_> = key.iter().map(|p| format!("'{}'", properties[*p].name)).collect();
                return Err(Exception::invalid_operation(format!(
                    "The properties {{{}}} cannot be used for a key, because they contain a duplicate: '{}'.",
                    names.join(", "),
                    properties[key[i]].name
                )));
            }
            return Ok(key.clone());
        }
        if self.definition.is_keyless {
            return Ok(Vec::new());
        }
        let attributes: Vec<_> = (0..properties.len()).filter(|i| properties[*i].is_key).collect();
        if !attributes.is_empty() {
            return Ok(attributes);
        }
        // KeyDiscoveryConvention: `id`, or else the name of the type and `id`.
        // Case and underscores don't matter, as `Blog.BlogId` is `blog_id`.
        let normalize = |name: &str| name.replace('_', "").to_lowercase();
        let type_id_name = normalize(self.definition.name) + "id";
        let find = |wanted: &str| properties.iter().position(|p| normalize(p.name) == wanted);
        find("id").or_else(|| find(&type_id_name)).map(|i| vec![i]).ok_or_else(|| {
            Exception::invalid_operation(format!(
                "The entity type '{}' requires a primary key to be defined. Name a property 'id' or add '#[key]' to \
                 it, or call 'has_key' in 'on_model_creating'. If you intended to use a keyless entity type, add \
                 '#[keyless]' or call 'has_no_key'. For more information on keyless entity types, see \
                 https://go.microsoft.com/fwlink/?linkid=2141943.",
                self.definition.name
            ))
        })
    }
}

impl PropertyDraft {
    fn finish(
        self,
        entity: &str,
        index: usize,
        definition: &PropertyDefinition,
        key: &[usize],
        is_foreign_key: bool,
    ) -> Result<Property> {
        let is_key = key.contains(&index);
        let name = definition.name;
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
            && !is_foreign_key
            && key.len() == 1
            && (definition.db_type == DbType::Guid
                || (definition.db_type.is_integer() && definition.db_type != DbType::Byte));
        let default_generation = if generated_by_convention { ValueGenerated::OnAdd } else { ValueGenerated::Never };
        let is_required = self.is_required.unwrap_or(definition.is_required);
        Ok(Property {
            name,
            index,
            db_type: definition.db_type,
            type_is_nullable: definition.type_is_nullable,
            is_nullable: definition.type_is_nullable && !is_required && !is_key,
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
        })
    }
}

/// `EntityTypeBuilder<T>`: configures one entity type.
#[derive(Debug)]
pub struct EntityTypeBuilder<'a, T> {
    model: &'a mut ModelBuilder,
    index: usize,
    _entity: PhantomData<fn() -> T>,
}

impl<T: Entity> EntityTypeBuilder<'_, T> {
    fn draft(&mut self) -> &mut EntityDraft {
        &mut self.model.entities[self.index]
    }

    /// `HasKey(b => b.Id)`: sets the primary key. Return a tuple for a
    /// composite key: `|l| (l.order_id, l.line_number)`.
    pub fn has_key<S: MemberSelection<T>>(&mut self, key: impl FnOnce(T::Properties) -> S) -> &mut Self {
        self.draft().key = Some(key(T::properties()).indexes());
        self
    }

    /// `HasNoKey()`: the entities can be queried, but not tracked or saved.
    /// For views and tables without a key.
    pub fn has_no_key(&mut self) -> &mut Self {
        self.draft().key = Some(Vec::new());
        self
    }

    /// `ToView(name)`: the entities are read from a view. They can't be saved,
    /// and `ensure_created_async` doesn't create the view.
    pub fn to_view(&mut self, name: impl Into<String>) -> &mut Self {
        self.draft().is_view = true;
        self.draft().table = Some(name.into());
        self
    }

    /// `ToTable(name)`. Without it, the table has the name of the context's
    /// `DbSet` field, or that of the type if there is none.
    pub fn to_table(&mut self, name: impl Into<String>) -> &mut Self {
        self.draft().is_view = false;
        self.draft().table = Some(name.into());
        self
    }

    /// `ToTable(name, schema)`
    pub fn to_table_with_schema(&mut self, name: impl Into<String>, schema: impl Into<String>) -> &mut Self {
        self.draft().schema = Some(schema.into());
        self.to_table(name)
    }

    /// `Property(b => b.Url)`: configures one property.
    pub fn property<P: PropertyValue>(
        &mut self,
        property: impl FnOnce(T::Properties) -> MemberExpression<T, P>,
    ) -> PropertyBuilder<'_, P> {
        let draft = &mut self.draft().properties[property(T::properties()).index()];
        PropertyBuilder { draft, _property: PhantomData }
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
        ReferenceNavigationBuilder::new(self.model, self.index, Some(navigation))
    }

    /// `HasOne<P>()`: a relationship to `P` without a navigation in this type.
    pub fn has_one_of<P: Entity>(&mut self) -> ReferenceNavigationBuilder<'_, T, P> {
        ReferenceNavigationBuilder::new(self.model, self.index, None)
    }

    /// `HasMany(b => b.Posts)`: configures the relationship of a
    /// [`Collection`].
    pub fn has_many<D: Entity>(
        &mut self,
        navigation: impl FnOnce(T::Properties) -> NavigationExpression<T, Collection<D>>,
    ) -> CollectionNavigationBuilder<'_, T, D> {
        let navigation = navigation(T::properties()).index();
        CollectionNavigationBuilder::new(self.model, self.index, Some(navigation))
    }
}

/// `PropertyBuilder<T>`: configures one property.
#[derive(Debug)]
pub struct PropertyBuilder<'a, P> {
    draft: &'a mut PropertyDraft,
    _property: PhantomData<fn() -> P>,
}

impl<P: PropertyValue> PropertyBuilder<'_, P> {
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
