//! The untyped tree behind an `Expression`.

use std::any::TypeId;
use std::mem;
use std::ops::Deref;
use std::sync::Arc;

use crate::storage::{Aggregate, QueryColumn};
use crate::value::{DbType, DbValue};

/// The tree of an [`Expression`](super::Expression), for database providers.
/// Clones share their parts.
///
/// Expressions follow C#: a comparison with null is `false`, except
/// that null equals null, and arithmetic with null is null. So a boolean
/// expression is never null, unless it is a nullable property.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum ExpressionNode {
    /// The column with this index. The columns of an entity are its
    /// properties, and [`QueryOperator`](crate::storage::QueryOperator) says
    /// which ones the rows have after each step of a query.
    Property(usize),
    /// A value of the application, and its type in case it is null.
    Constant(DbValue, DbType),
    /// An operator with one operand.
    Unary(UnaryOperator, NodeRef),
    /// An operator with two operands of the same type.
    Binary(BinaryOperator, NodeRef, NodeRef),
    /// `values.Contains(operand)`. The values can include null.
    In(NodeRef, Arc<[DbValue]>),
    /// A cast from one number type to another.
    Cast(NodeRef, DbType),
    /// A method or property of the first argument.
    Call(Method, Arc<[NodeRef]>),
    /// `test ? if_true : if_false`
    Conditional(NodeRef, NodeRef, NodeRef),
    /// An aggregate of a group. Providers never get this one: it is a column
    /// of [`QueryOperator::GroupBy`](crate::storage::QueryOperator::GroupBy).
    Aggregate(Aggregation),
}

/// `g.Sum(p => p.Value)`: a value that is computed from the rows of a group.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Aggregation {
    /// How to compute it.
    pub aggregate: Aggregate,
    /// The value of each row. Null is ignored, but
    /// [`Count`](Aggregate::Count) counts it. That is also the only one that
    /// can have no selector.
    pub selector: Option<NodeRef>,
    /// Which rows to use, or `None` for all.
    pub filter: Option<NodeRef>,
    /// Whether to use each value only once.
    pub is_distinct: bool,
    /// The type of the result.
    pub db_type: DbType,
}

/// An operand in an [`ExpressionNode`]. Clones share it.
///
/// Dropping one doesn't recurse, so a condition that was put together in a long
/// loop can't overflow the stack.
#[derive(Debug, Clone)]
pub struct NodeRef(Arc<ExpressionNode>);

impl NodeRef {
    /// Shares `node`.
    pub fn new(node: ExpressionNode) -> Self {
        Self(Arc::new(node))
    }
}

impl PartialEq for NodeRef {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || self.0 == other.0
    }
}

impl Deref for NodeRef {
    type Target = ExpressionNode;

    fn deref(&self) -> &ExpressionNode {
        &self.0
    }
}

impl Drop for NodeRef {
    fn drop(&mut self) {
        const LEAF: ExpressionNode = ExpressionNode::Property(0);
        // Moves what only this operand refers to into a list.
        fn take(node: &mut NodeRef, nodes: &mut Vec<ExpressionNode>) {
            if let Some(node) = Arc::get_mut(&mut node.0) {
                if !matches!(node, ExpressionNode::Property(_) | ExpressionNode::Constant(..)) {
                    nodes.push(mem::replace(node, LEAF));
                }
            }
        }
        let mut nodes = Vec::new();
        take(self, &mut nodes);
        while let Some(mut node) = nodes.pop() {
            match &mut node {
                ExpressionNode::Property(_) | ExpressionNode::Constant(..) => {}
                ExpressionNode::Unary(_, operand)
                | ExpressionNode::In(operand, _)
                | ExpressionNode::Cast(operand, _) => take(operand, &mut nodes),
                ExpressionNode::Binary(_, left, right) => {
                    take(left, &mut nodes);
                    take(right, &mut nodes);
                }
                ExpressionNode::Call(_, arguments) => {
                    if let Some(arguments) = Arc::get_mut(arguments) {
                        arguments.iter_mut().for_each(|a| take(a, &mut nodes));
                    }
                }
                ExpressionNode::Conditional(test, if_true, if_false) => {
                    for node in [test, if_true, if_false] {
                        take(node, &mut nodes);
                    }
                }
                ExpressionNode::Aggregate(aggregation) => {
                    for node in [&mut aggregation.selector, &mut aggregation.filter].into_iter().flatten() {
                        take(node, &mut nodes);
                    }
                }
            }
        }
    }
}

/// The operators of [`ExpressionNode::Unary`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum UnaryOperator {
    /// `!a`
    Not,
    /// `-a`
    Negate,
    /// `a == null`
    IsNull,
    /// `a is T`, for a discriminator. Providers never get this one: it becomes a
    /// comparison with the values of the type.
    IsType(TypeId),
}

/// `System.Linq.Expressions.ExpressionType`: the operators of
/// [`ExpressionNode::Binary`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum BinaryOperator {
    /// `a == b`
    Equal,
    /// `a != b`
    NotEqual,
    /// `a < b`
    LessThan,
    /// `a <= b`
    LessThanOrEqual,
    /// `a > b`
    GreaterThan,
    /// `a >= b`
    GreaterThanOrEqual,
    /// `a && b`
    AndAlso,
    /// `a || b`
    OrElse,
    /// `a + b`, which joins strings.
    Add,
    /// `a - b`
    Subtract,
    /// `a * b`
    Multiply,
    /// `a / b`, which drops the fraction of integers.
    Divide,
    /// `a % b`, for integers.
    Modulo,
    /// `a ?? b`
    Coalesce,
}

/// The methods and properties that can be called in a query.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Method {
    /// `string.Length`, in characters.
    Length,
    /// `string.ToLower()`
    ToLower,
    /// `string.ToUpper()`
    ToUpper,
    /// `string.Trim()`
    Trim,
    /// `string.TrimStart()`
    TrimStart,
    /// `string.TrimEnd()`
    TrimEnd,
    /// `string.Replace(oldValue, newValue)`. The text stays the same if the old
    /// value is empty.
    Replace,
    /// `string.Substring(startIndex, length)`, or up to the end without the
    /// third argument. What is outside of the text is left out: the result has
    /// the characters from `startIndex` to before `startIndex + length` that
    /// exist.
    Substring,
    /// `string.IndexOf(value)`, in characters: -1 if the text doesn't contain
    /// it, and 0 if the value is empty.
    IndexOf,
    /// `string.Contains(value)`
    Contains,
    /// `string.StartsWith(value)`
    StartsWith,
    /// `string.EndsWith(value)`
    EndsWith,
    /// `EF.Functions.Like(string, pattern)`, with an escape character as the
    /// optional third argument.
    Like,
    /// `DateTime.Year`
    Year,
    /// `DateTime.Month`
    Month,
    /// `DateTime.Day`
    Day,
    /// `DateTime.Hour`
    Hour,
    /// `DateTime.Minute`
    Minute,
    /// `DateTime.Second`
    Second,
}

impl BinaryOperator {
    /// Whether the operator compares its operands.
    pub fn is_comparison(self) -> bool {
        matches!(self, Self::Equal | Self::NotEqual) || self.is_relational()
    }

    /// Whether the operator needs values that have an order: `<`, `<=`, `>`
    /// and `>=`.
    pub fn is_relational(self) -> bool {
        matches!(self, Self::LessThan | Self::LessThanOrEqual | Self::GreaterThan | Self::GreaterThanOrEqual)
    }

    /// Whether the operator is `&&` or `||`.
    pub fn is_logical(self) -> bool {
        matches!(self, Self::AndAlso | Self::OrElse)
    }

    /// Whether the operator calculates: the result is null if an operand is.
    pub fn is_arithmetic(self) -> bool {
        matches!(self, Self::Add | Self::Subtract | Self::Multiply | Self::Divide | Self::Modulo)
    }
}

impl Method {
    /// Whether the method returns a `bool`: `false` if an argument is null.
    /// The others return null then.
    pub fn is_condition(self) -> bool {
        self.db_type() == DbType::Boolean
    }

    /// The type that the method returns.
    pub fn db_type(self) -> DbType {
        match self {
            Self::ToLower
            | Self::ToUpper
            | Self::Trim
            | Self::TrimStart
            | Self::TrimEnd
            | Self::Replace
            | Self::Substring => DbType::String,
            Self::Contains | Self::StartsWith | Self::EndsWith | Self::Like => DbType::Boolean,
            _ => DbType::Int32,
        }
    }
}

impl ExpressionNode {
    /// `Expression.Type`: the type of the values, for rows with these columns.
    pub fn db_type(&self, columns: &[QueryColumn]) -> DbType {
        match self {
            Self::Property(index) => columns[*index].db_type,
            Self::Constant(_, db_type) | Self::Cast(_, db_type) => *db_type,
            Self::Unary(UnaryOperator::Negate, operand) => operand.db_type(columns),
            Self::Binary(operator, left, _) if !operator.is_comparison() && !operator.is_logical() => {
                left.db_type(columns)
            }
            Self::Call(method, _) => method.db_type(),
            Self::Conditional(_, if_true, _) => if_true.db_type(columns),
            Self::Aggregate(aggregation) => aggregation.db_type,
            Self::Unary(..) | Self::Binary(..) | Self::In(..) => DbType::Boolean,
        }
    }

    /// Whether a value can be null, for rows with these columns.
    pub fn is_nullable(&self, columns: &[QueryColumn]) -> bool {
        match self {
            Self::Property(index) => columns[*index].is_nullable,
            Self::Constant(value, _) => value.is_null(),
            Self::Unary(UnaryOperator::Negate, operand) | Self::Cast(operand, _) => operand.is_nullable(columns),
            Self::Binary(BinaryOperator::Coalesce, left, right) => {
                left.is_nullable(columns) && right.is_nullable(columns)
            }
            Self::Binary(operator, left, right) if operator.is_arithmetic() => {
                left.is_nullable(columns) || right.is_nullable(columns)
            }
            Self::Call(method, arguments) if !method.is_condition() => arguments.iter().any(|a| a.is_nullable(columns)),
            Self::Conditional(_, if_true, if_false) => if_true.is_nullable(columns) || if_false.is_nullable(columns),
            Self::Aggregate(aggregation) => aggregation.is_nullable(columns),
            Self::Unary(..) | Self::Binary(..) | Self::In(..) | Self::Call(..) => false,
        }
    }

    pub(crate) fn unary(operator: UnaryOperator, operand: Self) -> Self {
        Self::Unary(operator, NodeRef::new(operand))
    }

    pub(crate) fn binary(operator: BinaryOperator, left: Self, right: Self) -> Self {
        Self::Binary(operator, NodeRef::new(left), NodeRef::new(right))
    }

    pub(crate) fn conditional(test: Self, if_true: Self, if_false: Self) -> Self {
        Self::Conditional(NodeRef::new(test), NodeRef::new(if_true), NodeRef::new(if_false))
    }

    /// The operands, in order.
    pub fn operands(&self) -> impl Iterator<Item = &ExpressionNode> {
        let (operands, arguments): ([Option<&NodeRef>; 3], &[NodeRef]) = match self {
            Self::Property(_) | Self::Constant(..) => ([None; 3], &[]),
            Self::Unary(_, operand) | Self::In(operand, _) | Self::Cast(operand, _) => {
                ([Some(operand), None, None], &[])
            }
            Self::Binary(_, left, right) => ([Some(left), Some(right), None], &[]),
            Self::Call(_, arguments) => ([None; 3], arguments),
            Self::Conditional(test, if_true, if_false) => ([Some(test), Some(if_true), Some(if_false)], &[]),
            Self::Aggregate(aggregation) => ([aggregation.selector.as_ref(), aggregation.filter.as_ref(), None], &[]),
        };
        operands.into_iter().flatten().chain(arguments).map(|node| &**node)
    }

    /// The same expression with a column for each aggregate: those from
    /// `first_column` on have the values of `aggregations`, to which new ones
    /// are added.
    pub(crate) fn hoist_aggregates(self, aggregations: &mut Vec<Aggregation>, first_column: usize) -> Self {
        if self.is_shallow() {
            return self.hoist(aggregations, first_column);
        }
        match self.balance() {
            Some(balanced) => balanced.hoist(aggregations, first_column),
            // Running the query is an error.
            None => self,
        }
    }

    fn hoist(&self, aggregations: &mut Vec<Aggregation>, first_column: usize) -> Self {
        let mut hoist = |node: &NodeRef| NodeRef::new(node.hoist(aggregations, first_column));
        match self {
            Self::Property(_) | Self::Constant(..) => self.clone(),
            Self::Unary(operator, operand) => Self::Unary(*operator, hoist(operand)),
            Self::In(operand, values) => Self::In(hoist(operand), values.clone()),
            Self::Cast(operand, db_type) => Self::Cast(hoist(operand), *db_type),
            Self::Call(method, arguments) => Self::Call(*method, arguments.iter().map(hoist).collect()),
            Self::Binary(operator, left, right) => {
                let left = hoist(left);
                Self::Binary(*operator, left, hoist(right))
            }
            Self::Conditional(test, if_true, if_false) => {
                let (test, if_true) = (hoist(test), hoist(if_true));
                Self::Conditional(test, if_true, hoist(if_false))
            }
            Self::Aggregate(aggregation) => {
                let index = aggregations.iter().position(|a| a == aggregation).unwrap_or_else(|| {
                    aggregations.push(aggregation.clone());
                    aggregations.len() - 1
                });
                Self::Property(first_column + index)
            }
        }
    }

    /// The number of nodes from this one to the furthest one below it.
    fn depth(&self) -> usize {
        let mut nodes = vec![(self, 1)];
        let mut deepest = 0;
        while let Some((node, depth)) = nodes.pop() {
            deepest = deepest.max(depth);
            nodes.extend(node.operands().map(|operand| (operand, depth + 1)));
        }
        deepest
    }

    /// Whether [`balance`](Self::balance) isn't needed.
    pub(crate) fn is_shallow(&self) -> bool {
        self.depth() <= BALANCED_DEPTH
    }

    /// The same expression, not so deep that a provider that recurses into it
    /// could overflow the stack. A condition from a loop, such as
    /// `((a || b) || c) || d`, becomes `(a || b) || (c || d)`. Returns `None`
    /// if that isn't enough.
    pub(crate) fn balance(&self) -> Option<Self> {
        let balanced = self.rebuild(MAX_DEPTH)?;
        (balanced.depth() <= MAX_DEPTH).then_some(balanced)
    }

    /// `limit` is how many levels can still follow.
    fn rebuild(&self, limit: usize) -> Option<Self> {
        let limit = limit.checked_sub(1)?;
        let rebuild = |node: &NodeRef| Some(NodeRef::new(node.rebuild(limit)?));
        Some(match self {
            Self::Property(_) | Self::Constant(..) => self.clone(),
            Self::Unary(operator, operand) => Self::Unary(*operator, rebuild(operand)?),
            Self::In(operand, values) => Self::In(rebuild(operand)?, values.clone()),
            Self::Cast(operand, db_type) => Self::Cast(rebuild(operand)?, *db_type),
            Self::Call(method, arguments) => Self::Call(*method, arguments.iter().map(rebuild).collect::<Option<_>>()?),
            Self::Binary(operator, ..) if operator.is_logical() => {
                let mut conditions = Vec::new();
                let mut nodes = vec![self];
                while let Some(node) = nodes.pop() {
                    match node {
                        Self::Binary(other, left, right) if other == operator => nodes.extend([&**right, &**left]),
                        _ => conditions.push(node.rebuild(limit)?),
                    }
                }
                // Joins neighbors until one is left, which keeps the order.
                while conditions.len() > 1 {
                    let mut rest = conditions.into_iter();
                    let mut joined = Vec::with_capacity(rest.len().div_ceil(2));
                    while let Some(left) = rest.next() {
                        joined.push(match rest.next() {
                            Some(right) => Self::binary(*operator, left, right),
                            None => left,
                        });
                    }
                    conditions = joined;
                }
                conditions.pop()?
            }
            Self::Binary(operator, left, right) => Self::Binary(*operator, rebuild(left)?, rebuild(right)?),
            Self::Conditional(test, if_true, if_false) => {
                Self::Conditional(rebuild(test)?, rebuild(if_true)?, rebuild(if_false)?)
            }
            Self::Aggregate(aggregation) => {
                let rebuild = |node: &Option<NodeRef>| match node {
                    Some(node) => rebuild(node).map(Some),
                    None => Some(None),
                };
                let (selector, filter) = (rebuild(&aggregation.selector)?, rebuild(&aggregation.filter)?);
                Self::Aggregate(Aggregation { selector, filter, ..aggregation.clone() })
            }
        })
    }
}

/// Deeper expressions are balanced.
const BALANCED_DEPTH: usize = 64;

/// Deeper expressions are errors. Providers need up to 2 KB of the stack for a
/// level in a debug build, and threads usually have 2 MB.
const MAX_DEPTH: usize = 256;
