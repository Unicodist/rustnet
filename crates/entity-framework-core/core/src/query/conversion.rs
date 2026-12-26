//! `ApplyTypeMapping`: queries for properties that are stored as another type.
//!
//! The expressions of an application are about the values of the properties. A
//! provider gets a query about the values that are stored: a constant that is
//! compared with a converted column is converted too, and the type of an entity
//! is a condition on the discriminator column. The values that come back
//! are converted here as well, so no provider needs to know of converters.

use std::borrow::Cow;
use std::sync::Arc;

use rustnet_system::{Exception, Result};

use super::node::{Aggregation, BinaryOperator, ExpressionNode, NodeRef, UnaryOperator};
use crate::entity::conversion_error;
use crate::metadata::{EntityType, storing_error};
use crate::storage::{Aggregate, Ordering, Query, QueryColumn, QueryOperator, QueryResultKind, QuerySource};
use crate::value::{DbType, DbValue};
use crate::value_conversion::AnyValueConverter;

/// A converter, and the property that has it.
#[derive(Clone)]
struct Converted {
    converter: AnyValueConverter,
    entity_type: Arc<EntityType>,
    property: usize,
}

impl Converted {
    fn of_property(entity_type: &Arc<EntityType>, property: usize) -> Option<Self> {
        let converter = entity_type.properties[property].converter.clone()?;
        Some(Self { converter, entity_type: entity_type.clone(), property })
    }

    fn name(&self) -> &str {
        self.entity_type.properties[self.property].name()
    }

    fn is_bool(&self) -> bool {
        self.converter.model_type() == DbType::Boolean
    }

    fn store(&self, value: DbValue) -> Result<DbValue> {
        self.converter.convert_to_provider(value).map_err(|e| storing_error(e, self.entity_type.name, self.name()))
    }

    fn constant(&self, value: DbValue) -> Result<ExpressionNode> {
        Ok(ExpressionNode::Constant(self.store(value)?, self.converter.provider_type()))
    }
}

/// How the values of an expression are stored.
enum Storage<'a> {
    /// It has only constants, so as the other operand.
    Any,
    /// As they are.
    Plain,
    Converted(&'a Converted),
}

impl<'a> Storage<'a> {
    fn converted(self) -> Option<&'a Converted> {
        match self {
            Self::Converted(converted) => Some(converted),
            Self::Any | Self::Plain => None,
        }
    }
}

/// The rows after a step of a query.
struct Columns {
    columns: Vec<QueryColumn>,
    converted: Vec<Option<Converted>>,
}

/// Converts the rows that a query returns.
#[derive(Default)]
pub(crate) struct RowConverter(Vec<RowConversion>);

struct RowConversion {
    column: usize,
    converted: Converted,
    /// The first column of the entity, if only some types of its hierarchy have
    /// the property. Another type can store something else in the column.
    entity: Option<usize>,
}

impl RowConverter {
    fn new(columns: Columns) -> Self {
        let Columns { columns, converted } = columns;
        let conversions = converted.into_iter().enumerate().filter_map(|(column, converted)| {
            let converted = converted?;
            let hierarchy = converted.entity_type.hierarchy.as_ref();
            let hierarchy = hierarchy.filter(|h| !h.types[0].members.contains(converted.property));
            let entity = hierarchy.zip(column.checked_sub(converted.property)).and_then(|(hierarchy, first)| {
                let (discriminator, _) = columns.get(first..)?.get(hierarchy.discriminator)?.property.as_ref()?;
                let is_whole = first + discriminator.properties.len() <= columns.len();
                (is_whole && discriminator.root == converted.entity_type.root).then_some(first)
            });
            Some(RowConversion { column, converted, entity })
        });
        let mut conversions: Vec<_> = conversions.collect();
        // Those that need the type of the row come after its discriminator.
        conversions.sort_by_key(|c| c.entity.is_some());
        Self(conversions)
    }

    /// Turns the stored values into those of the properties.
    pub(crate) fn convert(&self, rows: &mut [Vec<DbValue>]) -> Result<()> {
        if self.0.is_empty() {
            return Ok(());
        }
        for row in rows {
            for RowConversion { column, converted, entity } in &self.0 {
                let Converted { converter, entity_type, property } = converted;
                if let Some(entity) = entity.and_then(|first| row.get_mut(first..first + entity_type.properties.len()))
                {
                    if !entity_type.is_property_of_row(*property, entity)? {
                        entity[*property] = DbValue::Null;
                        continue;
                    }
                }
                // A row that is too short is reported when it is taken apart.
                let Some(value) = row.get_mut(*column) else { continue };
                let stored = std::mem::replace(value, DbValue::Null);
                *value = converter
                    .convert_from_provider(stored)
                    .map_err(|e| conversion_error(e, entity_type.name, converted.name()))?;
            }
        }
        Ok(())
    }
}

/// A query about stored values.
pub(crate) struct TranslatedQuery<'a> {
    pub(crate) query: Cow<'a, Query>,
    pub(crate) rows: RowConverter,
}

impl Query {
    /// Whether it looks for a key that can't be stored, such as 1000 for an
    /// `u8`. No row has it.
    pub(crate) fn has_impossible_key(&self) -> bool {
        let (Some(key), Some(entity_type)) = (&self.key, self.source.entity_type()) else { return false };
        entity_type.has_converters
            && entity_type.key.iter().zip(key).any(|(index, value)| {
                entity_type.properties[*index].converter.is_some()
                    && entity_type.convert_to_provider(*index, value.clone()).is_err()
            })
    }

    /// The query for the provider, and what to do with its rows.
    pub(crate) fn translated(&self) -> Result<TranslatedQuery<'_>> {
        let query = self.balanced()?;
        if !query.needs_translation() {
            return Ok(TranslatedQuery { query, rows: RowConverter::default() });
        }
        let mut query = query.into_owned();
        let columns = translate(&mut query)?;
        let columns = match &mut query.result {
            QueryResultKind::Rows => columns,
            QueryResultKind::Any | QueryResultKind::Count => Columns { columns: Vec::new(), converted: Vec::new() },
            QueryResultKind::Aggregate { aggregate, selector, db_type } => {
                let converted = vec![columns.aggregate(*aggregate, selector, db_type)?];
                Columns { columns: Vec::new(), converted }
            }
        };
        Ok(TranslatedQuery { query: Cow::Owned(query), rows: RowConverter::new(columns) })
    }
}

/// Translates a balanced query, and the values that properties are set to for
/// each of its rows.
pub(super) fn translate_setters<'a>(
    query: &mut Query,
    setters: impl IntoIterator<Item = (&'a Arc<EntityType>, usize, &'a mut ExpressionNode)>,
) -> Result<()> {
    if !query.needs_translation() {
        return Ok(());
    }
    let columns = translate(query)?;
    for (entity_type, property, value) in setters {
        *value = columns.convert(value, Converted::of_property(entity_type, property).as_ref())?;
    }
    Ok(())
}

/// Changes everything but the result.
fn translate(query: &mut Query) -> Result<Columns> {
    let mut columns = Columns::of_source(&query.source);
    if let (Some(key), Some(entity_type)) = (&mut query.key, query.source.entity_type()) {
        for (value, index) in key.iter_mut().zip(&entity_type.key) {
            *value = entity_type.convert_to_provider(*index, value.clone())?;
        }
    }
    for operator in &mut query.operators {
        columns.apply(operator)?;
    }
    Ok(columns)
}

impl Columns {
    fn of_source(source: &QuerySource) -> Self {
        let columns = source.columns();
        let converted = match source.entity_type() {
            Some(entity_type) => (0..columns.len()).map(|i| Converted::of_property(entity_type, i)).collect(),
            None => vec![None; columns.len()],
        };
        Self { columns, converted }
    }

    /// Translates an operator, and goes on with the rows after it.
    fn apply(&mut self, operator: &mut QueryOperator) -> Result<()> {
        let converted = match operator {
            QueryOperator::Where(predicate) => {
                *predicate = self.convert(predicate, None)?;
                None
            }
            QueryOperator::OrderBy(orderings) | QueryOperator::ThenBy(orderings) => {
                for Ordering { key, .. } in orderings {
                    self.keep(key)?;
                }
                None
            }
            QueryOperator::Select(nodes) => {
                Some(nodes.iter_mut().map(|node| self.keep(node)).collect::<Result<Vec<_>>>()?)
            }
            QueryOperator::GroupBy { keys, aggregations } => {
                let mut converted = keys.iter_mut().map(|key| self.keep(key)).collect::<Result<Vec<_>>>()?;
                for aggregation in aggregations {
                    converted.push(self.aggregation(aggregation)?);
                }
                Some(converted)
            }
            QueryOperator::Join { inner, keys, .. } => {
                let inner = translate(inner)?;
                for (outer_key, inner_key) in keys {
                    (*outer_key, *inner_key) = compare((self, outer_key), (&inner, inner_key))?;
                }
                Some(self.converted.iter().cloned().chain(inner.converted).collect())
            }
            QueryOperator::Reverse | QueryOperator::Limit { .. } | QueryOperator::Distinct => None,
        };
        if let Some(columns) = operator.columns(&self.columns) {
            self.columns = columns;
        }
        if let Some(converted) = converted {
            self.converted = converted;
        }
        Ok(())
    }

    /// Translates an expression whose values stay as they are stored, and
    /// returns how that is.
    fn keep(&self, node: &mut ExpressionNode) -> Result<Option<Converted>> {
        let converted = self.storage(node).converted().cloned();
        *node = self.convert(node, converted.as_ref())?;
        Ok(converted)
    }

    fn aggregation(&self, aggregation: &mut Aggregation) -> Result<Option<Converted>> {
        if let Some(filter) = &mut aggregation.filter {
            *filter = self.operand(filter, None)?;
        }
        let Some(selector) = &mut aggregation.selector else { return Ok(None) };
        let mut node = ExpressionNode::clone(selector);
        let converted = self.aggregate(aggregation.aggregate, &mut node, &mut aggregation.db_type)?;
        *selector = NodeRef::new(node);
        Ok(converted)
    }

    fn aggregate(
        &self,
        aggregate: Aggregate,
        selector: &mut ExpressionNode,
        db_type: &mut DbType,
    ) -> Result<Option<Converted>> {
        match aggregate {
            Aggregate::Count => self.keep(selector).map(|_| None),
            // One of the stored values.
            Aggregate::Min | Aggregate::Max => {
                let converted = self.keep(selector)?;
                if let Some(converted) = &converted {
                    *db_type = converted.converter.provider_type();
                }
                Ok(converted)
            }
            Aggregate::Sum | Aggregate::Average => {
                *selector = self.convert(selector, None)?;
                Ok(None)
            }
        }
    }

    fn storage(&self, node: &ExpressionNode) -> Storage<'_> {
        match node {
            ExpressionNode::Constant(..) => Storage::Any,
            ExpressionNode::Property(index) => match &self.converted[*index] {
                Some(converted) => Storage::Converted(converted),
                None => Storage::Plain,
            },
            ExpressionNode::Binary(BinaryOperator::Coalesce, a, b) | ExpressionNode::Conditional(_, a, b) => {
                match (self.storage(a), self.storage(b)) {
                    (Storage::Converted(converted), _) | (_, Storage::Converted(converted)) => {
                        Storage::Converted(converted)
                    }
                    (Storage::Any, Storage::Any) => Storage::Any,
                    _ => Storage::Plain,
                }
            }
            _ => Storage::Plain,
        }
    }

    fn operand(&self, node: &ExpressionNode, target: Option<&Converted>) -> Result<NodeRef> {
        self.convert(node, target).map(NodeRef::new)
    }

    /// The expression with values that are stored like those of `target`, or as
    /// they are.
    fn convert(&self, node: &ExpressionNode, target: Option<&Converted>) -> Result<ExpressionNode> {
        match node {
            ExpressionNode::Constant(value, _) => match target {
                Some(target) => target.constant(value.clone()),
                None => Ok(node.clone()),
            },
            ExpressionNode::Binary(BinaryOperator::Coalesce, left, right) => Ok(ExpressionNode::Binary(
                BinaryOperator::Coalesce,
                self.operand(left, target)?,
                self.operand(right, target)?,
            )),
            ExpressionNode::Conditional(test, if_true, if_false) => Ok(ExpressionNode::Conditional(
                self.operand(test, None)?,
                self.operand(if_true, target)?,
                self.operand(if_false, target)?,
            )),
            ExpressionNode::Property(index) => {
                let own = self.converted[*index].as_ref();
                match own {
                    Some(own) if target.is_some_and(|t| t.converter == own.converter) => Ok(node.clone()),
                    // The database can tell which of the two values it is.
                    Some(own) if own.is_bool() => {
                        let is_true = ExpressionNode::binary(
                            BinaryOperator::Equal,
                            node.clone(),
                            own.constant(DbValue::Boolean(true))?,
                        );
                        self.store(
                            node,
                            or_null(node, self.columns[*index].is_nullable, is_true, DbType::Boolean),
                            target,
                        )
                    }
                    Some(own) => Err(not_translated(own, target)),
                    None => self.store(node, node.clone(), target),
                }
            }
            ExpressionNode::Unary(UnaryOperator::IsType(type_id), operand) => {
                let ExpressionNode::Property(column) = &**operand else { return Err(type_not_known()) };
                let entity_type = self.columns[*column].property.as_ref().map(|(entity_type, _)| entity_type);
                let condition = entity_type.and_then(|e| e.is_type(*type_id, *column));
                self.convert(&condition.ok_or_else(type_not_known)?, target)
            }
            _ => self.store(node, self.convert_operands(node)?, target),
        }
    }

    /// Converts the values that `translated` calculates. Only a boolean has few
    /// enough of them.
    fn store(
        &self,
        node: &ExpressionNode,
        translated: ExpressionNode,
        target: Option<&Converted>,
    ) -> Result<ExpressionNode> {
        let Some(target) = target else { return Ok(translated) };
        if !target.is_bool() {
            return Err(not_translated(target, None));
        }
        let stored = ExpressionNode::conditional(
            translated.clone(),
            target.constant(DbValue::Boolean(true))?,
            target.constant(DbValue::Boolean(false))?,
        );
        Ok(or_null(&translated, node.is_nullable(&self.columns), stored, target.converter.provider_type()))
    }

    /// Whether `constant` is a value that can't be stored in the column which it
    /// is compared with, such as 1000 for an `u8`. So no row has it.
    fn is_never_stored(&self, constant: &ExpressionNode, other: &ExpressionNode) -> bool {
        let ExpressionNode::Constant(value, _) = constant else { return false };
        // Something in `other` can be the reason for an error as well. That one
        // stays, because the values may be equal then.
        self.storage(other).converted().is_some_and(|converted| {
            converted.store(value.clone()).is_err() && self.convert(other, Some(converted)).is_ok()
        })
    }

    /// An operator or a method, whose result isn't stored in any way.
    fn convert_operands(&self, node: &ExpressionNode) -> Result<ExpressionNode> {
        Ok(match node {
            ExpressionNode::Unary(UnaryOperator::IsNull, operand) => {
                ExpressionNode::Unary(UnaryOperator::IsNull, self.operand(operand, self.storage(operand).converted())?)
            }
            ExpressionNode::Unary(operator, operand) => ExpressionNode::Unary(*operator, self.operand(operand, None)?),
            ExpressionNode::Binary(operator, left, right)
                if matches!(operator, BinaryOperator::Equal | BinaryOperator::NotEqual)
                    && (self.is_never_stored(left, right) || self.is_never_stored(right, left)) =>
            {
                let is_different = *operator == BinaryOperator::NotEqual;
                ExpressionNode::Constant(DbValue::Boolean(is_different), DbType::Boolean)
            }
            ExpressionNode::Binary(operator, left, right) if operator.is_comparison() => {
                let (left, right) = compare((self, left), (self, right))?;
                ExpressionNode::binary(*operator, left, right)
            }
            ExpressionNode::Binary(operator, left, right) => {
                ExpressionNode::Binary(*operator, self.operand(left, None)?, self.operand(right, None)?)
            }
            ExpressionNode::In(operand, values) => match self.storage(operand).converted() {
                Some(converted) => {
                    // No row has one that can't be stored.
                    let values = values.iter().filter_map(|value| converted.store(value.clone()).ok()).collect();
                    ExpressionNode::In(self.operand(operand, Some(converted))?, values)
                }
                None => ExpressionNode::In(self.operand(operand, None)?, values.clone()),
            },
            ExpressionNode::Cast(operand, db_type) => ExpressionNode::Cast(self.operand(operand, None)?, *db_type),
            ExpressionNode::Call(method, arguments) => {
                let arguments = arguments.iter().map(|a| self.operand(a, None)).collect::<Result<_>>()?;
                ExpressionNode::Call(*method, arguments)
            }
            // The others have no operands, or were handled before.
            _ => node.clone(),
        })
    }
}

/// Two expressions whose values are stored in the same way, so that they can be
/// compared. Each belongs to the rows next to it.
fn compare(
    (left_columns, left): (&Columns, &ExpressionNode),
    (right_columns, right): (&Columns, &ExpressionNode),
) -> Result<(ExpressionNode, ExpressionNode)> {
    let target = match (left_columns.storage(left), right_columns.storage(right)) {
        (Storage::Converted(a), Storage::Converted(b)) if a.converter == b.converter => Some(a),
        (Storage::Converted(converted), Storage::Any) | (Storage::Any, Storage::Converted(converted)) => {
            Some(converted)
        }
        (Storage::Converted(a), Storage::Converted(b)) if !a.is_bool() => return Err(not_translated(a, Some(b))),
        _ => None,
    };
    Ok((left_columns.convert(left, target)?, right_columns.convert(right, target)?))
}

/// `value`, or null if `node` can be null and is.
fn or_null(node: &ExpressionNode, is_nullable: bool, value: ExpressionNode, db_type: DbType) -> ExpressionNode {
    if !is_nullable {
        return value;
    }
    let is_null = ExpressionNode::unary(UnaryOperator::IsNull, node.clone());
    ExpressionNode::conditional(is_null, ExpressionNode::Constant(DbValue::Null, db_type), value)
}

fn type_not_known() -> Exception {
    Exception::invalid_operation(
        "The query could not be translated, because the type of an entity is only known while the query has all of its \
         columns.",
    )
}

fn not_translated(converted: &Converted, other: Option<&Converted>) -> Exception {
    let name = |c: &Converted| format!("'{}.{}'", c.entity_type.name, c.name());
    Exception::invalid_operation(match other {
        Some(other) => format!(
            "The query could not be translated, because the properties {} and {} are stored with different value \
             converters. Give both the same converter to compare or combine them in a query.",
            name(converted),
            name(other)
        ),
        None => format!(
            "The query could not be translated, because the property {} is stored with a value converter. The database \
             can compare it with values, and with properties that have the same converter, but it can't calculate with \
             it, call methods on it, or combine it with something that is stored in another way.",
            name(converted)
        ),
    })
}
