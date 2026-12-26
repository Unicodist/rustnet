//! Query filters, on SQLite and in memory, and on PostgreSQL if
//! `RUSTNET_TEST_POSTGRES` is a connection string without a database.

mod common;

use std::sync::atomic::{AtomicUsize, Ordering};

use common::{Database, databases, sqlite};
use rustnet_entity_framework_core::*;
use rustnet_entity_framework_core_sqlite::*;
use rustnet_system::Result;

#[derive(Debug, Entity, Default, Clone, PartialEq)]
struct Blog {
    blog_id: i32,
    tenant_id: i32,
    url: String,
    is_deleted: bool,
    posts: Collection<Post>,
}

#[derive(Debug, Entity, Default, Clone, PartialEq)]
struct Post {
    post_id: i32,
    title: String,
    state: State,
    blog_id: i32,
    blog: Reference<Blog>,
    comments: Collection<Comment>,
}

#[derive(Debug, PropertyValue, Default, Clone, Copy, PartialEq)]
enum State {
    #[default]
    Public,
    Draft,
}

#[derive(Debug, Entity, Default, Clone, PartialEq)]
struct Comment {
    comment_id: i32,
    text: String,
    likes: i32,
    post_id: i32,
}

/// With a key of two columns.
#[derive(Debug, Entity, Default, Clone, PartialEq)]
struct Tag {
    #[key]
    tenant_id: i32,
    #[key]
    name: String,
    weight: i32,
}

#[derive(Debug, Entity, Default, Clone, PartialEq)]
#[derived(Cat, Dog)]
struct Animal {
    animal_id: i32,
    name: String,
    is_deleted: bool,
}

#[derive(Debug, Entity, Default, Clone, PartialEq)]
struct Cat {
    #[base]
    animal: Animal,
    lives: i32,
}

#[derive(Debug, Entity, Default, Clone, PartialEq)]
struct Dog {
    #[base]
    animal: Animal,
    breed: String,
}

#[derive(Debug, Entity, Default, Clone, PartialEq)]
struct Order {
    order_id: i32,
    is_deleted: bool,
    lines: Collection<Line>,
}

#[derive(Debug, Entity, Default, Clone, PartialEq)]
#[owned]
struct Line {
    product: String,
}

#[derive(DbContext)]
struct App {
    context: DbContext,
    blogs: DbSet<Blog>,
    posts: DbSet<Post>,
    tenant_id: ContextProperty<Option<i32>>,
    comments: DbSet<Comment>,
    tags: DbSet<Tag>,
    animals: DbSet<Animal>,
    cats: DbSet<Cat>,
    orders: DbSet<Order>,
    min_likes: ContextProperty<i32>,
}

impl App {
    fn on_model_creating(model: &mut ModelBuilder) -> Result<()> {
        model
            .entity::<Blog>()
            .has_named_query_filter("soft_delete", |b| !b.is_deleted)
            .has_named_query_filter_for("tenant", |db: &App, b| b.tenant_id.eq(db.tenant_id.get()));
        model.entity_with::<Post>(|post| {
            post.property(|p| p.state).has_conversion::<String>();
            post.has_query_filter(|p| p.state.eq(State::Public));
        });
        model.entity::<Comment>().has_query_filter_for(|db: &App, c| c.likes.ge(db.min_likes.get()));
        model.entity::<Tag>().has_query_filter_for(|db: &App, t| t.tenant_id.eq(db.tenant_id.get()));
        // The second one replaces the first.
        model.entity::<Animal>().has_query_filter(|a| a.is_deleted).has_query_filter(|a| !a.is_deleted);
        model.entity::<Order>().has_query_filter(|o| !o.is_deleted);
        Ok(())
    }
}

impl Database<App> {
    fn of(&self, tenant_id: i32) -> App {
        let db = self.context();
        db.tenant_id.set(Some(tenant_id));
        db
    }
}

/// Blogs 1 and 2 (deleted) of tenant 1, and 3 of tenant 2. Each has a post
/// with two comments, and a draft with one.
async fn filled() -> Result<Vec<Database<App>>> {
    let databases = databases::<App>().await?;
    for database in &databases {
        let db = database.context();
        for (id, tenant_id, is_deleted) in [(1, 1, false), (2, 1, true), (3, 2, false)] {
            db.blogs.add(Blog {
                blog_id: id,
                tenant_id,
                is_deleted,
                url: format!("blog{id}"),
                ..Default::default()
            })?;
            for (state, post_id) in [(State::Public, 10 * id), (State::Draft, 10 * id + 1)] {
                let title = format!("post{post_id}");
                db.posts.add(Post { post_id, title, state, blog_id: id, ..Default::default() })?;
                for likes in 0..if state == State::Public { 2 } else { 1 } {
                    let (comment_id, text) = (10 * post_id + likes, format!("{likes} likes"));
                    db.comments.add(Comment { comment_id, text, likes, post_id })?;
                }
            }
        }
        for tenant_id in [1, 2] {
            db.tags.add(Tag { tenant_id, name: "rust".into(), weight: tenant_id })?;
        }
        for is_deleted in [false, true] {
            let animal = |name: &str| Animal { name: name.into(), is_deleted, ..Default::default() };
            db.add(Cat { animal: animal("cat"), lives: 9 })?;
            db.add(Dog { animal: animal("dog"), breed: "pug".into() })?;
            let lines = [Line { product: "tea".into() }].into();
            db.orders.add(Order { is_deleted, lines, ..Default::default() })?;
        }
        db.save_changes_async().await?;
        database.lines.sql();
    }
    Ok(databases)
}

async fn ids<M: query::QueryTrackingBehavior<Result<i32> = i32>>(query: Queryable<i32, M>) -> Result<Vec<i32>> {
    query.order_by(|id| id).to_array_async().await
}

#[tokio::test]
async fn queries_have_the_filters_of_their_context() -> Result<()> {
    for database in filled().await? {
        let (none, one, two) = (database.context(), database.of(1), database.of(2));
        assert!(ids(none.blogs.select(|b| b.blog_id)).await?.is_empty());
        assert_eq!(ids(one.blogs.select(|b| b.blog_id)).await?, [1]);
        assert_eq!(ids(two.blogs.select(|b| b.blog_id)).await?, [3]);

        // The set was made before the tenant changed.
        let query = one.blogs.where_(|b| b.url.starts_with("blog")).order_by(|b| b.url);
        one.tenant_id.set(Some(2));
        assert_eq!(query.first_async().await?.read().blog_id, 3);
        one.tenant_id.set(Some(1));
        assert_eq!(query.count_async().await?, 1);
        assert_eq!(query.as_no_tracking().to_array_async().await?[0].blog_id, 1);
        assert!(!query.any_async(|b| b.is_deleted).await?);
        assert!(query.all_async(|b| b.tenant_id.eq(1)).await?);
        assert_eq!(query.max_async(|b| b.blog_id).await?, 1);
        assert_eq!(query.skip(1).count_async().await?, 0);
        assert_eq!(ids(one.blogs.group_by(|b| b.tenant_id).select(|g| g.count().cast::<i32>())).await?, [1]);

        let mut stream = one.blogs.as_no_tracking().as_async_enumerable();
        assert_eq!(stream.next_async().await.unwrap()?.blog_id, 1);
        assert!(stream.next_async().await.is_none());

        // The filters of the names, or all.
        let with = |names: &[&str]| ids(one.blogs.ignore_named_query_filters(names).select(|b| b.blog_id));
        assert_eq!(with(&["soft_delete"]).await?, [1, 2]);
        assert_eq!(with(&["tenant"]).await?, [1, 3]);
        assert_eq!(with(&["tenant", "soft_delete", "other"]).await?, [1, 2, 3]);
        assert_eq!(with(&[]).await?, [1]);
        let twice = one.blogs.ignore_named_query_filters(["tenant"]).ignore_named_query_filters(["soft_delete"]);
        assert_eq!(twice.count_async().await?, 3);
        assert_eq!(one.blogs.ignore_query_filters().ignore_named_query_filters(["tenant"]).count_async().await?, 3);
        // One without a name is only ignored with all.
        assert_eq!(one.posts.ignore_named_query_filters(["", "soft_delete"]).count_async().await?, 3);
        assert_eq!(one.posts.ignore_query_filters().count_async().await?, 6);
    }
    Ok(())
}

#[tokio::test]
async fn find_uses_filters() -> Result<()> {
    for database in filled().await? {
        let db = database.of(1);
        assert!(db.blogs.find_async(1).await?.is_some());
        assert!(db.blogs.find_async(2).await?.is_none());
        assert!(db.blogs.find_async(3).await?.is_none());
        assert!(db.blogs.find_async(99).await?.is_none());
        assert_eq!(db.tags.find_async((1, "rust")).await?.unwrap().read().weight, 1);
        assert!(db.tags.find_async((2, "rust")).await?.is_none());
        assert!(db.find_async::<Cat>(1).await?.is_some() != db.find_async::<Dog>(1).await?.is_some());

        // An entity that is tracked already is found.
        let deleted = db.blogs.ignore_query_filters().where_(|b| b.blog_id.eq(2)).single_async().await?;
        assert!(Tracked::ptr_eq(&db.blogs.find_async(2).await?.unwrap(), &deleted));
        // What an entry reads has no filters.
        deleted.write().url = "changed".into();
        let stored = db.entry(&deleted)?.get_database_values_async().await?;
        assert!(stored.is_some());
        db.entry(&deleted)?.reload_async().await?;
        assert_eq!(deleted.read().url, "blog2");
        // And saving neither.
        deleted.write().is_deleted = false;
        deleted.write().tenant_id = 2;
        assert_eq!(db.save_changes_async().await?, 1);
        assert_eq!(database.of(2).blogs.count_async().await?, 2);
    }
    Ok(())
}

#[tokio::test]
async fn includes_have_filters() -> Result<()> {
    for database in filled().await? {
        let db = database.of(1);
        let blogs = db.blogs.as_no_tracking().include(|b| b.posts).then_include(|p| p.comments);
        let blog = blogs.single_async().await?;
        let posts: Vec<_> = blog.posts.iter().map(|p| (p.read().post_id, p.read().comments.len())).collect();
        assert_eq!(posts, [(10, 2)]);
        db.min_likes.set(1);
        assert_eq!(blogs.single_async().await?.posts.iter().next().unwrap().read().comments.len(), 1);
        db.min_likes.set(0);

        let all = blogs.ignore_query_filters().order_by(|b| b.blog_id).to_array_async().await?;
        let count = |blog: &Blog| blog.posts.iter().map(|p| p.read().comments.len()).sum::<usize>();
        assert_eq!(all.iter().map(count).collect::<Vec<_>>(), [3, 3, 3]);

        // The posts whose blog is hidden stay, without the blog.
        let posts = db.posts.include(|p| p.blog).order_by(|p| p.post_id).to_array_async().await?;
        let found: Vec<_> = posts.iter().map(|p| (p.read().post_id, p.read().blog.get().is_some())).collect();
        assert_eq!(found, [(10, true), (20, false), (30, false)]);

        // Also when a tuple has the entity.
        let query = db.posts.include(|p| p.comments).select(|p| (p.post_id, p)).order_by(|(id, _)| id);
        db.min_likes.set(1);
        for (_, post) in &query.as_no_tracking().to_list_async().await? {
            assert_eq!(post.comments.len(), 1);
        }

        // Loading later.
        let db = database.of(1);
        let blog = db.blogs.single_async().await?;
        let posts = db.entry(&blog)?.collection(|b| b.posts).query()?;
        assert_eq!((posts.count_async().await?, posts.ignore_query_filters().count_async().await?), (1, 2));
        db.entry(&blog)?.collection(|b| b.posts).load_async().await?;
        assert_eq!(blog.read().posts.len(), 1);
        let post = db.posts.where_(|p| p.post_id.eq(30)).single_async().await?;
        db.entry(&post)?.reference(|p| p.blog).load_async().await?;
        assert!(post.read().blog.get().is_none());
    }
    Ok(())
}

#[tokio::test]
async fn joins_have_filters() -> Result<()> {
    for database in filled().await? {
        let db = database.of(1);
        let joined = db.posts.join(&db.blogs, |p| p.blog_id, |b| b.blog_id, |p, _| p.post_id);
        assert_eq!(ids(joined).await?, [10]);
        // Ignoring them is about the whole query.
        let inner = db.blogs.ignore_query_filters();
        let joined = db.posts.join(&inner, |p| p.blog_id, |b| b.blog_id, |p, _| p.post_id);
        assert_eq!(ids(joined).await?, [10, 11, 20, 21, 30, 31]);
        let named = db.blogs.ignore_named_query_filters(["tenant"]);
        let joined = db.posts.join(&named, |p| p.blog_id, |b| b.blog_id, |p, _| p.post_id);
        assert_eq!(ids(joined).await?, [10, 30]);

        let left = db.posts.left_join(&db.blogs, |p| p.blog_id, |b| b.blog_id, |p, b| (p.post_id, b.map(|b| b.url)));
        let left = left.order_by(|(id, _)| id).to_array_async().await?;
        assert_eq!(left, [(10, Some("blog1".to_owned())), (20, None), (30, None)]);
        let right = db.blogs.right_join(&db.posts, |b| b.blog_id, |p| p.blog_id, |b, p| (p.post_id, b.is_null()));
        assert_eq!(right.order_by(|(id, _)| id).to_array_async().await?, [(10, false), (20, true), (30, true)]);

        assert_eq!(ids(db.blogs.select_many(|b| b.posts).select(|p| p.post_id)).await?, [10]);
        assert_eq!(ids(db.blogs.select_many(|_| &db.posts).select(|p| p.post_id)).await?, [10, 20, 30]);
        let nested = db.blogs.join(
            &db.posts.join(&db.comments, |p| p.post_id, |c| c.post_id, |p, c| (p.blog_id, c.comment_id)),
            |b| b.blog_id,
            |(blog_id, _)| blog_id,
            |_, (_, comment_id)| comment_id,
        );
        assert_eq!(ids(nested).await?, [100, 101]);
    }
    Ok(())
}

#[tokio::test]
async fn bulk_changes_have_filters() -> Result<()> {
    for database in filled().await? {
        let db = database.of(1);
        assert_eq!(db.blogs.execute_update_async(|s| s.set_property(|b| b.url, "new")).await?, 1);
        let urls = db.blogs.ignore_query_filters().order_by(|b| b.blog_id).select(|b| b.url).to_array_async().await?;
        assert_eq!(urls, ["new", "blog2", "blog3"]);
        let posts = db.blogs.join(&db.posts, |b| b.blog_id, |p| p.blog_id, |_, p| p);
        assert_eq!(posts.execute_update_async(|s| s.set_property(|p| p.title, "x")).await?, 1);
        db.min_likes.set(1);
        assert_eq!(db.comments.execute_delete_async().await?, 3);
        assert_eq!(db.comments.ignore_query_filters().execute_delete_async().await?, 6);
        let all = db.tags.ignore_query_filters();
        assert_eq!(all.execute_update_async(|s| s.set_property(|t| t.weight, 5)).await?, 2);
        assert_eq!(db.tags.execute_delete_async().await?, 1);
        assert_eq!(all.count_async().await?, 1);
    }
    Ok(())
}

#[tokio::test]
async fn hierarchies_and_owned_types() -> Result<()> {
    for database in filled().await? {
        let db = database.context();
        assert_eq!(db.animals.count_async().await?, 2);
        assert_eq!(db.cats.count_async().await?, 1);
        assert_eq!(db.cats.where_(|c| c.lives.eq(9)).to_list_async().await?.len(), 1);
        assert_eq!(db.animals.of_type::<Dog>().count_async().await?, 1);
        assert_eq!(db.cats.ignore_query_filters().count_async().await?, 2);

        let orders = db.orders.to_list_async().await?;
        assert_eq!(orders.iter().map(|o| o.read().lines.len()).collect::<Vec<_>>(), [1]);
        assert_eq!(db.orders.as_no_tracking().select_many(|o| o.lines).to_list_async().await?.len(), 1);
        assert_eq!(db.orders.ignore_query_filters().select_many(|o| o.lines).count_async().await?, 2);
    }
    Ok(())
}

#[tokio::test]
async fn sql() -> Result<()> {
    let database = sqlite::<App>().await?;
    let db = database.of(1);
    let sql = |text: String| text.split_once("FROM ").unwrap().1.to_owned();
    assert_eq!(
        sql(db.blogs.where_(|b| b.url.eq("a").or(b.url.eq("b"))).to_query_string()?),
        "\"blogs\" AS \"b\"\nWHERE NOT \"b\".\"is_deleted\" AND \"b\".\"tenant_id\" = @p0 AND (\"b\".\"url\" = @p1 OR \
         \"b\".\"url\" = @p2);"
    );
    assert_eq!(
        sql(db.cats.to_query_string()?),
        "\"animals\" AS \"a\"\nWHERE NOT \"a\".\"is_deleted\" AND \"a\".\"discriminator\" = @p0;"
    );
    assert_eq!(sql(db.animals.ignore_query_filters().to_query_string()?), "\"animals\" AS \"a\";");

    // Raw SQL has the filters too, around it.
    db.blogs.add(Blog { tenant_id: 1, ..Default::default() })?;
    db.blogs.add(Blog { tenant_id: 2, ..Default::default() })?;
    db.save_changes_async().await?;
    database.lines.sql();
    let raw = db.blogs.from_sql(sql!("SELECT * FROM blogs WHERE blog_id > {}", 0));
    assert_eq!(raw.count_async().await?, 1);
    assert_eq!(raw.ignore_query_filters().count_async().await?, 2);
    database.lines.sql();

    // A row is found with its key.
    database.of(1).tags.find_async((1, "rust")).await?;
    let [find] = &database.lines.sql()[..] else { panic!("one statement") };
    assert!(find.contains("= @p1 AND \"t\".\"name\" = @p2"), "{find}");
    Ok(())
}

/// All parts of a query have the same values, so a filter is asked once.
#[tokio::test]
async fn filters_are_asked_once() -> Result<()> {
    let database = sqlite::<Counted>().await?;
    let db = database.context();
    for id in 0..2500 {
        db.notes.add(Note { note_id: id + 1, parent_id: (id > 0).then_some(id), ..Default::default() })?;
    }
    db.save_changes_async().await?;
    NOTE_FILTER.store(0, Ordering::Relaxed);
    let notes = db.notes.as_no_tracking().include(|n| n.parent).then_include(|n| n.children);
    assert_eq!(notes.to_list_async().await?.len(), 2500);
    assert_eq!(NOTE_FILTER.swap(0, Ordering::Relaxed), 1);
    db.notes.join(&db.notes, |a| a.note_id, |b| b.parent_id, |a, _| a.note_id).count_async().await?;
    assert_eq!(NOTE_FILTER.swap(0, Ordering::Relaxed), 1);
    db.notes.ignore_query_filters().count_async().await?;
    assert_eq!(NOTE_FILTER.load(Ordering::Relaxed), 0);
    Ok(())
}

static NOTE_FILTER: AtomicUsize = AtomicUsize::new(0);

#[derive(Debug, Entity, Default)]
struct Note {
    note_id: i32,
    parent_id: Option<i32>,
    #[inverse_property(children)]
    parent: Reference<Note>,
    children: Collection<Note>,
}

#[derive(DbContext)]
struct Counted {
    context: DbContext,
    notes: DbSet<Note>,
}

impl Counted {
    fn on_model_creating(model: &mut ModelBuilder) -> Result<()> {
        model.entity::<Note>().has_query_filter(|n| {
            NOTE_FILTER.fetch_add(1, Ordering::Relaxed);
            n.note_id.gt(0)
        });
        Ok(())
    }
}

#[derive(DbContext)]
struct Wrong {
    context: DbContext,
    notes: DbSet<Note>,
}

impl Wrong {
    fn on_model_creating(model: &mut ModelBuilder) -> Result<()> {
        model.entity::<Note>().has_query_filter_for(|_: &Counted, n| n.note_id.gt(0));
        Ok(())
    }
}

#[tokio::test]
async fn a_filter_for_another_context_is_an_error() -> Result<()> {
    let database = sqlite::<Wrong>().await?;
    let db = database.context();
    let error = db.notes.to_list_async().await.unwrap_err();
    assert_eq!(
        error.message(),
        "A 'Counted' was expected, but the context is a 'Wrong'. A query filter that uses the context must name the \
         type of the context that the model belongs to."
    );
    assert!(db.notes.find_async(1).await.is_err());
    assert!(db.notes.execute_delete_async().await.is_err());
    assert!(db.notes.to_query_string().is_err());
    assert_eq!(db.notes.ignore_query_filters().count_async().await?, 0);
    Ok(())
}
