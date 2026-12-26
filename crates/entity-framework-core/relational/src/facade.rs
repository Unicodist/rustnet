//! `RelationalDatabaseFacadeExtensions` and `RelationalQueryableExtensions`

use std::future::Future;

use rustnet_entity_framework_core::query::SqlQueryResult;
use rustnet_entity_framework_core::{DatabaseFacade, DbSet, Entity, FormattableSql, Queryable, SqlParameters};
use rustnet_system::{Exception, Result};
use rustnet_threading::CancellationToken;

use crate::database::RelationalDatabase;
use crate::migrations::Migrator;
use crate::query::raw_command;

/// `RelationalDatabaseFacadeExtensions`: what `context.database()` can also do
/// for a SQL database. With another provider, such as the in-memory one, the
/// methods fail.
pub trait RelationalDatabaseFacadeExtensions {
    /// `IsRelational()`: whether the context uses a SQL database.
    fn is_relational(&self) -> bool;

    /// `GetConnectionString()`
    fn get_connection_string(&self) -> Result<String>;

    /// `GenerateCreateScript()`: the SQL that `ensure_created_async` runs to
    /// create the tables.
    fn generate_create_script(&self) -> Result<String>;

    /// `MigrateAsync()`: applies the [migrations](crate::migrations) that the
    /// database doesn't have yet, and creates the database if there is none.
    ///
    /// It has nothing to do with the changes that the context tracks. In a
    /// transaction of the application, the migrations are part of it. One that
    /// can't be, for example because SQLite has to make a new table for it, is an
    /// error then.
    fn migrate_async(&self) -> impl Future<Output = Result<()>> + Send;

    /// `MigrateAsync(targetMigration)`: brings the database to the state right
    /// after a migration, which is given by its id or its name. Those before it
    /// are applied, and those after it reverted.
    /// [`INITIAL_DATABASE`](crate::migrations::INITIAL_DATABASE) reverts all.
    fn migrate_to_async(&self, target_migration: &str) -> impl Future<Output = Result<()>> + Send;

    /// `MigrateAsync(targetMigration, cancellationToken)`: stops when `token` is
    /// canceled. The migrations that have ended by then stay. Without a target,
    /// all are applied.
    fn migrate_async_with_token(
        &self,
        target_migration: Option<&str>,
        token: &CancellationToken,
    ) -> impl Future<Output = Result<()>> + Send;

    /// `GetMigrations()`: the ids of the migrations in the options, in their
    /// order.
    fn get_migrations(&self) -> Result<Vec<String>>;

    /// `HasPendingModelChanges()`: whether the model isn't the one that the
    /// migrations in the options make, so that a new migration is needed. It
    /// doesn't look at the database.
    ///
    /// Good for a test. Tables that a migration has created with
    /// [`sql`](crate::migrations::MigrationBuilder::sql) are only known to the
    /// model, so they count as a change if they are part of it.
    fn has_pending_model_changes(&self) -> Result<bool>;

    /// `GetAppliedMigrationsAsync()`: the ids of the migrations that the database
    /// has, also of those that are not in the options.
    fn get_applied_migrations_async(&self) -> impl Future<Output = Result<Vec<String>>> + Send;

    /// `GetPendingMigrationsAsync()`: the ids of the migrations that
    /// [`migrate_async`](Self::migrate_async) would apply.
    fn get_pending_migrations_async(&self) -> impl Future<Output = Result<Vec<String>>> + Send;

    /// `OpenConnectionAsync()`: keeps the connection open until
    /// [`close_connection`](Self::close_connection) is called as often, or
    /// the context is dropped. Usually the context opens the connection when
    /// it needs it. A database in memory only lives while it is open.
    fn open_connection_async(&self) -> impl Future<Output = Result<()>> + Send;

    /// `CloseConnection()`: takes back one
    /// [`open_connection_async`](Self::open_connection_async).
    fn close_connection(&self) -> Result<()>;

    /// `ExecuteSqlAsync($"...")`: runs SQL that returns no rows, and returns how
    /// many rows it has inserted, updated or deleted. The values in
    /// [`sql!`](rustnet_entity_framework_core::sql) are sent as parameters:
    ///
    /// ```
    /// # use rustnet_entity_framework_core::{DbContext, DbSet, Entity, sql};
    /// # use rustnet_entity_framework_core_relational::RelationalDatabaseFacadeExtensions;
    /// # use rustnet_system::Result;
    /// # #[derive(Entity)]
    /// # struct Blog { blog_id: i32, url: String }
    /// # #[derive(DbContext)]
    /// # struct BloggingContext { context: DbContext, blogs: DbSet<Blog> }
    /// async fn rename(context: &BloggingContext, id: i32, url: &str) -> Result<usize> {
    ///     context.database().execute_sql_async(sql!("UPDATE blogs SET url = {url} WHERE blog_id = {id}")).await
    /// }
    /// ```
    ///
    /// It is part of the current transaction if there is one. Otherwise, each
    /// statement is on its own, depending on the database. Don't start or end
    /// transactions with SQL: use `begin_transaction_async`.
    fn execute_sql_async(&self, sql: FormattableSql) -> impl Future<Output = Result<usize>> + Send;

    /// [`execute_sql_async`](Self::execute_sql_async), which stops when `token`
    /// is canceled.
    fn execute_sql_async_with_token(
        &self,
        sql: FormattableSql,
        token: &CancellationToken,
    ) -> impl Future<Output = Result<usize>> + Send;

    /// `ExecuteSqlRawAsync("... {0} ...", value)`: the same for a text that
    /// isn't known when the program is compiled. `{0}`, `{1}` and so on stand
    /// for the parameters, and a brace is written twice.
    ///
    /// **The text must never contain input of users**, which could then run
    /// other SQL. Pass it in `parameters`.
    fn execute_sql_raw_async(
        &self,
        sql: &str,
        parameters: impl SqlParameters,
    ) -> impl Future<Output = Result<usize>> + Send;

    /// `SqlQuery<T>($"...")`: a query with SQL that returns values, or
    /// structs with `#[derive(Projection)]`, that aren't in the model.
    ///
    /// The SQL must return a column with the name of each field. For values,
    /// such as in `sql_query::<i32>`, it returns one column. Other operators
    /// can follow if the SQL is a `SELECT` that can be a subquery. The column
    /// of a value must have the name `value` then, also for `first_async`,
    /// `single_async` and `count_async`.
    ///
    /// ```
    /// # use rustnet_entity_framework_core::{DbContext, Projection, sql};
    /// # use rustnet_entity_framework_core_relational::RelationalDatabaseFacadeExtensions;
    /// # use rustnet_system::Result;
    /// # #[derive(DbContext)]
    /// # struct BloggingContext { context: DbContext }
    /// #[derive(Projection)]
    /// struct Author { name: String, posts: i64 }
    ///
    /// async fn authors(context: &BloggingContext, year: i32) -> Result<Vec<Author>> {
    ///     context
    ///         .database()
    ///         .sql_query::<Author>(sql!(
    ///             "SELECT author AS name, COUNT(*) AS posts FROM posts WHERE year = {year} GROUP BY author"
    ///         ))
    ///         .where_(|a| a.posts.gt(10))
    ///         .to_array_async()
    ///         .await
    /// }
    /// ```
    fn sql_query<T: SqlQueryResult>(&self, sql: FormattableSql) -> Queryable<T>;

    /// `SqlQueryRaw<T>("... {0} ...", value)`: [`sql_query`](Self::sql_query)
    /// for a text that isn't known when the program is compiled. It must never
    /// contain input of users; see
    /// [`execute_sql_raw_async`](Self::execute_sql_raw_async).
    fn sql_query_raw<T: SqlQueryResult>(&self, sql: &str, parameters: impl SqlParameters) -> Queryable<T>;
}

/// `RelationalQueryableExtensions`: queries for entities with SQL of the
/// application.
#[allow(clippy::wrong_self_convention)] // The names of .NET.
pub trait RelationalQueryableExtensions<T: Entity> {
    /// `FromSql($"...")`: a query for entities that starts with SQL. The values
    /// in [`sql!`](rustnet_entity_framework_core::sql) are sent as parameters:
    ///
    /// ```
    /// # use rustnet_entity_framework_core::{DbSet, Entity, Tracked, sql};
    /// # use rustnet_entity_framework_core_relational::RelationalQueryableExtensions;
    /// # use rustnet_system::Result;
    /// # #[derive(Entity)]
    /// # struct Blog { blog_id: i32, url: String, rating: i32 }
    /// async fn search(blogs: &DbSet<Blog>, term: &str) -> Result<Vec<Tracked<Blog>>> {
    ///     blogs
    ///         .from_sql(sql!("SELECT * FROM search_blogs({term})"))
    ///         .where_(|b| b.rating.gt(3))
    ///         .order_by(|b| b.url)
    ///         .to_array_async()
    ///         .await
    /// }
    /// ```
    ///
    /// The SQL must return the columns of all properties, in any order. If
    /// other operators follow, it becomes a subquery, so it must be a `SELECT`
    /// then. The entities are tracked as in every query.
    fn from_sql(&self, sql: FormattableSql) -> Queryable<T>;

    /// `FromSqlRaw("... {0} ...", value)`: [`from_sql`](Self::from_sql) for a
    /// text that isn't known when the program is compiled. `{0}`, `{1}` and so
    /// on stand for the parameters, and a brace is written twice.
    ///
    /// **The text must never contain input of users**, which could then run
    /// other SQL. Pass it in `parameters`.
    fn from_sql_raw(&self, sql: &str, parameters: impl SqlParameters) -> Queryable<T>;
}

impl<T: Entity> RelationalQueryableExtensions<T> for DbSet<T> {
    fn from_sql(&self, sql: FormattableSql) -> Queryable<T> {
        self.__from_sql(sql)
    }

    fn from_sql_raw(&self, sql: &str, parameters: impl SqlParameters) -> Queryable<T> {
        self.__from_sql(FormattableSql::from_raw(sql, parameters))
    }
}

fn services(facade: &DatabaseFacade) -> Result<&RelationalDatabase> {
    facade.provider_services::<RelationalDatabase>().ok_or_else(|| {
        // RelationalStrings.RelationalNotInUse
        Exception::invalid_operation(
            "Relational-specific methods can only be used when the context is using a relational database provider.",
        )
    })
}

impl RelationalDatabaseFacadeExtensions for DatabaseFacade {
    fn is_relational(&self) -> bool {
        services(self).is_ok()
    }

    fn get_connection_string(&self) -> Result<String> {
        Ok(services(self)?.connection.db.connection_string().to_owned())
    }

    fn generate_create_script(&self) -> Result<String> {
        let database = services(self)?;
        database.model.create_script(&*database.connection.provider)
    }

    async fn migrate_async(&self) -> Result<()> {
        self.migrate_async_with_token(None, &CancellationToken::default()).await
    }

    async fn migrate_to_async(&self, target_migration: &str) -> Result<()> {
        self.migrate_async_with_token(Some(target_migration), &CancellationToken::default()).await
    }

    async fn migrate_async_with_token(&self, target_migration: Option<&str>, token: &CancellationToken) -> Result<()> {
        let migrator = Migrator::new(services(self)?)?;
        token.throw_if_cancellation_requested()?;
        let _operation = self.begin_operation()?;
        migrator.migrate(target_migration, token).await
    }

    fn get_migrations(&self) -> Result<Vec<String>> {
        Ok(Migrator::new(services(self)?)?.ids())
    }

    fn has_pending_model_changes(&self) -> Result<bool> {
        Migrator::new(services(self)?)?.has_pending_model_changes()
    }

    async fn get_applied_migrations_async(&self) -> Result<Vec<String>> {
        let migrator = Migrator::new(services(self)?)?;
        let _operation = self.begin_operation()?;
        migrator.applied(&CancellationToken::default()).await
    }

    async fn get_pending_migrations_async(&self) -> Result<Vec<String>> {
        let migrator = Migrator::new(services(self)?)?;
        let _operation = self.begin_operation()?;
        migrator.pending(&CancellationToken::default()).await
    }

    async fn open_connection_async(&self) -> Result<()> {
        let database = services(self)?;
        let _operation = self.begin_operation()?;
        database.connection.open_explicitly(&CancellationToken::default()).await
    }

    fn close_connection(&self) -> Result<()> {
        let database = services(self)?;
        let _operation = self.begin_operation()?;
        database.connection.close_explicitly();
        Ok(())
    }

    async fn execute_sql_async(&self, sql: FormattableSql) -> Result<usize> {
        self.execute_sql_async_with_token(sql, &CancellationToken::default()).await
    }

    async fn execute_sql_async_with_token(&self, sql: FormattableSql, token: &CancellationToken) -> Result<usize> {
        let database = services(self)?;
        let command = raw_command(&sql, &*database.connection.provider)?;
        token.throw_if_cancellation_requested()?;
        let _operation = self.begin_operation()?;
        database.execute(command, token).await
    }

    fn execute_sql_raw_async(
        &self,
        sql: &str,
        parameters: impl SqlParameters,
    ) -> impl Future<Output = Result<usize>> + Send {
        self.execute_sql_async(FormattableSql::from_raw(sql, parameters))
    }

    fn sql_query<T: SqlQueryResult>(&self, sql: FormattableSql) -> Queryable<T> {
        self.__sql_query(sql)
    }

    fn sql_query_raw<T: SqlQueryResult>(&self, sql: &str, parameters: impl SqlParameters) -> Queryable<T> {
        self.__sql_query(FormattableSql::from_raw(sql, parameters))
    }
}
