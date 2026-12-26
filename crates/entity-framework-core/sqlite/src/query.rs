//! `SqliteStringMethodTranslator` and `SqliteDateTimeMemberTranslator`.

use rustnet_entity_framework_core::query::{BinaryOperator, Method};
use rustnet_entity_framework_core::{DbType, DbValue};
use rustnet_entity_framework_core_relational::storage::MethodArgument;
use rustnet_entity_framework_core_relational::{Precedence, SqlExpression};

/// `SQLITE_MAX_LIKE_PATTERN_LENGTH`
const MAX_PATTERN_LENGTH: usize = 50_000;

/// Division of floating-point numbers. A column can hold a whole number as an
/// integer: one with another type than `REAL`, or one of a view, which has no
/// type. SQLite would then drop the fraction.
pub(crate) fn translate_binary(
    operator: BinaryOperator,
    db_type: DbType,
    left: &SqlExpression,
    right: &SqlExpression,
) -> Option<SqlExpression> {
    let is_float = matches!(db_type, DbType::Single | DbType::Double);
    if operator != BinaryOperator::Divide || !is_float || [left, right].iter().any(|v| v.as_parameter().is_some()) {
        return None;
    }
    Some(left.clone().cast("REAL").binary("/", right.clone(), Precedence::Multiplicative))
}

/// The SQL for what differs from standard SQL.
pub(crate) fn translate_method(method: Method, arguments: &[MethodArgument<'_>]) -> Option<SqlExpression> {
    let raw = |sql: &'static str| SqlExpression::raw(sql);
    let function = |name: &'static str, arguments: Vec<SqlExpression>| SqlExpression::function(name, arguments);
    let compare = |a: SqlExpression, operator, b| Some(a.binary(operator, b, Precedence::Comparison));
    match (method, arguments) {
        // `replace` returns null if a text is null, and the text itself if the
        // old one is empty.
        (Method::Replace, [text, old, new]) => {
            return Some(function("replace", vec![text.sql.clone(), old.sql.clone(), new.sql.clone()]));
        }
        (Method::IndexOf, [text, value]) => {
            let position = function("instr", vec![text.sql.clone(), value.sql.clone()]);
            return Some(position.binary("-", raw("1"), Precedence::Additive));
        }
        (Method::Substring, [text, start, length @ ..]) => {
            return Some(substring(&text.sql, &start.sql, length.first().map(|l| &l.sql)));
        }
        _ => {}
    }
    if let [text, value] = arguments {
        let (text, value) = (text.sql.clone(), value.sql.clone());
        return match method {
            // `LIKE` ignores case, so it isn't used for these.
            Method::Contains => compare(function("instr", vec![text, value]), ">", raw("0")),
            Method::StartsWith => match value.as_parameter().and_then(glob_pattern) {
                Some(pattern) => compare(text, "GLOB", SqlExpression::parameter(DbValue::String(pattern))),
                // `substr` would stop at a null character.
                None => compare(function("instr", vec![text, value]), "=", raw("1")),
            },
            Method::EndsWith => {
                // Bytes, because the functions stop at a null character in a
                // text. And one more, because `substr` of no bytes is null.
                let bytes = |sql: SqlExpression| sql.binary("||", raw("'.'"), Precedence::Concatenation).cast("BLOB");
                let (text, value) = (bytes(text), bytes(value));
                let length = |sql: &SqlExpression| function("length", vec![sql.clone()]);
                let start = length(&text).binary("-", length(&value), Precedence::Additive);
                let start = start.binary("+", raw("1"), Precedence::Additive);
                compare(function("substr", vec![text, start]), "=", value)
            }
            _ => None,
        };
    }
    let format = match method {
        Method::Year => "'%Y'",
        Method::Month => "'%m'",
        Method::Day => "'%d'",
        Method::Hour => "'%H'",
        Method::Minute => "'%M'",
        Method::Second => "'%S'",
        _ => return None,
    };
    let [MethodArgument { db_type, sql: value, .. }] = arguments else { return None };
    // Without the fraction, which SQLite would round, and without the offset,
    // which it would convert to UTC.
    let length = if *db_type == DbType::Time { "8" } else { "19" };
    let value = function("substr", vec![value.clone(), raw("1"), raw(length)]);
    Some(function("strftime", vec![raw(format), value]).cast("INTEGER"))
}

/// The pattern for texts that start with a value. An index helps to find them,
/// which it doesn't with `substr`.
fn glob_pattern(value: &DbValue) -> Option<String> {
    let DbValue::String(value) = value else { return None };
    let mut pattern = String::with_capacity(value.len() + 1);
    for c in value.chars() {
        match c {
            '*' | '?' | '[' => pattern.extend(['[', c, ']']),
            // It would end the pattern.
            '\0' => return None,
            _ => pattern.push(c),
        }
    }
    pattern.push('*');
    (pattern.len() <= MAX_PATTERN_LENGTH).then_some(pattern)
}

/// `substr`, whose first character has the number 1. It counts from the end if
/// the start is negative, and takes the characters before the start if the
/// length is. Older versions of SQLite only use 32 bits of both.
fn substring(text: &SqlExpression, start: &SqlExpression, length: Option<&SqlExpression>) -> SqlExpression {
    let integer = |sql: &SqlExpression| Some(sql.as_parameter()?.as_integer()? as i64);
    let number = |n: i64| SqlExpression::parameter(DbValue::Int64(n));
    let maximum = |sql: SqlExpression| SqlExpression::function("max", [sql, SqlExpression::raw("0")]);
    let mut arguments = vec![text.clone()];
    match integer(start) {
        Some(value) => arguments.push(number(value.max(0).saturating_add(1).min(i32::MAX.into()))),
        None => {
            let last = SqlExpression::function("min", [start.clone(), SqlExpression::raw("2147483646")]);
            arguments.push(maximum(last).binary("+", SqlExpression::raw("1"), Precedence::Additive));
        }
    }
    if let Some(length) = length {
        arguments.push(match (integer(start), integer(length)) {
            // The characters before the start count, but don't exist.
            (Some(start), Some(length)) => number((length + start.min(0)).max(0)),
            (Some(0..), None) => maximum(length.clone()),
            _ => {
                let before = SqlExpression::function("min", [start.clone(), SqlExpression::raw("0")]);
                maximum(length.clone().binary("+", before, Precedence::Additive))
            }
        });
    }
    SqlExpression::function("substr", arguments)
}
