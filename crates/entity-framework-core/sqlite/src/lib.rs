//! # rustnet-entity-framework-core-sqlite
//!
//! `Microsoft.EntityFrameworkCore.Sqlite` for Rust: keeps the entities of a
//! context in a SQLite database. SQLite is compiled into the application, so
//! there is nothing to install.
//!
//! ```
//! use rustnet_entity_framework_core::*;
//! use rustnet_entity_framework_core_sqlite::*;
//!
//! #[derive(Entity, Default)]
//! struct Blog {
//!     blog_id: i32,
//!     url: String,
//! }
//!
//! #[derive(DbContext)]
//! struct BloggingContext {
//!     context: DbContext,
//!     blogs: DbSet<Blog>,
//! }
//!
//! # #[tokio::main(flavor = "current_thread")]
//! # async fn main() -> rustnet_system::Result<()> {
//! # let path = std::env::temp_dir().join(format!("rustnet-doc-{}.db", rustnet_system::Guid::new_guid()));
//! # let connection_string = format!("Data Source={}", path.display());
//! // let connection_string = "Data Source=blogs.db";
//! let options = DbContextOptionsBuilder::new().use_sqlite(connection_string).options();
//!
//! let context = BloggingContext::new(options)?;
//! context.database().ensure_created_async().await?; // creates the file and the tables
//!
//! let blog = context.blogs.add(Blog { url: "https://a.example".into(), ..Default::default() })?.entity();
//! context.save_changes_async().await?;
//! assert_eq!(blog.read().blog_id, 1);
//! # context.database().ensure_deleted_async().await?;
//! # Ok(()) }
//! ```
//!
//! In an application with a container, use
//! [`services.add_sqlite::<BloggingContext>("Data Source=blogs.db")`](SqliteServiceCollectionExtensions::add_sqlite),
//! or `add_db_context` with [`use_sqlite`](SqliteDbContextOptionsExtensions::use_sqlite).
//!
//! | .NET | rustnet |
//! |---|---|
//! | `options.UseSqlite("Data Source=blogs.db")` | [`options.use_sqlite("Data Source=blogs.db")`](SqliteDbContextOptionsExtensions::use_sqlite) |
//! | `options.UseSqlite(connection)` | [`options.use_sqlite_connection(&connection)`](SqliteDbContextOptionsExtensions::use_sqlite_connection) |
//! | `options.UseSqlite(..., o => o.CommandTimeout(60))` | [`options.use_sqlite_with(..., \|o\| o.command_timeout(60))`](SqliteDbContextOptionsExtensions::use_sqlite_with) |
//! | `services.AddSqlite<T>("...")` | [`services.add_sqlite::<T>("...")`](SqliteServiceCollectionExtensions::add_sqlite) |
//! | `new SqliteConnection("Data Source=:memory:")` | [`SqliteConnection::new("Data Source=:memory:")?`](SqliteConnection::new) |
//! | `catch (SqliteException e) { e.SqliteErrorCode }` | [`e.sqlite_error_code()`](SqliteExceptionExtensions::sqlite_error_code), on the inner exception of a `DbUpdateException` |
//! | `context.Blogs.FromSql($"SELECT * FROM blogs WHERE url = {url}")` | [`context.blogs.from_sql(sql!("SELECT * FROM blogs WHERE url = {url}"))`](RelationalQueryableExtensions::from_sql) |
//! | `context.Database.ExecuteSqlAsync($"...")` | [`context.database().execute_sql_async(sql!("..."))`](RelationalDatabaseFacadeExtensions::execute_sql_async) |
//! | `context.Database.SqlQuery<int>($"...")` | [`context.database().sql_query::<i32>(sql!("..."))`](RelationalDatabaseFacadeExtensions::sql_query) |
//! | `context.Database.MigrateAsync()` | [`context.database().migrate_async()`](RelationalDatabaseFacadeExtensions::migrate_async), see [`migrations`] |
//! | `context.Database.GenerateCreateScript()` | [`context.database().generate_create_script()?`](RelationalDatabaseFacadeExtensions::generate_create_script) |
//!
//! ## How values are stored
//!
//! The formats are those of .NET, so both can use the same database.
//!
//! | Type | Column |
//! |---|---|
//! | `bool`, integers | `INTEGER`; a `u64` above `i64::MAX` is stored as a negative number |
//! | `f32`, `f64` | `REAL`; `NaN` can't be stored |
//! | `Decimal` | `TEXT`, `1.5`, without zeros at the end |
//! | `String` | `TEXT` |
//! | `Vec<u8>` | `BLOB` |
//! | `Guid` | `TEXT`, in upper case |
//! | `DateTime`, `DateTimeOffset` | `TEXT`, `2026-02-03 04:05:06.7` and `2026-02-03 04:05:06.7+01:00`. The `kind` of a `DateTime` isn't stored |
//! | `DateOnly`, `TimeOnly`, `TimeSpan` | `TEXT`, `2026-02-03`, `04:05:06` and `1.02:03:04` |
//!
//! An integer key gets its value from SQLite (`AUTOINCREMENT`), unless it is
//! set. SQLite can't do that for one of several columns of a key, as the table of
//! a collection of an [owned type](trait@rustnet_entity_framework_core::Entity#owned-types) has. There, the
//! number alone is the primary key, and all columns have a unique constraint, so two
//! owners can't have elements with the same number. If the application numbers the
//! elements itself, configure the property with `value_generated_never`: then the
//! key has all columns. SQLite generates no other values: a `#[timestamp]` or
//! `#[database_generated(...)]` column is left out of the `INSERT` and read
//! back, so the column needs a default value (`has_default_value_sql`) or a
//! trigger. SQLite reads it back before an
//! `AFTER` trigger runs, so a value that such a trigger sets isn't seen.
//!
//! ## Queries
//!
//! - `<`, `order_by`, `min_async`, `max_async` and calculations are errors for
//!   `Decimal`, `u64`, `DateTimeOffset` and `TimeSpan`, because SQLite can't
//!   sort what they are stored as. Reading the entities and sorting them in
//!   memory works. .NET can also sort and add up `decimal`s in SQLite.
//! - Two `DateTimeOffset`s are equal only if their offsets are equal too.
//! - `like`, `to_lower` and `to_upper` know upper and lower case only of the
//!   letters of ASCII. `contains`, `starts_with` and `ends_with` distinguish
//!   between them.
//! - `starts_with` uses an index if there is one.
//! - `length` counts the characters before the first null character (`\0`).
//! - A division by zero is null and not an error or infinity, so a condition
//!   that compares it is `false`. So is what would be `NaN`.
//! - Integers are calculated with 64 bits. A result that is too large for its
//!   type is only an error when it is returned.
//! - Calculations with `f32` are as exact as with `f64`, also after
//!   `cast::<f32>()`. Compare the results with `lt` or `gt`, not with `eq`.
//!
//! ## SQL of your own
//!
//! - A script with several statements stops at the first one that fails. What
//!   ran before stays, so start a transaction if it must not.
//! - A connection whose settings the SQL may have changed, for example with
//!   `PRAGMA`, `ATTACH` or a temporary table, isn't reused after it is closed.
//!   To keep them, open the connection yourself with `open_connection_async`.
//! - `execute_sql_async` returns 0 for statements other than `INSERT`,
//!   `UPDATE` and `DELETE`, where .NET returns -1.
//!
//! ## Migrations
//!
//! SQLite can only add, rename and drop columns. For every other change of a
//! table, such as [`alter_column`](migrations::MigrationBuilder::alter_column)
//! or [`add_foreign_key`](migrations::MigrationBuilder::add_foreign_key), a
//! migration makes a new table, copies the rows and deletes the old table.
//!
//! - The new table has what the migrations describe. Triggers, and columns that
//!   were added with [`sql`](migrations::MigrationBuilder::sql), are lost: make
//!   them again after the change.
//! - Changes that follow each other share one new table.
//! - Foreign keys aren't enforced meanwhile. At the end, the migration fails if
//!   it leaves more rows without their parent than there were before.
//! - It needs a transaction of its own, so it is an error in one that the
//!   application has started.
//! - If the application is killed while it migrates, SQLite reverts what it
//!   did. Only a migration with a `sql(...).suppress_transaction()` can leave a
//!   row in the table `__EFMigrationsLock`, which has to be deleted then.
//!
//! ## Several connections
//!
//! - One connection writes at a time. Others wait for it, up to the
//!   `Default Timeout` of the connection string (30 seconds).
//! - `ensure_created_async` turns on write-ahead logging for a new database,
//!   so reading and writing don't wait for each other.
//! - Every connection has its own thread, and closed connections are reused.
//!   Waiting for the disk or for a lock doesn't block the async runtime.
//!
//! ## Differences from .NET
//!
//! - Canceling the token stops a query that is running, and a wait for a
//!   lock. .NET only looks at it before.
//! - A generated integer in a composite key, or with a column type other than
//!   `INTEGER`, is an error.
//! - `"name"` is always an identifier. SQLite otherwise reads it as a text if
//!   there is no such column, also in triggers.
//! - Deleting a database in memory that another connection shares drops its
//!   tables.
//! - Not implemented yet: `|DataDirectory|` in the connection string,
//!   encryption, and what the core lacks. See `ROADMAP.md`.
//!
//! ## The SQLite library
//!
//! Compiling it needs a C compiler. Without the default feature `bundled`, the
//! library of the system is used, which must be version 3.35 or later.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod connection;
mod connection_string;
mod exception;
mod migrations_sql;
mod pool;
mod provider;
mod query;
mod raw_sql;
mod reader;
mod value;
mod worker;

use std::sync::Arc;
use std::time::Duration;

use rustnet_entity_framework_core::{DbContextOptionsBuilder, EntityFrameworkServiceCollectionExtensions, IDbContext};
use rustnet_entity_framework_core_relational::{RelationalDatabaseProvider, RelationalOptions};
use rustnet_extensions_dependency_injection_abstractions::ServiceCollection;

pub use connection::SqliteConnection;
pub use connection_string::{SqliteCacheMode, SqliteConnectionStringBuilder, SqliteOpenMode};
pub use exception::SqliteExceptionExtensions;
pub use migrations_sql::SqliteMigrationBuilderExtensions;
pub use rustnet_entity_framework_core_relational::migrations;
pub use rustnet_entity_framework_core_relational::{RelationalDatabaseFacadeExtensions, RelationalQueryableExtensions};

use migrations::{MigrationsAssembly, TableName};
use provider::{Source, SqliteProvider};

/// `SqliteDbContextOptionsBuilder`
#[derive(Debug, Default)]
pub struct SqliteDbContextOptionsBuilder {
    options: RelationalOptions,
}

impl SqliteDbContextOptionsBuilder {
    /// `CommandTimeout(seconds)`: how long a statement waits for another
    /// connection that has locked the database; 0 for no limit. The default
    /// is the one of the connection string.
    pub fn command_timeout(&mut self, seconds: u32) -> &mut Self {
        self.options.command_timeout = Some(Duration::from_secs(seconds.into()));
        self
    }

    /// `MaxBatchSize(size)`: how many statements of a save are sent to the
    /// connection's thread at once. A save looks for cancellation of its
    /// token between statements in any case.
    pub fn max_batch_size(&mut self, size: usize) -> &mut Self {
        self.options.max_batch_size = Some(size);
        self
    }

    /// `MigrationsAssembly(name)`: a function that returns the
    /// [`migrations`] of the context. It is only called when
    /// they are needed.
    pub fn migrations_assembly(&mut self, migrations: MigrationsAssembly) -> &mut Self {
        self.options.migrations_assembly = Some(migrations);
        self
    }

    /// `MigrationsHistoryTable(name)`: the table that lists the applied
    /// migrations, instead of `__EFMigrationsHistory`.
    pub fn migrations_history_table(&mut self, name: impl Into<TableName>) -> &mut Self {
        self.options.migrations_history_table = Some(name.into());
        self
    }
}

/// `SqliteDbContextOptionsBuilderExtensions`: `use_sqlite`.
pub trait SqliteDbContextOptionsExtensions {
    /// `UseSqlite(connectionString)`, for example `Data Source=blogs.db`. See
    /// [`SqliteConnectionStringBuilder`] for the other keywords. A mistake in
    /// it is an error of the context's `new`.
    fn use_sqlite(&mut self, connection_string: impl Into<String>) -> &mut Self {
        self.use_sqlite_with(connection_string, |options| options)
    }

    /// `UseSqlite(connectionString, options => ...)`
    fn use_sqlite_with(
        &mut self,
        connection_string: impl Into<String>,
        configure: impl FnOnce(&mut SqliteDbContextOptionsBuilder) -> &mut SqliteDbContextOptionsBuilder,
    ) -> &mut Self;

    /// `UseSqlite(connection)`: all contexts use this connection. One that is
    /// open stays open, so a database in memory lives on; see
    /// [`SqliteConnection`].
    fn use_sqlite_connection(&mut self, connection: &SqliteConnection) -> &mut Self {
        self.use_sqlite_connection_with(connection, |options| options)
    }

    /// `UseSqlite(connection, options => ...)`
    fn use_sqlite_connection_with(
        &mut self,
        connection: &SqliteConnection,
        configure: impl FnOnce(&mut SqliteDbContextOptionsBuilder) -> &mut SqliteDbContextOptionsBuilder,
    ) -> &mut Self;
}

fn use_source(
    builder: &mut DbContextOptionsBuilder,
    source: Source,
    configure: impl FnOnce(&mut SqliteDbContextOptionsBuilder) -> &mut SqliteDbContextOptionsBuilder,
) -> &mut DbContextOptionsBuilder {
    let mut options = SqliteDbContextOptionsBuilder::default();
    configure(&mut options);
    let provider = Arc::new(SqliteProvider { source });
    builder.use_provider(Arc::new(RelationalDatabaseProvider::new(provider, options.options)))
}

impl SqliteDbContextOptionsExtensions for DbContextOptionsBuilder {
    fn use_sqlite_with(
        &mut self,
        connection_string: impl Into<String>,
        configure: impl FnOnce(&mut SqliteDbContextOptionsBuilder) -> &mut SqliteDbContextOptionsBuilder,
    ) -> &mut Self {
        use_source(self, Source::from_connection_string(connection_string.into()), configure)
    }

    fn use_sqlite_connection_with(
        &mut self,
        connection: &SqliteConnection,
        configure: impl FnOnce(&mut SqliteDbContextOptionsBuilder) -> &mut SqliteDbContextOptionsBuilder,
    ) -> &mut Self {
        use_source(self, Source::Connection(connection.clone()), configure)
    }
}

/// `SqliteServiceCollectionExtensions`
pub trait SqliteServiceCollectionExtensions {
    /// `AddSqlite<TContext>(connectionString)`: short for `add_db_context`
    /// with `use_sqlite`.
    fn add_sqlite<TContext: IDbContext>(&mut self, connection_string: impl Into<String>) -> &mut Self;
}

impl SqliteServiceCollectionExtensions for ServiceCollection {
    fn add_sqlite<TContext: IDbContext>(&mut self, connection_string: impl Into<String>) -> &mut Self {
        let connection_string = connection_string.into();
        self.add_db_context::<TContext>(move |options| options.use_sqlite(connection_string.as_str()))
    }
}
