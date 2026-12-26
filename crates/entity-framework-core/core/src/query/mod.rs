//! `System.Linq.Expressions` and `IQueryable`: queries as data, which a
//! provider translates or evaluates.

mod complex;
mod conversion;
mod element;
mod enumerable;
mod execute;
mod expression;
mod filters;
mod grouping;
mod include;
mod join;
mod node;
mod operand;
mod queryable;
mod values;

pub use complex::{ComplexOperand, ComplexPropertyExpression, OptionalComplexExpressions};
#[doc(hidden)]
pub use complex::{columns, complex_equal};
pub(crate) use element::Data;
#[doc(hidden)]
pub use element::{Layout, Rows, as_type, complex_layout, entity_layout, is_type};
pub use element::{
    NoTracking, Optional, OptionalExpressions, Projection, QueryElement, QueryResult, QueryTrackingBehavior,
    SqlQueryResult, TrackAll,
};
pub use enumerable::AsyncEnumerable;
pub use execute::UpdateSettersBuilder;
pub use expression::{Expression, Member, MemberExpression};
pub(crate) use filters::QueryFilters;
pub use grouping::{GroupElements, GroupValues, Grouping, GroupingExpressions};
pub use include::IncludableQueryable;
pub(crate) use include::{IncludeRoot, has_key, key_equals, load, load_owned, read_parts, sides};
pub use join::{CollectionSelector, JoinKey, Joined, Outer};
pub use node::{Aggregation, BinaryOperator, ExpressionNode, Method, NodeRef, UnaryOperator};
pub use operand::{Comparand, Operand};
pub use queryable::Queryable;
pub use values::{
    AddableValue, DateValue, IntegerValue, NonNullable, Nullability, NumericValue, OrderedValue, SummableValue,
    TextValue, TimeValue,
};
