//! Complex properties in queries.

use std::fmt;
use std::ops::Deref;

use super::element::{Marker, Optional, OptionalExpressions, Projection, QueryElement};
use super::expression::Expression;
use super::node::{BinaryOperator, ExpressionNode, UnaryOperator};
use super::values::Nullability;
use crate::complex_type::{self, ComplexField, ComplexType};
use crate::value::{DbType, DbValue};

/// What lambdas get for a complex property, such as `|o| o.address`.
#[diagnostic::on_unimplemented(message = "`{Self}` is not a complex property")]
pub trait ComplexPropertyExpression<S>: Copy {
    /// The type of the property: a [`ComplexType`], or an `Option` of one.
    type Value: ComplexField;

    /// The first column.
    #[doc(hidden)]
    fn first_column(&self) -> usize;
}

/// Something that a query about `S` can use as a complex property of type `T`: a
/// value or a reference to one, or another complex property.
#[diagnostic::on_unimplemented(message = "`{Self}` can't be used as a complex property of type `{T}` in this query")]
pub trait ComplexOperand<S, T> {
    /// An expression for each column, or `None` for null.
    #[doc(hidden)]
    fn into_nodes(self) -> Option<Vec<ExpressionNode>>;
}

fn constants<T: ComplexType>(value: &T) -> Option<Vec<ExpressionNode>> {
    let mut nodes = Vec::with_capacity(T::COUNT);
    T::append_constants(Some(value), &mut nodes);
    Some(nodes)
}

macro_rules! operand {
    ($($ty:ty => $target:ty: |$value:ident| $nodes:expr;)*) => {$(
        impl<S, T: ComplexType> ComplexOperand<S, $target> for $ty {
            fn into_nodes(self) -> Option<Vec<ExpressionNode>> {
                let $value = self;
                $nodes
            }
        }
    )*};
}
operand! {
    T => T: |value| constants(&value);
    T => Option<T>: |value| constants(&value);
    &T => T: |value| constants(value);
    &T => Option<T>: |value| constants(value);
    Option<T> => Option<T>: |value| value.as_ref().and_then(constants);
    &Option<T> => Option<T>: |value| value.as_ref().and_then(constants);
    OptionalComplexExpressions<S, T> => Option<T>: |value| Some(columns::<T>(value.first_column()));
}

/// The columns of a complex property; used by the derive.
#[doc(hidden)]
pub fn columns<T: ComplexType>(first: usize) -> Vec<ExpressionNode> {
    (first..first + T::COUNT).map(ExpressionNode::Property).collect()
}

/// Whether two complex values are equal; used by the derive.
#[doc(hidden)]
pub fn complex_equal<S, F: ComplexField>(first: usize, other: impl ComplexOperand<S, F>) -> Expression<S, bool> {
    let node = match (other.into_nodes(), F::NULL_MARKER) {
        (Some(others), _) => {
            let columns = (first..).map(ExpressionNode::Property);
            let equal = columns.zip(others).map(|(a, b)| ExpressionNode::binary(BinaryOperator::Equal, a, b));
            equal
                .reduce(|a, b| ExpressionNode::binary(BinaryOperator::AndAlso, a, b))
                .expect("a complex type has at least one property")
        }
        (None, Some(marker)) => ExpressionNode::unary(UnaryOperator::IsNull, ExpressionNode::Property(first + marker)),
        // `None` isn't an operand for a property that always has a value.
        (None, None) => ExpressionNode::Constant(DbValue::Boolean(false), DbType::Boolean),
    };
    Expression::from_node(node)
}

/// What lambdas get for a complex property that is an `Option`.
///
/// The properties of the value can be used directly, as in `o.address.city`. They
/// are null if there is no value, so a comparison with them is `false` then. To
/// select one, use [`map`](Self::map), which makes it an `Option`.
pub struct OptionalComplexExpressions<S, T: ComplexType> {
    first: usize,
    inner: OptionalExpressions<S, T>,
}

impl<S, T: ComplexType> OptionalComplexExpressions<S, T> {
    pub(crate) fn new(first: usize) -> Self {
        let marker = Marker::NotNull(first + complex_type::Marker::<T>::INDEX);
        Self { first, inner: OptionalExpressions::new(marker, &mut { first }) }
    }

    /// `o.Address?.City`: an expression about the value, or null if there is
    /// none.
    ///
    /// ```
    /// # use rustnet_entity_framework_core::*;
    /// # #[derive(ComplexType)]
    /// # struct Address { street: String, city: String }
    /// # #[derive(Entity)]
    /// # struct Order { id: i32, #[complex_property] address: Option<Address> }
    /// # fn example(orders: &DbSet<Order>) {
    /// let cities: Queryable<Option<String>> = orders.select(|o| o.address.map(|a| a.city));
    /// # }
    /// ```
    pub fn map<V: Nullability, N: Into<ExpressionNode>>(
        self,
        selector: impl FnOnce(<T as QueryElement>::Expressions<S>) -> Expression<S, V, N>,
    ) -> Expression<S, V::Nullable> {
        self.inner.map(selector)
    }

    /// `o.Address != null`
    pub fn has_value(self) -> Expression<S, bool> {
        self.inner.has_value()
    }

    /// `o.Address == null`
    pub fn is_null(self) -> Expression<S, bool> {
        self.inner.is_null()
    }

    /// `o.Address == address`: whether all values are equal, or both are null.
    pub fn eq(self, other: impl ComplexOperand<S, Option<T>>) -> Expression<S, bool> {
        complex_equal::<S, Option<T>>(self.first, other)
    }

    /// `o.Address != address`: the opposite of [`eq`](Self::eq).
    pub fn ne(self, other: impl ComplexOperand<S, Option<T>>) -> Expression<S, bool> {
        !self.eq(other)
    }
}

impl<S, T: ComplexType> ComplexPropertyExpression<S> for OptionalComplexExpressions<S, T> {
    type Value = Option<T>;

    fn first_column(&self) -> usize {
        self.first
    }
}

impl<S, T: ComplexType> Projection<S> for OptionalComplexExpressions<S, T> {
    type Element = Optional<T>;

    fn append_nodes(self, nodes: &mut Vec<ExpressionNode>) {
        self.inner.append_nodes(nodes);
    }
}

impl<S, T: ComplexType> Deref for OptionalComplexExpressions<S, T> {
    type Target = <T as QueryElement>::Expressions<S>;

    fn deref(&self) -> &Self::Target {
        self.inner.inner()
    }
}

impl<S, T: ComplexType> Clone for OptionalComplexExpressions<S, T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<S, T: ComplexType> Copy for OptionalComplexExpressions<S, T> {}

impl<S, T: ComplexType> fmt::Debug for OptionalComplexExpressions<S, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "OptionalComplexExpressions({:?})", self.inner)
    }
}
