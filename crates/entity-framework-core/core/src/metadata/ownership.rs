//! Owned entity types: `OwnsOne` and `OwnsMany` with a table of their own.
//! Follows `OwnedAttribute`, `KeyDiscoveryConvention`,
//! `ForeignKeyPropertyDiscoveryConvention` and `ModelValidator`.
//!
//! There is an entity type for every navigation to an owned type, so that one
//! struct can have several tables. Its key has the one of the owner, usually in
//! properties that no field of the struct has.

use std::any::TypeId;
use std::borrow::Cow;
use std::marker::PhantomData;
use std::ops::{Deref, DerefMut};

use rustnet_system::{Exception, Result};

use super::builder::{EntityDraft, PropertyDraft, TypeDrafts};
use super::relationships::{self, End, Found, Relationship, RelationshipDraft, snake_case};
use super::{DeleteBehavior, EntityTypeBuilder, ModelBuilder, NavigationDefinition, PropertyDefinition};
use crate::entity::{Entity, MemberSelection, OwnedEntity};
use crate::navigation::{NavigationExpression, Reference};

/// What makes an entity type an owned one.
#[derive(Debug)]
pub(super) struct Ownership {
    /// The owner's position in the model, and that of its navigation.
    owner: (usize, usize),
    navigation: &'static str,
    is_collection: bool,
    /// The navigation of the owned type to the owner, if it is configured.
    inverse: Option<usize>,
    foreign_key: Option<ForeignKeyDraft>,
    constraint_name: Option<String>,
}

#[derive(Debug, Clone)]
enum ForeignKeyDraft {
    Properties(Vec<usize>),
    /// Those that the type doesn't have are added.
    Names(Vec<Cow<'static, str>>),
}

impl Ownership {
    fn new(owner: (usize, usize), navigation: &NavigationDefinition) -> Self {
        let NavigationDefinition { name, is_collection, .. } = *navigation;
        Self { owner, navigation: name, is_collection, inverse: None, foreign_key: None, constraint_name: None }
    }

    pub(super) fn owner(&self) -> usize {
        self.owner.0
    }

    /// The name of the owner's navigation, and whether it is a collection.
    pub(super) fn navigation(&self) -> (&'static str, bool) {
        (self.navigation, self.is_collection)
    }
}

impl ModelBuilder {
    /// Adds the type that a navigation refers to.
    pub(crate) fn add_navigation_target<T: Entity>(&mut self, owner: (usize, usize)) {
        if !T::IS_OWNED {
            self.entity_index::<T>();
            return;
        }
        let type_id = TypeId::of::<T>();
        let is_owner = |entity: usize| self.entities[entity].types.iter().any(|t| t.type_id == type_id);
        let navigation = &self.entities[owner.0].definition.navigations[owner.1];
        let mut above = self.owner_of(owner.0);
        // The reference of an owned entity to an owner that is owned itself.
        if !navigation.is_collection && above.is_some_and(is_owner) {
            return;
        }
        let mut is_recursive = is_owner(owner.0);
        while let Some(entity) = above {
            is_recursive |= is_owner(entity);
            above = self.owner_of(entity);
        }
        let index = self.add_owned::<T>(owner, !is_recursive);
        if is_recursive {
            let message = format!(
                "The navigation '{}' cannot refer to the owned type '{}', because an owned entity cannot be a part of \
                 itself. Remove '#[owned]' from '{1}' and use a relationship, or ignore the field with \
                 '#[not_mapped]'.",
                self.describe_navigation(owner),
                self.entities[index].types[0].name
            );
            self.fail(message);
        }
    }

    fn add_owned<T: Entity>(&mut self, owner: (usize, usize), has_targets: bool) -> usize {
        let owner_draft = &self.entities[owner.0];
        let owner_type = &owner_draft.types[owner_draft.declaring_type_of_navigation(owner.1)];
        let navigation = &owner_draft.definition.navigations[owner.1];
        let owner_name = format!("{}.{}", owner_type.full_name, navigation.name);
        let ownership = Ownership::new(owner, navigation);
        let index = self.add_draft::<T>(Some(ownership), has_targets);
        let owned = &mut self.entities[index].types[0];
        owned.full_name = format!("{owner_name}#{}", owned.name).into();
        index
    }

    fn owner_of(&self, entity: usize) -> Option<usize> {
        self.entities[entity].ownership.as_ref().map(Ownership::owner)
    }

    /// `Order.lines`
    fn describe_navigation(&self, (entity, navigation): (usize, usize)) -> String {
        End::new(&self.entities, (entity, 0), Some(navigation)).describe(&self.entities)
    }

    /// The entity type that is owned through a navigation.
    pub(super) fn owned_index<T: Entity>(&mut self, owner: (usize, usize)) -> usize {
        let is_wanted = |e: &EntityDraft| e.ownership.as_ref().is_some_and(|o| o.owner == owner);
        if let Some(index) = self.entities.iter().position(is_wanted) {
            return index;
        }
        // It is the navigation back to the owner.
        let message = format!(
            "The navigation '{}' cannot be configured as an ownership, because it refers to the owner. Call \
             'owns_one' or 'owns_many' for the navigation in the other direction.",
            self.describe_navigation(owner)
        );
        self.fail(message);
        self.add_owned::<T>(owner, false)
    }
}

/// Finds the keys of all entity types, and the relationships between owned types
/// and their owners. An owner always comes before the types that it owns.
pub(super) fn find_keys(
    entities: &mut [EntityDraft],
    configured: &[RelationshipDraft],
    types: &TypeDrafts,
) -> Result<(Vec<Vec<usize>>, Vec<Relationship>)> {
    let mut keys = Vec::with_capacity(entities.len());
    let mut ownerships = Vec::new();
    for index in 0..entities.len() {
        // It can't change, so the names are found with the others in place.
        let Some(ownership) = entities[index].ownership.take() else {
            keys.push(entities[index].find_key()?);
            continue;
        };
        let configured_key = entities[index].configured_key()?.unwrap_or_default();
        keys.push(configured_key);
        let relationship = finish(entities, &mut keys, index, &ownership, configured, types)?;
        ownerships.push(relationship);
        entities[index].ownership = Some(ownership);
    }
    Ok((keys, ownerships))
}

/// Finds the foreign key and the key of an owned type.
fn finish(
    entities: &mut [EntityDraft],
    keys: &mut [Vec<usize>],
    index: usize,
    ownership: &Ownership,
    configured: &[RelationshipDraft],
    types: &TypeDrafts,
) -> Result<Relationship> {
    let principal = End::new(entities, (ownership.owner.0, 0), Some(ownership.owner.1));
    let inverse = find_inverse(entities, index, principal, ownership, configured)?;
    let dependent = End::new(entities, (index, 0), inverse);
    let navigation = principal.definition(entities).expect("an owner has a navigation").clone();
    let is_collection = navigation.is_collection;
    let navigations: Vec<_> =
        [Some(navigation), dependent.definition(entities).cloned()].into_iter().flatten().collect();
    if navigations.iter().any(|n| n.delete_behavior.is_some()) {
        return Err(Exception::invalid_operation(format!(
            "The attribute '#[delete_behavior]' on the relationship between '{}' and '{}' is not valid, because owned \
             entities are always deleted with their owner.",
            principal.describe(entities),
            dependent.describe(entities)
        )));
    }
    if keys[principal.entity()].is_empty() {
        return Err(relationships::keyless_type(entities, principal, dependent));
    }

    let by_attribute = navigations.iter().find(|n| !n.foreign_key.is_empty());
    let by_attribute =
        || by_attribute.map(|n| ForeignKeyDraft::Names(n.foreign_key.iter().map(|n| Cow::Borrowed(*n)).collect()));
    let own_key = &keys[index];
    let foreign_key = match ownership.foreign_key.clone().or_else(by_attribute) {
        Some(ForeignKeyDraft::Properties(properties)) => properties,
        Some(ForeignKeyDraft::Names(names)) => {
            let key = keys[principal.entity()].clone();
            let found: Vec<_> =
                names.iter().map(|name| entities[index].find_property(0, |p| p.name == *name)).collect();
            if key.len() != names.len() {
                let names: Vec<_> = names.iter().map(|n| format!("'{n}'")).collect();
                return Err(Exception::invalid_operation(format!(
                    "The number of properties specified for the foreign key {{{}}} on entity type '{}' does not match \
                     that of the principal key {} on entity type '{}'.",
                    names.join(", "),
                    dependent.type_name(entities),
                    relationships::names(entities, principal.entity(), &key),
                    principal.type_name(entities)
                )));
            }
            let mut properties = Vec::with_capacity(names.len());
            for ((name, found), key) in names.into_iter().zip(found).zip(key) {
                properties.push(match found {
                    Some(property) => property,
                    None => add_foreign_key_property(entities, index, (principal.entity(), key), &name),
                });
            }
            properties
        }
        None => match relationships::find_by_name(entities, keys, dependent, principal) {
            Found::Properties(found) => found,
            Found::Identifying(found) if !is_collection => found,
            // A key that was chosen for the type is that of its owner.
            _ if !is_collection
                && !own_key.is_empty()
                && relationships::check_types(entities, keys, dependent, principal, own_key).is_ok() =>
            {
                own_key.clone()
            }
            _ => {
                let prefix = match dependent.definition(entities) {
                    Some(navigation) => navigation.name.to_owned(),
                    None => snake_case(principal.type_name(entities)),
                };
                let mut properties = Vec::new();
                for key in keys[principal.entity()].clone() {
                    let key_name = &entities[principal.entity()].definition.properties[key].name;
                    // `order_id` of `Order` stays as it is.
                    let name = match key_name.strip_prefix(&*prefix).is_some_and(|rest| rest.starts_with('_')) {
                        true => key_name.to_string(),
                        false => format!("{prefix}_{key_name}"),
                    };
                    properties.push(add_foreign_key_property(entities, index, (principal.entity(), key), &name));
                }
                properties
            }
        },
    };
    relationships::check_types(entities, keys, dependent, principal, &foreign_key)?;

    if keys[index].is_empty() {
        let mut key = foreign_key.clone();
        if is_collection {
            // The rows of one owner need something to tell them apart.
            let declared = entities[index].find_id().filter(|id| !foreign_key.contains(id));
            key.push(match declared {
                Some(id) => id,
                None => {
                    let definition = PropertyDefinition::new::<i32>("id");
                    let mut draft = PropertyDraft::default();
                    types.configure(&definition, &mut draft);
                    entities[index].add_shadow_property("id", definition, draft)
                }
            });
        }
        keys[index] = key;
    }
    Ok(Relationship {
        principal,
        dependent,
        properties: foreign_key,
        is_unique: !is_collection,
        is_required: Some(true),
        delete_behavior: Some(DeleteBehavior::Cascade),
        constraint_name: ownership.constraint_name.clone(),
        is_ownership: true,
    })
}

/// Finds the reference of an owned entity to its owner, if it has one.
fn find_inverse(
    entities: &[EntityDraft],
    index: usize,
    principal: End,
    ownership: &Ownership,
    configured: &[RelationshipDraft],
) -> Result<Option<usize>> {
    if ownership.inverse.is_some() {
        return Ok(ownership.inverse);
    }
    let owner = &entities[principal.entity()].types[principal.ordinal()];
    let navigation = principal.definition(entities).expect("an owner has a navigation");
    let definitions = &entities[index].definition.navigations;
    let refers_to_owner = |n: &NavigationDefinition| !n.is_collection && n.target == owner.type_id;
    if let Some(name) = navigation.inverse {
        return match definitions.iter().position(|n| n.name == name && refers_to_owner(n)) {
            Some(inverse) => Ok(Some(inverse)),
            None => Err(Exception::invalid_operation(format!(
                "The '#[inverse_property]' attribute on '{}' is not valid. The property '{name}' is not a valid \
                 navigation on the related type '{}'. Ensure that the property exists and is a 'Reference<{}>'.",
                principal.describe(entities),
                entities[index].types[0].name,
                owner.name
            ))),
        };
    }
    let is_free = |position: &usize| {
        let end = End::new(entities, (index, 0), Some(*position));
        refers_to_owner(&definitions[*position]) && !configured.iter().any(|r| r.has_end(end))
    };
    let candidates: Vec<_> = (0..definitions.len()).filter(is_free).collect();
    if let Some(named) = candidates.iter().find(|n| definitions[**n].inverse == Some(navigation.name)) {
        return Ok(Some(*named));
    }
    match candidates[..] {
        [] => Ok(None),
        [inverse] => Ok(Some(inverse)),
        _ => Err(Exception::invalid_operation(format!(
            "Unable to determine which navigation of the owned type '{}' refers to its owner through '{}', because \
             there are several of type 'Reference<{}>'. Add '#[inverse_property({})]' to the right one.",
            entities[index].types[0].name,
            principal.describe(entities),
            owner.name,
            navigation.name
        ))),
    }
}

/// Adds a property that has the same type and column type as the key property
/// that it refers to.
fn add_foreign_key_property(
    entities: &mut [EntityDraft],
    dependent: usize,
    (principal, key): (usize, usize),
    name: &str,
) -> usize {
    let (key, draft) = (&entities[principal].definition.properties[key], &entities[principal].properties[key]);
    let definition = PropertyDefinition {
        is_key: false,
        is_required: true,
        column: None,
        value_generated: None,
        sentinel: None,
        is_concurrency_token: false,
        column_type: key.column_type.filter(|t| !is_serial(t)),
        ..key.clone()
    };
    let draft = draft.for_foreign_key();
    entities[dependent].add_shadow_property(name, definition, draft)
}

/// Whether PostgreSQL numbers the rows with a column of the type.
pub(super) fn is_serial(column_type: &str) -> bool {
    column_type.to_ascii_lowercase().contains("serial")
}

impl EntityDraft {
    /// Adds a property that no field has. Its name is unique.
    fn add_shadow_property(&mut self, name: &str, definition: PropertyDefinition, draft: PropertyDraft) -> usize {
        let is_taken = |name: &str| {
            let properties = &self.definition.properties;
            let navigations = &self.definition.navigations;
            properties.iter().any(|p| p.name.eq_ignore_ascii_case(name)) || navigations.iter().any(|n| n.name == name)
        };
        let numbered = (1..).map(|number| format!("{name}{number}"));
        let mut names = std::iter::once(name.to_owned()).chain(numbered);
        let name = names.find(|n| !is_taken(n)).expect("there are enough numbers");
        self.definition.properties.push(PropertyDefinition { name: Cow::Owned(name), ..definition });
        self.properties.push(draft);
        self.properties.len() - 1
    }
}

/// `OwnedNavigationBuilder<O, D>`: configures the type `D` that is owned by `O`
/// through one of its navigations. It has the methods of
/// [`EntityTypeBuilder`], such as `to_table`, `has_key` and `property`. See
/// [`owns_many`](EntityTypeBuilder::owns_many).
#[derive(Debug)]
pub struct OwnedNavigationBuilder<'a, O, D> {
    builder: EntityTypeBuilder<'a, D>,
    _owner: PhantomData<fn() -> O>,
}

impl<'a, O, D> Deref for OwnedNavigationBuilder<'a, O, D> {
    type Target = EntityTypeBuilder<'a, D>;

    fn deref(&self) -> &Self::Target {
        &self.builder
    }
}

impl<O, D> DerefMut for OwnedNavigationBuilder<'_, O, D> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.builder
    }
}

impl<'a, O: Entity, D: OwnedEntity> OwnedNavigationBuilder<'a, O, D> {
    pub(super) fn new(model: &'a mut ModelBuilder, owner: (usize, usize)) -> Self {
        let index = model.owned_index::<D>(owner);
        Self { builder: EntityTypeBuilder::new(model, index), _owner: PhantomData }
    }

    /// `WithOwner()`: configures the foreign key to the owner.
    pub fn with_owner(&mut self) -> OwnershipBuilder<'_, O, D> {
        let ownership = self.builder.draft().ownership.as_mut().expect("the type is owned");
        OwnershipBuilder { ownership, _types: PhantomData }
    }

    /// `WithOwner(l => l.Order)`: names the navigation back to the owner, if the
    /// type has several to the owner's type.
    pub fn with_owner_navigation(
        &mut self,
        navigation: impl FnOnce(D::Properties) -> NavigationExpression<D, Reference<O>>,
    ) -> OwnershipBuilder<'_, O, D> {
        let builder = self.with_owner();
        builder.ownership.inverse = Some(navigation(D::properties()).index());
        builder
    }
}

/// `OwnershipBuilder<O, D>`: configures the relationship between the owned type
/// `D` and its owner `O`.
#[derive(Debug)]
pub struct OwnershipBuilder<'a, O, D> {
    ownership: &'a mut Ownership,
    _types: PhantomData<fn() -> (O, D)>,
}

impl<O: Entity, D: OwnedEntity> OwnershipBuilder<'_, O, D> {
    /// `HasForeignKey(l => l.OrderId)`: the properties of the owned type that
    /// have the key of the owner. Return a tuple for a composite key.
    pub fn has_foreign_key<S: MemberSelection<D>>(&mut self, property: impl FnOnce(D::Properties) -> S) -> &mut Self {
        self.ownership.foreign_key = Some(ForeignKeyDraft::Properties(property(D::properties()).indexes()));
        self
    }

    /// `HasForeignKey("OrderId")`: the names of the properties that have the key
    /// of the owner, in its order. The owned type doesn't need fields for them.
    pub fn has_foreign_key_names<N: Into<String>>(&mut self, names: impl IntoIterator<Item = N>) -> &mut Self {
        let names = names.into_iter().map(|name| Cow::Owned(name.into())).collect();
        self.ownership.foreign_key = Some(ForeignKeyDraft::Names(names));
        self
    }

    /// `HasConstraintName(name)`: the name of the constraint in the database.
    pub fn has_constraint_name(&mut self, name: impl Into<String>) -> &mut Self {
        self.ownership.constraint_name = Some(name.into());
        self
    }
}
