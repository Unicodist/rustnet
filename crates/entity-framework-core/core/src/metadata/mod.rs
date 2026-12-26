//! `Microsoft.EntityFrameworkCore.Metadata`: the model, which says how entity
//! types map to tables.

mod builder;
mod definition;
mod foreign_key;
mod hierarchy;
mod index;
mod model;
mod ownership;
mod query_filter;
mod relationships;

pub use crate::navigation::NavigationDefinition;
pub use builder::{
    ComplexPropertyBuilder, EntityTypeBuilder, ModelBuilder, PropertiesConfigurationBuilder, PropertyBuilder,
};
pub use definition::{ComplexTypeDefinition, EntityDefinition, PropertyDefinition};
pub use foreign_key::{DeleteBehavior, ForeignKey, Navigation};
pub use hierarchy::DiscriminatorBuilder;
pub(crate) use hierarchy::Hierarchy;
pub use index::{Index, IndexBuilder, IndexDefinition};
pub(crate) use model::storing_error;
pub use model::{EntityType, Model, Property, ValueGenerated};
pub use ownership::{OwnedNavigationBuilder, OwnershipBuilder};
pub use query_filter::QueryFilter;
pub use relationships::{
    CollectionNavigationBuilder, OneToOneBuilder, ReferenceNavigationBuilder, RelationshipBuilder,
};
