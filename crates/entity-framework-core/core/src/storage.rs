//! What a database provider implements, and what it is given.

use std::any::Any;
use std::borrow::Cow;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use hashbrown::HashMap;
use rustnet_system::{Exception, Guid, Result};
use rustnet_threading::CancellationToken;

use crate::change_tracking::EntityState;
use crate::metadata::{EntityType, Model, Property};
use crate::options::CoreOptions;
use crate::property_set::PropertySet;
use crate::query::{Aggregation, BinaryOperator, ExpressionNode, NodeRef};
use crate::raw_sql::FormattableSql;
use crate::value::{DbType, DbValue, PropertyValue};

pub use crate::context::OperationGuard;
pub use crate::errors::{db_update_concurrency_exception, db_update_exception, format_properties, format_values};
pub use crate::raw_sql::SqlPart;

/// The future that the methods of [`IDatabase`] return.
pub type DatabaseFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T>> + Send + 'a>>;

/// `IDatabaseProvider`: a kind of database, set with a method such as
/// `options.use_in_memory_database(...)`. Contexts with the same options
/// share it.
pub trait IDatabaseProvider: Send + Sync {
    /// The name of the provider, usually that of its crate.
    fn name(&self) -> &str;

    /// Creates the database access of one context. Connections are opened
    /// later, when they are needed.
    fn create_database(&self, model: &Arc<Model>, options: &CoreOptions) -> Result<Arc<dyn IDatabase>>;
}

/// `IDatabase`: the database access of one context.
///
/// The context runs one operation at a time.
pub trait IDatabase: Send + Sync {
    /// The rows of `query`, with the values of all [columns](Query::columns). Integers can have another
    /// size than their column.
    fn query<'a>(&'a self, query: &'a Query, token: &'a CancellationToken) -> DatabaseFuture<'a, Vec<Vec<DbValue>>>;

    /// Like [`query`](Self::query), for rows that are read one after the other
    /// while the application uses them. By default, all of them are read
    /// first.
    fn read<'a>(&'a self, query: &'a Query, token: &'a CancellationToken) -> DatabaseFuture<'a, Box<dyn IRowReader>> {
        Box::pin(async move {
            let rows = self.query(query, token).await?;
            Ok(Box::new(BufferedRows::new(rows)) as Box<dyn IRowReader>)
        })
    }

    /// `ExecuteDelete()`: deletes the rows of `target` that the rows of `query`
    /// come from, and returns how many there were. All of them, or none if it
    /// fails.
    fn execute_delete<'a>(
        &'a self,
        query: &'a Query,
        target: &'a ExecuteTarget,
        token: &'a CancellationToken,
    ) -> DatabaseFuture<'a, usize> {
        let _ = (query, target, token);
        execute_not_supported()
    }

    /// `ExecuteUpdate(setters)`: changes the rows of `target` that the rows of
    /// `query` come from, and returns how many there were. All of them, or none
    /// if it fails.
    ///
    /// The values of the setters are for the rows of `query`. If several of
    /// them come from the same row of `target`, any of them can be used.
    fn execute_update<'a>(
        &'a self,
        query: &'a Query,
        target: &'a ExecuteTarget,
        setters: &'a [PropertySetter],
        token: &'a CancellationToken,
    ) -> DatabaseFuture<'a, usize> {
        let _ = (query, target, setters, token);
        execute_not_supported()
    }

    /// `ToQueryString()`: the text that is sent to the database.
    fn query_string(&self, query: &Query) -> Result<String> {
        let _ = query;
        Err(Exception::not_supported(
            "There is no query string because the database provider in use does not have a query language.",
        ))
    }

    /// Writes the entries: all of them, or none if one fails.
    ///
    /// Write them in the order of the list: every foreign key then refers to a
    /// row that exists. If the database generates keys, a [`KeyPropagator`]
    /// passes them on to the entries that refer to them.
    ///
    /// Report an entry that doesn't match its row with
    /// [`db_update_concurrency_exception`], and one the database rejects with
    /// [`db_update_exception`].
    fn save_changes<'a>(
        &'a self,
        entries: &'a [UpdateEntry],
        token: &'a CancellationToken,
    ) -> DatabaseFuture<'a, SaveResult>;

    /// The key for an entity that is added without one, for databases that
    /// can hand it out without a round trip. By default there is none:
    /// integers then get a temporary value that [`save_changes`](Self::save_changes)
    /// replaces, and `Guid`s a new version 7 value.
    fn generate_value(&self, entity_type: &EntityType, property: &Property) -> Result<Option<DbValue>> {
        let _ = (entity_type, property);
        Ok(None)
    }

    /// `EnsureCreated()`: creates the database and its tables if it doesn't
    /// exist. Returns whether it was created.
    fn ensure_created<'a>(&'a self, token: &'a CancellationToken) -> DatabaseFuture<'a, bool>;

    /// `EnsureDeleted()`: deletes the database if it exists. Returns whether
    /// it was deleted.
    fn ensure_deleted<'a>(&'a self, token: &'a CancellationToken) -> DatabaseFuture<'a, bool>;

    /// `CanConnect()`: whether the database is available.
    fn can_connect<'a>(&'a self, token: &'a CancellationToken) -> DatabaseFuture<'a, bool>;

    /// `BeginTransaction()`: starts a transaction that the following
    /// operations are part of, until it is committed or rolled back.
    fn begin_transaction<'a>(
        &'a self,
        token: &'a CancellationToken,
    ) -> DatabaseFuture<'a, Arc<dyn IDbContextTransaction>> {
        let _ = token;
        Box::pin(async { Err(Exception::not_supported("The database provider doesn't support transactions.")) })
    }

    /// `CurrentTransaction`: the transaction that was started and hasn't
    /// ended.
    fn current_transaction(&self) -> Option<Arc<dyn IDbContextTransaction>> {
        None
    }

    /// What the provider's extensions of
    /// [`DatabaseFacade`](crate::DatabaseFacade) work with. They get it with
    /// [`DatabaseFacade::provider_services`](crate::DatabaseFacade::provider_services).
    fn provider_services(&self) -> Option<&(dyn Any + Send + Sync)> {
        None
    }

    /// Runs a command of `rustnet ef`.
    #[cfg(feature = "design")]
    #[doc(hidden)]
    fn design_command<'a>(
        &'a self,
        command: &'a str,
        arguments: &'a serde_json::Map<String, serde_json::Value>,
        token: &'a CancellationToken,
    ) -> DatabaseFuture<'a, serde_json::Value> {
        let _ = (command, arguments, token);
        // RelationalStrings.RelationalNotInUse
        Box::pin(async {
            Err(Exception::invalid_operation(
                "Relational-specific methods can only be used when the context is using a relational database provider.",
            ))
        })
    }
}

fn execute_not_supported<'a>() -> DatabaseFuture<'a, usize> {
    // CoreStrings.ExecuteQueriesNotSupported
    Box::pin(async {
        Err(Exception::invalid_operation(
            "The methods 'execute_delete_async' and 'execute_update_async' are not supported by the current database \
             provider. Please contact the publisher of the database provider for more information.",
        ))
    })
}

/// `DbDataReader`: the rows of a query, a part at a time. Dropping it stops
/// the query.
pub trait IRowReader: Send {
    /// `ReadAsync()`: the next rows, or `None` after the last ones. There is at
    /// least one row otherwise.
    fn read(&mut self) -> DatabaseFuture<'_, Option<Vec<Vec<DbValue>>>>;
}

/// An [`IRowReader`] for rows that have been read.
#[derive(Debug)]
pub struct BufferedRows(Option<Vec<Vec<DbValue>>>);

impl BufferedRows {
    /// Returns all rows at once.
    pub fn new(rows: Vec<Vec<DbValue>>) -> Self {
        Self(Some(rows).filter(|rows| !rows.is_empty()))
    }
}

impl IRowReader for BufferedRows {
    fn read(&mut self) -> DatabaseFuture<'_, Option<Vec<Vec<DbValue>>>> {
        let rows = self.0.take();
        Box::pin(async { Ok(rows) })
    }
}

/// `IDbContextTransaction`: a transaction of a provider. Applications use it
/// through [`DbContextTransaction`](crate::DbContextTransaction).
///
/// Dropping one that hasn't ended rolls it back.
pub trait IDbContextTransaction: Send + Sync {
    /// `TransactionId`: identifies the transaction in the log.
    fn transaction_id(&self) -> Guid;

    /// `CommitAsync()`. If it fails and the transaction is still open, it can
    /// be repeated.
    fn commit<'a>(&'a self, token: &'a CancellationToken) -> DatabaseFuture<'a, ()>;

    /// `RollbackAsync()`
    fn rollback<'a>(&'a self, token: &'a CancellationToken) -> DatabaseFuture<'a, ()>;

    /// `SupportsSavepoints`
    fn supports_savepoints(&self) -> bool {
        false
    }

    /// `CreateSavepointAsync(name)`
    fn create_savepoint<'a>(&'a self, name: &'a str, token: &'a CancellationToken) -> DatabaseFuture<'a, ()> {
        let _ = (name, token);
        savepoints_not_supported()
    }

    /// `RollbackToSavepointAsync(name)`
    fn rollback_to_savepoint<'a>(&'a self, name: &'a str, token: &'a CancellationToken) -> DatabaseFuture<'a, ()> {
        let _ = (name, token);
        savepoints_not_supported()
    }

    /// `ReleaseSavepointAsync(name)`
    fn release_savepoint<'a>(&'a self, name: &'a str, token: &'a CancellationToken) -> DatabaseFuture<'a, ()> {
        let _ = (name, token);
        savepoints_not_supported()
    }
}

fn savepoints_not_supported<'a>() -> DatabaseFuture<'a, ()> {
    Box::pin(async { Err(Exception::not_supported("Savepoints are not supported by the database provider in use.")) })
}

/// The rows to read.
///
/// All values in it are as they are stored, and so are those that the provider
/// returns: the context applies the
/// [converters](crate::metadata::Property::value_converter).
///
/// The rows start with the columns of the source, and each operator says which
/// ones they have after it. An [`ExpressionNode::Property`] is the number of a
/// column of the rows that the operator gets.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Query {
    /// Where the rows come from.
    pub source: QuerySource,
    /// The primary key of the row to read, in the order of the key's
    /// properties, or `None` for all rows. With a key, the source is a table,
    /// there are no operators and the result is the row.
    pub key: Option<Vec<DbValue>>,
    /// What to do with the rows, step by step. Each operator gets the rows
    /// that the one before it returns.
    pub operators: Vec<QueryOperator>,
    /// What to return.
    pub result: QueryResultKind,
}

/// `QueryRootExpression`: where the rows of a [`Query`] come from.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum QuerySource {
    /// The table of an entity type. The columns are its properties.
    Table(Arc<EntityType>),
    /// `FromSql`: SQL of the application that returns the columns of an entity
    /// type, in any order. The columns are its properties.
    EntitySql(Arc<EntityType>, FormattableSql),
    /// `SqlQuery`: SQL of the application that returns columns with these
    /// names, in any order.
    ColumnSql(Arc<[SqlColumn]>, FormattableSql),
}

/// A column of [`QuerySource::ColumnSql`].
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct SqlColumn {
    /// The name. Upper and lower case are the same.
    pub name: &'static str,
    /// The type of the values.
    pub db_type: DbType,
    /// Whether they can be null.
    pub is_nullable: bool,
}

impl SqlColumn {
    /// A column for the values of a type.
    pub fn new<T: PropertyValue>(name: &'static str) -> Self {
        Self { name, db_type: T::DB_TYPE, is_nullable: T::IS_NULLABLE }
    }
}

impl QuerySource {
    /// The type whose properties are the columns.
    pub fn entity_type(&self) -> Option<&Arc<EntityType>> {
        match self {
            Self::Table(entity_type) | Self::EntitySql(entity_type, _) => Some(entity_type),
            Self::ColumnSql(..) => None,
        }
    }

    /// The columns of the rows.
    pub fn columns(&self) -> Vec<QueryColumn> {
        match self {
            Self::Table(entity_type) | Self::EntitySql(entity_type, _) => QueryColumn::of_entity(entity_type),
            Self::ColumnSql(columns, _) => {
                let column =
                    |c: &SqlColumn| QueryColumn { db_type: c.db_type, is_nullable: c.is_nullable, property: None };
                columns.iter().map(column).collect()
            }
        }
    }
}

/// The table that `ExecuteUpdate` and `ExecuteDelete` change, and how to find
/// its rows.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct ExecuteTarget {
    /// The type of the table. It isn't a view.
    pub entity_type: Arc<EntityType>,
    /// A column of the rows of the query that is a property of the row to
    /// change.
    pub column: usize,
    /// The columns of the rows of the query that are the primary key of the
    /// row to change, or `None` if the type has none.
    pub key: Option<Vec<usize>>,
}

/// `ExecuteUpdateSetter`: a property that `ExecuteUpdate` changes.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct PropertySetter {
    /// The index of the property.
    pub property: usize,
    /// The new value, for the rows of the query.
    pub value: ExpressionNode,
}

/// A step of a [`Query`].
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum QueryOperator {
    /// `Where(predicate)`: keeps the rows for which this is true.
    Where(ExpressionNode),
    /// `OrderBy(key).ThenBy(key)`: sorts the rows. There is at least one key.
    OrderBy(Vec<Ordering>),
    /// `ThenBy(key)`: sorts the rows that are equal in the order so far, which
    /// may be from before other operators. There is at least one key.
    ThenBy(Vec<Ordering>),
    /// `Reverse()`: turns the order around.
    Reverse,
    /// `Skip(offset).Take(limit)`: leaves out rows at the start, and then all
    /// after the limit.
    Limit {
        /// How many rows to leave out.
        offset: u64,
        /// How many rows to keep, or `None` for all.
        limit: Option<u64>,
    },
    /// `Select(...)`: the rows have a column for each of these. There is at
    /// least one.
    Select(Vec<ExpressionNode>),
    /// `Distinct()`: keeps one of the rows that are equal in all columns. Null
    /// equals null. The order may be lost.
    Distinct,
    /// `GroupBy(key)`: one row for each different combination of the keys, with
    /// a column for each key and then one for each aggregation. Null is a key
    /// like others. The order is lost.
    GroupBy {
        /// The keys, for the rows that are grouped. There is at least one.
        keys: Vec<ExpressionNode>,
        /// What to compute from the rows of each group. The expressions are for
        /// these rows too.
        aggregations: Vec<Aggregation>,
    },
    /// `Join(...)`: the pairs of the rows with those of another query. A pair
    /// has the columns of the row, and then those of the inner one. The order
    /// of the rows stays, and that of `inner` may be lost.
    Join {
        /// What happens to rows without a partner.
        kind: JoinKind,
        /// The other query. Its result is [`QueryResultKind::Rows`], and it has
        /// no key.
        inner: Box<Query>,
        /// What must be equal: an expression for the rows, and one for those of
        /// `inner`. Null equals nothing. All rows are pairs if there are none.
        keys: Vec<(ExpressionNode, ExpressionNode)>,
    },
}

/// The kinds of [`QueryOperator::Join`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum JoinKind {
    /// Rows without a partner are left out.
    Inner,
    /// Rows without a partner get one whose columns are all null.
    Left,
    /// There are no keys: every row with every other one.
    Cross,
}

/// A column of the rows of a query.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct QueryColumn {
    /// The type of the values.
    pub db_type: DbType,
    /// Whether they can be null.
    pub is_nullable: bool,
    /// The property that the values come from, as it is stored, or `None` if
    /// they are computed.
    pub property: Option<(Arc<EntityType>, usize)>,
}

impl QueryColumn {
    /// The columns of the table of an entity type.
    pub fn of_entity(entity_type: &Arc<EntityType>) -> Vec<Self> {
        let columns = entity_type.properties().iter().map(|property| Self {
            db_type: property.db_type(),
            is_nullable: property.is_nullable(),
            property: Some((entity_type.clone(), property.index())),
        });
        columns.collect()
    }

    /// The property that the values come from.
    pub fn property(&self) -> Option<&Property> {
        self.property.as_ref().map(|(entity_type, index)| &entity_type.properties()[*index])
    }

    /// The values of an expression, for rows with `columns`.
    fn of_node(node: &ExpressionNode, columns: &[Self]) -> Self {
        match node {
            ExpressionNode::Property(index) => columns[*index].clone(),
            _ => Self { db_type: node.db_type(columns), is_nullable: node.is_nullable(columns), property: None },
        }
    }
}

impl QueryOperator {
    /// The columns of the rows after the operator, or `None` if they are the
    /// same as before it.
    pub fn columns(&self, columns: &[QueryColumn]) -> Option<Vec<QueryColumn>> {
        let of_nodes = |nodes: &[ExpressionNode]| nodes.iter().map(|n| QueryColumn::of_node(n, columns)).collect();
        match self {
            Self::Select(nodes) => Some(of_nodes(nodes)),
            Self::GroupBy { keys, aggregations } => {
                let mut after: Vec<QueryColumn> = of_nodes(keys);
                after.extend(aggregations.iter().map(|aggregation| QueryColumn {
                    db_type: aggregation.db_type,
                    is_nullable: aggregation.is_nullable(columns),
                    property: None,
                }));
                Some(after)
            }
            Self::Join { kind, inner, .. } => {
                let mut after = columns.to_vec();
                after.extend(inner.columns().into_iter().map(|column| QueryColumn {
                    is_nullable: column.is_nullable || *kind == JoinKind::Left,
                    ..column
                }));
                Some(after)
            }
            _ => None,
        }
    }

    /// The expressions, without those of another query.
    fn nodes_mut(&mut self) -> Vec<&mut ExpressionNode> {
        match self {
            Self::Where(predicate) => vec![predicate],
            Self::OrderBy(orderings) | Self::ThenBy(orderings) => orderings.iter_mut().map(|o| &mut o.key).collect(),
            Self::Select(nodes) => nodes.iter_mut().collect(),
            Self::GroupBy { keys, .. } => keys.iter_mut().collect(),
            Self::Join { keys, .. } => keys.iter_mut().flat_map(|(outer, inner)| [outer, inner]).collect(),
            Self::Limit { .. } | Self::Reverse | Self::Distinct => Vec::new(),
        }
    }

    fn is_shallow(&self) -> bool {
        match self {
            Self::Where(predicate) => predicate.is_shallow(),
            Self::OrderBy(orderings) | Self::ThenBy(orderings) => orderings.iter().all(|o| o.key.is_shallow()),
            Self::Select(nodes) => nodes.iter().all(ExpressionNode::is_shallow),
            Self::GroupBy { keys, aggregations } => {
                let mut operands = aggregations.iter().flat_map(|a| a.selector.iter().chain(&a.filter));
                keys.iter().all(ExpressionNode::is_shallow) && operands.all(|o| o.is_shallow())
            }
            Self::Join { inner, keys, .. } => {
                inner.is_shallow() && keys.iter().all(|(outer, inner)| outer.is_shallow() && inner.is_shallow())
            }
            Self::Limit { .. } | Self::Reverse | Self::Distinct => true,
        }
    }

    fn balance(&mut self) -> Result<()> {
        for node in self.nodes_mut() {
            balance(node)?;
        }
        match self {
            Self::GroupBy { aggregations, .. } => {
                for operand in aggregations.iter_mut().flat_map(|a| a.selector.iter_mut().chain(&mut a.filter)) {
                    let mut node = ExpressionNode::clone(operand);
                    balance(&mut node)?;
                    *operand = NodeRef::new(node);
                }
                Ok(())
            }
            Self::Join { inner, .. } => inner.balance(),
            _ => Ok(()),
        }
    }
}

/// More are an error, because providers recurse into them.
const MAX_NESTED_QUERIES: usize = 64;

pub(crate) fn balance(node: &mut ExpressionNode) -> Result<()> {
    *node = node.balance().ok_or_else(|| {
        Exception::invalid_operation(
            "The query contains an expression with too many nested operations. Compute a part of it before the query, \
             or use 'is_in' to compare with many values.",
        )
    })?;
    Ok(())
}

/// A key to sort by.
#[derive(Debug, Clone)]
pub struct Ordering {
    /// The value to compare.
    pub key: ExpressionNode,
    /// From the largest value to the smallest.
    pub is_descending: bool,
}

/// What a [`Query`] returns.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum QueryResultKind {
    /// The rows, with all columns.
    Rows,
    /// One row with one value: whether there are rows.
    Any,
    /// One row with one value: the number of rows.
    Count,
    /// One row with one value that is computed from all rows. Null is ignored.
    Aggregate {
        /// How to compute it.
        aggregate: Aggregate,
        /// The value of each row.
        selector: ExpressionNode,
        /// The type of the result.
        db_type: DbType,
    },
}

/// The functions of [`QueryResultKind::Aggregate`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Aggregate {
    /// The number of values. Only for groups; see [`QueryResultKind::Count`].
    Count,
    /// The smallest value, or null if there is none.
    Min,
    /// The largest value, or null if there is none.
    Max,
    /// The sum, or 0 if there are no values.
    Sum,
    /// The average, or null if there are no values.
    Average,
}

impl Query {
    pub(crate) fn all(entity_type: Arc<EntityType>) -> Self {
        Self::from_source(QuerySource::Table(entity_type))
    }

    pub(crate) fn from_source(source: QuerySource) -> Self {
        let condition = source.entity_type().and_then(|e| e.condition());
        let operators = condition.map(QueryOperator::Where).into_iter().collect();
        Self { source, key: None, operators, result: QueryResultKind::Rows }
    }

    /// Adds a condition. Consecutive ones become a single one, however many
    /// calls they come from.
    pub(crate) fn filter(&mut self, predicate: ExpressionNode) {
        if let Some(QueryOperator::Where(earlier)) = self.operators.last_mut() {
            *earlier = ExpressionNode::binary(BinaryOperator::AndAlso, earlier.clone(), predicate);
        } else {
            self.operators.push(QueryOperator::Where(predicate));
        }
    }

    /// Adds a condition for the rows of the source, before all operators.
    pub(crate) fn filter_source(&mut self, predicate: ExpressionNode) {
        if let Some(QueryOperator::Where(others)) = self.operators.first_mut() {
            *others = ExpressionNode::binary(BinaryOperator::AndAlso, predicate, others.clone());
        } else {
            self.operators.insert(0, QueryOperator::Where(predicate));
        }
    }

    pub(crate) fn by_key(entity_type: Arc<EntityType>, key: Vec<DbValue>) -> Self {
        // The context looks at the type of the row that it finds.
        Self {
            source: QuerySource::Table(entity_type),
            key: Some(key),
            operators: Vec::new(),
            result: QueryResultKind::Rows,
        }
    }

    /// The columns of the rows after all operators.
    pub fn columns(&self) -> Vec<QueryColumn> {
        self.operators
            .iter()
            .fold(self.source.columns(), |columns, operator| operator.columns(&columns).unwrap_or(columns))
    }

    /// The same query, with expressions that providers can recurse into.
    ///
    /// [`Query::translated`] also converts the values.
    pub(crate) fn balanced(&self) -> Result<Cow<'_, Self>> {
        self.check_nesting()?;
        if self.is_shallow() {
            return Ok(Cow::Borrowed(self));
        }
        let mut query = self.clone();
        query.balance()?;
        Ok(Cow::Owned(query))
    }

    /// Fails if a function that recurses into the inner queries could overflow the
    /// stack.
    pub(crate) fn check_nesting(&self) -> Result<()> {
        if !self.has_nesting_of_at_most(MAX_NESTED_QUERIES) {
            return Err(Exception::invalid_operation(
                "The query contains too many nested queries: the inner query of a join has a join with another inner \
                 query, and so on. Read a part of the data before the query.",
            ));
        }
        Ok(())
    }

    /// Whether some of the columns in it are stored as another type.
    pub(crate) fn needs_translation(&self) -> bool {
        self.source.entity_type().is_some_and(|e| e.has_converters || e.hierarchy.is_some())
            || self.operators.iter().any(|operator| match operator {
                QueryOperator::Join { inner, .. } => inner.needs_translation(),
                _ => false,
            })
    }

    fn has_nesting_of_at_most(&self, depth: usize) -> bool {
        self.operators.iter().all(|operator| match operator {
            QueryOperator::Join { inner, .. } => depth > 0 && inner.has_nesting_of_at_most(depth - 1),
            _ => true,
        })
    }

    /// Whether nothing in it is so deep that recursing into it could overflow
    /// the stack.
    pub(crate) fn is_simple(&self) -> bool {
        self.has_nesting_of_at_most(MAX_NESTED_QUERIES) && self.is_shallow()
    }

    fn is_shallow(&self) -> bool {
        let is_result_shallow = match &self.result {
            QueryResultKind::Aggregate { selector, .. } => selector.is_shallow(),
            _ => true,
        };
        is_result_shallow && self.operators.iter().all(QueryOperator::is_shallow)
    }

    fn balance(&mut self) -> Result<()> {
        self.operators.iter_mut().try_for_each(QueryOperator::balance)?;
        match &mut self.result {
            QueryResultKind::Aggregate { selector, .. } => balance(selector),
            _ => Ok(()),
        }
    }

    /// Replaces the aggregates in an expression by columns of the last
    /// [`GroupBy`](QueryOperator::GroupBy). The operators after it don't change
    /// the columns, so new ones can be added at the end.
    pub(crate) fn hoist_aggregates(&mut self, node: ExpressionNode) -> ExpressionNode {
        for operator in self.operators.iter_mut().rev() {
            match operator {
                QueryOperator::GroupBy { keys, aggregations } => {
                    return node.hoist_aggregates(aggregations, keys.len());
                }
                QueryOperator::Select(_) | QueryOperator::Join { .. } => return node,
                _ => {}
            }
        }
        node
    }

    /// Whether the rows have an order.
    pub(crate) fn is_ordered(&self) -> bool {
        for operator in self.operators.iter().rev() {
            match operator {
                QueryOperator::OrderBy(_) | QueryOperator::ThenBy(_) => return true,
                QueryOperator::GroupBy { .. } | QueryOperator::Distinct => return false,
                _ => {}
            }
        }
        false
    }

    /// The limit at the end, to change it.
    fn last_limit(&mut self) -> (&mut u64, &mut Option<u64>) {
        if !matches!(self.operators.last(), Some(QueryOperator::Limit { .. })) {
            self.operators.push(QueryOperator::Limit { offset: 0, limit: None });
        }
        match self.operators.last_mut() {
            Some(QueryOperator::Limit { offset, limit }) => (offset, limit),
            _ => unreachable!("added above"),
        }
    }

    pub(crate) fn skip(&mut self, count: u64) {
        let (offset, limit) = self.last_limit();
        *offset = offset.saturating_add(count);
        *limit = limit.map(|l| l.saturating_sub(count));
    }

    pub(crate) fn take(&mut self, count: u64) {
        let (_, limit) = self.last_limit();
        *limit = Some(limit.map_or(count, |l| l.min(count)));
    }
}

/// `IUpdateEntry`: a row to insert, update or delete.
#[derive(Debug)]
pub struct UpdateEntry {
    pub(crate) id: u64,
    pub(crate) entity_type: Arc<EntityType>,
    pub(crate) state: EntityState,
    pub(crate) current: Vec<DbValue>,
    pub(crate) original: Vec<DbValue>,
    pub(crate) modified: PropertySet,
    pub(crate) temporary: PropertySet,
    pub(crate) replaced: Option<(Arc<EntityType>, Vec<DbValue>)>,
    pub(crate) principals: Vec<PrincipalValue>,
    /// What providers get if some properties are stored as another type. The
    /// lists above always have the values of the properties.
    pub(crate) stored: Option<Box<StoredValues>>,
}

/// The values of an [`UpdateEntry`] as they are stored.
#[derive(Debug)]
pub(crate) struct StoredValues {
    current: Vec<DbValue>,
    original: Vec<DbValue>,
    replaced: Option<Vec<DbValue>>,
}

/// A value that an entry gets from another one that is written before it: a
/// foreign key to a row whose key the database generates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct PrincipalValue {
    /// The index of the property that gets the value.
    pub property: usize,
    /// The position of the other entry in the list passed to
    /// [`IDatabase::save_changes`].
    pub entry: usize,
    /// The index of the property of the other entry that is generated.
    pub principal_property: usize,
}

impl UpdateEntry {
    /// The type of the entity.
    pub fn entity_type(&self) -> &Arc<EntityType> {
        &self.entity_type
    }

    /// What to do: `Added` inserts, `Modified` updates, `Deleted` deletes.
    pub fn entity_state(&self) -> EntityState {
        self.state
    }

    /// `GetCurrentValue(property)` for all properties, by index. Of an added
    /// entity, ignore the ones that are [generated](Self::is_store_generated).
    /// A [`KeyPropagator`] replaces those that come from
    /// [other entries](Self::principal_values).
    ///
    /// If the property has a [converter](Property::value_converter), these are
    /// stored values, and null for those that the save doesn't need.
    pub fn current_values(&self) -> &[DbValue] {
        self.stored.as_ref().map_or(&self.current, |s| &s.current)
    }

    /// `GetOriginalValue(property)` for all properties, by index: the values
    /// the row had when it was read. A row matches an entry when its
    /// concurrency tokens still have them.
    ///
    /// If the property has a [converter](Property::value_converter), there is
    /// only a value for keys and concurrency tokens, as it is stored.
    pub fn original_values(&self) -> &[DbValue] {
        self.stored.as_ref().map_or(&self.original, |s| &s.original)
    }

    /// The primary key.
    pub fn key_values(&self) -> Vec<DbValue> {
        self.entity_type.key_values(self.current_values())
    }

    /// Finds values that are missing in columns that can be null, because the
    /// complex property that they belong to can be. The database checks the others.
    pub(crate) fn check_required(&self) -> Result<()> {
        let is_written = |p: &Property| {
            self.state == EntityState::Added
                || std::iter::once(&p.index).chain(&p.null_markers).any(|i| self.modified.contains(*i))
        };
        let missing: Vec<_> = (self.entity_type.properties.iter())
            .filter(|p| p.is_required && !p.null_markers.is_empty() && self.current[p.index].is_null())
            .filter(|p| self.entity_type.has_property(p) && is_written(p))
            .filter(|p| !p.is_in_null(&self.current) && !self.is_store_generated(p))
            .collect();
        if missing.is_empty() || self.state == EntityState::Deleted {
            return Ok(());
        }
        let message = format!(
            "Required properties '{}' are missing for the instance of entity type '{}'.",
            format_properties(missing),
            self.entity_type.name
        );
        Err(db_update_exception(message, &[self]))
    }

    /// Prepares the values that providers get. The order of the entries and
    /// their principals must be known.
    pub(crate) fn convert_values(&mut self) -> Result<()> {
        if !self.entity_type.has_converters {
            return Ok(());
        }
        let is_insert = self.state == EntityState::Added;
        let convert = |values: &[DbValue], is_needed: &dyn Fn(&Property) -> bool| {
            let properties = self.entity_type.properties.iter().zip(values);
            let converted = properties.map(|(property, value)| match &property.converter {
                // Nobody looks at it. It can be a placeholder, or missing in an
                // attached entity, so the converter may not know it.
                Some(_) if !is_needed(property) => {
                    // A database without the generated value keeps this one.
                    let is_kept = is_insert && self.is_store_generated(property) && !self.has_temporary_value(property);
                    let value = is_kept.then(|| property.convert_to_provider(self.entity_type.name, value.clone()));
                    Ok(value.and_then(Result::ok).unwrap_or(DbValue::Null))
                }
                _ => property.convert_to_provider(self.entity_type.name, value.clone()),
            });
            converted.collect::<Result<Vec<_>>>()
        };
        let is_condition = |p: &Property| p.is_key || p.is_concurrency_token;
        // A temporary value, which a `KeyPropagator` replaces.
        let is_propagated = |p: &Property| self.principals.iter().any(|v| v.property == p.index);
        let is_written = |p: &Property| {
            !is_propagated(p)
                && match is_insert {
                    true => !self.is_store_generated(p),
                    false => p.is_key || self.modified.contains(p.index),
                }
        };
        let stored = StoredValues {
            current: convert(&self.current, &is_written)?,
            original: convert(&self.original, &|p| !is_insert && is_condition(p))?,
            replaced: self.replaced.as_ref().map(|(_, values)| convert(values, &is_condition)).transpose()?,
        };
        self.stored = Some(Box::new(stored));
        Ok(())
    }

    /// `IsModified(property)`: whether an update has to write the property.
    pub fn is_modified(&self, property: &Property) -> bool {
        self.modified.contains(property.index)
    }

    /// `HasTemporaryValue(property)`: whether the current value is only a
    /// placeholder, so the database must generate it. That includes a value
    /// from an earlier save that wasn't accepted, as after a rollback.
    pub fn has_temporary_value(&self, property: &Property) -> bool {
        self.temporary.contains(property.index)
    }

    /// `IsStoreGenerated(property)`: whether the database must generate the
    /// value and return it in the [`SaveResult`].
    pub fn is_store_generated(&self, property: &Property) -> bool {
        if self.principals.iter().any(|v| v.property == property.index) {
            return false;
        }
        if !self.entity_type.has_property(property) {
            return false; // the column is null
        }
        match self.state {
            EntityState::Added => {
                self.has_temporary_value(property)
                    || property.value_generated.for_update() && property.value_generated.for_add()
                    || property.value_generated.for_add()
                        && property.is_unset(&self.current[property.index])
                        && !property.is_in_null(&self.current)
            }
            EntityState::Modified => property.value_generated.for_update(),
            _ => false,
        }
    }

    /// The values that the database generates for entries before this one. The
    /// [current values](Self::current_values) only have placeholders for them,
    /// which a [`KeyPropagator`] replaces.
    pub fn principal_values(&self) -> &[PrincipalValue] {
        &self.principals
    }

    /// `SharedIdentityEntry`: the original values of a deleted entity with
    /// the same key that this added entity replaces. The deletion has no
    /// entry of its own.
    pub fn replaced_values(&self) -> Option<&[DbValue]> {
        match &self.stored {
            Some(stored) => stored.replaced.as_deref(),
            None => self.replaced.as_ref().map(|(_, values)| &**values),
        }
    }

    /// The type of the entity that the row has been, which is this one's or
    /// another one of its hierarchy: an added entity can
    /// [replace](Self::replaced_values) a deleted one.
    pub fn original_entity_type(&self) -> &Arc<EntityType> {
        self.replaced.as_ref().map_or(&self.entity_type, |(entity_type, _)| entity_type)
    }
}

/// What [`IDatabase::save_changes`] did.
#[derive(Debug, Clone, Default)]
pub struct SaveResult {
    /// The number of rows written.
    pub rows_affected: usize,
    /// The values the database generated.
    pub generated_values: Vec<GeneratedValues>,
}

/// The values the database generated for one entry.
#[derive(Debug, Clone)]
pub struct GeneratedValues {
    /// The position of the entry in the list passed to `save_changes`.
    pub entry: usize,
    /// The values, each with the index of its property.
    pub values: Vec<(usize, DbValue)>,
}

/// Passes the keys that the database generates in a save on to the foreign
/// keys that refer to them.
#[derive(Debug)]
pub struct KeyPropagator<'a> {
    entries: &'a [UpdateEntry],
    /// By entry and property.
    generated: HashMap<(usize, usize), DbValue>,
}

impl<'a> KeyPropagator<'a> {
    /// For the entries of one save.
    pub fn new(entries: &'a [UpdateEntry]) -> Self {
        Self { entries, generated: HashMap::new() }
    }

    /// Call this with the values that the database has generated for an entry,
    /// before the values of the entries after it are needed.
    pub fn add_generated(&mut self, generated: &GeneratedValues) {
        let entity_type = &self.entries[generated.entry].entity_type;
        if entity_type.referencing_foreign_keys.is_empty() {
            return;
        }
        // The others are not needed again.
        let key = &entity_type.key_set;
        let values = generated.values.iter().filter(|(property, _)| key.contains(*property));
        self.generated.extend(values.map(|(property, value)| ((generated.entry, *property), value.clone())));
    }

    /// The [current values](UpdateEntry::current_values) of an entry, with
    /// those that come from other entries.
    pub fn current_values(&self, entry: usize) -> Result<Cow<'a, [DbValue]>> {
        let update = &self.entries[entry];
        if update.principals.is_empty() {
            return Ok(Cow::Borrowed(update.current_values()));
        }
        let mut values = update.current_values().to_vec();
        for value in &update.principals {
            values[value.property] = self.principal_value(update, value)?;
        }
        Ok(Cow::Owned(values))
    }

    /// The value as it is stored.
    pub(crate) fn principal_value(&self, entry: &UpdateEntry, value: &PrincipalValue) -> Result<DbValue> {
        let Some(generated) = self.generated.get(&(value.entry, value.principal_property)) else {
            return Err(not_returned(&self.entries[value.entry].entity_type, value.principal_property));
        };
        let mut generated = generated.clone();
        entry.entity_type.normalize_stored(value.property, &mut generated)?;
        Ok(generated)
    }
}

pub(crate) fn not_returned(entity_type: &EntityType, property: usize) -> Exception {
    Exception::invalid_operation(format!(
        "The database didn't return the value it generated for the property '{}.{}'.",
        entity_type.name, entity_type.properties[property].name
    ))
}
