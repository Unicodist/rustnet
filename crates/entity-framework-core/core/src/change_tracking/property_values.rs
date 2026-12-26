//! `PropertyValues`

use std::fmt;
use std::marker::PhantomData;
use std::sync::Arc;

use rustnet_system::Result;

use crate::entity::Entity;
use crate::errors::property_not_found;
use crate::metadata::EntityType;
use crate::property_set::PropertySet;
use crate::query::MemberExpression;
use crate::value::{DbValue, PropertyValue};

/// `PropertyValues`: a copy of the values of an entity: the current ones, the
/// original ones or those in the database.
pub struct PropertyValues<T> {
    pub(crate) entity_type: Arc<EntityType>,
    pub(crate) values: Vec<DbValue>,
    /// The ones that the application has set.
    pub(crate) changed: PropertySet,
    _entity: PhantomData<fn() -> T>,
}

impl<T: Entity> PropertyValues<T> {
    pub(crate) fn new(entity_type: Arc<EntityType>, values: Vec<DbValue>) -> Self {
        Self { entity_type, values, changed: PropertySet::default(), _entity: PhantomData }
    }

    /// `values[b => b.Url]`
    pub fn get<P: PropertyValue>(&self, property: impl FnOnce(T::Properties) -> MemberExpression<T, P>) -> Result<P> {
        P::from_db_value(&self.values[property(T::properties()).index()])
    }

    /// Sets a value of this copy.
    pub fn set<P: PropertyValue>(
        &mut self,
        property: impl FnOnce(T::Properties) -> MemberExpression<T, P>,
        value: P,
    ) -> &mut Self {
        let index = property(T::properties()).index();
        self.values[index] = value.to_db_value();
        self.changed.insert(index);
        self
    }

    /// `GetValue<object>(name)`: a value by the name of its property.
    pub fn get_value(&self, name: &str) -> Result<&DbValue> {
        let property =
            self.entity_type.find_property(name).ok_or_else(|| property_not_found(&self.entity_type, name))?;
        Ok(&self.values[property.index])
    }

    /// The values in the order of [`EntityType::properties`].
    pub fn values(&self) -> &[DbValue] {
        &self.values
    }

    /// `ToObject()`: a new entity with these values.
    pub fn to_object(&self) -> Result<T> {
        T::from_values(&self.values)
    }
}

impl<T> Clone for PropertyValues<T> {
    fn clone(&self) -> Self {
        Self {
            entity_type: self.entity_type.clone(),
            values: self.values.clone(),
            changed: self.changed.clone(),
            _entity: PhantomData,
        }
    }
}

impl<T> PartialEq for PropertyValues<T> {
    fn eq(&self, other: &Self) -> bool {
        self.values == other.values
    }
}

impl<T> fmt::Debug for PropertyValues<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_map().entries(self.entity_type.properties.iter().map(|p| p.name()).zip(&self.values)).finish()
    }
}
