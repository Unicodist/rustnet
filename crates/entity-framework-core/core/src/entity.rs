//! The `Entity` trait and tracked instances.

use std::any::Any;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use hashbrown::HashSet;
use parking_lot::{RwLock, RwLockReadGuard, RwLockWriteGuard};
use rustnet_system::{Exception, Result};

use crate::metadata::EntityDefinition;
use crate::navigation::{AnyTracked, LinkChange, NavigationValue, Snapshot};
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
/// | `[DatabaseGenerated(DatabaseGeneratedOption.Identity)]` | `#[database_generated(identity)]`, `(computed)` or `(none)` |
/// | `[ConcurrencyCheck]` | `#[concurrency_check]` |
/// | `[Timestamp]` | `#[timestamp]` |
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

    /// The number of navigations.
    #[doc(hidden)]
    const NAVIGATIONS: usize = 0;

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

    /// The navigation at `index`.
    #[doc(hidden)]
    fn navigation(&self, index: usize) -> &dyn NavigationValue {
        panic!("there is no navigation with index {index}")
    }

    /// The navigation at `index`, to change it.
    #[doc(hidden)]
    fn navigation_mut(&mut self, index: usize) -> &mut dyn NavigationValue {
        panic!("there is no navigation with index {index}")
    }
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
pub struct Tracked<T>(Arc<RwLock<T>>);

impl<T> Tracked<T> {
    /// Wraps an entity. The methods of `DbSet` do this for you.
    pub fn new(entity: T) -> Self {
        Self(Arc::new(RwLock::new(entity)))
    }

    /// Borrows the entity for reading. Waits while another thread writes.
    pub fn read(&self) -> RwLockReadGuard<'_, T> {
        self.0.read_recursive()
    }

    /// Borrows the entity for writing. Waits while it is borrowed, so don't
    /// call it while holding a guard of the same entity.
    pub fn write(&self) -> RwLockWriteGuard<'_, T> {
        self.0.write()
    }

    /// Like [`read`](Self::read), but fails if another guard is held for long.
    pub(crate) fn try_read(&self) -> Result<RwLockReadGuard<'_, T>> {
        self.0.try_read_recursive_for(BORROW_TIMEOUT).ok_or_else(borrowed::<T>)
    }

    /// `ReferenceEquals(a, b)`: whether both are the same instance.
    pub fn ptr_eq(a: &Self, b: &Self) -> bool {
        Arc::ptr_eq(&a.0, &b.0)
    }

    /// The entity itself if nothing else refers to it: not the context, and
    /// no clone.
    pub fn try_into_inner(self) -> std::result::Result<T, Self> {
        Arc::try_unwrap(self.0).map(RwLock::into_inner).map_err(Self)
    }

    pub(crate) fn from_arc(entity: Arc<RwLock<T>>) -> Self {
        Self(entity)
    }

    pub(crate) fn into_arc(self) -> Arc<RwLock<T>> {
        self.0
    }

    pub(crate) fn address(&self) -> usize {
        Arc::as_ptr(&self.0).cast::<()>() as usize
    }
}

impl<T: Entity> Tracked<T> {
    pub(crate) fn as_cell(&self) -> Arc<dyn EntityCell> {
        self.0.clone()
    }

    pub(crate) fn from_cell(cell: &Arc<dyn EntityCell>) -> Option<Self> {
        cell.clone().into_any().downcast::<RwLock<T>>().ok().map(Self)
    }
}

impl<T> Clone for Tracked<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T> From<T> for Tracked<T> {
    fn from(entity: T) -> Self {
        Self::new(entity)
    }
}

impl<T> From<&Tracked<T>> for Tracked<T> {
    fn from(entity: &Tracked<T>) -> Self {
        entity.clone()
    }
}

impl<T: fmt::Debug> fmt::Debug for Tracked<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0.try_read_recursive() {
            Some(entity) => f.debug_tuple("Tracked").field(&*entity).finish(),
            None => f.write_str("Tracked(<borrowed>)"),
        }
    }
}

/// The index of a navigation and the entities that it has now.
pub(crate) type ChangedNavigation = (usize, Vec<Arc<dyn EntityCell>>);

/// A tracked entity of any type.
pub(crate) trait EntityCell: Send + Sync {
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
    fn values(&self, count: usize) -> Result<Vec<DbValue>> {
        let entity = self.try_read_recursive_for(BORROW_TIMEOUT).ok_or_else(borrowed::<T>)?;
        Ok((0..count).map(|i| entity.get_value(i)).collect())
    }

    fn value(&self, index: usize) -> Result<DbValue> {
        Ok(self.try_read_recursive_for(BORROW_TIMEOUT).ok_or_else(borrowed::<T>)?.get_value(index))
    }

    fn set_values(&self, values: &mut dyn Iterator<Item = (usize, &DbValue)>) -> Result<()> {
        let mut entity = self.try_write_for(BORROW_TIMEOUT).ok_or_else(borrowed::<T>)?;
        for (index, value) in values {
            entity.set_value(index, value)?;
        }
        Ok(())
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
        if T::NAVIGATIONS == 0 {
            return Vec::new();
        }
        let Some(entity) = self.try_read_recursive() else { return Vec::new() };
        (0..T::NAVIGATIONS).flat_map(|i| cells(entity.navigation(i).owned_entities())).collect()
    }

    fn weaken_collections(&self, targets: &HashSet<usize>) {
        if let Some(mut entity) = self.try_write() {
            (0..T::NAVIGATIONS).for_each(|i| entity.navigation_mut(i).weaken_collection(targets));
        }
    }

    fn weaken(&self, target: usize) -> bool {
        let Some(mut entity) = self.try_write() else { return false };
        (0..T::NAVIGATIONS).for_each(|i| entity.navigation_mut(i).weaken(target));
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
