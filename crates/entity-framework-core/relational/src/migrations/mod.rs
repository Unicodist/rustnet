//! `Microsoft.EntityFrameworkCore.Migrations`: changes the tables of a database
//! step by step, together with the model of the application.
//!
//! A [`Migration`] describes one step, and how to take it back:
//!
//! ```
//! use rustnet_entity_framework_core_relational::migrations::{Migration, MigrationBuilder};
//! use rustnet_system::Result;
//!
//! struct CreateBlogs;
//!
//! impl Migration for CreateBlogs {
//!     fn id(&self) -> &str {
//!         "20261226044700_CreateBlogs"
//!     }
//!
//!     fn up(&self, migration: &mut MigrationBuilder) -> Result<()> {
//!         migration.create_table("blogs", |table| {
//!             table.column::<i32>("blog_id").identity();
//!             table.column::<String>("url");
//!             table.primary_key("PK_blogs", "blog_id");
//!         });
//!         migration.create_index("IX_blogs_url", "blogs", "url").unique();
//!         Ok(())
//!     }
//!
//!     fn down(&self, migration: &mut MigrationBuilder) -> Result<()> {
//!         migration.drop_table("blogs");
//!         Ok(())
//!     }
//! }
//!
//! struct AddRating;
//!
//! impl Migration for AddRating {
//!     fn id(&self) -> &str {
//!         "20270103120000_AddRating"
//!     }
//!
//!     fn up(&self, migration: &mut MigrationBuilder) -> Result<()> {
//!         migration.add_column::<i32>("rating", "blogs").default_value(3);
//!         Ok(())
//!     }
//!
//!     fn down(&self, migration: &mut MigrationBuilder) -> Result<()> {
//!         migration.drop_column("rating", "blogs");
//!         Ok(())
//!     }
//! }
//!
//! /// For the options: `use_sqlite_with(..., |o| o.migrations_assembly(migrations))`
//! fn migrations() -> Vec<Box<dyn Migration>> {
//!     vec![Box::new(CreateBlogs), Box::new(AddRating)]
//! }
//! # assert_eq!(migrations().len(), 2);
//! ```
//!
//! `context.database().migrate_async()` then brings a database up to date: it
//! creates the database if there is none, and applies those that the
//! table `__EFMigrationsHistory` doesn't list. The table is the one of .NET, so
//! an application can go on with a database that EF Core has migrated, if its
//! migrations have the same ids.
//!
//! - Each migration runs in a transaction of its own, together with its row in
//!   the history, so it is applied completely or not at all.
//! - Processes that start at the same time wait for each other, and each
//!   migration is applied once.
//! - Don't change a migration that was applied somewhere: write another one.
//!   Later ones also need it to know the tables: a [`DatabaseModel`] is made of
//!   the operations of all migrations that are applied.
//! - Don't use `ensure_created_async` for the same database, which creates the
//!   tables without a history.
//!
//! # Generating migrations
//!
//! `rustnet ef`, like `dotnet ef`, writes migrations from the changes of the
//! model. After a change of an entity or of `on_model_creating`:
//!
//! ```sh
//! rustnet ef migrations add AddRating   # writes src/migrations/m..._add_rating.rs
//! rustnet ef database update            # or migrate_async() when the application starts
//! ```
//!
//! The first time, it also writes `src/migrations/mod.rs` with a function `all`
//! and says how to use it: `mod migrations;` in `main.rs`, and
//! `migrations_assembly(migrations::all)` in the options.
//!
//! - The command builds the application with the feature `efcore-design` of
//!   rustnet and starts it. The application ends when it builds its service
//!   provider, or creates a context without one, so nothing after that runs.
//!   `EF::is_design_time()` is true in what runs before.
//! - There is no snapshot of the model, as in .NET: the last state is what all
//!   migrations together make. So branches with migrations merge without a
//!   conflict in a snapshot. It also means that a table, column or index
//!   that a migration makes by hand and that the model doesn't have is dropped by
//!   the next one. Make it with `sql(...)` to keep it, or add it to the
//!   model. Check and unique constraints, computed columns, collations and
//!   `on_update` aren't part of the model, so they stay as they are.
//! - Read a new migration before you apply it. A property with another name may
//!   be a renamed column or a new one; the command decides by its definition
//!   and says what it takes for a renaming.
//! - `rustnet ef migrations has-pending-model-changes` fails if a migration is
//!   missing, for example in continuous integration. `migrate_async` logs a
//!   warning then; .NET throws an exception by default.
//!
//! | .NET | rustnet |
//! |---|---|
//! | `dotnet ef migrations add`, `list`, `remove`, `has-pending-model-changes` | `rustnet ef migrations ...` |
//! | `dotnet ef database update`, `drop` | `rustnet ef database ...` |
//! | `dotnet ef dbcontext info`, `list`, `script` | `rustnet ef dbcontext ...` |
//! | `context.Database.HasPendingModelChanges()` | [`has_pending_model_changes()`](crate::RelationalDatabaseFacadeExtensions::has_pending_model_changes) |
//! | `[Migration("20261226044700_CreateBlogs")]` | [`Migration::id`] |
//! | `options.UseSqlite(..., o => o.MigrationsAssembly("..."))` | `use_sqlite_with(..., \|o\| o.migrations_assembly(migrations))`, with a function that returns them |
//! | `o.MigrationsHistoryTable("history", "web")` | `o.migrations_history_table(TableName::with_schema("history", "web"))` |
//! | `context.Database.MigrateAsync()` | [`migrate_async()`](crate::RelationalDatabaseFacadeExtensions::migrate_async) |
//! | `context.Database.MigrateAsync("CreateBlogs")` | [`migrate_to_async("CreateBlogs")`](crate::RelationalDatabaseFacadeExtensions::migrate_to_async) |
//! | `Migration.InitialDatabase` | [`INITIAL_DATABASE`] |
//! | `GetMigrations()`, `GetAppliedMigrationsAsync()`, `GetPendingMigrationsAsync()` | the same names in snake case |
//! | `migrationBuilder.IsSqlite()` | `migration.is_sqlite()` |

mod builder;
mod database_model;
mod differ;
mod migrator;
mod operations;
mod sql;

use rustnet_system::{Exception, Result};

pub use builder::{
    ColumnBuilder, ColumnNames, CreateIndexBuilder, CreateTableBuilder, ForeignKeyBuilder, MigrationBuilder, SqlBuilder,
};
pub use database_model::DatabaseModel;
pub use differ::{MigrationDifferences, MigrationsModelDiffer};
pub use migrator::MigrationsLock;
pub use operations::{
    DatabaseCheckConstraint, DatabaseColumn, DatabaseForeignKey, DatabaseIndex, DatabaseKey, DatabaseTable,
    MigrationOperation, ReferentialAction, TableName,
};
pub use sql::{MigrationCommand, MigrationScript, MigrationsSqlGenerator};

#[cfg(feature = "design")]
pub(crate) use database_model::mentions_column;
pub(crate) use migrator::Migrator;
#[cfg(feature = "design")]
pub(crate) use migrator::{contains, name, split_id};

/// `Migration.InitialDatabase`: the target for a database without any
/// migration.
pub const INITIAL_DATABASE: &str = "0";

/// `IMigrationsAssembly`: a function that returns the migrations of a context, in
/// any order. .NET finds them by itself in the assembly.
pub type MigrationsAssembly = fn() -> Vec<Box<dyn Migration>>;

/// `Migration`: one step in the history of a database. The
/// [module](self) has an example.
///
/// Both methods must always do the same: they are also called to find out what
/// the tables look like that the migration has made.
pub trait Migration: Send + Sync {
    /// `[Migration(id)]`: the time at which the migration was written, in the
    /// format `yyyyMMddHHmmss`, an underscore and a name. Migrations are applied
    /// in the order of their ids.
    fn id(&self) -> &str;

    /// `Up(migrationBuilder)`: the steps that apply the migration.
    fn up(&self, migration: &mut MigrationBuilder) -> Result<()>;

    /// `Down(migrationBuilder)`: the steps that revert it. Without this method,
    /// reverting it is an error.
    fn down(&self, migration: &mut MigrationBuilder) -> Result<()> {
        let _ = migration;
        // RelationalStrings.MigrationDownMissing
        Err(Exception::not_supported(format!(
            "The 'down' method for the migration '{}' has not been implemented. Both the 'up' and 'down' methods must \
             be implemented to support reverting migrations.",
            self.id()
        )))
    }
}
