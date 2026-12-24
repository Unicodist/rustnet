//! `RelationalQueryableMethodTranslatingExpressionVisitor` and
//! `QuerySqlGenerator`: turns queries into `SELECT` statements.

use std::sync::Arc;

use rustnet_entity_framework_core::metadata::EntityType;
use rustnet_entity_framework_core::query::{BinaryOperator, ExpressionNode, Method, NodeRef, UnaryOperator};
use rustnet_entity_framework_core::storage::{Aggregate, Ordering, Query, QueryOperator, QueryResultKind};
use rustnet_entity_framework_core::{DbType, DbValue};
use rustnet_system::{Exception, Result};

use crate::metadata::Table;
use crate::sql::{Part, Precedence, SqlExpression, render};
use crate::storage::{DbCommand, IRelationalProvider, MethodArgument};

/// `SelectExpression`: a `SELECT` statement without its columns. Its rows
/// have the columns of the table.
struct Select {
    source: Source,
    alias: String,
    predicate: Option<SqlExpression>,
    /// Not translated yet, because a query around this one repeats them.
    orderings: Vec<Ordering>,
    offset: u64,
    limit: Option<u64>,
}

enum Source {
    Table,
    Subquery(Box<Select>),
}

impl Select {
    fn new(source: Source, alias: String) -> Self {
        Self { source, alias, predicate: None, orderings: Vec::new(), offset: 0, limit: None }
    }

    /// Whether rows are left out by number. What comes next then needs a query
    /// around this one.
    fn is_limited(&self) -> bool {
        self.offset > 0 || self.limit.is_some()
    }

    /// `PushdownIntoSubquery()`. The order stays, because the rows of a
    /// subquery have none.
    fn push_down(self, alias: String) -> Self {
        let orderings = self.orderings.clone();
        Self { orderings, ..Self::new(Source::Subquery(Box::new(self)), alias) }
    }
}

/// What a `SELECT` returns.
enum Projection {
    Columns,
    Expression(SqlExpression),
}

pub(crate) struct QueryTranslator<'a> {
    provider: &'a dyn IRelationalProvider,
    table: &'a Table,
    entity_type: &'a EntityType,
}

fn not_supported() -> Exception {
    Exception::not_supported("The database provider doesn't support this query.")
}

fn text(sql: &'static str) -> Part {
    Part::Text(sql.into())
}

fn always(value: bool) -> SqlExpression {
    let one = SqlExpression::raw("1");
    one.binary("=", SqlExpression::raw(if value { "1" } else { "0" }), Precedence::Comparison)
}

impl<'a> QueryTranslator<'a> {
    pub(crate) fn new(provider: &'a dyn IRelationalProvider, table: &'a Table) -> Self {
        Self { provider, table, entity_type: table.entity_type() }
    }

    /// The statement for a query without a key.
    pub(crate) fn translate(&self, query: &Query) -> Result<DbCommand> {
        let first = self.table.name().chars().next().filter(|c| c.is_alphabetic());
        let name = first.map_or_else(|| "t".to_owned(), |c| c.to_lowercase().to_string());
        let mut select = Select::new(Source::Table, name.clone());
        let mut subqueries = 0;
        let mut push_down = |select: Select| {
            subqueries += 1;
            select.push_down(format!("{name}{}", subqueries - 1))
        };
        for operator in &query.operators {
            if select.is_limited() {
                select = push_down(select);
            }
            match operator {
                QueryOperator::Where(predicate) => {
                    let predicate = self.predicate(predicate, false, &select.alias)?;
                    select.predicate = Some(match select.predicate {
                        Some(earlier) => earlier.and(predicate),
                        None => predicate,
                    });
                }
                QueryOperator::OrderBy(orderings) => select.orderings.clone_from(orderings),
                QueryOperator::Limit { offset, limit } => (select.offset, select.limit) = (*offset, *limit),
                _ => return Err(not_supported()),
            }
        }

        let one = || Projection::Expression(SqlExpression::raw("1"));
        let count = || Projection::Expression(SqlExpression::raw("COUNT(*)"));
        let mut parts = Vec::new();
        let columns: Arc<[DbType]> = match &query.result {
            QueryResultKind::Entities => {
                self.append_select(&mut parts, &select, &Projection::Columns, 0)?;
                self.table.column_types.clone()
            }
            // Which rows are left out makes no difference to their number, so
            // these need no order.
            QueryResultKind::Any => {
                select.orderings.clear();
                parts.push(text("SELECT EXISTS (\n    "));
                self.append_select(&mut parts, &select, &one(), 1)?;
                parts.push(text(")"));
                Arc::new([DbType::Boolean])
            }
            QueryResultKind::Count => {
                select.orderings.clear();
                if select.is_limited() {
                    parts.push(text("SELECT COUNT(*)\nFROM (\n    "));
                    self.append_select(&mut parts, &select, &one(), 1)?;
                    parts.push(Part::Text(format!("\n) AS {}", self.delimit(&push_down(select).alias)).into()));
                } else {
                    self.append_select(&mut parts, &select, &count(), 0)?;
                }
                Arc::new([DbType::Int64])
            }
            QueryResultKind::Aggregate { aggregate, selector, db_type } => {
                if select.is_limited() {
                    select = push_down(select);
                }
                select.orderings.clear();
                let value = self.aggregate(*aggregate, selector, &select.alias)?;
                self.append_select(&mut parts, &select, &Projection::Expression(value), 0)?;
                Arc::new([*db_type])
            }
            _ => return Err(not_supported()),
        };
        parts.push(text(";"));
        let rendered = render(&parts, self.provider)?;
        let masked_text = rendered.masked_text.map(Into::into);
        Ok(DbCommand { text: rendered.text.into(), masked_text, parameters: rendered.parameters, columns })
    }

    fn delimit(&self, name: &str) -> String {
        self.provider.sql_generation_helper().delimit_identifier(name)
    }

    fn column(&self, index: usize, alias: &str) -> String {
        format!("{}.{}", self.delimit(alias), self.table.columns[index])
    }

    fn append_select(
        &self,
        parts: &mut Vec<Part>,
        select: &Select,
        projection: &Projection,
        depth: usize,
    ) -> Result<()> {
        let new_line = format!("\n{}", "    ".repeat(depth));
        let alias = &select.alias;
        parts.push(text("SELECT "));
        match projection {
            Projection::Columns => {
                let columns = (0..self.table.columns.len()).map(|i| self.column(i, alias));
                parts.push(Part::Text(columns.collect::<Vec<_>>().join(", ").into()));
            }
            Projection::Expression(expression) => parts.extend_from_slice(&expression.parts),
        }
        let name = self.delimit(alias);
        match &select.source {
            Source::Table => {
                parts.push(Part::Text(format!("{new_line}FROM {} AS {name}", self.table.delimited_name).into()));
            }
            Source::Subquery(inner) => {
                parts.push(Part::Text(format!("{new_line}FROM ({new_line}    ").into()));
                self.append_select(parts, inner, &Projection::Columns, depth + 1)?;
                parts.push(Part::Text(format!("{new_line}) AS {name}").into()));
            }
        }
        if let Some(predicate) = &select.predicate {
            parts.push(Part::Text(format!("{new_line}WHERE ").into()));
            parts.extend_from_slice(&predicate.parts);
        }
        for (position, ordering) in select.orderings.iter().enumerate() {
            parts.push(Part::Text(if position == 0 { format!("{new_line}ORDER BY ").into() } else { ", ".into() }));
            let db_type = ordering.key.db_type(self.entity_type);
            if !self.provider.is_ordered(db_type) {
                return Err(self.not_ordered("sort by", db_type));
            }
            parts.extend(self.value(&ordering.key, alias)?.parts);
            if ordering.is_descending {
                parts.push(text(" DESC"));
            }
            if ordering.key.is_nullable(self.entity_type) {
                if let Some(nulls) = self.provider.null_ordering(ordering.is_descending) {
                    parts.push(Part::Text(format!(" {nulls}").into()));
                }
            }
        }
        if select.is_limited() {
            let integer = |n: u64| SqlExpression::parameter(DbValue::Int64(i64::try_from(n).unwrap_or(i64::MAX)));
            let limit = select.limit.map(integer).or_else(|| {
                // A database that needs a limit before the offset.
                self.provider.no_limit().map(SqlExpression::raw)
            });
            let mut separator = new_line;
            for (keyword, value) in
                [("LIMIT ", limit), ("OFFSET ", (select.offset > 0).then(|| integer(select.offset)))]
            {
                if let Some(value) = value {
                    parts.push(Part::Text(format!("{separator}{keyword}").into()));
                    parts.extend(value.parts);
                    separator = " ".to_owned();
                }
            }
        }
        Ok(())
    }

    fn not_ordered(&self, operation: &str, db_type: DbType) -> Exception {
        Exception::not_supported(format!(
            "The database provider '{}' can't {operation} values of type '{}'. Convert the values to a supported type, \
             or read the entities and do it in memory.",
            self.provider.name(),
            db_type.type_name()
        ))
    }

    fn aggregate(&self, aggregate: Aggregate, selector: &ExpressionNode, alias: &str) -> Result<SqlExpression> {
        let db_type = selector.db_type(self.entity_type);
        if !self.provider.is_ordered(db_type) {
            return Err(self.not_ordered("aggregate", db_type));
        }
        let value = self.value(selector, alias)?;
        if let Some(sql) = self.provider.translate_aggregate(aggregate, db_type, &value) {
            return Ok(sql);
        }
        Ok(match aggregate {
            Aggregate::Min => SqlExpression::function("MIN", [value]),
            Aggregate::Max => SqlExpression::function("MAX", [value]),
            Aggregate::Sum => {
                let sum = SqlExpression::function("SUM", [value]);
                SqlExpression::function("COALESCE", [sum, SqlExpression::raw("0")])
            }
            Aggregate::Average if db_type.is_integer() => {
                let value = value.cast(self.provider.type_name(DbType::Double));
                SqlExpression::function("AVG", [value])
            }
            Aggregate::Average => SqlExpression::function("AVG", [value]),
            _ => return Err(not_supported()),
        })
    }

    /// The condition `node`, or its opposite. In C#, a condition is true or
    /// false, but in SQL, it is null when it compares with null. `WHERE`, `AND`
    /// and `OR` treat that like false, but `NOT` doesn't. So there is no `NOT`
    /// around such a condition: the opposite of `a > b` is
    /// `a <= b OR a IS NULL OR b IS NULL`.
    fn predicate(&self, node: &ExpressionNode, is_negated: bool, alias: &str) -> Result<SqlExpression> {
        let negate = |sql: SqlExpression| if is_negated { sql.not() } else { sql };
        Ok(match node {
            ExpressionNode::Unary(UnaryOperator::Not, operand) => self.predicate(operand, !is_negated, alias)?,
            ExpressionNode::Unary(UnaryOperator::IsNull, operand) => self.is_null(operand, !is_negated, alias)?,
            ExpressionNode::Binary(operator, left, right) if operator.is_logical() => {
                let is_and = (*operator == BinaryOperator::AndAlso) != is_negated;
                let left = self.predicate(left, is_negated, alias)?;
                let right = self.predicate(right, is_negated, alias)?;
                if is_and { left.and(right) } else { left.or(right) }
            }
            ExpressionNode::Binary(operator @ (BinaryOperator::Equal | BinaryOperator::NotEqual), left, right) => {
                let is_equal = (*operator == BinaryOperator::Equal) != is_negated;
                self.equality(left, right, is_equal, alias)?
            }
            ExpressionNode::Binary(operator, left, right) if operator.is_relational() => {
                self.comparison(*operator, left, right, is_negated, alias)?
            }
            ExpressionNode::In(operand, values) => self.is_in(operand, values, !is_negated, alias)?,
            ExpressionNode::Call(method, arguments) => {
                let sql = negate(self.call(*method, arguments, alias)?);
                if is_negated { self.or_any_null(sql, arguments.iter().map(|a| &**a), alias)? } else { sql }
            }
            _ => negate(self.value(node, alias)?),
        })
    }

    /// `sql OR a IS NULL OR b IS NULL`, for the nodes that can be null.
    fn or_any_null<'n>(
        &self,
        sql: SqlExpression,
        nodes: impl Iterator<Item = &'n ExpressionNode>,
        alias: &str,
    ) -> Result<SqlExpression> {
        let mut result = sql;
        for node in nodes.filter(|n| self.is_nullable(n)) {
            result = result.or(self.is_null(node, true, alias)?);
        }
        Ok(result)
    }

    fn is_null(&self, node: &ExpressionNode, is_null: bool, alias: &str) -> Result<SqlExpression> {
        if let ExpressionNode::Constant(value, _) = node {
            return Ok(always(value.is_null() == is_null));
        }
        Ok(self.value(node, alias)?.suffix(if is_null { "IS NULL" } else { "IS NOT NULL" }))
    }

    fn equality(
        &self,
        left: &ExpressionNode,
        right: &ExpressionNode,
        is_equal: bool,
        alias: &str,
    ) -> Result<SqlExpression> {
        for (a, b) in [(left, right), (right, left)] {
            if matches!(a, ExpressionNode::Constant(DbValue::Null, _)) {
                return self.is_null(b, is_equal, alias);
            }
        }
        // Not twice, so that a value stays one parameter.
        let (a, b) = (self.value(left, alias)?, self.value(right, alias)?);
        let is_null = |sql: &SqlExpression| sql.clone().suffix("IS NULL");
        let is_not_null = |sql: &SqlExpression| sql.clone().suffix("IS NOT NULL");
        let compared = a.clone().binary(if is_equal { "=" } else { "<>" }, b.clone(), Precedence::Comparison);
        // The null of a calculation without a result doesn't equal another one.
        let can_both_be_null = left.is_nullable(self.entity_type) && right.is_nullable(self.entity_type);
        Ok(match (self.is_nullable(left), self.is_nullable(right), is_equal) {
            (_, _, true) if can_both_be_null => compared.or(is_null(&a).and(is_null(&b))),
            (_, _, false) if can_both_be_null => {
                compared.or(is_null(&a)).or(is_null(&b)).and(is_not_null(&a).or(is_not_null(&b)))
            }
            (true, true, false) => compared.or(is_null(&a)).or(is_null(&b)),
            (true, false, false) => compared.or(is_null(&a)),
            (false, true, false) => compared.or(is_null(&b)),
            _ => compared,
        })
    }

    fn comparison(
        &self,
        operator: BinaryOperator,
        left: &ExpressionNode,
        right: &ExpressionNode,
        is_negated: bool,
        alias: &str,
    ) -> Result<SqlExpression> {
        let db_type = left.db_type(self.entity_type);
        if !self.provider.is_ordered(db_type) {
            return Err(self.not_ordered("compare", db_type));
        }
        if [left, right].iter().any(|n| matches!(n, ExpressionNode::Constant(DbValue::Null, _))) {
            return Ok(always(is_negated));
        }
        // `NaN` is neither greater than a number nor less than or equal to it.
        let is_flipped = is_negated && !matches!(db_type, DbType::Single | DbType::Double);
        let symbol = match (operator, is_flipped) {
            (BinaryOperator::LessThan, false) | (BinaryOperator::GreaterThanOrEqual, true) => "<",
            (BinaryOperator::LessThanOrEqual, false) | (BinaryOperator::GreaterThan, true) => "<=",
            (BinaryOperator::GreaterThan, false) | (BinaryOperator::LessThanOrEqual, true) => ">",
            _ => ">=",
        };
        let mut sql = self.value(left, alias)?.binary(symbol, self.value(right, alias)?, Precedence::Comparison);
        if is_negated {
            if !is_flipped {
                sql = sql.not();
            }
            sql = self.or_any_null(sql, [left, right].into_iter(), alias)?;
        }
        Ok(sql)
    }

    fn is_in(
        &self,
        operand: &ExpressionNode,
        values: &Arc<[DbValue]>,
        is_in: bool,
        alias: &str,
    ) -> Result<SqlExpression> {
        let is_nullable = self.is_nullable(operand);
        let has_null = values.iter().any(DbValue::is_null);
        let values = match has_null {
            true => values.iter().filter(|v| !v.is_null()).cloned().collect(),
            false => values.clone(),
        };
        // Whether the condition is true for null.
        let includes_null = is_nullable && has_null == is_in;
        if values.is_empty() {
            return match (is_nullable && has_null, is_in) {
                (true, _) => self.is_null(operand, is_in, alias),
                (false, _) => Ok(always(!is_in)),
            };
        }
        let sql = self.value(operand, alias)?;
        let db_type = operand.db_type(self.entity_type);
        let sql = match self.provider.translate_in(&sql, db_type, &values, is_in) {
            Some(sql) => sql,
            None => sql.in_list(if is_in { "IN" } else { "NOT IN" }, values),
        };
        if includes_null { Ok(sql.or(self.is_null(operand, true, alias)?)) } else { Ok(sql) }
    }

    /// The value of a node: null exactly if it is null in C#.
    fn value(&self, node: &ExpressionNode, alias: &str) -> Result<SqlExpression> {
        Ok(match node {
            ExpressionNode::Property(index) => SqlExpression::raw(self.column(*index, alias)),
            // The type tells apart operators such as `-`.
            ExpressionNode::Constant(DbValue::Null, db_type) => {
                SqlExpression::raw("NULL").cast(self.provider.type_name(*db_type))
            }
            ExpressionNode::Constant(value, _) => SqlExpression::parameter(value.clone()),
            ExpressionNode::Unary(UnaryOperator::Negate, operand) => {
                let from = operand.db_type(self.entity_type);
                let to = match from {
                    DbType::SByte | DbType::Byte | DbType::Int16 | DbType::UInt16 => DbType::Int32,
                    other => other,
                };
                self.check_calculation(from)?;
                let value = self.value(operand, alias)?;
                // C# calculates with `int`, so the smallest `short` has an
                // opposite.
                let (from, to) = (self.provider.type_name(from), self.provider.type_name(to));
                if from == to { value.negate() } else { value.cast(to).negate() }
            }
            ExpressionNode::Binary(BinaryOperator::Coalesce, left, right) => {
                SqlExpression::function("COALESCE", [self.value(left, alias)?, self.value(right, alias)?])
            }
            ExpressionNode::Binary(operator, left, right) if !operator.is_comparison() && !operator.is_logical() => {
                let db_type = left.db_type(self.entity_type);
                let (symbol, precedence) = match operator {
                    BinaryOperator::Add if db_type == DbType::String => ("||", Precedence::Concatenation),
                    BinaryOperator::Add => ("+", Precedence::Additive),
                    BinaryOperator::Subtract => ("-", Precedence::Additive),
                    BinaryOperator::Multiply => ("*", Precedence::Multiplicative),
                    BinaryOperator::Divide => ("/", Precedence::Multiplicative),
                    BinaryOperator::Modulo => ("%", Precedence::Multiplicative),
                    _ => return Err(not_supported()),
                };
                self.check_calculation(db_type)?;
                let (left, right) = (self.value(left, alias)?, self.value(right, alias)?);
                match self.provider.translate_binary(*operator, db_type, &left, &right) {
                    Some(sql) => sql,
                    None => left.binary(symbol, right, precedence),
                }
            }
            ExpressionNode::Cast(operand, db_type) => {
                let from = operand.db_type(self.entity_type);
                self.check_calculation(from)?;
                self.check_calculation(*db_type)?;
                let operand = self.value(operand, alias)?;
                match self.provider.translate_cast(&operand, from, *db_type) {
                    Some(sql) => sql,
                    None => operand.cast(self.provider.type_name(*db_type)),
                }
            }
            ExpressionNode::Call(method, arguments) if method.db_type() != DbType::Boolean => {
                self.call(*method, arguments, alias)?
            }
            _ if node.db_type(self.entity_type) == DbType::Boolean => {
                let predicate = self.predicate(node, false, alias)?;
                if self.has_nullable(node) { predicate.suffix("IS TRUE") } else { predicate }
            }
            _ => return Err(not_supported()),
        })
    }

    /// Whether the SQL of a node can be null.
    fn is_nullable(&self, node: &ExpressionNode) -> bool {
        node.is_nullable(self.entity_type)
            || self.provider.is_undefined_null()
                && node.db_type(self.entity_type) != DbType::Boolean
                && self.can_be_undefined(node)
    }

    /// Whether a value has a calculation that can have no result: a division by
    /// zero, or one of floating-point numbers that is `NaN`. Values aren't
    /// `NaN`, but can be infinite.
    fn can_be_undefined(&self, node: &ExpressionNode) -> bool {
        let is_possible = match node {
            ExpressionNode::Binary(operator, left, right) => {
                let is_float = matches!(left.db_type(self.entity_type), DbType::Single | DbType::Double);
                let is_unusual = |node: &ExpressionNode| match node {
                    ExpressionNode::Constant(DbValue::Single(v), _) => *v == 0.0 || !v.is_finite(),
                    ExpressionNode::Constant(DbValue::Double(v), _) => *v == 0.0 || !v.is_finite(),
                    ExpressionNode::Constant(value, _) => value.as_integer() == Some(0),
                    _ => true,
                };
                match operator {
                    BinaryOperator::Divide | BinaryOperator::Modulo => is_unusual(right),
                    BinaryOperator::Add | BinaryOperator::Subtract | BinaryOperator::Multiply => {
                        is_float && is_unusual(left) && is_unusual(right)
                    }
                    _ => false,
                }
            }
            _ => false,
        };
        is_possible || node.operands().any(|operand| self.can_be_undefined(operand))
    }

    /// Whether anything in a condition can be null.
    fn has_nullable(&self, node: &ExpressionNode) -> bool {
        self.is_nullable(node) || node.operands().any(|operand| self.has_nullable(operand))
    }

    fn check_calculation(&self, db_type: DbType) -> Result<()> {
        if self.provider.is_ordered(db_type) { Ok(()) } else { Err(self.not_ordered("calculate with", db_type)) }
    }

    /// The column type that the model gives to a value that comes from a column.
    fn column_type(&self, node: &ExpressionNode) -> Option<&'a str> {
        match node {
            ExpressionNode::Property(index) => self.entity_type.properties()[*index].column_type(),
            ExpressionNode::Binary(BinaryOperator::Coalesce, left, right) => {
                self.column_type(left).or_else(|| self.column_type(right))
            }
            _ => None,
        }
    }

    fn call(&self, method: Method, arguments: &[NodeRef], alias: &str) -> Result<SqlExpression> {
        let arguments: Vec<_> = arguments
            .iter()
            .map(|a| {
                let (db_type, column_type) = (a.db_type(self.entity_type), self.column_type(a));
                Ok(MethodArgument { db_type, column_type, sql: self.value(a, alias)? })
            })
            .collect::<Result<_>>()?;
        if let Some(sql) = self.provider.translate_method(method, &arguments) {
            return Ok(sql);
        }
        let mut values = arguments.into_iter().map(|a| a.sql);
        let mut next = || values.next().ok_or_else(not_supported);
        Ok(match method {
            Method::Length => SqlExpression::function("LENGTH", [next()?]),
            Method::ToLower => SqlExpression::function("LOWER", [next()?]),
            Method::ToUpper => SqlExpression::function("UPPER", [next()?]),
            Method::Trim => SqlExpression::function("TRIM", [next()?]),
            Method::Like => {
                let sql = next()?.binary("LIKE", next()?, Precedence::Comparison);
                match next() {
                    Ok(escape) => sql.escape(escape),
                    Err(_) => sql,
                }
            }
            _ => {
                return Err(Exception::not_supported(format!(
                    "The database provider '{}' can't translate the method '{method:?}' to SQL. Read the entities and \
                     call it in memory.",
                    self.provider.name()
                )));
            }
        })
    }
}
