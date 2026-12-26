//! `SqlExpression`: pieces of SQL that are put together.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Arc;

use rustnet_entity_framework_core::DbValue;
use rustnet_system::Result;

use crate::storage::IRelationalProvider;

/// How tightly the outermost operator of an [`SqlExpression`] binds, from the
/// loosest to the tightest. An operand with a looser one gets parentheses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Precedence {
    /// `OR`
    Or,
    /// `AND`
    And,
    /// `NOT`
    Not,
    /// `=`, `<`, `IS NULL`, `IN`, `LIKE`
    Comparison,
    /// `||`. Databases disagree on its place among the operators below, so it
    /// always gets parentheses there.
    Concatenation,
    /// `+` and `-`
    Additive,
    /// `*`, `/`, `%` and the sign
    Multiplicative,
    /// A column, a parameter or a function call.
    Primary,
}

#[derive(Debug, Clone)]
pub(crate) enum Part {
    Text(Cow<'static, str>),
    /// Clones are the same parameter.
    Parameter(Arc<DbValue>),
    /// A column of a subquery, which only has the columns that are used.
    Column {
        subquery: usize,
        index: usize,
        text: Arc<str>,
    },
    /// Values with commas between them.
    List(Arc<[DbValue]>),
}

/// `SqlExpression`: SQL that computes a value, with the values of its
/// parameters.
#[derive(Debug, Clone)]
pub struct SqlExpression {
    pub(crate) parts: Vec<Part>,
    precedence: Precedence,
}

impl SqlExpression {
    /// SQL that needs no parentheses, such as a literal. Never pass a value of
    /// the application: it could contain other SQL.
    pub fn raw(sql: impl Into<Cow<'static, str>>) -> Self {
        Self { parts: vec![Part::Text(sql.into())], precedence: Precedence::Primary }
    }

    /// A value, which is sent as a parameter.
    pub fn parameter(value: DbValue) -> Self {
        Self { parts: vec![Part::Parameter(Arc::new(value))], precedence: Precedence::Primary }
    }

    /// The value, if this is a [`parameter`](Self::parameter).
    pub fn as_parameter(&self) -> Option<&DbValue> {
        match &self.parts[..] {
            [Part::Parameter(value)] => Some(value),
            _ => None,
        }
    }

    /// The column at `index` of a subquery, quoted.
    pub(crate) fn column(subquery: usize, index: usize, text: String) -> Self {
        Self { parts: vec![Part::Column { subquery, index, text: text.into() }], precedence: Precedence::Primary }
    }

    /// Whether both are the same SQL, with the same parameters.
    pub(crate) fn is_same(&self, other: &Self) -> bool {
        let is_same_part = |(a, b): (&Part, &Part)| match (a, b) {
            (Part::Text(a), Part::Text(b)) => a == b,
            (Part::Parameter(a), Part::Parameter(b)) => Arc::ptr_eq(a, b),
            (Part::Column { text: a, .. }, Part::Column { text: b, .. }) => a == b,
            (Part::List(a), Part::List(b)) => Arc::ptr_eq(a, b),
            _ => false,
        };
        self.parts.len() == other.parts.len() && self.parts.iter().zip(&other.parts).all(is_same_part)
    }

    /// `a, b, ...`
    pub(crate) fn list(items: &[Self]) -> Self {
        let mut parts = Vec::new();
        for (index, item) in items.iter().enumerate() {
            if index > 0 {
                parts.push(Part::Text(", ".into()));
            }
            parts.extend_from_slice(&item.parts);
        }
        Self { parts, precedence: Precedence::Or }
    }

    /// `DISTINCT self`, as the argument of an aggregate.
    pub(crate) fn distinct(mut self) -> Self {
        self.parts.insert(0, Part::Text("DISTINCT ".into()));
        self
    }

    /// `CASE WHEN condition THEN value ELSE other END`
    pub(crate) fn when(condition: Self, value: Self, other: Option<Self>) -> Self {
        let mut parts = vec![Part::Text("CASE WHEN ".into())];
        parts.extend(condition.parts);
        parts.push(Part::Text(" THEN ".into()));
        parts.extend(value.parts);
        if let Some(other) = other {
            parts.push(Part::Text(" ELSE ".into()));
            parts.extend(other.parts);
        }
        parts.push(Part::Text(" END".into()));
        Self { parts, precedence: Precedence::Primary }
    }

    /// `name(argument, ...)`
    pub fn function(name: &'static str, arguments: impl IntoIterator<Item = Self>) -> Self {
        let mut parts = vec![Part::Text(name.into()), Part::Text("(".into())];
        for (index, argument) in arguments.into_iter().enumerate() {
            if index > 0 {
                parts.push(Part::Text(", ".into()));
            }
            parts.extend(argument.parts);
        }
        parts.push(Part::Text(")".into()));
        Self { parts, precedence: Precedence::Primary }
    }

    /// `CAST(self AS type_name)`
    pub fn cast(self, type_name: &str) -> Self {
        let mut parts = vec![Part::Text("CAST(".into())];
        parts.extend(self.parts);
        parts.push(Part::Text(format!(" AS {type_name})").into()));
        Self { parts, precedence: Precedence::Primary }
    }

    /// `self operator other`. Operators of the same precedence are applied
    /// from left to right.
    pub fn binary(self, operator: &'static str, other: Self, precedence: Precedence) -> Self {
        // `a = b = c` isn't portable.
        let is_chain = precedence != Precedence::Comparison;
        // Databases limit how deep expressions can be, and the parentheses of
        // the second half keep a condition with thousands of parts flat.
        let is_associative = matches!(precedence, Precedence::And | Precedence::Or) && other.parts.len() < 256;
        let mut parts = self.operand(precedence, is_chain);
        parts.push(Part::Text(format!(" {operator} ").into()));
        parts.extend(other.operand(precedence, is_associative));
        Self { parts, precedence }
    }

    /// `self suffix`, such as `self IS NULL`. The precedence is that of a
    /// comparison.
    pub fn suffix(self, suffix: &'static str) -> Self {
        let mut parts = self.operand(Precedence::Comparison, false);
        parts.push(Part::Text(format!(" {suffix}").into()));
        Self { parts, precedence: Precedence::Comparison }
    }

    /// `self ESCAPE character`, for a `LIKE`.
    pub fn escape(mut self, character: Self) -> Self {
        self.parts.push(Part::Text(" ESCAPE ".into()));
        self.parts.extend(character.parts);
        self
    }

    /// `CASE self WHEN value THEN result ... ELSE other END`
    pub fn case(self, results: impl IntoIterator<Item = (Self, Self)>, other: Self) -> Self {
        let mut parts = vec![Part::Text("CASE ".into())];
        parts.extend(self.parts);
        for (value, result) in results {
            parts.push(Part::Text(" WHEN ".into()));
            parts.extend(value.parts);
            parts.push(Part::Text(" THEN ".into()));
            parts.extend(result.parts);
        }
        parts.push(Part::Text(" ELSE ".into()));
        parts.extend(other.parts);
        parts.push(Part::Text(" END".into()));
        Self { parts, precedence: Precedence::Primary }
    }

    pub(crate) fn negate(self) -> Self {
        let mut parts = vec![Part::Text("-".into())];
        parts.extend(self.operand(Precedence::Primary, true));
        Self { parts, precedence: Precedence::Multiplicative }
    }

    pub(crate) fn not(mut self) -> Self {
        if let [Part::Text(_) | Part::Column { .. }, Part::Text(suffix)] = &mut self.parts[..] {
            if suffix == " IS NOT NULL" {
                *suffix = " IS NULL".into();
                return self;
            }
        }
        let mut parts = vec![Part::Text("NOT ".into())];
        parts.extend(self.operand(Precedence::Primary, true));
        Self { parts, precedence: Precedence::Not }
    }

    pub(crate) fn in_list(self, operator: &'static str, values: Arc<[DbValue]>) -> Self {
        let mut parts = self.operand(Precedence::Comparison, false);
        parts.extend([Part::Text(format!(" {operator} (").into()), Part::List(values), Part::Text(")".into())]);
        Self { parts, precedence: Precedence::Comparison }
    }

    pub(crate) fn and(self, other: Self) -> Self {
        self.binary("AND", other, Precedence::And)
    }

    pub(crate) fn or(self, other: Self) -> Self {
        self.binary("OR", other, Precedence::Or)
    }

    /// The parts for use below an operator, in parentheses if they are needed.
    fn operand(self, precedence: Precedence, same_is_allowed: bool) -> Vec<Part> {
        if self.precedence > precedence || same_is_allowed && self.precedence == precedence {
            return self.parts;
        }
        let mut parts = Vec::with_capacity(self.parts.len() + 2);
        parts.push(Part::Text("(".into()));
        parts.extend(self.parts);
        parts.push(Part::Text(")".into()));
        parts
    }
}

/// `CalculateParameterBucketSize`: the number of placeholders for a list.
/// Lists of similar length share one text, so the database can reuse its plan;
/// the last value fills up the rest.
fn padded_length(count: usize) -> usize {
    let bucket = match count {
        0..=5 => 1,
        6..=150 => 10,
        151..=750 => 50,
        751..=2000 => 100,
        _ => 200,
    };
    count.next_multiple_of(bucket)
}

pub(crate) struct Rendered {
    pub(crate) text: String,
    /// See [`DbCommand::masked_text`](crate::DbCommand::masked_text).
    pub(crate) masked_text: Option<String>,
    /// Numbered in the order in which they appear.
    pub(crate) parameters: Vec<DbValue>,
}

/// The text of a statement and the values of its parameters.
pub(crate) fn render(parts: &[Part], provider: &dyn IRelationalProvider) -> Result<Rendered> {
    let helper = provider.sql_generation_helper();
    let count = |length: &dyn Fn(usize) -> usize| -> usize {
        let count = |part: &Part| match part {
            Part::Text(_) | Part::Column { .. } => 0,
            Part::Parameter(_) => 1,
            Part::List(values) => length(values.len()),
        };
        parts.iter().map(count).sum()
    };
    let is_padded = count(&padded_length) <= provider.max_parameters();
    let has_literals = count(&|n| n) > provider.max_parameters();

    let mut sql = String::new();
    // Where the literals are.
    let mut literals = Vec::new();
    let mut values = Vec::new();
    // Something that is there twice has the same parameters, so that databases
    // see that it is the same.
    let mut indexes: HashMap<*const DbValue, usize> = HashMap::new();
    let mut lists: HashMap<*const [DbValue], usize> = HashMap::new();
    for part in parts {
        match part {
            Part::Text(text) => sql.push_str(text),
            Part::Column { text, .. } => sql.push_str(text),
            Part::Parameter(value) => {
                let index = *indexes.entry(Arc::as_ptr(value)).or_insert_with(|| {
                    values.push(DbValue::clone(value));
                    values.len() - 1
                });
                helper.append_parameter(&mut sql, index);
            }
            Part::List(list) => {
                let start = sql.len();
                let length = if is_padded { padded_length(list.len()) } else { list.len() };
                let last = list.last().into_iter().cycle();
                let first = *lists.entry(Arc::as_ptr(list)).or_insert(values.len());
                for (position, value) in list.iter().chain(last).take(length).enumerate() {
                    if position > 0 {
                        sql.push_str(", ");
                    }
                    if has_literals {
                        helper.append_literal(&mut sql, value)?;
                    } else {
                        helper.append_parameter(&mut sql, first + position);
                        if first + position == values.len() {
                            values.push(value.clone());
                        }
                    }
                }
                if has_literals {
                    literals.push(start..sql.len());
                }
            }
        }
    }
    let masked_text = (!literals.is_empty()).then(|| {
        let mut masked = String::new();
        let mut end = 0;
        for range in literals {
            masked.push_str(&sql[end..range.start]);
            masked.push_str("'?', ...");
            end = range.end;
        }
        masked + &sql[end..]
    });
    Ok(Rendered { text: sql, masked_text, parameters: values })
}
