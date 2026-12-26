//! Complex types: structs without a key, whose values are in the table of the
//! entity that has them.

use rustnet_system::Result;

use crate::metadata::ComplexTypeDefinition;
use crate::property_set::PropertySet;
use crate::query::{ExpressionNode, OptionalComplexExpressions, QueryElement, QueryResult};
use crate::value::DbValue;

/// A struct with `#[derive(ComplexType)]`: a part of an entity that has no key
/// of its own, such as an address. This is .NET's `[ComplexType]`.
///
/// An entity has it in a field with `#[complex_property]`, and its values are
/// columns of the table of the entity:
///
/// ```
/// use rustnet_entity_framework_core::*;
/// use rustnet_system::Result;
///
/// #[derive(ComplexType, Debug, Clone, PartialEq)]
/// struct Address {
///     #[max_length(200)]
///     street: String,
///     city: String,
///     post_code: Option<String>,
/// }
///
/// #[derive(Entity)]
/// struct Order {
///     id: i32,
///     #[complex_property]
///     shipping_address: Address, // columns `shipping_address_street`, `shipping_address_city`, ...
///     #[complex_property]
///     billing_address: Option<Address>, // all its columns can be null
/// }
///
/// #[derive(DbContext)]
/// struct Shop {
///     context: DbContext,
///     orders: DbSet<Order>,
/// }
///
/// async fn example(shop: &Shop) -> Result<()> {
///     let address = Address { street: "1 Main St".into(), city: "Pokhara".into(), post_code: None };
///     shop.orders.add(Order { id: 0, shipping_address: address.clone(), billing_address: None })?;
///     shop.save_changes_async().await?;
///
///     // Its properties can be used in every query, and the value as a whole.
///     let local = shop.orders.where_(|o| o.shipping_address.city.eq("Pokhara")).to_list_async().await?;
///     let same = shop.orders.where_(|o| o.shipping_address.eq(&address)).to_list_async().await?;
///     let addresses: Vec<Address> = shop.orders.select(|o| o.shipping_address).to_array_async().await?;
///     # let _ = (same, addresses);
///
///     // Writes only the column that has changed.
///     for order in local {
///         order.write().shipping_address.post_code = Some("33700".into());
///     }
///     shop.save_changes_async().await?;
///     Ok(())
/// }
/// ```
///
/// | .NET | rustnet |
/// |---|---|
/// | `[ComplexType] class Address` | `#[derive(ComplexType)]` |
/// | `required Address Address`, `.ComplexProperty(o => o.Address)` | `#[complex_property] address: Address` |
/// | `Address? Address` | `#[complex_property] address: Option<Address>` |
/// | `.OwnsOne(o => o.Address)` in the same table | the same: the columns are those that `OwnsOne` has |
/// | `.ComplexProperty(o => o.Address, a => a.Property(a => a.City).HasMaxLength(50))` | [`.complex_property(\|o\| o.address).property(\|a\| a.city).has_max_length(50)`](crate::metadata::EntityTypeBuilder::complex_property) |
/// | `.Where(o => o.Address.City == "Pokhara")` | `.where_(\|o\| o.address.city.eq("Pokhara"))` |
/// | `.Where(o => o.Address == address)`, `!=` | `.where_(\|o\| o.address.eq(&address))`, `ne`: whether all values are equal |
/// | `.Where(o => o.Address == null)` | `.where_(\|o\| o.address.is_null())`, for an `Option` |
/// | `.Select(o => o.Address)` | `.select(\|o\| o.address)` |
/// | `.Select(o => o.Address!.City)` for an optional one | [`.select(\|o\| o.address.map(\|a\| a.city))`](OptionalComplexExpressions::map), an `Option` |
/// | `s.SetProperty(o => o.Address, address)` | [`s.set_complex_property(\|o\| o.address, &address)`](crate::UpdateSettersBuilder::set_complex_property) |
/// | `entry.ComplexProperty(o => o.Address)` | [`entry.complex_property(\|o\| o.address)`](crate::change_tracking::EntityEntry::complex_property) |
///
/// The fields can have the types and attributes that those of an entity have,
/// but not `#[key]`, and there are no navigations. A field with
/// `#[complex_property]` makes the types nest.
///
/// Good to know:
///
/// - The name of a column has those of all fields on the way to it:
///   `shipping_address_city`. A name in `#[column("...")]` is used as it is, so a
///   type with one can only be used once in an entity. Use
///   [`has_column_name`](crate::metadata::PropertyBuilder::has_column_name) for
///   the others.
/// - For an `Option`, the first field of the complex type that isn't an `Option`
///   itself says whether there is a value: it is null in the table if there is
///   none. A type without such a field can't be optional. Put new ones after it,
///   because the rows that are there have no value for them.
/// - In an `Option`, all columns can be null, also those of `#[required]` fields.
///   Saving checks these instead. The database can only generate default values
///   there, so `#[timestamp]` and numbers from `#[database_generated(identity)]`
///   are errors.
/// - Two entities never share a value. .NET shares the object if both refer to
///   it; here, a struct belongs to the one that has it.
/// - A complex type can't be part of a key or a foreign key.
/// - Lists of complex types, and complex types in a JSON column, are not
///   supported yet.
///
/// ```compile_fail
/// # use rustnet_entity_framework_core::*;
/// #[derive(ComplexType)]
/// struct Address { #[key] id: i32 } // error: a complex type has no key
/// ```
///
/// ```compile_fail
/// # use rustnet_entity_framework_core::*;
/// #[derive(ComplexType)]
/// struct Address { city: String }
/// #[derive(Entity)]
/// struct Order { id: i32, address: Address } // error: the field needs `#[complex_property]`
/// ```
///
/// ```compile_fail
/// # use rustnet_entity_framework_core::*;
/// #[derive(ComplexType)]
/// struct Note { text: Option<String> }
/// #[derive(Entity)]
/// struct Order { id: i32, #[complex_property] note: Option<Note> } // error: a row can't say whether there is one
/// # ModelBuilder::new().entity::<Order>();
/// ```
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a complex type",
    note = "add `#[derive(ComplexType)]` to `{Self}`"
)]
pub trait ComplexType: QueryResult<TrackedResult = Self, UntrackedResult = Self> + Send + Sync {
    /// How many columns a value has, with those of complex types in it.
    #[doc(hidden)]
    const COUNT: usize;

    /// The first property that a value always has.
    #[doc(hidden)]
    const MARKER: Option<usize>;

    /// What the attributes say about the type.
    fn definition() -> ComplexTypeDefinition;

    /// The value of the property at `index`.
    fn get_value(&self, index: usize) -> DbValue;

    /// Sets all properties.
    fn set_values(&mut self, values: &[DbValue]) -> Result<()>;

    /// Creates a value from those of its properties, in order.
    fn from_values(values: &[DbValue]) -> Result<Self>;

    /// Adds the properties that differ from the original values of the entity to
    /// `changed`. Those of this value start at `first`.
    #[doc(hidden)]
    fn detect_changes(&self, original: &[DbValue], first: usize, changed: &mut PropertySet);

    /// Adds a constant for each property, which are null without a value.
    #[doc(hidden)]
    fn append_constants(value: Option<&Self>, nodes: &mut Vec<ExpressionNode>);
}

/// The type of a field with `#[complex_property]`: a [`ComplexType`] or an
/// `Option` of one.
pub trait ComplexField: Sized + Send + Sync + 'static {
    /// The type without `Option`.
    type Type: ComplexType;

    /// What lambdas get for the field.
    type Expressions<S>: Copy;

    /// The property that is null if there is no value. `None` if there always is
    /// one.
    #[doc(hidden)]
    const NULL_MARKER: Option<usize>;

    #[doc(hidden)]
    fn expressions<S>(first: usize) -> Self::Expressions<S>;
    #[doc(hidden)]
    fn get_value(&self, index: usize) -> DbValue;
    #[doc(hidden)]
    fn set_values(&mut self, values: &[DbValue]) -> Result<()>;
    #[doc(hidden)]
    fn from_values(values: &[DbValue]) -> Result<Self>;
    #[doc(hidden)]
    fn detect_changes(&self, original: &[DbValue], first: usize, changed: &mut PropertySet);
    #[doc(hidden)]
    fn append_constants(value: Option<&Self>, nodes: &mut Vec<ExpressionNode>);
}

impl<T: ComplexType> ComplexField for T {
    type Type = T;
    type Expressions<S> = <T as QueryElement>::Expressions<S>;

    const NULL_MARKER: Option<usize> = None;

    fn expressions<S>(mut first: usize) -> Self::Expressions<S> {
        <T as QueryElement>::expressions(&mut first)
    }

    fn get_value(&self, index: usize) -> DbValue {
        ComplexType::get_value(self, index)
    }

    fn set_values(&mut self, values: &[DbValue]) -> Result<()> {
        ComplexType::set_values(self, values)
    }

    fn from_values(values: &[DbValue]) -> Result<Self> {
        ComplexType::from_values(values)
    }

    fn detect_changes(&self, original: &[DbValue], first: usize, changed: &mut PropertySet) {
        ComplexType::detect_changes(self, original, first, changed);
    }

    fn append_constants(value: Option<&Self>, nodes: &mut Vec<ExpressionNode>) {
        <T as ComplexType>::append_constants(value, nodes);
    }
}

/// The position of the property that says whether an `Option<T>` has a value.
pub(crate) struct Marker<T>(std::marker::PhantomData<T>);

impl<T: ComplexType> Marker<T> {
    pub(crate) const INDEX: usize = match T::MARKER {
        Some(index) => index,
        // RelationalStrings.ComplexPropertyOptionalTableSharing
        None => panic!(
            "a complex property can only be an `Option` if its type has at least one field that isn't an `Option` \
             itself, to tell null from a value whose fields are all null"
        ),
    };
}

impl<T: ComplexType> ComplexField for Option<T> {
    type Type = T;
    type Expressions<S> = OptionalComplexExpressions<S, T>;

    const NULL_MARKER: Option<usize> = Some(Marker::<T>::INDEX);

    fn expressions<S>(first: usize) -> Self::Expressions<S> {
        OptionalComplexExpressions::new(first)
    }

    fn get_value(&self, index: usize) -> DbValue {
        self.as_ref().map_or(DbValue::Null, |value| value.get_value(index))
    }

    fn set_values(&mut self, values: &[DbValue]) -> Result<()> {
        match self {
            Some(value) if !values[Marker::<T>::INDEX].is_null() => value.set_values(values)?,
            _ => *self = <Self as ComplexField>::from_values(values)?,
        }
        Ok(())
    }

    fn from_values(values: &[DbValue]) -> Result<Self> {
        if values[Marker::<T>::INDEX].is_null() { Ok(None) } else { T::from_values(values).map(Some) }
    }

    fn detect_changes(&self, original: &[DbValue], first: usize, changed: &mut PropertySet) {
        match self {
            Some(value) => value.detect_changes(original, first, changed),
            // Other columns can have a value even so, such as a default one.
            None if original[first + Marker::<T>::INDEX].is_null() => {}
            None => (first..first + T::COUNT).filter(|i| !original[*i].is_null()).for_each(|i| changed.insert(i)),
        }
    }

    fn append_constants(value: Option<&Self>, nodes: &mut Vec<ExpressionNode>) {
        T::append_constants(value.and_then(Option::as_ref), nodes);
    }
}

/// The position in a complex property that starts at `first`, if `index` is one
/// of its columns; used by the derives.
#[doc(hidden)]
#[inline]
pub fn position_in<F: ComplexField>(index: usize, first: usize) -> Option<usize> {
    index.checked_sub(first).filter(|i| *i < F::Type::COUNT)
}

/// Reads a complex property while an entity is created; used by the derives.
#[doc(hidden)]
pub fn read_complex<F: ComplexField>(values: &[DbValue], first: usize) -> Result<F> {
    F::from_values(&values[first..first + F::Type::COUNT])
}

/// The first property of a complex type that always has a value; used by the
/// derive.
#[doc(hidden)]
pub const fn first_required(is_nullable: &[bool]) -> Option<usize> {
    let mut index = 0;
    while index < is_nullable.len() {
        if !is_nullable[index] {
            return Some(index);
        }
        index += 1;
    }
    None
}
