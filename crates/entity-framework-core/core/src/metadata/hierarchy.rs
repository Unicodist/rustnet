//! Table-per-hierarchy mapping: the types of a hierarchy, and the discriminator
//! that tells which one a row is. Follows `DiscriminatorConvention`,
//! `DiscriminatorLengthConvention`, `SharedTableConvention` and
//! `ModelValidator`.

use std::any::TypeId;
use std::borrow::Cow;
use std::fmt;
use std::marker::PhantomData;
use std::ops::Range;
use std::sync::Arc;

use rustnet_system::{Exception, Result};

use super::builder::{EntityDraft, PropertyBuilder};
use super::definition::TypeDefinition;
use super::{EntityDefinition, EntityType, ModelBuilder, PropertyDefinition};
use crate::entity::Entity;
use crate::navigation::AnyTracked;
use crate::property_set::PropertySet;
use crate::query::{BinaryOperator, ExpressionNode, NodeRef, NonNullable};
use crate::value::{DbType, DbValue, IntoPropertyValue};

/// The types of a finished hierarchy: the root, and each type followed by those
/// that derive from it. They all have the same list of properties.
#[derive(Debug)]
pub(crate) struct Hierarchy {
    /// `EntityType::full_name` of the first type.
    pub(crate) root_name: Cow<'static, str>,
    /// The property that says of which type a row is.
    pub(crate) discriminator: usize,
    /// Whether an entity has the discriminator in a field.
    pub(crate) is_mapped: bool,
    /// Whether no row has another value than those of the types.
    is_complete: bool,
    pub(crate) types: Vec<HierarchyType>,
}

pub(crate) struct HierarchyType {
    pub(crate) name: &'static str,
    pub(crate) type_id: TypeId,
    /// The position in the model.
    pub(crate) position: usize,
    /// The type after the last one that derives from this one.
    end: usize,
    /// `GetDiscriminatorValue()`. An abstract type has none.
    pub(crate) value: Option<DbValue>,
    pub(crate) members: PropertySet,
    pub(crate) create: fn(&[DbValue]) -> Result<AnyTracked>,
}

impl fmt::Debug for HierarchyType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HierarchyType").field("name", &self.name).field("value", &self.value).finish_non_exhaustive()
    }
}

impl Hierarchy {
    /// The type of a row, by the value of its discriminator.
    pub(crate) fn find(&self, ordinal: usize, value: &DbValue) -> Option<usize> {
        self.derived_inclusive(ordinal).find(|o| self.types[*o].value.as_ref() == Some(value))
    }

    /// `UnableToDiscriminate`
    pub(crate) fn unknown_type(&self, ordinal: usize, value: &DbValue) -> Exception {
        // CoreStrings.UnableToDiscriminate
        Exception::invalid_operation(format!(
            "Unable to materialize entity instance of type '{}'. No discriminators matched the discriminator value \
             '{value}'.",
            self.types[ordinal].name
        ))
    }

    /// Whether the table can have rows that are neither of the type nor of one
    /// that derives from it.
    pub(crate) fn has_other_rows(&self, ordinal: usize) -> bool {
        ordinal > 0 || !self.is_complete
    }

    /// The condition that a row is of a type, or of one that derives from it, if
    /// `column` has the discriminator.
    pub(crate) fn is_type(&self, ordinal: usize, column: usize, db_type: DbType) -> ExpressionNode {
        let mut values = self.values_of(ordinal);
        let column = ExpressionNode::Property(column);
        match values.len() {
            1 => {
                let value = ExpressionNode::Constant(values.remove(0), db_type);
                ExpressionNode::binary(BinaryOperator::Equal, column, value)
            }
            _ => ExpressionNode::In(NodeRef::new(column), values.into()),
        }
    }

    /// The discriminators of a type and of all that derive from it.
    fn values_of(&self, ordinal: usize) -> Vec<DbValue> {
        self.types[self.derived_inclusive(ordinal)].iter().filter_map(|t| t.value.clone()).collect()
    }

    /// `GetDerivedTypesInclusive()`
    pub(crate) fn derived_inclusive(&self, ordinal: usize) -> Range<usize> {
        ordinal..self.types[ordinal].end
    }
}

/// A type of a hierarchy while the model is built. Most entity types are alone
/// in theirs.
#[derive(Debug)]
pub(super) struct TypeDraft {
    pub(super) type_id: TypeId,
    pub(super) name: &'static str,
    pub(super) full_name: Cow<'static, str>,
    pub(super) create: fn(&[DbValue]) -> Result<AnyTracked>,
    pub(super) is_abstract: bool,
    pub(super) base: Option<usize>,
    /// The type after the last one that derives from this one.
    pub(super) end: usize,
    /// What the type declares itself.
    pub(super) properties: Range<usize>,
    pub(super) navigations: Range<usize>,
}

/// What `on_model_creating` says about the discriminator.
#[derive(Debug)]
pub(super) struct DiscriminatorDraft {
    /// The property, which is the last one if no field has the value.
    property: usize,
    is_configured: bool,
    values: Vec<(usize, DbValue)>,
    is_complete: bool,
}

/// Puts the definitions of all types of a hierarchy into one, in the order of
/// the indexes that `#[derive(Entity)]` uses.
pub(super) fn merge<T: Entity>() -> (EntityDefinition, Vec<TypeDraft>, Option<DiscriminatorDraft>) {
    fn add(definition: TypeDefinition, base: Option<usize>, merged: &mut EntityDefinition, types: &mut Vec<TypeDraft>) {
        let TypeDefinition { type_id, full_name, create, definition } = definition;
        let definition = definition();
        let ordinal = types.len();
        let (first_property, first_navigation) = (merged.properties.len(), merged.navigations.len());
        if ordinal == 0 {
            (merged.table, merged.schema) = (definition.table, definition.schema);
            merged.is_keyless = definition.is_keyless;
        }
        merged.properties.extend(definition.properties.into_iter().map(|mut property| {
            property.null_markers.iter_mut().for_each(|marker| *marker += first_property);
            property
        }));
        merged.navigations.extend(definition.navigations);
        merged.indexes.extend(definition.indexes);
        types.push(TypeDraft {
            type_id,
            name: definition.name,
            full_name,
            create,
            is_abstract: definition.is_abstract,
            base,
            end: 0,
            properties: first_property..merged.properties.len(),
            navigations: first_navigation..merged.navigations.len(),
        });
        for derived in definition.derived {
            add(derived, Some(ordinal), merged, types);
        }
        types[ordinal].end = types.len();
    }

    let root = TypeDefinition::new::<T>();
    let mut merged = EntityDefinition::new("", Vec::new());
    let mut types = Vec::new();
    add(root, None, &mut merged, &mut types);
    merged.name = types[0].name;
    let discriminator = (types.len() > 1).then(|| {
        merged.properties.push(PropertyDefinition::new::<String>(DISCRIMINATOR));
        DiscriminatorDraft {
            property: merged.properties.len() - 1,
            is_configured: false,
            values: Vec::new(),
            is_complete: true,
        }
    });
    (merged, types, discriminator)
}

const DISCRIMINATOR: &str = "discriminator";

impl EntityDraft {
    /// A type and those that it derives from, up to the root.
    pub(super) fn bases_inclusive(&self, ordinal: usize) -> impl Iterator<Item = &TypeDraft> {
        std::iter::successors(Some(&self.types[ordinal]), |t| t.base.map(|base| &self.types[base]))
    }

    /// The property of a type for which the condition is true, also if a base
    /// type declares it.
    pub(super) fn find_property(
        &self,
        ordinal: usize,
        is_wanted: impl Fn(&PropertyDefinition) -> bool,
    ) -> Option<usize> {
        let mut types = self.bases_inclusive(ordinal);
        types.find_map(|t| t.properties.clone().find(|p| is_wanted(&self.definition.properties[*p])))
    }

    pub(super) fn find_navigation(&self, ordinal: usize, name: &str) -> Option<usize> {
        let mut types = self.bases_inclusive(ordinal);
        types.find_map(|t| t.navigations.clone().find(|n| self.definition.navigations[*n].name == name))
    }

    /// The type that declares a property. The discriminator belongs to the root.
    pub(super) fn declaring_type(&self, property: usize) -> usize {
        self.types.iter().position(|t| t.properties.contains(&property)).unwrap_or(0)
    }

    pub(super) fn declaring_type_of_navigation(&self, navigation: usize) -> usize {
        self.types.iter().position(|t| t.navigations.contains(&navigation)).unwrap_or(0)
    }

    /// `Cat.lives`
    pub(super) fn describe_property(&self, property: usize) -> String {
        format!("{}.{}", self.types[self.declaring_type(property)].name, self.definition.properties[property].name)
    }

    /// Finds the property and the values that tell the types apart.
    pub(super) fn configure_discriminator(&mut self) -> Result<()> {
        self.check_names()?;
        let Some(mut draft) = self.discriminator.take() else { return Ok(()) };
        let own = self.types[0].properties.clone();
        let by_name = own.clone().find(|p| self.definition.properties[*p].name == DISCRIMINATOR);
        if let (false, Some(property)) = (draft.is_configured, by_name) {
            let definition = &self.definition.properties[property];
            if definition.db_type != DbType::String || definition.type_is_nullable || definition.is_enum {
                return Err(Exception::invalid_operation(format!(
                    "The property '{}' has the name of the discriminator column, but not the type 'String'. Call \
                     'has_discriminator_property' to make it the discriminator, or 'has_discriminator' to give the \
                     column another name.",
                    self.describe_property(property)
                )));
            }
            draft.property = property;
        }
        let definition = &self.definition.properties[draft.property];
        let is_text = definition.db_type == DbType::String && !definition.is_enum;
        let mut values: Vec<(usize, DbValue)> = Vec::with_capacity(self.types.len());
        for (ordinal, entity_type) in self.types.iter().enumerate().filter(|(_, t)| !t.is_abstract) {
            let configured = draft.values.iter().rev().find(|(o, _)| *o == ordinal).map(|(_, v)| v.clone());
            let value = configured.or_else(|| is_text.then(|| DbValue::String(entity_type.name.to_owned())));
            let Some(value) = value else {
                // CoreStrings.NoDiscriminatorValue
                return Err(Exception::invalid_operation(format!(
                    "The entity type '{}' is part of a hierarchy, but does not have a discriminator value configured.",
                    entity_type.name
                )));
            };
            if let Some((other, _)) = values.iter().find(|(_, v)| *v == value) {
                // CoreStrings.DuplicateDiscriminatorValue
                return Err(Exception::invalid_operation(format!(
                    "The discriminator value for '{}' is '{value}' which is the same for '{}'. Every concrete entity \
                     type in the hierarchy must have a unique discriminator value.",
                    entity_type.name, self.types[*other].name
                )));
            }
            values.push((ordinal, value));
        }
        draft.values = values;
        self.set_discriminator_length(&draft);
        self.discriminator = Some(draft);
        Ok(())
    }

    /// `DiscriminatorLengthConvention`: some space for new types, so that not
    /// every one of them needs a change of the column.
    fn set_discriminator_length(&mut self, draft: &DiscriminatorDraft) {
        let is_configured = self.definition.properties[draft.property].max_length.is_some();
        let property = &mut self.properties[draft.property];
        if is_configured || property.max_length.is_some() || property.converter.is_some() {
            return;
        }
        let lengths = draft.values.iter().filter_map(|(_, value)| match value {
            // As .NET counts them.
            DbValue::String(value) => Some(value.encode_utf16().count()),
            _ => None,
        });
        if let Some(longest) = lengths.max() {
            let (mut previous, mut current) = (1, 1);
            while longest > current {
                (previous, current) = (current, current + previous);
            }
            property.max_length = Some(current);
        }
    }

    /// A field can't have the name of one in a base type.
    fn check_names(&self) -> Result<()> {
        for (ordinal, derived) in self.types.iter().enumerate().skip(1) {
            let base = derived.base.unwrap_or_default();
            let own = derived.properties.clone().map(|p| field_name(&self.definition.properties[p]));
            let mut own: Vec<_> =
                own.chain(derived.navigations.clone().map(|n| self.definition.navigations[n].name)).collect();
            own.dedup(); // The properties of one complex property.
            for name in own {
                let is_in_base = self.find_property(base, |p| field_name(p) == name).is_some()
                    || self.find_navigation(base, name).is_some();
                if is_in_base {
                    // CoreStrings.DuplicatePropertiesOnBase
                    return Err(Exception::invalid_operation(format!(
                        "The type '{}' cannot have '{}' as the base type because both have a field with the name \
                         '{name}'.",
                        self.types[ordinal].name, self.types[base].name
                    )));
                }
            }
        }
        Ok(())
    }

    /// `SharedTableConvention.UniquifyColumnNames`: the names of the columns.
    /// Properties of different types that have the same name get columns of
    /// their own, unless they are configured to share one.
    pub(super) fn column_names(&self) -> Vec<String> {
        let explicit = |index: usize| {
            let configured = self.properties[index].column_name.as_deref();
            configured.or(self.definition.properties[index].column)
        };
        // `address.city` is `address_city`.
        let mut names: Vec<_> = self.definition.properties.iter().map(|p| p.name.replace('.', "_")).collect();
        let mut taken: Vec<String> = Vec::new();
        let is_derived = |index: usize| self.declaring_type(index) > 0;
        let is_shadow = |index: usize| self.ownership.is_some() && !self.types[0].properties.contains(&index);
        let can_change = |index: usize| {
            is_derived(index) || is_shadow(index) || self.definition.properties[index].is_in_complex_type
        };
        for (index, name) in names.iter_mut().enumerate() {
            if let Some(explicit) = explicit(index) {
                *name = explicit.to_owned();
            }
            if explicit(index).is_some() || !can_change(index) {
                taken.push(name.to_lowercase());
            }
        }
        for (index, name) in names.iter_mut().enumerate() {
            if explicit(index).is_some() || !can_change(index) {
                continue;
            }
            if taken.contains(&name.to_lowercase()) {
                if is_derived(index) {
                    *name = format!("{}_{name}", self.types[self.declaring_type(index)].name);
                }
                let base = name.clone();
                let mut number = 1;
                while taken.contains(&name.to_lowercase()) {
                    *name = format!("{base}{number}");
                    number += 1;
                }
            }
            taken.push(name.to_lowercase());
        }
        names
    }
}

/// An entity type for each type of a hierarchy, from one with the members of all
/// of them. The root comes first.
pub(super) fn expand(
    unified: EntityType,
    types: &[TypeDraft],
    discriminator: Option<DiscriminatorDraft>,
    positions: &[usize],
) -> Result<Vec<EntityType>> {
    let Some(discriminator) = discriminator else { return Ok(vec![unified]) };
    let slot = unified.properties.len() - 1;
    let is_mapped = discriminator.property != slot;
    let members_of = |ordinal: usize| -> PropertySet {
        let bases = std::iter::successors(Some(&types[ordinal]), |t| t.base.map(|base| &types[base]));
        bases.flat_map(|t| t.properties.clone()).chain((!is_mapped).then_some(slot)).collect()
    };
    let value_of =
        |ordinal: usize| discriminator.values.iter().find(|(o, _)| *o == ordinal).map(|(_, value)| value.clone());
    let hierarchy_types = types.iter().enumerate().map(|(ordinal, draft)| HierarchyType {
        name: draft.name,
        type_id: draft.type_id,
        position: positions[ordinal],
        end: draft.end,
        value: value_of(ordinal),
        members: members_of(ordinal),
        create: draft.create,
    });
    let hierarchy = Arc::new(Hierarchy {
        root_name: types[0].full_name.clone(),
        discriminator: discriminator.property,
        is_mapped,
        is_complete: discriminator.is_complete,
        types: hierarchy_types.collect(),
    });
    // The rows that are there before a type gets its first derived one.
    let of_rows = &discriminator.values[0].1;
    let of_rows = unified.properties[discriminator.property].convert_to_provider(unified.name, of_rows.clone())?;

    let entity_types = types.iter().enumerate().map(|(ordinal, draft)| {
        let mut entity_type = unified.clone();
        entity_type.name = draft.name;
        entity_type.full_name = draft.full_name.clone();
        entity_type.type_id = draft.type_id;
        entity_type.create = draft.create;
        entity_type.position = positions[ordinal];
        entity_type.ordinal = ordinal;
        entity_type.base_type = draft.base.map(|base| positions[base]);
        let members = &hierarchy.types[ordinal].members;
        // The discriminator never changes.
        entity_type.updatable =
            unified.updatable.iter().filter(|p| members.contains(*p) && *p != hierarchy.discriminator).collect();
        let derived = hierarchy.types[hierarchy.derived_inclusive(ordinal)].iter();
        entity_type.readable = derived.flat_map(|t| t.members.iter()).collect();
        for property in &mut entity_type.properties {
            // Other types of the hierarchy have no value.
            property.is_nullable |= !members.contains(property.index);
        }
        entity_type.properties[hierarchy.discriminator].value_of_rows = Some(of_rows.clone());
        entity_type.referencing_foreign_keys.retain(|fk| fk.principal_types.contains(&ordinal));
        entity_type.members = members.clone();
        entity_type.hierarchy = Some(hierarchy.clone());
        entity_type
    });
    Ok(entity_types.collect())
}

/// The field of the entity that has the property.
fn field_name(property: &PropertyDefinition) -> &str {
    property.name.split('.').next().unwrap_or_default()
}

/// `DiscriminatorBuilder<P>`: configures which value of the discriminator
/// column stands for which type of a hierarchy. See
/// [`has_discriminator`](super::EntityTypeBuilder::has_discriminator).
#[derive(Debug)]
pub struct DiscriminatorBuilder<'a, P> {
    model: &'a mut ModelBuilder,
    entity: usize,
    _property: PhantomData<fn() -> P>,
}

impl<'a, P: NonNullable> DiscriminatorBuilder<'a, P> {
    /// With a column that no field has.
    pub(super) fn with_column(model: &'a mut ModelBuilder, entity: usize, name: &'static str) -> Self {
        let definition = PropertyDefinition::new::<P>(name);
        let slot = model.entities[entity].definition.properties.len() - 1;
        Self::new(model, entity, slot, |draft| {
            let current = &mut draft.definition.properties[slot];
            if (&*current.name, current.value_type) != (name, definition.value_type) {
                *current = definition;
                draft.properties[slot] = Default::default();
            }
        })
    }

    /// With the property of a field.
    pub(super) fn with_property(model: &'a mut ModelBuilder, entity: usize, property: usize) -> Self {
        let draft = &model.entities[entity];
        if draft.declaring_type(property) > 0 {
            // CoreStrings.DiscriminatorPropertyMustBeOnRoot
            let message = format!(
                "The property '{}' cannot be set as the discriminator because it isn't declared by the root type '{}'.",
                draft.describe_property(property),
                draft.types[0].name
            );
            model.fail(message);
        } else if draft.definition.properties[property].is_in_complex_type {
            let message = format!(
                "The property '{}' cannot be set as the discriminator because it is part of a complex property.",
                draft.describe_property(property)
            );
            model.fail(message);
        }
        Self::new(model, entity, property, |_| {})
    }

    fn new(model: &'a mut ModelBuilder, entity: usize, property: usize, change: impl FnOnce(&mut EntityDraft)) -> Self {
        let draft = &mut model.entities[entity];
        let Some(discriminator) = &mut draft.discriminator else {
            let message = format!(
                "The entity type '{0}' has no discriminator because no type derives from it. Add '#[derived(...)]' to \
                 '{0}'.",
                draft.types[0].name
            );
            model.fail(message);
            return Self { model, entity, _property: PhantomData };
        };
        let old = std::mem::replace(&mut discriminator.property, property);
        discriminator.is_configured = true;
        let type_of = |draft: &EntityDraft, property: usize| draft.definition.properties[property].value_type;
        let old_type = type_of(draft, old);
        change(draft);
        // Values of another type are of no use.
        if let (true, Some(discriminator)) = (old_type != TypeId::of::<P>(), &mut draft.discriminator) {
            discriminator.values.clear();
        }
        Self { model, entity, _property: PhantomData }
    }

    /// `HasValue<D>(value)`: what the column has for entities of type `D`, which
    /// is the root of the hierarchy or derives from it. Without it, a `String`
    /// has the name of the type; every other column needs a value for each type
    /// that isn't abstract.
    pub fn has_value<D: Entity>(&mut self, value: impl IntoPropertyValue<P>) -> &mut Self {
        let draft = &mut self.model.entities[self.entity];
        let ordinal = draft.types.iter().position(|t| t.type_id == TypeId::of::<D>());
        match (ordinal, &mut draft.discriminator) {
            (Some(ordinal), Some(discriminator)) => {
                discriminator.values.push((ordinal, value.into_property_value()));
            }
            (None, _) => {
                // CoreStrings.DiscriminatorEntityTypeNotDerived
                let message = format!(
                    "Cannot set the discriminator value for entity type '{}' because it is not derived from the \
                     entity type '{}'.",
                    crate::errors::short_name(std::any::type_name::<D>()),
                    draft.types[0].name
                );
                self.model.fail(message);
            }
            // That is an error already.
            (Some(_), None) => {}
        }
        self
    }

    /// `IsComplete(complete)`: whether every row of the table has one of the
    /// values. That is so by default, and then a query for the root of the
    /// hierarchy needs no condition. With `false`, queries leave out the rows
    /// that belong to none of the types.
    pub fn is_complete(&mut self, complete: bool) -> &mut Self {
        if let Some(discriminator) = &mut self.model.entities[self.entity].discriminator {
            discriminator.is_complete = complete;
        }
        self
    }

    /// `Property("blog_type")`: configures the column, for example its name and
    /// length.
    pub fn property(&mut self) -> PropertyBuilder<'_, P> {
        let draft = &mut self.model.entities[self.entity];
        let property = draft.discriminator.as_ref().map_or(0, |d| d.property);
        PropertyBuilder::new(&mut draft.properties[property])
    }
}
