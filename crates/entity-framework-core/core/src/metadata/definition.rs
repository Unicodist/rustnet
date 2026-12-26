//! What `#[derive(Entity)]` knows about a type, before conventions and
//! `on_model_creating`.

use std::any::TypeId;
use std::borrow::Cow;

use rustnet_system::Result;

use crate::complex_type::{ComplexField, ComplexType};
use crate::entity::{DerivedEntity, Entity, Tracked};
use crate::metadata::{IndexDefinition, NavigationDefinition, ValueGenerated};
use crate::navigation::AnyTracked;
use crate::value::{DbType, DbValue, PropertyValue};

/// The description of an entity type by its attributes. `#[derive(Entity)]`
/// creates it; write one yourself only when implementing
/// [`Entity`](crate::Entity) by hand.
#[derive(Debug, Clone)]
pub struct EntityDefinition {
    pub(crate) name: &'static str,
    pub(crate) table: Option<&'static str>,
    pub(crate) schema: Option<&'static str>,
    pub(crate) is_keyless: bool,
    pub(crate) is_abstract: bool,
    pub(crate) properties: Vec<PropertyDefinition>,
    pub(crate) navigations: Vec<NavigationDefinition>,
    pub(crate) indexes: Vec<IndexDefinition>,
    /// The types that derive directly from this one.
    pub(crate) derived: Vec<TypeDefinition>,
}

/// A Rust type of an entity.
#[derive(Debug, Clone)]
pub(crate) struct TypeDefinition {
    pub(crate) type_id: TypeId,
    pub(crate) full_name: Cow<'static, str>,
    /// Creates an entity from the values of its properties.
    pub(crate) create: fn(&[DbValue]) -> Result<AnyTracked>,
    pub(crate) definition: fn() -> EntityDefinition,
}

impl TypeDefinition {
    pub(crate) fn new<T: Entity>() -> Self {
        Self {
            type_id: TypeId::of::<T>(),
            full_name: Cow::Borrowed(std::any::type_name::<T>()),
            create: |values| Ok(AnyTracked(Tracked::new(T::from_values(values)?).as_cell())),
            definition: T::definition,
        }
    }
}

impl EntityDefinition {
    /// A type with its name and its properties, in the order of their indexes.
    pub fn new(name: &'static str, properties: Vec<PropertyDefinition>) -> Self {
        Self {
            name,
            table: None,
            schema: None,
            is_keyless: false,
            is_abstract: false,
            properties,
            navigations: Vec::new(),
            indexes: Vec::new(),
            derived: Vec::new(),
        }
    }

    /// A field with `#[complex_property]`. Its properties come after those that
    /// are there already.
    pub fn complex_property<F: ComplexField>(mut self, name: &str) -> Self {
        add_complex_property::<F>(&mut self.properties, name);
        self
    }

    /// `[Table(name)]`
    pub fn table(mut self, name: &'static str) -> Self {
        self.table = Some(name);
        self
    }

    /// `[Table(Schema = name)]`
    pub fn schema(mut self, name: &'static str) -> Self {
        self.schema = Some(name);
        self
    }

    /// The navigations, in the order of their indexes.
    pub fn navigations(mut self, navigations: Vec<NavigationDefinition>) -> Self {
        self.navigations = navigations;
        self
    }

    /// `[Index(...)]`, one for each
    pub fn indexes(mut self, indexes: Vec<IndexDefinition>) -> Self {
        self.indexes = indexes;
        self
    }

    /// `[Keyless]`
    pub fn keyless(mut self) -> Self {
        self.is_keyless = true;
        self
    }

    /// `abstract class`: there are only entities of the derived types.
    pub fn is_abstract(mut self) -> Self {
        self.is_abstract = true;
        self
    }

    /// `D` derives from the type `T` that this describes.
    #[doc(hidden)]
    pub fn derived<T: Entity, D: DerivedEntity<Base = T>>(mut self) -> Self {
        self.derived.push(TypeDefinition::new::<D>());
        self
    }
}

/// The description of a [`ComplexType`](trait@crate::ComplexType) by its
/// attributes.
#[derive(Debug, Clone)]
pub struct ComplexTypeDefinition {
    properties: Vec<PropertyDefinition>,
}

impl ComplexTypeDefinition {
    /// A type with its properties, in the order of their indexes.
    pub fn new(properties: Vec<PropertyDefinition>) -> Self {
        Self { properties }
    }

    /// A field with `#[complex_property]`. Its properties come after those that
    /// are there already.
    pub fn complex_property<F: ComplexField>(mut self, name: &str) -> Self {
        add_complex_property::<F>(&mut self.properties, name);
        self
    }
}

fn add_complex_property<F: ComplexField>(properties: &mut Vec<PropertyDefinition>, name: &str) {
    let first = properties.len();
    properties.extend(F::Type::definition().properties.into_iter().map(|property| PropertyDefinition {
        name: Cow::Owned(format!("{name}.{}", property.name)),
        is_in_complex_type: true,
        null_markers: F::NULL_MARKER.into_iter().chain(property.null_markers).map(|marker| marker + first).collect(),
        ..property
    }));
}

/// The description of a property by its type and attributes.
#[derive(Debug, Clone)]
pub struct PropertyDefinition {
    /// The name of the field, or `address.city` in a complex property.
    pub(crate) name: Cow<'static, str>,
    pub(crate) is_in_complex_type: bool,
    /// For each complex property around this one that can be null, the property
    /// that is null if it is; the outermost first.
    pub(crate) null_markers: Vec<usize>,
    pub(crate) db_type: DbType,
    pub(crate) type_is_nullable: bool,
    /// The Rust type without `Option`.
    pub(crate) value_type: TypeId,
    pub(crate) is_enum: bool,
    pub(crate) sentinel: Option<DbValue>,
    /// `PropertyValue::unset_value`
    pub(crate) unset_value: fn() -> Option<DbValue>,
    pub(crate) is_key: bool,
    pub(crate) is_required: bool,
    pub(crate) column: Option<&'static str>,
    pub(crate) column_type: Option<&'static str>,
    pub(crate) max_length: Option<usize>,
    pub(crate) precision: Option<u32>,
    pub(crate) scale: Option<u32>,
    pub(crate) value_generated: Option<ValueGenerated>,
    pub(crate) is_concurrency_token: bool,
}

impl PropertyDefinition {
    /// A property of type `T`.
    pub fn new<T: PropertyValue>(name: &'static str) -> Self {
        Self {
            name: Cow::Borrowed(name),
            is_in_complex_type: false,
            null_markers: Vec::new(),
            db_type: T::DB_TYPE,
            type_is_nullable: T::IS_NULLABLE,
            value_type: T::non_null_type(),
            is_enum: T::IS_ENUM,
            sentinel: T::sentinel(),
            unset_value: T::unset_value,
            is_key: false,
            is_required: false,
            column: None,
            column_type: None,
            max_length: None,
            precision: None,
            scale: None,
            value_generated: None,
            is_concurrency_token: false,
        }
    }

    /// `[Key]`
    pub fn key(mut self) -> Self {
        self.is_key = true;
        self
    }

    /// `[Required]`
    pub fn required(mut self) -> Self {
        self.is_required = true;
        self
    }

    /// `[Column(name)]`
    pub fn column(mut self, name: &'static str) -> Self {
        self.column = Some(name);
        self
    }

    /// `[Column(TypeName = name)]`
    pub fn column_type(mut self, name: &'static str) -> Self {
        self.column_type = Some(name);
        self
    }

    /// `[MaxLength(length)]`
    pub fn max_length(mut self, length: usize) -> Self {
        self.max_length = Some(length);
        self
    }

    /// `[Precision(precision)]`
    pub fn precision(mut self, precision: u32) -> Self {
        self.precision = Some(precision);
        self
    }

    /// `[Precision(precision, scale)]`
    pub fn precision_and_scale(mut self, precision: u32, scale: u32) -> Self {
        self.scale = Some(scale);
        self.precision(precision)
    }

    /// `[DatabaseGenerated(...)]`
    pub fn value_generated(mut self, value: ValueGenerated) -> Self {
        self.value_generated = Some(value);
        self
    }

    /// `[ConcurrencyCheck]`
    pub fn concurrency_check(mut self) -> Self {
        self.is_concurrency_token = true;
        self
    }

    /// `[Timestamp]`: a concurrency token that the database changes on every
    /// write.
    pub fn timestamp(self) -> Self {
        self.concurrency_check().value_generated(ValueGenerated::OnAddOrUpdate)
    }
}
