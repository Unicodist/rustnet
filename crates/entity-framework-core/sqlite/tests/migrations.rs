//! Migrations on SQLite, and on PostgreSQL if there is a server.

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::*;
use migrations::*;
use rustnet_entity_framework_core::*;
use rustnet_entity_framework_core_postgresql::*;
use rustnet_entity_framework_core_sqlite::*;
use rustnet_system::{Decimal, Exception, ExceptionKind, Result};
use rustnet_threading::CancellationTokenSource;

#[derive(Entity, Default, Debug)]
struct Blog {
    blog_id: i32,
    url: String,
    rating: i32,
}

#[derive(Entity, Default, Debug)]
struct Post {
    post_id: i32,
    title: Option<String>,
    blog_id: i32,
}

#[derive(DbContext)]
struct Blogging {
    context: DbContext,
    blogs: DbSet<Blog>,
    posts: DbSet<Post>,
}

type Step = fn(&mut MigrationBuilder) -> Result<()>;

/// A migration made of functions.
struct Steps(&'static str, Step, Option<Step>);

impl Migration for Steps {
    fn id(&self) -> &str {
        self.0
    }

    fn up(&self, migration: &mut MigrationBuilder) -> Result<()> {
        (self.1)(migration)
    }

    fn down(&self, migration: &mut MigrationBuilder) -> Result<()> {
        match self.2 {
            Some(down) => down(migration),
            // What the trait does without a `down`.
            None => NoDown(self.0).down(migration),
        }
    }
}

struct NoDown(&'static str);

impl Migration for NoDown {
    fn id(&self) -> &str {
        self.0
    }

    fn up(&self, _: &mut MigrationBuilder) -> Result<()> {
        unreachable!()
    }
}

fn list<const N: usize>(steps: [Steps; N]) -> Vec<Box<dyn Migration>> {
    steps.into_iter().map(|s| Box::new(s) as Box<dyn Migration>).collect()
}

const CREATE: &str = "20260101000000_Create";
const RATING: &str = "20260102000000_AddRating";
const CHANGES: &str = "20260103000000_ManyChanges";

fn create() -> Steps {
    Steps(
        CREATE,
        |migration| {
            migration.create_table("blogs", |table| {
                table.column::<i32>("blog_id").identity();
                table.column::<Option<String>>("url").max_length(100);
                table.primary_key("PK_blogs", "blog_id");
            });
            migration.create_table("posts", |table| {
                table.column::<i32>("post_id").identity();
                table.column::<Option<String>>("title");
                table.column::<i32>("blog_id");
                table.primary_key("PK_posts", "post_id");
                table
                    .foreign_key("FK_posts_blogs_blog_id", "blog_id", "blogs", "blog_id")
                    .on_delete(ReferentialAction::Cascade);
            });
            migration.create_index("IX_posts_blog_id", "posts", "blog_id");
            migration.insert_data("blogs", ["blog_id", "url"], [(7, Some("https://a.example")), (8, None)])?;
            migration.insert_data("posts", ["title", "blog_id"], [("it's", 7), ("b", 7), ("c", 8)])
        },
        Some(|migration| {
            migration.drop_table("posts");
            migration.drop_table("blogs");
            Ok(())
        }),
    )
}

fn add_rating() -> Steps {
    Steps(
        RATING,
        |migration| {
            migration.add_column::<i32>("rating", "blogs").default_value(3);
            Ok(())
        },
        Some(|migration| {
            migration.drop_column("rating", "blogs");
            Ok(())
        }),
    )
}

/// SQLite needs new tables for most of this.
fn many_changes() -> Steps {
    Steps(
        CHANGES,
        |migration| {
            migration.alter_column::<String>("url", "blogs").max_length(200).default_value("none");
            migration.add_check_constraint("CK_blogs_rating", "blogs", "rating > 0");
            migration.add_unique_constraint("AK_blogs_url", "blogs", "url");
            migration.create_index("IX_blogs_rating", "blogs", ["rating", "url"]).descending([true, false]);
            migration.drop_foreign_key("FK_posts_blogs_blog_id", "posts");
            migration
                .add_foreign_key("FK_new", "posts", "blog_id", "blogs", "blog_id")
                .on_delete(ReferentialAction::Restrict);
            migration.update_data("blogs", "blog_id", [(7,)], ["rating"], [(5,)])
        },
        Some(|migration| {
            migration.drop_foreign_key("FK_new", "posts");
            migration
                .add_foreign_key("FK_posts_blogs_blog_id", "posts", "blog_id", "blogs", "blog_id")
                .on_delete(ReferentialAction::Cascade);
            migration.drop_index("IX_blogs_rating", "blogs");
            migration.drop_unique_constraint("AK_blogs_url", "blogs");
            migration.drop_check_constraint("CK_blogs_rating", "blogs");
            migration.alter_column::<Option<String>>("url", "blogs").max_length(100);
            Ok(())
        }),
    )
}

fn all() -> Vec<Box<dyn Migration>> {
    // Their order doesn't matter.
    list([many_changes(), create(), add_rating()])
}

/// An empty database, which doesn't exist yet.
struct Server<C: IDbContext> {
    connection_string: String,
    options: DbContextOptions<C>,
    lines: Lines,
    kind: Kind,
}

impl<C: IDbContext> Server<C> {
    fn is_sqlite(&self) -> bool {
        matches!(self.kind, Kind::Sqlite(_))
    }

    fn context(&self) -> C {
        C::from_options(self.options.clone()).unwrap()
    }

    /// The same database with other migrations.
    fn with(&self, migrations: MigrationsAssembly) -> C {
        C::from_options(options(&self.connection_string, self.is_sqlite(), migrations, &self.lines)).unwrap()
    }

    async fn delete(self) -> Result<()> {
        let context = self.context();
        assert!(context.context().database().ensure_deleted_async().await?);
        Ok(())
    }
}

fn options<C>(
    connection_string: &str,
    is_sqlite: bool,
    migrations: MigrationsAssembly,
    lines: &Lines,
) -> DbContextOptions<C> {
    let mut options = DbContextOptionsBuilder::new();
    match is_sqlite {
        true => options.use_sqlite_with(connection_string, |o| o.migrations_assembly(migrations)),
        false => options.use_npgsql_with(connection_string, |o| o.migrations_assembly(migrations)),
    };
    options.use_logger_factory(Arc::new(lines.clone())).options()
}

fn servers<C: IDbContext>(migrations: MigrationsAssembly) -> Vec<Server<C>> {
    let file = TempDatabase::new();
    let mut found = vec![(file.connection_string(), Kind::Sqlite(file))];
    found.extend(postgresql().map(|connection_string| (connection_string, Kind::PostgreSql)));
    let servers = found.into_iter().map(|(connection_string, kind)| {
        let lines = Lines::default();
        let options = options(&connection_string, matches!(kind, Kind::Sqlite(_)), migrations, &lines);
        Server { connection_string, options, lines, kind }
    });
    servers.collect()
}

async fn titles(context: &Blogging, blog_id: i32) -> Result<Vec<Option<String>>> {
    let posts = context.posts.where_(|p| p.blog_id.eq(blog_id)).order_by(|p| p.post_id);
    posts.select(|p| p.title).to_array_async().await
}

#[tokio::test]
async fn up_and_down() -> Result<()> {
    for server in servers::<Blogging>(all) {
        let context = server.context();
        let database = context.context.database();
        assert_eq!(database.get_migrations()?, [CREATE, RATING, CHANGES]);
        // There is no database yet, and asking doesn't create one.
        assert!(database.get_applied_migrations_async().await?.is_empty());
        assert_eq!(database.get_pending_migrations_async().await?, [CREATE, RATING, CHANGES]);
        assert!(!database.can_connect_async().await?);

        database.migrate_to_async("addrating").await?;
        assert_eq!(database.get_applied_migrations_async().await?, [CREATE, RATING]);
        assert_eq!(database.get_pending_migrations_async().await?, [CHANGES]);
        let lines = server.lines.take("Migrations");
        assert_eq!(
            lines[lines.len() - 2..],
            [format!("Applying migration '{CREATE}'."), format!("Applying migration '{RATING}'.")]
        );

        database.migrate_async().await?;
        assert_eq!(server.lines.take("Migrations").last().unwrap(), &format!("Applying migration '{CHANGES}'."));
        database.migrate_async().await?;
        assert_eq!(
            server.lines.take("Migrations"),
            [
                // Not all columns are as in the model.
                "The model has pending changes, which no migration makes. Add a new migration before updating the \
                 database, for example with 'rustnet ef migrations add'."
                    .to_owned(),
                format!(
                    "Migrating using database '{}' on server '{}'.",
                    if server.is_sqlite() { "main" } else { database_name(&context).leak() },
                    data_source(&context)
                ),
                "No migrations were applied. The database is already up to date.".to_owned()
            ]
        );

        // The rows are still there, and null became the default.
        let blogs = context.blogs.order_by(|b| b.blog_id).select(|b| (b.blog_id, b.url, b.rating));
        let blogs = blogs.to_array_async().await?;
        assert_eq!(blogs, [(7, "https://a.example".to_owned(), 5), (8, "none".to_owned(), 3)]);
        assert_eq!(titles(&context, 7).await?, [Some("it's".to_owned()), Some("b".to_owned())]);

        // The constraints work.
        let is_refused = async |sql: &str| database.execute_sql_raw_async(sql, ()).await.is_err();
        assert!(is_refused("INSERT INTO blogs (url, rating) VALUES ('x', 0)").await);
        assert!(is_refused("INSERT INTO blogs (url) VALUES ('none')").await);
        assert!(is_refused("DELETE FROM blogs WHERE blog_id = 7").await);
        assert!(is_refused("INSERT INTO posts (blog_id) VALUES (99)").await);

        // The numbers go on after the ones that were inserted.
        let blog = context.blogs.add(Blog { url: "new".into(), rating: 1, ..Default::default() })?.entity();
        context.save_changes_async().await?;
        assert!(blog.read().blog_id > 8, "{}", blog.read().blog_id);

        database.migrate_to_async(CREATE).await?;
        assert_eq!(database.get_applied_migrations_async().await?, [CREATE]);
        let lines = server.lines.take("Migrations");
        assert_eq!(
            lines[lines.len() - 2..],
            [format!("Reverting migration '{CHANGES}'."), format!("Reverting migration '{RATING}'.")]
        );
        assert!(is_refused("SELECT rating FROM blogs").await);
        // It deletes the posts again.
        assert_eq!(database.execute_sql_async(sql!("DELETE FROM blogs WHERE blog_id = 7")).await?, 1);
        assert!(titles(&context, 7).await?.is_empty());

        database.migrate_to_async(INITIAL_DATABASE).await?;
        assert!(database.get_applied_migrations_async().await?.is_empty());
        assert!(is_refused("SELECT * FROM posts").await && is_refused("SELECT * FROM blogs").await);
        // Everything once more.
        database.migrate_async().await?;
        assert_eq!(titles(&context, 8).await?, [Some("c".to_owned())]);
        server.delete().await?;
    }
    Ok(())
}

fn database_name(context: &Blogging) -> String {
    let settings = context.context.database().get_connection_string().unwrap();
    settings.parse::<NpgsqlConnectionStringBuilder>().unwrap().database.unwrap()
}

fn data_source(context: &Blogging) -> String {
    let settings = context.context.database().get_connection_string().unwrap();
    match settings.parse::<SqliteConnectionStringBuilder>() {
        Ok(settings) => settings.data_source,
        Err(_) => {
            let settings = settings.parse::<NpgsqlConnectionStringBuilder>().unwrap();
            format!("tcp://{}:{}", settings.host, settings.port)
        }
    }
}

#[tokio::test]
async fn wrong_targets_and_ids() -> Result<()> {
    fn twice() -> Vec<Box<dyn Migration>> {
        list([create(), create()])
    }
    fn none() -> Vec<Box<dyn Migration>> {
        Vec::new()
    }
    fn without_down() -> Vec<Box<dyn Migration>> {
        list([Steps(CREATE, |_| Ok(()), None)])
    }

    for server in servers::<Blogging>(all) {
        let context = server.context();
        let error = context.context.database().migrate_to_async("Other").await.unwrap_err();
        assert_eq!(error.message(), "The migration 'Other' was not found.");
        assert!(!context.context.database().can_connect_async().await?);
        let error = server.with(twice).context.database().get_migrations().unwrap_err();
        assert!(error.message().contains("several migrations with the id '20260101000000_Create'"));
        // Also with another one between them.
        let similar: MigrationsAssembly = || list(["Init", "Rating", "init"].map(|id| Steps(id, |_| Ok(()), None)));
        let error = server.with(similar).context.database().get_migrations().unwrap_err();
        assert!(error.message().contains("several migrations with the id 'init'"), "{error}");

        let context = server.with(without_down);
        context.context.database().migrate_async().await?;
        let error = context.context.database().migrate_to_async("0").await.unwrap_err();
        assert!(error.is(&ExceptionKind::NotSupportedException) && error.message().contains("'down'"), "{error}");

        // One that the application doesn't know stays in the history.
        let context = server.with(none);
        assert_eq!(context.context.database().get_applied_migrations_async().await?, [CREATE]);
        server.lines.take("");
        context.context.database().migrate_async().await?;
        assert!(server.lines.take("Migrations")[0].starts_with("No migrations were found."));
        server.delete().await?;
    }
    let context = InMemoryBlogging::new(in_memory())?;
    let error = context.context.database().migrate_async().await.unwrap_err();
    assert!(error.message().starts_with("Relational-specific methods can only be used"));
    Ok(())
}

#[derive(DbContext)]
struct InMemoryBlogging {
    context: DbContext,
}

fn in_memory<C>() -> DbContextOptions<C> {
    use rustnet_entity_framework_core_in_memory::InMemoryDbContextOptionsExtensions;
    DbContextOptionsBuilder::new().use_in_memory_database("migrations").options()
}

/// A migration is applied completely or not at all.
#[tokio::test]
async fn a_failed_migration_leaves_nothing() -> Result<()> {
    fn failing() -> Vec<Box<dyn Migration>> {
        list([
            create(),
            add_rating(),
            Steps(
                CHANGES,
                |migration| {
                    migration.alter_column::<String>("url", "blogs").default_value("none");
                    migration.create_table("others", |table| _ = table.column::<i32>("id"));
                    migration.sql("INSERT INTO no_such_table VALUES (1)");
                    Ok(())
                },
                None,
            ),
        ])
    }
    fn dangling() -> Vec<Box<dyn Migration>> {
        list([
            create(),
            add_rating(),
            Steps(
                CHANGES,
                |migration| {
                    migration.alter_column::<String>("url", "blogs").default_value("none");
                    migration.sql("UPDATE posts SET blog_id = 99 WHERE blog_id = 8");
                    Ok(())
                },
                None,
            ),
        ])
    }

    for server in servers::<Blogging>(failing) {
        for is_dangling in [false, true] {
            let context = server.with(if is_dangling { dangling } else { failing });
            let database = context.context.database();
            let error = database.migrate_async().await.unwrap_err();
            let expected = match (is_dangling, server.is_sqlite()) {
                (false, _) => "no_such_table",
                (true, true) => "1 rows would refer to rows that don't exist",
                (true, false) => "FK_posts_blogs_blog_id",
            };
            assert!(error.to_string().contains(expected), "{error}");
            assert_eq!(database.get_applied_migrations_async().await?, [CREATE, RATING]);
            assert_eq!(
                database
                    .sql_query::<i32>(sql!("SELECT blog_id AS value FROM blogs WHERE url IS NULL"))
                    .to_array_async()
                    .await?,
                [8]
            );
            assert!(database.execute_sql_raw_async("SELECT * FROM others", ()).await.is_err());
            // The foreign keys are checked again.
            let result = database.execute_sql_async(sql!("INSERT INTO posts (blog_id) VALUES (99)")).await;
            assert!(result.is_err());
        }
        // The next version of the application has a better one.
        let context = server.with(all);
        context.context.database().migrate_async().await?;
        assert_eq!(context.blogs.where_(|b| b.url.eq("none")).count_async().await?, 1);
        server.delete().await?;
    }
    Ok(())
}

/// Several processes start at the same time.
#[tokio::test(flavor = "multi_thread")]
async fn concurrent_migrations() -> Result<()> {
    for server in servers::<Blogging>(all) {
        let tasks: Vec<_> = (0..8)
            .map(|_| {
                let context = server.context();
                tokio::spawn(async move { context.context.database().migrate_async().await })
            })
            .collect();
        for task in tasks {
            task.await.unwrap()?;
        }
        let context = server.context();
        assert_eq!(context.context.database().get_applied_migrations_async().await?.len(), 3);
        assert_eq!(context.posts.count_async().await?, 3);
        server.delete().await?;
    }
    Ok(())
}

/// Some statements can't be in a transaction.
#[tokio::test(flavor = "multi_thread")]
async fn suppressed_transactions() -> Result<()> {
    fn maintenance() -> Vec<Box<dyn Migration>> {
        let steps: Step = |migration| {
            migration.sql("INSERT INTO blogs (url) VALUES ('before')");
            let sql = match migration.is_sqlite() {
                true => "VACUUM",
                false => "CREATE INDEX CONCURRENTLY ix_url ON blogs (url)",
            };
            assert_ne!(migration.is_sqlite(), migration.is_npgsql());
            migration.sql(sql).suppress_transaction();
            Ok(())
        };
        list([create(), Steps(RATING, steps, None), Steps(CHANGES, |m| m.insert_data("blogs", "url", [("c",)]), None)])
    }

    for server in servers::<Blogging>(maintenance) {
        let tasks: Vec<_> = (0..4)
            .map(|_| {
                let context = server.context();
                tokio::spawn(async move { context.context.database().migrate_async().await })
            })
            .collect();
        for task in tasks {
            task.await.unwrap()?;
        }
        let context = server.context();
        let database = context.context.database();
        assert_eq!(database.get_applied_migrations_async().await?.len(), 3);
        let count = sql!("SELECT COUNT(*) AS value FROM blogs WHERE url IN ('before', 'c')");
        assert_eq!(database.sql_query::<i64>(count).single_async().await?, 2);
        let warnings = server.lines.take("Migrations");
        let warnings = warnings.iter().filter(|l| l.contains("cannot be executed in a transaction"));
        assert_eq!(warnings.count(), 1);
        server.delete().await?;
    }
    Ok(())
}

#[tokio::test]
async fn in_a_transaction_of_the_application() -> Result<()> {
    fn failing() -> Vec<Box<dyn Migration>> {
        list([
            create(),
            Steps(
                RATING,
                |m| {
                    m.sql("INSERT INTO blogs (url) VALUES ('x'); SELECT nothing");
                    Ok(())
                },
                None,
            ),
        ])
    }

    for server in servers::<Blogging>(all) {
        let context = server.with(failing);
        let database = context.context.database();
        // Only the first one is applied, and the transaction goes on.
        database.migrate_to_async(INITIAL_DATABASE).await?;
        let transaction = database.begin_transaction_async().await?;
        assert!(database.migrate_async().await.is_err());
        assert_eq!(database.get_applied_migrations_async().await?, [CREATE]);
        transaction.commit_async().await?;
        assert_eq!(context.posts.count_async().await?, 3);
        assert_eq!(database.sql_query::<i64>(sql!("SELECT COUNT(*) AS value FROM blogs")).single_async().await?, 2);

        let context = server.context();
        let database = context.context.database();
        let transaction = database.begin_transaction_async().await?;
        let result = database.migrate_async().await;
        if server.is_sqlite() {
            // It would need a new table.
            let error = result.unwrap_err();
            assert!(error.is(&ExceptionKind::NotSupportedException), "{error}");
            assert_eq!(database.get_applied_migrations_async().await?, [CREATE, RATING]);
        } else {
            result?;
        }
        transaction.rollback_async().await?;
        assert_eq!(database.get_applied_migrations_async().await?, [CREATE]);
        server.delete().await?;
    }
    Ok(())
}

/// Nothing is left of a migration whose future is dropped or canceled.
#[tokio::test(flavor = "multi_thread")]
async fn canceled_migrations() -> Result<()> {
    fn slow() -> Vec<Box<dyn Migration>> {
        let steps: Step = |migration| {
            migration.alter_column::<String>("url", "blogs").default_value("none");
            if migration.is_npgsql() {
                migration.sql("SELECT pg_sleep(60)");
                return Ok(());
            }
            // SQLite stops between two statements.
            for _ in 0..1000 {
                migration.sql(
                    "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 100000) INSERT INTO blogs \
                     (url) SELECT 'n' FROM n WHERE i < 0",
                );
            }
            Ok(())
        };
        list([create(), Steps(RATING, steps, None)])
    }

    for server in servers::<Blogging>(slow) {
        let context = server.context();
        let database = context.context.database();
        database.migrate_to_async(CREATE).await?;
        let source = CancellationTokenSource::new();
        source.cancel_after(Duration::from_millis(300))?;
        let error = database.migrate_async_with_token(None, &source.token()).await.unwrap_err();
        assert!(error.is(&ExceptionKind::OperationCanceledException), "{error}");
        let dropped = tokio::time::timeout(Duration::from_millis(300), database.migrate_async()).await;
        assert!(dropped.is_err());

        assert_eq!(database.get_applied_migrations_async().await?, [CREATE]);
        assert!(database.execute_sql_async(sql!("INSERT INTO posts (blog_id) VALUES (99)")).await.is_err());
        // Nobody has the lock any more.
        server.with(all).context.database().migrate_async().await?;
        server.delete().await?;
    }
    Ok(())
}

/// Someone else has the lock, such as the tools of .NET.
#[tokio::test]
async fn waiting_for_the_lock() -> Result<()> {
    for server in servers::<Blogging>(all) {
        let context = server.context();
        let database = context.context.database();
        database.migrate_to_async(CREATE).await?;
        let other = server.context();
        let other = other.context.database();
        other.open_connection_async().await?;
        let (lock, unlock) = match server.is_sqlite() {
            true => (
                "INSERT INTO \"__EFMigrationsLock\" (\"Id\", \"Timestamp\") VALUES (1, 'now')",
                "DELETE FROM \"__EFMigrationsLock\"",
            ),
            false => ("SELECT pg_advisory_lock(30796665482998885)", "SELECT pg_advisory_unlock(30796665482998885)"),
        };
        other.execute_sql_raw_async(lock, ()).await?;
        let source = CancellationTokenSource::new();
        source.cancel_after(Duration::from_millis(300))?;
        let error = database.migrate_async_with_token(None, &source.token()).await.unwrap_err();
        assert!(error.is(&ExceptionKind::OperationCanceledException), "{error}");
        assert_eq!(database.get_applied_migrations_async().await?, [CREATE]);

        let migrated = database.migrate_async();
        let unlocked = async {
            tokio::time::sleep(Duration::from_millis(200)).await;
            other.execute_sql_raw_async(unlock, ()).await
        };
        let (migrated, unlocked) = tokio::join!(migrated, unlocked);
        unlocked?;
        migrated?;
        other.close_connection()?;
        server.delete().await?;
    }
    Ok(())
}

/// A migration can be older than one that is applied, after a merge of two
/// branches.
#[tokio::test]
async fn out_of_order() -> Result<()> {
    fn first() -> Vec<Box<dyn Migration>> {
        let steps: Step = |m| {
            m.alter_column::<String>("url", "blogs").default_value("none");
            Ok(())
        };
        list([
            create(),
            Steps(
                CHANGES,
                steps,
                Some(|m| {
                    m.alter_column::<Option<String>>("url", "blogs");
                    Ok(())
                }),
            ),
        ])
    }
    fn merged() -> Vec<Box<dyn Migration>> {
        let steps: Step = |m| {
            m.add_column::<Decimal>("price", "blogs").default_value(rustnet_system::decimal!(1.5));
            m.add_check_constraint("CK_price", "blogs", "price <> '0'");
            Ok(())
        };
        let mut migrations = first();
        migrations.push(Box::new(Steps(
            RATING,
            steps,
            Some(|m| {
                m.drop_column("price", "blogs");
                Ok(())
            }),
        )));
        migrations
    }

    for server in servers::<Blogging>(first) {
        server.context().context.database().migrate_async().await?;
        let context = server.with(merged);
        let database = context.context.database();
        assert_eq!(database.get_pending_migrations_async().await?, [RATING]);
        database.migrate_async().await?;
        assert_eq!(database.get_applied_migrations_async().await?, [CREATE, RATING, CHANGES]);
        // What the later one did is still there.
        assert!(database.execute_sql_async(sql!("INSERT INTO blogs (url) VALUES (NULL)")).await.is_err());
        let prices = database.sql_query::<Decimal>(sql!("SELECT price AS value FROM blogs")).to_array_async().await?;
        assert_eq!(prices, [rustnet_system::decimal!(1.5); 2]);
        database.migrate_to_async(CREATE).await?;
        assert_eq!(database.execute_sql_async(sql!("INSERT INTO blogs (url) VALUES (NULL)")).await?, 1);
        server.delete().await?;
    }
    Ok(())
}

/// Names that need quotes, other names for the history, and every other
/// operation.
#[tokio::test]
async fn renames_and_other_operations() -> Result<()> {
    fn history(connection_string: &str, is_sqlite: bool) -> DbContextOptions<Blogging> {
        let mut options = DbContextOptionsBuilder::new();
        let name = TableName::with_schema("applied \"ones\"", "my schema");
        match is_sqlite {
            true => options.use_sqlite_with(connection_string, |o| {
                o.migrations_assembly(migrations).migrations_history_table(name)
            }),
            false => options.use_npgsql_with(connection_string, |o| {
                o.migrations_assembly(migrations).migrations_history_table(name)
            }),
        };
        options.options()
    }
    fn migrations() -> Vec<Box<dyn Migration>> {
        let first: Step = |m| {
            m.ensure_schema("web");
            m.create_table(TableName::with_schema("a \"b\"", "web"), |table| {
                table.column::<i32>("first id");
                table.column::<i64>("second");
                table.column::<Option<String>>("note").collation(if m_is_sqlite() { "NOCASE" } else { "C" });
                table.column::<i64>("twice").computed_column_sql("second * 2", true);
                table.primary_key("PK_a", ["first id", "second"]);
                table.unique_constraint("AK_a", "second");
                table.check_constraint("CK_a", "second <> 5 AND note <> 'second'");
            });
            let table = TableName::with_schema("a \"b\"", "web");
            m.create_index("IX_old", &table, "note").filter("second > 1").unique();
            m.insert_data(&table, ["first id", "second", "note"], [(1, 2i64, "x"), (2, 3, "y"), (3, 4, "z")])
        };
        let second: Step = |m| {
            let table = TableName::with_schema("a \"b\"", "web");
            m.rename_column("second", &table, "Second");
            m.rename_index("IX_old", &table, "IX_new");
            m.rename_table(&table, "things");
            m.drop_primary_key("PK_a", "things");
            m.add_primary_key("PK_things", "things", "first id");
            m.add_column::<String>("created", "things").default_value_sql("'a' || 'b'");
            m.alter_column::<i32>("first id", "things").identity();
            m.delete_data("things", ["first id", "note"], [(1, Some("x")), (3, None)])?;
            m.update_data("things", "first id", [(2,), (3,)], ["note"], [(None,), (Some("w"),)])
        };
        list([Steps(CREATE, first, None), Steps(RATING, second, None)])
    }
    // PostgreSQL and SQLite have no collation in common.
    fn m_is_sqlite() -> bool {
        IS_SQLITE.with(std::cell::Cell::get)
    }
    thread_local!(static IS_SQLITE: std::cell::Cell<bool> = const { std::cell::Cell::new(true) });

    for server in servers::<Blogging>(migrations) {
        IS_SQLITE.with(|c| c.set(server.is_sqlite()));
        let context = Blogging::new(history(&server.connection_string, server.is_sqlite()))?;
        let database = context.context.database();
        database.migrate_async().await?;
        assert_eq!(database.get_applied_migrations_async().await?, [CREATE, RATING]);

        #[derive(Projection, Debug, PartialEq)]
        struct Row {
            id: i32,
            second: i64,
            note: Option<String>,
            twice: i64,
            created: String,
        }
        let rows = sql!(
            "SELECT \"first id\" AS id, \"Second\" AS second, note, twice, created FROM things ORDER BY \"first id\""
        );
        let rows = database.sql_query::<Row>(rows).to_array_async().await?;
        let row = |id, second, note: Option<&str>| Row {
            id,
            second,
            note: note.map(str::to_owned),
            twice: second * 2,
            created: "ab".to_owned(),
        };
        assert_eq!(rows, [row(2, 3, None), row(3, 4, Some("w"))]);
        // The constraints have the new name of the column.
        let is_refused = async |sql: &str| database.execute_sql_raw_async(sql, ()).await.is_err();
        assert!(is_refused("INSERT INTO things (\"Second\") VALUES (5)").await);
        assert!(is_refused("INSERT INTO things (\"Second\") VALUES (3)").await);
        assert!(is_refused("INSERT INTO things (\"Second\", note) VALUES (7, 'w')").await);
        assert!(!is_refused("INSERT INTO things (\"Second\", note) VALUES (0, 'w')").await);
        assert!(!is_refused("INSERT INTO things (\"Second\") VALUES (8)").await);
        server.delete().await?;
    }
    Ok(())
}

/// Rows whose numbers were only unique for each owner get new ones on SQLite.
#[tokio::test]
async fn numbers_become_generated() -> Result<()> {
    fn create(migration: &mut MigrationBuilder, rows: [(i32, i32, &'static str); 3]) -> Result<()> {
        migration.create_table("stops", |table| {
            table.column::<i32>("tour_id");
            table.column::<i32>("id");
            table.column::<String>("city");
            table.primary_key("PK_stops", ["tour_id", "id"]);
        });
        migration.insert_data("stops", ["tour_id", "id", "city"], rows)
    }
    fn same() -> Steps {
        Steps(CREATE, |migration| create(migration, [(2, 1, "c"), (1, 2, "b"), (1, 1, "a")]), None)
    }
    fn unique() -> Steps {
        Steps(CREATE, |migration| create(migration, [(2, 9, "c"), (1, 7, "b"), (1, 4, "a")]), None)
    }
    fn generated() -> Steps {
        let step: Step = |migration| {
            migration.alter_column::<i32>("id", "stops").identity();
            Ok(())
        };
        Steps(RATING, step, None)
    }
    // Numbers that were text are sorted as numbers.
    fn text() -> Steps {
        let step: Step = |migration| {
            migration.create_table("stops", |table| {
                table.column::<i32>("tour_id");
                table.column::<String>("id");
                table.column::<String>("city");
                table.primary_key("PK_stops", ["tour_id", "id"]);
            });
            let rows = [(2, "2", "c"), (1, "10", "b"), (1, "2", "a")];
            migration.insert_data("stops", ["tour_id", "id", "city"], rows)
        };
        Steps(CREATE, step, None)
    }
    let text: MigrationsAssembly = || list([text(), generated()]);
    let same: MigrationsAssembly = || list([same(), generated()]);
    let unique: MigrationsAssembly = || list([unique(), generated()]);
    for (migrations, expected) in
        [(same, "1-1a 1-2b 2-3c 3-4d"), (text, "1-1a 1-2b 2-3c 3-4d"), (unique, "1-4a 1-7b 2-9c 3-10d")]
    {
        for server in servers::<Blogging>(migrations).into_iter().filter(Server::is_sqlite) {
            let context = server.context();
            let database = context.database();
            database.migrate_async().await?;
            database.execute_sql_async(sql!("INSERT INTO stops (tour_id, city) VALUES (3, 'd')")).await?;
            let stops = database.sql_query::<String>(sql!(
                "SELECT group_concat(stop, ' ') AS value FROM (SELECT tour_id || '-' || id || city AS stop FROM stops \
                 ORDER BY tour_id, id)"
            ));
            assert_eq!(stops.single_async().await?, expected);
            drop(context);
            server.delete().await?;
        }
    }
    Ok(())
}

/// Migrations create the same tables as `ensure_created_async`.
#[tokio::test]
async fn the_model_as_a_migration() -> Result<()> {
    #[derive(Entity, Default)]
    #[index(name, is_unique = true)]
    struct Product {
        id: i32,
        name: String,
        price: i32,
        is_public: bool,
        note: Option<String>,
        code: String,
    }

    #[derive(DbContext)]
    struct Shop {
        context: DbContext,
        products: DbSet<Product>,
    }

    impl Shop {
        fn on_model_creating(model: &mut ModelBuilder) -> Result<()> {
            model.entity_with::<Product>(|product| {
                product.has_index(|p| (p.price, p.name)).is_descending([true, false]).has_filter("price > 0");
                product.property(|p| p.price).has_default_value(10);
                product.property(|p| p.is_public).has_default_value(true);
                product.property(|p| p.note).has_default_value("none");
                product.property(|p| p.code).has_default_value_sql("'c' || '1'");
            });
            Ok(())
        }
    }

    for database in databases::<Shop>().await? {
        let context = database.context();
        let product = |name: &str| Product { name: name.into(), is_public: true, ..Default::default() };
        let first = context.products.add(product("a"))?.entity();
        let second = Product { price: 5, is_public: false, note: Some("x".into()), code: "z".into(), ..product("b") };
        let second = context.products.add(second)?.entity();
        context.save_changes_async().await?;
        {
            let first = first.read();
            // There is nothing in memory that could calculate SQL.
            let code = if database.is_in_memory() { "" } else { "c1" };
            assert_eq!((first.price, first.is_public, first.note.as_deref()), (10, true, Some("none")));
            assert_eq!(first.code, code);
            let second = second.read();
            assert_eq!((second.price, second.is_public, second.note.as_deref()), (5, false, Some("x")));
            assert_eq!(second.code, "z");
        }
        let stored = database.context().products.order_by(|p| p.id).select(|p| (p.price, p.is_public));
        assert_eq!(stored.to_array_async().await?, [(10, true), (5, false)]);

        // One that takes the place of a deleted row gets the default too.
        context.products.remove(&second)?;
        context.products.add(Product { id: second.read().id, ..product("c") })?;
        context.save_changes_async().await?;
        let stored = database.context().products.where_(|p| p.name.eq("c")).select(|p| (p.price, p.note));
        assert_eq!(stored.single_async().await?, (10, Some("none".to_owned())));

        if !database.is_in_memory() {
            context.products.add(product("a"))?;
            assert!(context.save_changes_async().await.is_err(), "the name isn't unique");
        }
    }
    Ok(())
}

fn sqlite_context(file: &TempDatabase, settings: &str, migrations: MigrationsAssembly, lines: &Lines) -> Blogging {
    let connection_string = format!("{};{settings}", file.connection_string());
    Blogging::new(options(&connection_string, true, migrations, lines)).unwrap()
}

/// The SQL for a new table in SQLite, with the operations that share it.
#[tokio::test]
async fn sqlite_rebuilds_tables() -> Result<()> {
    fn migrations() -> Vec<Box<dyn Migration>> {
        let steps: Step = |m| {
            m.drop_index("IX_posts_blog_id", "posts");
            m.alter_column::<String>("title", "posts").default_value("");
            m.create_index("IX_title", "posts", "title");
            // Of another table, so there is still only one new table.
            m.add_column::<Option<i32>>("rating", "blogs");
            m.add_column::<i32>("stars", "posts").default_value_sql("1 + 1");
            m.drop_foreign_key("FK_posts_blogs_blog_id", "posts");
            Ok(())
        };
        list([create(), Steps(RATING, steps, None)])
    }

    let (file, lines) = (TempDatabase::new(), Lines::default());
    let context = sqlite_context(&file, "", migrations, &lines);
    let database = context.context.database();
    database.migrate_to_async(CREATE).await?;
    // The last row is gone, but its number isn't used again.
    database.execute_sql_raw_async("DELETE FROM posts WHERE post_id = 3", ()).await?;
    database.execute_sql_raw_async("CREATE VIEW all_titles AS SELECT title FROM posts", ()).await?;
    lines.sql();
    database.migrate_async().await?;
    let sql = lines.sql();
    let start = sql.iter().position(|s| s.starts_with("PRAGMA")).unwrap();
    assert_eq!(
        sql[start..],
        [
            "PRAGMA foreign_keys = 0;",
            "CREATE TABLE IF NOT EXISTS \"__EFMigrationsLock\" (\n    \"Id\" INTEGER NOT NULL CONSTRAINT \
             \"PK___EFMigrationsLock\" PRIMARY KEY,\n    \"Timestamp\" TEXT NOT NULL\n);",
            "SELECT NOT EXISTS (SELECT 1 FROM \"__EFMigrationsLock\");",
            "SELECT EXISTS (SELECT 1 FROM \"sqlite_master\" WHERE \"type\" = 'table' AND \"name\" = @p0);",
            "SELECT \"MigrationId\"\nFROM \"__EFMigrationsHistory\";",
            "SELECT COUNT(*) FROM pragma_foreign_key_check;",
            "DROP INDEX \"IX_posts_blog_id\";",
            "ALTER TABLE \"blogs\" ADD \"rating\" INTEGER NULL;",
            "CREATE TABLE \"ef_temp_posts\" (\n    \"post_id\" INTEGER NOT NULL CONSTRAINT \"PK_posts\" PRIMARY KEY \
             AUTOINCREMENT,\n    \"title\" TEXT NOT NULL DEFAULT '',\n    \"blog_id\" INTEGER NOT NULL,\n    \
             \"stars\" INTEGER NOT NULL DEFAULT (1 + 1)\n);",
            "INSERT INTO \"ef_temp_posts\" (\"post_id\", \"title\", \"blog_id\")\nSELECT \"post_id\", \
             IFNULL(\"title\", ''), \"blog_id\"\nFROM \"posts\";",
            "DELETE FROM \"sqlite_sequence\" WHERE \"name\" = 'ef_temp_posts';",
            "INSERT INTO \"sqlite_sequence\" (\"name\", \"seq\")\nSELECT 'ef_temp_posts', \"seq\"\nFROM \
             \"sqlite_sequence\"\nWHERE \"name\" = 'posts';",
            "DROP TABLE \"posts\";",
            "PRAGMA legacy_alter_table = 1;",
            "ALTER TABLE \"ef_temp_posts\" RENAME TO \"posts\";",
            "PRAGMA legacy_alter_table = 0;",
            "CREATE INDEX \"IX_title\" ON \"posts\" (\"title\");",
            &format!(
                "INSERT INTO \"__EFMigrationsHistory\" (\"MigrationId\", \"ProductVersion\")\nVALUES ('{RATING}', \
                 '{}');",
                env!("CARGO_PKG_VERSION")
            ),
            "SELECT COUNT(*) FROM pragma_foreign_key_check;",
            "PRAGMA legacy_alter_table = 0;",
            "PRAGMA foreign_keys = 1;",
        ]
    );
    let titles = database.sql_query::<String>(sql!("SELECT title AS value FROM all_titles ORDER BY title DESC"));
    assert_eq!(titles.to_array_async().await?, ["it's", "b"]);
    let post = context.posts.add(Post { title: Some("new".into()), blog_id: 7, ..Default::default() })?.entity();
    context.save_changes_async().await?;
    assert_eq!(post.read().post_id, 4);

    // Rows without a parent, from times when nobody checked them, don't matter.
    let file = TempDatabase::new();
    let context = sqlite_context(&file, "Foreign Keys=False", all, &lines);
    let database = context.context.database();
    database.migrate_to_async(CREATE).await?;
    database.execute_sql_raw_async("INSERT INTO posts (blog_id) VALUES (99)", ()).await?;
    let context = sqlite_context(&file, "", all, &lines);
    context.context.database().migrate_async().await?;
    assert_eq!(context.context.database().get_pending_migrations_async().await?.len(), 0);
    Ok(())
}

/// What can't be done is an error before anything has changed.
#[tokio::test]
async fn sqlite_errors() -> Result<()> {
    async fn error(migrations: MigrationsAssembly) -> Exception {
        let file = TempDatabase::new();
        let context = sqlite_context(&file, "", migrations, &Lines::default());
        context.context.database().migrate_async().await.unwrap_err()
    }

    let unknown = error(|| {
        list([Steps(
            CREATE,
            |m| {
                m.drop_column("a", "others");
                Ok(())
            },
            None,
        )])
    })
    .await;
    assert!(unknown.is(&ExceptionKind::NotSupportedException));
    assert!(unknown.message().contains("('DropColumnOperation')"), "{unknown}");
    let unknown = error(|| {
        list([
            create(),
            Steps(
                RATING,
                |m| {
                    m.drop_foreign_key("FK_x", "posts");
                    Ok(())
                },
                None,
            ),
        ])
    })
    .await;
    assert_eq!(unknown.message(), "The migrations haven't created a foreign key 'FK_x' in the table 'posts'.");
    let identity = error(|| {
        let steps: Step = |m| {
            m.create_table("t", |table| _ = table.column::<i32>("id").identity());
            Ok(())
        };
        list([Steps(CREATE, steps, None)])
    });
    let identity = identity.await;
    assert!(identity.message().starts_with("SQLite can't generate values for the column 'id' of the table 't'."));
    Ok(())
}

/// Steps that depend on each other, in one migration.
#[tokio::test]
async fn combined_operations() -> Result<()> {
    fn migrations() -> Vec<Box<dyn Migration>> {
        let steps: Step = |m| {
            // Both databases take the SQL apart.
            m.sql("UPDATE posts SET title = 'x;y' WHERE title = 'b'; UPDATE posts SET title = 'z' WHERE title = 'c'");
            m.create_index("IX_title", "posts", "title").filter(if m_is_sqlite() {
                "[title] <> ''"
            } else {
                "title <> ''"
            });
            m.rename_column("title", "posts", "name");
            m.alter_column::<String>("name", "posts").default_value("");
            m.rename_table("blogs", "sites");
            // A new column with an old name.
            m.drop_column("url", "sites");
            m.add_column::<String>("url", "sites").default_value("new");
            // An index moves with its column.
            m.drop_column("name", "posts");
            m.add_column::<Option<String>>("name", "sites");
            m.create_index("IX_title", "sites", "name");
            m.add_column::<i64>("small", "sites").default_value(i64::MIN);
            m.create_table("empty", |table| _ = table.column::<i32>("id"));
            Ok(())
        };
        let last: Step = |m| {
            // There are no rows that need a value.
            m.add_column::<String>("required", "empty");
            Ok(())
        };
        list([create(), Steps(RATING, steps, None), Steps(CHANGES, last, None)])
    }
    fn m_is_sqlite() -> bool {
        IS_SQLITE.with(std::cell::Cell::get)
    }
    thread_local!(static IS_SQLITE: std::cell::Cell<bool> = const { std::cell::Cell::new(true) });

    for server in servers::<Blogging>(migrations) {
        IS_SQLITE.with(|c| c.set(server.is_sqlite()));
        let context = server.context();
        let database = context.context.database();
        database.migrate_async().await?;
        #[derive(Projection, Debug, PartialEq)]
        struct Site {
            url: String,
            small: i64,
        }
        let sites = database.sql_query::<Site>(sql!("SELECT url, small FROM sites")).to_array_async().await?;
        assert_eq!(sites, [(); 2].map(|()| Site { url: "new".into(), small: i64::MIN }));
        // The foreign key refers to the table with its new name.
        assert_eq!(database.execute_sql_raw_async("INSERT INTO posts (blog_id) VALUES (7)", ()).await?, 1);
        database.execute_sql_raw_async("INSERT INTO posts (blog_id) VALUES (99)", ()).await.unwrap_err();
        server.delete().await?;
    }
    Ok(())
}

/// The history can have an id in other letters.
#[tokio::test]
async fn ids_in_upper_and_lower_case() -> Result<()> {
    for server in servers::<Blogging>(all) {
        let context = server.context();
        let database = context.context.database();
        database.migrate_to_async(CREATE).await?;
        let sql = "UPDATE \"__EFMigrationsHistory\" SET \"MigrationId\" = lower(\"MigrationId\")";
        assert_eq!(database.execute_sql_raw_async(sql, ()).await?, 1);
        assert_eq!(database.get_pending_migrations_async().await?.len(), 2);
        database.migrate_to_async(INITIAL_DATABASE).await?;
        assert!(database.get_applied_migrations_async().await?.is_empty());
        database.migrate_async().await?;
        assert_eq!(context.posts.count_async().await?, 3);
        server.delete().await?;
    }
    Ok(())
}

/// A foreign key that SQLite can't check has nothing to do with a migration.
#[tokio::test]
async fn sqlite_wrong_foreign_keys() -> Result<()> {
    fn migrations() -> Vec<Box<dyn Migration>> {
        let steps: Step = |m| {
            m.alter_column::<String>("url", "blogs").default_value("a\0b");
            Ok(())
        };
        list([create(), Steps(RATING, steps, None)])
    }
    let file = TempDatabase::new();
    let context = sqlite_context(&file, "", migrations, &Lines::default());
    let database = context.context.database();
    database.migrate_to_async(CREATE).await?;
    let sql = "CREATE TABLE p (u INTEGER); CREATE TABLE c (u INTEGER REFERENCES p (u)); INSERT INTO c VALUES (1)";
    database.execute_sql_raw_async("PRAGMA foreign_keys = 0", ()).await?;
    let _ = database.execute_sql_raw_async(sql, ()).await;
    let _connection = database.open_connection_async().await;
    for statement in ["PRAGMA foreign_keys = 0", "INSERT INTO c VALUES (1)", "PRAGMA foreign_keys = 1"] {
        database.execute_sql_raw_async(statement, ()).await?;
    }
    database.migrate_async().await?;
    let url = sql!("SELECT url AS value FROM blogs WHERE blog_id = 8");
    assert_eq!(database.sql_query::<String>(url).single_async().await?, "a\0b");
    Ok(())
}

/// A new table needs settings that can't be changed in a transaction.
#[tokio::test]
async fn sqlite_rebuilds_need_their_own_transaction() -> Result<()> {
    fn migrations() -> Vec<Box<dyn Migration>> {
        let steps: Step = |m| {
            m.alter_column::<String>("url", "blogs").default_value("");
            Ok(())
        };
        list([create(), Steps(RATING, steps, None)])
    }
    for settings in ["Foreign Keys=False", ""] {
        let file = TempDatabase::new();
        let context = sqlite_context(&file, settings, migrations, &Lines::default());
        let database = context.context.database();
        let transaction = database.begin_transaction_async().await?;
        let error = database.migrate_async().await.unwrap_err();
        assert!(error.message().contains("can't run in the transaction that the application has started"), "{error}");
        transaction.commit_async().await?;
        assert_eq!(database.get_applied_migrations_async().await?, [CREATE]);
        database.migrate_async().await?;
        assert_eq!(database.get_applied_migrations_async().await?, [CREATE, RATING]);
    }
    Ok(())
}
