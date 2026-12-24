//! What can stand on the right of an operator.

use rustnet_system::Decimal;

use super::expression::Expression;
use super::node::ExpressionNode;
use super::values::NonNullable;
use crate::value::PropertyValue;

/// Something that a query about `E` can use as a `T`: a value, or an
/// expression such as another property. An `i32` can also be used as an
/// `Option<i32>` or a `Decimal`, and a `&str` as a `String`.
#[diagnostic::on_unimplemented(message = "`{Self}` can't be used as a `{T}` in this query")]
pub trait Operand<E, T> {
    /// The tree.
    fn into_node(self) -> ExpressionNode;
}

/// Something that a query about `E` can compare with a `T`: the same as an
/// [`Operand`], and also an `Option` of the type. As in C#, a comparison with
/// null is `false`, except that null equals null.
#[diagnostic::on_unimplemented(message = "`{Self}` can't be compared with a `{T}` in this query")]
pub trait Comparand<E, T> {
    /// The tree.
    fn into_node(self) -> ExpressionNode;
}

fn constant<T: PropertyValue>(value: &T) -> ExpressionNode {
    ExpressionNode::Constant(value.to_db_value(), T::DB_TYPE)
}

// A blanket `impl<O: Operand<E, T>> Comparand<E, T> for O` would overlap with
// the implementations for `Option`.
macro_rules! operand {
    ($([$($generics:tt)*] $ty:ty => $target:ty: |$value:ident| $node:expr;)*) => {$(
        impl<E, $($generics)*> Operand<E, $target> for $ty {
            fn into_node(self) -> ExpressionNode {
                let $value = self;
                $node
            }
        }

        impl<E, $($generics)*> Comparand<E, $target> for $ty {
            fn into_node(self) -> ExpressionNode {
                let $value = self;
                $node
            }
        }
    )*};
}
operand! {
    [T: PropertyValue] T => T: |value| constant(&value);
    [T: PropertyValue] T => Option<T>: |value| constant(&value);
    [T: PropertyValue] &T => T: |value| constant(value);
    [T: PropertyValue] &T => Option<T>: |value| constant(value);
    [] &str => String: |value| constant(&value.to_owned());
    [] &str => Option<String>: |value| constant(&value.to_owned());
    [] &[u8] => Vec<u8>: |value| constant(&value.to_owned());
    [] &[u8] => Option<Vec<u8>>: |value| constant(&value.to_owned());
    [] i32 => Decimal: |value| constant(&Decimal::from(value));
    [] i32 => Option<Decimal>: |value| constant(&Decimal::from(value));
    [T, N: Into<ExpressionNode>] Expression<E, T, N> => T: |value| value.node.into();
    [T, N: Into<ExpressionNode>] Expression<E, T, N> => Option<T>: |value| value.node.into();
}

impl<E, T: NonNullable> Comparand<E, T> for Option<T> {
    fn into_node(self) -> ExpressionNode {
        constant(&self)
    }
}

impl<E, T: NonNullable, N: Into<ExpressionNode>> Comparand<E, T> for Expression<E, Option<T>, N> {
    fn into_node(self) -> ExpressionNode {
        self.node.into()
    }
}
