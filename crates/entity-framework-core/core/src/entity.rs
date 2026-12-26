//! The `Entity` trait and tracked instances.

use std::any::{Any, TypeId};
use std::fmt;
use std::ops::Range;
use std::sync::{Arc, Weak};
use std::time::Duration;

use hashbrown::HashSet;
use parking_lot::{MappedRwLockReadGuard, MappedRwLockWriteGuard, RwLock, RwLockReadGuard, RwLockWriteGuard};
use rustnet_system::{Exception, Result};

use crate::complex_type::{ComplexField, ComplexType};
use crate::metadata::EntityDefinition;
use crate::navigation::{AnyTracked, LinkChange, NavigationValue, NoNavigation, Snapshot};
use crate::property_set::PropertySet;
use crate::query::{MemberExpression, QueryResult};
use crate::value::{DbValue, PropertyValue};

/// A type that maps to a table: a plain struct with `#[derive(Entity)]`.
///
/// ```
/// use rustnet_entity_framework_core::Entity;
///
/// #[derive(Entity, Default)]
/// struct Blog {
///     blog_id: i32, // the key, by convention
///     #[max_length(200)]
///     url: String,
///     rating: Option<i32>, // nullable
/// }
/// ```
///
/// The attributes are those of `System.ComponentModel.DataAnnotations`:
///
/// | .NET | rustnet |
/// |---|---|
/// | `[Table("blogs", Schema = "web")]` | `#[table("blogs", schema = "web")]` on the struct |
/// | `[Key]` | `#[key]`, on several fields for a composite key |
/// | `[Column("blog_url", TypeName = "varchar(200)")]` | `#[column("blog_url", type_name = "varchar(200)")]` |
/// | `[Required]` | `#[required]`, on an `Option` that must have a value when it is saved |
/// | `[MaxLength(200)]` | `#[max_length(200)]` |
/// | `[Precision(18, 2)]` | `#[precision(18, 2)]`, above all for a `Decimal` |
/// | `[Keyless]` | `#[keyless]` on the struct: its rows can only be read |
/// | `[Index("Url", IsUnique = true)]` | `#[index(url, is_unique = true)]` on the struct; also `name = "..."`, `is_descending(true, false)` and `all_descending = true` |
/// | `[NotMapped]` | `#[not_mapped]`; the field gets its `Default` when an entity is read |
/// | `[ComplexType]`, `.ComplexProperty(o => o.Address)` | `#[complex_property]` on a field whose type has [`#[derive(ComplexType)]`](trait@crate::ComplexType) |
/// | `[Owned]` | `#[owned]` on the struct: its values are a part of another entity; see [Owned types](#owned-types) |
/// | `[DatabaseGenerated(DatabaseGeneratedOption.Identity)]` | `#[database_generated(identity)]`, `(computed)` or `(none)` |
/// | `[ConcurrencyCheck]` | `#[concurrency_check]` |
/// | `[Timestamp]` | `#[timestamp]` |
/// | `class Cat : Animal` | `#[base] animal: Animal` in `Cat`, and `#[derived(Cat)]` on `Animal`; see [Inheritance](#inheritance) |
/// | `abstract class Animal` | `#[entity(abstract)]` on the struct |
///
/// and on a navigation, a field of type [`Reference<T>`](crate::Reference) or
/// [`Collection<T>`](crate::Collection):
///
/// | .NET | rustnet |
/// |---|---|
/// | `[ForeignKey("BlogId")]` | `#[foreign_key(blog_id)]`, with commas for a composite key |
/// | `[InverseProperty("Posts")]` | `#[inverse_property(posts)]` |
/// | `[DeleteBehavior(DeleteBehavior.Restrict)]` | `#[delete_behavior(Restrict)]` |
/// | `[Required]` | `#[required]` |
/// | `[NotMapped]` | `#[not_mapped]` |
///
/// ```compile_fail
/// # use rustnet_entity_framework_core::Entity;
/// #[derive(Entity)]
/// #[keyless]
/// struct Total { #[key] id: i32 } // error: a `#[keyless]` entity can't have a key
/// ```
///
/// A struct can have several `#[index(...)]`. If two of them start with the same
/// column, Clippy takes them for duplicates; `#[allow(clippy::duplicated_attributes)]`
/// on the struct tells it that they aren't.
///
/// A property named `id` or `{type}_id` is the key when no field has `#[key]`.
///
/// # Inheritance
///
/// A struct that derives from another one has it as a field with `#[base]`, and
/// the base type lists the types that derive from it. This is C#'s
/// `class Cat : Animal`:
///
/// ```
/// use rustnet_entity_framework_core::*;
/// use rustnet_system::Result;
///
/// #[derive(Entity, Default)]
/// #[derived(Cat, Dog)]
/// struct Animal {
///     id: i32,
///     name: String,
/// }
///
/// #[derive(Entity, Default)]
/// struct Cat {
///     #[base]
///     animal: Animal,
///     lives: i32,
/// }
///
/// #[derive(Entity, Default)]
/// struct Dog {
///     #[base]
///     animal: Animal,
///     breed: String,
/// }
///
/// #[derive(DbContext)]
/// struct Zoo {
///     context: DbContext,
///     animals: DbSet<Animal>,
/// }
///
/// async fn example(zoo: &Zoo) -> Result<()> {
///     // `new Cat { Name = "Tom", Lives = 9 }`
///     zoo.animals.add(Cat { animal: Animal { name: "Tom".into(), ..Default::default() }, lives: 9 })?;
///     zoo.save_changes_async().await?;
///
///     // Every entity has its own type.
///     for animal in zoo.animals.to_list_async().await? {
///         if let Some(cat) = animal.downcast::<Cat>() {
///             cat.write().lives -= 1;
///             println!("{} has {} lives", cat.read().name, cat.read().lives);
///         }
///     }
///
///     // Only the rows of one type, or a condition on it.
///     let dogs = zoo.animals.of_type::<Dog>().where_(|d| d.breed.eq("Poodle")).to_list_async().await?;
///     let count = zoo.animals.count_where_async(|a| a.is::<Dog>() | a.cast::<Cat>().lives.gt(3)).await?;
///     # let _ = (dogs, count);
///     Ok(())
/// }
/// ```
///
/// | .NET | rustnet |
/// |---|---|
/// | `cat.Name` | `cat.name`: a derived struct has the fields and methods of its base through `Deref` |
/// | `animal is Cat`, `animal as Cat`, `(Animal)cat` | [`animal.is::<Cat>()`](Tracked::is), [`animal.downcast::<Cat>()`](Tracked::downcast), [`cat.upcast::<Animal>()`](Tracked::upcast) of a [`Tracked`] |
/// | `db.Animals.OfType<Cat>()` | [`db.animals.of_type::<Cat>()`](crate::Queryable::of_type), or a `DbSet<Cat>` |
/// | `.Where(a => a is Cat)` | `.where_(\|a\| a.is::<Cat>())` |
/// | `.Where(a => ((Cat)a).Lives > 3)` | `.where_(\|a\| a.cast::<Cat>().lives.gt(3))`; null where the row has no such column |
/// | `.Select(a => a as Cat)` | `.select(\|a\| a.as_type::<Cat>())`, an `Option<Cat>` |
/// | `.HasDiscriminator<int>("kind").HasValue<Cat>(1)` | [`.has_discriminator::<i32>("kind").has_value::<Cat>(1)`](crate::metadata::EntityTypeBuilder::has_discriminator) |
///
/// All types of a hierarchy are in one table (table per hierarchy, the default
/// of .NET). The column `discriminator` has the name of the type; a `String`
/// field of the root with this name gets the value too. The columns of a derived
/// type can be null, because the rows of other types have no value there. If two
/// types have a property of the same name, the second one gets the column
/// `{type}_{name}`; give both the same `#[column("...")]` to share one.
///
/// Good to know:
///
/// - A type that derives from a derived type works the same way, and a
///   relationship can start or end at any type of a hierarchy.
/// - The key, the table and `#[keyless]` belong to the type at the top. All
///   types that it lists are part of the model, without a `DbSet` of their own.
/// - `as_no_tracking()` returns plain values, so a query for `Animal`s returns
///   only what every animal has. Use `of_type` or `as_type` for the rest. The
///   entities of a query with tracking are complete.
/// - `cast` reads the column and doesn't test the type, as in .NET. If the column
///   is shared with another type, or has a default value in the database, it can
///   have a value for other rows as well: add `a.is::<Cat>() &`.
/// - A bulk update that sets a property of `Cat` should be one of
///   `of_type::<Cat>()`; else it also writes to the rows of other animals.
/// - Tables per type (TPT) and per concrete type (TPC) are not supported yet.
///
/// ```compile_fail
/// # use rustnet_entity_framework_core::Entity;
/// #[derive(Entity)]
/// struct Animal { id: i32 }
/// #[derive(Entity)]
/// struct Cat { #[base] animal: Animal } // error: `Animal` doesn't know that `Cat` derives from it
/// ```
///
/// ```compile_fail
/// # use rustnet_entity_framework_core::Entity;
/// #[derive(Entity)]
/// #[derived(Cat)]
/// struct Animal { id: i32 }
/// #[derive(Entity)]
/// struct Cat { #[base] animal: Animal, #[key] number: i32 } // error: `#[key]` belongs on `Animal`
/// ```
///
/// ```compile_fail
/// # use rustnet_entity_framework_core::*;
/// # #[derive(Entity)]
/// # #[derived(Cat)]
/// # struct Animal { id: i32 }
/// # #[derive(Entity)]
/// # struct Cat { #[base] animal: Animal }
/// # fn example(cats: &DbSet<Cat>, animal: Animal) {
/// cats.add(animal); // error: the entity doesn't derive from this type
/// # }
/// # let _ = example as fn(_, _); // so that the function is compiled to the end
/// ```
///
/// # Owned types
///
/// An entity type with `#[owned]` is a part of the entity that has it in a
/// navigation. It has no `DbSet`; it is read, saved and deleted with its owner:
///
/// ```
/// use rustnet_entity_framework_core::*;
/// use rustnet_system::Result;
///
/// #[derive(Entity, Default)]
/// #[owned]
/// struct OrderLine {
///     product: String,
///     quantity: i32,
/// }
///
/// #[derive(Entity, Default)]
/// #[owned]
/// #[table("shipping_addresses")]
/// struct Address {
///     street: String,
///     city: String,
/// }
///
/// #[derive(Entity, Default)]
/// struct Order {
///     id: i32,
///     shipping: Reference<Address>,
///     lines: Collection<OrderLine>, // in the table `orders_lines`
/// }
///
/// #[derive(DbContext)]
/// struct Shop {
///     context: DbContext,
///     orders: DbSet<Order>,
/// }
///
/// async fn example(shop: &Shop) -> Result<()> {
///     let mut order = Order::default();
///     order.shipping.set(Address { street: "Main Road 1".into(), city: "Pokhara".into() });
///     order.lines.add(OrderLine { product: "Tea".into(), quantity: 2 });
///     shop.orders.add(order)?;
///     shop.save_changes_async().await?;
///
///     // Without `include`: an order always comes with all of its parts.
///     let order = shop.orders.first_async().await?;
///     println!("{} lines", order.read().lines.len());
///     order.write().lines.clear();
///     shop.save_changes_async().await?; // deletes their rows
///
///     // Values of the parts, for all orders.
///     let sold = shop.orders.select_many(|o| o.lines).sum_async(|l| l.quantity).await?;
///     # let _ = sold;
///     Ok(())
/// }
/// ```
///
/// | .NET | rustnet |
/// |---|---|
/// | `[Owned]` | `#[owned]`, which is always needed |
/// | `.OwnsMany(o => o.Lines, l => ...)` | [`.owns_many_with(\|o\| o.lines, \|l\| ...)`](crate::metadata::EntityTypeBuilder::owns_many_with), only for what isn't found by convention |
/// | `.OwnsOne(o => o.Shipping, s => s.ToTable("addresses"))` | [`.owns_one(\|o\| o.shipping).to_table("addresses")`](crate::metadata::EntityTypeBuilder::owns_one), or `#[table]` on the type |
/// | `.OwnsOne(o => o.Shipping)`, in the table of the owner | a [`#[complex_property]`](trait@crate::ComplexType), and no owned type |
/// | `l.WithOwner().HasForeignKey("OrderId")` | [`l.with_owner().has_foreign_key_names(["order_id"])`](crate::metadata::OwnershipBuilder::has_foreign_key_names) |
/// | `l.WithOwner(l => l.Order)` | a field `order: Reference<Order>` is found by itself |
///
/// The struct doesn't need a key. The table has the key of the owner in the
/// columns `{owner}_{key}`, such as `order_id`, and for a collection also a number
/// `id`, which the database counts. If the struct has fields with these names,
/// they are used. The same struct can be a part of several types, or of one type
/// more than once; each navigation has a table of its own then.
///
/// Good to know:
///
/// - Parts can have parts, and relationships with other entities. Other entities
///   can't refer to a part, and an entity can't be a part of itself.
/// - A part stays with its owner. To move it, add a copy to the other owner.
/// - Without an `id` in the struct, `update` takes the elements of a collection
///   for new ones, because nothing says that they are stored. Give the struct an
///   `id` if owners come back from somewhere else, such as a web page.
/// - A query for parts alone, with `select_many`, returns values, or entities
///   with `as_no_tracking()`: the context tracks a part only with its owner. .NET
///   has the same rule.
/// - An `id` that the database counts is unique in its table on SQLite. To number
///   the elements of each owner yourself, add
///   `#[database_generated(none)]` to it.
/// - The conditions of a query can't use the parts directly, as with other
///   navigations; use `select_many_with`.
///
/// ```compile_fail
/// # use rustnet_entity_framework_core::*;
/// # #[derive(Entity)]
/// # #[owned]
/// # struct Address { city: String }
/// #[derive(DbContext)]
/// struct Shop {
///     context: DbContext,
///     addresses: DbSet<Address>, // error: an owned type is a part of its owner
/// }
/// # let _ = Shop::new();
/// ```
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not an entity type",
    note = "add `#[derive(Entity)]` to `{Self}`"
)]
pub trait Entity:
    QueryResult<Expressions<Self> = <Self as Entity>::Properties, TrackedResult = Tracked<Self>, UntrackedResult = Self>
    + Send
    + Sync
{
    /// The struct that lambdas such as `|b| b.url` get: a
    /// [`MemberExpression`] for every property.
    /// It also has a [`NavigationExpression`](crate::NavigationExpression) for
    /// every navigation.
    type Properties: Copy;

    /// The type at the top of the hierarchy, or the type itself.
    #[doc(hidden)]
    type Root: Entity;

    /// What the type declares itself.
    #[doc(hidden)]
    const OWN: Shape;

    /// The same with all types that derive from it.
    #[doc(hidden)]
    const SUBTREE: Shape = Self::OWN;

    /// What comes before the type in its hierarchy. All types of a hierarchy
    /// have the same row: the members of the root, those of each derived type,
    /// followed by the types that derive from it, and at last the
    /// discriminator.
    #[doc(hidden)]
    const START: Shape = Shape::ZERO;

    /// The whole hierarchy, with the discriminator.
    #[doc(hidden)]
    const TOTAL: Shape = <Self::Root as Entity>::SUBTREE.with_discriminator();

    /// Whether the type has `#[owned]`.
    #[doc(hidden)]
    const IS_OWNED: bool = false;

    /// The members of the type.
    fn properties() -> Self::Properties;

    /// What the attributes say about the type.
    fn definition() -> EntityDefinition;

    /// The value of the property at `index`.
    fn get_value(&self, index: usize) -> DbValue;

    /// Sets the property at `index`.
    fn set_value(&mut self, index: usize, value: &DbValue) -> Result<()>;

    /// Adds the properties that differ from `original` to `changed`.
    fn detect_changes(&self, original: &[DbValue], changed: &mut PropertySet);

    /// Creates an entity from the values of its properties, in order.
    fn from_values(values: &[DbValue]) -> Result<Self>;

    /// The properties of the complex property that `index` belongs to.
    #[doc(hidden)]
    fn complex_property(_index: usize) -> Option<Range<usize>> {
        None
    }

    /// Sets the complex property that starts at `first`.
    #[doc(hidden)]
    fn set_complex_property(&mut self, first: usize, _values: &[DbValue]) -> Result<()> {
        no_complex_property::<Self>(first)
    }

    /// The navigation at `index`.
    #[doc(hidden)]
    fn navigation(&self, index: usize) -> &dyn NavigationValue {
        no_navigation::<Self>(index)
    }

    /// The navigation at `index`, to change it.
    #[doc(hidden)]
    fn navigation_mut(&mut self, index: usize) -> &mut dyn NavigationValue {
        no_navigation_mut::<Self>(index)
    }

    /// Whether the type is another one or derives from it.
    #[doc(hidden)]
    fn derives_from(type_id: TypeId) -> bool {
        type_id == TypeId::of::<Self>()
    }

    /// The entity as one of the types that it derives from.
    #[doc(hidden)]
    fn as_type(&self, type_id: TypeId) -> Option<&dyn Any> {
        (type_id == TypeId::of::<Self>()).then_some(self)
    }

    #[doc(hidden)]
    fn as_type_mut(&mut self, type_id: TypeId) -> Option<&mut dyn Any> {
        (type_id == TypeId::of::<Self>()).then_some(self)
    }
}

/// How many types, properties and navigations something has.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shape {
    pub types: usize,
    pub properties: usize,
    pub navigations: usize,
}

impl Shape {
    pub const ZERO: Self = Self { types: 0, properties: 0, navigations: 0 };

    /// One type.
    pub const fn new(properties: usize, navigations: usize) -> Self {
        Self { types: 1, properties, navigations }
    }

    pub const fn plus(self, other: Self) -> Self {
        Self {
            types: self.types + other.types,
            properties: self.properties + other.properties,
            navigations: self.navigations + other.navigations,
        }
    }

    const fn with_discriminator(self) -> Self {
        Self { properties: self.properties + (self.types > 1) as usize, ..self }
    }
}

/// A type with a `#[base]` field.
#[doc(hidden)]
#[diagnostic::on_unimplemented(
    message = "`{Self}` doesn't derive from another entity type",
    note = "give `{Self}` a field with its base type and the attribute `#[base]`"
)]
pub trait DerivedEntity: Entity {
    type Base: Entity;
}

/// A type that names `D` in its attribute `#[derived(...)]`.
#[doc(hidden)]
#[diagnostic::on_unimplemented(
    message = "`{Self}` doesn't know that `{D}` derives from it",
    note = "add `#[derived({D})]` to `{Self}`"
)]
pub trait HasDerived<D>: Entity {
    const START: Shape;
}

/// A type with `#[owned]`.
#[doc(hidden)]
#[diagnostic::on_unimplemented(message = "`{Self}` is not an owned type", note = "add `#[owned]` to `{Self}`")]
pub trait OwnedEntity: Entity {}

/// The value of a property that the type doesn't have, but another one of its
/// hierarchy.
#[doc(hidden)]
#[inline]
pub fn no_property<T: Entity>(index: usize) -> DbValue {
    check_index::<T>("property", index, T::TOTAL.properties);
    DbValue::Null
}

#[doc(hidden)]
#[inline]
pub fn no_navigation<T: Entity>(index: usize) -> &'static dyn NavigationValue {
    check_index::<T>("navigation", index, T::TOTAL.navigations);
    &NoNavigation
}

#[doc(hidden)]
#[inline]
pub fn no_navigation_mut<'a, T: Entity>(index: usize) -> &'a mut dyn NavigationValue {
    check_index::<T>("navigation", index, T::TOTAL.navigations);
    // It has no size, so this neither allocates nor leaks anything.
    Box::leak(Box::new(NoNavigation))
}

#[doc(hidden)]
pub fn no_complex_property<T: Entity>(first: usize) -> Result<()> {
    check_index::<T>("complex property", first, 0);
    Ok(())
}

fn check_index<T>(kind: &str, index: usize, count: usize) {
    if index >= count {
        panic!("'{}' has no {kind} with index {index}", crate::errors::short_name(std::any::type_name::<T>()));
    }
}

/// Sets one value of a complex property; used by the derive.
#[doc(hidden)]
pub fn set_complex_value<F: ComplexField>(field: &mut F, index: usize, value: &DbValue) -> Result<()> {
    let mut values: Vec<_> = (0..F::Type::COUNT).map(|i| field.get_value(i)).collect();
    values[index].clone_from(value);
    field.set_values(&values)
}

/// The index of a property, and of nothing else; used by the derive.
#[doc(hidden)]
pub fn property_index<E, T>(property: MemberExpression<E, T>) -> usize {
    property.index()
}

/// One member or a tuple of them: what `|o| (o.order_id, o.product_id)`
/// returns.
pub trait MemberSelection<E> {
    /// The indexes of the properties, in order.
    fn indexes(&self) -> Vec<usize>;
}

impl<E, T> MemberSelection<E> for MemberExpression<E, T> {
    fn indexes(&self) -> Vec<usize> {
        vec![self.index()]
    }
}

macro_rules! tuple_selection {
    ($($name:ident)+) => {
        impl<Entity, $($name),+> MemberSelection<Entity> for ($(MemberExpression<Entity, $name>,)+) {
            #[allow(non_snake_case)]
            fn indexes(&self) -> Vec<usize> {
                let ($($name,)+) = self;
                vec![$($name.index()),+]
            }
        }
    };
}
tuple_selection!(A B);
tuple_selection!(A B C);
tuple_selection!(A B C D);
tuple_selection!(A B C D E);
tuple_selection!(A B C D E F);

/// How long the library waits for an entity that is borrowed. Borrows are
/// meant to last for a few statements; one that lasts longer is most likely
/// held by the caller itself, so waiting on would never end.
pub(crate) const BORROW_TIMEOUT: Duration = Duration::from_secs(1);

/// An entity instance that the application and the change tracker share, the
/// way .NET code and the change tracker hold the same object.
///
/// Clones refer to the same instance. Read it through [`read`](Self::read)
/// and change it through [`write`](Self::write); `save_changes_async` finds
/// out what changed.
///
/// ```
/// use rustnet_entity_framework_core::Tracked;
///
/// struct Blog { url: String }
/// let blog = Tracked::new(Blog { url: "https://a.example".into() });
/// blog.write().url = "https://b.example".into();
/// assert_eq!(blog.read().url, "https://b.example");
/// ```
///
/// Both return guards that release the entity when they are dropped. Keep
/// them short: drop them before calling the context, which reports an error
/// for an entity that stays borrowed.
///
/// A `Tracked<Animal>` can also be a `Cat`, if that
/// [derives](trait@Entity#inheritance) from `Animal`: see [`is`](Self::is) and
/// [`downcast`](Self::downcast).
pub struct Tracked<T>(Instance<T>);

enum Instance<T> {
    /// Exactly a `T`.
    Own(Arc<RwLock<T>>),
    /// An instance of a type that derives from `T`.
    Derived(Arc<dyn EntityCell>),
}

/// `WeakReference<T>`
pub(crate) enum WeakTracked<T> {
    Own(Weak<RwLock<T>>),
    Derived(Weak<dyn EntityCell>),
}

const IS_DERIVED: &str = "only entities of derived types are kept like this";

impl<T: 'static> Tracked<T> {
    /// Wraps an entity. The methods of `DbSet` do this for you.
    pub fn new(entity: T) -> Self {
        Self(Instance::Own(Arc::new(RwLock::new(entity))))
    }

    /// Borrows the entity for reading. Waits while another thread writes.
    pub fn read(&self) -> MappedRwLockReadGuard<'_, T> {
        match &self.0 {
            Instance::Own(entity) => RwLockReadGuard::map(entity.read_recursive(), |e| e),
            Instance::Derived(entity) => downcast_guard(entity.read_as(TypeId::of::<T>())),
        }
    }

    /// Borrows the entity for writing. Waits while it is borrowed, so don't
    /// call it while holding a guard of the same entity.
    pub fn write(&self) -> MappedRwLockWriteGuard<'_, T> {
        match &self.0 {
            Instance::Own(entity) => RwLockWriteGuard::map(entity.write(), |e| e),
            Instance::Derived(entity) => {
                MappedRwLockWriteGuard::map(entity.write_as(TypeId::of::<T>()), |e| e.downcast_mut().expect(IS_DERIVED))
            }
        }
    }

    /// Like [`read`](Self::read), but fails if another guard is held for long.
    pub(crate) fn try_read(&self) -> Result<MappedRwLockReadGuard<'_, T>> {
        match &self.0 {
            Instance::Own(entity) => {
                let guard = entity.try_read_recursive_for(BORROW_TIMEOUT).ok_or_else(borrowed::<T>)?;
                Ok(RwLockReadGuard::map(guard, |e| e))
            }
            Instance::Derived(entity) => {
                entity.try_read_as(TypeId::of::<T>(), BORROW_TIMEOUT).map(downcast_guard).ok_or_else(borrowed::<T>)
            }
        }
    }

    /// `ReferenceEquals(a, b)`: whether both are the same instance.
    pub fn ptr_eq(a: &Self, b: &Self) -> bool {
        a.address() == b.address()
    }

    /// The entity itself if nothing else refers to it: not the context, and
    /// no clone. An entity of a derived type isn't a `T`; use
    /// [`downcast`](Self::downcast) first.
    pub fn try_into_inner(self) -> std::result::Result<T, Self> {
        match self.0 {
            Instance::Own(entity) => {
                Arc::try_unwrap(entity).map(RwLock::into_inner).map_err(|e| Self(Instance::Own(e)))
            }
            Instance::Derived(_) => Err(self),
        }
    }

    pub(crate) fn address(&self) -> usize {
        match &self.0 {
            Instance::Own(entity) => Arc::as_ptr(entity).cast::<()>() as usize,
            Instance::Derived(entity) => address_of(entity),
        }
    }

    pub(crate) fn strong_count(&self) -> usize {
        match &self.0 {
            Instance::Own(entity) => Arc::strong_count(entity),
            Instance::Derived(entity) => Arc::strong_count(entity),
        }
    }

    pub(crate) fn downgrade(&self) -> WeakTracked<T> {
        match &self.0 {
            Instance::Own(entity) => WeakTracked::Own(Arc::downgrade(entity)),
            Instance::Derived(entity) => WeakTracked::Derived(Arc::downgrade(entity)),
        }
    }

    /// The instance as something that can only be dropped.
    pub(crate) fn into_any(self) -> Arc<dyn Any>
    where
        T: 'static,
    {
        match self.0 {
            Instance::Own(entity) => entity,
            Instance::Derived(entity) => entity.into_any(),
        }
    }
}

fn downcast_guard<T: 'static>(guard: MappedRwLockReadGuard<'_, dyn Any>) -> MappedRwLockReadGuard<'_, T> {
    MappedRwLockReadGuard::map(guard, |e| e.downcast_ref().expect(IS_DERIVED))
}

impl<T> WeakTracked<T> {
    pub(crate) fn upgrade(&self) -> Option<Tracked<T>> {
        Some(Tracked(match self {
            Self::Own(entity) => Instance::Own(entity.upgrade()?),
            Self::Derived(entity) => Instance::Derived(entity.upgrade()?),
        }))
    }

    pub(crate) fn address(&self) -> usize {
        match self {
            Self::Own(entity) => entity.as_ptr().cast::<()>() as usize,
            Self::Derived(entity) => entity.as_ptr().cast::<()>() as usize,
        }
    }

    pub(crate) fn is_alive(&self) -> bool {
        match self {
            Self::Own(entity) => entity.strong_count() > 0,
            Self::Derived(entity) => entity.strong_count() > 0,
        }
    }
}

impl<T> Clone for WeakTracked<T> {
    fn clone(&self) -> Self {
        match self {
            Self::Own(entity) => Self::Own(entity.clone()),
            Self::Derived(entity) => Self::Derived(entity.clone()),
        }
    }
}

impl<T: Entity> Tracked<T> {
    /// `animal is Cat`: whether the entity is of type `D`, or of a type that
    /// derives from it.
    pub fn is<D: Entity<Root = T::Root>>(&self) -> bool {
        match &self.0 {
            Instance::Own(_) => T::derives_from(TypeId::of::<D>()),
            Instance::Derived(entity) => entity.derives_from(TypeId::of::<D>()),
        }
    }

    /// `animal as Cat`: the same instance as the type `D`, or `None` if it isn't
    /// one.
    ///
    /// ```
    /// use rustnet_entity_framework_core::{Entity, Tracked};
    ///
    /// #[derive(Entity, Default)]
    /// #[derived(Cat)]
    /// struct Animal { id: i32, name: String }
    ///
    /// #[derive(Entity, Default)]
    /// struct Cat { #[base] animal: Animal, lives: i32 }
    ///
    /// let animal: Tracked<Animal> = Tracked::new(Cat { lives: 9, ..Default::default() }).upcast();
    /// animal.write().name = "Tom".into();
    /// if let Some(cat) = animal.downcast::<Cat>() {
    ///     cat.write().lives -= 1;
    ///     assert_eq!((cat.read().name.as_str(), cat.read().lives), ("Tom", 8));
    /// }
    /// ```
    pub fn downcast<D: Entity<Root = T::Root>>(&self) -> Option<Tracked<D>> {
        Tracked::from_cell(&self.as_cell())
    }

    /// `(Animal)cat`: the same instance as a type that `T` derives from. The
    /// methods of a `DbSet` and of navigations do this for you.
    pub fn upcast<B: Entity<Root = T::Root>>(self) -> Tracked<B> {
        const {
            let (base, derived) = (B::START.types, T::START.types);
            assert!(base <= derived && derived < base + B::SUBTREE.types, "the entity doesn't derive from this type");
        }
        Tracked::from_owned_cell(self.into_cell()).expect(IS_DERIVED)
    }

    pub(crate) fn as_cell(&self) -> Arc<dyn EntityCell> {
        self.clone().into_cell()
    }

    fn into_cell(self) -> Arc<dyn EntityCell> {
        match self.0 {
            Instance::Own(entity) => entity,
            Instance::Derived(entity) => entity,
        }
    }

    /// `None` if the entity isn't a `T`.
    pub(crate) fn from_cell(cell: &Arc<dyn EntityCell>) -> Option<Self> {
        cell.derives_from(TypeId::of::<T>()).then(|| Self::from_owned_cell(cell.clone()))?
    }

    fn from_owned_cell(cell: Arc<dyn EntityCell>) -> Option<Self> {
        let type_id = TypeId::of::<T>();
        if cell.entity_type_id() == type_id {
            return cell.into_any().downcast::<RwLock<T>>().ok().map(|e| Self(Instance::Own(e)));
        }
        cell.derives_from(type_id).then_some(Self(Instance::Derived(cell)))
    }
}

impl<T> Clone for Tracked<T> {
    fn clone(&self) -> Self {
        Self(match &self.0 {
            Instance::Own(entity) => Instance::Own(entity.clone()),
            Instance::Derived(entity) => Instance::Derived(entity.clone()),
        })
    }
}

impl<T: 'static> From<T> for Tracked<T> {
    fn from(entity: T) -> Self {
        Self::new(entity)
    }
}

impl<T> From<&Tracked<T>> for Tracked<T> {
    fn from(entity: &Tracked<T>) -> Self {
        entity.clone()
    }
}

/// What a `DbSet<T>` or a navigation takes where it needs an entity: a `T`, a
/// [`Tracked<T>`](Tracked) or a reference to one, and the same for every type
/// that [derives](trait@Entity#inheritance) from `T`.
#[diagnostic::on_unimplemented(message = "`{Self}` is not an entity of the type `{T}`")]
pub trait IntoTracked<T> {
    /// The instance that the application and the context share.
    fn into_tracked(self) -> Tracked<T>;
}

impl<T: Entity, D: Entity<Root = T::Root>> IntoTracked<T> for D {
    fn into_tracked(self) -> Tracked<T> {
        Tracked::new(self).upcast()
    }
}

impl<T: Entity, D: Entity<Root = T::Root>> IntoTracked<T> for Tracked<D> {
    fn into_tracked(self) -> Tracked<T> {
        self.upcast()
    }
}

impl<T: Entity, D: Entity<Root = T::Root>> IntoTracked<T> for &Tracked<D> {
    fn into_tracked(self) -> Tracked<T> {
        self.clone().upcast()
    }
}

impl<T: fmt::Debug + 'static> fmt::Debug for Tracked<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let entity = match &self.0 {
            Instance::Own(entity) => entity.try_read_recursive().map(|e| RwLockReadGuard::map(e, |e| e)),
            Instance::Derived(entity) => entity.try_read_as(TypeId::of::<T>(), Duration::ZERO).map(downcast_guard),
        };
        match entity {
            Some(entity) => f.debug_tuple("Tracked").field(&*entity).finish(),
            None => f.write_str("Tracked(<borrowed>)"),
        }
    }
}

/// The index of a navigation and the entities that it has now.
pub(crate) type ChangedNavigation = (usize, Vec<Arc<dyn EntityCell>>);

/// A tracked entity of any type.
pub(crate) trait EntityCell: Send + Sync {
    /// `GetType()`
    fn entity_type_id(&self) -> TypeId;
    fn entity_type_name(&self) -> &'static str;
    /// Whether the entity is of the type or of one that derives from it.
    fn derives_from(&self, type_id: TypeId) -> bool;
    /// Borrows the entity as a type that it derives from.
    fn read_as(&self, type_id: TypeId) -> MappedRwLockReadGuard<'_, dyn Any>;
    fn try_read_as(&self, type_id: TypeId, wait: Duration) -> Option<MappedRwLockReadGuard<'_, dyn Any>>;
    fn write_as(&self, type_id: TypeId) -> MappedRwLockWriteGuard<'_, dyn Any>;
    /// The values of the first `count` properties.
    fn values(&self, count: usize) -> Result<Vec<DbValue>>;
    fn value(&self, index: usize) -> Result<DbValue>;
    fn set_values(&self, values: &mut dyn Iterator<Item = (usize, &DbValue)>) -> Result<()>;
    fn detect_changes(&self, original: &[DbValue], changed: &mut PropertySet) -> Result<()>;
    /// Fails if the entity is borrowed, so that it couldn't be written to.
    fn check_writable(&self) -> Result<()>;
    fn into_any(self: Arc<Self>) -> Arc<dyn Any + Send + Sync>;
    /// The navigations that differ from their snapshots, with their entities.
    fn changed_navigations(&self, snapshots: &[Snapshot]) -> Result<Vec<ChangedNavigation>>;
    /// Changes a navigation and its snapshot, or neither if the entity stays
    /// borrowed for longer than `wait`. An entity that isn't tracked has no
    /// snapshot.
    fn apply_links(
        &self,
        navigation: usize,
        changes: &[LinkChange],
        snapshot: Option<&mut Snapshot>,
        wait: Duration,
    ) -> Result<()>;
    /// For an entity that isn't tracked.
    fn set_navigation(&self, navigation: usize, entities: Vec<AnyTracked>) -> Result<()>;
    /// The entities that this one keeps alive. None if it is being written.
    fn owned_links(&self) -> Vec<Arc<dyn EntityCell>>;
    /// Makes the links of collections to some entities weak, unless the entity
    /// is borrowed.
    fn weaken_collections(&self, targets: &HashSet<usize>);
    /// Makes the links to an entity weak. Doesn't wait: returns `false` if the
    /// entity is borrowed.
    fn weaken(&self, target: usize) -> bool;
}

/// Identifies an instance for as long as it is alive.
pub(crate) fn address_of(cell: &Arc<dyn EntityCell>) -> usize {
    Arc::as_ptr(cell).cast::<()>() as usize
}

fn borrowed<T>() -> Exception {
    Exception::invalid_operation(format!(
        "An instance of entity type '{}' is still borrowed. Drop the guards returned by 'read()' and 'write()' before \
         calling methods of the context.",
        crate::errors::short_name(std::any::type_name::<T>())
    ))
}

impl<T: Entity> EntityCell for RwLock<T> {
    fn entity_type_id(&self) -> TypeId {
        TypeId::of::<T>()
    }

    fn entity_type_name(&self) -> &'static str {
        crate::errors::short_name(std::any::type_name::<T>())
    }

    fn derives_from(&self, type_id: TypeId) -> bool {
        T::derives_from(type_id)
    }

    fn read_as(&self, type_id: TypeId) -> MappedRwLockReadGuard<'_, dyn Any> {
        RwLockReadGuard::map(self.read_recursive(), |e| e.as_type(type_id).expect(IS_DERIVED))
    }

    fn try_read_as(&self, type_id: TypeId, wait: Duration) -> Option<MappedRwLockReadGuard<'_, dyn Any>> {
        let guard = self.try_read_recursive_for(wait)?;
        Some(RwLockReadGuard::map(guard, |e| e.as_type(type_id).expect(IS_DERIVED)))
    }

    fn write_as(&self, type_id: TypeId) -> MappedRwLockWriteGuard<'_, dyn Any> {
        RwLockWriteGuard::map(self.write(), |e| e.as_type_mut(type_id).expect(IS_DERIVED))
    }

    fn values(&self, count: usize) -> Result<Vec<DbValue>> {
        let entity = self.try_read_recursive_for(BORROW_TIMEOUT).ok_or_else(borrowed::<T>)?;
        Ok((0..count).map(|i| entity.get_value(i)).collect())
    }

    fn value(&self, index: usize) -> Result<DbValue> {
        Ok(self.try_read_recursive_for(BORROW_TIMEOUT).ok_or_else(borrowed::<T>)?.get_value(index))
    }

    fn set_values(&self, values: &mut dyn Iterator<Item = (usize, &DbValue)>) -> Result<()> {
        let mut entity = self.try_write_for(BORROW_TIMEOUT).ok_or_else(borrowed::<T>)?;
        // All values of a complex property at once: a part of them isn't enough
        // for one that is null.
        let mut complex: Vec<(Range<usize>, Vec<DbValue>)> = Vec::new();
        for (index, value) in values {
            let Some(range) = T::complex_property(index) else {
                entity.set_value(index, value)?;
                continue;
            };
            let position = complex.iter().position(|(r, _)| *r == range).unwrap_or_else(|| {
                complex.push((range.clone(), range.clone().map(|i| entity.get_value(i)).collect()));
                complex.len() - 1
            });
            complex[position].1[index - range.start].clone_from(value);
        }
        complex.into_iter().try_for_each(|(range, values)| entity.set_complex_property(range.start, &values))
    }

    fn detect_changes(&self, original: &[DbValue], changed: &mut PropertySet) -> Result<()> {
        self.try_read_recursive_for(BORROW_TIMEOUT).ok_or_else(borrowed::<T>)?.detect_changes(original, changed);
        Ok(())
    }

    fn check_writable(&self) -> Result<()> {
        self.try_write_for(BORROW_TIMEOUT).map(drop).ok_or_else(borrowed::<T>)
    }

    fn into_any(self: Arc<Self>) -> Arc<dyn Any + Send + Sync> {
        self
    }

    fn changed_navigations(&self, snapshots: &[Snapshot]) -> Result<Vec<ChangedNavigation>> {
        let entity = self.try_read_recursive_for(BORROW_TIMEOUT).ok_or_else(borrowed::<T>)?;
        let changed = snapshots.iter().enumerate().filter(|(i, snapshot)| !entity.navigation(*i).matches(snapshot));
        Ok(changed.map(|(i, _)| (i, cells(entity.navigation(i).entities()))).collect())
    }

    fn apply_links(
        &self,
        navigation: usize,
        changes: &[LinkChange],
        snapshot: Option<&mut Snapshot>,
        wait: Duration,
    ) -> Result<()> {
        let mut entity = self.try_write_for(wait).ok_or_else(borrowed::<T>)?;
        entity.navigation_mut(navigation).apply(changes, snapshot);
        Ok(())
    }

    fn set_navigation(&self, navigation: usize, entities: Vec<AnyTracked>) -> Result<()> {
        let mut entity = self.try_write_for(BORROW_TIMEOUT).ok_or_else(borrowed::<T>)?;
        entity.navigation_mut(navigation).set_entities(entities);
        Ok(())
    }

    fn owned_links(&self) -> Vec<Arc<dyn EntityCell>> {
        if T::TOTAL.navigations == 0 {
            return Vec::new();
        }
        let Some(entity) = self.try_read_recursive() else { return Vec::new() };
        (0..T::TOTAL.navigations).flat_map(|i| cells(entity.navigation(i).owned_entities())).collect()
    }

    fn weaken_collections(&self, targets: &HashSet<usize>) {
        if let Some(mut entity) = self.try_write() {
            (0..T::TOTAL.navigations).for_each(|i| entity.navigation_mut(i).weaken_collection(targets));
        }
    }

    fn weaken(&self, target: usize) -> bool {
        let Some(mut entity) = self.try_write() else { return false };
        (0..T::TOTAL.navigations).for_each(|i| entity.navigation_mut(i).weaken(target));
        true
    }
}

fn cells(entities: Vec<AnyTracked>) -> Vec<Arc<dyn EntityCell>> {
    entities.into_iter().map(|e| e.0).collect()
}

/// Reads one property while an entity is created; used by the derive.
#[doc(hidden)]
pub fn read_property<T: PropertyValue>(values: &[DbValue], index: usize, entity: &str, property: &str) -> Result<T> {
    convert_property(&values[index], entity, property)
}

/// Converts the value of one property; used by the derive.
#[doc(hidden)]
pub fn convert_property<T: PropertyValue>(value: &DbValue, entity: &str, property: &str) -> Result<T> {
    T::from_db_value(value).map_err(|e| conversion_error(e, entity, property))
}

/// Like [`convert_property`], for a value that isn't needed afterwards.
pub(crate) fn convert_property_owned<T: PropertyValue>(value: DbValue, entity: &str, property: &str) -> Result<T> {
    T::from_owned_db_value(value).map_err(|e| conversion_error(e, entity, property))
}

pub(crate) fn conversion_error(error: Exception, entity: &str, property: &str) -> Exception {
    Exception::invalid_operation(format!(
        "An error occurred while reading a database value for property '{entity}.{property}'. See the inner exception \
         for more information."
    ))
    .with_inner(error)
}
