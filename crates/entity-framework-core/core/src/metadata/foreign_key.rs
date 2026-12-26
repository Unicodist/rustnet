//! `IForeignKey` and `INavigation`.

use std::fmt;
use std::ops::Range;
use std::sync::Arc;

use super::EntityType;

/// `DeleteBehavior`: what happens to the dependent entities, such as the posts
/// of a blog, when their principal entity is deleted or the relationship to it
/// ends.
///
/// The context does it to the entities that it tracks, and most behaviors make
/// the database do the same to all others.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DeleteBehavior {
    /// The foreign key of tracked entities becomes null. The database refuses
    /// to delete an entity that others refer to. The default for a foreign key
    /// that can be null.
    ClientSetNull,
    /// Like `ClientSetNull`; the database has `ON DELETE RESTRICT`.
    Restrict,
    /// The foreign key becomes null, also in the database.
    SetNull,
    /// The dependent entities are deleted too, also by the database. The
    /// default for a foreign key that can't be null.
    Cascade,
    /// Tracked entities are deleted too. The database refuses to delete an
    /// entity that others refer to.
    ClientCascade,
    /// Like `ClientSetNull`.
    NoAction,
    /// Nothing happens to tracked entities, and the database refuses to delete
    /// an entity that others refer to.
    ClientNoAction,
}

impl DeleteBehavior {
    /// Whether tracked dependent entities are deleted with their principal.
    pub(crate) fn is_cascade(self) -> bool {
        matches!(self, Self::Cascade | Self::ClientCascade)
    }
}

/// `IForeignKey`: a relationship between two entity types. The *dependent* type
/// has the foreign key, and the *principal* type the key that it refers to.
#[derive(Debug)]
pub struct ForeignKey {
    /// The position in the model.
    pub(crate) index: usize,
    /// The position among the foreign keys of the dependent type.
    pub(crate) position: usize,
    /// The type at the top of the dependent one's hierarchy.
    pub(crate) dependent: usize,
    pub(crate) principal: usize,
    /// The types themselves.
    pub(crate) dependent_type: usize,
    pub(crate) principal_type: usize,
    /// The types of the hierarchies that can be the dependent and the principal:
    /// the ones above, and those that derive from them.
    pub(crate) dependent_types: Range<usize>,
    pub(crate) principal_types: Range<usize>,
    /// In the order of the principal key.
    pub(crate) properties: Vec<usize>,
    pub(crate) principal_properties: Vec<usize>,
    pub(crate) is_unique: bool,
    pub(crate) is_required: bool,
    pub(crate) is_ownership: bool,
    pub(crate) delete_behavior: DeleteBehavior,
    pub(crate) dependent_navigation: Option<usize>,
    pub(crate) principal_navigation: Option<usize>,
    pub(crate) constraint_name: Option<String>,
}

impl ForeignKey {
    /// `DeclaringEntityType`: the position of the dependent type in
    /// [`Model::entity_types`](super::Model::entity_types).
    pub fn declaring_entity_type(&self) -> usize {
        self.dependent_type
    }

    /// `PrincipalEntityType`: the position of the principal type in
    /// [`Model::entity_types`](super::Model::entity_types).
    pub fn principal_entity_type(&self) -> usize {
        self.principal_type
    }

    /// Whether entities of the type have the foreign key. Another type of the
    /// hierarchy can have it.
    pub(crate) fn has_dependent(&self, entity_type: &EntityType) -> bool {
        entity_type.root == self.dependent && self.dependent_types.contains(&entity_type.ordinal)
    }

    /// Whether the foreign key can refer to entities of the type.
    pub(crate) fn has_principal(&self, entity_type: &EntityType) -> bool {
        entity_type.root == self.principal && self.principal_types.contains(&entity_type.ordinal)
    }

    /// `Properties`: the indexes of the properties of the dependent type, in
    /// the order of the principal key.
    pub fn properties(&self) -> &[usize] {
        &self.properties
    }

    /// `PrincipalKey.Properties`: the indexes of the properties of the
    /// principal type.
    pub fn principal_properties(&self) -> &[usize] {
        &self.principal_properties
    }

    /// `IsUnique`: whether it is a one-to-one relationship.
    pub fn is_unique(&self) -> bool {
        self.is_unique
    }

    /// `IsRequired`: whether the foreign key can't be null.
    pub fn is_required(&self) -> bool {
        self.is_required
    }

    /// `IsOwnership`: whether the dependent type is
    /// [owned](trait@crate::Entity#owned-types) by the principal type.
    pub fn is_ownership(&self) -> bool {
        self.is_ownership
    }

    /// `DeleteBehavior`
    pub fn delete_behavior(&self) -> DeleteBehavior {
        self.delete_behavior
    }

    /// `DependentToPrincipal`: the position of the navigation such as
    /// `post.blog` among those of the dependent type.
    pub fn dependent_to_principal(&self) -> Option<usize> {
        self.dependent_navigation
    }

    /// `PrincipalToDependent`: the position of the navigation such as
    /// `blog.posts` among those of the principal type.
    pub fn principal_to_dependent(&self) -> Option<usize> {
        self.principal_navigation
    }

    /// The name set with `has_constraint_name`.
    pub fn constraint_name(&self) -> Option<&str> {
        self.constraint_name.as_deref()
    }
}

/// `INavigation`: a navigation and the foreign key it follows.
#[derive(Clone)]
pub struct Navigation {
    pub(crate) name: &'static str,
    pub(crate) index: usize,
    pub(crate) is_collection: bool,
    pub(crate) is_on_dependent: bool,
    pub(crate) foreign_key: Arc<ForeignKey>,
}

impl Navigation {
    /// `Name`: the name of the field.
    pub fn name(&self) -> &str {
        self.name
    }

    /// The positions in the hierarchy of the types that have the navigation.
    pub(crate) fn owners(&self) -> &Range<usize> {
        if self.is_on_dependent { &self.foreign_key.dependent_types } else { &self.foreign_key.principal_types }
    }

    /// The position among the navigations of the type.
    pub fn index(&self) -> usize {
        self.index
    }

    /// `IsCollection`
    pub fn is_collection(&self) -> bool {
        self.is_collection
    }

    /// Whether the entities on the other side are owned by the ones that have the
    /// navigation.
    pub fn is_owned(&self) -> bool {
        self.foreign_key.is_ownership && !self.is_on_dependent
    }

    /// `IsOnDependent`: whether the type of the navigation has the foreign key.
    pub fn is_on_dependent(&self) -> bool {
        self.is_on_dependent
    }

    /// `ForeignKey`
    pub fn foreign_key(&self) -> &Arc<ForeignKey> {
        &self.foreign_key
    }

    /// `TargetEntityType`: the position in
    /// [`Model::entity_types`](super::Model::entity_types).
    pub fn target_entity_type(&self) -> usize {
        if self.is_on_dependent { self.foreign_key.principal_type } else { self.foreign_key.dependent_type }
    }

    /// `Inverse`: the position of the navigation in the other direction among
    /// those of the target type.
    pub fn inverse(&self) -> Option<usize> {
        if self.is_on_dependent { self.foreign_key.principal_navigation } else { self.foreign_key.dependent_navigation }
    }
}

impl fmt::Debug for Navigation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Navigation")
            .field("name", &self.name)
            .field("is_collection", &self.is_collection)
            .field("is_on_dependent", &self.is_on_dependent)
            .finish_non_exhaustive()
    }
}
