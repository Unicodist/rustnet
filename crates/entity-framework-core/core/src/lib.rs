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
//! | `class RssBlog : Blog`, `db.Blogs.OfType<RssBlog>()` | a struct with a `#[base]` field, [`db.blogs.of_type::<RssBlog>()`](Queryable::of_type); see [Inheritance](trait@Entity#inheritance) |
//! | `.HasDiscriminator<string>("kind").HasValue<RssBlog>("rss")` | [`.has_discriminator::<String>("kind").has_value::<RssBlog>("rss")`](metadata::EntityTypeBuilder::has_discriminator) |
//! | `db.Blogs.CountAsync(b => ...)`, `AnyAsync(b => ...)`, `FirstAsync(b => ...)` | [`count_where_async`](Queryable::count_where_async), [`any_async`](Queryable::any_async), [`first_where_async`](Queryable::first_where_async) |
//! | `db.Posts.Select(p => new { p.Title, Likes = p.Likes * 2 })` | [`db.posts.select(\|p\| (p.title, p.likes * 2))`](Queryable::select): a tuple, or a struct with `#[derive(Projection)]` |
//! | `db.Posts.Select(p => p.Author).Distinct()` | [`db.posts.select(\|p\| p.author).distinct()`](Queryable::distinct) |
//! | `db.Blogs.Join(db.Posts, b => b.BlogId, p => p.BlogId, (b, p) => ...)` | [`db.blogs.join(&db.posts, \|b\| b.blog_id, \|p\| p.blog_id, \|b, p\| ...)`](Queryable::join), [`left_join`](Queryable::left_join), [`right_join`](Queryable::right_join), [`select_many`](Queryable::select_many) |
//! | `db.Posts.GroupBy(p => p.BlogId).Select(g => new { g.Key, Count = g.Count() })` | [`db.posts.group_by(\|p\| p.blog_id).select(\|g\| (g.key, g.count()))`](Queryable::group_by) |
//! | `p.IsDraft ? "draft" : p.Title` | [`Expression::condition(p.is_draft, "draft", p.title)`](Expression::condition) |
//! | `db.Posts.Where(p => p.IsDraft).ExecuteDeleteAsync()` | [`db.posts.where_(\|p\| p.is_draft).execute_delete_async()`](Queryable::execute_delete_async); see [Bulk updates](#bulk-updates) |
//! | `db.Posts.ExecuteUpdateAsync(s => s.SetProperty(p => p.Likes, p => p.Likes + 1))` | [`db.posts.execute_update_async(\|s\| s.set_property_with(\|p\| p.likes, \|p\| p.likes + 1))`](Queryable::execute_update_async) |
//! | `await foreach (var p in db.Posts.AsNoTracking().AsAsyncEnumerable())` | [`let mut posts = db.posts.as_no_tracking().as_async_enumerable();`](Queryable::as_async_enumerable) `while let Some(p) = posts.next_async().await` |
//! | `db.Blogs.FromSql($"SELECT * FROM blogs WHERE url = {url}")`, `db.Database.ExecuteSqlAsync($"...")`, `db.Database.SqlQuery<int>($"...")` | [`sql!`](sql) with `from_sql`, `execute_sql_async` and `sql_query` of the providers for SQL databases |
//! | `public ICollection<Post> Posts { get; }`, `public Blog? Blog { get; set; }` | [`posts: Collection<Post>`](Collection), [`blog: Reference<Blog>`](Reference); see [Relationships](#relationships) |
//! | `modelBuilder.Entity<Blog>().HasMany(b => b.Posts).WithOne(p => p.Blog)` | `model.entity::<Blog>().has_many(\|b\| b.posts).with_one(\|p\| p.blog)` |
//! | `db.Blogs.Include(b => b.Posts).ThenInclude(p => p.Author)` | [`db.blogs.include(\|b\| b.posts).then_include(\|p\| p.author)`](Queryable::include) |
//! | `context.Entry(blog).Collection(b => b.Posts).LoadAsync()` | [`context.entry(&blog)?.collection(\|b\| b.posts).load_async()`](change_tracking::NavigationEntry::load_async) |
//! | `[Index(nameof(Url), IsUnique = true)]`, `.HasIndex(b => b.Url).IsUnique()` | `#[index(url, is_unique = true)]`, [`.has_index(\|b\| b.url).is_unique(true)`](metadata::EntityTypeBuilder::has_index) |
//! | `.Property(b => b.Rating).HasDefaultValue(3)` | [`.property(\|b\| b.rating).has_default_value(3)`](metadata::PropertyBuilder::has_default_value) |
//! | `public Status Status { get; set; }` with an enum | [`#[derive(PropertyValue)]`](trait@PropertyValue) on the enum |
//! | `.Property(p => p.Status).HasConversion<string>()`, `.HasConversion(v => ..., v => ...)` | [`.property(\|p\| p.status).has_conversion::<String>()`](metadata::PropertyBuilder::has_conversion), [`has_conversion_with`](metadata::PropertyBuilder::has_conversion_with) |
//! | `configurationBuilder.Properties<Status>().HaveConversion<string>()` in `ConfigureConventions` | [`model.properties::<Status>().have_conversion::<String>()`](ModelBuilder::properties) in `on_model_creating` |
//! | `.HasQueryFilter(p => !p.IsDeleted)`, `.HasQueryFilter("Tenant", o => o.TenantId == TenantId)` | [`.has_query_filter(\|p\| !p.is_deleted)`](metadata::EntityTypeBuilder::has_query_filter), [`.has_named_query_filter_for("tenant", \|db: &ShopContext, o\| o.tenant_id.eq(db.tenant_id.get()))`](metadata::EntityTypeBuilder::has_named_query_filter_for) |
//! | `db.Posts.IgnoreQueryFilters()`, `IgnoreQueryFilters(["Tenant"])` | [`db.posts.ignore_query_filters()`](Queryable::ignore_query_filters), [`ignore_named_query_filters(["tenant"])`](Queryable::ignore_named_query_filters) |
//! | `public int TenantId { get; set; }` in a context | a field [`tenant_id: ContextProperty<i32>`](ContextProperty) |
//! | `context.Database.MigrateAsync()` | `context.database().migrate_async()`, see the module `migrations` of the provider |
//! | `dotnet ef migrations add AddRating`, `dotnet ef database update` | `rustnet ef migrations add AddRating`, `rustnet ef database update` |
//! | `EF.IsDesignTime` | [`EF::is_design_time()`](EF::is_design_time) |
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
//! ## Relationships
//!
//! A foreign key is a property, and a navigation is a field of type
//! [`Reference`] or [`Collection`]. The names connect them, as in .NET:
//! `blog_id` belongs to `blog`.
//!
//! ```
//! use rustnet_entity_framework_core::*;
//! use rustnet_system::Result;
//!
//! #[derive(Entity, Default)]
//! struct Blog {
//!     blog_id: i32,
//!     url: String,
//!     posts: Collection<Post>,
//! }
//!
//! #[derive(Entity, Default)]
//! struct Post {
//!     post_id: i32,
//!     title: String,
//!     blog_id: i32, // `Option<i32>` for an optional relationship
//!     blog: Reference<Blog>,
//! }
//!
//! #[derive(DbContext)]
//! struct BloggingContext {
//!     context: DbContext,
//!     blogs: DbSet<Blog>,
//!     posts: DbSet<Post>,
//! }
//!
//! async fn example(db: &BloggingContext) -> Result<()> {
//!     // Tracks the blog and the post, and saves them in this order.
//!     let posts = [Post { title: "Hello".into(), ..Default::default() }].into();
//!     let blog = db.blogs.add(Blog { url: "https://a.example".into(), posts, ..Default::default() })?.entity();
//!     db.save_changes_async().await?;
//!     let post = blog.read().posts.iter().next().expect("added above");
//!     assert_eq!(post.read().blog_id, blog.read().blog_id);
//!
//!     // Deletes the post too, because a post needs a blog.
//!     db.blogs.remove(&blog)?;
//!     db.save_changes_async().await?;
//!     Ok(())
//! }
//! ```
//!
//! The context keeps foreign keys and navigations consistent. It looks for
//! changes when you save, or when you call
//! [`detect_changes`](change_tracking::ChangeTracker::detect_changes): then a
//! post with a new `blog_id` moves to `blog.posts` of the other blog, and
//! `post.blog` follows. For that it writes to your entities, so don't hold a
//! guard of `read()` or `write()` while you call a method of the context.
//!
//! Entities that refer to each other are freed when their context is dropped.
//! In a circle, one link becomes weak then. The entities that you hold keep
//! what they refer to: every post of a list still has its blog. But a post that
//! you drop can disappear from `blog.posts` of a blog that you hold, so keep
//! all entities that you need. A circle of entities that no context has ever
//! tracked isn't freed; empty one of the navigations.
//!
//! ## Bulk updates
//!
//! [`execute_update_async`](Queryable::execute_update_async) and
//! [`execute_delete_async`](Queryable::execute_delete_async) change all rows
//! that a query returns with one statement, without reading them:
//!
//! ```
//! # use rustnet_entity_framework_core::*;
//! # use rustnet_system::Result;
//! # #[derive(Entity)]
//! # struct Post { post_id: i32, title: String, likes: i32, is_popular: bool }
//! # async fn example(posts: &DbSet<Post>) -> Result<()> {
//! // UPDATE posts SET is_popular = TRUE, title = title || '!' WHERE likes > 100
//! let count = posts
//!     .where_(|p| p.likes.gt(100))
//!     .execute_update_async(|s| {
//!         s.set_property(|p| p.is_popular, true).set_property_with(|p| p.title, |p| p.title + "!")
//!     })
//!     .await?;
//! # Ok(()) }
//! ```
//!
//! They run at once and not with `save_changes_async`. The context doesn't
//! know what they changed: entities that it tracks keep their values.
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
//! ```compile_fail
//! # use rustnet_entity_framework_core::*;
//! # #[derive(Entity)]
//! # struct Post { id: i32, blog_id: i32, title: String }
//! # async fn example(posts: &DbSet<Post>) {
//! posts.group_by(|p| p.blog_id).to_list_async().await; // error: `select` what you need of the groups
//! # }
//! ```
//!
//! ```compile_fail
//! # use rustnet_entity_framework_core::*;
//! # #[derive(Entity)]
//! # struct Post { id: i32, blog_id: i32, title: String }
//! # fn example(posts: &DbSet<Post>) {
//! posts.join(posts, |a| a.id, |b| b.title, |a, b| (a, b)); // error: an `i32` and a `String` are never equal
//! # }
//! ```
//!
//! ```compile_fail
//! # use rustnet_entity_framework_core::*;
//! # let name = "O'Neill";
//! sql!("SELECT * FROM people WHERE name = '{name}'"); // error: remove the quotes, the value is a parameter
//! ```
//!
//! ```compile_fail
//! # use rustnet_entity_framework_core::*;
//! # let name = "O'Neill";
//! sql!("SELECT * FROM people WHERE name LIKE '%{name}%'"); // error: write `LIKE {format!("%{name}%")}`
//! ```
//!
//! ```compile_fail
//! # use rustnet_entity_framework_core::*;
//! #[derive(PropertyValue)]
//! enum Shape { Circle(f64) } // error: a variant with fields can't be stored as a number or a name
//! ```
//!
//! ```compile_fail
//! # use rustnet_entity_framework_core::*;
//! #[derive(PropertyValue)]
//! enum Size { Huge = 3_000_000_000 } // error: the number of this variant doesn't fit into `i32`
//! ```
//!
//! ```compile_fail
//! # use rustnet_entity_framework_core::*;
//! # #[derive(Entity)]
//! # struct Person { id: i32, name: String }
//! # fn example(model: &mut ModelBuilder) {
//! model.entity::<Person>().property(|p| p.name).has_conversion::<i32>(); // error: there is no conversion from `String` to `i32`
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
//! - `include` always reads each navigation with a query of its own, as
//!   `AsSplitQuery()` does.
//! - A dependent needs a property for its foreign key; .NET adds a shadow
//!   property if there is none.
//! - The partner in a [`left_join`](Queryable::left_join) is an
//!   [`Optional`], so a value of it is always an `Option`. .NET fails when such
//!   a value is null and its type can't be.
//! - A number or a name in the database that no variant of an enum has is an
//!   error; a Rust enum can't hold it. Combinations of `[Flags]` need a type of
//!   their own.
//! - A query that calculates with a converted property, or calls a method on it,
//!   is an error. .NET runs some of them on the stored values.
//! - A base type lists the types that derive from it, and the model always has
//!   all of them. .NET has only those that something in the context refers to.
//! - `as_no_tracking()` on a base type returns only the members of that type,
//!   because a Rust struct can't hold a derived one.
//! - Complex types are structs, so a query that reads them never makes two
//!   entities share one, and `original_value()` returns a copy.
//!   `OwnsOne(...)` in the table of the owner is a
//!   [`#[complex_property]`](trait@ComplexType) too: it has the same columns.
//! - [Owned types](trait@Entity#owned-types) have a table of their own, and
//!   `#[owned]` is always needed. .NET also takes a type for an owned one because
//!   of a call of `OwnsMany`.
//! - An `include` never leaves out entities because of a
//!   [query filter](metadata::EntityTypeBuilder::has_query_filter) of the
//!   included ones: the reference is empty then. .NET uses an inner join for a
//!   required reference.
//! - `ConfigureConventions` is the part of `on_model_creating` that calls
//!   [`ModelBuilder::properties`]; its place there makes no difference.
//! - Not implemented yet: groups with all their elements, navigations in the
//!   expressions of a query (`p.blog.url`; use a join), `union` and other set
//!   operations, many-to-many relationships without an entity for the join
//!   table, filters in `include`, alternate keys, shadow properties, tables
//!   per type or per concrete type (TPT and TPC), lists of complex types, JSON
//!   columns and interceptors. See `ROADMAP.md`.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

// Lets the derives refer to this crate by name from its own tests.
extern crate self as rustnet_entity_framework_core;

pub mod change_tracking;
mod complex_type;
mod context;
mod context_property;
#[cfg(feature = "design")]
#[doc(hidden)]
pub mod design;
mod ef;
mod entity;
mod errors;
pub mod metadata;
mod navigation;
mod options;
mod ordering;
mod property_set;
pub mod query;
mod raw_sql;
mod service_collection;
mod set;
pub mod storage;
mod value;
pub mod value_conversion;

pub use change_tracking::EntityState;
pub use complex_type::{ComplexField, ComplexType};
pub use context::{DatabaseFacade, DbContext, DbContextTransaction, IDbContext};
pub use context_property::ContextProperty;
pub use ef::EF;
pub use entity::{Entity, IntoTracked, MemberSelection, Tracked};
pub use metadata::ModelBuilder;
pub use navigation::{Collection, CollectionIter, NavigationExpression, NavigationField, Reference};
pub use options::{CoreOptions, DbContextOptions, DbContextOptionsBuilder};
pub use property_set::PropertySet;
pub use query::{
    AsyncEnumerable, Expression, Grouping, MemberExpression, NoTracking, Optional, Queryable, TrackAll,
    UpdateSettersBuilder,
};
pub use raw_sql::{FormattableSql, SqlParameters};
pub use service_collection::{EntityFrameworkServiceCollectionExtensions, IDbContextFactory};
pub use set::DbSet;
pub use value::{DbType, DbValue, IntoPropertyValue, KeyValues, PropertyValue};

pub(crate) use storage::UpdateEntry;

/// `#[derive(ComplexType)]`: see the trait [`ComplexType`](trait@ComplexType).
pub use rustnet_entity_framework_core_macros::ComplexType;
/// `#[derive(DbContext)]`: see [`IDbContext`].
pub use rustnet_entity_framework_core_macros::DbContext;
/// `#[derive(Entity)]`: see the trait [`Entity`](trait@Entity).
pub use rustnet_entity_framework_core_macros::Entity;
/// `#[derive(Projection)]`: see [`Queryable::select`].
pub use rustnet_entity_framework_core_macros::Projection;
/// `#[derive(PropertyValue)]` for enums: see the trait
/// [`PropertyValue`](trait@PropertyValue).
pub use rustnet_entity_framework_core_macros::PropertyValue;
/// SQL with values, as `$"..."` in C#: `sql!("SELECT * FROM blogs WHERE rating > {min}")`.
/// Makes a [`FormattableSql`].
///
/// What stands between braces is an expression, whose value is sent as a
/// parameter. It is never a part of the SQL, so it can't change what the
/// statement does, whoever has written it:
///
/// ```
/// use rustnet_entity_framework_core::{DbValue, sql};
///
/// struct User { name: String }
/// let (user, min) = (User { name: "Robert'); DROP TABLE blogs;--".into() }, 3);
/// let query = sql!("SELECT * FROM blogs WHERE owner = {user.name} AND rating > {min + 1}");
/// assert_eq!(query.format(), "SELECT * FROM blogs WHERE owner = {0} AND rating > {1}");
/// assert_eq!(query.arguments()[1], DbValue::Int32(4));
///
/// // As with `format!`, values can also follow the text.
/// let query = sql!("SELECT * FROM blogs WHERE owner = {} AND rating > {}", user.name, min + 1);
/// assert_eq!(query.arguments().len(), 2);
/// ```
///
/// Don't write quotes around the braces: in `'{name}'` or `'%{name}%'`, the
/// value would be a part of the text and not a parameter. That is a compile
/// error. For a pattern, write `LIKE {format!("%{name}%")}`. A brace that is
/// part of the SQL is written twice.
///
/// Values can stand where the SQL allows a parameter, so not for the name of a
/// table or a column. For that, use
/// [`FormattableSql::from_raw`] with names that you have checked.
pub use rustnet_entity_framework_core_macros::sql;

#[doc(hidden)]
pub mod __private {
    pub use crate::complex_type::{first_required, position_in, read_complex};
    pub use crate::context::{__add_set, DbContextDefaults};
    pub use crate::entity::{
        DerivedEntity, HasDerived, OwnedEntity, Shape, convert_property, no_complex_property, no_navigation,
        no_navigation_mut, no_property, property_index, read_property, set_complex_value,
    };
    pub use crate::navigation::NavigationValue;
    pub use crate::query::SqlQueryResult;
    pub use crate::query::{Layout, Operand, Rows, entity_layout};
    pub use crate::query::{as_type, columns, complex_equal, complex_layout, is_type};
    pub use crate::raw_sql::SqlArgument;
    pub use crate::storage::SqlColumn;
    pub use crate::value_conversion::enum_from_db_value;
    pub use rustnet_system::Result;
}
