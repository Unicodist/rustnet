//! `select`, `distinct`, joins and `group_by`, on SQLite and in memory, and on
//! PostgreSQL if `RUSTNET_TEST_POSTGRES` is a connection string without a
//! database. All must agree with the same query in Rust.

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Debug;

use common::{Database, Kind};
use rustnet_entity_framework_core::query::QueryResult;
use rustnet_entity_framework_core::*;
use rustnet_entity_framework_core_in_memory::*;
use rustnet_system::{
    DateOnly, DateTime, DateTimeKind, DateTimeOffset, Decimal, ExceptionKind, Guid, Random, Result, TimeOnly, TimeSpan,
};

#[derive(Debug, Entity, Default, Clone)]
struct Blog {
    blog_id: i32,
    url: String,
    rating: Option<i32>,
    owner_id: Option<i64>,
    owner: Reference<Person>,
    posts: Collection<Post>,
}

#[derive(Debug, Entity, Default, Clone)]
struct Post {
    post_id: i32,
    title: String,
    blog_id: i32,
    blog: Reference<Blog>,
    /// Not a navigation, so it can be the id of nobody.
    author: Option<i32>,
    likes: i32,
    score: f64,
    weight: Option<f32>,
    is_draft: bool,
}

#[derive(Debug, Entity, Default, Clone)]
struct Person {
    person_id: i64,
    name: String,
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
}

#[derive(DbContext)]
struct Db {
    context: DbContext,
    blogs: DbSet<Blog>,
    posts: DbSet<Post>,
    people: DbSet<Person>,
    values: DbSet<Value>,
}

type Reading<T> = Queryable<T, NoTracking>;

fn people() -> Vec<Person> {
    ["Ann", "Bob", "Cid", "ann"]
        .into_iter()
        .zip(1..)
        .map(|(name, person_id)| Person { person_id, name: name.into() })
        .collect()
}

/// The last two have no posts.
fn blogs() -> Vec<Blog> {
    (1..=8)
        .map(|i| Blog {
            blog_id: i,
            url: format!("{}.example", ["a", "b", "c"][i as usize % 3]),
            rating: (i % 4 != 0).then_some(i % 3),
            owner_id: (i % 3 != 0).then_some(i64::from(i % 4 + 1)),
            ..Default::default()
        })
        .collect()
}

fn posts() -> Vec<Post> {
    (1..=40)
        .map(|i| Post {
            post_id: i,
            title: format!("{} {}", ["News", "Tips", "news"][i as usize % 3], i % 7),
            blog_id: 1 + i * i % 6,
            author: (i % 5 != 0).then_some(i % 6),
            likes: i * 7 % 11 - 3,
            score: f64::from(i % 8) * 0.5,
            weight: (i % 3 != 0).then_some((i % 4) as f32 * 0.25),
            is_draft: i % 4 == 1,
            ..Default::default()
        })
        .collect()
}

struct Fixture {
    databases: Vec<(Database<Db>, Db)>,
    blogs: Vec<Blog>,
    posts: Vec<Post>,
    people: Vec<Person>,
}

impl Fixture {
    async fn new() -> Result<Self> {
        let mut databases = Vec::new();
        for database in common::databases::<Db>().await? {
            let db = database.context();
            // The keys are given, so that all databases have the same.
            db.people.add_range(people())?;
            db.blogs.add_range(blogs())?;
            db.posts.add_range(posts())?;
            db.save_changes_async().await?;
            db.change_tracker().clear();
            database.lines.sql();
            databases.push((database, db));
        }
        Ok(Self { databases, blogs: blogs(), posts: posts(), people: people() })
    }

    /// The results in the order of the query.
    async fn ordered<T: QueryResult>(
        &self,
        name: &str,
        query: impl Fn(&Db) -> Reading<T>,
        expected: impl IntoIterator<Item = T::UntrackedResult>,
    ) where
        T::UntrackedResult: Debug,
    {
        self.check(name, query, expected, false).await;
    }

    /// The results in any order.
    async fn unordered<T: QueryResult>(
        &self,
        name: &str,
        query: impl Fn(&Db) -> Reading<T>,
        expected: impl IntoIterator<Item = T::UntrackedResult>,
    ) where
        T::UntrackedResult: Debug,
    {
        self.check(name, query, expected, true).await;
    }

    async fn check<T: QueryResult>(
        &self,
        name: &str,
        query: impl Fn(&Db) -> Reading<T>,
        expected: impl IntoIterator<Item = T::UntrackedResult>,
        sort: bool,
    ) where
        T::UntrackedResult: Debug,
    {
        let texts = |results: Vec<T::UntrackedResult>| {
            let mut texts: Vec<_> = results.iter().map(|r| format!("{r:?}")).collect();
            if sort {
                texts.sort();
            }
            texts
        };
        let expected = texts(expected.into_iter().collect());
        for (database, db) in &self.databases {
            let query = query(db);
            let sql = if database.is_in_memory() { "in memory".to_owned() } else { query.to_query_string().unwrap() };
            let fail = |e: rustnet_system::Exception| -> ! { panic!("{name}: {e}\n{sql}") };
            let results = query.to_array_async().await.unwrap_or_else(|e| fail(e));
            assert_eq!(texts(results), expected, "{name}: {sql}");
            assert_eq!(query.count_async().await.unwrap_or_else(|e| fail(e)), expected.len(), "{name}: {sql}");
            let any = query.has_any_async().await.unwrap_or_else(|e| fail(e));
            assert_eq!(any, !expected.is_empty(), "{name}: {sql}");
        }
    }
}

/// The groups of a key, in its order.
fn grouped<T, K: Ord>(items: &[T], key: impl Fn(&T) -> K) -> Vec<(K, Vec<&T>)> {
    let mut groups = BTreeMap::<K, Vec<&T>>::new();
    for item in items {
        groups.entry(key(item)).or_default().push(item);
    }
    groups.into_iter().collect()
}

#[derive(Debug, Projection, PartialEq, Clone)]
struct Summary {
    title: String,
    popularity: i32,
    author: Option<i32>,
    kind: String,
}

#[tokio::test]
async fn select() -> Result<()> {
    let f = Fixture::new().await?;
    f.ordered("a column", |db| db.posts.order_by(|p| p.post_id).select(|p| p.title).as_no_tracking(), {
        f.posts.iter().map(|p| p.title.clone())
    })
    .await;
    f.ordered(
        "computed",
        |db| {
            let posts = db.posts.as_no_tracking().order_by(|p| p.post_id);
            posts.select(|p| {
                (p.title + "!", p.likes * 2 + 1, p.author.get_value_or_default(-1), p.likes.gt(3), p.score / 2.0)
            })
        },
        f.posts
            .iter()
            .map(|p| (format!("{}!", p.title), p.likes * 2 + 1, p.author.unwrap_or(-1), p.likes > 3, p.score / 2.0)),
    )
    .await;
    f.ordered(
        "conditions are never null",
        |db| {
            let posts = db.posts.as_no_tracking().order_by(|p| p.post_id);
            posts.select(|p| {
                (p.author.gt(2), !p.author.gt(2), p.author.eq(None), p.author.ne(3), p.author.is_in([1, 2]))
            })
        },
        f.posts.iter().map(|p| {
            let greater = p.author.is_some_and(|a| a > 2);
            (greater, !greater, p.author.is_none(), p.author != Some(3), matches!(p.author, Some(1 | 2)))
        }),
    )
    .await;
    f.ordered(
        "nested tuples",
        |db| {
            let nested = db
                .posts
                .as_no_tracking()
                .order_by(|p| p.post_id)
                .select(|p| ((p.likes, p.title), (p.author, (p.score, p.is_draft))));
            nested.where_(|((likes, _), (author, _))| likes.gt(0) & author.has_value())
        },
        f.posts
            .iter()
            .filter(|p| p.likes > 0 && p.author.is_some())
            .map(|p| ((p.likes, p.title.clone()), (p.author, (p.score, p.is_draft)))),
    )
    .await;
    f.ordered(
        "a struct",
        |db| {
            db.posts.as_no_tracking().order_by_descending(|p| p.post_id).select(|p| SummaryProjection {
                title: p.title.to_upper(),
                popularity: p.likes * 10,
                author: p.author,
                kind: Expression::condition(p.is_draft, "draft", Expression::condition(p.likes.lt(0), "bad", "post")),
            })
        },
        f.posts.iter().rev().map(|p| Summary {
            title: p.title.to_uppercase(),
            popularity: p.likes * 10,
            author: p.author,
            kind: if p.is_draft {
                "draft"
            } else if p.likes < 0 {
                "bad"
            } else {
                "post"
            }
            .into(),
        }),
    )
    .await;
    f.ordered(
        "operators on a struct",
        |db| {
            let summaries = db.posts.as_no_tracking().select(|p| SummaryProjection {
                title: p.title,
                popularity: p.likes - 1,
                author: None,
                kind: "post",
            });
            let some = summaries.where_(|s| s.popularity.gt(0)).order_by(|s| s.popularity).then_by(|s| s.title);
            some.distinct()
                .order_by_descending(|s| s.popularity)
                .then_by(|s| s.title)
                .skip(1)
                .take(4)
                .select(|s| (s, s.popularity % 2))
        },
        {
            let rows: BTreeSet<_> =
                f.posts.iter().filter(|p| p.likes > 1).map(|p| (-(p.likes - 1), p.title.clone())).collect();
            rows.into_iter().skip(1).take(4).map(|(likes, title)| {
                (Summary { title, popularity: -likes, author: None, kind: "post".into() }, -likes % 2)
            })
        },
    )
    .await;
    f.ordered(
        "steps",
        |db| {
            let first = db
                .posts
                .as_no_tracking()
                .order_by(|p| p.likes)
                .then_by(|p| p.post_id)
                .select(|p| (p.post_id, p.likes + 1));
            let second = first.take(20).select(|(id, likes)| (likes * likes, id)).where_(|(square, _)| square.gt(3));
            second.then_by_descending(|(_, id)| id).skip(2)
        },
        {
            let mut posts = f.posts.clone();
            posts.sort_by_key(|p| (p.likes, p.post_id));
            let rows = posts.into_iter().take(20).map(|p| ((p.likes + 1) * (p.likes + 1), p.post_id));
            rows.filter(|r| r.0 > 3).skip(2)
        },
    )
    .await;
    f.ordered(
        "only constants",
        |db| db.blogs.as_no_tracking().select(|_| (Expression::constant(7), Expression::constant("x".to_owned()))),
        f.blogs.iter().map(|_| (7, "x".to_owned())),
    )
    .await;
    Ok(())
}

#[tokio::test]
async fn aggregates_and_elements_of_a_projection() -> Result<()> {
    let f = Fixture::new().await?;
    let mut likes: Vec<_> = f.posts.iter().map(|p| p.likes * 2).collect();
    likes.sort();
    for (_, db) in &f.databases {
        let query = db.posts.select(|p| p.likes * 2).order_by(|likes| likes);
        assert_eq!(query.first_async().await?, likes[0]);
        assert_eq!(query.last_async().await?, likes[39]);
        assert_eq!(query.skip(3).take(5).last_async().await?, likes[7]);
        assert_eq!(query.sum_async(|likes| likes).await?, likes.iter().sum::<i32>());
        assert_eq!(query.max_async(|likes| likes + 1).await?, likes[39] + 1);
        assert_eq!(query.average_async(|likes| likes).await?, f64::from(likes.iter().sum::<i32>()) / 40.0);
        let mut different = likes.clone();
        different.dedup();
        assert_eq!(query.distinct().sum_async(|likes| likes).await?, different.iter().sum::<i32>());
        assert_eq!(query.distinct().count_async().await?, different.len());
        assert_eq!(query.first_where_async(|likes| likes.gt(5)).await?, *likes.iter().find(|l| **l > 5).unwrap());
        assert_eq!(query.first_or_default_where_async(|likes| likes.gt(500)).await?, None);
        assert!(query.any_async(|likes| likes.eq(likes)).await?);
        assert!(query.all_async(|likes| (likes % 2).eq(0)).await?);
        assert_eq!(db.posts.select(|p| p.post_id).single_where_async(|id| id.eq(3)).await?, 3);
        // The order is gone.
        let error = query.distinct().last_async().await.unwrap_err();
        assert!(error.is(&ExceptionKind::InvalidOperationException), "{error}");
    }
    Ok(())
}

#[tokio::test]
async fn entities_in_projections() -> Result<()> {
    let f = Fixture::new().await?;
    for (_, db) in &f.databases {
        let pairs = db.posts.where_(|p| p.post_id.le(2)).order_by(|p| p.post_id).select(|p| (p, p.likes + 1, p));
        let rows = pairs.to_array_async().await?;
        assert_eq!(rows.len(), 2);
        for (first, likes, second) in &rows {
            assert!(Tracked::ptr_eq(first, second));
            assert_eq!(first.read().likes + 1, *likes);
            assert_eq!(db.entry(first)?.state(), EntityState::Unchanged);
        }
        assert_eq!(db.change_tracker().entries()?.len(), 2);
        db.change_tracker().clear();

        let rows: Vec<(Post, i32, Post)> = pairs.as_no_tracking().to_array_async().await?;
        assert_eq!((rows[1].0.post_id, &rows[1].2.title), (2, &f.posts[1].title));
        assert_eq!(db.change_tracker().entries()?.len(), 0);

        // A change is saved.
        let (post, ..) = pairs.first_async().await?;
        post.write().likes = 100;
        assert_eq!(db.save_changes_async().await?, 1);
        let likes = db.posts.where_(|p| p.post_id.eq(1)).select(|p| p.likes);
        assert_eq!(likes.single_async().await?, 100);
        db.change_tracker().clear();
    }
    Ok(())
}

#[tokio::test]
async fn all_types() -> Result<()> {
    let moment = DateTime::new_hms(2024, 2, 29, 13, 14, 15)?;
    let value = Value {
        value_id: 1,
        boolean: true,
        tiny: -5,
        byte: 200,
        short: -300,
        word: 60_000,
        int: -70_000,
        uint: 4_000_000_000,
        long: -5_000_000_000,
        ulong: 6_000_000_000,
        single: 1.5,
        double: -2.25,
        decimal: "12.50".parse()?,
        text: "é'\\".into(),
        bytes: vec![0, 1, 255],
        guid: Guid::parse("0f8fad5b-d9cb-469f-a165-70867728950e")?,
        moment: DateTime::specify_kind(moment, DateTimeKind::Utc),
        offset: DateTimeOffset::new_with_offset(moment, TimeSpan::ZERO)?,
        date: DateOnly::from_date_time(moment),
        time: TimeOnly::from_date_time(moment),
        span: TimeSpan::from_hms(1, 2, 3),
        maybe: None,
    };
    for database in common::databases::<Db>().await? {
        let db = database.context();
        let values = &db.values;
        values.add(value.clone())?;
        values.add(Value { value_id: 2, moment: value.moment, offset: value.offset, ..Default::default() })?;
        db.save_changes_async().await?;
        macro_rules! check {
            ($($field:ident)*) => {$({
                let name = concat!(stringify!($field));
                let first = values.where_(|v| v.value_id.eq(1));
                let get = first.select(|v| v.$field).single_async().await;
                assert_eq!(get.unwrap_or_else(|e| panic!("{name}: {e}")), value.$field, "{name}");
                // Values without a column, so that nothing else tells the database their type.
                let constant = first.select(|_| {
                    (Expression::constant(value.$field.clone()), Expression::constant(value.$field.clone()).to_nullable())
                });
                let get = constant.single_async().await.unwrap_or_else(|e| panic!("{name}: {e}"));
                assert_eq!(get, (value.$field.clone(), Some(value.$field.clone())), "{name}");
                assert_eq!(constant.distinct().single_async().await?, get, "{name}");
                let null = first.select(|v| {
                    let mut other = Expression::constant(value.$field.clone()).to_nullable();
                    other = Expression::condition(v.value_id.eq(1), None, other);
                    other
                });
                let null = null.single_async().await.unwrap_or_else(|e| panic!("{name}: {e}"));
                assert_eq!(null, None, "{name}");
                // As a key.
                let keys = values.group_by(|v| v.$field).select(|g| (g.key, g.count()));
                let keys = keys.to_array_async().await.unwrap_or_else(|e| panic!("{name}: {e}"));
                let rows = keys.iter().map(|(_, count)| *count).sum::<i32>();
                assert!(keys.iter().any(|(key, _)| *key == value.$field) && rows == 2, "{name}: {keys:?}");
                let pairs = values.join(values, |v| v.$field, |v| v.$field, |a, b| (a.value_id, b.value_id));
                let pairs = pairs.order_by(|(a, _)| a).then_by(|(_, b)| b).to_array_async().await?;
                assert!(pairs.contains(&(1, 1)) && pairs.contains(&(2, 2)), "{name}: {pairs:?}");
                assert_eq!(pairs.len(), if keys.len() == 1 { 4 } else { 2 }, "{name}");
            })*};
        }
        check!(boolean tiny byte short word int uint long ulong single double text bytes guid moment offset date time span decimal);
        assert_eq!(values.select(|v| v.maybe).distinct().to_array_async().await?, [None]);

        macro_rules! aggregates {
            ($($field:ident)*) => {$({
                let name = concat!(stringify!($field));
                let all = values.group_by(|_| Expression::constant(1));
                let all = all.select(|g| (g.min(|v| v.$field), g.max(|v| v.$field)));
                let (min, max) = all.single_async().await.unwrap_or_else(|e| panic!("{name}: {e}"));
                let other = Value { moment: value.moment, offset: value.offset, ..Default::default() }.$field;
                let mut expected = [value.$field.clone(), other];
                expected.sort_by(|a, b| a.partial_cmp(b).unwrap());
                assert_eq!([min, max], expected, "{name}");
            })*};
        }
        aggregates!(tiny byte short word int uint long single double text moment date time);
        macro_rules! sums {
            ($($field:ident)*) => {$({
                let name = concat!(stringify!($field));
                let all = values.group_by(|_| Expression::constant(1)).select(|g| {
                    let distinct = g.select(|v| v.$field).distinct();
                    (g.sum(|v| v.$field), g.average(|v| v.$field), distinct.clone().sum(), distinct.average())
                });
                let (sum, average, distinct, _) = all.single_async().await.unwrap_or_else(|e| panic!("{name}: {e}"));
                assert_eq!((sum, average), (values.sum_async(|v| v.$field).await?, values.average_async(|v| v.$field).await?));
                assert_eq!(sum, distinct, "{name}");
            })*};
        }
        sums!(tiny byte short word int uint long single double);
        if !matches!(database.kind, Kind::Sqlite(_)) {
            aggregates!(ulong decimal offset span);
            sums!(decimal);
        }
    }
    Ok(())
}

#[tokio::test]
async fn distinct() -> Result<()> {
    let f = Fixture::new().await?;
    let authors: BTreeSet<_> = f.posts.iter().map(|p| p.author).collect();
    f.unordered("null is a value", |db| db.posts.as_no_tracking().select(|p| p.author).distinct(), authors.clone())
        .await;
    f.ordered(
        "sorted by something else",
        |db| {
            let authors = db.posts.as_no_tracking().order_by(|p| p.title).select(|p| p.author).distinct();
            authors.where_(|a| a.has_value()).order_by_descending(|a| a * -1)
        },
        authors.iter().copied().flatten().map(Some),
    )
    .await;
    f.ordered(
        "twice, and limited",
        |db| {
            let authors = db.posts.as_no_tracking().select(|p| (p.author, p.is_draft)).distinct();
            let some = authors.order_by(|(a, _)| a.get_value_or_default(-1)).then_by(|(_, d)| d).take(5);
            some.select(|(a, _)| a).distinct().order_by(|a| a.get_value_or_default(-1))
        },
        {
            let pairs: BTreeSet<_> = f.posts.iter().map(|p| (p.author, p.is_draft)).collect();
            pairs.into_iter().take(5).map(|(a, _)| a).collect::<BTreeSet<_>>()
        },
    )
    .await;
    f.ordered(
        "limited before",
        |db| {
            let posts = db.posts.as_no_tracking().order_by(|p| p.post_id).take(3);
            posts.select(|p| p.is_draft).distinct().order_by(|d| d)
        },
        [false, true],
    )
    .await;
    f.unordered(
        "entities",
        |db| db.blogs.as_no_tracking().distinct().select(|b| b.url),
        f.blogs.iter().map(|b| b.url.clone()),
    )
    .await;
    Ok(())
}

#[tokio::test]
async fn joins() -> Result<()> {
    let f = Fixture::new().await?;
    let pairs = || f.blogs.iter().flat_map(|b| f.posts.iter().filter(|p| p.blog_id == b.blog_id).map(move |p| (b, p)));
    f.ordered(
        "inner",
        |db| {
            let pairs = db.blogs.as_no_tracking().join(
                &db.posts,
                |b| b.blog_id,
                |p| p.blog_id,
                |b, p| (b.url, p.title, b.blog_id, p.post_id),
            );
            pairs.order_by(|p| p.2).then_by(|p| p.3)
        },
        pairs().map(|(b, p)| (b.url.clone(), p.title.clone(), b.blog_id, p.post_id)),
    )
    .await;
    f.ordered(
        "both sides are filtered, and a join of a join",
        |db| {
            let drafts = db.posts.where_(|p| p.is_draft);
            let blogs = db.blogs.as_no_tracking().where_(|b| b.rating.ne(0));
            let pairs = blogs.join(&drafts, |b| b.blog_id, |p| p.blog_id, |b, p| (b, p));
            let triples = pairs.join(
                &db.people,
                |(b, _)| b.owner_id,
                |o| o.person_id,
                |(b, p), o| (o.name, b.blog_id, p.post_id, b.rating),
            );
            triples.where_(|(name, ..)| name.ne("Bob")).order_by(|t| t.1).then_by(|t| t.2)
        },
        pairs().filter(|(b, p)| p.is_draft && b.rating != Some(0)).filter_map(|(b, p)| {
            let owner = f.people.iter().find(|o| Some(o.person_id) == b.owner_id && o.name != "Bob")?;
            Some((owner.name.clone(), b.blog_id, p.post_id, b.rating))
        }),
    )
    .await;
    f.unordered(
        "null equals nothing",
        |db| db.posts.as_no_tracking().join(&db.posts, |a| a.author, |b| b.author, |a, b| (a.post_id, b.post_id)),
        f.posts.iter().flat_map(|a| {
            f.posts
                .iter()
                .filter(move |b| a.author.is_some() && a.author == b.author)
                .map(move |b| (a.post_id, b.post_id))
        }),
    )
    .await;
    f.unordered(
        "several keys, some computed",
        |db| {
            db.posts.as_no_tracking().join(
                &db.posts,
                |a| (a.author, a.is_draft, a.likes + 1),
                |b| (b.blog_id, b.score.gt(1.0), b.likes),
                |a, b| (a.post_id, b.post_id),
            )
        },
        f.posts.iter().flat_map(|a| {
            let is_partner =
                move |b: &&Post| a.author == Some(b.blog_id) && a.is_draft == (b.score > 1.0) && a.likes + 1 == b.likes;
            f.posts.iter().filter(is_partner).map(move |b| (a.post_id, b.post_id))
        }),
    )
    .await;
    f.unordered(
        "with a grouped query",
        |db| {
            let counts = db.posts.group_by(|p| p.blog_id).select(|g| (g.key, g.count()));
            db.blogs.as_no_tracking().join(&counts, |b| b.blog_id, |(id, _)| id, |b, (_, count)| (b.url, count))
        },
        grouped(&f.posts, |p| p.blog_id)
            .into_iter()
            .map(|(id, posts)| (f.blogs[id as usize - 1].url.clone(), posts.len() as i32)),
    )
    .await;
    f.unordered(
        "with a limited and a distinct query",
        |db| {
            let best = db.posts.order_by_descending(|p| p.likes).then_by(|p| p.post_id).take(5);
            let urls = db.blogs.select(|b| (b.url, b.rating)).distinct();
            let blogs = db.blogs.as_no_tracking().order_by(|b| b.blog_id).skip(1).take(6);
            let pairs = blogs.join(&best, |b| b.blog_id, |p| p.blog_id, |b, p| (b.url, p.post_id));
            pairs.join(&urls, |(url, _)| url, |(url, _)| url, |(url, id), (_, rating)| (url, id, rating))
        },
        {
            let mut best = f.posts.clone();
            best.sort_by_key(|p| (-p.likes, p.post_id));
            best.truncate(5);
            let urls: BTreeSet<_> = f.blogs.iter().map(|b| (b.url.clone(), b.rating)).collect();
            let blogs = f.blogs[1..7].iter();
            let pairs: Vec<_> = blogs
                .flat_map(|b| {
                    best.iter().filter(move |p| p.blog_id == b.blog_id).map(move |p| (b.url.clone(), p.post_id))
                })
                .collect();
            pairs.into_iter().flat_map(move |(url, id)| {
                let ratings: Vec<_> = urls.iter().filter(|u| u.0 == url).map(|u| u.1).collect();
                ratings.into_iter().map(move |r| (url.clone(), id, r))
            })
        },
    )
    .await;
    f.ordered(
        "the order of the outer query stays",
        |db| {
            let blogs = db.blogs.as_no_tracking().order_by_descending(|b| b.blog_id);
            blogs.join(&db.people.order_by(|p| p.name), |b| b.owner_id, |p| p.person_id, |b, p| (b.blog_id, p.name))
        },
        f.blogs.iter().rev().filter_map(|b| Some((b.blog_id, f.people[b.owner_id? as usize - 1].name.clone()))),
    )
    .await;
    Ok(())
}

#[tokio::test]
async fn left_and_right_joins() -> Result<()> {
    let f = Fixture::new().await?;
    let owner = |b: &Blog| b.owner_id.map(|id| &f.people[id as usize - 1]);
    let bob = |b: &Blog| owner(b).filter(|o| o.name == "Bob");
    f.ordered(
        "values of the partner",
        |db| {
            let rows = db.blogs.as_no_tracking().left_join(
                &db.people,
                |b| b.owner_id,
                |o| o.person_id,
                |b, o| {
                    (
                        b.blog_id,
                        o.map(|o| o.name),
                        o.map(|o| o.name.length() + 1),
                        o.map(|o| o.name.eq("Ann")),
                        o.is_null(),
                        o.has_value(),
                    )
                },
            );
            rows.order_by(|r| r.0)
        },
        f.blogs.iter().map(|b| {
            let name = owner(b).map(|o| o.name.clone());
            let length = name.as_ref().map(|n| n.len() as i32 + 1);
            (b.blog_id, name.clone(), length, name.as_ref().map(|n| n == "Ann"), name.is_none(), name.is_some())
        }),
    )
    .await;
    f.ordered(
        "a filtered partner, and a condition on it",
        |db| {
            let bobs = db.people.where_(|p| p.name.eq("Bob"));
            let rows = db.blogs.as_no_tracking().left_join(&bobs, |b| b.owner_id, |o| o.person_id, |b, o| (b, o));
            let rows = rows.where_(|(b, o)| o.is_null() | b.blog_id.gt(4)).order_by(|(b, _)| b.blog_id);
            rows.select(|(b, o)| (b.blog_id, o.map(|o| o.person_id)))
        },
        f.blogs.iter().filter(|b| bob(b).is_none() || b.blog_id > 4).map(|b| (b.blog_id, bob(b).map(|o| o.person_id))),
    )
    .await;
    f.ordered(
        "without a partner",
        |db| {
            let rows = db.blogs.as_no_tracking().left_join(&db.posts, |b| b.blog_id, |p| p.blog_id, |b, p| (b, p));
            rows.where_(|(_, p)| p.is_null()).select(|(b, _)| b.blog_id).order_by(|id| id)
        },
        f.blogs.iter().map(|b| b.blog_id).filter(|id| !f.posts.iter().any(|p| p.blog_id == *id)),
    )
    .await;
    f.ordered(
        "constants and computed values of the partner are null without one",
        |db| {
            let bobs = db
                .people
                .where_(|p| p.name.eq("Bob"))
                .select(|p| (Expression::constant(5), p.name + "!", p.person_id.gt(0)));
            let bobs = bobs.select(|(five, name, positive)| (five, name, positive, Expression::constant(2i64)));
            let rows = db.blogs.as_no_tracking().left_join(&bobs, |b| b.owner_id, |b| b.3, |b, o| (b.blog_id, o));
            rows.order_by(|(id, _)| id)
        },
        f.blogs.iter().map(|b| (b.blog_id, bob(b).map(|_| (5, "Bob!".to_owned(), true, 2)))),
    )
    .await;
    f.ordered(
        "a partner whose values can all be null",
        |db| {
            let ratings = db.blogs.select(|b| (b.rating, b.owner_id));
            let rows = db.people.as_no_tracking().left_join(
                &ratings,
                |p| p.person_id,
                |(_, owner)| owner,
                |p, r| (p.person_id, r),
            );
            let rows =
                rows.select(|(id, r)| (id, r, r.map(|(rating, _)| rating), r.map(|(rating, _)| rating.eq(None))));
            rows.order_by(|r| r.0).then_by(|r| r.2.get_value_or_default(-1))
        },
        f.people.iter().flat_map(|p| {
            let mut ratings: Vec<_> =
                f.blogs.iter().filter(|b| b.owner_id == Some(p.person_id)).map(|b| (b.rating, b.owner_id)).collect();
            ratings.sort_by_key(|r| r.0.unwrap_or(-1));
            let rows: Vec<_> = match ratings.is_empty() {
                true => vec![(p.person_id, None, None, None)],
                false => ratings.into_iter().map(|r| (p.person_id, Some(r), r.0, Some(r.0.is_none()))).collect(),
            };
            rows
        }),
    )
    .await;
    f.ordered(
        "two optional partners",
        |db| {
            let first = db.blogs.as_no_tracking().left_join(&db.people, |b| b.owner_id, |o| o.person_id, |b, o| (b, o));
            let second = db.people.where_(|p| p.person_id.gt(1));
            let rows = first.left_join(
                &second,
                |(_, o)| o.map(|o| o.person_id),
                |p| p.person_id,
                |(b, first), second| (b.blog_id, first, second),
            );
            let rows = rows.select(|(id, first, second)| (id, first.map(|p| p.name), second.map(|p| p.name)));
            rows.order_by(|r| r.0)
        },
        f.blogs.iter().map(|b| {
            let name = |o: Option<&Person>| o.map(|o| o.name.clone());
            (b.blog_id, name(owner(b)), name(owner(b).filter(|o| o.person_id > 1)))
        }),
    )
    .await;
    f.ordered(
        "right join",
        |db| {
            let blogs = db.blogs.where_(|b| b.rating.has_value()).as_no_tracking();
            let rows = blogs.right_join(
                &db.people,
                |b| b.owner_id,
                |p| p.person_id,
                |b, p| (b.map(|b| b.blog_id), p.name, p.person_id),
            );
            rows.order_by(|r| r.2).then_by(|r| r.0.get_value_or_default(0))
        },
        f.people.iter().flat_map(|p| {
            let is_partner = |b: &&Blog| b.rating.is_some() && b.owner_id == Some(p.person_id);
            let mut rows: Vec<_> =
                f.blogs.iter().filter(is_partner).map(|b| (Some(b.blog_id), p.name.clone(), p.person_id)).collect();
            if rows.is_empty() {
                rows.push((None, p.name.clone(), p.person_id));
            }
            rows
        }),
    )
    .await;

    for (_, db) in &f.databases {
        let rows =
            db.blogs.left_join(&db.people, |b| b.owner_id, |o| o.person_id, |b, o| (b, o)).to_array_async().await?;
        assert_eq!(rows.len(), 8);
        for (blog, person) in rows {
            assert_eq!(blog.read().owner_id, person.as_ref().map(|p| p.read().person_id));
            // Both are tracked, so they know each other.
            let owner = blog.read().owner.get();
            assert_eq!(owner.map(|o| o.read().person_id), person.map(|p| p.read().person_id));
        }
        db.change_tracker().clear();
    }
    Ok(())
}

#[tokio::test]
async fn select_many() -> Result<()> {
    let f = Fixture::new().await?;
    f.ordered(
        "a navigation",
        |db| {
            let blogs = db.blogs.as_no_tracking().where_(|b| b.rating.gt(0));
            blogs.select_many(|b| b.posts).order_by(|p| p.post_id).select(|p| (p.post_id, p.title))
        },
        f.posts
            .iter()
            .filter(|p| f.blogs[p.blog_id as usize - 1].rating > Some(0))
            .map(|p| (p.post_id, p.title.clone())),
    )
    .await;
    f.ordered(
        "a navigation with a result",
        |db| {
            let rows = db.people.as_no_tracking().join(&db.blogs, |p| p.person_id, |b| b.owner_id, |_, b| b);
            rows.select_many_with(|b| b.posts, |b, p| (p.post_id, b.url)).order_by(|r| r.0)
        },
        f.posts
            .iter()
            .map(|p| (p.post_id, &f.blogs[p.blog_id as usize - 1]))
            .filter(|(_, b)| b.owner_id.is_some())
            .map(|(id, b)| (id, b.url.clone())),
    )
    .await;
    f.ordered(
        "every pair",
        |db| {
            let short = db.people.where_(|p| p.person_id.le(2));
            let rows = db.blogs.as_no_tracking().select_many_with(|_| short, |b, p| (b.blog_id, p.name));
            rows.where_(|(id, name)| id.ne(2) | name.eq("Ann")).order_by(|r| r.0).then_by(|r| r.1)
        },
        f.blogs
            .iter()
            .flat_map(|b| f.people[..2].iter().map(move |p| (b.blog_id, p.name.clone())))
            .filter(|r| r.0 != 2 || r.1 == "Ann"),
    )
    .await;
    f.unordered(
        "three",
        |db| {
            let pairs = db.people.as_no_tracking().select_many_with(|_| &db.people, |a, b| (a.person_id, b.person_id));
            pairs
                .select_many_with(|_| db.people.select(|p| p.person_id), |(a, b), c| (a, b, c))
                .where_(|(a, b, c)| (a + b).eq(c))
        },
        (1..=4).flat_map(|a| (1..=4).map(move |b| (a, b, a + b))).filter(|r| r.2 <= 4),
    )
    .await;
    Ok(())
}

#[tokio::test]
async fn group_by() -> Result<()> {
    let f = Fixture::new().await?;
    f.ordered(
        "aggregates",
        |db| {
            let groups = db.posts.as_no_tracking().group_by(|p| p.blog_id).order_by(|g| g.key);
            groups.select(|g| {
                (
                    g.key,
                    g.count(),
                    g.long_count(),
                    g.min(|p| p.likes),
                    g.max(|p| p.title),
                    g.sum(|p| p.likes),
                    g.average(|p| p.likes),
                    g.average(|p| p.score),
                    g.sum(|p| p.score * 2.0),
                )
            })
        },
        grouped(&f.posts, |p| p.blog_id).into_iter().map(|(id, p)| {
            let (count, likes) = (p.len(), p.iter().map(|p| p.likes).sum::<i32>());
            let score: f64 = p.iter().map(|p| p.score).sum();
            let title = p.iter().map(|p| p.title.clone()).max().unwrap();
            let least = p.iter().map(|p| p.likes).min().unwrap();
            (
                id,
                count as i32,
                count as i64,
                least,
                title,
                likes,
                f64::from(likes) / count as f64,
                score / count as f64,
                score * 2.0,
            )
        }),
    )
    .await;
    f.unordered(
        "aggregates of values that can be null",
        |db| {
            db.posts.as_no_tracking().group_by(|p| p.author).select(|g| {
                (
                    g.key,
                    g.sum(|p| p.weight),
                    g.max(|p| p.weight),
                    g.average(|p| p.weight),
                    g.min(|p| p.author),
                    g.sum(|p| p.author),
                )
            })
        },
        grouped(&f.posts, |p| p.author).into_iter().map(|(author, p)| {
            let weights: Vec<f32> = p.iter().filter_map(|p| p.weight).collect();
            let sum = weights.iter().fold(0.0, |a, b| a + b);
            let max = weights.iter().copied().reduce(f32::max);
            let average = (!weights.is_empty()).then(|| sum / weights.len() as f32);
            (author, sum, max, average, author, author.unwrap_or(0) * p.len() as i32)
        }),
    )
    .await;
    f.unordered(
        "some elements, and different values",
        |db| {
            db.posts.as_no_tracking().group_by(|p| (p.blog_id, p.is_draft)).select(|g| {
                let good = g.where_(|p| p.likes.gt(2));
                (
                    g.key,
                    g.count_where(|p| p.author.has_value()),
                    (
                        good.clone().count(),
                        good.clone().where_(|p| p.score.lt(2.0)).sum(|p| p.likes),
                        good.clone().max(|p| p.likes.to_nullable()),
                    ),
                    (g.select(|p| p.author).distinct().count(), good.select(|p| p.author).distinct().long_count()),
                    (
                        g.select(|p| p.likes).distinct().sum(),
                        g.select(|p| p.likes).distinct().average(),
                        g.select(|p| p.title).count(),
                    ),
                )
            })
        },
        grouped(&f.posts, |p| (p.blog_id, p.is_draft)).into_iter().map(|(key, p)| {
            let good: Vec<_> = p.iter().filter(|p| p.likes > 2).collect();
            let likes: BTreeSet<_> = p.iter().map(|p| p.likes).collect();
            let sum = likes.iter().sum::<i32>();
            (
                key,
                p.iter().filter(|p| p.author.is_some()).count() as i32,
                (
                    good.len() as i32,
                    good.iter().filter(|p| p.score < 2.0).map(|p| p.likes).sum::<i32>(),
                    good.iter().map(|p| p.likes).max(),
                ),
                (
                    p.iter().map(|p| p.author).collect::<BTreeSet<_>>().len() as i32,
                    good.iter().map(|p| p.author).collect::<BTreeSet<_>>().len() as i64,
                ),
                (sum, f64::from(sum) / likes.len() as f64, p.len() as i32),
            )
        }),
    )
    .await;
    f.ordered(
        "conditions and orders",
        |db| {
            let posts = db.posts.as_no_tracking().where_(|p| p.likes.ne(0));
            let groups = posts.group_by(|p| p.blog_id).where_(|g| g.count().gt(3)).where_(|g| g.key.ne(5));
            let groups = groups.order_by_descending(|g| g.sum(|p| p.likes)).then_by(|g| g.key);
            groups.select(|g| (g.key, g.count() * 2, g.count() + g.key)).skip(1)
        },
        {
            let posts: Vec<_> = f.posts.iter().filter(|p| p.likes != 0).cloned().collect();
            let mut rows: Vec<_> = grouped(&posts, |p| p.blog_id)
                .into_iter()
                .filter(|(id, p)| p.len() > 3 && *id != 5)
                .map(|(id, p)| (-p.iter().map(|p| p.likes).sum::<i32>(), id, p.len() as i32))
                .collect();
            rows.sort();
            rows.into_iter().map(|(_, id, count)| (id, count * 2, count + id)).skip(1)
        },
    )
    .await;
    f.unordered(
        "a computed key with a constant",
        |db| {
            let key =
                |p: PostKey| (p.likes % 3 + 10, p.title.starts_with("News"), Expression::constant("k".to_owned()));
            db.posts.as_no_tracking().group_by(key).select(|g| (g.key.0 * 2, g.key, g.count()))
        },
        grouped(&f.posts, |p| (p.likes % 3 + 10, p.title.starts_with("News"), "k".to_owned()))
            .into_iter()
            .map(|(key, p)| (key.0 * 2, key, p.len() as i32)),
    )
    .await;
    f.unordered(
        "of a join, and again",
        |db| {
            let pairs = db.blogs.as_no_tracking().join(&db.posts, |b| b.blog_id, |p| p.blog_id, |b, p| (b, p));
            let urls =
                pairs.group_by(|(b, _)| b.url).select(|g| (g.key, g.sum(|(_, p)| p.likes), g.max(|(b, _)| b.rating)));
            urls.group_by(|(_, likes, _)| likes.gt(20)).select(|g| (g.key, g.count(), g.sum(|r| r.1), g.max(|r| r.2)))
        },
        {
            let mut urls = BTreeMap::<&str, (i32, Option<i32>)>::new();
            for post in &f.posts {
                let blog = &f.blogs[post.blog_id as usize - 1];
                let entry = urls.entry(&blog.url).or_default();
                *entry = (entry.0 + post.likes, entry.1.max(blog.rating));
            }
            let urls: Vec<_> = urls.into_values().collect();
            grouped(&urls, |u| u.0 > 20)
                .into_iter()
                .map(|(key, u)| {
                    (key, u.len() as i32, u.iter().map(|u| u.0).sum::<i32>(), u.iter().filter_map(|u| u.1).max())
                })
                .collect::<Vec<_>>()
        },
    )
    .await;
    f.unordered(
        "of the first ones, and the different counts",
        |db| {
            let first = db.posts.as_no_tracking().order_by(|p| p.post_id).take(17);
            first.group_by(|p| p.blog_id).select(|g| g.count()).distinct()
        },
        grouped(&f.posts[..17], |p| p.blog_id).into_iter().map(|(_, p)| p.len() as i32).collect::<BTreeSet<_>>(),
    )
    .await;
    f.unordered(
        "only the key",
        |db| db.posts.as_no_tracking().group_by(|p| p.author).select(|g| g.key),
        f.posts.iter().map(|p| p.author).collect::<BTreeSet<_>>(),
    )
    .await;
    f.unordered(
        "nothing",
        |db| {
            db.posts
                .as_no_tracking()
                .where_(|p| p.likes.gt(1000))
                .group_by(|_| Expression::constant(1))
                .select(|g| g.count())
        },
        [],
    )
    .await;
    f.unordered(
        "by entity",
        |db| {
            let pairs = db.people.as_no_tracking().join(&db.blogs, |p| p.person_id, |b| b.owner_id, |p, b| (p, b));
            pairs.group_by(|(p, _)| p).select(|g| (g.key.name, g.count()))
        },
        grouped(&f.blogs, |b| b.owner_id)
            .into_iter()
            .filter_map(|(id, b)| Some((f.people[id? as usize - 1].name.clone(), b.len() as i32))),
    )
    .await;
    f.unordered(
        "a conditional aggregate",
        |db| {
            db.posts
                .as_no_tracking()
                .group_by(|p| p.blog_id)
                .select(|g| Expression::<_, i32>::condition(g.count().gt(5), g.max(|p| p.likes), g.key * -1))
        },
        grouped(&f.posts, |p| p.blog_id)
            .into_iter()
            .map(|(id, p)| if p.len() > 5 { p.iter().map(|p| p.likes).max().unwrap() } else { -id }),
    )
    .await;
    for (_, db) in &f.databases {
        let groups = db.posts.group_by(|p| p.blog_id);
        assert_eq!(groups.count_async().await?, 4);
        assert!(groups.any_async(|g| g.count().gt(1)).await?);
        assert!(groups.all_async(|g| g.count().gt(0)).await?);
        assert_eq!(groups.max_async(|g| g.count()).await?, 14);
        // Nothing is left of some groups, and the type isn't an `Option`.
        let best = groups.select(|g| g.where_(|p| p.likes.gt(1000)).max(|p| p.likes));
        let error = best.to_array_async().await.unwrap_err();
        assert!(error.to_string().contains("Data is Null."), "{error}");
    }
    Ok(())
}

type PostKey = <Post as query::QueryElement>::Expressions<Post>;

#[tokio::test]
async fn includes_stay() -> Result<()> {
    let f = Fixture::new().await?;
    for (_, db) in &f.databases {
        let blogs = db.blogs.include(|b| b.posts).as_no_tracking();
        let pairs = db.people.as_no_tracking().join(&blogs, |p| p.person_id, |b| b.owner_id, |p, b| (p.name, b));
        for (_, blog) in pairs.to_array_async().await? {
            let expected = f.posts.iter().filter(|p| p.blog_id == blog.blog_id).count();
            assert_eq!(blog.posts.iter().count(), expected);
        }
        let selected = db.blogs.include(|b| b.posts).select(|b| (b.blog_id, b));
        for (id, blog) in selected.to_array_async().await? {
            let expected = f.posts.iter().filter(|p| p.blog_id == id).count();
            assert_eq!(blog.read().posts.iter().count(), expected);
        }
        db.change_tracker().clear();
        // Without the entity, the navigation isn't read.
        let urls = db.blogs.include(|b| b.posts).select(|b| b.url);
        assert_eq!(urls.to_array_async().await?.len(), 8);
        // The one without a blog has nothing to include.
        let left = db.people.left_join(&db.blogs.include(|b| b.posts), |p| p.person_id, |b| b.owner_id, |p, b| (p, b));
        for (person, blog) in left.to_array_async().await? {
            assert_eq!(blog.is_none(), !f.blogs.iter().any(|b| b.owner_id == Some(person.read().person_id)));
            if let Some(blog) = blog {
                let expected = f.posts.iter().filter(|p| p.blog_id == blog.read().blog_id).count();
                assert_eq!(blog.read().posts.iter().count(), expected);
            }
        }
        db.change_tracker().clear();
    }
    Ok(())
}

#[tokio::test]
async fn queries_of_different_contexts_are_an_error() -> Result<()> {
    for database in common::databases::<Db>().await? {
        let (db, other) = (database.context(), database.context());
        let joined = db.blogs.join(&other.posts, |b| b.blog_id, |p| p.blog_id, |b, _| b);
        for query in [
            joined.clone(),
            joined.where_(|b| b.rating.gt(1)),
            db.blogs.join(&joined, |b| b.blog_id, |b| b.blog_id, |b, _| b),
        ] {
            let error = query.to_list_async().await.unwrap_err();
            assert!(error.is(&ExceptionKind::InvalidOperationException), "{error}");
            assert!(
                error.to_string().contains("Cannot use multiple context instances within a single query execution"),
                "{error}"
            );
        }
    }
    Ok(())
}

/// The model of the first context doesn't know the entities of the second.
#[tokio::test]
async fn entities_of_another_context_are_an_error() -> Result<()> {
    #[derive(DbContext)]
    struct People {
        context: DbContext,
        people: DbSet<Person>,
    }

    let database = common::sqlite::<Db>().await?;
    let db = database.context();
    let options = DbContextOptionsBuilder::new().use_in_memory_database("another").options();
    let other = People::new(options)?;
    let blogs = other.people.join(&db.blogs, |p| p.person_id, |b| b.owner_id, |_, b| b);
    let posts = blogs.select_many(|b| b.posts);
    let counts = posts.left_join(&posts, |a| a.post_id, |b| b.post_id, |_, b| b.map(|b| b.score));
    for error in [
        blogs.to_list_async().await.unwrap_err(),
        blogs.include(|b| b.posts).then_include(|p| p.blog).to_list_async().await.unwrap_err(),
        posts.to_list_async().await.unwrap_err(),
        counts.to_list_async().await.unwrap_err(),
        db.blogs.right_join(&posts, |b| b.blog_id, |p| p.blog_id, |_, p| p.title).count_async().await.unwrap_err(),
    ] {
        assert!(error.to_string().contains("Cannot use multiple context instances"), "{error}");
    }
    Ok(())
}

/// A struct whose name, attributes and types come from different places.
#[tokio::test]
async fn projections_declared_by_a_macro() -> Result<()> {
    macro_rules! projection {
        ($(#[$attribute:meta])* $name:ident { $($field:ident: $ty:ty),* }) => {
            $(#[$attribute])*
            struct $name { $($field: $ty),* }
        };
        ($name:ident, $field:ident, $ty:ident) => {
            #[derive(Projection)]
            struct $name { $field: $ty }
        };
    }
    projection!(#[derive(Projection)] First { r#type: String, id: Option<i64> });
    projection!(Second, name, String);

    let f = Fixture::new().await?;
    for (_, db) in &f.databases {
        let first = db.people.order_by(|p| p.person_id);
        let first = first.select(|p| FirstProjection { r#type: p.name, id: p.person_id }).first_async().await?;
        assert_eq!((first.r#type.as_str(), first.id), ("Ann", Some(1)));
        let second = db.people.where_(|p| p.person_id.eq(2)).select(|p| SecondProjection { name: p.name });
        assert_eq!(second.single_async().await?.name, "Bob");
    }
    Ok(())
}

/// Each step uses the value before three times, so SQL triples each time.
#[tokio::test]
async fn repeated_steps() -> Result<()> {
    let f = Fixture::new().await?;
    for (database, db) in &f.databases {
        let query = |steps| {
            let mut query = db.posts.where_(|p| p.post_id.eq(3)).select(|p| p.likes);
            for _ in 0..steps {
                query = query.select(|likes| Expression::condition(likes.gt(100), likes - 100, likes + 7));
            }
            query
        };
        assert_eq!(query(5).single_async().await?, f.posts[2].likes + 35);
        let result = query(40).single_async().await;
        if database.is_in_memory() {
            let expected = (0..40).fold(f.posts[2].likes, |v, _| if v > 100 { v - 100 } else { v + 7 });
            assert_eq!(result?, expected);
        } else {
            let error = result.unwrap_err();
            assert!(error.is(&ExceptionKind::InvalidOperationException), "{error}");
        }
        // But values that are used once can have many steps.
        let mut sum = db.posts.where_(|p| p.post_id.eq(3)).select(|p| p.likes);
        for _ in 0..200 {
            sum = sum.select(|likes| likes + 1);
        }
        assert_eq!(sum.single_async().await?, f.posts[2].likes + 200);
    }
    Ok(())
}

#[tokio::test]
async fn too_many_operations_are_errors() -> Result<()> {
    let f = Fixture::new().await?;
    for (database, db) in &f.databases {
        let sum = |count, id: MemberExpression<Post, i32>| (0..count).fold(id + 0, |sum, _| sum + 1);
        let posts = &db.posts;
        assert_eq!(posts.select(|p| sum(250, p.post_id)).order_by(|p| p).first_async().await?, 251);
        let one = |query: Reading<i32>| async move { query.to_list_async().await.unwrap_err() };
        for error in [
            one(posts.select(|p| sum(5_000, p.post_id)).as_no_tracking()).await,
            one(posts.group_by(|p| sum(5_000, p.post_id)).select(|g| g.key).as_no_tracking()).await,
            one(posts.group_by(|p| p.likes).select(|g| g.sum(|p| sum(5_000, p.post_id))).as_no_tracking()).await,
            one(posts.join(posts, |p| sum(5_000, p.post_id), |p| p.post_id, |p, _| p.likes).as_no_tracking()).await,
            one(posts
                .join(&posts.where_(|p| sum(5_000, p.post_id).gt(1)), |p| p.post_id, |p| p.post_id, |p, _| p.likes)
                .as_no_tracking())
            .await,
        ] {
            assert!(error.is(&ExceptionKind::InvalidOperationException), "{error}");
            assert!(error.message().contains("too many nested operations"), "{error}");
        }

        // This looks at the columns before the query runs.
        let deep = posts.select(|p| sum(100_000, p.post_id));
        let error = posts.left_join(&deep, |p| p.post_id, |d| d, |p, _| p.likes).count_async().await.unwrap_err();
        assert!(error.message().contains("too many nested operations"), "{error}");
        // Not too deep, but also not looked at.
        let long = posts.select(|p| sum(100, p.post_id));
        let pairs = posts.left_join(&long, |p| p.post_id, |d| d, |p, d| (p.post_id, d)).order_by(|(id, _)| id);
        let pairs = pairs.to_array_async().await?;
        assert_eq!((pairs[0], pairs[39]), ((1, None), ((40, None))));

        // Each join is the inner query of the next one.
        let nested = |depth| {
            (0..depth).fold(db.people.select(|p| p.person_id), |query, _| {
                db.people.join(&query, |p| p.person_id, |id| id, |p, _| p.person_id)
            })
        };
        assert_eq!(nested(8).count_async().await?, 4);
        let error = nested(500).count_async().await.unwrap_err();
        assert!(error.message().contains("too many nested queries"), "{error}");

        let limited = |count| {
            (0..count).fold(db.posts.order_by(|p| p.post_id), |query, _| query.take(30).where_(|p| p.likes.gt(0)))
        };
        let expected = f.posts[..30].iter().filter(|p| p.likes > 0).count();
        assert_eq!(limited(8).count_async().await?, expected);
        let result = limited(500).count_async().await;
        if database.is_in_memory() {
            assert_eq!(result?, expected);
        } else {
            let error = result.unwrap_err();
            assert!(error.message().contains("too many nested subqueries"), "{error}");
        }
    }
    Ok(())
}

/// Orders and keys that are the same for all rows.
#[tokio::test]
async fn constants_in_unusual_places() -> Result<()> {
    let f = Fixture::new().await?;
    f.ordered(
        "order",
        |db| {
            let people = db.people.as_no_tracking().order_by(|_| Expression::constant(1)).then_by(|p| p.person_id);
            people.select(|p| p.person_id)
        },
        1..=4,
    )
    .await;
    f.unordered(
        "join keys",
        |db| {
            let one = |_| Expression::constant(1);
            db.people.as_no_tracking().join(
                &db.blogs.where_(|b| b.blog_id.le(2)),
                one,
                |b| b.blog_id,
                |p, b| (p.person_id, b.blog_id),
            )
        },
        (1..=4).map(|id| (id, 1)),
    )
    .await;
    f.unordered(
        "both join keys",
        |db| {
            let text = Expression::<_, String>::constant("x".into());
            let other = Expression::<_, Option<String>>::constant(Some("x".into()));
            db.people.as_no_tracking().join(&db.people, |_| text, |_| other, |p, o| (p.person_id, o.person_id))
        },
        (1..=4).flat_map(|a| (1..=4).map(move |b| (a, b))),
    )
    .await;
    f.unordered(
        "aggregates",
        |db| {
            let groups = db.people.as_no_tracking().group_by(|p| (p.person_id % 2, Expression::constant(None::<i32>)));
            groups.select(|g| {
                (g.key, g.sum(|_| Expression::constant(2)), g.max(|_| Expression::constant("a".to_owned())))
            })
        },
        [((0, None), 4, "a".to_owned()), ((1, None), 4, "a".to_owned())],
    )
    .await;
    f.unordered(
        "an optional key",
        |db| {
            let owned = db.blogs.as_no_tracking().left_join(&db.people, |b| b.owner_id, |p| p.person_id, |b, p| (b, p));
            let groups = owned.group_by(|(_, p)| p);
            groups.select(|g| (g.key.map(|p| p.name), g.key.is_null(), g.count_where(|(_, p)| p.has_value())))
        },
        grouped(&f.blogs, |b| b.owner_id).into_iter().map(|(id, b)| {
            let name = id.map(|id| f.people[id as usize - 1].name.clone());
            (name, id.is_none(), if id.is_some() { b.len() as i32 } else { 0 })
        }),
    )
    .await;
    Ok(())
}

/// Random steps on `(i32, Option<i32>, String)`, which all databases must
/// answer in the same way.
#[tokio::test]
async fn random_queries_agree() -> Result<()> {
    type Element = (i32, Option<i32>, String);
    fn step(random: &mut Random, db: &Db, query: Reading<Element>, depth: u32) -> Reading<Element> {
        let number = random.next_max(5).unwrap();
        let nullable_number = random.next_max(2).unwrap() == 0;
        match random.next_max(14).unwrap() {
            0 => query.where_(|r| r.0.gt(number)),
            1 => query.where_(|r| r.1.ne(number) | r.2.contains("e")),
            2 => query.where_(|r| !(r.1 + r.0).le(number)),
            3 => query.distinct(),
            4 => query.select(|r| (r.0 + number, r.1, r.2)),
            5 => query.select(|r| (r.1.get_value_or_default(r.0), r.0.to_nullable(), r.2.to_upper())),
            6 => query.select(|r| (r.2.length(), r.1 - 1, r.2)),
            // A total order, as far as the values can tell.
            7 => {
                let sorted =
                    query.order_by(|r| r.0).then_by_descending(|r| r.1.get_value_or_default(-9)).then_by(|r| r.2);
                sorted.skip(number as usize).take(12)
            }
            8 => query.group_by(|r| r.0 % 4).select(|g| (g.key, g.max(|r| r.1), g.min(|r| r.2))),
            9 => {
                let groups = query.group_by(|r| (r.1, r.2)).where_(|g| g.count().gt(1) | g.key.0.eq(None));
                groups.select(|g| (g.select(|r| r.0).distinct().count(), g.key.0, g.key.1))
            }
            10 => {
                let count = query.group_by(|r| r.2);
                count.select(|g| {
                    (g.count_where(|r| r.1.gt(number)), g.where_(|r| r.0.lt(number)).max(|r| r.0.to_nullable()), g.key)
                })
            }
            11 if depth > 0 => {
                let inner = random_query(random, db, depth - 1);
                query.join(&inner, |a| a.0, |b| b.1, |a, b| (a.0, b.1, b.2)).order_by(|r| r.2).then_by(|r| r.0).take(30)
            }
            12 if depth > 0 => {
                let inner = random_query(random, db, depth - 1);
                let joined = query.left_join(&inner, |a| (a.0, a.1), |b| (b.0, b.1), |a, b| (a, b));
                let joined = joined.where_(|(a, b)| b.is_null() | a.0.gt(1));
                joined.select(|(a, b)| (a.0, b.map(|b| b.0), b.map(|b| b.2).get_value_or_default("none"))).distinct()
            }
            _ if depth > 0 && nullable_number => {
                let inner = random_query(random, db, depth - 1)
                    .order_by(|r| r.0)
                    .then_by(|r| r.1.get_value_or_default(-9))
                    .then_by(|r| r.2)
                    .take(3);
                query.select_many_with(|_| inner, |a, b| (a.0, b.1, a.2)).distinct()
            }
            _ => query.order_by(|r| r.2),
        }
    }
    fn random_query(random: &mut Random, db: &Db, depth: u32) -> Reading<Element> {
        let mut query = match random.next_max(3).unwrap() {
            0 => db.posts.as_no_tracking().select(|p| (p.likes, p.author, p.title)),
            1 => db.blogs.as_no_tracking().select(|b| (b.blog_id, b.rating, b.url)),
            _ => db.blogs.as_no_tracking().select_many_with(|b| b.posts, |b, p| (p.likes, b.rating, p.title)),
        };
        for _ in 0..random.next_max(5).unwrap() {
            query = step(random, db, query, depth);
        }
        query
    }

    let f = Fixture::new().await?;
    let seeds = std::env::var("SEEDS").map_or(300, |seeds| seeds.parse().unwrap());
    let mut with_rows = 0;
    for seed in 0..seeds {
        let mut results = Vec::new();
        for (database, db) in &f.databases {
            let query = random_query(&mut Random::with_seed(seed), db, 2);
            let sql = if database.is_in_memory() { String::new() } else { query.to_query_string()? };
            let mut rows = query.to_array_async().await.unwrap_or_else(|e| panic!("seed {seed}: {e}\n{sql}"));
            assert_eq!(query.count_async().await?, rows.len(), "seed {seed}: {sql}");
            rows.sort();
            results.push((rows, sql));
        }
        let (expected, _) = results.iter().find(|(_, sql)| sql.is_empty()).unwrap();
        for (rows, sql) in &results {
            assert_eq!(rows, expected, "seed {seed}: {sql}");
        }
        with_rows += i32::from(!expected.is_empty());
    }
    assert!(with_rows > seeds / 2, "only {with_rows} of {seeds} queries return anything");
    Ok(())
}

/// The statements, which are those of .NET except for the parameters.
#[tokio::test]
async fn sql() -> Result<()> {
    let database = common::sqlite::<Db>().await?;
    let db = database.context();
    let (blogs, posts, people) = (&db.blogs, &db.posts, &db.people);
    let statements = [
        (
            posts.where_(|p| p.likes.gt(3)).select(|p| p.title).to_query_string()?,
            r#"SELECT "p"."title"
FROM "posts" AS "p"
WHERE "p"."likes" > @p0;"#,
        ),
        (
            posts.select(|p| (p.title, p.likes + 1, p.author.eq(None))).order_by(|r| r.1).to_query_string()?,
            r#"SELECT "p"."title", "p"."likes" + @p0, "p"."author" IS NULL
FROM "posts" AS "p"
ORDER BY "p"."likes" + @p0;"#,
        ),
        (
            posts.select(|p| p.author).distinct().to_query_string()?,
            r#"SELECT DISTINCT "p"."author"
FROM "posts" AS "p";"#,
        ),
        (
            posts.select(|p| p.author).distinct().order_by(|a| a).to_query_string()?,
            r#"SELECT "p0"."author"
FROM (
    SELECT DISTINCT "p"."author"
    FROM "posts" AS "p"
) AS "p0"
ORDER BY "p0"."author";"#,
        ),
        (
            posts.order_by(|p| p.likes).take(5).select(|p| p.title).distinct().to_query_string()?,
            r#"SELECT DISTINCT "p0"."title"
FROM (
    SELECT "p"."title"
    FROM "posts" AS "p"
    ORDER BY "p"."likes"
    LIMIT @p0
) AS "p0";"#,
        ),
        (
            blogs.join(posts, |b| b.blog_id, |p| p.blog_id, |b, p| (b.url, p.title)).to_query_string()?,
            r#"SELECT "b"."url", "p"."title"
FROM "blogs" AS "b"
INNER JOIN "posts" AS "p" ON "b"."blog_id" = "p"."blog_id";"#,
        ),
        (
            blogs
                .join(&posts.where_(|p| p.is_draft), |b| b.blog_id, |p| p.blog_id, |b, p| (b.url, p.title))
                .to_query_string()?,
            r#"SELECT "b"."url", "p0"."title"
FROM "blogs" AS "b"
INNER JOIN (
    SELECT "p"."title", "p"."blog_id"
    FROM "posts" AS "p"
    WHERE "p"."is_draft"
) AS "p0" ON "b"."blog_id" = "p0"."blog_id";"#,
        ),
        (
            blogs
                .left_join(people, |b| b.owner_id, |p| p.person_id, |b, p| (b.url, p.map(|p| p.name)))
                .to_query_string()?,
            r#"SELECT "b"."url", "p"."name"
FROM "blogs" AS "b"
LEFT JOIN "people" AS "p" ON "b"."owner_id" = "p"."person_id";"#,
        ),
        (
            blogs.left_join(people, |b| b.owner_id, |p| p.person_id, |b, p| (b, p)).to_query_string()?,
            r#"SELECT "b"."blog_id", "b"."url", "b"."rating", "b"."owner_id", "p"."person_id" IS NOT NULL, "p"."person_id", "p"."name"
FROM "blogs" AS "b"
LEFT JOIN "people" AS "p" ON "b"."owner_id" = "p"."person_id";"#,
        ),
        (
            blogs
                .left_join(posts, |b| b.blog_id, |p| p.blog_id, |b, p| (b, p))
                .where_(|(_, p)| p.is_null())
                .select(|(b, _)| b.url)
                .to_query_string()?,
            r#"SELECT "b"."url"
FROM "blogs" AS "b"
LEFT JOIN "posts" AS "p" ON "b"."blog_id" = "p"."blog_id"
WHERE "p"."post_id" IS NULL;"#,
        ),
        (
            blogs.select_many(|b| b.posts).select(|p| p.title).to_query_string()?,
            r#"SELECT "p"."title"
FROM "blogs" AS "b"
INNER JOIN "posts" AS "p" ON "b"."blog_id" = "p"."blog_id";"#,
        ),
        (
            blogs.select_many_with(|_| people, |b, p| (b.url, p.name)).to_query_string()?,
            r#"SELECT "b"."url", "p"."name"
FROM "blogs" AS "b"
CROSS JOIN "people" AS "p";"#,
        ),
        (
            posts
                .group_by(|p| p.blog_id)
                .select(|g| (g.key, g.count(), g.sum(|p| p.likes), g.average(|p| p.likes)))
                .to_query_string()?,
            r#"SELECT "p"."blog_id", COUNT(*), COALESCE(SUM("p"."likes"), 0), AVG(CAST("p"."likes" AS REAL))
FROM "posts" AS "p"
GROUP BY "p"."blog_id";"#,
        ),
        (
            posts
                .group_by(|p| p.blog_id)
                .where_(|g| g.count().gt(3))
                .order_by_descending(|g| g.count())
                .select(|g| g.key)
                .to_query_string()?,
            r#"SELECT "p"."blog_id"
FROM "posts" AS "p"
GROUP BY "p"."blog_id"
HAVING COUNT(*) > @p0
ORDER BY COUNT(*) DESC;"#,
        ),
        (
            posts
                .group_by(|p| (p.blog_id, p.likes % 3))
                .select(|g| {
                    (
                        g.key,
                        g.count_where(|p| p.is_draft),
                        g.select(|p| p.title).distinct().count(),
                        g.select(|p| p.author).distinct().count(),
                    )
                })
                .to_query_string()?,
            r#"SELECT "p"."blog_id", "p"."likes" % @p0, COUNT(CASE WHEN "p"."is_draft" THEN 1 END), COUNT(DISTINCT "p"."title"), COUNT(DISTINCT "p"."author") + MAX(CASE WHEN "p"."author" IS NULL THEN 1 ELSE 0 END)
FROM "posts" AS "p"
GROUP BY "p"."blog_id", "p"."likes" % @p0;"#,
        ),
        (
            blogs
                .join(
                    &posts.group_by(|p| p.blog_id).select(|g| (g.key, g.count())),
                    |b| b.blog_id,
                    |g| g.0,
                    |b, g| (b.url, g.1),
                )
                .to_query_string()?,
            r#"SELECT "b"."url", "p0"."c"
FROM "blogs" AS "b"
INNER JOIN (
    SELECT "p"."blog_id", COUNT(*) AS "c"
    FROM "posts" AS "p"
    GROUP BY "p"."blog_id"
) AS "p0" ON "b"."blog_id" = "p0"."blog_id";"#,
        ),
        (
            posts.join(posts, |a| a.author, |b| b.author, |a, b| (a.title, b.title)).to_query_string()?,
            r#"SELECT "p"."title", "p0"."title"
FROM "posts" AS "p"
INNER JOIN "posts" AS "p0" ON "p"."author" = "p0"."author";"#,
        ),
        (
            posts
                .order_by(|p| p.likes)
                .then_by(|p| p.post_id)
                .take(3)
                .join(blogs, |p| p.blog_id, |b| b.blog_id, |p, b| (p.title, b.url))
                .to_query_string()?,
            r#"SELECT "p0"."title", "b"."url"
FROM (
    SELECT "p"."post_id", "p"."title", "p"."blog_id", "p"."likes"
    FROM "posts" AS "p"
    ORDER BY "p"."likes", "p"."post_id"
    LIMIT @p0
) AS "p0"
INNER JOIN "blogs" AS "b" ON "p0"."blog_id" = "b"."blog_id"
ORDER BY "p0"."likes", "p0"."post_id";"#,
        ),
        (
            blogs
                .left_join(
                    &posts.select(|p| (p.author, p.likes + 1)),
                    |b| b.blog_id,
                    |p| p.0,
                    |b, p| (b.url, p.map(|p| p.1)),
                )
                .to_query_string()?,
            r#"SELECT "b"."url", "p0"."c"
FROM "blogs" AS "b"
LEFT JOIN (
    SELECT "p"."author", "p"."likes" + @p0 AS "c"
    FROM "posts" AS "p"
) AS "p0" ON "b"."blog_id" = "p0"."author";"#,
        ),
    ];
    for (statement, expected) in statements {
        // Without the lines of the parameters.
        let statement: Vec<_> = statement.lines().filter(|l| !l.starts_with("-- ")).collect();
        assert_eq!(statement.join("\n"), expected);
    }
    Ok(())
}
