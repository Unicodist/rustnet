//! `Expression`

use std::fmt;
use std::marker::PhantomData;
use std::ops::{Add, BitAnd, BitOr, Div, Mul, Neg, Not, Rem, Sub};

use super::node::{BinaryOperator, ExpressionNode, Method, NodeRef, UnaryOperator};
use super::operand::{Comparand, Operand};
use super::values::{
    AddableValue, DateValue, IntegerValue, NonNullable, NumericValue, OrderedValue, TextValue, TimeValue,
};
use crate::value::PropertyValue;

/// `Expression<Func<E, T>>`: a `T` that the database computes for every
/// element `E` of a query, usually an entity.
///
/// The lambdas of a [query](super::Queryable) return one. They start with a
/// property, such as `b.rating`, and go on with the methods and operators
/// below. Rust can't overload `==`, `>` and `&&`, so these are methods:
///
/// | C# | rustnet |
/// |---|---|
/// | `b.Rating == 5`, `!=` | `b.rating.eq(5)`, `ne` |
/// | `b.Rating > 3`, `>=`, `<`, `<=` | `b.rating.gt(3)`, `ge`, `lt`, `le` |
/// | `b.Rating == null` | `b.rating.eq(None)` |
/// | `p && q`, `p \|\| q`, `!p` | `p.and(q)` or `p & q`, `p.or(q)` or `p \| q`, `!p` |
/// | `b.Price * 2 + b.Tax` | `b.price * 2.0 + b.tax` |
/// | `b.Rating ?? 0` | `b.rating.get_value_or_default(0)` |
/// | `b.Rating > 3 ? "good" : "bad"` | `Expression::condition(b.rating.gt(3), "good", "bad")` |
/// | `(double)b.Rating` | `b.rating.cast::<f64>()` |
/// | `ids.Contains(b.BlogId)` | `b.blog_id.is_in(ids)` |
/// | `b.Url.Contains("dotnet")` | `b.url.contains("dotnet")` |
/// | `b.Url.Substring(8)`, `b.Url.Substring(0, 5)` | `b.url.substring_from(8)`, `b.url.substring(0, 5)` |
/// | `b.Url.Replace("http:", "https:")`, `b.Url.IndexOf(":")` | `b.url.replace("http:", "https:")`, `b.url.index_of(":")` |
/// | `b.Created.Year` | `b.created.year()` |
///
/// Null works as in C#, not as in SQL: a comparison with null is `false`,
/// `!` of that is `true`, and null equals null.
///
/// A condition can be kept in a function, to use it in several queries:
///
/// ```
/// use rustnet_entity_framework_core::{Entity, Expression};
///
/// #[derive(Entity)]
/// struct Blog {
///     blog_id: i32,
///     url: String,
///     rating: Option<i32>,
/// }
///
/// fn is_popular(blog: <Blog as Entity>::Properties) -> Expression<Blog, bool> {
///     blog.rating.ge(4).and(blog.url.starts_with("https://"))
/// }
/// // db.blogs.where_(is_popular)
/// ```
///
/// `N` is [`Member`] for an expression that is just a property.
#[must_use = "an expression does nothing until it is used in a query"]
pub struct Expression<E, T, N = ExpressionNode> {
    pub(super) node: N,
    _types: PhantomData<fn(&E) -> T>,
}

/// The `N` of a [`MemberExpression`].
#[derive(Debug, Clone, Copy)]
pub struct Member {
    index: usize,
    name: &'static str,
}

impl From<Member> for ExpressionNode {
    fn from(member: Member) -> Self {
        Self::Property(member.index)
    }
}

/// `System.Linq.Expressions.MemberExpression`: an [`Expression`] that names
/// the property `T` of the element `E`. `#[derive(Entity)]` makes one for every
/// property, so `|b| b.url` can say which property is meant.
pub type MemberExpression<E, T> = Expression<E, T, Member>;

impl<E, T> MemberExpression<E, T> {
    /// For implementations of [`Entity`](crate::Entity): the property at
    /// `index`.
    pub const fn new(index: usize, name: &'static str) -> Self {
        Self { node: Member { index, name }, _types: PhantomData }
    }

    /// The position of the property in the entity.
    pub fn index(&self) -> usize {
        self.node.index
    }

    /// The name of the property.
    pub fn name(&self) -> &'static str {
        self.node.name
    }
}

impl<E, T: PropertyValue> Expression<E, T> {
    /// `Expression.Constant(value)`: the same value for every entity. Useful
    /// as the start of a condition that is put together in a loop:
    /// `Expression::constant(false)`.
    pub fn constant(value: T) -> Self {
        Self::from_node(ExpressionNode::Constant(value.to_db_value(), T::DB_TYPE))
    }
}

impl<E, T> Expression<E, T> {
    pub(super) fn from_node(node: ExpressionNode) -> Self {
        Self { node, _types: PhantomData }
    }

    /// `test ? if_true : if_false`
    ///
    /// ```
    /// # use rustnet_entity_framework_core::*;
    /// # #[derive(Entity)]
    /// # struct Blog { blog_id: i32, rating: Option<i32> }
    /// # fn example(blogs: &DbSet<Blog>) {
    /// let grades: Queryable<String> =
    ///     blogs.select(|b| Expression::condition(b.rating.gt(3), "good", "not so good"));
    /// # }
    /// ```
    pub fn condition(test: impl Operand<E, bool>, if_true: impl Operand<E, T>, if_false: impl Operand<E, T>) -> Self {
        Self::from_node(ExpressionNode::conditional(test.into_node(), if_true.into_node(), if_false.into_node()))
    }

    fn binary(operator: BinaryOperator, left: impl Into<ExpressionNode>, right: ExpressionNode) -> Self {
        Self::from_node(ExpressionNode::binary(operator, left.into(), right))
    }

    fn call<const COUNT: usize>(method: Method, arguments: [ExpressionNode; COUNT]) -> Self {
        Self::from_node(ExpressionNode::Call(method, arguments.into_iter().map(NodeRef::new).collect()))
    }
}

impl<E, T, N: Into<ExpressionNode>> Expression<E, T, N> {
    /// The tree, for database providers.
    pub fn into_node(self) -> ExpressionNode {
        self.node.into()
    }

    /// `a == b`. Null equals null.
    pub fn eq(self, other: impl Comparand<E, T>) -> Expression<E, bool> {
        Expression::binary(BinaryOperator::Equal, self.node, other.into_node())
    }

    /// `a != b`: the opposite of [`eq`](Self::eq), so null isn't equal to any
    /// value.
    pub fn ne(self, other: impl Comparand<E, T>) -> Expression<E, bool> {
        Expression::binary(BinaryOperator::NotEqual, self.node, other.into_node())
    }

    /// `values.Contains(a)`: whether the value is one of a list.
    ///
    /// ```
    /// # use rustnet_entity_framework_core::*;
    /// # #[derive(Entity)]
    /// # struct Blog { blog_id: i32, url: String }
    /// # fn example(blogs: &DbSet<Blog>) {
    /// let ids = vec![1, 5, 7];
    /// let query = blogs.where_(|b| b.blog_id.is_in(&ids));
    /// # }
    /// ```
    pub fn is_in<V: Operand<E, T>>(self, values: impl IntoIterator<Item = V>) -> Expression<E, bool> {
        let node = self.node.into();
        let mut constants = Vec::new();
        let mut others = Vec::new();
        for value in values {
            match value.into_node() {
                ExpressionNode::Constant(value, _) => constants.push(value),
                other => others.push(other),
            }
        }
        let is_constant = ExpressionNode::In(NodeRef::new(node.clone()), constants.into());
        Expression::from_node(others.into_iter().fold(is_constant, |result, other| {
            let equal = ExpressionNode::binary(BinaryOperator::Equal, node.clone(), other);
            ExpressionNode::binary(BinaryOperator::OrElse, result, equal)
        }))
    }
}

/// The order of texts is that of their characters' numbers (ordinal), so `"Z"`
/// comes before `"a"`.
impl<E, T: OrderedValue, N: Into<ExpressionNode>> Expression<E, T, N> {
    /// `a < b`
    pub fn lt(self, other: impl Comparand<E, T>) -> Expression<E, bool> {
        Expression::binary(BinaryOperator::LessThan, self.node, other.into_node())
    }

    /// `a <= b`
    pub fn le(self, other: impl Comparand<E, T>) -> Expression<E, bool> {
        Expression::binary(BinaryOperator::LessThanOrEqual, self.node, other.into_node())
    }

    /// `a > b`
    pub fn gt(self, other: impl Comparand<E, T>) -> Expression<E, bool> {
        Expression::binary(BinaryOperator::GreaterThan, self.node, other.into_node())
    }

    /// `a >= b`
    pub fn ge(self, other: impl Comparand<E, T>) -> Expression<E, bool> {
        Expression::binary(BinaryOperator::GreaterThanOrEqual, self.node, other.into_node())
    }
}

impl<E, N: Into<ExpressionNode>> Expression<E, bool, N> {
    /// `a && b`, the same as `a & b`.
    pub fn and(self, other: impl Operand<E, bool>) -> Expression<E, bool> {
        Expression::binary(BinaryOperator::AndAlso, self.node, other.into_node())
    }

    /// `a || b`, the same as `a | b`.
    pub fn or(self, other: impl Operand<E, bool>) -> Expression<E, bool> {
        Expression::binary(BinaryOperator::OrElse, self.node, other.into_node())
    }
}

impl<E, T: NonNullable, N: Into<ExpressionNode>> Expression<E, Option<T>, N> {
    /// `a.HasValue`, or `a != null`.
    pub fn has_value(self) -> Expression<E, bool> {
        !Expression::from_node(ExpressionNode::unary(UnaryOperator::IsNull, self.node.into()))
    }

    /// `a ?? b` or `a.GetValueOrDefault(b)`: the value, or another one if it
    /// is null.
    pub fn get_value_or_default(self, default_value: impl Operand<E, T>) -> Expression<E, T> {
        Expression::binary(BinaryOperator::Coalesce, self.node, default_value.into_node())
    }
}

impl<E, T: NonNullable, N: Into<ExpressionNode>> Expression<E, T, N> {
    /// `(int?)a`: the same value as an `Option`. With it, `max_async` returns
    /// `None` if there are no entities, instead of an error.
    pub fn to_nullable(self) -> Expression<E, Option<T>> {
        Expression::from_node(self.node.into())
    }
}

impl<E, T: NumericValue, N: Into<ExpressionNode>> Expression<E, T, N> {
    /// `(double)a`: converts a number to another type. The fraction is
    /// dropped when that is an integer.
    pub fn cast<U: NumericValue + NonNullable>(self) -> Expression<E, T::With<U>> {
        Expression::from_node(ExpressionNode::Cast(NodeRef::new(self.node.into()), U::DB_TYPE))
    }
}

/// `System.String`. Searching distinguishes between upper and lower case. A
/// text that is null contains nothing.
impl<E, T: TextValue, N: Into<ExpressionNode>> Expression<E, T, N> {
    /// `a.Contains(value)`
    pub fn contains(self, value: impl Operand<E, String>) -> Expression<E, bool> {
        Expression::call(Method::Contains, [self.node.into(), value.into_node()])
    }

    /// `a.StartsWith(value)`
    pub fn starts_with(self, value: impl Operand<E, String>) -> Expression<E, bool> {
        Expression::call(Method::StartsWith, [self.node.into(), value.into_node()])
    }

    /// `a.EndsWith(value)`
    pub fn ends_with(self, value: impl Operand<E, String>) -> Expression<E, bool> {
        Expression::call(Method::EndsWith, [self.node.into(), value.into_node()])
    }

    /// `EF.Functions.Like(a, pattern)`: SQL's `LIKE`. `%` in the pattern
    /// stands for any text and `_` for any character. The database decides
    /// whether case matters; for SQLite, and in memory, it doesn't.
    pub fn like(self, pattern: impl Operand<E, String>) -> Expression<E, bool> {
        Expression::call(Method::Like, [self.node.into(), pattern.into_node()])
    }

    /// `EF.Functions.Like(a, pattern, escapeCharacter)`: `%` and `_` stand for
    /// themselves after the escape character.
    pub fn like_with_escape(self, pattern: impl Operand<E, String>, escape_character: char) -> Expression<E, bool> {
        let escape = Operand::<E, String>::into_node(escape_character.to_string());
        Expression::call(Method::Like, [self.node.into(), pattern.into_node(), escape])
    }

    /// `string.IsNullOrEmpty(a)`
    pub fn is_null_or_empty(self) -> Expression<E, bool> {
        let node = self.node.into();
        let is_null = ExpressionNode::unary(UnaryOperator::IsNull, node.clone());
        let is_empty = ExpressionNode::binary(BinaryOperator::Equal, node, Operand::<E, String>::into_node(""));
        Expression::binary(BinaryOperator::OrElse, is_null, is_empty)
    }

    /// `a.Length`: the number of characters. Databases count code points, and
    /// so does this; .NET counts UTF-16 code units.
    pub fn length(self) -> Expression<E, T::With<i32>> {
        Expression::call(Method::Length, [self.node.into()])
    }

    /// `a.ToLower()`. SQLite only converts the letters of ASCII.
    pub fn to_lower(self) -> Expression<E, T> {
        Expression::call(Method::ToLower, [self.node.into()])
    }

    /// `a.ToUpper()`. SQLite only converts the letters of ASCII.
    pub fn to_upper(self) -> Expression<E, T> {
        Expression::call(Method::ToUpper, [self.node.into()])
    }

    /// `a.Trim()`: without spaces at the start and end. Other white space
    /// stays, as in SQL.
    pub fn trim(self) -> Expression<E, T> {
        Expression::call(Method::Trim, [self.node.into()])
    }

    /// `a.TrimStart()`: like [`trim`](Self::trim), only at the start.
    pub fn trim_start(self) -> Expression<E, T> {
        Expression::call(Method::TrimStart, [self.node.into()])
    }

    /// `a.TrimEnd()`: like [`trim`](Self::trim), only at the end.
    pub fn trim_end(self) -> Expression<E, T> {
        Expression::call(Method::TrimEnd, [self.node.into()])
    }

    /// `string.IsNullOrWhiteSpace(a)`. What counts as white space is the same
    /// as for [`trim`](Self::trim).
    pub fn is_null_or_white_space(self) -> Expression<E, bool> {
        self.trim().is_null_or_empty()
    }

    /// `a.Replace(oldValue, newValue)`: replaces every occurrence. An
    /// `old_value` that is empty changes nothing; .NET fails then.
    pub fn replace(self, old_value: impl Operand<E, String>, new_value: impl Operand<E, String>) -> Expression<E, T> {
        Expression::call(Method::Replace, [self.node.into(), old_value.into_node(), new_value.into_node()])
    }

    /// `a.Substring(startIndex, length)`, in characters. The first one has the
    /// index 0. .NET fails if the text is too short; here, the result is
    /// shorter then, as in SQL.
    ///
    /// ```
    /// # use rustnet_entity_framework_core::*;
    /// # #[derive(Entity)]
    /// # struct Blog { blog_id: i32, url: String }
    /// # fn example(blogs: &DbSet<Blog>) {
    /// let schemes: Queryable<String> = blogs.select(|b| b.url.substring(0, b.url.index_of(":")));
    /// # }
    /// ```
    pub fn substring(self, start_index: impl Operand<E, i32>, length: impl Operand<E, i32>) -> Expression<E, T> {
        Expression::call(Method::Substring, [self.node.into(), start_index.into_node(), length.into_node()])
    }

    /// `a.Substring(startIndex)`: the text from this character on. Empty if the
    /// text is too short.
    pub fn substring_from(self, start_index: impl Operand<E, i32>) -> Expression<E, T> {
        Expression::call(Method::Substring, [self.node.into(), start_index.into_node()])
    }

    /// `a.IndexOf(value)`: the index of the first character of `value`, or -1 if
    /// the text doesn't contain it.
    pub fn index_of(self, value: impl Operand<E, String>) -> Expression<E, T::With<i32>> {
        Expression::call(Method::IndexOf, [self.node.into(), value.into_node()])
    }
}

impl<E, T: DateValue, N: Into<ExpressionNode>> Expression<E, T, N> {
    /// `a.Year`
    pub fn year(self) -> Expression<E, T::With<i32>> {
        Expression::call(Method::Year, [self.node.into()])
    }

    /// `a.Month`, from 1 to 12
    pub fn month(self) -> Expression<E, T::With<i32>> {
        Expression::call(Method::Month, [self.node.into()])
    }

    /// `a.Day`: the day of the month
    pub fn day(self) -> Expression<E, T::With<i32>> {
        Expression::call(Method::Day, [self.node.into()])
    }
}

impl<E, T: TimeValue, N: Into<ExpressionNode>> Expression<E, T, N> {
    /// `a.Hour`
    pub fn hour(self) -> Expression<E, T::With<i32>> {
        Expression::call(Method::Hour, [self.node.into()])
    }

    /// `a.Minute`
    pub fn minute(self) -> Expression<E, T::With<i32>> {
        Expression::call(Method::Minute, [self.node.into()])
    }

    /// `a.Second`
    pub fn second(self) -> Expression<E, T::With<i32>> {
        Expression::call(Method::Second, [self.node.into()])
    }
}

macro_rules! operators {
    ($($trait:ident::$method:ident, $value:ident => $operator:ident;)*) => {$(
        impl<E, T: $value, N: Into<ExpressionNode>, R: Operand<E, T>> $trait<R> for Expression<E, T, N> {
            type Output = Expression<E, T>;

            fn $method(self, other: R) -> Expression<E, T> {
                Expression::binary(BinaryOperator::$operator, self.node, other.into_node())
            }
        }
    )*};
}
operators! {
    Add::add, AddableValue => Add;
    Sub::sub, NumericValue => Subtract;
    Mul::mul, NumericValue => Multiply;
    Div::div, NumericValue => Divide;
    Rem::rem, IntegerValue => Modulo;
}

impl<E, T: NumericValue, N: Into<ExpressionNode>> Neg for Expression<E, T, N> {
    type Output = Expression<E, T>;

    fn neg(self) -> Expression<E, T> {
        Expression::from_node(ExpressionNode::unary(UnaryOperator::Negate, self.node.into()))
    }
}

impl<E, N: Into<ExpressionNode>> Not for Expression<E, bool, N> {
    type Output = Expression<E, bool>;

    fn not(self) -> Expression<E, bool> {
        Expression::from_node(ExpressionNode::unary(UnaryOperator::Not, self.node.into()))
    }
}

impl<E, N: Into<ExpressionNode>, R: Operand<E, bool>> BitAnd<R> for Expression<E, bool, N> {
    type Output = Expression<E, bool>;

    fn bitand(self, other: R) -> Expression<E, bool> {
        self.and(other)
    }
}

impl<E, N: Into<ExpressionNode>, R: Operand<E, bool>> BitOr<R> for Expression<E, bool, N> {
    type Output = Expression<E, bool>;

    fn bitor(self, other: R) -> Expression<E, bool> {
        self.or(other)
    }
}

impl<E, T, N: Clone> Clone for Expression<E, T, N> {
    fn clone(&self) -> Self {
        Self { node: self.node.clone(), _types: PhantomData }
    }
}

impl<E, T, N: Copy> Copy for Expression<E, T, N> {}

impl<E, T, N: fmt::Debug> fmt::Debug for Expression<E, T, N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Expression").field(&self.node).finish()
    }
}
