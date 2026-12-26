//! SQL of the application, on SQLite, and on PostgreSQL if
//! `RUSTNET_TEST_POSTGRES` is a connection string without a database.

mod common;

use common::{Database, Kind};
use rustnet_entity_framework_core::*;
use rustnet_entity_framework_core_sqlite::*;
use rustnet_system::{DateOnly, DateTime, DateTimeKind, ExceptionKind, Guid, Result};

#[derive(Debug, Entity, Default, Clone, PartialEq)]
struct Blog {
    blog_id: i32,
    #[column("address")]
    url: String,
    rating: Option<i32>,
    posts: Collection<Post>,
}

#[derive(Debug, Entity, Default, Clone, PartialEq)]
struct Post {
    post_id: i32,
    title: String,
    blog_id: i32,
    blog: Reference<Blog>,
}

/// Has no table, only results of SQL.
#[derive(Debug, Entity, Default, Clone, PartialEq)]
#[keyless]
struct Total {
    name: String,
    total: i64,
}

#[derive(DbContext)]
struct Db {
    context: DbContext,
    blogs: DbSet<Blog>,
    posts: DbSet<Post>,
    totals: DbSet<Total>,
}

#[derive(Debug, Projection, PartialEq, Clone)]
struct BlogRow {
    blog_id: i32,
    name: String,
    rating: Option<i32>,
}

async fn databases() -> Result<Vec<(Database<Db>, Db)>> {
    let mut all = Vec::new();
    for database in common::databases::<Db>().await? {
        let db = database.context();
        for i in 1..=4 {
            let url = format!("{i}.example");
            db.blogs.add(Blog { url, rating: (i != 3).then_some(i * 10), ..Default::default() })?;
        }
        db.save_changes_async().await?;
        for i in 0..8 {
            db.posts.add(Post { title: format!("Post {i}"), blog_id: 1 + i % 3, ..Default::default() })?;
        }
        db.save_changes_async().await?;
        db.change_tracker().clear();
        database.lines.sql();
        all.push((database, db));
    }
    Ok(all)
}

/// Without the one in memory.
async fn sql_databases() -> Result<Vec<(Database<Db>, Db)>> {
    let mut all = databases().await?;
    all.retain(|(database, _)| !database.is_in_memory());
    Ok(all)
}

fn is_sqlite(database: &Database<Db>) -> bool {
    matches!(database.kind, Kind::Sqlite(_))
}

async fn urls(query: Queryable<Blog>) -> Result<Vec<String>> {
    query.select(|b| b.url).to_array_async().await
}

#[tokio::test]
async fn entities_of_sql() -> Result<()> {
    for (_, db) in sql_databases().await? {
        let term = "3.example".to_owned();
        let blogs = db.blogs.from_sql(sql!("SELECT * FROM blogs WHERE address = {term}"));
        let blog = blogs.single_async().await?;
        assert_eq!((blog.read().blog_id, blog.read().rating), (3, None));
        // They are tracked, and can be saved.
        assert_eq!(db.entry(&blog)?.state(), EntityState::Unchanged);
        blog.write().rating = Some(5);
        assert_eq!(db.save_changes_async().await?, 1);
        assert_eq!(blogs.as_no_tracking().single_async().await?.rating, Some(5));

        // The columns can come in any order, with others between them.
        let sql = sql!("SELECT 'x' AS other, rating, 1 AS more, address, blog_id FROM blogs ORDER BY blog_id DESC");
        let blogs = db.blogs.from_sql(sql).as_no_tracking().to_list_async().await?;
        let ids: Vec<_> = blogs.iter().map(|b| (b.blog_id, b.rating)).collect();
        assert_eq!(ids, [(4, Some(40)), (3, Some(5)), (2, Some(20)), (1, Some(10))]);
        // Names of columns don't depend on the case, as in EF Core.
        let sql =
            sql!(r#"SELECT blog_id AS "BLOG_ID", address AS "Address", rating FROM blogs WHERE blog_id = {0}"#, 2);
        assert_eq!(db.blogs.from_sql(sql).as_no_tracking().to_array_async().await?[0].url, "2.example");

        // A type without a table.
        let rows = db.totals.from_sql(sql!(
            "SELECT b.address AS name, COUNT(*) AS total FROM blogs b JOIN posts p USING (blog_id) GROUP BY b.address"
        ));
        let rows = rows.order_by(|t| t.name).to_list_async().await?;
        let rows: Vec<_> = rows.iter().map(|t| (t.read().name.clone(), t.read().total)).collect();
        assert_eq!(rows, [("1.example".into(), 3), ("2.example".into(), 3), ("3.example".into(), 2)]);
    }
    Ok(())
}

#[tokio::test]
async fn queries_go_on_after_sql() -> Result<()> {
    for (database, db) in sql_databases().await? {
        let least = 15;
        let good = db.blogs.from_sql(sql!("SELECT * FROM blogs WHERE rating > {least}"));
        assert_eq!(good.count_async().await?, 2);
        assert!(good.any_async(|b| b.rating.gt(15)).await?);
        assert_eq!(urls(good.where_(|b| b.url.ne("2.example"))).await?, ["4.example"]);
        assert_eq!(urls(good.order_by_descending(|b| b.blog_id).take(1)).await?, ["4.example"]);
        assert_eq!(good.max_async(|b| b.rating).await?, Some(40));

        // The same SQL twice, and with other parameters.
        let bad = db.blogs.from_sql(sql!("SELECT * FROM blogs WHERE rating < {least}"));
        let pairs = good.join(&bad, |g| g.blog_id, |b| b.blog_id * 2, |g, b| (g.url, b.url));
        assert_eq!(pairs.to_array_async().await?, [("2.example".to_owned(), "1.example".to_owned())]);
        let pairs = good.join(&good, |a| a.blog_id, |b| b.blog_id, |a, b| (a.blog_id, b.blog_id));
        assert_eq!(pairs.order_by(|p| p.0).to_array_async().await?, [(2, 2), (4, 4)]);

        // With related entities.
        database.lines.sql();
        let blogs = good.include(|b| b.posts).order_by(|b| b.blog_id).to_list_async().await?;
        let count: Vec<_> = blogs.iter().map(|b| b.read().posts.iter().count()).collect();
        assert_eq!(count, [3, 0]);
        let posts = db.posts.from_sql(sql!("SELECT * FROM posts WHERE post_id IN ({1}, {0})", 2, 1));
        let posts = posts.include(|p| p.blog).order_by(|p| p.post_id).to_list_async().await?;
        assert_eq!(posts.len(), 2);
        let blog = posts.get(1)?.read().blog.get().unwrap();
        assert_eq!(blog.read().url, "2.example");

        // The end of a statement, and comments.
        for sql in
            ["SELECT * FROM blogs;", "  -- all\nSELECT * FROM blogs ; ", "/* a */ select * FROM blogs -- the end"]
        {
            let blogs = db.blogs.from_sql_raw(sql, ());
            assert_eq!(blogs.where_(|b| b.blog_id.gt(1)).count_async().await?, 3, "{sql}");
            assert_eq!(blogs.to_list_async().await?.len(), 4, "{sql}");
        }
        let with = "WITH good AS (SELECT * FROM blogs WHERE rating >= {0}) SELECT * FROM good";
        assert_eq!(db.blogs.from_sql_raw(with, (20,)).where_(|b| b.rating.lt(40)).count_async().await?, 1);

        // `UPDATE` or `DELETE` with such a source.
        let update = good.execute_update_async(|s| s.set_property_with(|b| b.rating, |b| b.rating + 1)).await?;
        assert_eq!(update, 2);
        assert_eq!(good.sum_async(|b| b.rating).await?, 62);
        assert_eq!(good.where_(|b| b.rating.eq(41)).execute_delete_async().await?, 1);
        assert_eq!(db.blogs.count_async().await?, 3);
    }
    Ok(())
}

#[tokio::test]
async fn statements_that_return_what_they_changed() -> Result<()> {
    for (_, db) in sql_databases().await? {
        let insert = || {
            let (first, second) = ("a.example", "it's");
            db.blogs.from_sql(sql!("INSERT INTO blogs (address) VALUES ({first}), ({second}) RETURNING *"))
        };
        let blogs = insert().to_list_async().await?;
        assert_eq!(blogs.iter().map(|b| b.read().url.clone()).collect::<Vec<_>>(), ["a.example", "it's"]);
        assert_eq!(db.blogs.count_async().await?, 6);
        let ids: Vec<i32> =
            db.database().sql_query::<i32>(sql!("DELETE FROM posts RETURNING post_id")).to_array_async().await?;
        assert_eq!(ids.len(), 8);
        assert_eq!(db.posts.count_async().await?, 0);
        // Such a statement can't be a part of another one.
        let error = insert().where_(|b| b.blog_id.gt(1)).to_list_async().await.unwrap_err();
        assert!(error.message().contains("non-composable SQL"), "{error}");
        assert_eq!(insert().count_async().await.unwrap_err().message(), error.message());
        assert_eq!(db.blogs.count_async().await?, 6);
    }
    Ok(())
}

#[tokio::test]
async fn values_of_sql() -> Result<()> {
    for (database, db) in sql_databases().await? {
        let facade = db.database();
        let ids: Vec<i32> =
            facade.sql_query::<i32>(sql!("SELECT blog_id FROM blogs ORDER BY blog_id")).to_array_async().await?;
        assert_eq!(ids, [1, 2, 3, 4]);
        let ratings = facade.sql_query::<Option<i32>>(sql!("SELECT rating AS value FROM blogs"));
        assert_eq!(ratings.where_(|r| r.eq(None)).count_async().await?, 1);
        assert_eq!(ratings.order_by_descending(|r| r).where_(|r| r.ne(None)).first_async().await?, Some(40));
        let texts: Vec<String> =
            facade.sql_query_raw::<String>("SELECT {0} AS value", ("it's {0}",)).to_array_async().await?;
        assert_eq!(texts, ["it's {0}"]);

        // Structs.
        let sql = "SELECT rating, address AS name, blog_id FROM blogs WHERE blog_id <> {0}";
        let rows = facade.sql_query_raw::<BlogRow>(sql, (2,));
        let row =
            |id: i32| BlogRow { blog_id: id, name: format!("{id}.example"), rating: (id != 3).then_some(id * 10) };
        assert_eq!(rows.order_by(|r| r.blog_id).to_array_async().await?, [row(1), row(3), row(4)]);
        assert_eq!(rows.where_(|r| r.rating.eq(None)).to_array_async().await?, [row(3)]);
        let names = rows.join(&db.posts, |r| r.blog_id, |p| p.blog_id, |r, p| (r.name, p.title));
        assert_eq!(names.count_async().await?, 5);

        // A value that isn't what the type says.
        let error =
            facade.sql_query::<i32>(sql!("SELECT rating AS value FROM blogs")).to_list_async().await.unwrap_err();
        assert!(error.message().contains("value"), "{error}");
        if is_sqlite(&database) {
            let error = facade.sql_query::<i32>(sql!("SELECT 'a'")).to_list_async().await.unwrap_err();
            assert!(!error.message().is_empty(), "{error}");
        }
    }
    Ok(())
}

#[tokio::test]
async fn parameters() -> Result<()> {
    for (database, db) in sql_databases().await? {
        // Never a part of the SQL.
        let evil = "x'; DROP TABLE blogs; --";
        let sql = sql!("SELECT * FROM blogs WHERE address = {evil} OR address = {evil} OR blog_id = {1 + 1}");
        assert_eq!(sql.arguments().len(), 2);
        assert_eq!(db.blogs.from_sql(sql).count_async().await?, 1);
        let insert = sql!("INSERT INTO blogs (address, rating) VALUES ({evil}, {None::<i32>})");
        assert_eq!(db.database().execute_sql_async(insert).await?, 1);
        assert_eq!(db.blogs.where_(|b| b.url.eq(evil)).count_async().await?, 1);
        let text = database.lines.sql().join("\n");
        assert!(!text.contains("DROP"), "{text}");

        // Of all types.
        let guid = Guid::new_guid();
        let date = DateOnly::new(2024, 2, 29)?;
        let moment = DateTime::new_hms(2025, 1, 2, 3, 4, 5)?.specify_kind(DateTimeKind::Utc);
        if !is_sqlite(&database) {
            let facade = db.database();
            assert_eq!(facade.sql_query::<Guid>(sql!("SELECT {guid} AS value")).single_async().await?, guid);
            assert_eq!(facade.sql_query::<DateOnly>(sql!("SELECT {date} AS value")).single_async().await?, date);
            assert_eq!(facade.sql_query::<DateTime>(sql!("SELECT {moment} AS value")).single_async().await?, moment);
            let sql = sql!("SELECT {true} AS value WHERE {vec![1_u8, 2]} = '\\x0102'::bytea");
            assert!(facade.sql_query::<bool>(sql).single_async().await?);
        } else {
            let facade = db.database();
            assert_eq!(facade.sql_query::<Guid>(sql!("SELECT {guid}")).to_array_async().await?, [guid]);
            assert_eq!(facade.sql_query::<DateOnly>(sql!("SELECT {date}")).to_array_async().await?, [date]);
            let sql = sql!("SELECT {true} AS value WHERE {vec![1_u8, 2]} = x'0102'");
            assert!(facade.sql_query::<bool>(sql).single_async().await?);
        }

        // Braces, and mistakes.
        let sql = sql!("SELECT '{{' || {\"a\"} || '}}' AS value");
        assert_eq!(db.database().sql_query::<String>(sql).single_async().await?, "{a}");
        for (sql, message) in [
            ("DELETE FROM blogs WHERE blog_id = {1}", "greater than or equal to zero and less than the size"),
            ("DELETE FROM blogs WHERE blog_id = {", "not in a correct format"),
            ("DELETE FROM blogs WHERE blog_id = }", "not in a correct format"),
            ("DELETE FROM blogs WHERE blog_id = {id}", "not in a correct format"),
        ] {
            let error = db.database().execute_sql_raw_async(sql, (1,)).await.unwrap_err();
            assert!(error.message().contains(message), "{sql}: {error}");
            assert!(error.is(&ExceptionKind::FormatException), "{error:?}");
            assert_eq!(db.blogs.from_sql_raw(sql, (1,)).to_list_async().await.unwrap_err().message(), error.message());
        }
        assert_eq!(db.blogs.count_async().await?, 5);
    }
    Ok(())
}

#[tokio::test]
async fn commands() -> Result<()> {
    for (_, db) in sql_databases().await? {
        let facade = db.database();
        let (id, rating) = (1, 7);
        let update = sql!("UPDATE blogs SET rating = {rating} WHERE blog_id > {id}");
        assert_eq!(facade.execute_sql_async(update).await?, 3);
        assert_eq!(facade.execute_sql_raw_async("DELETE FROM posts WHERE blog_id = 99", ()).await?, 0);
        assert_eq!(facade.execute_sql_raw_async("DELETE FROM posts WHERE blog_id = {0}", (1,)).await?, 3);
        // Statements that aren't changes have no rows.
        assert_eq!(facade.execute_sql_raw_async("CREATE TABLE extra (id INTEGER, name TEXT)", ()).await?, 0);
        assert_eq!(facade.execute_sql_raw_async("SELECT * FROM blogs", ()).await?, 0);

        // Several statements, with a parameter in more than one of them.
        let (first, second) = ("one; two", 2);
        let script = sql!(
            "INSERT INTO extra VALUES (1, {first}), ({second}, 'a;b'); -- a comment;
             INSERT INTO extra SELECT {second} + id, {first} FROM extra WHERE name = 'a;b';
             UPDATE extra SET id = id * 10;"
        );
        assert_eq!(facade.execute_sql_async(script).await?, 6);
        let names = facade.sql_query::<String>(sql!("SELECT name AS value FROM extra ORDER BY id"));
        assert_eq!(names.to_array_async().await?, ["one; two", "a;b", "one; two"]);

        // In a transaction.
        let transaction = facade.begin_transaction_async().await?;
        assert_eq!(facade.execute_sql_raw_async("DELETE FROM extra", ()).await?, 3);
        assert_eq!(facade.execute_sql_raw_async("INSERT INTO extra VALUES (1, 'x'); DELETE FROM extra", ()).await?, 2);
        transaction.rollback_async().await?;
        assert_eq!(names.to_list_async().await?.len(), 3);
        // Empty ones.
        for sql in ["", " ; ;", "-- nothing"] {
            assert_eq!(facade.execute_sql_raw_async(sql, ()).await?, 0, "{sql:?}");
        }
    }
    Ok(())
}

#[tokio::test]
async fn errors() -> Result<()> {
    for (database, db) in sql_databases().await? {
        let secret = "secret text";
        // The SQL and the values may be private, so they aren't in the message.
        let bad = [
            "SELECT * FROM missing_table WHERE a = {0}",
            "SELEKT 'secret text', {0}",
            "INSERT INTO blogs (blog_id, address) VALUES (1, {0})",
            "INSERT INTO posts (title, blog_id) VALUES ({0}, 1); SELEKT 'secret text'",
        ];
        for sql in bad {
            let error = db.database().execute_sql_raw_async(sql, (secret,)).await.unwrap_err();
            assert!(error.is(&ExceptionKind::DbException), "{sql}: {error}");
            assert!(!format!("{error}\n{error:?}").contains(secret), "{sql}: {error:?}");
            let error = db.blogs.from_sql_raw(sql, (secret,)).to_list_async().await.unwrap_err();
            assert!(!format!("{error}\n{error:?}").contains(secret), "{sql}: {error:?}");
        }
        let lines = database.lines.take("").join("\n");
        assert!(lines.contains("Failed executing DbCommand"), "{lines}");
        assert_eq!(db.blogs.count_async().await?, 4);

        let sql = sql!("SELECT blog_id, rating FROM blogs");
        let error = db.blogs.from_sql(sql).to_list_async().await.unwrap_err();
        let message =
            "The required column 'address' was not present in the results of a 'from_sql' or 'sql_query' operation.";
        assert_eq!(error.message(), message);
        // Also if there are no rows.
        let sql = sql!("SELECT blog_id, rating FROM blogs WHERE blog_id = 77");
        assert_eq!(db.blogs.from_sql(sql).to_list_async().await.unwrap_err().message(), message);
        let error = db.blogs.from_sql(sql!("DELETE FROM posts")).to_list_async().await.unwrap_err();
        assert!(error.message().contains("was not present"), "{error}");
    }
    Ok(())
}

#[tokio::test]
async fn a_script_that_fails_in_the_middle() -> Result<()> {
    for (database, db) in sql_databases().await? {
        let script =
            "INSERT INTO blogs (address) VALUES ('new'); INSERT INTO blogs (blog_id, address) VALUES (1, 'twice')";
        db.database().execute_sql_raw_async(script, ()).await.unwrap_err();
        // PostgreSQL runs the statements in a transaction of their own.
        let left = usize::from(is_sqlite(&database));
        assert_eq!(db.blogs.where_(|b| b.url.eq("new")).count_async().await?, left);
        let transaction = db.database().begin_transaction_async().await?;
        db.database().execute_sql_raw_async(script, ()).await.unwrap_err();
        transaction.rollback_async().await?;
        assert_eq!(db.blogs.where_(|b| b.url.eq("new")).count_async().await?, left);
    }
    Ok(())
}

#[tokio::test]
async fn text_of_the_statements() -> Result<()> {
    let (database, db) = sql_databases().await?.remove(0);
    let sql = || database.lines.sql().pop().unwrap();
    let id = 2;
    let blogs = db.blogs.from_sql(sql!("SELECT * FROM blogs WHERE blog_id > {id}"));
    blogs.to_list_async().await?;
    // Exactly the SQL of the application.
    assert_eq!(sql(), "SELECT * FROM blogs WHERE blog_id > @p0");
    blogs.where_(|b| b.rating.gt(5)).order_by(|b| b.url).to_list_async().await?;
    assert_eq!(
        sql(),
        r#"SELECT "b"."blog_id", "b"."address", "b"."rating"
FROM (
    SELECT * FROM blogs WHERE blog_id > @p0
) AS "b"
WHERE "b"."rating" > @p1
ORDER BY "b"."address";"#
    );
    db.database().sql_query::<i32>(sql!("SELECT 1 AS value")).where_(|v| v.gt(0)).to_list_async().await?;
    assert!(sql().starts_with("SELECT \"s\".\"value\"\nFROM (\n    SELECT 1 AS value\n) AS \"s\""));
    db.database().execute_sql_async(sql!("UPDATE blogs SET rating = {id}; DELETE FROM posts")).await?;
    assert_eq!(sql(), "UPDATE blogs SET rating = @p0; DELETE FROM posts");
    Ok(())
}

/// What SQL has set for the connection must not reach whoever gets it from the
/// pool next.
#[tokio::test]
async fn connections_are_clean_after_sql() -> Result<()> {
    for (database, db) in sql_databases().await? {
        let set = match is_sqlite(&database) {
            true => "PRAGMA case_sensitive_like = ON; CREATE TEMP TABLE leftover (id INTEGER)",
            false => {
                "SET TIME ZONE 'Asia/Kathmandu'; CREATE TEMP TABLE leftover (id INTEGER); SELECT pg_advisory_lock(77)"
            }
        };
        db.database().execute_sql_raw_async(set, ()).await?;
        for _ in 0..3 {
            let other = database.context();
            let look = other.database().sql_query_raw::<i32>("SELECT id AS value FROM leftover", ());
            look.to_list_async().await.unwrap_err();
        }
        if is_sqlite(&database) {
            let like = db.database().sql_query_raw::<bool>("SELECT 'a' LIKE 'A' AS value", ()).single_async().await?;
            assert!(like);
        } else {
            let zone = "SELECT current_setting('TimeZone') AS value";
            let zone = db.database().sql_query_raw::<String>(zone, ()).single_async().await?;
            assert_ne!(zone, "Asia/Kathmandu");
            let locks = "SELECT COUNT(*) AS value FROM pg_locks WHERE locktype = 'advisory' AND objid = 77";
            assert_eq!(db.database().sql_query_raw::<i64>(locks, ()).single_async().await?, 0);
        }
        // With a connection that the application has opened, it stays.
        db.database().open_connection_async().await?;
        db.database().execute_sql_raw_async("CREATE TEMP TABLE leftover (id INTEGER)", ()).await?;
        db.database().execute_sql_raw_async("INSERT INTO leftover VALUES (1)", ()).await?;
        let count = "SELECT COUNT(*) AS value FROM leftover";
        assert_eq!(db.database().sql_query_raw::<i64>(count, ()).single_async().await?, 1);
        db.database().close_connection()?;
        db.database().sql_query_raw::<i64>(count, ()).to_list_async().await.unwrap_err();
    }
    Ok(())
}

#[tokio::test]
async fn sql_in_memory() -> Result<()> {
    let mut all = databases().await?;
    let (_, db) = all.remove(all.iter().position(|(d, _)| d.is_in_memory()).unwrap());
    let error = db.blogs.from_sql(sql!("SELECT * FROM blogs")).to_list_async().await.unwrap_err();
    assert!(error.message().contains("in-memory provider can't run SQL"), "{error}");
    let error = db.database().execute_sql_async(sql!("DELETE FROM blogs")).await.unwrap_err();
    assert!(error.message().contains("Relational-specific methods can only be used"), "{error}");
    let error = db.database().sql_query::<i32>(sql!("SELECT 1 AS value")).to_list_async().await.unwrap_err();
    assert!(!error.message().is_empty());
    Ok(())
}

/// Transactions belong to `begin_transaction_async`. One that SQL starts is
/// rolled back when the connection is closed, and not continued by whoever
/// gets the connection next.
#[tokio::test]
async fn transactions_of_sql_end_with_the_connection() -> Result<()> {
    for (database, db) in sql_databases().await? {
        for script in ["BEGIN", "BEGIN; DELETE FROM posts"] {
            let result = db.database().execute_sql_raw_async(script, ()).await;
            println!("{script}: {result:?}");
            let other = database.context();
            other.blogs.add(Blog { url: script.into(), ..Default::default() })?;
            other.save_changes_async().await?;
            let third = database.context();
            assert_eq!(third.blogs.where_(|b| b.url.eq(script)).count_async().await?, 1);
            assert_eq!(third.posts.count_async().await?, 8);
        }
        // A look from outside.
        if let Kind::Sqlite(file) = &database.kind {
            assert_eq!(file.count("blogs"), 6);
            assert_eq!(file.count("posts"), 8);
        }
    }
    Ok(())
}

/// Nothing has changed when SQL doesn't return what it should.
#[tokio::test]
async fn missing_columns_are_found_before_the_statement_runs() -> Result<()> {
    for (database, db) in sql_databases().await? {
        for in_transaction in [false, true] {
            let transaction = match in_transaction {
                true => Some(db.database().begin_transaction_async().await?),
                false => None,
            };
            for sql in [
                "INSERT INTO blogs (address) VALUES ('new') RETURNING blog_id",
                "DELETE FROM posts RETURNING post_id, 1 AS more",
                "DELETE FROM posts",
            ] {
                let error = db.blogs.from_sql_raw(sql, ()).to_list_async().await.unwrap_err();
                assert!(error.message().contains("was not present"), "{sql}: {error}");
                let error = db.blogs.from_sql_raw(sql, ()).as_async_enumerable().next_async().await.unwrap();
                error.unwrap_err();
                assert_eq!((db.blogs.count_async().await?, db.posts.count_async().await?), (4, 8), "{sql}");
            }
            drop(transaction);
        }
        // The statement was compiled before the column was there.
        let insert = "INSERT INTO extra (id) VALUES (1) RETURNING *";
        let create = "CREATE TABLE extra (id INTEGER)";
        db.database().execute_sql_raw_async(create, ()).await?;
        db.database().open_connection_async().await?;
        db.database().sql_query_raw::<BlogId>(&insert.replace('*', "id AS blog_id"), ()).to_list_async().await?;
        db.database().sql_query_raw::<BlogId>(insert, ()).to_list_async().await.unwrap_err();
        let other = database.context();
        other.database().execute_sql_raw_async("ALTER TABLE extra ADD COLUMN blog_id INTEGER DEFAULT 7", ()).await?;
        let ids = db.database().sql_query_raw::<BlogId>(insert, ()).to_array_async().await?;
        assert_eq!(ids, [BlogId { blog_id: 7 }]);
        db.database().close_connection()?;
    }
    Ok(())
}

#[derive(Debug, Projection, PartialEq)]
struct BlogId {
    blog_id: i32,
}

#[tokio::test]
async fn placeholders_in_quotes_are_errors() -> Result<()> {
    for (_, db) in sql_databases().await? {
        // `sql!` doesn't compile then.
        let keep = "1.example";
        for sql in ["DELETE FROM blogs WHERE address NOT LIKE '%{0}%'", "DELETE FROM blogs WHERE address <> '{0}';"] {
            db.database().execute_sql_raw_async(sql, (keep,)).await.unwrap_err();
            assert_eq!(db.blogs.count_async().await?, 4);
        }
        let blogs = db.blogs.from_sql_raw("SELECT * FROM blogs WHERE address LIKE '%{0}%'", (keep,));
        blogs.to_list_async().await.unwrap_err();
        blogs.where_(|b| b.blog_id.gt(0)).to_list_async().await.unwrap_err();
        db.database().execute_sql_raw_async("SELECT 1; SELECT '{0}'", (keep,)).await.unwrap_err();
        // What works.
        let part = "1.ex";
        let blogs = db.blogs.from_sql(sql!("SELECT * FROM blogs WHERE address LIKE {format!(\"%{part}%\")}"));
        assert_eq!(blogs.count_async().await?, 1);
        // Values that have no placeholder at all aren't sent.
        assert_eq!(db.blogs.from_sql_raw("SELECT * FROM blogs WHERE blog_id < {1}", (1, 3)).count_async().await?, 2);
    }
    Ok(())
}
