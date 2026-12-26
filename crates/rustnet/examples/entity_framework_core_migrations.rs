//! Entity Framework Core migrations: the tables of a database change step by
//! step, and the rows stay.
//!
//! ```csharp
//! await context.Database.MigrateAsync();
//! ```
//!
//! `rustnet ef migrations add <name>` writes such migrations from the model.
//!
//! Run with `cargo run --example entity_framework_core_migrations --features efcore-sqlite,logging-console`.

use rustnet::microsoft::entity_framework_core::migrations::{Migration, MigrationBuilder, ReferentialAction};
use rustnet::prelude::*;

/// `[Index(nameof(Url), IsUnique = true)] class Blog { ... }`
#[derive(Debug, Entity, Default)]
#[index(url, is_unique = true)]
struct Blog {
    blog_id: i32,
    url: String,
    rating: i32,
}

/// `class BloggingContext : DbContext`
#[derive(DbContext)]
struct BloggingContext {
    context: DbContext,
    blogs: DbSet<Blog>,
}

impl BloggingContext {
    fn on_model_creating(model: &mut ModelBuilder) -> Result<()> {
        // modelBuilder.Entity<Blog>().Property(b => b.Rating).HasDefaultValue(3);
        model.entity::<Blog>().property(|b| b.rating).has_default_value(3);
        Ok(())
    }
}

/// `[Migration("20260105090000_CreateBlogs")] class CreateBlogs : Migration`
struct CreateBlogs;

impl Migration for CreateBlogs {
    fn id(&self) -> &str {
        "20260105090000_CreateBlogs"
    }

    fn up(&self, migration: &mut MigrationBuilder) -> Result<()> {
        migration.create_table("blogs", |table| {
            table.column::<i32>("blog_id").identity();
            table.column::<Option<String>>("address");
            table.primary_key("PK_blogs", "blog_id");
        });
        migration.create_table("posts", |table| {
            table.column::<i32>("post_id").identity();
            table.column::<i32>("blog_id");
            table.primary_key("PK_posts", "post_id");
            table
                .foreign_key("FK_posts_blogs_blog_id", "blog_id", "blogs", "blog_id")
                .on_delete(ReferentialAction::Cascade);
        });
        migration.create_index("IX_posts_blog_id", "posts", "blog_id");
        migration.insert_data("blogs", ["blog_id", "address"], [(1, Some("https://a.example")), (2, None)])
    }

    fn down(&self, migration: &mut MigrationBuilder) -> Result<()> {
        migration.drop_table("posts");
        migration.drop_table("blogs");
        Ok(())
    }
}

/// The address gets another name, is required and unique, and there is a rating.
struct AddRating;

impl Migration for AddRating {
    fn id(&self) -> &str {
        "20260212160000_AddRating"
    }

    fn up(&self, migration: &mut MigrationBuilder) -> Result<()> {
        migration.rename_column("address", "blogs", "url");
        // SQLite can't change a column, so this makes a new table with the rows.
        migration.alter_column::<String>("url", "blogs").default_value("https://unknown.example");
        migration.add_column::<i32>("rating", "blogs").default_value(3);
        migration.create_index("IX_blogs_url", "blogs", "url").unique();
        Ok(())
    }

    fn down(&self, migration: &mut MigrationBuilder) -> Result<()> {
        migration.drop_index("IX_blogs_url", "blogs");
        migration.drop_column("rating", "blogs");
        migration.alter_column::<Option<String>>("url", "blogs");
        migration.rename_column("url", "blogs", "address");
        Ok(())
    }
}

/// .NET finds the migrations of an assembly; here, a function returns them.
fn migrations() -> Vec<Box<dyn Migration>> {
    vec![Box::new(CreateBlogs), Box::new(AddRating)]
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let path = std::env::temp_dir().join("rustnet-migrations.db");
    let connection_string = format!("Data Source={}", path.display());
    let mut services = ServiceCollection::new();
    services
        .add_logging(|logging| logging.add_console().set_minimum_level(LogLevel::Information))
        // options.UseSqlite(connectionString, o => o.MigrationsAssembly("Blogging"))
        .add_db_context::<BloggingContext>(move |options| {
            options.use_sqlite_with(connection_string.as_str(), |o| o.migrations_assembly(migrations))
        });
    let provider = services.build_service_provider()?;
    let scope = provider.create_scope();
    let db = scope.service_provider().get_required_service::<BloggingContext>()?;
    db.database().ensure_deleted_async().await?;

    println!("Missing: {:?}", db.database().get_pending_migrations_async().await?);
    // Usually when the application starts. Several of them can do it at the
    // same time; each migration is applied once.
    db.database().migrate_async().await?;
    println!("Applied: {:?}", db.database().get_applied_migrations_async().await?);

    db.blogs.add(Blog { url: "https://b.example".into(), ..Default::default() })?;
    db.save_changes_async().await?;
    for blog in &db.blogs.as_no_tracking().order_by(|b| b.blog_id).to_list_async().await? {
        println!("{blog:?}");
    }

    // Back to an earlier migration, by its name or its id. "0" reverts all.
    db.database().migrate_to_async("CreateBlogs").await?;
    println!("Applied: {:?}", db.database().get_applied_migrations_async().await?);

    db.database().ensure_deleted_async().await?;
    Ok(())
}
