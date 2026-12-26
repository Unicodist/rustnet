//! How the navigations of a model become relationships:
//! `RelationshipDiscoveryConvention`, `ForeignKeyPropertyDiscoveryConvention`,
//! the attributes and the fluent API.

use std::collections::{HashMap, HashSet};
use std::marker::PhantomData;

use rustnet_system::{Exception, Result};

use super::builder::EntityDraft;
use super::{DeleteBehavior, ModelBuilder, NavigationDefinition};
use crate::entity::{Entity, MemberSelection};
use crate::navigation::{Collection, NavigationExpression, Reference};

/// One of the two entity types of a relationship, and its navigation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct End {
    entity: usize,
    /// The position of the type in its hierarchy. For an end with a navigation,
    /// it is the type that declares it.
    ordinal: usize,
    navigation: Option<usize>,
}

/// What `on_model_creating` says about a relationship.
#[derive(Debug, Default)]
struct Settings {
    foreign_key: Option<Vec<usize>>,
    is_required: Option<bool>,
    delete_behavior: Option<DeleteBehavior>,
    constraint_name: Option<String>,
}

#[derive(Debug)]
pub(super) struct RelationshipDraft {
    /// The principal first, once it is known.
    ends: [End; 2],
    /// Whether it is known which end is the principal.
    is_directed: bool,
    is_unique: bool,
    settings: Settings,
}

/// A relationship whose foreign key is found.
pub(super) struct Relationship {
    pub(super) principal: End,
    pub(super) dependent: End,
    pub(super) properties: Vec<usize>,
    pub(super) is_unique: bool,
    pub(super) is_required: Option<bool>,
    pub(super) delete_behavior: Option<DeleteBehavior>,
    pub(super) constraint_name: Option<String>,
    /// Whether the dependent type is owned by the principal type.
    pub(super) is_ownership: bool,
}

impl RelationshipDraft {
    pub(super) fn has_end(&self, end: End) -> bool {
        self.ends.contains(&end)
    }
}

impl End {
    pub(super) fn new(entities: &[EntityDraft], (entity, ordinal): (usize, usize), navigation: Option<usize>) -> Self {
        let declaring = navigation.map(|n| entities[entity].declaring_type_of_navigation(n));
        Self { entity, ordinal: declaring.unwrap_or(ordinal), navigation }
    }

    pub(super) fn entity(self) -> usize {
        self.entity
    }

    pub(super) fn ordinal(self) -> usize {
        self.ordinal
    }

    /// The entity type, with its position in the hierarchy.
    fn entity_type(self) -> (usize, usize) {
        (self.entity, self.ordinal)
    }

    pub(super) fn type_name(self, entities: &[EntityDraft]) -> &'static str {
        entities[self.entity].types[self.ordinal].name
    }

    pub(super) fn navigation(self) -> Option<usize> {
        self.navigation
    }

    pub(super) fn definition(self, entities: &[EntityDraft]) -> Option<&NavigationDefinition> {
        Some(&entities[self.entity].definition.navigations[self.navigation?])
    }

    /// `Blog.posts`, or `Blog` without a navigation.
    pub(super) fn describe(self, entities: &[EntityDraft]) -> String {
        let name = self.type_name(entities);
        self.definition(entities).map_or_else(|| name.to_owned(), |n| format!("{name}.{}", n.name))
    }
}

impl ModelBuilder {
    fn relationship(&mut self, ends: [End; 2], is_directed: bool, is_unique: bool) -> &mut RelationshipDraft {
        let is_same = |r: &RelationshipDraft| {
            r.is_unique == is_unique && (r.ends == ends || !is_directed && r.ends == [ends[1], ends[0]])
        };
        let index = match self.relationships.iter().position(is_same) {
            // Configured a second time.
            Some(index) if ends.iter().any(|e| e.navigation.is_some()) => index,
            _ => {
                // A navigation belongs to one relationship: the last one.
                let ends_used =
                    |r: &RelationshipDraft| r.ends.iter().any(|e| e.navigation.is_some() && ends.contains(e));
                self.relationships.retain(|r| !ends_used(r));
                self.relationships.push(RelationshipDraft {
                    ends,
                    is_directed,
                    is_unique,
                    settings: Settings::default(),
                });
                self.relationships.len() - 1
            }
        };
        &mut self.relationships[index]
    }
}

/// Finds all relationships of the model. Those between owned types and their
/// owners are known already.
pub(super) fn discover(
    entities: &[EntityDraft],
    keys: &[Vec<usize>],
    configured: Vec<RelationshipDraft>,
    ownerships: Vec<Relationship>,
) -> Result<Vec<Relationship>> {
    let mut drafts = configured;
    let mut free: Vec<End> = Vec::new();
    for (entity, draft) in entities.iter().enumerate() {
        for navigation in 0..draft.definition.navigations.len() {
            let end = End::new(entities, (entity, 0), Some(navigation));
            let is_ownership = ownerships.iter().any(|o| o.principal == end || o.dependent == end);
            if !is_ownership && !drafts.iter().any(|d| d.has_end(end)) {
                free.push(end);
            }
        }
    }
    let find_target = |end: &End| -> Option<(usize, usize)> {
        let target = end.definition(entities)?.target;
        let find = |(entity, draft): (usize, &EntityDraft)| {
            draft.types.iter().position(|t| t.type_id == target).map(|ordinal| (entity, ordinal))
        };
        entities.iter().enumerate().filter(|(_, e)| e.ownership.is_none()).find_map(find)
    };
    // Only the owner of an owned type can refer to it, and what it owns itself
    // can refer to it once.
    if let Some(end) = free.iter().find(|end| find_target(end).is_none()) {
        return Err(Exception::invalid_operation(format!(
            "The navigation '{}' cannot refer to an owned type, because '{}' has another navigation to its owner \
             already. Ignore the field with '#[not_mapped]'.",
            end.describe(entities),
            end.type_name(entities)
        )));
    }
    let target = |end: End| find_target(&end).expect("the types of navigations are part of the model");

    // A type has the navigations of its base type, but other types have them too.
    for draft in &drafts {
        for (end, other) in [(draft.ends[0], draft.ends[1]), (draft.ends[1], draft.ends[0])] {
            if end.navigation.is_some() && other.navigation.is_some() && target(end) != other.entity_type() {
                let expected = other.type_name(entities);
                return Err(Exception::invalid_operation(format!(
                    "The navigations '{}' and '{}' cannot be the two ends of a relationship, because '{0}' refers to \
                     '{}' and not to '{expected}', which declares '{1}'. Declare both navigations with the types that \
                     the relationship is between, or configure them as two relationships.",
                    end.describe(entities),
                    other.describe(entities),
                    entities[target(end).0].types[target(end).1].name,
                )));
            }
        }
    }

    // `[InverseProperty]`
    for end in free.clone() {
        let Some(name) = end.definition(entities).and_then(|n| n.inverse) else { continue };
        if !free.contains(&end) {
            continue; // both ends name each other
        }
        let other = target(end);
        let position = entities[other.0].find_navigation(other.1, name);
        let inverse = End::new(entities, other, position);
        if position.is_none() || inverse == end || target(inverse) != end.entity_type() || !free.contains(&inverse) {
            // CoreStrings.InvalidNavigationWithInverseProperty
            return Err(Exception::invalid_operation(format!(
                "The '#[inverse_property]' attribute on '{}' is not valid. The property '{name}' is not a valid \
                 navigation on the related type '{}'. Ensure that the property exists, is a navigation to '{}' and \
                 isn't part of another relationship.",
                end.describe(entities),
                entities[other.0].types[other.1].name,
                end.type_name(entities)
            )));
        }
        free.retain(|e| *e != end && *e != inverse);
        drafts.push(by_navigations(entities, end, Some(inverse), target)?);
    }

    // `RelationshipDiscoveryConvention`
    while let Some(&end) = free.first() {
        let (from, to) = (end.entity_type(), target(end));
        let (there, back): (Vec<End>, Vec<End>) = free
            .iter()
            .copied()
            .filter(|e| [(from, to), (to, from)].contains(&(e.entity_type(), target(*e))))
            .partition(|e| e.entity_type() == from);
        let is_collection = |e: &End| e.definition(entities).is_some_and(|n| n.is_collection);
        let pair = match (&there[..], &back[..]) {
            // A type that refers to itself, such as `manager` and `reports`.
            ([a, b], []) if from == to && is_collection(a) != is_collection(b) => Some((*a, *b)),
            (several, []) if from != to || several.len() == 1 || !several.iter().any(is_collection) => None,
            ([a], [b]) => Some((*a, *b)),
            _ => {
                // CoreStrings.NavigationNotAdded
                let definition = end.definition(entities).expect("the end has a navigation");
                let kind = if definition.is_collection { "Collection" } else { "Reference" };
                return Err(Exception::invalid_operation(format!(
                    "Unable to determine the relationship represented by navigation '{}' of type '{kind}<{}>', because \
                     there are several navigations between the two types. Either add '#[inverse_property]' to it, or \
                     configure the relationship with 'has_one' or 'has_many' in 'on_model_creating', or ignore the \
                     field with '#[not_mapped]'.",
                    end.describe(entities),
                    entities[to.0].types[to.1].name
                )));
            }
        };
        match pair {
            Some((a, b)) => {
                free.retain(|e| *e != a && *e != b);
                drafts.push(by_navigations(entities, a, Some(b), target)?);
            }
            None => {
                free.retain(|e| *e != end);
                drafts.push(by_navigations(entities, end, None, target)?);
            }
        }
    }

    let mut relationships = ownerships;
    relationships.reserve(drafts.len());
    let mut by_convention: HashMap<(usize, Vec<usize>), usize> = HashMap::new();
    for draft in drafts {
        let (relationship, is_convention) = finish(entities, keys, draft)?;
        if is_convention {
            let key = (relationship.dependent.entity, relationship.properties.clone());
            if let Some(other) = by_convention.insert(key, relationships.len()) {
                let describe = |r: &Relationship| (r.dependent.describe(entities), r.principal.describe(entities));
                let ((a, b), (c, d)) = (describe(&relationships[other]), describe(&relationship));
                // CoreStrings.AmbiguousForeignKeyPropertyCandidates
                return Err(Exception::invalid_operation(format!(
                    "Both relationships between '{a}' and '{b}' and between '{c}' and '{d}' could use {} as the \
                     foreign key. To resolve this, configure the foreign key explicitly on at least one of the \
                     relationships, with '#[foreign_key(...)]' or 'has_foreign_key'.",
                    names(entities, relationship.dependent.entity, &relationship.properties)
                )));
            }
        }
        relationships.push(relationship);
    }
    Ok(relationships)
}

/// The relationship of two navigations, or of one without an inverse.
fn by_navigations(
    entities: &[EntityDraft],
    first: End,
    second: Option<End>,
    target: impl Fn(End) -> (usize, usize),
) -> Result<RelationshipDraft> {
    let is_collection = |e: End| e.definition(entities).is_some_and(|n| n.is_collection);
    let draft = |ends, is_directed, is_unique| RelationshipDraft {
        ends,
        is_directed,
        is_unique,
        settings: Settings::default(),
    };
    let Some(second) = second else {
        let other = End::new(entities, target(first), None);
        return Ok(draft(if is_collection(first) { [first, other] } else { [other, first] }, true, false));
    };
    match (is_collection(first), is_collection(second)) {
        (true, false) => Ok(draft([first, second], true, false)),
        (false, true) => Ok(draft([second, first], true, false)),
        (false, false) => Ok(draft([first, second], false, true)),
        (true, true) => Err(Exception::not_supported(format!(
            "The navigations '{}' and '{}' are a many-to-many relationship, which is not supported yet. Add an entity \
             type for the pairs, such as 'PostTag', and give both types a collection of it.",
            first.describe(entities),
            second.describe(entities)
        ))),
    }
}

pub(super) fn names(entities: &[EntityDraft], entity: usize, properties: &[usize]) -> String {
    let names = properties.iter().map(|p| format!("'{}'", entities[entity].definition.properties[*p].name));
    format!("{{{}}}", names.collect::<Vec<_>>().join(", "))
}

/// The properties with these names, if the type has them all.
fn find_properties(entities: &[EntityDraft], end: End, names: &[&'static str]) -> Option<Vec<usize>> {
    names.iter().map(|name| entities[end.entity].find_property(end.ordinal, |p| p.name == *name)).collect()
}

/// `ForeignKeyPropertyDiscoveryConvention`: the properties of `dependent` that
/// are named after its navigation or the principal type.
pub(super) fn find_by_name(entities: &[EntityDraft], keys: &[Vec<usize>], dependent: End, principal: End) -> Found {
    let normalize = |name: &str| name.replace('_', "").to_lowercase();
    let dependent_type = &entities[dependent.entity];
    let properties = &dependent_type.definition.properties;
    let principal_type = &entities[principal.entity].definition;
    let key = &keys[principal.entity];
    let find = |name: String| dependent_type.find_property(dependent.ordinal, |p| normalize(&p.name) == name);

    let mut prefixes: Vec<String> = Vec::new();
    prefixes.extend(dependent.definition(entities).map(|n| normalize(n.name)));
    prefixes.push(normalize(principal.type_name(entities)));
    let is_own_key = |found: &[usize]| {
        let own = &keys[dependent.entity];
        !own.is_empty() && own.iter().all(|p| found.contains(p))
    };
    let mut identifying = None;
    for prefix in prefixes {
        let by_key = |p: &usize| find(format!("{prefix}{}", normalize(&principal_type.properties[*p].name)));
        let mut found: Option<Vec<usize>> = key.iter().map(by_key).collect();
        if found.is_none() && key.len() == 1 {
            found = find(format!("{prefix}id")).map(|p| vec![p]);
        }
        match found {
            Some(found) if !is_own_key(&found) => return Found::Properties(found),
            // Only for a one-to-one relationship.
            Some(found) => identifying = identifying.or(Some(found)),
            None => {}
        }
    }
    // The same names as in the principal key, as part of a longer key.
    let same: Option<Vec<usize>> = key.iter().map(|p| find(normalize(&principal_type.properties[*p].name))).collect();
    let own = &keys[dependent.entity];
    if let Some(same) = same.filter(|same| dependent.entity != principal.entity && own.len() > same.len()) {
        if same.iter().all(|p| own.contains(p) && normalize(&properties[*p].name) != "id") {
            return Found::Properties(same);
        }
    }
    identifying.map_or(Found::Nothing, Found::Identifying)
}

#[derive(Debug, PartialEq)]
pub(super) enum Found {
    Nothing,
    Properties(Vec<usize>),
    /// The primary key of the dependent type.
    Identifying(Vec<usize>),
}

/// Finds the foreign key. Also returns whether that was by convention.
fn finish(entities: &[EntityDraft], keys: &[Vec<usize>], draft: RelationshipDraft) -> Result<(Relationship, bool)> {
    let RelationshipDraft { ends: [mut principal, mut dependent], mut is_directed, is_unique, mut settings } = draft;
    let navigations: Vec<_> = [principal, dependent].iter().filter_map(|e| e.definition(entities)).cloned().collect();

    // `[ForeignKey]`
    let attribute = navigations.iter().find(|n| !n.foreign_key.is_empty()).map(|n| &n.foreign_key);
    if let (None, Some(attribute)) = (&settings.foreign_key, attribute) {
        if !is_directed {
            // The property names tell which type is the dependent one. If both
            // have them, it is the one with the attribute.
            let has_attribute = |e: End| e.definition(entities).is_some_and(|n| !n.foreign_key.is_empty());
            let has_properties = |e: End| find_properties(entities, e, attribute).is_some();
            let rank = |e: End| (has_properties(e), has_attribute(e));
            if rank(principal) > rank(dependent) {
                (principal, dependent) = (dependent, principal);
            }
            is_directed = true;
        }
        settings.foreign_key = Some(find_properties(entities, dependent, attribute).ok_or_else(|| {
            // CoreStrings.InvalidPropertyListOnNavigation
            Exception::invalid_operation(format!(
                "There was an error processing '#[foreign_key({})]': the entity type '{}' doesn't have all of these \
                 properties.",
                attribute.join(", "),
                dependent.type_name(entities)
            ))
        })?);
    }

    let is_convention = settings.foreign_key.is_none();
    let properties = match settings.foreign_key {
        Some(properties) => properties,
        None if is_directed => match find_by_name(entities, keys, dependent, principal) {
            Found::Properties(found) => found,
            Found::Identifying(found) if is_unique => found,
            _ => return Err(no_foreign_key(entities, keys, dependent, principal)),
        },
        None => {
            // The type that has the foreign key is the dependent one.
            let here = find_by_name(entities, keys, dependent, principal);
            let there = find_by_name(entities, keys, principal, dependent);
            let is_there = match (&here, &there) {
                (Found::Nothing, Found::Nothing) => return Err(no_foreign_key(entities, keys, dependent, principal)),
                (Found::Properties(_), Found::Properties(_)) | (Found::Identifying(_), Found::Identifying(_)) => {
                    // CoreStrings.AmbiguousOneToOneRelationship
                    return Err(Exception::invalid_operation(format!(
                        "The dependent side could not be determined for the one-to-one relationship between '{}' and \
                         '{}'. To identify the dependent side of the relationship, configure the foreign key property, \
                         with '#[foreign_key(...)]' or 'has_foreign_key'. See \
                         https://go.microsoft.com/fwlink/?LinkId=724062 for more details.",
                        principal.describe(entities),
                        dependent.describe(entities)
                    )));
                }
                (Found::Properties(_), _) | (_, Found::Nothing) => false,
                _ => true,
            };
            if is_there {
                (principal, dependent) = (dependent, principal);
            }
            match if is_there { there } else { here } {
                Found::Properties(found) | Found::Identifying(found) => found,
                Found::Nothing => unreachable!("handled above"),
            }
        }
    };

    for (end, other) in [(principal, dependent), (dependent, principal)] {
        if keys[end.entity].is_empty() {
            return Err(keyless_type(entities, end, other));
        }
    }
    if entities[principal.entity].ownership.is_some() {
        // CoreStrings.PrincipalOwnedType
        return Err(Exception::invalid_operation(format!(
            "The relationship from '{}' to '{}' is not supported because the owned entity type '{}' cannot be on the \
             principal side of a non-ownership relationship. Remove the relationship or configure the foreign key to be \
             on '{2}'.",
            dependent.describe(entities),
            principal.describe(entities),
            principal.type_name(entities)
        )));
    }
    check_types(entities, keys, dependent, principal, &properties)?;

    let is_required = settings.is_required.or_else(|| {
        // On a reference to the principal; a required dependent can't be
        // checked.
        dependent.definition(entities).is_some_and(|n| n.is_required).then_some(true)
    });
    let relationship = Relationship {
        principal,
        dependent,
        properties,
        is_unique,
        is_required,
        delete_behavior: settings.delete_behavior.or_else(|| navigations.iter().find_map(|n| n.delete_behavior)),
        constraint_name: settings.constraint_name,
        is_ownership: false,
    };
    Ok((relationship, is_convention))
}

pub(super) fn keyless_type(entities: &[EntityDraft], end: End, other: End) -> Exception {
    // CoreStrings.NavigationToKeylessType
    Exception::invalid_operation(format!(
        "The relationship between '{}' and '{}' cannot be added because '{}' is a keyless entity type. Navigations are \
         only possible between entity types with keys. For more information on keyless entity types, see \
         https://go.microsoft.com/fwlink/?linkid=2141943.",
        end.describe(entities),
        other.describe(entities),
        end.type_name(entities)
    ))
}

fn no_foreign_key(entities: &[EntityDraft], keys: &[Vec<usize>], dependent: End, principal: End) -> Exception {
    let principal_type = &entities[principal.entity].definition;
    let prefix = match dependent.definition(entities) {
        Some(navigation) => navigation.name.to_owned(),
        None => snake_case(principal.type_name(entities)),
    };
    let key = keys[principal.entity].iter().map(|p| &principal_type.properties[*p]);
    let suggestions: Vec<_> = key
        .clone()
        .map(|p| {
            let name = if key.len() == 1 { "id" } else { &*p.name };
            format!("{prefix}_{name}: {}", p.db_type.type_name())
        })
        .collect();
    Exception::invalid_operation(format!(
        "The relationship between '{}' and '{}' has no foreign key. Add the field '{}' to '{}', with 'Option<...>' if \
         the relationship is optional, or name the foreign key with '#[foreign_key(...)]' or 'has_foreign_key'.",
        principal.describe(entities),
        dependent.describe(entities),
        suggestions.join(", "),
        dependent.type_name(entities)
    ))
}

pub(super) fn snake_case(name: &str) -> String {
    let mut result = String::new();
    for (index, c) in name.char_indices() {
        if c.is_uppercase() && index > 0 {
            result.push('_');
        }
        result.extend(c.to_lowercase());
    }
    result
}

/// `ForeignKey.AreCompatible`
pub(super) fn check_types(
    entities: &[EntityDraft],
    keys: &[Vec<usize>],
    dependent: End,
    principal: End,
    properties: &[usize],
) -> Result<()> {
    let key = &keys[principal.entity];
    let types = |entity: usize, properties: &[usize]| -> Vec<_> {
        properties.iter().map(|p| entities[entity].definition.properties[*p].db_type).collect()
    };
    let is_repeated = properties.iter().collect::<HashSet<_>>().len() != properties.len();
    let problem = if key.len() != properties.len() || is_repeated {
        // CoreStrings.ForeignKeyCountMismatch
        "The number of properties specified for the foreign key"
    } else if types(dependent.entity, properties) != types(principal.entity, key) {
        // CoreStrings.ForeignKeyTypeMismatch
        "The types of the properties specified for the foreign key"
    } else {
        return Ok(());
    };
    Err(Exception::invalid_operation(format!(
        "{problem} {} on entity type '{}' do not match those of the principal key {} on entity type '{}'. Provide \
         properties that use the same types in the same order.",
        names(entities, dependent.entity, properties),
        dependent.type_name(entities),
        names(entities, principal.entity, key),
        principal.type_name(entities)
    )))
}

/// `ReferenceNavigationBuilder<T, P>`: a relationship that starts with
/// [`has_one`](super::EntityTypeBuilder::has_one). Say next what the other type
/// has.
#[derive(Debug)]
#[must_use = "call `with_many` or `with_one` to configure the relationship"]
pub struct ReferenceNavigationBuilder<'a, T, P> {
    model: &'a mut ModelBuilder,
    end: End,
    other: (usize, usize),
    _types: PhantomData<fn() -> (T, P)>,
}

impl<'a, T: Entity, P: Entity> ReferenceNavigationBuilder<'a, T, P> {
    pub(super) fn new(model: &'a mut ModelBuilder, entity: (usize, usize), navigation: Option<usize>) -> Self {
        const { assert!(!P::IS_OWNED, "configure a navigation to an owned type with `owns_one`") };
        let other = model.entity_index::<P>();
        Self { end: End::new(&model.entities, entity, navigation), model, other, _types: PhantomData }
    }

    /// `WithMany(b => b.Posts)`: a one-to-many relationship. `T` has the
    /// foreign key.
    pub fn with_many(
        self,
        navigation: impl FnOnce(P::Properties) -> NavigationExpression<P, Collection<T>>,
    ) -> RelationshipBuilder<'a, P, T> {
        const { assert!(!T::IS_OWNED, "only the owner can have a navigation to an owned type") };
        let navigation = navigation(P::properties()).index();
        self.many(Some(navigation))
    }

    /// `WithMany()`: the other type has no navigation back.
    pub fn with_many_without_navigation(self) -> RelationshipBuilder<'a, P, T> {
        self.many(None)
    }

    fn many(self, navigation: Option<usize>) -> RelationshipBuilder<'a, P, T> {
        let ends = [End::new(&self.model.entities, self.other, navigation), self.end];
        RelationshipBuilder { draft: self.model.relationship(ends, true, false), _types: PhantomData }
    }

    /// `WithOne(i => i.Blog)`: a one-to-one relationship. Say which type has
    /// the foreign key with
    /// [`has_foreign_key`](OneToOneBuilder::has_foreign_key).
    pub fn with_one(
        self,
        navigation: impl FnOnce(P::Properties) -> NavigationExpression<P, Reference<T>>,
    ) -> OneToOneBuilder<'a, T, P> {
        const { assert!(!T::IS_OWNED, "only the owner can have a navigation to an owned type") };
        let navigation = navigation(P::properties()).index();
        self.one(Some(navigation))
    }

    /// `WithOne()`: the other type has no navigation back.
    pub fn with_one_without_navigation(self) -> OneToOneBuilder<'a, T, P> {
        self.one(None)
    }

    fn one(self, navigation: Option<usize>) -> OneToOneBuilder<'a, T, P> {
        let ends = [self.end, End::new(&self.model.entities, self.other, navigation)];
        OneToOneBuilder { draft: self.model.relationship(ends, false, true), first: self.end, _types: PhantomData }
    }
}

/// `CollectionNavigationBuilder<T, D>`: a relationship that starts with
/// [`has_many`](super::EntityTypeBuilder::has_many). Say next what the other
/// type has.
#[derive(Debug)]
#[must_use = "call `with_one` to configure the relationship"]
pub struct CollectionNavigationBuilder<'a, T, D> {
    model: &'a mut ModelBuilder,
    end: End,
    other: (usize, usize),
    _types: PhantomData<fn() -> (T, D)>,
}

impl<'a, T: Entity, D: Entity> CollectionNavigationBuilder<'a, T, D> {
    pub(super) fn new(model: &'a mut ModelBuilder, entity: (usize, usize), navigation: Option<usize>) -> Self {
        const { assert!(!D::IS_OWNED, "configure a navigation to an owned type with `owns_many`") };
        let other = model.entity_index::<D>();
        Self { end: End::new(&model.entities, entity, navigation), model, other, _types: PhantomData }
    }

    /// `WithOne(p => p.Blog)`: a one-to-many relationship. `D` has the foreign
    /// key.
    pub fn with_one(
        self,
        navigation: impl FnOnce(D::Properties) -> NavigationExpression<D, Reference<T>>,
    ) -> RelationshipBuilder<'a, T, D> {
        let navigation = navigation(D::properties()).index();
        self.one(Some(navigation))
    }

    /// `WithOne()`: the other type has no navigation back.
    pub fn with_one_without_navigation(self) -> RelationshipBuilder<'a, T, D> {
        self.one(None)
    }

    fn one(self, navigation: Option<usize>) -> RelationshipBuilder<'a, T, D> {
        let ends = [self.end, End::new(&self.model.entities, self.other, navigation)];
        RelationshipBuilder { draft: self.model.relationship(ends, true, false), _types: PhantomData }
    }
}

/// `ReferenceCollectionBuilder<P, D>`: configures a one-to-many relationship
/// between the principal type `P` and the dependent type `D`, which has the
/// foreign key.
#[derive(Debug)]
pub struct RelationshipBuilder<'a, P, D> {
    draft: &'a mut RelationshipDraft,
    _types: PhantomData<fn() -> (P, D)>,
}

impl<P: Entity, D: Entity> RelationshipBuilder<'_, P, D> {
    /// `HasForeignKey(p => p.BlogId)`. Return a tuple for a composite key, in
    /// the order of the key it refers to.
    pub fn has_foreign_key<S: MemberSelection<D>>(&mut self, property: impl FnOnce(D::Properties) -> S) -> &mut Self {
        self.draft.settings.foreign_key = Some(property(D::properties()).indexes());
        self
    }

    /// `IsRequired(required)`: whether the foreign key rejects null.
    pub fn is_required(&mut self, required: bool) -> &mut Self {
        self.draft.settings.is_required = Some(required);
        self
    }

    /// `OnDelete(behavior)`: what happens to the dependent entities when the
    /// principal is deleted.
    pub fn on_delete(&mut self, behavior: DeleteBehavior) -> &mut Self {
        self.draft.settings.delete_behavior = Some(behavior);
        self
    }

    /// `HasConstraintName(name)`: the name of the constraint in the database.
    pub fn has_constraint_name(&mut self, name: impl Into<String>) -> &mut Self {
        self.draft.settings.constraint_name = Some(name.into());
        self
    }
}

/// `ReferenceReferenceBuilder<A, B>`: configures a one-to-one relationship.
#[derive(Debug)]
pub struct OneToOneBuilder<'a, A, B> {
    draft: &'a mut RelationshipDraft,
    first: End,
    _types: PhantomData<fn() -> (A, B)>,
}

impl<A: Entity, B: Entity> OneToOneBuilder<'_, A, B> {
    /// `HasForeignKey<A>(a => a.BId)`: the type that the relationship was
    /// started with has the foreign key.
    pub fn has_foreign_key<S: MemberSelection<A>>(&mut self, property: impl FnOnce(A::Properties) -> S) -> &mut Self {
        self.foreign_key(property(A::properties()).indexes(), true)
    }

    /// `HasForeignKey<B>(b => b.AId)`: the other type has the foreign key.
    pub fn has_foreign_key_on_other<S: MemberSelection<B>>(
        &mut self,
        property: impl FnOnce(B::Properties) -> S,
    ) -> &mut Self {
        self.foreign_key(property(B::properties()).indexes(), false)
    }

    fn foreign_key(&mut self, properties: Vec<usize>, is_first: bool) -> &mut Self {
        // The principal comes first.
        if (self.draft.ends[0] == self.first) == is_first {
            self.draft.ends.swap(0, 1);
        }
        self.draft.is_directed = true;
        self.draft.settings.foreign_key = Some(properties);
        self
    }

    /// `IsRequired(required)`: whether the foreign key rejects null.
    pub fn is_required(&mut self, required: bool) -> &mut Self {
        self.draft.settings.is_required = Some(required);
        self
    }

    /// `OnDelete(behavior)`: what happens to the dependent entity when the
    /// principal is deleted.
    pub fn on_delete(&mut self, behavior: DeleteBehavior) -> &mut Self {
        self.draft.settings.delete_behavior = Some(behavior);
        self
    }

    /// `HasConstraintName(name)`: the name of the constraint in the database.
    pub fn has_constraint_name(&mut self, name: impl Into<String>) -> &mut Self {
        self.draft.settings.constraint_name = Some(name.into());
        self
    }
}
