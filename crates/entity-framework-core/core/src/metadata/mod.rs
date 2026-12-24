//! `Microsoft.EntityFrameworkCore.Metadata`: the model, which says how entity
//! types map to tables.

mod builder;
mod definition;
mod model;

pub use builder::{EntityTypeBuilder, ModelBuilder, PropertyBuilder};
pub use definition::{EntityDefinition, PropertyDefinition};
pub use model::{EntityType, Model, Property, ValueGenerated};
