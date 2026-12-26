//! # rustnet-entity-framework-core-in-memory
//!
//! `Microsoft.EntityFrameworkCore.InMemory` for Rust: a database provider
//! that keeps its tables in the memory of the process. It is meant for tests
//! and examples.
//!
//! ```
//! use rustnet_entity_framework_core::*;
//! use rustnet_entity_framework_core_in_memory::*;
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
//! let options = DbContextOptionsBuilder::new().use_in_memory_database("blogs").options();
//!
//! let context = BloggingContext::new(options)?;
//! let blog = context.blogs.add(Blog { url: "https://a.example".into(), ..Default::default() })?.entity();
//! context.save_changes_async().await?;
//! assert_eq!(blog.read().blog_id, 1);
//!
//! blog.write().url = "https://b.example".into();
//! assert_eq!(context.save_changes_async().await?, 1);
//! # Ok(()) }
//! ```
//!
//! Contexts share a database when they use the same name. It lives until the
//! process ends or `context.database().ensure_deleted_async()` is called, so
//! give every test a name of its own, or an [`InMemoryDatabaseRoot`].
//!
//! ## Differences from .NET
//!
//! - Saving is atomic: when one change fails, none is written. .NET keeps the
//!   ones before it.
//! - A `#[timestamp]` changes on every write, so tests see concurrency
//!   conflicts. .NET leaves it alone.
//! - A `#[database_generated(computed)]` property that isn't a concurrency
//!   token keeps the value it is added with: there is no SQL to compute it.
//! - Texts are compared and sorted by the numbers of their characters, as
//!   databases do, and not by the rules of the current culture.
//! - A method of a text or date that is null returns null, or `false`, as in
//!   SQL. In .NET it throws a `NullReferenceException`.
//! - Calculations that overflow are errors.
//! - SQL of your own can't run, as in .NET, but
//!   [`execute_update_async`](rustnet_entity_framework_core::Queryable::execute_update_async)
//!   and `execute_delete_async` work here.
//! - The table of a keyless entity type or view is always empty.
//! - `begin_transaction_async` is an error, as it is in .NET by default. There is
//!   no way to have it ignored.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod database;
mod query;
mod store;

use std::sync::Arc;

use rustnet_entity_framework_core::DbContextOptionsBuilder;

use crate::database::InMemoryDatabaseProvider;
pub use crate::store::InMemoryDatabaseRoot;

/// `InMemoryDbContextOptionsExtensions`: `use_in_memory_database`.
pub trait InMemoryDbContextOptionsExtensions {
    /// `UseInMemoryDatabase(databaseName)`: contexts with the same name share
    /// their data.
    fn use_in_memory_database(&mut self, database_name: impl Into<String>) -> &mut Self {
        self.use_in_memory_database_with(database_name, |options| options)
    }

    /// `UseInMemoryDatabase(databaseName, options => ...)`
    ///
    /// ```
    /// use rustnet_entity_framework_core::DbContextOptionsBuilder;
    /// use rustnet_entity_framework_core_in_memory::*;
    ///
    /// let root = InMemoryDatabaseRoot::new();
    /// let mut options = DbContextOptionsBuilder::new();
    /// options.use_in_memory_database_with("blogs", |memory| memory.database_root(&root).enable_null_checks(false));
    /// ```
    fn use_in_memory_database_with(
        &mut self,
        database_name: impl Into<String>,
        configure: impl FnOnce(&mut InMemoryDbContextOptionsBuilder) -> &mut InMemoryDbContextOptionsBuilder,
    ) -> &mut Self;
}

impl InMemoryDbContextOptionsExtensions for DbContextOptionsBuilder {
    fn use_in_memory_database_with(
        &mut self,
        database_name: impl Into<String>,
        configure: impl FnOnce(&mut InMemoryDbContextOptionsBuilder) -> &mut InMemoryDbContextOptionsBuilder,
    ) -> &mut Self {
        let mut options = InMemoryDbContextOptionsBuilder { root: None, null_checks: true };
        configure(&mut options);
        let root = options.root.unwrap_or_else(InMemoryDatabaseRoot::shared);
        self.use_provider(Arc::new(InMemoryDatabaseProvider {
            store: root.store(database_name.into()),
            null_checks: options.null_checks,
        }))
    }
}

/// `InMemoryDbContextOptionsBuilder`
#[derive(Debug)]
pub struct InMemoryDbContextOptionsBuilder {
    root: Option<InMemoryDatabaseRoot>,
    null_checks: bool,
}

impl InMemoryDbContextOptionsBuilder {
    /// The `databaseRoot` parameter of `UseInMemoryDatabase`: where the
    /// database lives. By default, all databases of the process live
    /// together.
    pub fn database_root(&mut self, root: &InMemoryDatabaseRoot) -> &mut Self {
        self.root = Some(root.clone());
        self
    }

    /// `EnableNullChecks(enabled)`: whether saving fails when a required
    /// property is `None`. On by default.
    pub fn enable_null_checks(&mut self, enabled: bool) -> &mut Self {
        self.null_checks = enabled;
        self
    }
}
