//! What `rustnet ef` does in an application: a model that changes, on SQLite and
//! on PostgreSQL if there is a server. The migrations in `generated` were
//! written by the generator, and are compiled here. After a change on purpose:
//!
//! ```sh
//! UPDATE_GENERATED=1 cargo test -p rustnet-entity-framework-core-sqlite --features design --test design
//! ```
//!
//! Repeat it for each migration, because each builds on those before.

#![allow(dead_code)] // Not every table is used.

mod common;

use std::path::Path;
use std::sync::Arc;

use common::*;
use migrations::*;
use rustnet_entity_framework_core::design::execute;
use rustnet_entity_framework_core::value_conversion::ValueConverter;
use rustnet_entity_framework_core::*;
use rustnet_entity_framework_core_postgresql::*;
use rustnet_entity_framework_core_sqlite::*;
use rustnet_system::{DateTime, Result};
use serde_json::{Map, Value, json};

/// The names that generated code uses.
mod rustnet {
    pub mod microsoft {
        pub mod entity_framework_core {
            pub use rustnet_entity_framework_core_sqlite::migrations;
        }
    }
    pub use rustnet_system as system;
}

#[rustfmt::skip]
#[path = "generated"]
mod generated {
    pub mod m20270101000000_initial_create;
    pub mod m20270101000001_all_changes;
    pub mod m20270101000002_other_tables;
    pub mod m20270101000003_derived_types;
    pub mod m20270101000004_complex_types;
    pub mod m20270101000005_owned_types;
}

mod first {
    use super::*;

    #[derive(Entity, Default)]
    #[index(url, is_unique = true)]
    pub struct Blog {
        pub blog_id: i32,
        #[max_length(100)]
        pub url: String,
        pub rating: Option<i32>,
        pub note: Option<String>,
    }

    #[derive(Entity, Default)]
    pub struct Post {
        pub post_id: i32,
        pub title: Option<String>,
        pub blog_id: i32,
        pub blog: Reference<Blog>,
    }

    #[derive(DbContext)]
    pub struct Blogging {
        pub context: DbContext,
        pub blogs: DbSet<Blog>,
        pub posts: DbSet<Post>,
    }
}

mod second {
    use rustnet_system::{DateOnly, DateTimeKind, DateTimeOffset, Decimal, Guid, TimeOnly, TimeSpan, decimal};

    use super::*;

    #[derive(Entity, Default)]
    #[allow(clippy::duplicated_attributes)]
    #[index(address)]
    #[index(rating, address, is_descending(true, false), name = "IX_best")]
    pub struct Blog {
        pub blog_id: i32,
        #[max_length(200)]
        pub address: String,
        pub rating: i32,
        pub created: DateOnly,
    }

    #[derive(Entity, Default)]
    pub struct Post {
        pub post_id: i32,
        pub title: String,
        pub blog_id: Option<i32>,
        pub blog: Reference<Blog>,
        #[precision(9, 2)]
        pub price: Decimal,
    }

    /// Every type of a column, with a default value.
    #[derive(Entity, Default)]
    pub struct Everything {
        pub id: Guid,
        pub boolean: bool,
        pub byte: u8,
        pub sbyte: i8,
        pub int16: i16,
        pub uint16: u16,
        pub int32: i32,
        pub uint32: u32,
        pub int64: i64,
        pub uint64: Option<u64>,
        pub single: f32,
        pub double: Option<f64>,
        pub not_a_number: f64,
        pub decimal: Decimal,
        pub text: Option<String>,
        pub binary: Vec<u8>,
        pub no_bytes: Vec<u8>,
        pub guid: Option<Guid>,
        pub date_time: DateTime,
        pub exact_time: DateTime,
        pub date_time_offset: DateTimeOffset,
        pub date: Option<DateOnly>,
        pub time: TimeOnly,
        pub exact: TimeOnly,
        pub time_span: TimeSpan,
        pub short_span: TimeSpan,
        pub computed_by: DateTime,
    }

    #[derive(DbContext)]
    pub struct Blogging {
        pub context: DbContext,
        pub blogs: DbSet<Blog>,
        pub posts: DbSet<Post>,
        pub everything: DbSet<Everything>,
    }

    pub fn date_time() -> DateTime {
        DateTime::new_hms(2026, 2, 3, 4, 5, 6).unwrap().specify_kind(DateTimeKind::Utc)
    }

    impl Blogging {
        fn on_model_creating(model: &mut ModelBuilder) -> Result<()> {
            let mut everything = model.entity::<Everything>();
            everything.property(|e| e.boolean).has_default_value(true);
            everything.property(|e| e.byte).has_default_value(255);
            everything.property(|e| e.sbyte).has_default_value(-128);
            everything.property(|e| e.int16).has_default_value(-300);
            everything.property(|e| e.uint16).has_default_value(300);
            everything.property(|e| e.int32).has_default_value(-70_000);
            everything.property(|e| e.uint32).has_default_value(70_000);
            everything.property(|e| e.int64).has_default_value(-5_000_000_000);
            everything.property(|e| e.uint64).has_default_value(5_000_000_000);
            everything.property(|e| e.single).has_default_value(1.5);
            everything.property(|e| e.double).has_default_value(-1e300);
            everything.property(|e| e.not_a_number).has_default_value(0.25);
            everything.property(|e| e.decimal).has_default_value(decimal!(-12.50));
            everything.property(|e| e.text).has_default_value("it's \"é\"\n\\ {x}");
            everything.property(|e| e.binary).has_default_value(vec![1, 2, 255]);
            everything.property(|e| e.no_bytes).has_default_value(Vec::new());
            let guid = Guid::parse("0f8fad5b-d9cb-469f-a165-70867728950e")?;
            everything.property(|e| e.guid).has_default_value(guid);
            everything.property(|e| e.date_time).has_default_value(date_time());
            everything.property(|e| e.exact_time).has_default_value(date_time().add_ticks(1_234_560)?);
            let offset = DateTimeOffset::parse("2026-02-03T04:05:06+00:00")?;
            everything.property(|e| e.date_time_offset).has_default_value(offset);
            everything.property(|e| e.date).has_default_value(DateOnly::new(2026, 2, 3)?);
            everything.property(|e| e.time).has_default_value(TimeOnly::new_hms(4, 5, 6)?);
            everything.property(|e| e.exact).has_default_value(TimeOnly::from_ticks(1_234_560)?);
            everything.property(|e| e.time_span).has_default_value(TimeSpan::from_dhms(-1, -2, -3, -4));
            everything.property(|e| e.short_span).has_default_value(TimeSpan::from_ticks(-1_234_560));
            everything.property(|e| e.computed_by).has_default_value_sql("CURRENT_TIMESTAMP");
            Ok(())
        }
    }
}

mod third {
    use rustnet_system::DateOnly;

    use super::*;

    #[derive(Entity, Default)]
    pub struct Blog {
        pub blog_id: i32,
        #[max_length(200)]
        pub address: String,
        pub stars: i32,
        pub created: DateOnly,
        #[inverse_property(blog)]
        pub posts: Collection<Article>,
        pub best_id: Option<i32>,
        #[foreign_key(best_id)]
        pub best: Reference<Article>,
    }

    /// The posts, with another name.
    #[derive(Entity, Default)]
    pub struct Article {
        #[key]
        pub post_id: i32,
        pub title: String,
        pub blog_id: Option<i32>,
        pub blog: Reference<Blog>,
        #[precision(9, 2)]
        pub price: rustnet_system::Decimal,
    }

    #[derive(Entity, Default)]
    #[table("tags", schema = "words")]
    pub struct Tag {
        #[key]
        pub language: String,
        #[key]
        pub name: String,
        pub parent_language: Option<String>,
        pub parent_name: Option<String>,
        #[foreign_key(parent_language, parent_name)]
        #[delete_behavior(Restrict)]
        pub parent: Reference<Tag>,
    }

    #[derive(DbContext)]
    pub struct Blogging {
        pub context: DbContext,
        pub blogs: DbSet<Blog>,
        pub articles: DbSet<Article>,
        pub tags: DbSet<Tag>,
    }
}

/// Articles have become the base type of others.
mod fourth {
    use super::*;
    pub use third::Tag;

    #[derive(Entity, Default)]
    pub struct Blog {
        pub blog_id: i32,
        #[max_length(200)]
        pub address: String,
        pub stars: i32,
        pub created: rustnet_system::DateOnly,
        #[inverse_property(blog)]
        pub posts: Collection<Article>,
        pub best_id: Option<i32>,
        #[foreign_key(best_id)]
        pub best: Reference<Article>,
    }

    #[derive(Entity, Default)]
    #[derived(Review, Video)]
    pub struct Article {
        #[key]
        pub post_id: i32,
        pub title: String,
        pub blog_id: Option<i32>,
        pub blog: Reference<Blog>,
        #[precision(9, 2)]
        pub price: rustnet_system::Decimal,
    }

    #[derive(Entity, Default)]
    pub struct Review {
        #[base]
        pub article: Article,
        #[column("score")]
        pub grade: i32,
        pub about_id: i32,
        #[foreign_key(about_id)]
        #[delete_behavior(NoAction)]
        pub about: Reference<Blog>,
    }

    #[derive(Entity, Default)]
    #[index(link)]
    pub struct Video {
        #[base]
        pub article: Article,
        #[max_length(300)]
        pub link: String,
        #[column("score")]
        pub likes: i32,
    }

    #[derive(DbContext)]
    pub struct Blogging {
        pub context: DbContext,
        pub blogs: DbSet<Blog>,
        pub articles: DbSet<Article>,
        pub tags: DbSet<Tag>,
    }
}

/// Tags have complex properties.
mod fifth {
    use super::*;
    pub use fourth::{Article, Blog};

    #[derive(ComplexType, Debug, Default, PartialEq)]
    pub struct Origin {
        #[max_length(20)]
        pub country: String,
        pub year: Option<i32>,
    }

    #[derive(Entity, Default)]
    #[table("tags", schema = "words")]
    pub struct Tag {
        #[key]
        pub language: String,
        #[key]
        pub name: String,
        #[complex_property]
        pub origin: Origin,
        #[complex_property]
        pub usage: Option<Origin>,
        pub parent_language: Option<String>,
        pub parent_name: Option<String>,
        #[foreign_key(parent_language, parent_name)]
        #[delete_behavior(Restrict)]
        pub parent: Reference<Tag>,
    }

    #[derive(DbContext)]
    pub struct Blogging {
        pub context: DbContext,
        pub blogs: DbSet<Blog>,
        pub articles: DbSet<Article>,
        pub tags: DbSet<Tag>,
    }

    impl Blogging {
        fn on_model_creating(model: &mut ModelBuilder) -> Result<()> {
            model.entity::<Tag>().has_index(|t| t.origin.country);
            Ok(())
        }
    }
}

/// Tags own things with tables of their own.
mod sixth {
    use super::*;
    pub use fifth::{Article, Blog, Origin};

    #[derive(Entity, Default)]
    #[owned]
    pub struct Picture {
        #[max_length(300)]
        pub link: String,
        #[complex_property]
        pub origin: Option<Origin>,
    }

    #[derive(Entity, Default)]
    #[owned]
    #[index(text)]
    pub struct Example {
        pub text: String,
        pub about_id: Option<i32>,
        #[foreign_key(about_id)]
        pub about: Reference<Blog>,
        pub pictures: Collection<Picture>,
    }

    #[derive(Entity, Default)]
    #[table("tags", schema = "words")]
    pub struct Tag {
        #[key]
        pub language: String,
        #[key]
        pub name: String,
        #[complex_property]
        pub origin: Origin,
        #[complex_property]
        pub usage: Option<Origin>,
        pub parent_language: Option<String>,
        pub parent_name: Option<String>,
        #[foreign_key(parent_language, parent_name)]
        #[delete_behavior(Restrict)]
        pub parent: Reference<Tag>,
        pub icon: Reference<Picture>,
        pub examples: Collection<Example>,
    }

    #[derive(DbContext)]
    pub struct Blogging {
        pub context: DbContext,
        pub blogs: DbSet<Blog>,
        pub articles: DbSet<Article>,
        pub tags: DbSet<Tag>,
    }

    impl Blogging {
        fn on_model_creating(model: &mut ModelBuilder) -> Result<()> {
            model.entity_with::<Tag>(|tag| {
                tag.has_index(|t| t.origin.country);
                tag.owns_one(|t| t.icon).to_table("tag_icons");
                tag.owns_many_with(
                    |t| t.examples,
                    |example| {
                        // The name by convention is too long for PostgreSQL.
                        example.owns_many(|e| e.pictures).with_owner().has_constraint_name("FK_pictures_examples");
                    },
                );
            });
            Ok(())
        }
    }
}

fn no_migrations() -> Vec<Box<dyn Migration>> {
    Vec::new()
}

fn one_migration() -> Vec<Box<dyn Migration>> {
    vec![Box::new(generated::m20270101000000_initial_create::InitialCreate)]
}

fn two_migrations() -> Vec<Box<dyn Migration>> {
    let mut migrations = one_migration();
    migrations.push(Box::new(generated::m20270101000001_all_changes::AllChanges));
    migrations
}

fn three_migrations() -> Vec<Box<dyn Migration>> {
    let mut migrations = two_migrations();
    migrations.push(Box::new(generated::m20270101000002_other_tables::OtherTables));
    migrations
}

fn four_migrations() -> Vec<Box<dyn Migration>> {
    let mut migrations = three_migrations();
    migrations.push(Box::new(generated::m20270101000003_derived_types::DerivedTypes));
    migrations
}

fn five_migrations() -> Vec<Box<dyn Migration>> {
    let mut migrations = four_migrations();
    migrations.push(Box::new(generated::m20270101000004_complex_types::ComplexTypes));
    migrations
}

fn six_migrations() -> Vec<Box<dyn Migration>> {
    let mut migrations = five_migrations();
    migrations.push(Box::new(generated::m20270101000005_owned_types::OwnedTypes));
    migrations
}

/// The connection strings of databases that don't exist yet.
struct Servers {
    file: TempDatabase,
    postgresql: Option<String>,
}

impl Servers {
    fn new() -> Self {
        Self { file: TempDatabase::new(), postgresql: postgresql() }
    }

    fn connection_strings(&self) -> Vec<String> {
        std::iter::once(self.file.connection_string()).chain(self.postgresql.clone()).collect()
    }
}

fn context<C: IDbContext>(connection_string: &str, migrations: MigrationsAssembly) -> C {
    let mut options = DbContextOptionsBuilder::new();
    if connection_string.starts_with("Data Source") {
        options.use_sqlite_with(connection_string, |o| o.migrations_assembly(migrations));
    } else {
        options.use_npgsql_with(connection_string, |o| o.migrations_assembly(migrations));
    }
    C::from_options(options.use_logger_factory(Arc::new(Lines::default())).options()).unwrap()
}

async fn run<C: IDbContext>(context: &C, command: &str, arguments: Value) -> Result<Value> {
    let arguments: Map<_, _> = arguments.as_object().cloned().unwrap_or_default();
    execute(context.context(), command, &arguments).await
}

async fn error<C: IDbContext>(context: &C, command: &str, arguments: Value) -> String {
    run(context, command, arguments).await.unwrap_err().message().to_owned()
}

/// Shows what would be generated if the migrations don't make the model.
async fn check_up_to_date<C: IDbContext>(context: &C) -> Result<()> {
    let result = run(context, "migrations add", json!({ "name": "Unexpected" })).await?;
    assert_eq!(result["isEmpty"], true, "{}", result["code"].as_str().unwrap());
    assert!(!context.context().database().has_pending_model_changes()?);
    Ok(())
}

/// Generates a migration and compares it with the file, which has another time.
async fn check_generated<C: IDbContext>(context: &C, name: &str, file: &str) -> Result<Value> {
    let result = run(context, "migrations add", json!({ "name": name, "root": "crate::rustnet" })).await?;
    let id = format!("{}_{name}", &file[1..15]);
    let generated = result["code"].as_str().unwrap().replace(result["id"].as_str().unwrap(), &id);
    let suffix = result["fileName"].as_str().unwrap()[15..].to_owned();
    assert_eq!(suffix, file[15..]);
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/generated").join(file);
    if std::env::var_os("UPDATE_GENERATED").is_some() {
        std::fs::write(&path, &generated).unwrap();
    }
    let expected = std::fs::read_to_string(&path).unwrap_or_default().replace('\r', "");
    assert_eq!(generated, expected, "{file} is out of date");
    Ok(result)
}

#[tokio::test]
async fn a_model_that_changes() -> Result<()> {
    let servers = Servers::new();
    let sqlite = &servers.connection_strings()[0];

    let first: first::Blogging = context(sqlite, no_migrations);
    assert!(first.context.database().has_pending_model_changes()?);
    let result = check_generated(&first, "InitialCreate", "m20270101000000_initial_create.rs").await?;
    assert_eq!((&result["renames"], &result["isDestructive"]), (&json!([]), &json!(false)));

    let second: second::Blogging = context(sqlite, one_migration);
    let result = check_generated(&second, "AllChanges", "m20270101000001_all_changes.rs").await?;
    assert_eq!(result["isDestructive"], true);

    let third: third::Blogging = context(sqlite, two_migrations);
    let result = check_generated(&third, "OtherTables", "m20270101000002_other_tables.rs").await?;
    assert_eq!(
        result["renames"],
        json!(["the table 'posts' to 'articles'", "the column 'rating' of the table 'blogs' to 'stars'"])
    );

    let fourth: fourth::Blogging = context(sqlite, three_migrations);
    let result = check_generated(&fourth, "DerivedTypes", "m20270101000003_derived_types.rs").await?;
    assert_eq!((&result["renames"], &result["warnings"]), (&json!([]), &json!([])));

    let fifth: fifth::Blogging = context(sqlite, four_migrations);
    let result = check_generated(&fifth, "ComplexTypes", "m20270101000004_complex_types.rs").await?;
    assert_eq!((&result["renames"], &result["warnings"]), (&json!([]), &json!([])));

    let sixth: sixth::Blogging = context(sqlite, five_migrations);
    let result = check_generated(&sixth, "OwnedTypes", "m20270101000005_owned_types.rs").await?;
    assert_eq!((&result["renames"], &result["warnings"]), (&json!([]), &json!([])));

    // Nothing has changed since.
    let third: third::Blogging = context(sqlite, three_migrations);
    let result = run(&third, "migrations add", json!({ "name": "Nothing" })).await?;
    assert_eq!((&result["isEmpty"], &result["warnings"]), (&json!(true), &json!([])));
    assert!(result["code"].as_str().unwrap().contains("fn up(&self, _migration: &mut MigrationBuilder)"));
    assert_eq!(result["migrations"].as_array().unwrap().len(), 3);
    Ok(())
}

#[tokio::test]
async fn generated_migrations_run() -> Result<()> {
    let servers = Servers::new();
    for server in &servers.connection_strings() {
        let first: first::Blogging = context(server, one_migration);
        check_up_to_date(&first).await?;
        first.context.database().migrate_async().await?;
        let blog = first::Blog { url: "https://a.example".into(), note: Some("x".into()), ..Default::default() };
        let blog = first.blogs.add(blog)?.entity();
        first.save_changes_async().await?;
        let blog_id = blog.read().blog_id;
        first.posts.add(first::Post { title: None, blog_id, ..Default::default() })?;
        first.save_changes_async().await?;

        let second: second::Blogging = context(server, two_migrations);
        check_up_to_date(&second).await?;
        second.context.database().migrate_async().await?;
        // The new columns have values, and null has become one.
        let post = second.posts.single_async().await?;
        assert_eq!((post.read().title.as_str(), post.read().blog_id), ("", Some(blog_id)));
        // The address has another length than the URL, so it isn't that column.
        let blog = second.blogs.single_async().await?;
        assert_eq!((blog.read().address.as_str(), blog.read().rating), ("", 0));
        blog.write().rating = 4;
        second.save_changes_async().await?;
        let insert = "INSERT INTO everything (id) VALUES ('11111111-1111-1111-1111-111111111111')";
        second.context.database().execute_sql_raw_async(insert, ()).await?;
        let everything = second.everything.as_no_tracking().single_async().await?;
        assert_eq!((everything.int64, everything.uint64), (-5_000_000_000, Some(5_000_000_000)));
        assert_eq!(everything.text.as_deref(), Some("it's \"é\"\n\\ {x}"));
        assert_eq!((everything.date_time, everything.binary), (second::date_time(), vec![1, 2, 255]));

        let third: third::Blogging = context(server, three_migrations);
        check_up_to_date(&third).await?;
        third.context.database().migrate_async().await?;
        let blog = third.blogs.include(|b| b.posts).single_async().await?;
        assert_eq!((blog.read().stars, blog.read().posts.len()), (4, 1));

        let fourth: fourth::Blogging = context(server, four_migrations);
        check_up_to_date(&fourth).await?;
        fourth.context.database().migrate_async().await?;
        // The rows from before are of the base type.
        let article = fourth.articles.single_async().await?;
        assert!(!article.is::<fourth::Review>() && !article.is::<fourth::Video>());
        let blog = fourth.blogs.single_async().await?;
        let review = fourth::Review { grade: 5, about: (&blog).into(), ..Default::default() };
        fourth.articles.add(review)?;
        fourth.articles.add(fourth::Video { likes: 7, link: "v".into(), ..Default::default() })?;
        fourth.save_changes_async().await?;
        let fourth: fourth::Blogging = context(server, four_migrations);
        let review = fourth.articles.of_type::<fourth::Review>().include(|r| r.about).single_async().await?;
        assert_eq!((review.read().grade, review.read().about.get().is_some()), (5, true));
        let video = fourth.articles.of_type::<fourth::Video>().single_async().await?;
        assert_eq!(video.read().likes, 7);
        fourth.articles.where_(|a| a.is::<fourth::Review>() | a.is::<fourth::Video>()).execute_delete_async().await?;

        let tag = fourth::Tag { language: "en".into(), name: "old".into(), ..Default::default() };
        fourth.tags.add(tag)?;
        fourth.save_changes_async().await?;
        let fifth: fifth::Blogging = context(server, five_migrations);
        check_up_to_date(&fifth).await?;
        fifth.context.database().migrate_async().await?;
        // Rows from before have no optional value, and an empty required one.
        let tag = fifth.tags.single_async().await?;
        assert_eq!((&tag.read().origin, &tag.read().usage), (&fifth::Origin::default(), &None));
        tag.write().usage = Some(fifth::Origin { country: "Nepal".into(), year: None });
        fifth.save_changes_async().await?;
        assert_eq!(fifth.tags.count_where_async(|t| t.usage.country.eq("Nepal")).await?, 1);

        let sixth: sixth::Blogging = context(server, six_migrations);
        check_up_to_date(&sixth).await?;
        sixth.context.database().migrate_async().await?;
        let tag = sixth.tags.single_async().await?;
        assert!(tag.read().icon.is_none() && tag.read().examples.is_empty());
        let picture = |link: &str| sixth::Picture { link: link.into(), ..Default::default() };
        tag.write().icon.set(picture("icon.png"));
        let mut example = sixth::Example { text: "Hello".into(), ..Default::default() };
        example.pictures.add(picture("1.png"));
        example.pictures.add(picture("2.png"));
        tag.write().examples.add(example);
        assert_eq!(sixth.save_changes_async().await?, 4);
        let sixth: sixth::Blogging = context(server, six_migrations);
        let tag = sixth.tags.single_async().await?;
        assert_eq!(tag.read().icon.get().unwrap().read().link, "icon.png");
        let pictures = tag.read().examples.get(0).unwrap().read().pictures.clone();
        assert_eq!(pictures.iter().map(|p| p.read().link.clone()).collect::<Vec<_>>(), ["1.png", "2.png"]);
        sixth.context.database().migrate_to_async("ComplexTypes").await?;
        fifth.tags.execute_delete_async().await?;
        fifth.context.database().migrate_to_async("OtherTables").await?;

        // All the way back, and once more.
        for target in ["AllChanges", "InitialCreate"] {
            third.context.database().migrate_to_async(target).await?;
        }
        let blogs = first.blogs.as_no_tracking().single_async().await?;
        assert_eq!((blogs.blog_id, blogs.rating), (blog_id, Some(4)));
        third.context.database().migrate_to_async(INITIAL_DATABASE).await?;
        third.context.database().migrate_async().await?;
        assert!(third.context.database().ensure_deleted_async().await?);
    }
    Ok(())
}

/// A required field in a complex type that rows have already.
#[tokio::test]
async fn new_values_in_a_complex_type() -> Result<()> {
    #[derive(ComplexType, Default)]
    struct Origin {
        #[max_length(20)]
        country: String,
        year: Option<i32>,
        region: String,
    }
    #[derive(Entity, Default)]
    #[table("tags", schema = "words")]
    struct Tag {
        #[key]
        language: String,
        #[key]
        name: String,
        /// Its new column gets a default value.
        #[complex_property]
        origin: Origin,
        #[complex_property]
        usage: Option<Origin>,
        parent_language: Option<String>,
        parent_name: Option<String>,
    }
    #[derive(DbContext)]
    struct Words {
        context: DbContext,
        tags: DbSet<Tag>,
    }
    let servers = Servers::new();
    let words: Words = context(&servers.connection_strings()[0], five_migrations);
    let result = run(&words, "migrations add", json!({ "name": "Regions" })).await?;
    assert_eq!(
        result["warnings"],
        json!([
            "The new column 'usage_region' of the table 'tags' can be null, because 'usage' can be, but a value of that \
             needs it. Rows that have one can't be read correctly until you set it, for example with \
             'migration.sql(...)'."
        ])
    );
    Ok(())
}

#[tokio::test]
async fn commands() -> Result<()> {
    let servers = Servers::new();
    for server in &servers.connection_strings() {
        let db: third::Blogging = context(server, three_migrations);
        let ids = ["20270101000000_InitialCreate", "20270101000001_AllChanges", "20270101000002_OtherTables"];
        let applied = |list: &Value| -> Vec<Value> {
            list["migrations"].as_array().unwrap().iter().map(|m| m["applied"].clone()).collect()
        };
        let list = run(&db, "migrations list", json!({})).await?;
        assert_eq!(
            list["migrations"][1],
            json!({ "id": ids[1], "name": "AllChanges", "safeName": "AllChanges", "applied": false })
        );
        let list = run(&db, "migrations list", json!({ "noConnect": true })).await?;
        assert_eq!(applied(&list), [Value::Null, Value::Null, Value::Null]);

        run(&db, "database update", json!({ "migration": "AllChanges" })).await?;
        let list = run(&db, "migrations list", json!({})).await?;
        assert_eq!(applied(&list), [true, true, false]);
        let changes = run(&db, "migrations has-pending-model-changes", json!({})).await?;
        assert_eq!(changes["hasPendingModelChanges"], false);
        assert_eq!(run(&db, "migrations remove", json!({})).await?["id"], ids[2]);

        run(&db, "database update", json!({})).await?;
        let message = error(&db, "migrations remove", json!({})).await;
        assert!(message.contains("'20270101000002_OtherTables' has already been applied"), "{message}");
        run(&db, "migrations remove", json!({ "force": true })).await?;
        assert_eq!(applied(&run(&db, "migrations list", json!({})).await?), [true, true, false]);

        // Another database of the same kind.
        let (other, _other_file) = match postgresql().filter(|_| !server.starts_with("Data Source")) {
            Some(other) => (other, None),
            None => {
                let file = TempDatabase::new();
                (file.connection_string(), Some(file))
            }
        };
        let with_connection = json!({ "connection": other });
        assert_eq!(applied(&run(&db, "migrations list", with_connection.clone()).await?), [false; 3]);
        run(&db, "database update", with_connection.clone()).await?;
        assert_eq!(applied(&run(&db, "migrations list", with_connection.clone()).await?), [true; 3]);
        assert_eq!(applied(&run(&db, "migrations list", json!({})).await?), [true, true, false]);
        assert_eq!(run(&db, "database drop", with_connection).await?["isDeleted"], true);
        let message = error(&db, "migrations list", json!({ "connection": "nonsense" })).await;
        assert!(!message.is_empty());

        let info = run(&db, "dbcontext info", json!({})).await?;
        assert!(info["providerName"].as_str().unwrap().starts_with("rustnet-entity-framework-core-"));
        assert_eq!(info["options"], "None");
        let script = run(&db, "dbcontext script", json!({})).await?;
        assert!(script["script"].as_str().unwrap().contains("CREATE TABLE \"articles\""));

        let dropped = run(&db, "database drop", json!({ "dryRun": true })).await?;
        assert_eq!((&dropped["exists"], &dropped["isDeleted"]), (&json!(true), &json!(false)));
        assert_eq!(run(&db, "database drop", json!({})).await?["isDeleted"], true);
        assert_eq!(run(&db, "database drop", json!({})).await?["isDeleted"], false);
        assert!(error(&db, "migrations squash", json!({})).await.contains("doesn't know the command"));
    }
    Ok(())
}

#[tokio::test]
async fn names_of_migrations() -> Result<()> {
    let file = TempDatabase::new();
    let db: third::Blogging = context(&file.connection_string(), three_migrations);
    let add = async |name: &str| run(&db, "migrations add", json!({ "name": name })).await;
    for used in ["AllChanges", "allchanges", "all_changes", "All changes"] {
        let message = add(used).await.unwrap_err().message().to_owned();
        assert_eq!(message, format!("The name '{used}' is used by an existing migration."));
    }
    for wrong in ["", "é", "a/b", "../a", "\"", "--"] {
        assert!(add(wrong).await.unwrap_err().message().contains("can't be the name of a migration"), "{wrong}");
    }
    assert!(add("Migration").await.unwrap_err().message().contains("with the name 'Migration'"));

    let result = add("add tags").await?;
    assert_eq!(result["structName"], "AddTags");
    let id = result["id"].as_str().unwrap();
    assert!(id > "20270101000002" && id.ends_with("_add tags"), "{id}");
    assert_eq!(result["fileName"], format!("m{}_add_tags.rs", &id[..14]));

    // Without migrations, there is nothing to remove.
    let db: third::Blogging = context(&file.connection_string(), no_migrations);
    assert_eq!(error(&db, "migrations remove", json!({})).await, "There is no migration to remove.");
    // No database is needed to add one.
    assert!(!file.path().exists());
    Ok(())
}

/// The columns have the types and the defaults that are stored.
#[tokio::test]
async fn a_conversion_that_changes() -> Result<()> {
    #[derive(Debug, Clone, Copy, Default, PartialEq, PropertyValue)]
    enum Status {
        #[default]
        Draft,
        Published,
    }

    #[derive(Entity, Default)]
    struct Post {
        id: i32,
        status: Status,
        previous: Option<Status>,
    }

    #[derive(DbContext)]
    struct Numbers {
        context: DbContext,
        posts: DbSet<Post>,
    }

    #[derive(DbContext)]
    struct Names {
        context: DbContext,
        posts: DbSet<Post>,
    }

    impl Names {
        fn on_model_creating(model: &mut ModelBuilder) -> Result<()> {
            model.properties::<Status>().have_conversion::<String>().have_max_length(20);
            model.entity::<Post>().property(|p| p.status).has_default_value(Status::Published);
            Ok(())
        }
    }

    struct CreatePosts;

    impl Migration for CreatePosts {
        fn id(&self) -> &str {
            "20270101000000_CreatePosts"
        }

        fn up(&self, migration: &mut MigrationBuilder) -> Result<()> {
            migration.create_table("posts", |table| {
                table.column::<i32>("id").identity();
                table.column::<i32>("status");
                table.column::<Option<i32>>("previous");
                table.primary_key("PK_posts", "id");
            });
            Ok(())
        }
    }

    struct NamesOfStatus;

    impl Migration for NamesOfStatus {
        fn id(&self) -> &str {
            "20270101000001_NamesOfStatus"
        }

        fn up(&self, migration: &mut MigrationBuilder) -> Result<()> {
            migration.alter_column::<String>("status", "posts").max_length(20).default_value("Published");
            migration.alter_column::<Option<String>>("previous", "posts").max_length(20);
            Ok(())
        }
    }

    let servers = Servers::new();
    for server in &servers.connection_strings() {
        let numbers: Numbers = context(server, || vec![Box::new(CreatePosts)]);
        check_up_to_date(&numbers).await?;
        numbers.context.database().migrate_async().await?;
        numbers.posts.add(Post { status: Status::Published, previous: Some(Status::Draft), ..Default::default() })?;
        numbers.save_changes_async().await?;

        let names: Names = context(server, || vec![Box::new(CreatePosts)]);
        let result = run(&names, "migrations add", json!({ "name": "NamesOfStatus" })).await?;
        let code = result["code"].as_str().unwrap();
        assert!(code.contains(".alter_column::<String>(\"status\", \"posts\")"), "{code}");
        assert!(code.contains(".default_value(\"Published\")"), "{code}");
        assert!(code.contains(".alter_column::<Option<String>>(\"previous\", \"posts\")"), "{code}");

        let names: Names = context(server, || vec![Box::new(CreatePosts), Box::new(NamesOfStatus)]);
        check_up_to_date(&names).await?;
        names.context.database().migrate_async().await?;
        names.context.database().execute_sql_raw_async("INSERT INTO posts (previous) VALUES (NULL)", ()).await?;
        // The texts of the numbers can be read.
        let posts = names.posts.order_by(|p| p.id).select(|p| (p.status, p.previous)).to_array_async().await?;
        assert_eq!(posts, [(Status::Published, Some(Status::Draft)), (Status::Published, None)]);
        assert!(names.context.database().ensure_deleted_async().await?);
    }
    Ok(())
}

/// Rows that exist get values that the properties can read.
#[tokio::test]
async fn values_for_rows_of_converted_columns() -> Result<()> {
    use rustnet_system::{Decimal, Guid};

    #[derive(Debug, Clone, Copy, PartialEq, PropertyValue)]
    #[has_conversion(String)]
    enum Color {
        Red,
    }

    #[derive(Debug, Clone, Copy, PartialEq, PropertyValue)]
    enum Size {
        Small = 1,
    }

    #[derive(Entity)]
    struct Item {
        id: i32,
        color: Color,
        price: Decimal,
        code: Guid,
        is_active: bool,
    }

    #[derive(Entity)]
    #[table("items")]
    struct SizedItem {
        id: i32,
        size: Size,
    }

    #[derive(DbContext)]
    struct Items {
        context: DbContext,
        items: DbSet<Item>,
    }

    #[derive(DbContext)]
    struct SizedItems {
        context: DbContext,
        items: DbSet<SizedItem>,
    }

    impl Items {
        fn on_model_creating(model: &mut ModelBuilder) -> Result<()> {
            model.entity_with::<Item>(|item| {
                item.property(|i| i.price).has_conversion::<String>();
                item.property(|i| i.code).has_conversion::<String>();
                item.property(|i| i.is_active)
                    .has_converter(ValueConverter::bool_to_two_values("N".to_owned(), "Y".to_owned()));
            });
            Ok(())
        }
    }

    struct CreateItems;

    impl Migration for CreateItems {
        fn id(&self) -> &str {
            "20270101000000_CreateItems"
        }

        fn up(&self, migration: &mut MigrationBuilder) -> Result<()> {
            migration.create_table("items", |table| {
                table.column::<i32>("id").identity();
                table.primary_key("PK_items", "id");
            });
            migration.insert_data("items", ["id"], [(1,)])
        }
    }

    struct AddColumns;

    impl Migration for AddColumns {
        fn id(&self) -> &str {
            "20270101000001_AddColumns"
        }

        fn up(&self, migration: &mut MigrationBuilder) -> Result<()> {
            migration.add_column::<String>("color", "items").default_value("Red");
            migration.add_column::<String>("price", "items").default_value("0");
            migration.add_column::<String>("code", "items").default_value("00000000-0000-0000-0000-000000000000");
            migration.add_column::<String>("is_active", "items").default_value("N");
            Ok(())
        }
    }

    let servers = Servers::new();
    for server in &servers.connection_strings() {
        let items: Items = context(server, || vec![Box::new(CreateItems)]);
        let result = run(&items, "migrations add", json!({ "name": "AddColumns" })).await?;
        let code = result["code"].as_str().unwrap();
        for value in ["Red", "0", "00000000-0000-0000-0000-000000000000", "N"] {
            assert!(code.contains(&format!(".default_value(\"{value}\")")), "{code}");
        }
        assert_eq!(result["warnings"], json!([]));

        let items: Items = context(server, || vec![Box::new(CreateItems), Box::new(AddColumns)]);
        // These defaults were only for the rows, so the model is the same.
        check_up_to_date(&items).await?;
        items.context.database().migrate_async().await?;
        let found = items.items.where_(|i| i.is_active.eq(false) & i.color.eq(Color::Red));
        let item = found.as_no_tracking().single_async().await?;
        assert_eq!((item.price, item.code), (Decimal::ZERO, Guid::EMPTY));

        // Nothing is right for a size.
        let sized: SizedItems = context(server, || vec![Box::new(CreateItems)]);
        let result = run(&sized, "migrations add", json!({ "name": "AddSize" })).await?;
        assert!(!result["code"].as_str().unwrap().contains("default_value"));
        assert!(result["warnings"][0].as_str().unwrap().contains("The column 'size'"), "{result}");
        assert!(items.context.database().ensure_deleted_async().await?);
    }
    Ok(())
}

/// For SQLite, these are the same table.
#[tokio::test]
async fn another_schema_and_case() -> Result<()> {
    #[derive(Entity, Default)]
    #[table("blogs", schema = "web")]
    struct Blog {
        id: i32,
    }

    #[derive(DbContext)]
    struct Blogging {
        context: DbContext,
        blogs: DbSet<Blog>,
    }

    struct CreateBlogs(&'static str);

    impl Migration for CreateBlogs {
        fn id(&self) -> &str {
            self.0
        }

        fn up(&self, migration: &mut MigrationBuilder) -> Result<()> {
            migration.create_table("Blogs", |table| {
                table.column::<i32>("id").identity();
                table.primary_key("PK_blogs", "id");
            });
            Ok(())
        }
    }

    let file = TempDatabase::new();
    let db: Blogging = context(&file.connection_string(), || vec![Box::new(CreateBlogs("20270101000000_CreateBlogs"))]);
    assert_eq!(run(&db, "migrations add", json!({ "name": "A" })).await?["isEmpty"], true);

    // The next one could not come after it.
    let db: Blogging = context(&file.connection_string(), || vec![Box::new(CreateBlogs("CreateBlogs"))]);
    let message = error(&db, "migrations add", json!({ "name": "A" })).await;
    assert!(message.contains("such as '20270131120000_CreateBlogs'"), "{message}");
    Ok(())
}

#[tokio::test]
async fn databases_without_sql() -> Result<()> {
    use rustnet_entity_framework_core_in_memory::*;
    let options = DbContextOptionsBuilder::new().use_in_memory_database("design").options();
    let db = first::Blogging::from_options(options)?;
    let message = error(&db, "migrations add", json!({ "name": "A" })).await;
    assert!(message.starts_with("Relational-specific methods can only be used"), "{message}");
    Ok(())
}
