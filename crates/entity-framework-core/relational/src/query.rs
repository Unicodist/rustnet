//! `RelationalQueryableMethodTranslatingExpressionVisitor` and
//! `QuerySqlGenerator`: turns queries into `SELECT`, `UPDATE` and `DELETE`
//! statements.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rustnet_entity_framework_core::query::{
    Aggregation, BinaryOperator, ExpressionNode, Method, NodeRef, UnaryOperator,
};
use rustnet_entity_framework_core::storage::{
    Aggregate, ExecuteTarget, JoinKind, Ordering, PropertySetter, Query, QueryColumn, QueryOperator, QueryResultKind,
    QuerySource, SqlPart,
};
use rustnet_entity_framework_core::{DbType, DbValue, FormattableSql};
use rustnet_system::{Exception, Result};

use crate::metadata::{RelationalModel, truncate};
use crate::sql::{Part, Precedence, SqlExpression, render};
use crate::storage::{DbCommand, IRelationalProvider, MethodArgument};

/// `SelectExpression`: a `SELECT` statement.
struct Select {
    from: TableReference,
    joins: Vec<Join>,
    predicate: Option<SqlExpression>,
    /// Empty if the rows aren't grouped.
    group_by: Vec<SqlExpression>,
    having: Option<SqlExpression>,
    is_distinct: bool,
    orderings: Vec<SqlOrdering>,
    offset: u64,
    limit: Option<u64>,
    /// What it returns.
    row: Row,
    /// How deep its subqueries are nested.
    depth: usize,
}

/// `TableExpressionBase`: what stands after `FROM` or `JOIN`.
struct TableReference {
    source: Source,
    alias: String,
}

enum Source {
    /// The name, quoted.
    Table(String),
    /// SQL of the application.
    Sql(Vec<Part>),
    Subquery(Box<Subquery>),
}

struct Subquery {
    /// For [`Part::Column`].
    id: usize,
    select: Select,
    /// The columns that the query around it can use. The first are those of the
    /// row.
    columns: Vec<SubqueryColumn>,
}

struct SubqueryColumn {
    sql: SqlExpression,
    name: String,
    /// Whether the name must be written.
    needs_alias: bool,
}

struct Join {
    kind: JoinKind,
    table: TableReference,
    condition: Option<SqlExpression>,
}

/// The columns that expressions refer to by number.
#[derive(Default)]
struct Row {
    infos: Vec<QueryColumn>,
    columns: Vec<Column>,
}

#[derive(Clone)]
struct Column {
    sql: SqlExpression,
    /// The name, if it is just a column of a table or subquery.
    name: Option<String>,
    /// See [`QueryTranslator::can_be_undefined`].
    can_be_undefined: bool,
    /// Whether it isn't just the value of a column of a table.
    is_computed: bool,
    /// The column type that the model gives to the values.
    column_type: Option<String>,
    /// The alias of the table, if it is a column of one that isn't in a
    /// subquery.
    table_alias: Option<String>,
}

impl Column {
    /// For a property that no entity of the query has.
    fn missing() -> Self {
        Self {
            sql: SqlExpression::raw("NULL"),
            name: None,
            can_be_undefined: false,
            is_computed: true,
            column_type: None,
            table_alias: None,
        }
    }

    fn is_missing(&self) -> bool {
        self.sql.is_same(&SqlExpression::raw("NULL"))
    }
}

#[derive(Clone)]
struct SqlOrdering {
    /// An error only matters if the order does.
    sql: Result<SqlExpression>,
    is_descending: bool,
    is_nullable: bool,
}

/// A query that uses a value several times in each of its steps at least
/// doubles with every step. Longer values are an error, before the memory is
/// used up. A subquery for each step wouldn't help, because databases replace
/// it by its expressions.
const MAX_VALUE_PARTS: usize = 1_000_000;

/// How deep subqueries can be nested. Databases have limits too, but writing
/// the statement needs the stack as well.
const MAX_DEPTH: usize = 128;

impl Select {
    fn new(from: TableReference, row: Row) -> Self {
        Self {
            from,
            joins: Vec::new(),
            predicate: None,
            group_by: Vec::new(),
            having: None,
            is_distinct: false,
            orderings: Vec::new(),
            offset: 0,
            limit: None,
            row,
            depth: 0,
        }
    }

    /// Whether rows are left out by number. What comes next then needs a query
    /// around this one.
    fn is_limited(&self) -> bool {
        self.offset > 0 || self.limit.is_some()
    }

    /// Whether the rows are other ones than those of the tables.
    fn is_reduced(&self) -> bool {
        self.is_limited() || self.is_distinct || !self.group_by.is_empty()
    }

    /// Whether it only reads one table, so that it needs no subquery in a join.
    fn is_table(&self) -> bool {
        self.joins.is_empty() && self.predicate.is_none() && !self.is_reduced()
    }
}

/// Collects the columns of subqueries that expressions use.
#[derive(Default)]
struct UsedColumns(HashSet<(usize, usize)>);

impl UsedColumns {
    fn add(&mut self, sql: &SqlExpression) {
        self.0.extend(sql.parts.iter().filter_map(|part| match part {
            Part::Column { subquery, index, .. } => Some((*subquery, *index)),
            _ => None,
        }));
    }
}

pub(crate) struct QueryTranslator<'a> {
    provider: &'a dyn IRelationalProvider,
    model: &'a RelationalModel,
    /// How many tables have an alias that starts with this name.
    aliases: RefCell<HashMap<String, usize>>,
    subqueries: Cell<usize>,
    /// Whether the statement has SQL of the application.
    is_raw: Cell<bool>,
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

fn and(earlier: Option<SqlExpression>, condition: SqlExpression) -> SqlExpression {
    match earlier {
        Some(earlier) => earlier.and(condition),
        None => condition,
    }
}

impl<'a> QueryTranslator<'a> {
    pub(crate) fn new(provider: &'a dyn IRelationalProvider, model: &'a RelationalModel) -> Self {
        Self { provider, model, aliases: RefCell::default(), subqueries: Cell::new(0), is_raw: Cell::new(false) }
    }

    /// The statement for a query without a key.
    pub(crate) fn translate(&self, query: &Query) -> Result<DbCommand> {
        if let (true, QueryResultKind::Rows) = (query.operators.is_empty(), &query.result) {
            if let Some(command) = self.raw_query(&query.source)? {
                return Ok(command);
            }
        }
        let mut select = self.select(query)?;
        let one = SqlExpression::raw("1");
        let count = SqlExpression::raw("COUNT(*)");
        let mut parts = Vec::new();
        let columns: Arc<[DbType]> = match &query.result {
            QueryResultKind::Rows => {
                let columns: Vec<_> = select.row.columns.iter().map(|c| (&c.sql, None)).collect();
                self.append_select(&mut parts, &select, &columns, 0)?;
                select.row.infos.iter().map(|c| c.db_type).collect()
            }
            // Which rows are left out makes no difference to their number, so
            // these need no order.
            QueryResultKind::Any => {
                select.orderings.clear();
                parts.push(text("SELECT EXISTS (\n    "));
                // Whether rows are equal makes no difference either.
                select.is_distinct &= select.is_limited();
                if select.is_distinct {
                    select = self.push_down(select);
                }
                self.append_select(&mut parts, &select, &[(&one, None)], 1)?;
                parts.push(text(")"));
                Arc::new([DbType::Boolean])
            }
            QueryResultKind::Count => {
                select.orderings.clear();
                if select.is_reduced() {
                    select = self.push_down(select);
                }
                self.append_select(&mut parts, &select, &[(&count, None)], 0)?;
                Arc::new([DbType::Int64])
            }
            QueryResultKind::Aggregate { aggregate, selector, db_type } => {
                if select.is_reduced() {
                    select = self.push_down(select);
                }
                select.orderings.clear();
                let source_type = selector.db_type(&select.row.infos);
                let value = self.value(selector, &select.row)?;
                let value = self.aggregate(*aggregate, source_type, value, false)?;
                self.append_select(&mut parts, &select, &[(&value, None)], 0)?;
                Arc::new([*db_type])
            }
            _ => return Err(not_supported()),
        };
        self.command(parts, columns)
    }

    fn command(&self, mut parts: Vec<Part>, columns: Arc<[DbType]>) -> Result<DbCommand> {
        parts.push(text(";"));
        let rendered = render(&parts, self.provider)?;
        Ok(DbCommand {
            masked_text: rendered.masked_text.map(Into::into),
            parameters: rendered.parameters,
            columns,
            is_raw: self.is_raw.get(),
            ..DbCommand::new(rendered.text)
        })
    }

    /// The SQL of the application as it is, or `None` for a table.
    fn raw_query(&self, source: &QuerySource) -> Result<Option<DbCommand>> {
        let (columns, sql): (Vec<(Arc<str>, DbType)>, _) = match source {
            QuerySource::EntitySql(entity_type, sql) => {
                let columns = entity_type.properties().iter().map(|property| {
                    // The context doesn't look at a property without a column, so
                    // it can have any other one.
                    let column = Some(property).filter(|p| entity_type.is_read(p));
                    let column = column.or_else(|| entity_type.discriminator_property()).unwrap_or(property);
                    (self.provider.column_name(entity_type, column).into(), column.db_type())
                });
                (columns.collect(), sql)
            }
            QuerySource::ColumnSql(columns, sql) => (columns.iter().map(|c| (c.name.into(), c.db_type)).collect(), sql),
            _ => return Ok(None),
        };
        let (names, columns): (Vec<_>, Vec<_>) = columns.into_iter().unzip();
        let columns = columns.into();
        Ok(Some(DbCommand { columns, column_names: Some(names.into()), ..raw_command(sql, self.provider)? }))
    }

    /// `VisitDelete`: the statement that deletes the rows of the target that
    /// the query returns.
    pub(crate) fn translate_delete(&self, query: &Query, target: &ExecuteTarget) -> Result<DbCommand> {
        let select = self.select_rows(query)?;
        let table = self.model.table(&target.entity_type);
        let mut parts = vec![text("DELETE FROM ")];
        let is_direct =
            select.joins.is_empty() && !select.is_reduced() && matches!(select.from.source, Source::Table(_));
        if is_direct {
            self.append_table(&mut parts, &select.from, &UsedColumns::default(), 0)?;
            if let Some(predicate) = &select.predicate {
                parts.push(text("\nWHERE "));
                parts.extend_from_slice(&predicate.parts);
            }
        } else {
            let key = target.key.as_ref().ok_or_else(|| keyless(target, "execute_delete_async"))?;
            let alias = self.unique_alias(&table_alias(table.name()));
            let delimited = self.delimit(&alias);
            let columns: Vec<_> = target.entity_type.key_properties().map(|p| &table.columns[p.index()]).collect();
            let columns: Vec<_> = columns.iter().map(|c| format!("{delimited}.{c}")).collect();
            let columns = columns.join(", ");
            // One value doesn't need the parentheses of a row value.
            let columns = if key.len() == 1 { columns } else { format!("({columns})") };
            parts.push(Part::Text(
                format!("{} AS {delimited}\nWHERE {columns} IN (\n    ", table.delimited_name).into(),
            ));
            let keys: Vec<_> = key.iter().map(|column| (&select.row.columns[*column].sql, None)).collect();
            self.append_select(&mut parts, &select, &keys, 1)?;
            parts.push(text("\n)"));
        }
        self.command(parts, Arc::new([]))
    }

    /// `VisitUpdate`: the statement that changes the rows of the target that
    /// the query returns.
    pub(crate) fn translate_update(
        &self,
        query: &Query,
        target: &ExecuteTarget,
        setters: &[PropertySetter],
    ) -> Result<DbCommand> {
        let mut select = self.select_rows(query)?;
        let table = self.model.table(&target.entity_type);
        // The table itself can only be changed where it is one of those in an
        // inner join, because `UPDATE` has no other.
        let is_direct = !select.is_reduced() && select.joins.iter().all(|j| j.kind != JoinKind::Left);
        let alias = select.row.columns[target.column].table_alias.clone().filter(|_| is_direct);
        let (alias, mut conditions) = match alias {
            Some(alias) => (alias, Vec::new()),
            None => {
                let key = target.key.as_ref().ok_or_else(|| keyless(target, "execute_update_async"))?;
                let is_subquery = matches!(select.from.source, Source::Subquery(_))
                    && select.joins.is_empty()
                    && select.predicate.is_none()
                    && !select.is_reduced();
                if !is_subquery {
                    select = self.push_down(select);
                }
                let alias = self.unique_alias(&table_alias(table.name()));
                let delimited = self.delimit(&alias);
                let equal = target.entity_type.key_properties().zip(key).map(|(property, column)| {
                    let own = SqlExpression::raw(format!("{delimited}.{}", table.columns[property.index()]));
                    own.binary("=", select.row.columns[*column].sql.clone(), Precedence::Comparison)
                });
                let equal = equal.collect();
                (alias, equal)
            }
        };
        let values = setters.iter().map(|s| self.assignment(s, target, &select.row)).collect::<Result<Vec<_>>>()?;
        conditions.extend(select.joins.iter_mut().filter_map(|j| j.condition.take()));
        conditions.extend(select.predicate.take());
        let mut used = UsedColumns::default();
        values.iter().chain(&conditions).for_each(|sql| used.add(sql));

        let mut parts =
            vec![Part::Text(format!("UPDATE {} AS {}\nSET ", table.delimited_name, self.delimit(&alias)).into())];
        for (index, (setter, value)) in setters.iter().zip(values).enumerate() {
            let separator = if index > 0 { ",\n    " } else { "" };
            parts.push(Part::Text(format!("{separator}{} = ", table.columns[setter.property]).into()));
            parts.extend(value.parts);
        }
        let others = std::iter::once(&select.from).chain(select.joins.iter().map(|j| &j.table));
        for (index, other) in others.filter(|t| t.alias != alias).enumerate() {
            parts.push(text(if index > 0 { ", " } else { "\nFROM " }));
            self.append_table(&mut parts, other, &used, 0)?;
        }
        if let Some(condition) = conditions.into_iter().reduce(SqlExpression::and) {
            parts.push(text("\nWHERE "));
            parts.extend(condition.parts);
        }
        self.command(parts, Arc::new([]))
    }

    /// The rows of a query, for a statement to which their order and how often
    /// they are there makes no difference.
    fn select_rows(&self, query: &Query) -> Result<Select> {
        let mut select = self.select(query)?;
        if !select.is_limited() {
            select.is_distinct = false;
            select.orderings.clear();
        } else if select.is_distinct {
            // With other columns, other rows would be equal.
            select = self.push_down(select);
            select.orderings.clear();
        }
        Ok(select)
    }

    /// The value that a column is set to.
    fn assignment(&self, setter: &PropertySetter, target: &ExecuteTarget, row: &Row) -> Result<SqlExpression> {
        let node = &setter.value;
        match node {
            // The column tells their type.
            ExpressionNode::Constant(DbValue::Null, _) => return Ok(SqlExpression::raw("NULL")),
            ExpressionNode::Constant(value, _) => return Ok(SqlExpression::parameter(value.clone())),
            _ => {}
        }
        let column_type = target.entity_type.properties()[setter.property].column_type();
        let value = match has_type(node) {
            true => self.value(node, row)?,
            false => self.alternatives(node, row, column_type)?,
        };
        let source_type = match has_type(node) {
            true => self.column_type(node, row),
            false => column_type,
        };
        let converted = self.provider.translate_assignment(&value, node.db_type(&row.infos), source_type, column_type);
        Ok(converted.unwrap_or(value))
    }

    /// The rows of a query, without looking at its result.
    fn select(&self, query: &Query) -> Result<Select> {
        let (from, row) = self.source(&query.source)?;
        let mut select = Select::new(from, row);
        for operator in &query.operators {
            select = self.apply(select, operator)?;
            if select.depth > MAX_DEPTH {
                return Err(Exception::invalid_operation(
                    "The query needs too many nested subqueries. Read a part of the data before the query.",
                ));
            }
        }
        Ok(select)
    }

    fn source(&self, source: &QuerySource) -> Result<(TableReference, Row)> {
        let infos = source.columns();
        let (entity_type, sql) = match source {
            QuerySource::Table(entity_type) => (Some(entity_type), None),
            QuerySource::EntitySql(entity_type, sql) => (Some(entity_type), Some(sql)),
            QuerySource::ColumnSql(_, sql) => (None, Some(sql)),
            _ => return Err(not_supported()),
        };
        let table = entity_type.map(|t| self.model.table(t));
        let alias = self.unique_alias(&table.map_or_else(|| "s".to_owned(), |t| table_alias(t.name())));
        let delimited_alias = self.delimit(&alias);
        let columns = infos.iter().enumerate().map(|(index, info)| {
            let property = info.property();
            if let (Some(entity_type), Some(property)) = (entity_type, property) {
                if !entity_type.is_read(property) {
                    return Ok(Column::missing());
                }
            }
            let (name, delimited_name) = match (source, entity_type, table, property) {
                (_, Some(entity_type), Some(table), Some(property)) => {
                    (self.provider.column_name(entity_type, property), table.columns[index].clone())
                }
                (QuerySource::ColumnSql(columns, _), ..) => (columns[index].name, self.delimit(columns[index].name)),
                _ => return Err(not_supported()),
            };
            Ok(Column {
                sql: SqlExpression::raw(format!("{delimited_alias}.{delimited_name}")),
                name: Some(name.to_owned()),
                can_be_undefined: false,
                is_computed: sql.is_some(),
                column_type: property.and_then(|p| p.column_type()).map(str::to_owned),
                table_alias: sql.is_none().then(|| alias.clone()),
            })
        });
        let columns = columns.collect::<Result<_>>()?;
        let source = match (sql, table) {
            (Some(sql), _) => {
                self.is_raw.set(true);
                Source::Sql(composable_sql(sql)?)
            }
            (None, Some(table)) => Source::Table(table.delimited_name.clone()),
            _ => return Err(not_supported()),
        };
        Ok((TableReference { source, alias }, Row { infos, columns }))
    }

    fn apply(&self, mut select: Select, operator: &QueryOperator) -> Result<Select> {
        let needs_subquery = match operator {
            // A condition on the columns can as well be checked before equal
            // rows are left out.
            QueryOperator::Where(_) => select.is_limited(),
            QueryOperator::OrderBy(_) | QueryOperator::ThenBy(_) | QueryOperator::Reverse => {
                select.is_limited() || select.is_distinct
            }
            QueryOperator::Limit { .. } | QueryOperator::Distinct => select.is_limited(),
            QueryOperator::Select(_) => select.is_distinct,
            _ => select.is_reduced(),
        };
        if needs_subquery {
            select = self.push_down(select);
        }
        match operator {
            QueryOperator::Where(predicate) => {
                let predicate = self.predicate(predicate, false, &select.row)?;
                let earlier = if select.group_by.is_empty() { &mut select.predicate } else { &mut select.having };
                *earlier = Some(and(earlier.take(), predicate));
            }
            QueryOperator::OrderBy(orderings) => {
                select.orderings = orderings.iter().map(|o| self.ordering(o, &select.row)).collect();
            }
            QueryOperator::ThenBy(orderings) => {
                select.orderings.extend(orderings.iter().map(|o| self.ordering(o, &select.row)));
            }
            QueryOperator::Reverse => select.orderings.iter_mut().for_each(|o| o.is_descending = !o.is_descending),
            QueryOperator::Limit { offset, limit } => (select.offset, select.limit) = (*offset, *limit),
            QueryOperator::Select(nodes) => {
                let columns = nodes.iter().map(|n| self.computed_column(n, &select.row)).collect::<Result<_>>()?;
                select.row = Row { infos: self.infos(operator, &select.row)?, columns };
            }
            QueryOperator::Distinct => {
                select.is_distinct = true;
                select.orderings.clear();
            }
            QueryOperator::GroupBy { keys, aggregations } => {
                let keys = keys.iter().map(|k| self.computed_column(k, &select.row));
                let mut columns = keys.collect::<Result<Vec<_>>>()?;
                // Databases don't accept a constant here.
                select.group_by = columns.iter().filter(|c| !c.is_missing()).map(|c| c.sql.clone()).collect();
                for aggregation in aggregations {
                    columns.push(self.aggregation(aggregation, &select.row)?);
                }
                select.row = Row { infos: self.infos(operator, &select.row)?, columns };
                select.orderings.clear();
            }
            QueryOperator::Join { kind, inner, keys } => {
                let infos = self.infos(operator, &select.row)?;
                let mut inner = self.select(inner)?;
                if !inner.is_limited() {
                    inner.orderings.clear();
                }
                // Something computed isn't null where a row is missing.
                let is_direct =
                    *kind != JoinKind::Left || inner.row.columns.iter().all(|c| c.name.is_some() || c.is_missing());
                if !inner.is_table() || !is_direct {
                    inner = self.push_down(inner);
                }
                let mut condition = None;
                for (outer, key) in keys {
                    let equal = self.comparand(outer, &select.row)?.binary(
                        "=",
                        self.comparand(key, &inner.row)?,
                        Precedence::Comparison,
                    );
                    condition = Some(and(condition, equal));
                }
                let mut columns = std::mem::take(&mut select.row.columns);
                columns.append(&mut inner.row.columns);
                select.row = Row { infos, columns };
                select.depth = select.depth.max(inner.depth);
                select.joins.push(Join { kind: *kind, table: inner.from, condition });
            }
            _ => return Err(not_supported()),
        }
        Ok(select)
    }

    fn infos(&self, operator: &QueryOperator, row: &Row) -> Result<Vec<QueryColumn>> {
        operator.columns(&row.infos).ok_or_else(not_supported)
    }

    /// `PushdownIntoSubquery()`: a query around this one, with the same rows.
    /// The order stays, because the rows of a subquery have none.
    fn push_down(&self, mut select: Select) -> Select {
        let id = self.subqueries.replace(self.subqueries.get() + 1);
        let depth = select.depth + 1;
        let base: String = select.from.alias.trim_end_matches(|c: char| c.is_ascii_digit()).to_owned();
        let alias = self.unique_alias(&base);
        let delimited_alias = self.delimit(&alias);
        let mut names = HashSet::new();
        let mut columns: Vec<SubqueryColumn> = Vec::with_capacity(select.row.columns.len());
        let mut add = |sql: &SqlExpression, name: Option<&str>| {
            let unique = unique_name(name.unwrap_or("c"), self.provider.max_identifier_length(), &mut names);
            let column = Column {
                sql: SqlExpression::column(id, columns.len(), format!("{delimited_alias}.{}", self.delimit(&unique))),
                name: Some(unique.clone()),
                can_be_undefined: false,
                is_computed: true,
                column_type: None,
                table_alias: None,
            };
            columns.push(SubqueryColumn { sql: sql.clone(), needs_alias: name != Some(&unique), name: unique });
            column
        };
        let outer = select.row.columns.iter().map(|column| Column {
            can_be_undefined: column.can_be_undefined,
            is_computed: column.is_computed,
            column_type: column.column_type.clone(),
            ..add(&column.sql, column.name.as_deref())
        });
        let outer: Vec<Column> = outer.collect();
        // The query around it can only sort by a column.
        let orderings = select.orderings.iter().map(|ordering| {
            let sql = ordering.sql.clone().map(|sql| {
                let position = select.row.columns.iter().position(|c| c.sql.is_same(&sql));
                position.map_or_else(|| add(&sql, None).sql, |p| outer[p].sql.clone())
            });
            SqlOrdering { sql, ..ordering.clone() }
        });
        let orderings = orderings.collect();
        if !select.is_limited() {
            select.orderings.clear();
        }
        let row = Row { infos: std::mem::take(&mut select.row.infos), columns: outer };
        let source = Source::Subquery(Box::new(Subquery { id, select, columns }));
        Select { orderings, depth, ..Select::new(TableReference { source, alias }, row) }
    }

    /// `GenerateUniqueAlias(name)`: `b`, `b0`, `b1`
    fn unique_alias(&self, name: &str) -> String {
        let mut aliases = self.aliases.borrow_mut();
        let count = aliases.entry(name.to_owned()).or_default();
        *count += 1;
        if *count == 1 { name.to_owned() } else { format!("{name}{}", *count - 2) }
    }

    fn delimit(&self, name: &str) -> String {
        self.provider.sql_generation_helper().delimit_identifier(name)
    }

    /// The value of a node, as a column.
    fn computed_column(&self, node: &ExpressionNode, row: &Row) -> Result<Column> {
        if let ExpressionNode::Property(index) = node {
            return Ok(row.columns[*index].clone());
        }
        let sql = self.typed_value(node, row)?;
        if sql.parts.len() > MAX_VALUE_PARTS {
            return Err(Exception::invalid_operation(
                "The query is too complex: a value that `select` returns is used too many times by what follows. Read \
                 the values and calculate the rest in memory.",
            ));
        }
        Ok(Column {
            sql,
            name: None,
            can_be_undefined: self.is_undefined_null(node, row),
            is_computed: true,
            column_type: self.column_type(node, row).map(str::to_owned),
            table_alias: None,
        })
    }

    /// The value of a node where nothing else tells its type.
    fn typed_value(&self, node: &ExpressionNode, row: &Row) -> Result<SqlExpression> {
        let value = self.value(node, row)?;
        Ok(if value.as_parameter().is_some() {
            value.cast(self.provider.type_name(node.db_type(&row.infos)))
        } else {
            value
        })
    }

    /// A value to compare with another one.
    fn comparand(&self, node: &ExpressionNode, row: &Row) -> Result<SqlExpression> {
        let value = self.value(node, row)?;
        let is_computed = match node {
            ExpressionNode::Property(index) => row.columns[*index].is_computed,
            _ => true,
        };
        let comparand = match self.column_type(node, row) {
            Some(column_type) if is_computed => {
                self.provider.translate_comparand(&value, node.db_type(&row.infos), column_type)
            }
            _ => None,
        };
        Ok(comparand.unwrap_or(value))
    }

    /// A conditional or `??`, of which SQL returns one of two values. A
    /// constant gets its type from the other value, which can be a column with
    /// a type of its own. `column_type` is that of the value around this one.
    fn alternatives(&self, node: &ExpressionNode, row: &Row, column_type: Option<&str>) -> Result<SqlExpression> {
        let (left, right) = match node {
            ExpressionNode::Conditional(_, left, right)
            | ExpressionNode::Binary(BinaryOperator::Coalesce, left, right) => (&**left, &**right),
            _ => return self.value(node, row),
        };
        let own_type = self.column_type(node, row);
        let column_type = own_type.or(column_type);
        let value = |node: &ExpressionNode, other: &ExpressionNode| -> Result<SqlExpression> {
            let ExpressionNode::Constant(value, db_type) = node else {
                let sql = self.alternatives(node, row, column_type)?;
                return Ok(match self.column_type(node, row) {
                    // The other value has another type.
                    Some(column_type) if own_type.is_none() => {
                        let db_type = node.db_type(&row.infos);
                        self.provider.translate_store_type(&sql, db_type, column_type).unwrap_or(sql)
                    }
                    _ => sql,
                });
            };
            let sql = match value {
                DbValue::Null => SqlExpression::raw("NULL"),
                value => SqlExpression::parameter(value.clone()),
            };
            if has_type(other) {
                return Ok(sql);
            }
            let type_name = column_type.and_then(|c| self.provider.constant_type_name(*db_type, c));
            Ok(sql.cast(type_name.as_deref().unwrap_or_else(|| self.provider.type_name(*db_type))))
        };
        let (if_true, if_false) = (value(left, right)?, value(right, left)?);
        Ok(match node {
            ExpressionNode::Conditional(test, ..) => {
                SqlExpression::when(self.predicate(test, false, row)?, if_true, Some(if_false))
            }
            _ => SqlExpression::function("COALESCE", [if_true, if_false]),
        })
    }

    fn ordering(&self, ordering: &Ordering, row: &Row) -> SqlOrdering {
        let db_type = ordering.key.db_type(&row.infos);
        let sql = if self.provider.is_ordered(db_type) {
            self.value(&ordering.key, row)
        } else {
            Err(self.not_ordered("sort by", db_type))
        };
        SqlOrdering { sql, is_descending: ordering.is_descending, is_nullable: ordering.key.is_nullable(&row.infos) }
    }

    /// Writes a statement that returns `columns`, each with a name if it needs
    /// one.
    fn append_select(
        &self,
        parts: &mut Vec<Part>,
        select: &Select,
        columns: &[(&SqlExpression, Option<&str>)],
        depth: usize,
    ) -> Result<()> {
        let new_line = format!("\n{}", "    ".repeat(depth));
        let mut used = UsedColumns::default();
        parts.push(text(if select.is_distinct { "SELECT DISTINCT " } else { "SELECT " }));
        for (position, (sql, name)) in columns.iter().enumerate() {
            if position > 0 {
                parts.push(text(", "));
            }
            used.add(sql);
            parts.extend_from_slice(&sql.parts);
            if let Some(name) = name {
                parts.push(Part::Text(format!(" AS {}", self.delimit(name)).into()));
            }
        }

        // What follows the tables is first, because it says which columns of
        // the subqueries are used.
        let mut rest = Vec::new();
        let mut append = |keyword: &str, sql: &SqlExpression| {
            used.add(sql);
            rest.push(Part::Text(format!("{new_line}{keyword} ").into()));
            rest.extend_from_slice(&sql.parts);
        };
        if let Some(predicate) = &select.predicate {
            append("WHERE", predicate);
        }
        if !select.group_by.is_empty() {
            append("GROUP BY", &SqlExpression::list(&select.group_by));
        }
        if let Some(having) = &select.having {
            append("HAVING", having);
        }
        if !select.orderings.is_empty() {
            let orderings = select.orderings.iter().map(|ordering| {
                let mut sql = ordering.sql.clone()?;
                if ordering.is_descending {
                    sql.parts.push(text(" DESC"));
                }
                if ordering.is_nullable {
                    if let Some(nulls) = self.provider.null_ordering(ordering.is_descending) {
                        sql.parts.push(Part::Text(format!(" {nulls}").into()));
                    }
                }
                Ok(sql)
            });
            append("ORDER BY", &SqlExpression::list(&orderings.collect::<Result<Vec<_>>>()?));
        }
        if select.is_limited() {
            let integer = |n: u64| SqlExpression::parameter(DbValue::Int64(i64::try_from(n).unwrap_or(i64::MAX)));
            let limit = select.limit.map(integer).or_else(|| {
                // A database that needs a limit before the offset.
                self.provider.no_limit().map(SqlExpression::raw)
            });
            let mut separator = &*new_line;
            for (keyword, value) in
                [("LIMIT ", limit), ("OFFSET ", (select.offset > 0).then(|| integer(select.offset)))]
            {
                if let Some(value) = value {
                    rest.push(Part::Text(format!("{separator}{keyword}").into()));
                    rest.extend(value.parts);
                    separator = " ";
                }
            }
        }
        select.joins.iter().filter_map(|j| j.condition.as_ref()).for_each(|c| used.add(c));

        parts.push(Part::Text(format!("{new_line}FROM ").into()));
        self.append_table(parts, &select.from, &used, depth)?;
        for join in &select.joins {
            let keyword = match join.kind {
                JoinKind::Inner => "INNER JOIN",
                JoinKind::Left => "LEFT JOIN",
                JoinKind::Cross => "CROSS JOIN",
                _ => return Err(not_supported()),
            };
            parts.push(Part::Text(format!("{new_line}{keyword} ").into()));
            self.append_table(parts, &join.table, &used, depth)?;
            if let Some(condition) = &join.condition {
                parts.push(text(" ON "));
                parts.extend_from_slice(&condition.parts);
            }
        }
        parts.append(&mut rest);
        Ok(())
    }

    fn append_table(
        &self,
        parts: &mut Vec<Part>,
        table: &TableReference,
        used: &UsedColumns,
        depth: usize,
    ) -> Result<()> {
        let alias = self.delimit(&table.alias);
        match &table.source {
            Source::Table(name) => parts.push(Part::Text(format!("{name} AS {alias}").into())),
            Source::Sql(sql) => {
                let new_line = format!("\n{}", "    ".repeat(depth));
                parts.push(Part::Text(format!("({new_line}    ").into()));
                parts.extend_from_slice(sql);
                parts.push(Part::Text(format!("{new_line}) AS {alias}").into()));
            }
            Source::Subquery(subquery) => {
                let new_line = format!("\n{}", "    ".repeat(depth));
                parts.push(Part::Text(format!("({new_line}    ").into()));
                // All columns say whether two rows are equal.
                let is_used = |index: usize| subquery.select.is_distinct || used.0.contains(&(subquery.id, index));
                let columns = subquery.columns.iter().enumerate().filter(|(index, _)| is_used(*index));
                let mut columns: Vec<_> =
                    columns.map(|(_, c)| (&c.sql, c.needs_alias.then_some(c.name.as_str()))).collect();
                let one = SqlExpression::raw("1");
                if columns.is_empty() {
                    columns.push((&one, None));
                }
                self.append_select(parts, &subquery.select, &columns, depth + 1)?;
                parts.push(Part::Text(format!("{new_line}) AS {alias}").into()));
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

    /// An aggregate of values of type `db_type`.
    fn aggregate(
        &self,
        aggregate: Aggregate,
        db_type: DbType,
        value: SqlExpression,
        is_distinct: bool,
    ) -> Result<SqlExpression> {
        if !self.provider.is_ordered(db_type) {
            return Err(self.not_ordered("aggregate", db_type));
        }
        if let Some(sql) = self.provider.translate_aggregate(aggregate, db_type, &value) {
            return Ok(sql);
        }
        let value = match aggregate {
            Aggregate::Average if db_type.is_integer() => value.cast(self.provider.type_name(DbType::Double)),
            _ => value,
        };
        let value = if is_distinct { value.distinct() } else { value };
        Ok(match aggregate {
            Aggregate::Min => SqlExpression::function("MIN", [value]),
            Aggregate::Max => SqlExpression::function("MAX", [value]),
            Aggregate::Sum => {
                let sum = SqlExpression::function("SUM", [value]);
                SqlExpression::function("COALESCE", [sum, SqlExpression::raw("0")])
            }
            Aggregate::Average => SqlExpression::function("AVG", [value]),
            _ => return Err(not_supported()),
        })
    }

    /// An aggregate of the rows of a group.
    fn aggregation(&self, aggregation: &Aggregation, row: &Row) -> Result<Column> {
        let function = aggregation.aggregate;
        let filter = aggregation.filter.as_ref().map(|f| self.predicate(f, false, row)).transpose()?;
        let filtered = |value: SqlExpression| match &filter {
            Some(filter) => SqlExpression::when(filter.clone(), value, None),
            None => value,
        };
        let one = || SqlExpression::raw("1");
        let mut can_be_undefined = false;
        let sql = match &aggregation.selector {
            None if filter.is_some() => SqlExpression::function("COUNT", [filtered(one())]),
            None => SqlExpression::raw("COUNT(*)"),
            Some(selector) if function == Aggregate::Count => {
                let value = self.typed_value(selector, row)?;
                let count = SqlExpression::function("COUNT", [filtered(value.clone()).distinct()]);
                if self.is_nullable(selector, row) {
                    // `COUNT` ignores null, but in C#, it is a value.
                    let is_null = value.suffix("IS NULL");
                    let is_null = match &filter {
                        Some(filter) => filter.clone().and(is_null),
                        None => is_null,
                    };
                    let has_null = SqlExpression::when(is_null, one(), Some(SqlExpression::raw("0")));
                    count.binary("+", SqlExpression::function("MAX", [has_null]), Precedence::Additive)
                } else {
                    count
                }
            }
            Some(selector) => {
                let source_type = selector.db_type(&row.infos);
                let value = filtered(self.typed_value(selector, row)?);
                can_be_undefined = function != Aggregate::Sum && self.is_undefined_null(selector, row);
                // Makes no difference to the largest value.
                let is_distinct = aggregation.is_distinct && matches!(function, Aggregate::Sum | Aggregate::Average);
                self.aggregate(function, source_type, value, is_distinct)?
            }
        };
        let source_type = aggregation.selector_type(&row.infos);
        let sql = self.provider.cast_aggregate(sql, function, source_type, aggregation.db_type);
        let column_type = match (&aggregation.selector, function) {
            (Some(selector), Aggregate::Min | Aggregate::Max) => self.column_type(selector, row).map(str::to_owned),
            _ => None,
        };
        Ok(Column { sql, name: None, can_be_undefined, is_computed: true, column_type, table_alias: None })
    }

    /// The condition `node`, or its opposite. In C#, a condition is true or
    /// false, but in SQL, it is null when it compares with null. `WHERE`, `AND`
    /// and `OR` treat that like false, but `NOT` doesn't. So there is no `NOT`
    /// around such a condition: the opposite of `a > b` is
    /// `a <= b OR a IS NULL OR b IS NULL`.
    fn predicate(&self, node: &ExpressionNode, is_negated: bool, row: &Row) -> Result<SqlExpression> {
        let negate = |sql: SqlExpression| if is_negated { sql.not() } else { sql };
        Ok(match node {
            ExpressionNode::Unary(UnaryOperator::Not, operand) => self.predicate(operand, !is_negated, row)?,
            ExpressionNode::Unary(UnaryOperator::IsNull, operand) => self.is_null(operand, !is_negated, row)?,
            ExpressionNode::Binary(operator, left, right) if operator.is_logical() => {
                let is_and = (*operator == BinaryOperator::AndAlso) != is_negated;
                let left = self.predicate(left, is_negated, row)?;
                let right = self.predicate(right, is_negated, row)?;
                if is_and { left.and(right) } else { left.or(right) }
            }
            ExpressionNode::Binary(operator @ (BinaryOperator::Equal | BinaryOperator::NotEqual), left, right) => {
                let is_equal = (*operator == BinaryOperator::Equal) != is_negated;
                self.equality(left, right, is_equal, row)?
            }
            ExpressionNode::Binary(operator, left, right) if operator.is_relational() => {
                self.comparison(*operator, left, right, is_negated, row)?
            }
            ExpressionNode::In(operand, values) => self.is_in(operand, values, !is_negated, row)?,
            ExpressionNode::Call(method, arguments) => {
                let sql = negate(self.call(*method, arguments, row)?);
                if is_negated { self.or_any_null(sql, arguments.iter().map(|a| &**a), row)? } else { sql }
            }
            _ => negate(self.value(node, row)?),
        })
    }

    /// `sql OR a IS NULL OR b IS NULL`, for the nodes that can be null.
    fn or_any_null<'n>(
        &self,
        sql: SqlExpression,
        nodes: impl Iterator<Item = &'n ExpressionNode>,
        row: &Row,
    ) -> Result<SqlExpression> {
        let mut result = sql;
        for node in nodes.filter(|n| self.is_nullable(n, row)) {
            result = result.or(self.is_null(node, true, row)?);
        }
        Ok(result)
    }

    fn is_null(&self, node: &ExpressionNode, is_null: bool, row: &Row) -> Result<SqlExpression> {
        if let ExpressionNode::Constant(value, _) = node {
            return Ok(always(value.is_null() == is_null));
        }
        Ok(self.value(node, row)?.suffix(if is_null { "IS NULL" } else { "IS NOT NULL" }))
    }

    fn equality(
        &self,
        left: &ExpressionNode,
        right: &ExpressionNode,
        is_equal: bool,
        row: &Row,
    ) -> Result<SqlExpression> {
        for (a, b) in [(left, right), (right, left)] {
            if matches!(a, ExpressionNode::Constant(DbValue::Null, _)) {
                return self.is_null(b, is_equal, row);
            }
        }
        // Not twice, so that a value stays one parameter.
        let (a, b) = (self.comparand(left, row)?, self.comparand(right, row)?);
        let is_null = |sql: &SqlExpression| sql.clone().suffix("IS NULL");
        let is_not_null = |sql: &SqlExpression| sql.clone().suffix("IS NOT NULL");
        let compared = a.clone().binary(if is_equal { "=" } else { "<>" }, b.clone(), Precedence::Comparison);
        // The null of a calculation without a result doesn't equal another one.
        let can_both_be_null = left.is_nullable(&row.infos) && right.is_nullable(&row.infos);
        Ok(match (self.is_nullable(left, row), self.is_nullable(right, row), is_equal) {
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
        row: &Row,
    ) -> Result<SqlExpression> {
        let db_type = left.db_type(&row.infos);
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
        let mut sql = self.comparand(left, row)?.binary(symbol, self.comparand(right, row)?, Precedence::Comparison);
        if is_negated {
            if !is_flipped {
                sql = sql.not();
            }
            sql = self.or_any_null(sql, [left, right].into_iter(), row)?;
        }
        Ok(sql)
    }

    fn is_in(
        &self,
        operand: &ExpressionNode,
        values: &Arc<[DbValue]>,
        is_in: bool,
        row: &Row,
    ) -> Result<SqlExpression> {
        let is_nullable = self.is_nullable(operand, row);
        let has_null = values.iter().any(DbValue::is_null);
        let values = match has_null {
            true => values.iter().filter(|v| !v.is_null()).cloned().collect(),
            false => values.clone(),
        };
        // Whether the condition is true for null.
        let includes_null = is_nullable && has_null == is_in;
        if values.is_empty() {
            return match (is_nullable && has_null, is_in) {
                (true, _) => self.is_null(operand, is_in, row),
                (false, _) => Ok(always(!is_in)),
            };
        }
        let sql = self.comparand(operand, row)?;
        let db_type = operand.db_type(&row.infos);
        let sql = match self.provider.translate_in(&sql, db_type, &values, is_in) {
            Some(sql) => sql,
            None => sql.in_list(if is_in { "IN" } else { "NOT IN" }, values),
        };
        if includes_null { Ok(sql.or(self.is_null(operand, true, row)?)) } else { Ok(sql) }
    }

    /// The value of a node: null exactly if it is null in C#.
    fn value(&self, node: &ExpressionNode, row: &Row) -> Result<SqlExpression> {
        Ok(match node {
            ExpressionNode::Property(index) => row.columns[*index].sql.clone(),
            // The type tells apart operators such as `-`.
            ExpressionNode::Constant(DbValue::Null, db_type) => {
                SqlExpression::raw("NULL").cast(self.provider.type_name(*db_type))
            }
            ExpressionNode::Constant(value, _) => SqlExpression::parameter(value.clone()),
            ExpressionNode::Unary(UnaryOperator::Negate, operand) => {
                let from = operand.db_type(&row.infos);
                let to = match from {
                    DbType::SByte | DbType::Byte | DbType::Int16 | DbType::UInt16 => DbType::Int32,
                    other => other,
                };
                self.check_calculation(from)?;
                let value = self.value(operand, row)?;
                // C# calculates with `int`, so the smallest `short` has an
                // opposite.
                let (from, to) = (self.provider.type_name(from), self.provider.type_name(to));
                if from == to { value.negate() } else { value.cast(to).negate() }
            }
            ExpressionNode::Conditional(..) | ExpressionNode::Binary(BinaryOperator::Coalesce, ..) => {
                self.alternatives(node, row, None)?
            }
            ExpressionNode::Binary(operator, left, right) if !operator.is_comparison() && !operator.is_logical() => {
                let db_type = left.db_type(&row.infos);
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
                let (left, right) = (self.value(left, row)?, self.value(right, row)?);
                match self.provider.translate_binary(*operator, db_type, &left, &right) {
                    Some(sql) => sql,
                    None => left.binary(symbol, right, precedence),
                }
            }
            ExpressionNode::Cast(operand, db_type) => {
                let from = operand.db_type(&row.infos);
                self.check_calculation(from)?;
                self.check_calculation(*db_type)?;
                let operand = self.value(operand, row)?;
                match self.provider.translate_cast(&operand, from, *db_type) {
                    Some(sql) => sql,
                    None => operand.cast(self.provider.type_name(*db_type)),
                }
            }
            ExpressionNode::Call(method, arguments) if !method.is_condition() => self.call(*method, arguments, row)?,
            _ if node.db_type(&row.infos) == DbType::Boolean => {
                let predicate = self.predicate(node, false, row)?;
                if self.has_nullable(node, row) { predicate.suffix("IS TRUE") } else { predicate }
            }
            _ => return Err(not_supported()),
        })
    }

    /// Whether the SQL of a node can be null.
    fn is_nullable(&self, node: &ExpressionNode, row: &Row) -> bool {
        node.is_nullable(&row.infos) || self.is_undefined_null(node, row)
    }

    /// Whether a value is null in SQL although it isn't in C#.
    fn is_undefined_null(&self, node: &ExpressionNode, row: &Row) -> bool {
        self.provider.is_undefined_null()
            && node.db_type(&row.infos) != DbType::Boolean
            && self.can_be_undefined(node, row)
    }

    /// Whether a value has a calculation that can have no result: a division by
    /// zero, or one of floating-point numbers that is `NaN`. Values aren't
    /// `NaN`, but can be infinite.
    fn can_be_undefined(&self, node: &ExpressionNode, row: &Row) -> bool {
        let is_possible = match node {
            ExpressionNode::Property(index) => row.columns[*index].can_be_undefined,
            ExpressionNode::Binary(operator, left, right) => {
                let is_float = matches!(left.db_type(&row.infos), DbType::Single | DbType::Double);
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
        is_possible || node.operands().any(|operand| self.can_be_undefined(operand, row))
    }

    /// Whether the SQL of a condition can be null, because something in it can.
    fn has_nullable(&self, node: &ExpressionNode, row: &Row) -> bool {
        // `IS NULL` itself never is.
        match node {
            ExpressionNode::Unary(UnaryOperator::IsNull, _) => return false,
            ExpressionNode::Binary(BinaryOperator::Equal | BinaryOperator::NotEqual, left, right)
                if [left, right].iter().any(|n| matches!(***n, ExpressionNode::Constant(DbValue::Null, _))) =>
            {
                return false;
            }
            _ => {}
        }
        self.is_nullable(node, row) || node.operands().any(|operand| self.has_nullable(operand, row))
    }

    fn check_calculation(&self, db_type: DbType) -> Result<()> {
        if self.provider.is_ordered(db_type) { Ok(()) } else { Err(self.not_ordered("calculate with", db_type)) }
    }

    /// The column type that the model gives to a value that comes from a column.
    /// `None` is the type that the provider uses.
    fn column_type<'r>(&self, node: &ExpressionNode, row: &'r Row) -> Option<&'r str> {
        match node {
            ExpressionNode::Property(index) => row.columns[*index].column_type.as_deref(),
            ExpressionNode::Binary(BinaryOperator::Coalesce, left, right)
            | ExpressionNode::Conditional(_, left, right) => {
                let (a, b) = (self.column_type(left, row), self.column_type(right, row));
                match (has_type(left), has_type(right)) {
                    (true, false) => a,
                    (false, true) => b,
                    // See `alternatives` for types that differ.
                    _ => a.filter(|a| b.is_some_and(|b| a.eq_ignore_ascii_case(b))),
                }
            }
            _ => None,
        }
    }

    fn call(&self, method: Method, arguments: &[NodeRef], row: &Row) -> Result<SqlExpression> {
        let arguments: Vec<_> = arguments
            .iter()
            .map(|a| {
                let (db_type, column_type) = (a.db_type(&row.infos), self.column_type(a, row));
                Ok(MethodArgument { db_type, column_type, sql: self.value(a, row)? })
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
            Method::TrimStart => SqlExpression::function("LTRIM", [next()?]),
            Method::TrimEnd => SqlExpression::function("RTRIM", [next()?]),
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

/// The alias of a table, without a number.
fn table_alias(name: &str) -> String {
    let first = name.chars().next().filter(|c| c.is_alphabetic());
    first.map_or_else(|| "t".to_owned(), |c| c.to_lowercase().to_string())
}

fn keyless(target: &ExecuteTarget, operation: &str) -> Exception {
    // RelationalStrings.ExecuteOperationOnKeylessEntityTypeWithUnsupportedOperator
    Exception::invalid_operation(format!(
        "The operation '{operation}' cannot be performed on keyless entity type '{}', since it contains an operator \
         not natively supported by the database provider.",
        target.entity_type.name()
    ))
}

/// `RawSqlCommandBuilder.Build`: a statement of the application, without the
/// columns that it returns.
pub(crate) fn raw_command(sql: &FormattableSql, provider: &dyn IRelationalProvider) -> Result<DbCommand> {
    let rendered = render(&raw_parts(sql)?, provider)?;
    Ok(DbCommand { parameters: rendered.parameters, is_raw: true, ..DbCommand::new(rendered.text) })
}

fn raw_parts(sql: &FormattableSql) -> Result<Vec<Part>> {
    // An argument that is there twice is one parameter.
    let arguments: Vec<_> = sql.arguments().iter().map(|value| Arc::new(value.clone())).collect();
    let parts = sql.parts()?.into_iter().map(|part| match part {
        SqlPart::Text(text) => Part::Text(text.into_owned().into()),
        SqlPart::Argument(index) => Part::Parameter(arguments[index].clone()),
    });
    Ok(parts.collect())
}

/// `CheckComposableSql`: SQL of the application for a subquery.
fn composable_sql(sql: &FormattableSql) -> Result<Vec<Part>> {
    let mut parts = raw_parts(sql)?;
    let start = match parts.first() {
        Some(Part::Text(text)) => skip_comments(text),
        _ => "",
    };
    let is_select = ["SELECT", "WITH"].iter().any(|keyword| {
        let rest = start
            .get(keyword.len()..)
            .filter(|_| start.as_bytes()[..keyword.len()].eq_ignore_ascii_case(keyword.as_bytes()));
        rest.is_some_and(|r| r.starts_with(char::is_whitespace) || r.starts_with("--") || r.starts_with("/*"))
    });
    if !is_select {
        // RelationalStrings.FromSqlNonComposable
        return Err(Exception::invalid_operation(
            "'from_sql' or 'sql_query' was called with non-composable SQL and with a query composing over it. Read the \
             rows first, and do the rest in memory.",
        ));
    }
    // A subquery can't end with one.
    if let Some(Part::Text(text)) = parts.last_mut() {
        let length = text.trim_end_matches(|c: char| c == ';' || c.is_whitespace()).len();
        text.to_mut().truncate(length);
    }
    Ok(parts)
}

/// The rest of a statement after white space and comments.
fn skip_comments(sql: &str) -> &str {
    let mut rest = sql.trim_start();
    loop {
        let end = if rest.starts_with("--") {
            rest.find('\n').map(|i| i + 1)
        } else if rest.starts_with("/*") {
            rest.find("*/").map(|i| i + 2)
        } else {
            return rest;
        };
        rest = end.map_or("", |end| rest[end..].trim_start());
    }
}

/// Whether SQL knows the type of a value, which it doesn't for constants.
fn has_type(node: &ExpressionNode) -> bool {
    match node {
        ExpressionNode::Constant(..) => false,
        ExpressionNode::Conditional(_, left, right) | ExpressionNode::Binary(BinaryOperator::Coalesce, left, right) => {
            has_type(left) || has_type(right)
        }
        _ => true,
    }
}

/// Databases can treat names that only differ in case as the same.
fn unique_name(name: &str, max_length: Option<usize>, names: &mut HashSet<String>) -> String {
    let mut unique = name.to_owned();
    let mut number = 0;
    while !names.insert(unique.to_lowercase()) {
        unique = truncate(name, max_length, Some(number));
        number += 1;
    }
    unique
}
