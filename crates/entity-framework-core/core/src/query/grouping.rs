//! `IGrouping`

use std::fmt;
use std::marker::PhantomData;

use super::element::QueryElement;
use super::expression::Expression;
use super::node::{Aggregation, BinaryOperator, ExpressionNode, NodeRef};
use super::values::{OrderedValue, SummableValue};
use crate::storage::Aggregate;
use crate::value::{DbType, PropertyValue};

/// `IGrouping<TKey, TElement>`: the elements that have the same key, after
/// [`group_by`](super::Queryable::group_by). Lambdas get
/// [`GroupingExpressions`] for it.
pub struct Grouping<K, E>(PhantomData<fn() -> (K, E)>);

/// What lambdas get for a [`Grouping`]: its key, and aggregates of its
/// elements.
pub struct GroupingExpressions<S, K: QueryElement, E> {
    /// `g.Key`
    pub key: K::Expressions<S>,
    _elements: PhantomData<fn() -> E>,
}

impl<K: QueryElement, E: QueryElement> QueryElement for Grouping<K, E> {
    type Expressions<S> = GroupingExpressions<S, K, E>;

    fn expressions<S>(offset: &mut usize) -> GroupingExpressions<S, K, E> {
        GroupingExpressions { key: K::expressions(offset), _elements: PhantomData }
    }
}

impl<S, K: QueryElement, E> Clone for GroupingExpressions<S, K, E> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<S, K: QueryElement, E> Copy for GroupingExpressions<S, K, E> {}

impl<S, K: QueryElement, E> fmt::Debug for GroupingExpressions<S, K, E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("GroupingExpressions")
    }
}

/// Elements of a [`Grouping`], after
/// [`where_`](GroupingExpressions::where_).
#[must_use = "it does nothing until one of its aggregates is used"]
pub struct GroupElements<S, E> {
    filter: Option<ExpressionNode>,
    _types: PhantomData<fn(&S) -> E>,
}

impl<S, E> Clone for GroupElements<S, E> {
    fn clone(&self) -> Self {
        Self { filter: self.filter.clone(), _types: PhantomData }
    }
}

impl<S, E> fmt::Debug for GroupElements<S, E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("GroupElements").field(&self.filter).finish()
    }
}

/// One value of each element of a [`Grouping`], after
/// [`select`](GroupingExpressions::select).
#[must_use = "it does nothing until one of its aggregates is used"]
pub struct GroupValues<S, V> {
    selector: ExpressionNode,
    filter: Option<ExpressionNode>,
    is_distinct: bool,
    _types: PhantomData<fn(&S) -> V>,
}

impl<S, V> Clone for GroupValues<S, V> {
    fn clone(&self) -> Self {
        Self {
            selector: self.selector.clone(),
            filter: self.filter.clone(),
            is_distinct: self.is_distinct,
            _types: PhantomData,
        }
    }
}

impl<S, V> fmt::Debug for GroupValues<S, V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("GroupValues").field(&self.selector).finish()
    }
}

fn aggregate<S, R: PropertyValue>(
    aggregate: Aggregate,
    selector: Option<ExpressionNode>,
    filter: Option<ExpressionNode>,
    is_distinct: bool,
) -> Expression<S, R> {
    Expression::from_node(ExpressionNode::Aggregate(Aggregation {
        aggregate,
        selector: selector.map(NodeRef::new),
        filter: filter.map(NodeRef::new),
        is_distinct,
        db_type: R::DB_TYPE,
    }))
}

macro_rules! aggregates {
    ($self:ident => $elements:expr) => {
        /// `g.Where(p => ...)`: only the elements for which a condition is
        /// true.
        pub fn where_<N: Into<ExpressionNode>>(
            $self,
            predicate: impl FnOnce(E::Expressions<E>) -> Expression<E, bool, N>,
        ) -> GroupElements<S, E> {
            let mut elements: GroupElements<S, E> = $elements;
            let predicate = predicate(E::expressions(&mut 0)).into_node();
            elements.filter = Some(match elements.filter.take() {
                Some(earlier) => ExpressionNode::binary(BinaryOperator::AndAlso, earlier, predicate),
                None => predicate,
            });
            elements
        }

        /// `g.Select(p => p.Value)`: one value of each element. Useful for
        /// `g.select(|p| p.author_id).distinct().count()`.
        pub fn select<V: PropertyValue, N: Into<ExpressionNode>>(
            $self,
            selector: impl FnOnce(E::Expressions<E>) -> Expression<E, V, N>,
        ) -> GroupValues<S, V> {
            let elements: GroupElements<S, E> = $elements;
            GroupValues {
                selector: selector(E::expressions(&mut 0)).into_node(),
                filter: elements.filter,
                is_distinct: false,
                _types: PhantomData,
            }
        }

        /// `g.Count()`: the number of elements.
        pub fn count($self) -> Expression<S, i32> {
            let elements: GroupElements<S, E> = $elements;
            aggregate(Aggregate::Count, None, elements.filter, false)
        }

        /// `g.LongCount()`
        pub fn long_count($self) -> Expression<S, i64> {
            let elements: GroupElements<S, E> = $elements;
            aggregate(Aggregate::Count, None, elements.filter, false)
        }

        /// `g.Count(p => ...)`: the number of elements for which a condition
        /// is true.
        pub fn count_where<N: Into<ExpressionNode>>(
            $self,
            predicate: impl FnOnce(E::Expressions<E>) -> Expression<E, bool, N>,
        ) -> Expression<S, i32> {
            $self.where_(predicate).count()
        }

        /// `g.Min(p => p.Value)`: the smallest value, ignoring nulls.
        pub fn min<V: OrderedValue, N: Into<ExpressionNode>>(
            $self,
            selector: impl FnOnce(E::Expressions<E>) -> Expression<E, V, N>,
        ) -> Expression<S, V> {
            $self.select(selector).min()
        }

        /// `g.Max(p => p.Value)`: the largest value, ignoring nulls.
        pub fn max<V: OrderedValue, N: Into<ExpressionNode>>(
            $self,
            selector: impl FnOnce(E::Expressions<E>) -> Expression<E, V, N>,
        ) -> Expression<S, V> {
            $self.select(selector).max()
        }

        /// `g.Sum(p => p.Value)`: the sum, ignoring nulls.
        pub fn sum<V: SummableValue, N: Into<ExpressionNode>>(
            $self,
            selector: impl FnOnce(E::Expressions<E>) -> Expression<E, V, N>,
        ) -> Expression<S, V::Sum> {
            $self.select(selector).sum()
        }

        /// `g.Average(p => p.Value)`: the average, ignoring nulls.
        pub fn average<V: SummableValue, N: Into<ExpressionNode>>(
            $self,
            selector: impl FnOnce(E::Expressions<E>) -> Expression<E, V, N>,
        ) -> Expression<S, V::Average> {
            $self.select(selector).average()
        }
    };
}

/// A group has at least one element, but `min`, `max` and `average` have no
/// value if all are left out by [`where_`](Self::where_). Reading that is an
/// error, unless the type is an `Option`; see
/// [`to_nullable`](Expression::to_nullable).
impl<S, K: QueryElement, E: QueryElement> GroupingExpressions<S, K, E> {
    aggregates!(self => GroupElements { filter: None, _types: PhantomData });
}

/// `min`, `max` and `average` have no value if there are no elements. Reading
/// that is an error, unless the type is an `Option`; see
/// [`to_nullable`](Expression::to_nullable).
impl<S, E: QueryElement> GroupElements<S, E> {
    aggregates!(self => self);
}

impl<S, V: PropertyValue> GroupValues<S, V> {
    /// `Distinct()`: each value once.
    pub fn distinct(self) -> Self {
        Self { is_distinct: true, ..self }
    }

    fn count_as<R: PropertyValue>(self) -> Expression<S, R> {
        // Without `distinct`, the values make no difference. Null is one.
        aggregate(Aggregate::Count, self.is_distinct.then_some(self.selector), self.filter, self.is_distinct)
    }

    /// `Count()`: the number of values. Null counts too.
    pub fn count(self) -> Expression<S, i32> {
        self.count_as()
    }

    /// `LongCount()`
    pub fn long_count(self) -> Expression<S, i64> {
        self.count_as()
    }

    /// `Min()`: the smallest value, ignoring nulls.
    pub fn min(self) -> Expression<S, V>
    where
        V: OrderedValue,
    {
        aggregate(Aggregate::Min, Some(self.selector), self.filter, false)
    }

    /// `Max()`: the largest value, ignoring nulls.
    pub fn max(self) -> Expression<S, V>
    where
        V: OrderedValue,
    {
        aggregate(Aggregate::Max, Some(self.selector), self.filter, false)
    }

    /// `Sum()`: the sum, ignoring nulls.
    pub fn sum(self) -> Expression<S, V::Sum>
    where
        V: SummableValue,
    {
        aggregate(Aggregate::Sum, Some(self.selector), self.filter, self.is_distinct)
    }

    /// `Average()`: the average, ignoring nulls.
    pub fn average(self) -> Expression<S, V::Average>
    where
        V: SummableValue,
    {
        aggregate(Aggregate::Average, Some(self.selector), self.filter, self.is_distinct)
    }
}

impl Aggregation {
    /// Whether the result can be null, for groups whose elements have
    /// `columns`.
    pub fn is_nullable(&self, columns: &[crate::storage::QueryColumn]) -> bool {
        match self.aggregate {
            Aggregate::Min | Aggregate::Max | Aggregate::Average => {
                self.filter.is_some() || self.selector.as_ref().is_some_and(|s| s.is_nullable(columns))
            }
            Aggregate::Sum | Aggregate::Count => false,
        }
    }

    /// The type of the values that are aggregated, or `None` if they make no
    /// difference.
    pub fn selector_type(&self, columns: &[crate::storage::QueryColumn]) -> Option<DbType> {
        self.selector.as_ref().map(|s| s.db_type(columns))
    }
}
