//! Entity Framework Core with a SQLite database: the SQL in the log, a
//! relationship, a transaction, projections with a join and groups, and an
//! error of the database.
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
    posts: Collection<Post>,
}

/// `class Post { ... public int BlogId { get; set; } public Blog Blog { get; set; } }`
#[derive(Debug, Entity, Default)]
struct Post {
    post_id: i32,
    title: String,
    blog_id: i32,
    blog: Reference<Blog>,
}

/// `class BloggingContext : DbContext`
#[derive(DbContext)]
struct BloggingContext {
    context: DbContext,
    blogs: DbSet<Blog>,
    posts: DbSet<Post>,
}

/// `record BlogSummary(string Url, int Posts, string? LastTitle)`
#[derive(Projection)]
struct BlogSummary {
    url: String,
    posts: i32,
    last_title: Option<String>,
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
    let posts = ["Hello", "Goodbye"].map(|title| Post { title: title.into(), ..Default::default() }).into();
    let blog = Blog { url: "https://a.example".into(), created: DateTime::now(), posts, ..Default::default() };
    let blog = db.blogs.add(blog)?.entity();
    db.save_changes_async().await?; // INSERT ... RETURNING "blog_id", then the posts
    blog.write().url = "https://b.example".into();
    db.save_changes_async().await?; // UPDATE of one column
    transaction.commit_async().await?; // without this, both are rolled back

    let other_scope = provider.create_scope();
    let other = other_scope.service_provider().get_required_service::<BloggingContext>()?;
    // other.Blogs.Include(b => b.Posts).OrderBy(b => b.Url)
    for blog in &other.blogs.include(|b| b.posts).order_by(|b| b.url).to_list_async().await? {
        println!("{} has {} posts:", blog.read().url, blog.read().posts.len());
        for post in &blog.read().posts {
            println!("- {}", post.read().title);
        }
    }

    // from p in other.Posts group p by p.BlogId into g
    // select new { g.Key, Count = g.Count(), Last = g.Max(p => p.Title) }
    let groups = other.posts.group_by(|p| p.blog_id).select(|g| (g.key, g.count(), g.max(|p| p.title)));
    let summaries = other.blogs.left_join(
        &groups,
        |b| b.blog_id,
        |(blog_id, ..)| blog_id,
        |b, g| BlogSummaryProjection {
            url: b.url,
            posts: g.map(|(_, count, _)| count).get_value_or_default(0),
            last_title: g.map(|(.., title)| title),
        },
    );
    for summary in &summaries.order_by_descending(|s| s.posts).to_list_async().await? {
        println!("{}: {} posts, the last is {:?}", summary.url, summary.posts, summary.last_title);
    }

    // other.Posts.Where(...).ExecuteUpdateAsync(s => s.SetProperty(p => p.Title, p => p.Title + "!"))
    let greetings = other.posts.where_(|p| p.title.starts_with("Hel"));
    let count = greetings.execute_update_async(|s| s.set_property_with(|p| p.title, |p| p.title + "!")).await?;
    println!("Changed {count} post with one UPDATE");

    // SQL of your own. The value is a parameter, and not a part of the SQL.
    let letter = "G%";
    let titles =
        other.database().sql_query::<String>(sql!("SELECT title AS value FROM posts WHERE title LIKE {letter}"));
    let mut titles = titles.as_async_enumerable(); // await foreach
    while let Some(title) = titles.next_async().await {
        println!("Starts with a G: {}", title?);
    }

    // Moves a post to a new blog, and deletes the old blog with its other post.
    let moved = other.posts.first_where_async(|p| p.title.eq("Hello!")).await?;
    let new_blog = other.blogs.add(Blog { url: "https://c.example".into(), ..Default::default() })?.entity();
    moved.write().blog = (&new_blog).into();
    let id = blog.read().blog_id;
    let old_blog = other.blogs.find_async(id).await?.expect("saved above");
    other.blogs.remove(&old_blog)?;
    other.save_changes_async().await?;
    println!("{} post is left, in blog {}", other.posts.count_async().await?, moved.read().blog_id);

    // The key exists already. This context hasn't read the blog, so only the
    // database can tell.
    let third_scope = provider.create_scope();
    let third = third_scope.service_provider().get_required_service::<BloggingContext>()?;
    third.blogs.add(Blog { blog_id: new_blog.read().blog_id, ..Default::default() })?;
    if let Err(ex) = third.save_changes_async().await {
        let inner = ex.inner_exception().expect("the error of the database");
        println!("{} (error {:?})", inner.message(), inner.sqlite_error_code());
    }

    db.database().ensure_deleted_async().await?;
    Ok(())
}
