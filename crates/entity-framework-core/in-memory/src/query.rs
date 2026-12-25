//! Runs queries: what LINQ to Objects does in .NET.

use std::borrow::Cow;
use std::cmp::Ordering::{Greater, Less};

use rustnet_entity_framework_core::query::{BinaryOperator, ExpressionNode, Method, UnaryOperator};
use rustnet_entity_framework_core::storage::{Aggregate, Query, QueryOperator, QueryResultKind};
use rustnet_entity_framework_core::{DbType, DbValue};
use rustnet_system::{Decimal, Exception, Result};

use crate::store::Row;

const TRUE: DbValue = DbValue::Boolean(true);

pub(crate) fn run<'a>(query: &Query, rows: impl Iterator<Item = &'a Row>) -> Result<Vec<Row>> {
    let mut rows: Vec<&Row> = rows.collect();
    for operator in &query.operators {
        match operator {
            QueryOperator::Where(predicate) => {
                let mut kept = Vec::new();
                for row in rows {
                    if is_true(predicate, row)? {
                        kept.push(row);
                    }
                }
                rows = kept;
            }
            QueryOperator::OrderBy(orderings) => {
                let mut keyed = Vec::with_capacity(rows.len());
                for row in rows {
                    let keys: Vec<_> = orderings.iter().map(|o| evaluate(&o.key, row)).collect::<Result<_>>()?;
                    keyed.push((keys, row));
                }
                // Stable, like `Enumerable.OrderBy`.
                keyed.sort_by(|(a, _), (b, _)| {
                    let keys = orderings.iter().zip(a.iter().zip(b));
                    let mut compared = keys.map(|(ordering, (a, b))| {
                        let order = a.compare_to(b);
                        if ordering.is_descending { order.reverse() } else { order }
                    });
                    compared.find(|o| o.is_ne()).unwrap_or(std::cmp::Ordering::Equal)
                });
                rows = keyed.into_iter().map(|(_, row)| row).collect();
            }
            QueryOperator::Limit { offset, limit } => {
                let length = |n: u64| usize::try_from(n).unwrap_or(usize::MAX);
                rows.drain(..length(*offset).min(rows.len()));
                rows.truncate(limit.map_or(usize::MAX, length));
            }
            _ => return Err(not_supported()),
        }
    }
    let value = match &query.result {
        QueryResultKind::Entities => return Ok(rows.into_iter().cloned().collect()),
        QueryResultKind::Any => DbValue::Boolean(!rows.is_empty()),
        QueryResultKind::Count => DbValue::Int64(rows.len() as i64),
        QueryResultKind::Aggregate { aggregate: function, selector, db_type } => {
            let mut values = Vec::with_capacity(rows.len());
            for row in rows {
                let value = evaluate(selector, row)?;
                if !value.is_null() {
                    values.push(value);
                }
            }
            aggregate(*function, &values, *db_type)?
        }
        _ => return Err(not_supported()),
    };
    Ok(vec![vec![value]])
}

fn not_supported() -> Exception {
    Exception::not_supported("The in-memory provider doesn't support this query.")
}

fn aggregate(function: Aggregate, values: &[Cow<'_, DbValue>], db_type: DbType) -> Result<DbValue> {
    if db_type == DbType::Decimal && matches!(function, Aggregate::Sum | Aggregate::Average) {
        let mut sum = Decimal::ZERO;
        for value in values {
            if let DbValue::Decimal(value) = **value {
                sum = sum.add(value)?;
            }
        }
        return Ok(match function {
            Aggregate::Sum => DbValue::Decimal(sum),
            _ if values.is_empty() => DbValue::Null,
            _ => DbValue::Decimal(sum.divide(Decimal::from(values.len() as u64))?),
        });
    }
    let integers = values.iter().filter_map(|v| v.as_integer()).sum::<i128>();
    let floats = values.iter().filter_map(|v| as_float(v)).sum::<f64>();
    let is_integer = values.first().is_none_or(|v| v.as_integer().is_some());
    Ok(match function {
        Aggregate::Min => first_by(values, Less),
        Aggregate::Max => first_by(values, Greater),
        Aggregate::Sum if db_type.is_integer() => from_integer(integers, db_type)?,
        Aggregate::Sum => from_float(floats, db_type)?,
        Aggregate::Average if values.is_empty() => DbValue::Null,
        // More exact than adding up floating-point numbers.
        Aggregate::Average if is_integer => from_float(integers as f64 / values.len() as f64, db_type)?,
        Aggregate::Average => from_float(floats / values.len() as f64, db_type)?,
        _ => return Err(not_supported()),
    })
}

/// The first value that no other one comes `order` (before or after).
fn first_by(values: &[Cow<'_, DbValue>], order: std::cmp::Ordering) -> DbValue {
    let first = values.iter().reduce(|a, b| if b.compare_to(a) == order { b } else { a });
    first.map_or(DbValue::Null, |v| v.clone().into_owned())
}

fn is_true(node: &ExpressionNode, row: &[DbValue]) -> Result<bool> {
    Ok(*evaluate(node, row)? == TRUE)
}

fn evaluate<'a>(node: &'a ExpressionNode, row: &'a [DbValue]) -> Result<Cow<'a, DbValue>> {
    Ok(Cow::Owned(match node {
        ExpressionNode::Property(index) => return Ok(Cow::Borrowed(&row[*index])),
        ExpressionNode::Constant(value, _) => return Ok(Cow::Borrowed(value)),
        ExpressionNode::Unary(UnaryOperator::Not, operand) => DbValue::Boolean(!is_true(operand, row)?),
        ExpressionNode::Unary(UnaryOperator::IsNull, operand) => DbValue::Boolean(evaluate(operand, row)?.is_null()),
        ExpressionNode::Unary(UnaryOperator::Negate, operand) => {
            let value = evaluate(operand, row)?;
            match &*value {
                DbValue::Null => DbValue::Null,
                DbValue::Single(v) => DbValue::Single(-v),
                DbValue::Double(v) => DbValue::Double(-v),
                DbValue::Decimal(v) => DbValue::Decimal(-*v),
                other => match (other.as_integer(), other.db_type()) {
                    (Some(v), Some(db_type)) => from_integer(-v, promoted(db_type))?,
                    _ => return Err(not_supported()),
                },
            }
        }
        ExpressionNode::Binary(BinaryOperator::AndAlso, left, right) => {
            DbValue::Boolean(is_true(left, row)? && is_true(right, row)?)
        }
        ExpressionNode::Binary(BinaryOperator::OrElse, left, right) => {
            DbValue::Boolean(is_true(left, row)? || is_true(right, row)?)
        }
        ExpressionNode::Binary(BinaryOperator::Coalesce, left, right) => {
            let value = evaluate(left, row)?;
            return if value.is_null() { evaluate(right, row) } else { Ok(value) };
        }
        ExpressionNode::Binary(operator, left, right) => {
            let (left, right) = (evaluate(left, row)?, evaluate(right, row)?);
            if operator.is_comparison() {
                DbValue::Boolean(compare(*operator, &left, &right))
            } else if left.is_null() || right.is_null() {
                DbValue::Null
            } else {
                calculate(*operator, &left, &right)?
            }
        }
        ExpressionNode::In(operand, values) => {
            let value = evaluate(operand, row)?;
            DbValue::Boolean(values.iter().any(|v| compare(BinaryOperator::Equal, &value, v)))
        }
        ExpressionNode::Cast(operand, db_type) => cast(&*evaluate(operand, row)?, *db_type)?,
        ExpressionNode::Call(method, arguments) => {
            let arguments: Vec<_> = arguments.iter().map(|a| evaluate(a, row)).collect::<Result<_>>()?;
            if arguments.iter().any(|a| a.is_null()) {
                // As in SQL. C# would throw a NullReferenceException.
                if method.db_type() == DbType::Boolean { DbValue::Boolean(false) } else { DbValue::Null }
            } else {
                call(*method, &arguments)?
            }
        }
        _ => return Err(not_supported()),
    }))
}

/// C#'s operators: comparisons with null and `NaN` are false, and times with
/// an offset are compared as points in time.
fn compare(operator: BinaryOperator, left: &DbValue, right: &DbValue) -> bool {
    let is_nan = |v: &DbValue| as_float(v).is_some_and(f64::is_nan);
    let order = match (left.is_null(), right.is_null()) {
        (true, true) => return operator == BinaryOperator::Equal,
        (false, false) if !is_nan(left) && !is_nan(right) => left.compare_to(right),
        _ => return operator == BinaryOperator::NotEqual,
    };
    match operator {
        BinaryOperator::Equal => order.is_eq(),
        BinaryOperator::NotEqual => order.is_ne(),
        BinaryOperator::LessThan => order.is_lt(),
        BinaryOperator::LessThanOrEqual => order.is_le(),
        BinaryOperator::GreaterThan => order.is_gt(),
        _ => order.is_ge(),
    }
}

fn as_float(value: &DbValue) -> Option<f64> {
    match value {
        DbValue::Single(v) => Some(f64::from(*v)),
        DbValue::Double(v) => Some(*v),
        _ => None,
    }
}

fn from_float(value: f64, db_type: DbType) -> Result<DbValue> {
    match db_type {
        DbType::Single => Ok(DbValue::Single(value as f32)),
        DbType::Double => Ok(DbValue::Double(value)),
        _ => Err(not_supported()),
    }
}

fn from_integer(value: i128, db_type: DbType) -> Result<DbValue> {
    DbValue::from_integer(value, db_type)
        .ok_or_else(|| Exception::overflow_with_message("Arithmetic operation resulted in an overflow."))
}

/// C# calculates with `int` instead of smaller types.
fn promoted(db_type: DbType) -> DbType {
    match db_type {
        DbType::SByte | DbType::Byte | DbType::Int16 | DbType::UInt16 => DbType::Int32,
        other => other,
    }
}

fn calculate(operator: BinaryOperator, left: &DbValue, right: &DbValue) -> Result<DbValue> {
    if let (DbValue::String(a), DbValue::String(b), BinaryOperator::Add) = (left, right, operator) {
        return Ok(DbValue::String(format!("{a}{b}")));
    }
    let db_type = left.db_type().ok_or_else(not_supported)?;
    if let (Some(a), Some(b)) = (left.as_integer(), right.as_integer()) {
        let value = match operator {
            BinaryOperator::Add => a + b,
            BinaryOperator::Subtract => a - b,
            // At most 64 bits each.
            BinaryOperator::Multiply => a.saturating_mul(b),
            BinaryOperator::Divide | BinaryOperator::Modulo if b == 0 => {
                return Err(Exception::divide_by_zero());
            }
            BinaryOperator::Divide => a / b,
            BinaryOperator::Modulo => a % b,
            _ => return Err(not_supported()),
        };
        return from_integer(value, promoted(db_type));
    }
    if let (DbValue::Decimal(a), DbValue::Decimal(b)) = (left, right) {
        return Ok(DbValue::Decimal(match operator {
            BinaryOperator::Add => a.add(*b)?,
            BinaryOperator::Subtract => a.subtract(*b)?,
            BinaryOperator::Multiply => a.multiply(*b)?,
            BinaryOperator::Divide => a.divide(*b)?,
            _ => return Err(not_supported()),
        }));
    }
    // The result in `f64`, rounded to `f32`, is that of `f32`.
    let (Some(a), Some(b)) = (as_float(left), as_float(right)) else { return Err(not_supported()) };
    let value = match operator {
        BinaryOperator::Add => a + b,
        BinaryOperator::Subtract => a - b,
        BinaryOperator::Multiply => a * b,
        BinaryOperator::Divide => a / b,
        _ => return Err(not_supported()),
    };
    from_float(value, db_type)
}

fn cast(value: &DbValue, db_type: DbType) -> Result<DbValue> {
    if let DbValue::Decimal(v) = value {
        return match db_type {
            DbType::Decimal => Ok(DbValue::Decimal(*v)),
            // Drops the fraction.
            _ if db_type.is_integer() => from_integer(i128::from(*v), db_type),
            _ => from_float(Decimal::to_double(*v), db_type),
        };
    }
    if db_type == DbType::Decimal {
        return Ok(match value {
            DbValue::Null => DbValue::Null,
            DbValue::Single(v) => DbValue::Decimal(Decimal::try_from(*v)?),
            DbValue::Double(v) => DbValue::Decimal(Decimal::try_from(*v)?),
            // At most 64 bits, which a `Decimal` holds.
            _ => DbValue::Decimal(Decimal::try_from(value.as_integer().ok_or_else(not_supported)?)?),
        });
    }
    match (value.as_integer(), as_float(value)) {
        _ if value.is_null() => Ok(DbValue::Null),
        (Some(v), _) if db_type.is_integer() => from_integer(v, db_type),
        (Some(v), _) => from_float(v as f64, db_type),
        (_, Some(v)) if db_type.is_integer() && v.is_nan() => from_integer(i128::MAX, db_type),
        (_, Some(v)) if db_type.is_integer() => from_integer(v as i128, db_type),
        (_, Some(v)) => from_float(v, db_type),
        _ => Err(not_supported()),
    }
}

/// The arguments aren't null.
fn call(method: Method, arguments: &[Cow<'_, DbValue>]) -> Result<DbValue> {
    let texts: Vec<&str> = arguments
        .iter()
        .filter_map(|a| match &**a {
            DbValue::String(text) => Some(text.as_str()),
            _ => None,
        })
        .collect();
    Ok(match (method, &texts[..]) {
        (Method::Length, [text]) => from_integer(text.chars().count() as i128, DbType::Int32)?,
        (Method::ToLower, [text]) => DbValue::String(text.to_lowercase()),
        (Method::ToUpper, [text]) => DbValue::String(text.to_uppercase()),
        (Method::Trim, [text]) => DbValue::String(text.trim_matches(' ').to_owned()),
        (Method::Contains, [text, value]) => DbValue::Boolean(text.contains(value)),
        (Method::StartsWith, [text, value]) => DbValue::Boolean(text.starts_with(value)),
        (Method::EndsWith, [text, value]) => DbValue::Boolean(text.ends_with(value)),
        (Method::Like, [text, pattern]) => DbValue::Boolean(is_like(text, pattern, None)),
        (Method::Like, [text, pattern, escape]) => DbValue::Boolean(is_like(text, pattern, escape.chars().next())),
        _ => from_integer(part(method, &arguments[0]).ok_or_else(not_supported)?.into(), DbType::Int32)?,
    })
}

/// A part of a date or time.
fn part(method: Method, value: &DbValue) -> Option<i64> {
    let (date, time) = match value {
        DbValue::DateTime(v) => (Some((v.year(), v.month(), v.day())), Some((v.hour(), v.minute(), v.second()))),
        DbValue::DateTimeOffset(v) => (Some((v.year(), v.month(), v.day())), Some((v.hour(), v.minute(), v.second()))),
        DbValue::Date(v) => (Some((v.year(), v.month(), v.day())), None),
        DbValue::Time(v) => (None, Some((v.hour(), v.minute(), v.second()))),
        _ => (None, None),
    };
    match method {
        Method::Year => Some(date?.0.into()),
        Method::Month => Some(date?.1.into()),
        Method::Day => Some(date?.2.into()),
        Method::Hour => Some(time?.0.into()),
        Method::Minute => Some(time?.1.into()),
        Method::Second => Some(time?.2.into()),
        _ => None,
    }
}

/// SQL's `LIKE`, ignoring case.
fn is_like(text: &str, pattern: &str, escape: Option<char>) -> bool {
    enum Token {
        AnyText,
        AnyCharacter,
        Character(char),
    }
    let mut tokens = Vec::new();
    let mut characters = pattern.chars();
    while let Some(c) = characters.next() {
        tokens.push(match c {
            _ if Some(c) == escape => match characters.next() {
                Some(escaped) => Token::Character(escaped),
                None => return false,
            },
            '%' => Token::AnyText,
            '_' => Token::AnyCharacter,
            _ => Token::Character(c),
        });
    }
    let text: Vec<char> = text.chars().collect();
    let (mut position, mut token) = (0, 0);
    // Where to go on when the text stops matching: `%` then stands for one
    // more character.
    let mut retry = None;
    while position < text.len() {
        let is_match = match tokens.get(token) {
            Some(Token::AnyText) => {
                token += 1;
                retry = Some((position, token));
                continue;
            }
            Some(Token::AnyCharacter) => true,
            Some(Token::Character(c)) => *c == text[position] || c.to_lowercase().eq(text[position].to_lowercase()),
            None => false,
        };
        if is_match {
            position += 1;
            token += 1;
        } else if let Some((start, after)) = &mut retry {
            *start += 1;
            (position, token) = (*start, *after);
        } else {
            return false;
        }
    }
    tokens[token..].iter().all(|t| matches!(t, Token::AnyText))
}

#[cfg(test)]
mod tests {
    use super::is_like;

    #[test]
    fn like_matches_as_in_sql() {
        for (text, pattern) in [
            ("abc", "abc"),
            ("abc", "ABC"),
            ("abc", "a%"),
            ("abc", "%c"),
            ("abc", "%b%"),
            ("abc", "a_c"),
            ("abc", "%"),
            ("", "%"),
            ("", ""),
            ("aXbXc", "%x%x%"),
            ("mississippi", "%iss%pi"),
            ("é", "_"),
            ("100%", "100\\%"),
        ] {
            assert!(is_like(text, pattern, Some('\\')), "{text} {pattern}");
        }
        for (text, pattern) in
            [("abc", "ab"), ("abc", "b%"), ("abc", "____"), ("", "_"), ("1000", "100\\%"), ("a", "a\\")]
        {
            assert!(!is_like(text, pattern, Some('\\')), "{text} {pattern}");
        }
        assert!(is_like("a\\b", "a\\_", None));
        // Not exponential.
        assert!(!is_like(&"a".repeat(2000), &("%a".repeat(30) + "%b"), None));
    }
}
