//! Runs queries: what LINQ to Objects does in .NET.

use std::borrow::Cow;
use std::cmp::Ordering::{self, Greater, Less};
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};

use rustnet_entity_framework_core::query::{Aggregation, BinaryOperator, ExpressionNode, Method, UnaryOperator};
use rustnet_entity_framework_core::storage::{
    self, Aggregate, JoinKind, PropertySetter, Query, QueryOperator, QueryResultKind, QuerySource,
};
use rustnet_entity_framework_core::{DbType, DbValue};
use rustnet_system::{Decimal, Exception, Result};

use crate::store::{Row, Store};

const TRUE: DbValue = DbValue::Boolean(true);

/// The rows after an operator.
struct Rows<'a> {
    rows: Vec<Cow<'a, Row>>,
    /// The place of each row in the order so far. Rows that are equal in it
    /// have the same one.
    ranks: Vec<usize>,
}

pub(crate) fn run(query: &Query, store: &Store) -> Result<Vec<Row>> {
    let rows = apply_operators(query, store)?.rows;
    let value = match &query.result {
        QueryResultKind::Rows => return Ok(rows.into_iter().map(Cow::into_owned).collect()),
        QueryResultKind::Any => DbValue::Boolean(!rows.is_empty()),
        QueryResultKind::Count => DbValue::Int64(rows.len() as i64),
        QueryResultKind::Aggregate { aggregate: function, selector, db_type } => {
            let values =
                rows.iter().map(|row| evaluate(selector, row)).filter(|v| !v.as_ref().is_ok_and(|v| v.is_null()));
            aggregate(*function, &values.collect::<Result<Vec<_>>>()?, *db_type)?
        }
        _ => return Err(not_supported()),
    };
    Ok(vec![vec![value]])
}

/// The rows, and the values that `ExecuteUpdate` sets for each of them. Only
/// the first one with the same `key`, because the others are the same row of
/// the table that is changed.
pub(crate) fn run_update(
    query: &Query,
    key: &[usize],
    setters: &[PropertySetter],
    store: &Store,
) -> Result<Vec<(Row, Vec<DbValue>)>> {
    let mut known = HashSet::new();
    let mut updates = Vec::new();
    for row in apply_operators(query, store)?.rows {
        let key: Row = key.iter().map(|column| row[*column].clone()).collect();
        if known.insert(key.clone()) {
            let values = setters.iter().map(|s| Ok(evaluate(&s.value, &row)?.into_owned()));
            let values = values.collect::<Result<_>>()?;
            updates.push((key, values));
        }
    }
    Ok(updates)
}

/// A value for a property. Calculations with small integers have a larger type.
pub(crate) fn convert(value: DbValue, db_type: DbType) -> Result<DbValue> {
    match value.as_integer() {
        Some(integer) if value.db_type() != Some(db_type) && db_type.is_integer() => from_integer(integer, db_type),
        _ => Ok(value),
    }
}

fn apply_operators<'a>(query: &Query, store: &'a Store) -> Result<Rows<'a>> {
    let QuerySource::Table(entity_type) = &query.source else {
        return Err(Exception::invalid_operation(
            "The in-memory provider can't run SQL. 'from_sql' and 'sql_query' need a relational database provider.",
        ));
    };
    let rows: Vec<_> = store.rows(entity_type).map(Cow::Borrowed).collect();
    let mut rows = Rows { ranks: vec![0; rows.len()], rows };
    for operator in &query.operators {
        rows = rows.apply(operator, store)?;
    }
    Ok(rows)
}

impl<'a> Rows<'a> {
    fn unordered(rows: Vec<Cow<'a, Row>>) -> Self {
        Self { ranks: vec![0; rows.len()], rows }
    }

    fn apply(mut self, operator: &QueryOperator, store: &'a Store) -> Result<Self> {
        match operator {
            QueryOperator::Where(predicate) => {
                let mut kept = Self { rows: Vec::new(), ranks: Vec::new() };
                for (row, rank) in self.rows.into_iter().zip(self.ranks) {
                    if is_true(predicate, &row)? {
                        kept.rows.push(row);
                        kept.ranks.push(rank);
                    }
                }
                Ok(kept)
            }
            QueryOperator::OrderBy(orderings) => {
                self.ranks.fill(0);
                self.then_by(orderings)
            }
            QueryOperator::ThenBy(orderings) => self.then_by(orderings),
            QueryOperator::Reverse => {
                self.rows.reverse();
                self.ranks.reverse();
                let last = self.ranks.first().copied().unwrap_or_default();
                self.ranks.iter_mut().for_each(|rank| *rank = last - *rank);
                Ok(self)
            }
            QueryOperator::Limit { offset, limit } => {
                let length = |n: u64| usize::try_from(n).unwrap_or(usize::MAX);
                let offset = length(*offset).min(self.rows.len());
                self.rows.drain(..offset);
                self.ranks.drain(..offset);
                self.rows.truncate(limit.map_or(usize::MAX, length));
                self.ranks.truncate(self.rows.len());
                Ok(self)
            }
            QueryOperator::Select(nodes) => {
                let select = |row: &Cow<'a, Row>| {
                    let values = nodes.iter().map(|n| Ok(evaluate(n, row)?.into_owned())).collect::<Result<_>>();
                    values.map(Cow::Owned)
                };
                Ok(Self { rows: self.rows.iter().map(select).collect::<Result<_>>()?, ranks: self.ranks })
            }
            QueryOperator::Distinct => {
                let mut known = HashSet::with_capacity(self.rows.len());
                self.rows.retain(|row| known.insert(row.iter().map(Key::new).collect::<Vec<_>>()));
                Ok(Self::unordered(self.rows))
            }
            QueryOperator::GroupBy { keys, aggregations } => self.group(keys, aggregations),
            QueryOperator::Join { kind, inner, keys } => self.join(*kind, inner, keys, store),
            _ => Err(not_supported()),
        }
    }

    /// Sorts the rows, keeping the order so far. It is stable, like
    /// `Enumerable.OrderBy`.
    fn then_by(self, orderings: &[storage::Ordering]) -> Result<Self> {
        let mut keyed = Vec::with_capacity(self.rows.len());
        for (row, rank) in self.rows.into_iter().zip(self.ranks) {
            let keys = orderings.iter().map(|o| Ok(evaluate(&o.key, &row)?.into_owned()));
            keyed.push((rank, keys.collect::<Result<Vec<_>>>()?, row));
        }
        let compare = |(a_rank, a, _): &(usize, Vec<DbValue>, _), (b_rank, b, _): &(usize, Vec<DbValue>, _)| {
            let mut compared = orderings.iter().zip(a.iter().zip(b)).map(|(ordering, (a, b))| {
                let order = a.compare_to(b);
                if ordering.is_descending { order.reverse() } else { order }
            });
            a_rank.cmp(b_rank).then_with(|| compared.find(|o| o.is_ne()).unwrap_or(Ordering::Equal))
        };
        keyed.sort_by(compare);
        let mut ranks = Vec::with_capacity(keyed.len());
        for (index, key) in keyed.iter().enumerate() {
            let rank = match index.checked_sub(1) {
                Some(previous) => ranks[previous] + usize::from(compare(&keyed[previous], key).is_ne()),
                None => 0,
            };
            ranks.push(rank);
        }
        Ok(Self { rows: keyed.into_iter().map(|(.., row)| row).collect(), ranks })
    }

    fn group(self, keys: &[ExpressionNode], aggregations: &[Aggregation]) -> Result<Self> {
        let mut positions = HashMap::new();
        // The keys of each group, and its rows.
        let mut groups: Vec<(Row, Vec<&Row>)> = Vec::new();
        for row in &self.rows {
            let values = keys.iter().map(|k| evaluate(k, row)).collect::<Result<Vec<_>>>()?;
            let position = match positions.entry(values.iter().map(|v| Key::new(v)).collect::<Vec<_>>()) {
                Entry::Occupied(entry) => *entry.get(),
                Entry::Vacant(entry) => {
                    groups.push((values.into_iter().map(Cow::into_owned).collect(), Vec::new()));
                    *entry.insert(groups.len() - 1)
                }
            };
            groups[position].1.push(row);
        }
        let mut result = Vec::with_capacity(groups.len());
        for (mut values, rows) in groups {
            for aggregation in aggregations {
                values.push(aggregate_group(aggregation, &rows)?);
            }
            result.push(Cow::Owned(values));
        }
        Ok(Self::unordered(result))
    }

    fn join(
        self,
        kind: JoinKind,
        inner: &Query,
        keys: &[(ExpressionNode, ExpressionNode)],
        store: &'a Store,
    ) -> Result<Self> {
        if !matches!(kind, JoinKind::Inner | JoinKind::Left | JoinKind::Cross) {
            return Err(not_supported());
        }
        let columns = inner.columns().len();
        let inner = apply_operators(inner, store)?.rows;
        // Rows with a null in the key equal none.
        let mut partners: HashMap<Vec<Key>, Vec<usize>> = HashMap::new();
        for (index, row) in inner.iter().enumerate() {
            if let Some(key) = join_key(keys.iter().map(|(_, inner)| inner), row)? {
                partners.entry(key).or_default().push(index);
            }
        }
        let mut joined = Self { rows: Vec::new(), ranks: Vec::new() };
        for (row, rank) in self.rows.iter().zip(self.ranks) {
            let key = join_key(keys.iter().map(|(outer, _)| outer), row)?;
            let partners = key.and_then(|key| partners.get(&key)).map_or(&[][..], |p| p);
            let mut push = |partner: &mut dyn Iterator<Item = DbValue>| {
                let mut values = Vec::with_capacity(row.len() + columns);
                values.extend(row.iter().cloned());
                values.extend(partner);
                joined.rows.push(Cow::Owned(values));
                joined.ranks.push(rank);
            };
            for partner in partners {
                push(&mut inner[*partner].iter().cloned());
            }
            if partners.is_empty() && kind == JoinKind::Left {
                push(&mut (0..columns).map(|_| DbValue::Null));
            }
        }
        Ok(joined)
    }
}

/// A value for finding equal ones, as `EqualityComparer<T>.Default` does.
/// Integers of different sizes are equal, and so are times that are the same
/// moment.
#[derive(PartialEq, Eq, Hash)]
enum Key {
    Integer(i128),
    Moment(i64),
    Other(DbValue),
}

impl Key {
    fn new(value: &DbValue) -> Self {
        match (value.as_integer(), value) {
            (Some(integer), _) => Self::Integer(integer),
            (_, DbValue::DateTimeOffset(value)) => Self::Moment(value.utc_ticks()),
            _ => Self::Other(value.clone()),
        }
    }
}

/// `None` if a part of the key is null.
fn join_key<'n>(nodes: impl Iterator<Item = &'n ExpressionNode>, row: &[DbValue]) -> Result<Option<Vec<Key>>> {
    let mut key = Vec::new();
    for node in nodes {
        let value = evaluate(node, row)?;
        if value.is_null() {
            return Ok(None);
        }
        key.push(Key::new(&value));
    }
    Ok(Some(key))
}

fn aggregate_group(aggregation: &Aggregation, rows: &[&Row]) -> Result<DbValue> {
    let mut known = HashSet::new();
    let mut values = Vec::new();
    let mut count = 0;
    for row in rows {
        if let Some(filter) = &aggregation.filter {
            if !is_true(filter, row)? {
                continue;
            }
        }
        if let Some(selector) = &aggregation.selector {
            let value = evaluate(selector, row)?;
            if aggregation.is_distinct && !known.insert(Key::new(&value)) {
                continue;
            }
            if !value.is_null() {
                values.push(value);
            }
        }
        count += 1;
    }
    match aggregation.aggregate {
        Aggregate::Count => from_integer(count, aggregation.db_type),
        function => aggregate(function, &values, aggregation.db_type),
    }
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
    // Not `sum`, which is -0.0 for no values.
    let floats = values.iter().filter_map(|v| as_float(v)).fold(0.0, |sum, v| sum + v);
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
        ExpressionNode::Conditional(test, if_true, if_false) => {
            return evaluate(if is_true(test, row)? { if_true } else { if_false }, row);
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
        (Method::TrimStart, [text]) => DbValue::String(text.trim_start_matches(' ').to_owned()),
        (Method::TrimEnd, [text]) => DbValue::String(text.trim_end_matches(' ').to_owned()),
        (Method::Replace, [text, "", _]) => DbValue::String((*text).to_owned()),
        (Method::Replace, [text, old, new]) => DbValue::String(text.replace(old, new)),
        (Method::IndexOf, [text, value]) => {
            let index = text.find(value).map_or(-1, |i| text[..i].chars().count() as i128);
            from_integer(index, DbType::Int32)?
        }
        (Method::Substring, [text]) => {
            let number = |i: usize| arguments[i].as_integer().ok_or_else(not_supported);
            let start = number(1)?;
            let end = if arguments.len() > 2 { start.saturating_add(number(2)?) } else { i128::MAX };
            let position = |i: i128| usize::try_from(i.max(0)).unwrap_or(usize::MAX);
            let (start, end) = (position(start), position(end));
            DbValue::String(text.chars().skip(start).take(end.saturating_sub(start)).collect())
        }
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
