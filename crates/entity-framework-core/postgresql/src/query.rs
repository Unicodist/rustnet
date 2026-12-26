//! `NpgsqlStringMethodTranslator`, `NpgsqlDateTimeMemberTranslator` and others.

use rustnet_entity_framework_core::query::{BinaryOperator, Method};
use rustnet_entity_framework_core::storage::Aggregate;
use rustnet_entity_framework_core::{DbType, DbValue};
use rustnet_entity_framework_core_relational::storage::MethodArgument;
use rustnet_entity_framework_core_relational::{Precedence, SqlExpression};

use crate::value::array_text;

/// What `trim` removes: the white space of ASCII.
const WHITE_SPACE: &str = "E' \\t\\n\\x0B\\f\\r'";

fn raw(sql: &'static str) -> SqlExpression {
    SqlExpression::raw(sql)
}

fn function<const N: usize>(name: &'static str, arguments: [SqlExpression; N]) -> SqlExpression {
    SqlExpression::function(name, arguments)
}

fn compare(left: SqlExpression, operator: &'static str, right: SqlExpression) -> SqlExpression {
    left.binary(operator, right, Precedence::Comparison)
}

pub(crate) fn translate_binary(
    operator: BinaryOperator,
    db_type: DbType,
    type_name: &'static str,
    left: &SqlExpression,
    right: &SqlExpression,
) -> Option<SqlExpression> {
    let (left, right) = (left.clone(), right.clone());
    match db_type {
        // The server can't find out the types of two parameters.
        DbType::String if left.as_parameter().is_some() => {
            Some(left.cast(type_name).binary("||", right, Precedence::Concatenation))
        }
        // C# calculates with `int`, so `short` doesn't overflow. A parameter
        // that is a `u32` has no type.
        DbType::SByte | DbType::Byte | DbType::Int16 | DbType::UInt32 => {
            let (operator, precedence) = match operator {
                BinaryOperator::Add => ("+", Precedence::Additive),
                BinaryOperator::Subtract => ("-", Precedence::Additive),
                BinaryOperator::Multiply => ("*", Precedence::Multiplicative),
                BinaryOperator::Divide => ("/", Precedence::Multiplicative),
                BinaryOperator::Modulo => ("%", Precedence::Multiplicative),
                _ => return None,
            };
            let type_name = if db_type == DbType::UInt32 { type_name } else { "integer" };
            Some(left.cast(type_name).binary(operator, right.cast(type_name), precedence))
        }
        // They are `numeric`, whose `/` has a fraction.
        DbType::UInt64 if operator == BinaryOperator::Divide => Some(function("DIV", [left, right])),
        _ => None,
    }
}

/// There is no `min(uuid)`. The texts have the same order.
pub(crate) fn translate_aggregate(
    aggregate: Aggregate,
    db_type: DbType,
    value: &SqlExpression,
) -> Option<SqlExpression> {
    let name = match (db_type, aggregate) {
        (DbType::Guid, Aggregate::Min) => "MIN",
        (DbType::Guid, Aggregate::Max) => "MAX",
        _ => return None,
    };
    let text = value.clone().cast("text").binary("COLLATE", raw("\"C\""), Precedence::Multiplicative);
    Some(function(name, [text]).cast("uuid"))
}

/// `CAST` rounds, but C# drops the fraction.
pub(crate) fn translate_cast(
    operand: &SqlExpression,
    from: DbType,
    to: DbType,
    type_name: &'static str,
) -> Option<SqlExpression> {
    let has_fraction = matches!(from, DbType::Single | DbType::Double | DbType::Decimal);
    (has_fraction && to.is_integer()).then(|| function("trunc", [operand.clone()]).cast(type_name))
}

/// `= ANY` with an array: one parameter, however long the list is, so the text
/// of the statement stays the same.
pub(crate) fn translate_in(operand: &SqlExpression, values: &[DbValue], is_in: bool) -> Option<SqlExpression> {
    // The type of the array comes from the operand.
    if operand.as_parameter().is_some() {
        return None;
    }
    let array = SqlExpression::parameter(DbValue::String(array_text(values)?));
    let (operator, quantifier) = if is_in { ("=", "ANY") } else { ("<>", "ALL") };
    Some(compare(operand.clone(), operator, function(quantifier, [array])))
}

/// The text of a pattern that matches exactly this value.
fn escape_pattern(value: &str) -> String {
    let mut pattern = String::with_capacity(value.len() + 2);
    for c in value.chars() {
        if matches!(c, '%' | '_' | '\\') {
            pattern.push('\\');
        }
        pattern.push(c);
    }
    pattern
}

fn integer(sql: &SqlExpression) -> Option<i32> {
    i32::try_from(sql.as_parameter()?.as_integer()?).ok()
}

/// The number of the character at an index. If it is before the first one,
/// `substr` counts what is missing, as `substring` should.
fn first_character(index: &SqlExpression) -> SqlExpression {
    match integer(index) {
        Some(index) => SqlExpression::parameter(DbValue::Int32(index.saturating_add(1))),
        None => index.clone().binary("+", raw("1"), Precedence::Additive),
    }
}

pub(crate) fn translate_method(method: Method, arguments: &[MethodArgument<'_>]) -> Option<SqlExpression> {
    match arguments {
        [MethodArgument { sql: text, .. }] if method == Method::Trim => {
            Some(function("btrim", [text.clone(), raw(WHITE_SPACE)]))
        }
        [MethodArgument { sql: text, .. }] if method == Method::TrimStart => {
            Some(function("ltrim", [text.clone(), raw(WHITE_SPACE)]))
        }
        [MethodArgument { sql: text, .. }] if method == Method::TrimEnd => {
            Some(function("rtrim", [text.clone(), raw(WHITE_SPACE)]))
        }
        [value] => translate_member(method, value),
        [text, value] if method == Method::IndexOf => {
            let position = function("strpos", [text.sql.clone(), value.sql.clone()]);
            Some(position.binary("-", raw("1"), Precedence::Additive))
        }
        [text, start] if method == Method::Substring => {
            Some(function("substr", [text.sql.clone(), first_character(&start.sql)]))
        }
        [text, start, length] if method == Method::Substring => {
            // A negative length is an error.
            let length = match integer(&length.sql) {
                Some(length) => SqlExpression::parameter(DbValue::Int32(length.max(0))),
                None => function("greatest", [length.sql.clone(), raw("0")]),
            };
            Some(function("substr", [text.sql.clone(), first_character(&start.sql), length]))
        }
        [text, old, new] if method == Method::Replace => {
            Some(function("replace", [text.sql.clone(), old.sql.clone(), new.sql.clone()]))
        }
        [text, value] => {
            let (text, value) = (text.sql.clone(), value.sql.clone());
            if method == Method::Like {
                // Without this, a backslash would escape.
                return Some(compare(text, "LIKE", value).escape(raw("''")));
            }
            // An index can help to find texts that match a pattern.
            if let Some(DbValue::String(constant)) = value.as_parameter() {
                let pattern = escape_pattern(constant);
                let pattern = match method {
                    Method::Contains => format!("%{pattern}%"),
                    Method::StartsWith => format!("{pattern}%"),
                    Method::EndsWith => format!("%{pattern}"),
                    _ => return None,
                };
                return Some(compare(text, "LIKE", SqlExpression::parameter(DbValue::String(pattern))));
            }
            let length = function("length", [value.clone()]);
            match method {
                Method::Contains => Some(compare(function("strpos", [text, value]), ">", raw("0"))),
                Method::StartsWith => Some(compare(function("left", [text, length]), "=", value)),
                Method::EndsWith => Some(compare(function("right", [text, length]), "=", value)),
                _ => None,
            }
        }
        _ => None,
    }
}

/// The parts of a date or time.
fn translate_member(method: Method, argument: &MethodArgument<'_>) -> Option<SqlExpression> {
    // With the parts of the smallest and the largest date, which are stored as
    // infinity.
    let (part, smallest, largest) = match method {
        Method::Year => ("'year'", "1", "9999"),
        Method::Month => ("'month'", "1", "12"),
        Method::Day => ("'day'", "1", "31"),
        Method::Hour => ("'hour'", "0", "23"),
        Method::Minute => ("'minute'", "0", "59"),
        Method::Second => ("'second'", "0", "59"),
        _ => return None,
    };
    let has_zone = match argument.db_type {
        DbType::DateTime | DbType::DateTimeOffset => !argument.column_type.is_some_and(is_without_time_zone),
        _ => false,
    };
    let value = if has_zone {
        // The server would use the time zone of the session.
        argument.sql.clone().binary("AT TIME ZONE", raw("'UTC'"), Precedence::Multiplicative)
    } else {
        argument.sql.clone()
    };
    let part = function("date_part", [raw(part), value.clone()]);
    // Seconds have a fraction.
    let part = if method == Method::Second { function("floor", [part]) } else { part };
    let part = part.cast("integer");
    if argument.db_type == DbType::Time {
        return Some(part);
    }
    Some(value.case([(raw("'-infinity'"), raw(smallest)), (raw("'infinity'"), raw(largest))], part))
}

/// Converts between `timestamptz` and `timestamp` in UTC. `column_type` is that
/// of the column that the value comes from.
pub(crate) fn switch_time_zone(value: &SqlExpression, column_type: Option<&str>) -> SqlExpression {
    let is_date = column_type.is_some_and(|t| t.trim().eq_ignore_ascii_case("date"));
    // The server would take a date for a `timestamptz`.
    let value = if is_date { value.clone().cast("timestamp") } else { value.clone() };
    value.suffix("AT TIME ZONE 'UTC'")
}

/// Whether a column type is `timestamp without time zone`, which can also be
/// written `timestamp(3)`.
pub(crate) fn is_without_time_zone(column_type: &str) -> bool {
    let name = column_type.trim().to_ascii_lowercase();
    name.starts_with("timestamp") && !name.starts_with("timestamptz") && !name.contains("with time zone")
        || name == "date"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_the_types_without_time_zone() {
        for name in ["timestamp", "timestamp(3)", "TIMESTAMP without time zone", "timestamp (3) without time zone"] {
            assert!(is_without_time_zone(name), "{name}");
        }
        for name in ["timestamptz", "timestamptz(3)", "timestamp with time zone", "timestamp(3) with time zone"] {
            assert!(!is_without_time_zone(name), "{name}");
        }
    }

    #[test]
    fn patterns_match_only_the_value() {
        assert_eq!(escape_pattern(r"50%_\a"), r"50\%\_\\a");
    }
}
