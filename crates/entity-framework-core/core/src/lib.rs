//! # rustnet-entity-framework-core
//!
//! `Microsoft.EntityFrameworkCore` for Rust: an object-relational mapper
//! over plain structs. A context tracks the entities it reads, finds out what
//! changed, and writes it with one call.
//!
//! This crate has no database of its own. Add a provider:
//! `rustnet-entity-framework-core-sqlite`, or
//! `rustnet-entity-framework-core-in-memory` for tests.
//!
//! ```
//! use rustnet_entity_framework_core::*;
//! use rustnet_system::Result;
//!
//! #[derive(Entity, Default)]
//! struct Blog {
//!     blog_id: i32,
//!     url: String,
//!     rating: Option<i32>,
//! }
//!
//! #[derive(DbContext)]
//! struct BloggingContext {
//!     context: DbContext,
//!     blogs: DbSet<Blog>,
//! }
//!
//! async fn rename(db: &BloggingContext, id: i32, url: &str) -> Result<()> {
//!     if let Some(blog) = db.blogs.find_async(id).await? {
//!         blog.write().url = url.to_owned();
//!     }
//!     db.blogs.add(Blog { url: "https://new.example".into(), ..Default::default() })?;
//!     db.save_changes_async().await?; // one UPDATE and one INSERT
//!     Ok(())
//! }
//! ```
//!
//! | .NET | rustnet |
//! |---|---|
//! | `class Blog { ... }` | a struct with [`#[derive(Entity)]`](Entity) |
//! | `class BloggingContext : DbContext` | a struct with a [`DbContext`](struct@DbContext) field and [`#[derive(DbContext)]`](IDbContext) |
//! | `protected override void OnModelCreating(ModelBuilder b)` | `fn on_model_creating(b: &mut ModelBuilder) -> Result<()>` in an `impl` of the context |
//! | `DbSet<Blog>`: `Add`, `Attach`, `Update`, `Remove`, `FindAsync`, `ToListAsync` | [`DbSet<Blog>`](DbSet), same names |
//! | `db.Blogs.Where(b => b.Rating > 3).OrderBy(b => b.Url).ToListAsync()` | `db.blogs.where_(\|b\| b.rating.gt(3)).order_by(\|b\| b.url).to_list_async()`; see [`Queryable`] and [`Expression`] |
//! | `db.Blogs.AsNoTracking()` | [`db.blogs.as_no_tracking()`](Queryable::as_no_tracking), which returns plain `Blog`s |
//! | `db.Blogs.CountAsync(b => ...)`, `AnyAsync(b => ...)`, `FirstAsync(b => ...)` | [`count_where_async`](Queryable::count_where_async), [`any_async`](Queryable::any_async), [`first_where_async`](Queryable::first_where_async) |
//! | `context.SaveChangesAsync()` | [`save_changes_async`](DbContext::save_changes_async) |
//! | `blog.Url = "..."` | `blog.write().url = ...`; see [`Tracked`] |
//! | `context.Entry(blog).Property(b => b.Url).IsModified = true` | `context.entry(&blog)?.property(\|b\| b.url).set_is_modified(true)?` |
//! | `context.ChangeTracker`, `context.Database`, `context.Model` | [`change_tracker()`](DbContext::change_tracker), [`database()`](DbContext::database), [`model()`](DbContext::model) |
//! | `await using var t = await context.Database.BeginTransactionAsync()` | `let t = context.database().begin_transaction_async().await?`, see [`DbContextTransaction`] |
//! | `services.AddDbContext<T>(...)`, `AddDbContextFactory<T>(...)` | [`add_db_context`](EntityFrameworkServiceCollectionExtensions::add_db_context), [`add_db_context_factory`](EntityFrameworkServiceCollectionExtensions::add_db_context_factory) |
//! | `catch (DbUpdateConcurrencyException e) { e.Entries }` | `e.is(&ExceptionKind::DbUpdateConcurrencyException)`, [`context.failed_entries(&e)`](DbContext::failed_entries) |
//!
//! ## Entities are shared
//!
//! In C#, your variable and the change tracker refer to the same object. Here
//! both hold a [`Tracked<T>`](Tracked): `find_async` returns one, and
//! `add(entity)` wraps the entity and gives it back through
//! [`entry.entity()`](change_tracking::EntityEntry::entity). Read it with
//! `blog.read()` and change it with `blog.write()`.
//!
//! ## Mistakes are compile errors
//!
//! ```compile_fail
//! # use rustnet_entity_framework_core::*;
//! struct Address { street: String }
//! #[derive(Entity)]
//! struct Person { id: i32, address: Address } // error: `Address` cannot be stored in a database column
//! ```
//!
//! ```compile_fail
//! # use rustnet_entity_framework_core::*;
//! #[derive(Entity)]
//! struct Person { id: i32, #[column(typename = "text")] name: String } // error: expected `type_name = "..."`
//! ```
//!
//! ```compile_fail
//! # use rustnet_entity_framework_core::*;
//! # #[derive(Entity)]
//! # struct Person { id: i32 }
//! #[derive(DbContext)]
//! struct PeopleContext { people: DbSet<Person> } // error: a context needs a field of type `DbContext`
//! ```
//!
//! ```compile_fail
//! # use rustnet_entity_framework_core::*;
//! # #[derive(Entity)]
//! # struct Person { id: i32, name: String }
//! # fn example(context: &DbContext, person: &Tracked<Person>) -> rustnet_system::Result<()> {
//! context.entry(person)?.property(|p| p.name).set_current_value(7)?; // error: expected `String`
//! # Ok(()) }
//! ```
//!
//! ```compile_fail
//! # use rustnet_entity_framework_core::*;
//! # #[derive(Entity)]
//! # struct Person { id: i32, name: String }
//! # fn example(people: &DbSet<Person>) {
//! people.where_(|p| p.name.gt(3)); // error: `{integer}` can't be compared with a `String` in this query
//! # }
//! ```
//!
//! ## Differences from .NET
//!
//! - Values in a query are sent as parameters, also literals. Only when `is_in`
//!   gets more values than the database allows parameters, they are quoted in
//!   the SQL; logs don't show them unless sensitive data logging is on.
//! - A condition that compares with null is `false` everywhere, as in C#. .NET
//!   lets the null of SQL through in some places, such as `!(b.Rating > 3)`.
//! - Tables and columns are named after the fields as they are: `blogs` and
//!   `blog_id`, not `Blogs` and `BlogId`. For a database made by .NET, use
//!   `#[table("Blogs")]` and `#[column("BlogId")]`.
//! - A field that isn't an `Option` is required. `String` is never null.
//! - Several `#[key]` fields make a composite key; .NET needs `[PrimaryKey]`
//!   or `HasKey` for that.
//! - `Guid` keys are version 7, which are in order of time and so are easier
//!   on indexes than random ones.
//! - Methods that access the database are asynchronous only.
//! - The model is built when the first context is created, not when it is
//!   first used, so mistakes in it are errors of `new`.
//! - Not implemented yet: `select`, joins and grouping, relationships, value converters, shadow properties, inheritance, owned
//!   types, interceptors and migrations. See `ROADMAP.md`.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

// Lets the derives refer to this crate by name from its own tests.
extern crate self as rustnet_entity_framework_core;

pub mod change_tracking;
mod context;
mod entity;
mod errors;
pub mod metadata;
mod options;
mod property_set;
pub mod query;
mod service_collection;
mod set;
pub mod storage;
mod value;

pub use change_tracking::EntityState;
pub use context::{DatabaseFacade, DbContext, DbContextTransaction, IDbContext};
pub use entity::{Entity, MemberSelection, Tracked};
pub use metadata::ModelBuilder;
pub use options::{CoreOptions, DbContextOptions, DbContextOptionsBuilder};
pub use property_set::PropertySet;
pub use query::{Expression, MemberExpression, Queryable};
pub use service_collection::{EntityFrameworkServiceCollectionExtensions, IDbContextFactory};
pub use set::DbSet;
pub use value::{DbType, DbValue, KeyValues, PropertyValue};

pub(crate) use storage::UpdateEntry;

/// `#[derive(DbContext)]`: see [`IDbContext`].
pub use rustnet_entity_framework_core_macros::DbContext;
/// `#[derive(Entity)]`: see the trait [`Entity`](trait@Entity).
pub use rustnet_entity_framework_core_macros::Entity;

#[doc(hidden)]
pub mod __private {
    pub use crate::context::{__add_set, DbContextDefaults};
    pub use crate::entity::{convert_property, read_property};
    pub use rustnet_system::Result;
}
