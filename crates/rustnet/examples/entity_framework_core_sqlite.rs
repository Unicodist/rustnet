//! Entity Framework Core with a SQLite database: the SQL in the log, a
//! transaction, and an error of the database.
//!
//! ```csharp
//! var services = new ServiceCollection();
//! services.AddDbContext<BloggingContext>(options => options.UseSqlite("Data Source=blogs.db"));
//! ```
//!
//! Run with `cargo run --example entity_framework_core_sqlite --features efcore-sqlite,logging-console`.

use rustnet::microsoft::entity_framework_core::SqliteExceptionExtensions;
use rustnet::prelude::*;

/// `class Blog { public int BlogId { get; set; } ... }`
#[derive(Debug, Entity, Default)]
struct Blog {
    blog_id: i32,
    url: String,
    created: DateTime,
}

/// `class BloggingContext : DbContext`
#[derive(DbContext)]
struct BloggingContext {
    context: DbContext,
    blogs: DbSet<Blog>,
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let path = std::env::temp_dir().join("rustnet-blogs.db");
    let connection_string = format!("Data Source={}", path.display());
    let mut services = ServiceCollection::new();
    services
        .add_logging(|logging| logging.add_console().set_minimum_level(LogLevel::Information))
        .add_db_context::<BloggingContext>(move |options| options.use_sqlite(connection_string.as_str()));
    let provider = services.build_service_provider()?;
    let scope = provider.create_scope();
    let db = scope.service_provider().get_required_service::<BloggingContext>()?;

    // Start from an empty database.
    db.database().ensure_deleted_async().await?;
    db.database().ensure_created_async().await?;
    println!("{}", db.database().generate_create_script()?);

    let transaction = db.database().begin_transaction_async().await?;
    let blog = Blog { url: "https://a.example".into(), created: DateTime::now(), ..Default::default() };
    let blog = db.blogs.add(blog)?.entity();
    db.save_changes_async().await?; // INSERT ... RETURNING "blog_id"
    blog.write().url = "https://b.example".into();
    db.save_changes_async().await?; // UPDATE of one column
    transaction.commit_async().await?; // without this, both are rolled back

    let other_scope = provider.create_scope();
    let other = other_scope.service_provider().get_required_service::<BloggingContext>()?;
    for blog in &other.blogs.order_by(|b| b.url).to_list_async().await? {
        println!("{:?}", blog.read());
    }

    // The key exists already. This context hasn't read the blog, so only the
    // database can tell.
    let third_scope = provider.create_scope();
    let third = third_scope.service_provider().get_required_service::<BloggingContext>()?;
    third.blogs.add(Blog { blog_id: blog.read().blog_id, ..Default::default() })?;
    if let Err(ex) = third.save_changes_async().await {
        let inner = ex.inner_exception().expect("the error of the database");
        println!("{} (error {:?})", inner.message(), inner.sqlite_error_code());
    }

    db.database().ensure_deleted_async().await?;
    Ok(())
}
