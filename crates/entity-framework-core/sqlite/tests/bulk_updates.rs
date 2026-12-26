//! `execute_update_async` and `execute_delete_async`, on SQLite and in memory,
//! and on PostgreSQL if `RUSTNET_TEST_POSTGRES` is a connection string without
//! a database.

mod common;

use common::Database;
use rustnet_entity_framework_core::*;
use rustnet_entity_framework_core_sqlite::*;
use rustnet_system::{
    DateOnly, DateTime, DateTimeKind, DateTimeOffset, Decimal, ExceptionKind, Guid, Random, Result, TimeOnly, TimeSpan,
};

#[derive(Debug, Entity, Default, Clone, PartialEq)]
struct Blog {
    blog_id: i32,
    url: String,
    rating: Option<i32>,
}

#[derive(Debug, Entity, Default, Clone, PartialEq)]
struct Post {
    post_id: i32,
    title: String,
    /// Not a navigation, so the order of deletes makes no difference.
    blog: i32,
    likes: i32,
    note: Option<String>,
    small: i16,
}

/// With a key of two columns.
#[derive(Debug, Entity, Default, Clone, PartialEq)]
struct Tag {
    #[key]
    post: i32,
    #[key]
    name: String,
    weight: f64,
}

#[derive(Debug, Entity, Default, Clone, PartialEq)]
#[keyless]
struct Entry {
    text: String,
    count: i32,
}

#[derive(Debug, Entity, Default, Clone, PartialEq)]
#[keyless]
struct PostView {
    title: String,
}

/// One property of each type.
#[derive(Debug, Entity, Default, Clone, PartialEq)]
struct Value {
    value_id: i32,
    boolean: bool,
    tiny: i8,
    byte: u8,
    short: i16,
    word: u16,
    int: i32,
    uint: u32,
    long: i64,
    ulong: u64,
    single: f32,
    double: f64,
    decimal: Decimal,
    text: String,
    bytes: Vec<u8>,
    guid: Guid,
    moment: DateTime,
    offset: DateTimeOffset,
    date: DateOnly,
    time: TimeOnly,
    span: TimeSpan,
    maybe: Option<i32>,
    maybe_text: Option<String>,
}

#[derive(DbContext)]
struct Db {
    context: DbContext,
    blogs: DbSet<Blog>,
    posts: DbSet<Post>,
    tags: DbSet<Tag>,
    entries: DbSet<Entry>,
    views: DbSet<PostView>,
    values: DbSet<Value>,
}

impl Db {
    fn on_model_creating(model: &mut ModelBuilder) -> Result<()> {
        model.entity::<PostView>().to_view("post_views");
        Ok(())
    }
}

fn posts() -> Vec<Post> {
    (1..=30)
        .map(|i| Post {
            post_id: i,
            title: format!("{} {}", ["News", "Tips", "news"][i as usize % 3], i % 7),
            blog: 1 + i * i % 6,
            likes: i * 7 % 11 - 3,
            note: (i % 4 != 0).then(|| format!("note {}", i % 5)),
            small: i as i16,
        })
        .collect()
}

fn blogs() -> Vec<Blog> {
    (1..=5).map(|i| Blog { blog_id: i, url: format!("{i}.example"), rating: (i % 3 != 0).then_some(i % 4) }).collect()
}

fn tags() -> Vec<Tag> {
    let tag = |i: i32| Tag { post: i / 2, name: ["a", "b"][i as usize % 2].into(), weight: f64::from(i) * 0.5 };
    (2..20).map(tag).collect()
}

async fn fill(db: &Db) -> Result<()> {
    db.blogs.execute_delete_async().await?;
    db.posts.execute_delete_async().await?;
    db.tags.execute_delete_async().await?;
    db.change_tracker().clear();
    db.blogs.add_range(blogs())?;
    db.posts.add_range(posts())?;
    db.tags.add_range(tags())?;
    db.save_changes_async().await?;
    db.change_tracker().clear();
    Ok(())
}

async fn databases() -> Result<Vec<(Database<Db>, Db)>> {
    let mut all = Vec::new();
    for database in common::databases::<Db>().await? {
        let db = database.context();
        fill(&db).await?;
        database.lines.sql();
        all.push((database, db));
    }
    Ok(all)
}

async fn all_posts(db: &Db) -> Result<Vec<Post>> {
    db.posts.as_no_tracking().order_by(|p| p.post_id).to_list_async().await.map(Into::into)
}

async fn all_tags(db: &Db) -> Result<Vec<Tag>> {
    db.tags.as_no_tracking().order_by(|t| t.post).then_by(|t| t.name).to_list_async().await.map(Into::into)
}

#[tokio::test]
async fn updates_rows() -> Result<()> {
    for (_, db) in databases().await? {
        let count = db
            .posts
            .where_(|p| p.likes.gt(3))
            .execute_update_async(|s| {
                s.set_property(|p| p.title, "Popular")
                    .set_property(|p| p.note, None)
                    // Values are those from before the update.
                    .set_property_with(|p| p.likes, |p| p.small.cast::<i32>() + p.title.length())
                    .set_property_with(|p| p.small, |p| p.small + 1)
            })
            .await?;
        let mut expected = posts();
        for post in expected.iter_mut().filter(|p| p.likes > 3) {
            post.likes = i32::from(post.small) + post.title.len() as i32;
            post.title = "Popular".into();
            post.note = None;
            post.small += 1;
        }
        assert_eq!(count, expected.iter().filter(|p| p.title == "Popular").count());
        assert_eq!(all_posts(&db).await?, expected);

        // Without rows, and all of them.
        let none = db.posts.where_(|p| p.likes.gt(1000));
        assert_eq!(none.execute_update_async(|s| s.set_property(|p| p.likes, 1)).await?, 0);
        assert_eq!(db.posts.execute_update_async(|s| s.set_property(|p| p.note, "x".to_owned())).await?, 30);
        assert_eq!(db.posts.where_(|p| p.note.eq("x")).count_async().await?, 30);
        // Swaps two columns.
        let second = db.posts.where_(|p| p.post_id.eq(2));
        let swap = second.execute_update_async(|s| {
            s.set_property_with(|p| p.blog, |p| p.likes).set_property_with(|p| p.likes, |p| p.blog)
        });
        let before = all_posts(&db).await?[1].clone();
        assert_eq!(swap.await?, 1);
        let after = all_posts(&db).await?[1].clone();
        assert_eq!((after.blog, after.likes), (before.likes, before.blog));
    }
    Ok(())
}

#[tokio::test]
async fn deletes_rows() -> Result<()> {
    for (_, db) in databases().await? {
        assert_eq!(db.posts.where_(|p| p.note.eq(None)).execute_delete_async().await?, 7);
        let expected: Vec<_> = posts().into_iter().filter(|p| p.note.is_some()).collect();
        assert_eq!(all_posts(&db).await?, expected);
        // The first ones in an order.
        let first = db.posts.order_by_descending(|p| p.post_id).skip(1).take(3);
        assert_eq!(first.execute_delete_async().await?, 3);
        let expected: Vec<_> = expected.into_iter().filter(|p| ![29, 27, 26].contains(&p.post_id)).collect();
        assert_eq!(all_posts(&db).await?, expected);
        // Which have a partner.
        let of_blogs = db.posts.join(&db.blogs.where_(|b| b.rating.ne(None)), |p| p.blog, |b| b.blog_id, |p, _| p);
        let with_blog = |p: &Post| blogs().iter().any(|b| b.blog_id == p.blog && b.rating.is_some());
        let count = expected.iter().filter(|p| with_blog(p)).count();
        assert_eq!(of_blogs.execute_delete_async().await?, count);
        let expected: Vec<_> = expected.into_iter().filter(|p| !with_blog(p)).collect();
        assert_eq!(all_posts(&db).await?, expected);
        assert_eq!(db.posts.execute_delete_async().await?, expected.len());
        assert_eq!(db.posts.execute_delete_async().await?, 0);
        assert_eq!(db.blogs.count_async().await?, 5);
    }
    Ok(())
}

#[tokio::test]
async fn keys_of_two_columns() -> Result<()> {
    for (_, db) in databases().await? {
        let last = db.tags.order_by_descending(|t| t.weight).take(4);
        assert_eq!(last.execute_update_async(|s| s.set_property_with(|t| t.weight, |t| -t.weight)).await?, 4);
        let mut expected = tags();
        expected[14..].iter_mut().for_each(|t| t.weight = -t.weight);
        assert_eq!(all_tags(&db).await?, expected);
        assert_eq!(db.tags.order_by(|t| t.weight).take(4).execute_delete_async().await?, 4);
        expected.truncate(14);
        assert_eq!(all_tags(&db).await?, expected);
        // A part of the key can change.
        let renamed = db.tags.where_(|t| t.name.eq("a")).take(100);
        assert_eq!(renamed.execute_update_async(|s| s.set_property(|t| t.name, "c")).await?, 7);
        assert_eq!(db.tags.find_async((3, "c")).await?.unwrap().read().weight, 3.0);
        assert!(db.tags.find_async((3, "a")).await?.is_none());
    }
    Ok(())
}

#[tokio::test]
async fn values_of_a_joined_table() -> Result<()> {
    for (_, db) in databases().await? {
        let url = |blog: i32| blogs().into_iter().find(|b| b.blog_id == blog).map(|b| b.url);
        // The table is the first one of the join, then the second one.
        let pairs = db.posts.join(&db.blogs, |p| p.blog, |b| b.blog_id, |p, b| (p, b));
        let count =
            pairs.execute_update_async(|s| s.set_property_with(|(p, _)| p.title, |(p, b)| b.url + "/" + p.title));
        let mut expected = posts();
        for post in &mut expected {
            if let Some(url) = url(post.blog) {
                post.title = format!("{url}/{}", post.title);
            }
        }
        assert_eq!(count.await?, posts().iter().filter(|p| p.blog <= 5).count());
        assert_eq!(all_posts(&db).await?, expected);

        let pairs = db.blogs.join(&db.posts, |b| b.blog_id, |p| p.blog, |b, p| (b, p)).where_(|(b, _)| b.rating.gt(0));
        pairs.execute_update_async(|s| s.set_property_with(|(_, p)| p.note, |(b, _)| b.url.to_nullable())).await?;
        for post in &mut expected {
            if blogs().iter().any(|b| b.blog_id == post.blog && b.rating > Some(0)) {
                post.note = url(post.blog);
            }
        }
        assert_eq!(all_posts(&db).await?, expected);

        // A left join, with a value for those without a partner.
        let pairs = db.posts.left_join(&db.blogs, |p| p.blog, |b| b.blog_id, |p, b| (p, b));
        let value = pairs.execute_update_async(|s| {
            s.set_property_with(|(p, _)| p.likes, |(_, b)| b.map(|b| b.blog_id).get_value_or_default(-1))
        });
        assert_eq!(value.await?, 30);
        expected.iter_mut().for_each(|p| p.likes = if p.blog <= 5 { p.blog } else { -1 });
        assert_eq!(all_posts(&db).await?, expected);

        // Totals of a group.
        let totals = db.tags.group_by(|t| t.post).select(|g| (g.key, g.count()));
        let pairs = db.posts.join(&totals, |p| p.post_id, |t| t.0, |p, t| (p, t.1));
        let count = pairs.execute_update_async(|s| s.set_property_with(|(p, _)| p.likes, |(_, count)| count));
        assert_eq!(count.await?, 9);
        expected[..9].iter_mut().for_each(|p| p.likes = 2);
        assert_eq!(all_posts(&db).await?, expected);

        // One row with many partners is changed once.
        let pairs = db.blogs.join(&db.posts, |b| b.blog_id, |p| p.blog, |b, _| b);
        let count = pairs.execute_update_async(|s| s.set_property_with(|b| b.rating, |b| b.blog_id.to_nullable()));
        let with_posts = blogs().iter().filter(|b| posts().iter().any(|p| p.blog == b.blog_id)).count();
        assert_eq!(count.await?, with_posts);
    }
    Ok(())
}

/// The key isn't among the columns, so the query needs more of them.
#[tokio::test]
async fn columns_without_the_key() -> Result<()> {
    for (_, db) in databases().await? {
        let first = db.posts.order_by(|p| p.post_id).take(5).select(|p| (p.title, p.likes));
        assert_eq!(first.execute_update_async(|s| s.set_property(|r| r.0, "first")).await?, 5);
        assert_eq!(db.posts.where_(|p| p.title.eq("first") & p.post_id.le(5)).count_async().await?, 5);
        // On both sides of a join.
        let left = db.posts.order_by(|p| p.post_id).take(8).select(|p| (p.blog, p.note));
        let right = db.blogs.order_by(|b| b.blog_id).take(3).select(|b| (b.url, b.blog_id));
        let pairs = left.join(&right, |l| l.0, |r| r.1, |l, r| (r.0, l.1, l.0)).where_(|r| r.0.ne("2.example"));
        let count = pairs.execute_update_async(|s| s.set_property_with(|r| r.1, |r| (r.0 + "!").to_nullable())).await?;
        let expected = |p: &Post| p.post_id <= 8 && [1, 3].contains(&p.blog);
        assert_eq!(count, posts().iter().filter(|p| expected(p)).count());
        for post in all_posts(&db).await? {
            let note = format!("{}.example!", post.blog);
            assert_eq!(post.note.as_deref() == Some(&*note), expected(&post), "{post:?}");
        }
        let blogs = pairs.execute_update_async(|s| s.set_property(|r| r.0, "of the blog")).await?;
        assert_eq!(db.blogs.where_(|b| b.url.eq("of the blog")).count_async().await?, blogs);

        let distinct = db.posts.select(|p| (p.post_id, p.likes)).distinct();
        assert_eq!(distinct.execute_update_async(|s| s.set_property_with(|r| r.1, |r| r.0)).await?, 30);
        let distinct = distinct.order_by(|r| r.0).take(2).distinct();
        assert_eq!(distinct.execute_update_async(|s| s.set_property(|r| r.1, 77)).await?, 2);
        let distinct = db.posts.select(|p| (p.title, p.likes)).distinct();
        let error = distinct.execute_update_async(|s| s.set_property(|r| r.1, 1)).await.unwrap_err();
        assert!(error.message().contains("primary key"), "{error}");
    }
    Ok(())
}

#[tokio::test]
async fn every_type() -> Result<()> {
    let moment = DateTime::new_hms(2025, 2, 3, 4, 5, 6)?.add_ticks(1_234_560)?.specify_kind(DateTimeKind::Utc);
    let value = Value {
        value_id: 0,
        boolean: true,
        tiny: -5,
        byte: 200,
        short: -300,
        word: 60_000,
        int: -70_000,
        uint: 4_000_000_000,
        long: i64::MIN,
        ulong: u64::MAX,
        single: 0.1,
        double: -1e300,
        decimal: "12345678901234567890.123456".parse()?,
        text: "it's \"é\"".into(),
        bytes: vec![0, 1, 255],
        guid: Guid::new_guid(),
        moment,
        offset: DateTimeOffset::new_with_offset(DateTime::new(2025, 2, 3)?, TimeSpan::ZERO)?,
        date: DateOnly::new(2024, 2, 29)?,
        time: TimeOnly::new_hms(23, 59, 58)?,
        span: TimeSpan::from_ticks(-1_234_560),
        maybe: Some(5),
        maybe_text: Some("a".into()),
    };
    for database in common::databases::<Db>().await? {
        let db = database.context();
        let defaults = || Value { moment, ..Default::default() };
        db.values.add_range([defaults(), defaults(), defaults()])?;
        db.save_changes_async().await?;
        db.change_tracker().clear();
        let v = value.clone();
        // Constants.
        let second = db.values.where_(|v| v.value_id.eq(2));
        let count = second.execute_update_async(|s| {
            s.set_property(|v| v.boolean, v.boolean)
                .set_property(|v| v.tiny, v.tiny)
                .set_property(|v| v.byte, v.byte)
                .set_property(|v| v.short, v.short)
                .set_property(|v| v.word, v.word)
                .set_property(|v| v.int, v.int)
                .set_property(|v| v.uint, v.uint)
                .set_property(|v| v.long, v.long)
                .set_property(|v| v.ulong, v.ulong)
                .set_property(|v| v.single, v.single)
                .set_property(|v| v.double, v.double)
                .set_property(|v| v.decimal, v.decimal)
                .set_property(|v| v.text, v.text)
                .set_property(|v| v.bytes, v.bytes)
                .set_property(|v| v.guid, v.guid)
                .set_property(|v| v.moment, v.moment)
                .set_property(|v| v.offset, v.offset)
                .set_property(|v| v.date, v.date)
                .set_property(|v| v.time, v.time)
                .set_property(|v| v.span, v.span)
                .set_property(|v| v.maybe, v.maybe)
                .set_property(|v| v.maybe_text, v.maybe_text)
        });
        assert_eq!(count.await?, 1);
        let read = |id: i32| db.values.as_no_tracking().where_(move |v| v.value_id.eq(id));
        assert_eq!(read(2).single_async().await?, Value { value_id: 2, ..value.clone() });

        // Values of another row, and conditions.
        let others = db.values.where_(|v| v.value_id.eq(2));
        let pairs =
            db.values.where_(|v| v.value_id.eq(3)).join(&others, |a| a.value_id - 1, |b| b.value_id, |a, b| (a, b));
        let count = pairs.execute_update_async(|s| {
            s.set_property_with(|r| r.0.boolean, |r| r.1.boolean)
                .set_property_with(|r| r.0.tiny, |r| r.1.tiny)
                .set_property_with(|r| r.0.byte, |r| r.1.byte)
                .set_property_with(|r| r.0.short, |r| r.1.short)
                .set_property_with(|r| r.0.word, |r| r.1.word)
                .set_property_with(|r| r.0.int, |r| r.1.int)
                .set_property_with(|r| r.0.uint, |r| r.1.uint)
                .set_property_with(|r| r.0.long, |r| r.1.long)
                .set_property_with(|r| r.0.ulong, |r| r.1.ulong)
                .set_property_with(|r| r.0.single, |r| r.1.single)
                .set_property_with(|r| r.0.double, |r| r.1.double)
                .set_property_with(|r| r.0.decimal, |r| r.1.decimal)
                .set_property_with(|r| r.0.text, |r| r.1.text)
                .set_property_with(|r| r.0.bytes, |r| r.1.bytes)
                .set_property_with(|r| r.0.guid, |r| r.1.guid)
                .set_property_with(|r| r.0.moment, |r| r.1.moment)
                .set_property_with(|r| r.0.offset, |r| r.1.offset)
                .set_property_with(|r| r.0.date, |r| r.1.date)
                .set_property_with(|r| r.0.time, |r| r.1.time)
                .set_property_with(|r| r.0.span, |r| r.1.span)
                .set_property_with(|r| r.0.maybe, |r| r.1.maybe)
                .set_property_with(|r| r.0.maybe_text, |r| r.1.maybe_text)
        });
        assert_eq!(count.await?, 1);
        assert_eq!(read(3).single_async().await?, Value { value_id: 3, ..value.clone() });
        db.values
            .execute_update_async(|s| {
                s.set_property_with(|v| v.boolean, |v| v.int.lt(0) & v.maybe.gt(9))
                    .set_property_with(|v| v.maybe_text, |v| v.maybe_text.get_value_or_default("b").to_nullable())
                    .set_property_with(|v| v.maybe, |v| v.maybe + v.int)
            })
            .await?;
        let all = db.values.as_no_tracking().order_by(|v| v.value_id).to_list_async().await?;
        assert!(all.iter().all(|v| !v.boolean));
        let texts: Vec<_> = all.iter().map(|v| v.maybe_text.as_deref()).collect();
        assert_eq!(texts, [Some("b"), Some("a"), Some("a")]);
        assert_eq!(all.iter().map(|v| v.maybe).collect::<Vec<_>>(), [None, Some(-69_995), Some(-69_995)]);
    }
    Ok(())
}

#[tokio::test]
async fn an_update_that_fails_changes_nothing() -> Result<()> {
    for (database, db) in databases().await? {
        // The last row can't have the same key.
        let last = db.posts.where_(|p| p.post_id.ge(29));
        let update = last.execute_update_async(|s| s.set_property(|p| p.post_id, 1));
        let error = update.await.unwrap_err();
        assert_eq!(error.is(&ExceptionKind::DbException), !database.is_in_memory(), "{error}");
        assert_eq!(all_posts(&db).await?, posts());
        // The context still works.
        assert_eq!(db.posts.execute_update_async(|s| s.set_property_with(|p| p.likes, |p| p.likes + 1)).await?, 30);
        if !matches!(database.kind, common::Kind::Sqlite(_)) {
            let too_large = db.posts.execute_update_async(|s| s.set_property_with(|p| p.small, |p| p.small * 1200));
            too_large.await.unwrap_err();
            assert_eq!(all_posts(&db).await?[0].small, 1);
        }
    }
    Ok(())
}

#[tokio::test]
async fn is_part_of_the_transaction() -> Result<()> {
    for (database, db) in databases().await? {
        if database.is_in_memory() {
            continue;
        }
        let transaction = db.database().begin_transaction_async().await?;
        assert_eq!(db.posts.execute_delete_async().await?, 30);
        db.blogs.execute_update_async(|s| s.set_property(|b| b.url, "")).await?;
        assert_eq!(db.posts.count_async().await?, 0);
        transaction.rollback_async().await?;
        assert_eq!(db.posts.count_async().await?, 30);
        let transaction = db.database().begin_transaction_async().await?;
        assert_eq!(db.posts.where_(|p| p.post_id.le(10)).execute_delete_async().await?, 10);
        transaction.commit_async().await?;
        assert_eq!(db.posts.count_async().await?, 20);
    }
    Ok(())
}

#[tokio::test]
async fn tracked_entities_stay() -> Result<()> {
    for (_, db) in databases().await? {
        let post = db.posts.find_async(1).await?.unwrap();
        let title = post.read().title.clone();
        db.posts.execute_update_async(|s| s.set_property(|p| p.title, "new")).await?;
        assert_eq!(post.read().title, title);
        db.entry(&post)?.reload_async().await?;
        assert_eq!(post.read().title, "new");
        // Tracking makes no difference to the statement.
        assert_eq!(db.posts.as_no_tracking().execute_delete_async().await?, 30);
        assert_eq!(db.entry(&post)?.state(), EntityState::Unchanged);
    }
    Ok(())
}

#[tokio::test]
async fn types_without_a_key() -> Result<()> {
    for (database, db) in databases().await? {
        let error = db.views.execute_delete_async().await.unwrap_err();
        assert!(error.message().contains("'PostView', but that entity type is not mapped to a table"), "{error}");
        let error = db.views.execute_update_async(|s| s.set_property(|v| v.title, "")).await.unwrap_err();
        assert!(error.message().contains("not mapped to a table"), "{error}");
        if database.is_in_memory() {
            assert_eq!(db.entries.execute_delete_async().await?, 0);
            continue;
        }
        let insert = sql!("INSERT INTO entries (text, count) VALUES ('a', 1), ('a', 1), ('b', 2), ('c', 3)");
        assert_eq!(db.database().execute_sql_async(insert).await?, 4);
        let small = db.entries.where_(|e| e.count.lt(3));
        let update = small.execute_update_async(|s| s.set_property_with(|e| e.count, |e| e.count * 10));
        assert_eq!(update.await?, 3);
        // `UPDATE` with another table needs no key either.
        let pairs = db.entries.join(&db.blogs, |e| e.count, |b| b.blog_id, |e, b| (e, b));
        assert_eq!(pairs.execute_update_async(|s| s.set_property_with(|(e, _)| e.text, |(_, b)| b.url)).await?, 1);
        assert_eq!(db.entries.where_(|e| e.text.eq("a")).execute_delete_async().await?, 2);
        let error = db.entries.take(1).execute_delete_async().await.unwrap_err();
        assert!(error.message().contains("cannot be performed on keyless entity type 'Entry'"), "{error}");
        let error = db.entries.take(1).execute_update_async(|s| s.set_property(|e| e.count, 1)).await.unwrap_err();
        assert!(error.message().contains("cannot be performed on keyless entity type 'Entry'"), "{error}");
        let rest = db.entries.as_no_tracking().order_by(|e| e.count).to_list_async().await?;
        assert_eq!(rest.iter().map(|e| (e.text.as_str(), e.count)).collect::<Vec<_>>(), [("3.example", 3), ("b", 20)]);
    }
    Ok(())
}

#[tokio::test]
async fn mistakes_are_errors() -> Result<()> {
    for (_, db) in databases().await? {
        let error = db.posts.execute_update_async(|s| s).await.unwrap_err();
        assert!(error.message().contains("at least one 'set_property'"), "{error}");
        let pairs = db.posts.join(&db.blogs, |p| p.blog, |b| b.blog_id, |p, b| (p, b));
        let update = pairs.execute_update_async(|s| s.set_property(|r| r.0.likes, 1).set_property(|r| r.1.url, ""));
        let error = update.await.unwrap_err();
        assert!(error.message().contains("different tables ('Post.likes' and 'Blog.url')"), "{error}");
        // Twice the same table is two tables.
        let pairs = db.blogs.join(&db.blogs, |a| a.blog_id, |b| b.blog_id, |a, b| (a, b));
        let update = pairs.execute_update_async(|s| s.set_property(|r| r.0.url, "").set_property(|r| r.1.url, ""));
        update.await.unwrap_err();
        let groups = db.posts.group_by(|p| p.likes).select(|g| (g.key, g.count()));
        let error = groups.execute_update_async(|s| s.set_property(|g| g.0, 1)).await.unwrap_err();
        assert!(error.message().contains("does not represent a valid property to be set"), "{error}");
        let error = groups.execute_update_async(|s| s.set_property(|g| g.1, 1)).await.unwrap_err();
        assert!(error.message().contains("does not represent a valid property to be set"), "{error}");
        let computed = db.posts.select(|p| (p.likes + 1, p.title));
        computed.execute_update_async(|s| s.set_property(|g| g.0, 1)).await.unwrap_err();
        assert_eq!(all_posts(&db).await?, posts());
    }
    Ok(())
}

#[tokio::test]
async fn sql() -> Result<()> {
    let (database, db) = databases().await?.remove(0);
    let sql = || database.lines.sql().pop().unwrap();
    db.posts.where_(|p| p.likes.gt(3)).order_by(|p| p.likes).execute_delete_async().await?;
    assert_eq!(sql(), "DELETE FROM \"posts\" AS \"p\"\nWHERE \"p\".\"likes\" > @p0;");
    db.posts.execute_delete_async().await?;
    assert_eq!(sql(), "DELETE FROM \"posts\" AS \"p\";");
    db.posts.order_by(|p| p.likes).take(3).execute_delete_async().await?;
    assert_eq!(
        sql(),
        r#"DELETE FROM "posts" AS "p0"
WHERE "p0"."post_id" IN (
    SELECT "p"."post_id"
    FROM "posts" AS "p"
    ORDER BY "p"."likes"
    LIMIT @p0
);"#
    );
    db.tags.take(3).execute_delete_async().await?;
    assert_eq!(
        sql(),
        r#"DELETE FROM "tags" AS "t0"
WHERE ("t0"."post", "t0"."name") IN (
    SELECT "t"."post", "t"."name"
    FROM "tags" AS "t"
    LIMIT @p0
);"#
    );
    let popular = db.posts.where_(|p| p.likes.gt(3));
    let update = popular.execute_update_async(|s| {
        s.set_property(|p| p.note, None).set_property_with(|p| p.likes, |p| p.likes + 1).set_property(|p| p.title, "a")
    });
    update.await?;
    assert_eq!(
        sql(),
        r#"UPDATE "posts" AS "p"
SET "note" = NULL,
    "likes" = "p"."likes" + @p0,
    "title" = @p1
WHERE "p"."likes" > @p2;"#
    );
    let pairs = db.posts.join(&db.blogs, |p| p.blog, |b| b.blog_id, |p, b| (p, b)).where_(|(p, _)| p.likes.gt(1));
    pairs.execute_update_async(|s| s.set_property_with(|(p, _)| p.title, |(_, b)| b.url)).await?;
    assert_eq!(
        sql(),
        r#"UPDATE "posts" AS "p"
SET "title" = "b"."url"
FROM "blogs" AS "b"
WHERE "p"."blog" = "b"."blog_id" AND "p"."likes" > @p0;"#
    );
    let first = db.posts.order_by(|p| p.likes).take(3);
    first.execute_update_async(|s| s.set_property_with(|p| p.title, |p| p.title.to_upper())).await?;
    assert_eq!(
        sql(),
        r#"UPDATE "posts" AS "p1"
SET "title" = UPPER("p0"."title")
FROM (
    SELECT "p"."post_id", "p"."title"
    FROM "posts" AS "p"
    ORDER BY "p"."likes"
    LIMIT @p0
) AS "p0"
WHERE "p1"."post_id" = "p0"."post_id";"#
    );
    Ok(())
}

/// Random queries that return each row of a table at most once, so that the
/// result doesn't depend on the database.
#[tokio::test]
async fn random_updates_agree() -> Result<()> {
    type Reading<T> = Queryable<T, NoTracking>;
    fn step(random: &mut Random, db: &Db, query: Reading<Post>) -> Reading<Post> {
        let number = random.next_max(5).unwrap();
        match random.next_max(9).unwrap() {
            0 => query.where_(|p| p.likes.gt(number - 2)),
            1 => query.where_(|p| p.note.eq(None) | p.title.contains("s")),
            2 => query.order_by(|p| p.likes).then_by_descending(|p| p.post_id).skip(number as usize).take(12),
            3 => query.distinct(),
            4 => query.select(|p| (p.likes + 1, p)).where_(|r| r.0.gt(number)).select(|r| r.1),
            5 => query.join(&db.blogs, |p| p.blog, |b| b.blog_id, |p, b| (p, b)).select(|r| r.0),
            6 => {
                let blogs = db.blogs.where_(|b| b.rating.gt(0));
                let joined = blogs.join(&query, |b| b.blog_id, |p| p.blog, |b, p| (b.rating, p));
                joined.where_(|r| r.0.ne(number)).select(|r| r.1).as_no_tracking()
            }
            7 => {
                let joined = query.left_join(&db.blogs, |p| p.likes, |b| b.blog_id, |p, b| (p, b));
                joined.where_(|(_, b)| b.is_null() | b.map(|b| b.rating).eq(None)).select(|(p, _)| p)
            }
            _ => query.order_by(|p| p.title),
        }
    }
    async fn change(random: &mut Random, db: &Db) -> Result<usize> {
        let mut query = db.posts.as_no_tracking();
        for _ in 0..random.next_max(5).unwrap() {
            query = step(random, db, query);
        }
        let number = random.next_max(5).unwrap();
        match random.next_max(6).unwrap() {
            0 => query.where_(|p| p.likes.lt(number)).execute_delete_async().await,
            1 => {
                let update = query.execute_update_async(|s| {
                    s.set_property_with(|p| p.likes, |p| p.likes % 5 + number)
                        .set_property_with(|p| p.note, |p| p.title.substring(1, 3).to_nullable())
                });
                update.await
            }
            2 => {
                let columns = query.select(|p| (p.title, p.likes));
                let update = columns.execute_update_async(|s| {
                    s.set_property_with(|r| r.0, |r| r.0.replace("s", "").substring(0, 8)).set_property(|r| r.1, number)
                });
                update.await
            }
            3 => {
                let pairs = query.left_join(&db.blogs, |p| p.blog, |b| b.blog_id, |p, b| (b, p.note, p.blog));
                let update = pairs.execute_update_async(|s| {
                    s.set_property_with(|r| r.1, |r| r.0.map(|b| b.url)).set_property_with(|r| r.2, |r| r.2 % 5 + 1)
                });
                update.await
            }
            4 => {
                let pairs = db.blogs.join(&query, |b| b.blog_id, |p| p.blog, |b, p| (b.url, p.title, p.likes));
                let pairs = pairs.where_(|r| r.2.ne(number));
                pairs.execute_update_async(|s| s.set_property_with(|r| r.1, |r| r.0 + "/" + r.1.substring(0, 2))).await
            }
            _ => query.order_by(|p| p.post_id).take(3).execute_delete_async().await,
        }
    }

    let databases = databases().await?;
    let seeds = std::env::var("SEEDS").map_or(100, |seeds| seeds.parse().unwrap());
    let mut changed = 0;
    for seed in 0..seeds {
        let mut results = Vec::new();
        for (database, db) in &databases {
            fill(db).await?;
            database.lines.sql();
            let mut random = Random::with_seed(seed);
            for _ in 0..4 {
                let count = change(&mut random, db).await;
                let sql = database.lines.sql().join("\n");
                let count = count.unwrap_or_else(|e| panic!("seed {seed}: {e}\n{sql}"));
                results.push((count, all_posts(db).await?, sql));
            }
        }
        let expected = &results[4..8];
        for (index, (count, posts, sql)) in results.iter().enumerate() {
            let (expected_count, expected, _) = &expected[index % 4];
            assert_eq!((count, posts), (expected_count, expected), "seed {seed}, {}: {sql}", index % 4);
            changed += usize::from(*count > 0);
        }
    }
    assert!(changed > seeds as usize * databases.len() * 2, "only {changed} statements have changed anything");
    Ok(())
}
