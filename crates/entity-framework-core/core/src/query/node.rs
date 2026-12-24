//! The untyped tree behind an `Expression`.

use std::mem;
use std::ops::Deref;
use std::sync::Arc;

use crate::metadata::EntityType;
use crate::value::{DbType, DbValue};

/// The tree of an [`Expression`](super::Expression), for database providers.
/// Clones share their parts.
///
/// Expressions follow C#: a comparison with null is `false`, except
/// that null equals null, and arithmetic with null is null. So a boolean
/// expression is never null, unless it is a nullable property.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum ExpressionNode {
    /// The property with this index.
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
    Call(Method, Arc<[ExpressionNode]>),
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
                        nodes.extend(arguments.iter_mut().map(|a| mem::replace(a, LEAF)));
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
}

impl Method {
    /// The type that the method returns.
    pub fn db_type(self) -> DbType {
        match self {
            Self::ToLower | Self::ToUpper | Self::Trim => DbType::String,
            Self::Contains | Self::StartsWith | Self::EndsWith | Self::Like => DbType::Boolean,
            _ => DbType::Int32,
        }
    }
}

impl ExpressionNode {
    /// `Expression.Type`: the type of the values, for entities of
    /// `entity_type`.
    pub fn db_type(&self, entity_type: &EntityType) -> DbType {
        match self {
            Self::Property(index) => entity_type.properties()[*index].db_type(),
            Self::Constant(_, db_type) | Self::Cast(_, db_type) => *db_type,
            Self::Unary(UnaryOperator::Negate, operand) => operand.db_type(entity_type),
            Self::Binary(operator, left, _) if !operator.is_comparison() && !operator.is_logical() => {
                left.db_type(entity_type)
            }
            Self::Call(method, _) => method.db_type(),
            Self::Unary(..) | Self::Binary(..) | Self::In(..) => DbType::Boolean,
        }
    }

    /// Whether a value can be null.
    pub fn is_nullable(&self, entity_type: &EntityType) -> bool {
        match self {
            Self::Property(index) => entity_type.properties()[*index].is_nullable(),
            Self::Constant(value, _) => value.is_null(),
            Self::Unary(UnaryOperator::Negate, operand) | Self::Cast(operand, _) => operand.is_nullable(entity_type),
            Self::Binary(BinaryOperator::Coalesce, left, right) => {
                left.is_nullable(entity_type) && right.is_nullable(entity_type)
            }
            Self::Binary(operator, left, right) if !operator.is_comparison() && !operator.is_logical() => {
                left.is_nullable(entity_type) || right.is_nullable(entity_type)
            }
            Self::Call(method, arguments) if method.db_type() != DbType::Boolean => {
                arguments.iter().any(|a| a.is_nullable(entity_type))
            }
            Self::Unary(..) | Self::Binary(..) | Self::In(..) | Self::Call(..) => false,
        }
    }

    pub(crate) fn unary(operator: UnaryOperator, operand: Self) -> Self {
        Self::Unary(operator, NodeRef::new(operand))
    }

    pub(crate) fn binary(operator: BinaryOperator, left: Self, right: Self) -> Self {
        Self::Binary(operator, NodeRef::new(left), NodeRef::new(right))
    }

    /// The operands, in order.
    pub fn operands(&self) -> impl Iterator<Item = &ExpressionNode> {
        let (first, second, arguments): (Option<&Self>, Option<&Self>, &[Self]) = match self {
            Self::Property(_) | Self::Constant(..) => (None, None, &[]),
            Self::Unary(_, operand) | Self::In(operand, _) | Self::Cast(operand, _) => (Some(operand), None, &[]),
            Self::Binary(_, left, right) => (Some(left), Some(right), &[]),
            Self::Call(_, arguments) => (None, None, arguments),
        };
        first.into_iter().chain(second).chain(arguments)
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
            Self::Call(method, arguments) => {
                Self::Call(*method, arguments.iter().map(|a| a.rebuild(limit)).collect::<Option<_>>()?)
            }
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
        })
    }
}

/// Deeper expressions are balanced.
const BALANCED_DEPTH: usize = 64;

/// Deeper expressions are errors. Providers need up to 2 KB of the stack for a
/// level in a debug build, and threads usually have 2 MB.
const MAX_DEPTH: usize = 256;
