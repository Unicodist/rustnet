//! Foreign keys and navigations, on SQLite and in memory, and on PostgreSQL if
//! `RUSTNET_TEST_POSTGRES` is a connection string without a database (see the
//! tests of its provider). SQL databases check the foreign keys, and generate
//! keys only when rows are written.

mod common;

use std::sync::Arc;

use common::{Lines, TempDatabase};
use rustnet_entity_framework_core::*;
use rustnet_entity_framework_core_in_memory::*;
use rustnet_entity_framework_core_postgresql::*;
use rustnet_entity_framework_core_sqlite::*;
use rustnet_system::{Exception, ExceptionKind, Guid, Result};

#[derive(Debug, Entity, Default)]
struct Blog {
    blog_id: i32,
    url: String,
    posts: Collection<Post>,
    owner_id: Option<i64>,
    owner: Reference<Person>,
}

#[derive(Debug, Entity, Default)]
struct Post {
    post_id: i32,
    title: String,
    blog_id: i32,
    blog: Reference<Blog>,
    comments: Collection<Comment>,
    post_tags: Collection<PostTag>,
}

#[derive(Debug, Entity, Default)]
struct Comment {
    comment_id: i32,
    text: String,
    post_id: i32,
    post: Reference<Post>,
    author_id: Option<i64>,
    author: Reference<Person>,
}

#[derive(Debug, Entity, Default)]
struct Tag {
    tag_id: i32,
    name: String,
    post_tags: Collection<PostTag>,
}

/// The key consists of foreign keys.
#[derive(Debug, Entity, Default)]
struct PostTag {
    #[key]
    post_id: i32,
    #[key]
    tag_id: i32,
    order: i32,
    post: Reference<Post>,
    tag: Reference<Tag>,
}

#[derive(Debug, Entity, Default)]
struct Person {
    person_id: i64,
    name: String,
    manager_id: Option<i64>,
    manager: Reference<Person>,
    reports: Collection<Person>,
    profile: Reference<Profile>,
}

/// One-to-one, with the key of the person.
#[derive(Debug, Entity, Default)]
struct Profile {
    #[key]
    person_id: i64,
    text: String,
    person: Reference<Person>,
    desk_id: Option<i32>,
    desk: Reference<Desk>,
}

/// One-to-one, optional.
#[derive(Debug, Entity, Default)]
struct Desk {
    desk_id: i32,
    profile: Reference<Profile>,
}

/// A composite key, and a foreign key of two properties.
#[derive(Debug, Entity, Default)]
struct Seat {
    #[key]
    row: i32,
    #[key]
    number: i32,
    tickets: Collection<Ticket>,
}

#[derive(Debug, Entity, Default)]
struct Ticket {
    ticket_id: i32,
    seat_row: Option<i32>,
    seat_number: Option<i32>,
    seat: Reference<Seat>,
}

#[allow(dead_code)] // Not every set is used.
#[derive(DbContext)]
struct Db {
    context: DbContext,
    // Dependents first, so nothing works by the order of the model.
    comments: DbSet<Comment>,
    post_tags: DbSet<PostTag>,
    posts: DbSet<Post>,
    blogs: DbSet<Blog>,
    tags: DbSet<Tag>,
    profiles: DbSet<Profile>,
    people: DbSet<Person>,
    desks: DbSet<Desk>,
    tickets: DbSet<Ticket>,
    seats: DbSet<Seat>,
}

impl Db {
    fn on_model_creating(model: &mut ModelBuilder) -> Result<()> {
        model.entity::<Profile>().has_one(|p| p.desk).with_one(|d| d.profile).has_foreign_key(|p| p.desk_id);
        Ok(())
    }
}

struct Database {
    options: DbContextOptions<Db>,
    lines: Lines,
    kind: Kind,
}

enum Kind {
    Sqlite(#[allow(dead_code)] TempDatabase),
    InMemory,
    PostgreSql,
}

impl Drop for Database {
    fn drop(&mut self) {
        if let Kind::PostgreSql = self.kind {
            // The runtime of the test can't wait here.
            let db = self.context();
            let delete = std::thread::spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
                runtime.block_on(async { db.database().ensure_deleted_async().await.map(drop) })
            });
            let result = delete.join().unwrap();
            if !std::thread::panicking() {
                result.unwrap();
            }
        }
    }
}

impl Database {
    fn context(&self) -> Db {
        Db::new(self.options.clone()).unwrap()
    }

    fn is_in_memory(&self) -> bool {
        matches!(self.kind, Kind::InMemory)
    }

    /// Creates the tables, and logs the SQL.
    async fn create(options: &mut DbContextOptionsBuilder, kind: Kind) -> Result<Self> {
        let lines = Lines::default();
        let database = Self { options: options.use_logger_factory(Arc::new(lines.clone())).options(), lines, kind };
        database.context().database().ensure_created_async().await?;
        database.lines.sql();
        Ok(database)
    }
}

async fn sqlite() -> Result<Database> {
    let file = TempDatabase::new();
    Database::create(DbContextOptionsBuilder::new().use_sqlite(file.connection_string()), Kind::Sqlite(file)).await
}

/// `None` without a server.
fn postgresql() -> Option<String> {
    let mut settings: NpgsqlConnectionStringBuilder = std::env::var("RUSTNET_TEST_POSTGRES").ok()?.parse().unwrap();
    settings.database = Some(format!("rustnet_{}", Guid::new_guid().to_string().replace('-', "")));
    Some(settings.to_string())
}

async fn databases() -> Result<Vec<Database>> {
    let mut in_memory = DbContextOptionsBuilder::new();
    in_memory.use_in_memory_database_with("test", |o| o.database_root(&InMemoryDatabaseRoot::new()));
    let in_memory = Database { options: in_memory.options(), lines: Lines::default(), kind: Kind::InMemory };
    let mut databases = vec![sqlite().await?, in_memory];
    if let Some(connection_string) = postgresql() {
        let mut options = DbContextOptionsBuilder::new();
        databases.push(Database::create(options.use_npgsql(connection_string), Kind::PostgreSql).await?);
    }
    Ok(databases)
}

fn blog(url: &str) -> Blog {
    Blog { url: url.into(), ..Default::default() }
}

fn post(title: &str) -> Post {
    Post { title: title.into(), ..Default::default() }
}

fn comment(text: &str) -> Comment {
    Comment { text: text.into(), ..Default::default() }
}

fn person(name: &str) -> Person {
    Person { name: name.into(), ..Default::default() }
}

fn titles(blog: &Tracked<Blog>) -> Vec<String> {
    let mut titles: Vec<_> = blog.read().posts.iter().map(|p| p.read().title.clone()).collect();
    titles.sort();
    titles
}

fn is<T>(reference: &Reference<T>, entity: &Tracked<T>) -> bool {
    reference.get().is_some_and(|e| Tracked::ptr_eq(&e, entity))
}

/// Two blogs with two posts each, which have a comment each.
async fn seed(database: &Database) -> Result<()> {
    let db = database.context();
    for name in ["a", "b"] {
        let mut blog = blog(name);
        for number in 1..=2 {
            let mut post = post(&format!("{name}{number}"));
            post.comments.add(comment(&format!("on {name}{number}")));
            blog.posts.add(post);
        }
        db.blogs.add(blog)?;
    }
    assert_eq!(db.save_changes_async().await?, 10);
    database.lines.sql();
    Ok(())
}

#[tokio::test]
async fn a_graph_is_saved_with_generated_keys() -> Result<()> {
    for database in databases().await? {
        let db = database.context();
        let owner = Tracked::new(person("Ann"));
        let mut new = blog("a");
        new.owner.set(&owner);
        let mut first = post("1");
        first.comments.add(Comment { author: (&owner).into(), ..comment("hi") });
        let tag = Tracked::new(Tag { name: "x".into(), ..Default::default() });
        first.post_tags.add(PostTag { tag: (&tag).into(), order: 7, ..Default::default() });
        new.posts = [first, post("2")].into();
        let entry = db.blogs.add(new)?;
        let blog = entry.entity();
        // Everything is tracked, and refers to each other, before it is saved.
        assert_eq!(db.change_tracker().entries()?.count(), 7);
        for post in &blog.read().posts {
            assert!(is(&post.read().blog, &blog));
        }
        assert!(tag.read().post_tags.get(0).unwrap().read().post.is_some());
        if !database.is_in_memory() {
            let first = blog.read().posts.get(0).unwrap();
            assert_eq!((blog.read().blog_id, first.read().blog_id), (0, 0));
            let entry = db.posts.entry(&first)?;
            assert!(entry.property(|p| p.blog_id).is_temporary());
            assert!(entry.property(|p| p.blog_id).current_value()? < 0);
        }

        assert_eq!(db.save_changes_async().await?, 7);
        assert_eq!(db.save_changes_async().await?, 0);
        let id = blog.read().blog_id;
        assert!(id > 0);
        assert_eq!(blog.read().owner_id, Some(owner.read().person_id));
        for post in &blog.read().posts {
            assert_eq!(post.read().blog_id, id);
            assert!(!db.posts.entry(&post)?.property(|p| p.blog_id).is_temporary());
        }

        let db = database.context();
        let query = db.blogs.include(|b| b.owner).include(|b| b.posts).then_include(|p| p.comments);
        let query = query.then_include(|c| c.author).include(|b| b.posts).then_include(|p| p.post_tags);
        let blog = query.then_include(|t| t.tag).single_async().await?;
        let blog = blog.read();
        let first = blog.posts.get(0).unwrap();
        let first = first.read();
        let link = first.post_tags.get(0).unwrap();
        assert_eq!(link.read().order, 7);
        assert_eq!(link.read().tag.get().unwrap().read().name, "x");
        let author = first.comments.get(0).unwrap().read().author.get().unwrap();
        assert!(is(&blog.owner, &author));
    }
    Ok(())
}

#[tokio::test]
async fn statements_of_a_graph() -> Result<()> {
    let database = sqlite().await?;
    seed(&database).await?;
    let db = database.context();
    let old = db.blogs.find_async(1).await?.unwrap();
    let added = db.blogs.add(Blog { posts: [post("c1")].into(), ..blog("c") })?;
    db.blogs.remove(&old)?;
    database.lines.sql();
    db.save_changes_async().await?;
    let sql = database.lines.sql();
    let kinds: Vec<_> = sql.iter().map(|s| s.lines().next().unwrap()).collect();
    // The database deletes the posts, which the context doesn't know.
    assert_eq!(
        kinds,
        [
            r#"DELETE FROM "blogs""#,
            r#"INSERT INTO "blogs" ("url", "owner_id")"#,
            r#"INSERT INTO "posts" ("title", "blog_id")"#
        ]
    );
    assert_eq!(added.entity().read().blog_id, 3);
    assert_eq!((db.posts.count_async().await?, db.comments.count_async().await?), (3, 2));
    Ok(())
}

#[tokio::test]
async fn foreign_keys_and_navigations_follow_each_other() -> Result<()> {
    for database in databases().await? {
        seed(&database).await?;
        let db = database.context();
        let posts = db.posts.order_by(|p| p.title).to_list_async().await?;
        assert!(posts[0].read().blog.is_none());
        let blogs = db.blogs.order_by(|b| b.url).to_list_async().await?;
        let (a, b) = (blogs[0].clone(), blogs[1].clone());
        // Reading the blogs links the posts that were read before.
        assert!(is(&posts[0].read().blog, &a));
        assert_eq!((titles(&a), titles(&b)), (vec!["a1".into(), "a2".into()], vec!["b1".into(), "b2".into()]));
        assert!(!db.change_tracker().has_changes()?);

        // The foreign key
        posts[0].write().blog_id = b.read().blog_id;
        db.change_tracker().detect_changes()?;
        assert!(is(&posts[0].read().blog, &b));
        assert_eq!((titles(&a).len(), titles(&b).len()), (1, 3));
        // The reference
        posts[0].write().blog.set(&a);
        db.change_tracker().detect_changes()?;
        assert_eq!(posts[0].read().blog_id, a.read().blog_id);
        assert_eq!((titles(&a).len(), titles(&b).len()), (2, 2));
        // The collection: out of one and into the other.
        let moved = a.read().posts.iter().find(|p| p.read().title == "a2").unwrap();
        assert!(a.write().posts.remove(&moved));
        b.write().posts.add(&moved);
        db.change_tracker().detect_changes()?;
        assert!(is(&moved.read().blog, &b));
        assert_eq!(moved.read().blog_id, b.read().blog_id);
        assert_eq!(db.posts.entry(&moved)?.state(), EntityState::Modified);
        // Only into the other
        a.write().posts.add(&moved);
        db.change_tracker().detect_changes()?;
        assert_eq!((titles(&a).len(), titles(&b).len()), (2, 2));
        b.write().posts.add(&moved);

        // A foreign key to something that isn't tracked
        posts[2].write().blog_id = 77;
        db.change_tracker().detect_changes()?;
        assert!(posts[2].read().blog.is_none());
        assert_eq!(titles(&b), ["a2", "b2"]);
        posts[2].write().blog_id = b.read().blog_id;

        db.save_changes_async().await?;
        let db = database.context();
        let blogs = db.blogs.include(|b| b.posts).order_by(|b| b.url).to_list_async().await?;
        assert_eq!((titles(&blogs[0]), titles(&blogs[1]).len()), (vec!["a1".into()], 3));
        assert!(!db.change_tracker().has_changes()?);
    }
    Ok(())
}

#[tokio::test]
async fn a_new_entity_with_a_foreign_key_value() -> Result<()> {
    for database in databases().await? {
        seed(&database).await?;
        let db = database.context();
        let a = db.blogs.find_async(1).await?.unwrap();
        let new = db.posts.add(Post { blog_id: 1, ..post("a3") })?.entity();
        assert!(is(&new.read().blog, &a));
        assert_eq!(titles(&a), ["a3"]);
        // Through the collection of a tracked blog
        a.write().posts.add(post("a4"));
        assert_eq!(db.save_changes_async().await?, 2);
        let added = a.read().posts.get(1).unwrap();
        assert_eq!((added.read().blog_id, added.read().post_id), (1, 6));
        assert_eq!(db.posts.entry(&added)?.state(), EntityState::Unchanged);
        // The key wins over nothing, and a navigation over the key.
        let b = db.blogs.find_async(2).await?.unwrap();
        let new = db.posts.add(Post { blog_id: 1, blog: (&b).into(), ..post("b3") })?.entity();
        assert_eq!(new.read().blog_id, 2);
    }
    Ok(())
}

#[tokio::test]
async fn a_deleted_principal_takes_its_dependents_with_it() -> Result<()> {
    for database in databases().await? {
        seed(&database).await?;
        let db = database.context();
        let blog = db.blogs.include(|b| b.posts).then_include(|p| p.comments).first_async().await?;
        let new = db.posts.add(Post { blog: (&blog).into(), ..post("new") })?;
        db.blogs.remove(&blog)?;
        assert_eq!(new.state(), EntityState::Detached);
        assert!(titles(&blog).len() == 2);
        let deleted = db.change_tracker().entries()?.iter().filter(|e| e.state() == EntityState::Deleted).count();
        assert_eq!(deleted, 5);
        // Everything that is deleted counts, dependents first.
        assert_eq!(db.save_changes_async().await?, 5);
        assert_eq!(db.change_tracker().entries()?.count(), 0);
        assert_eq!((db.posts.count_async().await?, db.comments.count_async().await?), (2, 2));
    }
    Ok(())
}

#[tokio::test]
async fn posts_that_move_away_are_not_deleted() -> Result<()> {
    for database in databases().await? {
        seed(&database).await?;
        let db = database.context();
        let blogs = db.blogs.include(|b| b.posts).then_include(|p| p.comments).to_list_async().await?;
        let (a, b) = (blogs[0].clone(), blogs[1].clone());
        let posts: Vec<_> = a.read().posts.iter().collect();
        // Before the blog is removed, without looking for changes...
        posts[0].write().blog.set(&b);
        db.blogs.remove(&a)?;
        assert_eq!(db.posts.entry(&posts[0])?.state(), EntityState::Modified);
        assert_eq!(db.posts.entry(&posts[1])?.state(), EntityState::Deleted);
        // ...and after it.
        b.write().posts.add(&posts[1]);
        let entry = db.posts.entry(&posts[1])?;
        db.change_tracker().detect_changes()?;
        assert_eq!(entry.state(), EntityState::Modified);
        let comment = posts[1].read().comments.get(0).unwrap();
        assert_eq!(db.comments.entry(&comment)?.state(), EntityState::Unchanged);

        assert_eq!(db.save_changes_async().await?, 3);
        assert_eq!((db.posts.count_async().await?, db.comments.count_async().await?), (4, 4));
        assert_eq!(titles(&b), ["a1", "a2", "b1", "b2"]);
    }
    Ok(())
}

#[tokio::test]
async fn optional_relationships_end_with_null() -> Result<()> {
    for database in databases().await? {
        let db = database.context();
        let boss = db.people.add(person("Boss"))?.entity();
        for name in ["Ann", "Bob", "Cat"] {
            boss.write().reports.add(person(name));
        }
        db.save_changes_async().await?;
        let reports: Vec<_> = boss.read().reports.iter().collect();
        assert_eq!(reports[2].read().manager_id, Some(boss.read().person_id));

        // Three ways to end it
        reports[0].write().manager.clear();
        reports[1].write().manager_id = None;
        boss.write().reports.remove(&reports[2]);
        db.change_tracker().detect_changes()?;
        for report in &reports {
            assert!(report.read().manager.is_none());
            assert_eq!(report.read().manager_id, None);
            assert_eq!(db.people.entry(report)?.state(), EntityState::Modified);
        }
        assert!(boss.read().reports.is_empty());
        reports[0].write().manager.set(&boss);
        // As in .NET, a property that has changed is written, whatever it is now.
        assert_eq!(db.save_changes_async().await?, 3);

        // Deleting the principal
        db.people.remove(&boss)?;
        assert_eq!(reports[0].read().manager_id, None);
        assert_eq!(db.save_changes_async().await?, 2);
        assert_eq!(db.people.where_(|p| p.manager_id.eq(None)).count_async().await?, 3);
    }
    Ok(())
}

#[tokio::test]
async fn orphans_are_deleted() -> Result<()> {
    for database in databases().await? {
        seed(&database).await?;
        let db = database.context();
        let blog = db.blogs.include(|b| b.posts).first_async().await?;
        let posts: Vec<_> = blog.read().posts.iter().collect();
        blog.write().posts.remove(&posts[0]);
        posts[1].write().blog.clear();
        // One that was never saved is forgotten.
        blog.write().posts.add(post("new"));
        db.change_tracker().detect_changes()?;
        let new = blog.read().posts.iter().last().unwrap();
        blog.write().posts.remove(&new);
        db.change_tracker().detect_changes()?;
        assert_eq!(db.posts.entry(&new)?.state(), EntityState::Detached);
        assert_eq!(db.posts.entry(&posts[1])?.state(), EntityState::Deleted);
        assert_eq!(db.save_changes_async().await?, 2);
        assert_eq!(db.posts.count_async().await?, 2);
        assert!(blog.read().posts.is_empty());
    }
    Ok(())
}

#[tokio::test]
async fn one_to_one() -> Result<()> {
    for database in databases().await? {
        let db = database.context();
        let ann = db.people.add(Person { profile: Profile::default().into(), ..person("Ann") })?.entity();
        let profile = ann.read().profile.get().unwrap();
        assert!(is(&profile.read().person, &ann));
        db.save_changes_async().await?;
        assert_eq!(profile.read().person_id, ann.read().person_id);

        // A desk has one profile, so a second one takes it over.
        let desk = db.desks.add(Desk { profile: (&profile).into(), ..Default::default() })?.entity();
        db.save_changes_async().await?;
        assert_eq!(profile.read().desk_id, Some(desk.read().desk_id));
        let bob = db.people.add(person("Bob"))?.entity();
        let other = Profile { person: (&bob).into(), desk: (&desk).into(), ..Default::default() };
        let other = db.profiles.add(other)?.entity();
        assert!(is(&desk.read().profile, &other));
        assert!(profile.read().desk.is_none());
        assert_eq!(profile.read().desk_id, None);
        db.save_changes_async().await?;
        // By value, and back at the same time
        let id = desk.read().desk_id;
        other.write().desk_id = None;
        profile.write().desk_id = Some(id);
        db.change_tracker().detect_changes()?;
        assert!(is(&desk.read().profile, &profile));
        assert!(other.read().desk.is_none());
        assert_eq!(db.save_changes_async().await?, 2);

        // The profile can't move to another person, because that is its key.
        let new = db.people.add(person("Eve"))?.entity();
        profile.write().person.set(&new);
        let error = db.change_tracker().detect_changes().unwrap_err();
        assert!(error.message().starts_with("The property 'Profile.person_id' is part of a key"), "{error}");
        profile.write().person.set(&ann);
        db.change_tracker().detect_changes()?;
        db.people.remove(&new)?;

        // Replacing it deletes the old one and updates its row.
        ann.write().profile.set(Profile { text: "new".into(), ..Default::default() });
        db.change_tracker().detect_changes()?;
        let new = ann.read().profile.get().unwrap();
        assert_eq!(new.read().person_id, ann.read().person_id);
        assert_eq!(db.profiles.entry(&new)?.state(), EntityState::Added);
        db.save_changes_async().await?;
        assert_eq!(db.profiles.entry(&profile)?.state(), EntityState::Detached);
        assert_eq!(db.profiles.count_async().await?, 2);

        let db = database.context();
        let people = db.people.include(|p| p.profile).order_by(|p| p.name).to_list_async().await?;
        assert_eq!(people[0].read().profile.get().unwrap().read().text, "new");
        assert!(db.entry(&people[0])?.reference(|p| p.profile).is_loaded());
    }
    Ok(())
}

#[tokio::test]
async fn composite_foreign_keys() -> Result<()> {
    for database in databases().await? {
        let db = database.context();
        for (row, number) in [(1, 1), (1, 2), (2, 1)] {
            let seat = Seat { row, number, tickets: [Ticket::default(), Ticket::default()].into() };
            db.seats.add(seat)?;
        }
        db.tickets.add(Ticket::default())?;
        assert_eq!(db.save_changes_async().await?, 10);
        let db = database.context();
        let seats = db.seats.include(|s| s.tickets).to_list_async().await?;
        for seat in &seats {
            let seat = seat.read();
            assert_eq!(seat.tickets.len(), 2);
            for ticket in &seat.tickets {
                assert_eq!((ticket.read().seat_row, ticket.read().seat_number), (Some(seat.row), Some(seat.number)));
            }
        }
        let ticket = seats[0].read().tickets.get(0).unwrap();
        ticket.write().seat.clear();
        assert_eq!(db.save_changes_async().await?, 1);
        assert_eq!((ticket.read().seat_row, ticket.read().seat_number), (None, None));
        let db = database.context();
        let tickets = db.tickets.include(|t| t.seat).as_no_tracking().to_list_async().await?;
        assert_eq!(tickets.iter().filter(|t| t.seat.is_none()).count(), 2);
        let tickets = db.tickets.to_list_async().await?;
        let ticket = tickets.iter().find(|t| t.read().seat_row == Some(2)).unwrap();
        db.entry(ticket)?.reference(|t| t.seat).load_async().await?;
        assert_eq!(ticket.read().seat.get().unwrap().read().row, 2);
    }
    Ok(())
}

#[tokio::test]
async fn loading_later() -> Result<()> {
    for database in databases().await? {
        seed(&database).await?;
        let db = database.context();
        let blog = db.blogs.first_async().await?;
        let entry = db.entry(&blog)?;
        let posts = entry.collection(|b| b.posts);
        assert!(!posts.is_loaded());
        assert_eq!(posts.query()?.count_where_async(|p| p.title.ends_with("2")).await?, 1);
        assert!(blog.read().posts.is_empty() && !posts.is_loaded());
        posts.load_async().await?;
        assert!(posts.is_loaded());
        assert_eq!(posts.current_value()?.len(), 2);
        let post = blog.read().posts.get(0).unwrap();
        assert!(db.entry(&post)?.reference(|p| p.blog).is_loaded());
        // Not read again
        database.lines.sql();
        posts.load_async().await?;
        assert!(database.lines.sql().is_empty());
        // Nothing to read
        entry.reference(|b| b.owner).load_async().await?;
        assert!(entry.reference(|b| b.owner).is_loaded());
        assert_eq!(entry.reference(|b| b.owner).query()?.count_async().await?, 0);
        let new = db.blogs.add(Blog::default())?;
        assert_eq!(new.collection(|b| b.posts).query()?.count_async().await?, 0);
        new.collection(|b| b.posts).load_async().await?;
        let detached = db.entry(&Tracked::new(Blog::default()))?;
        let error = detached.collection(|b| b.posts).load_async().await.unwrap_err();
        assert!(error.message().contains("cannot be loaded because the entity is not being tracked"), "{error}");
    }
    Ok(())
}

#[tokio::test]
async fn include_without_tracking() -> Result<()> {
    for database in databases().await? {
        seed(&database).await?;
        let db = database.context();
        let query = db.blogs.include(|b| b.posts).then_include(|p| p.comments).include(|b| b.owner);
        let blogs = query.order_by_descending(|b| b.url).as_no_tracking().to_list_async().await?;
        assert_eq!(blogs[0].url, "b");
        for blog in &blogs {
            assert_eq!((blog.posts.len(), blog.owner.is_none()), (2, true));
            for post in &blog.posts {
                assert!(post.read().blog.is_none());
                assert_eq!(post.read().comments.get(0).unwrap().read().text, format!("on {}", post.read().title));
            }
        }
        let comments = db.comments.include(|c| c.post).then_include(|p| p.blog).as_no_tracking();
        let comments = comments.to_list_async().await?;
        let blog = comments[3].post.get().unwrap().read().blog.get().unwrap();
        assert_eq!(blog.read().url, "b");
        assert_eq!(db.change_tracker().entries()?.count(), 0);
    }
    Ok(())
}

#[tokio::test]
async fn include_of_filtered_queries() -> Result<()> {
    for database in databases().await? {
        seed(&database).await?;
        let db = database.context();
        let query = db.posts.where_(|p| p.title.starts_with("b")).order_by_descending(|p| p.title).take(1);
        database.lines.sql();
        let post = query.include(|p| p.comments).include(|p| p.blog).single_async().await?;
        let sql = database.lines.sql();
        if !database.is_in_memory() {
            assert_eq!(sql.len(), 3);
            let condition = sql[1].lines().last().unwrap();
            let is_expected = match database.kind {
                Kind::PostgreSql => condition == r#"WHERE "c"."post_id" = ANY($1);"#,
                _ => condition.ends_with(r#""post_id" = @p0;"#) || condition.contains("IN (@p0)"),
            };
            assert!(is_expected, "{condition}");
        }
        assert_eq!(post.read().comments.len(), 1);
        assert_eq!(post.read().blog.get().unwrap().read().url, "b");
        assert_eq!(db.change_tracker().entries()?.count(), 3);
        // No rows, no more queries
        let none = db.posts.where_(|p| p.title.eq("x")).include(|p| p.comments).to_list_async().await?;
        assert_eq!(none.count(), 0);
    }
    Ok(())
}

#[tokio::test]
async fn include_of_many() -> Result<()> {
    for database in databases().await? {
        let db = database.context();
        for number in 0..2500 {
            db.blogs.add(Blog { posts: [post("x")].into(), ..blog(&number.to_string()) })?;
        }
        assert_eq!(db.save_changes_async().await?, 5000);
        let db = database.context();
        let blogs = db.blogs.include(|b| b.posts).to_list_async().await?;
        assert!(blogs.iter().all(|b| b.read().posts.len() == 1));
    }
    Ok(())
}

#[tokio::test]
async fn attach_and_update_a_graph() -> Result<()> {
    for database in databases().await? {
        seed(&database).await?;
        // As a web API gets it: one post is changed and one is new.
        let changed = Post { post_id: 1, blog_id: 1, ..post("changed") };
        let graph = Blog { blog_id: 1, posts: [changed, post("new")].into(), ..blog("a") };
        let db = database.context();
        let entry = db.blogs.update(graph)?;
        let states: Vec<_> = entry.entity().read().posts.iter().map(|p| db.posts.entry(&p).unwrap().state()).collect();
        assert_eq!(
            (entry.state(), &states[..]),
            (EntityState::Modified, &[EntityState::Modified, EntityState::Added][..])
        );
        assert_eq!(db.save_changes_async().await?, 3);
        assert_eq!(db.posts.where_(|p| p.blog_id.eq(1)).count_async().await?, 3);

        let db = database.context();
        let entry =
            db.blogs.attach(Blog { blog_id: 1, posts: [Post { post_id: 1, ..post("x") }].into(), ..blog("a") })?;
        let stored = entry.entity().read().posts.get(0).unwrap();
        assert_eq!((entry.state(), db.posts.entry(&stored)?.state()), (EntityState::Unchanged, EntityState::Unchanged));
        assert_eq!(stored.read().blog_id, 1);
        // Only the entity itself
        let db = database.context();
        let graph =
            Tracked::new(Blog { blog_id: 1, posts: [Post { post_id: 1, ..Default::default() }].into(), ..blog("a") });
        db.entry(&graph)?.set_state(EntityState::Unchanged)?;
        assert_eq!(db.entry(&graph)?.state(), EntityState::Unchanged);
        // A conflict leaves nothing behind.
        let db = database.context();
        let twice = [Post { post_id: 5, ..post("1") }, Post { post_id: 5, ..post("2") }];
        assert!(db.blogs.attach(Blog { blog_id: 9, posts: twice.into(), ..blog("a") }).is_err());
        assert_eq!(db.change_tracker().entries()?.count(), 0);
    }
    Ok(())
}

#[tokio::test]
async fn undoing_changes() -> Result<()> {
    for database in databases().await? {
        seed(&database).await?;
        let db = database.context();
        let blogs = db.blogs.include(|b| b.posts).to_list_async().await?;
        let (a, b) = (blogs[0].clone(), blogs[1].clone());
        let post = a.read().posts.get(0).unwrap();
        let entry = db.posts.entry(&post)?;
        post.write().blog.set(&b);
        entry.set_state(EntityState::Unchanged)?;
        assert!(is(&post.read().blog, &a));
        assert_eq!((post.read().blog_id, titles(&a).len(), titles(&b).len()), (1, 2, 2));
        post.write().blog_id = 2;
        entry.property(|p| p.blog_id).set_is_modified(false)?;
        assert!(is(&post.read().blog, &a));
        assert_eq!(entry.state(), EntityState::Unchanged);
        post.write().blog.set(&b);
        entry.reload_async().await?;
        assert!(is(&post.read().blog, &a));
        assert_eq!(entry.state(), EntityState::Unchanged);
        // An orphan comes back.
        post.write().blog.clear();
        db.change_tracker().detect_changes()?;
        assert_eq!((entry.state(), titles(&a).len()), (EntityState::Deleted, 1));
        entry.set_state(EntityState::Unchanged)?;
        assert!(is(&post.read().blog, &a));
        assert_eq!(titles(&a).len(), 2);
        assert_eq!(db.save_changes_async().await?, 0);
    }
    Ok(())
}

#[tokio::test]
async fn detached_entities_leave_navigations() -> Result<()> {
    for database in databases().await? {
        seed(&database).await?;
        let db = database.context();
        let blog = db.blogs.include(|b| b.posts).first_async().await?;
        let posts: Vec<_> = blog.read().posts.iter().collect();
        db.posts.entry(&posts[0])?.set_state(EntityState::Detached)?;
        assert_eq!(titles(&blog), ["a2"]);
        assert!(posts[0].read().blog.is_some());
        db.change_tracker().detect_changes()?;
        assert_eq!(db.change_tracker().entries()?.count(), 2);
        // Its dependents go with a principal.
        db.blogs.entry(&blog)?.set_state(EntityState::Detached)?;
        assert_eq!(db.change_tracker().entries()?.count(), 0);
        assert!(posts[1].read().blog.is_none());
        assert_eq!(db.save_changes_async().await?, 0);
    }
    Ok(())
}

#[tokio::test]
async fn an_added_principal_that_is_removed() -> Result<()> {
    for database in databases().await? {
        let db = database.context();
        let boss = db.people.add(Person { reports: [person("Ann")].into(), ..person("Boss") })?.entity();
        let ann = boss.read().reports.get(0).unwrap();
        db.people.remove(&boss)?;
        // Ann stays, without a foreign key to nothing.
        assert_eq!((ann.read().manager_id, ann.read().manager.is_none()), (None, true));
        assert_eq!(db.save_changes_async().await?, 1);
        assert_eq!(db.people.single_async().await?.read().name, "Ann");
    }
    Ok(())
}

#[tokio::test]
async fn setting_the_key_of_an_added_principal() -> Result<()> {
    for database in databases().await? {
        let db = database.context();
        let blog = db.blogs.add(Blog { posts: [post("1")].into(), ..blog("a") })?.entity();
        let post = blog.read().posts.get(0).unwrap();
        blog.write().blog_id = 50;
        db.change_tracker().detect_changes()?;
        assert_eq!(post.read().blog_id, 50);
        // Also if nothing looks for changes before the save.
        db.change_tracker().set_auto_detect_changes_enabled(false);
        blog.write().blog_id = 60;
        assert_eq!(db.save_changes_async().await?, 2);
        assert_eq!(post.read().blog_id, 60);
        assert!(is(&post.read().blog, &blog));
        assert_eq!(db.posts.as_no_tracking().single_async().await?.blog_id, 60);
    }
    Ok(())
}

#[tokio::test]
async fn saves_that_are_not_accepted_can_be_repeated() -> Result<()> {
    let database = sqlite().await?;
    let db = database.context();
    let blog = db.blogs.add(Blog { posts: [post("1")].into(), ..blog("a") })?.entity();
    let post = blog.read().posts.get(0).unwrap();
    let transaction = db.database().begin_transaction_async().await?;
    assert_eq!(db.save_changes_async_accepting(false).await?, 2);
    assert_eq!(post.read().blog_id, blog.read().blog_id);
    transaction.rollback_async().await?;
    // Someone else takes the key.
    database.context().blogs.add(Blog::default())?;
    let other = database.context();
    other.blogs.add(Blog { url: "other".into(), ..Default::default() })?;
    other.save_changes_async().await?;
    assert_eq!(db.save_changes_async().await?, 2);
    assert_eq!((blog.read().blog_id, post.read().blog_id), (2, 2));
    assert_eq!(db.save_changes_async().await?, 0);
    assert!(is(&post.read().blog, &blog));
    Ok(())
}

#[tokio::test]
async fn a_failed_save_keeps_the_relationships() -> Result<()> {
    let database = sqlite().await?;
    let db = database.context();
    let blog = db.blogs.add(Blog { posts: [post("1")].into(), ..blog("a") })?.entity();
    let wrong = db.posts.add(Post { blog_id: 99, ..post("wrong") })?.entity();
    let error = db.save_changes_async().await.unwrap_err();
    assert!(error.is(&ExceptionKind::DbUpdateException), "{error}");
    let failed = db.failed_entries(&error);
    assert!(Tracked::ptr_eq(&failed[0].entity::<Post>().unwrap(), &wrong));
    let first = blog.read().posts.get(0).unwrap();
    assert_eq!((blog.read().blog_id, first.read().blog_id), (0, 0));
    wrong.write().blog.set(&blog);
    assert_eq!(db.save_changes_async().await?, 3);
    assert_eq!((wrong.read().blog_id, first.read().blog_id), (1, 1));
    Ok(())
}

#[tokio::test]
async fn circles_are_reported_or_saved() -> Result<()> {
    for database in databases().await? {
        let db = database.context();
        let ann = db.people.add(person("Ann"))?.entity();
        let bob = db.people.add(Person { manager: (&ann).into(), ..person("Bob") })?.entity();
        ann.write().manager.set(&bob);
        let error = db.save_changes_async().await.unwrap_err();
        assert!(
            error.message().contains("a circular dependency was detected")
                && error.message().contains("'Person [Added] <- Person [Added] <- Person [Added]'"),
            "{error}"
        );
        // In two steps it works.
        ann.write().manager.clear();
        db.save_changes_async().await?;
        ann.write().manager.set(&bob);
        assert_eq!(db.save_changes_async().await?, 1);
        // Their own manager
        bob.write().manager.set(&bob);
        assert_eq!(db.save_changes_async().await?, 1);
        assert_eq!(bob.read().manager_id, Some(bob.read().person_id));
    }
    Ok(())
}

#[tokio::test]
async fn chains_are_saved_and_dropped() -> Result<()> {
    for database in databases().await? {
        let db = database.context();
        let mut last: Option<Tracked<Person>> = None;
        for number in 0..300 {
            let manager = last.as_ref().map(Into::into).unwrap_or_default();
            last = Some(db.people.add(Person { manager, ..person(&number.to_string()) })?.entity());
        }
        assert_eq!(db.save_changes_async().await?, 300);
        let first = db.people.where_(|p| p.manager_id.eq(None)).single_async().await?;
        assert_eq!(first.read().name, "0");
        db.people.remove(last.unwrap())?;
        assert_eq!(db.save_changes_async().await?, 1);
    }
    // Longer than the stack is deep
    let mut next = Reference::new();
    for _ in 0..200_000 {
        next = Person { manager: next, ..Default::default() }.into();
    }
    drop(next);
    Ok(())
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // the mistake that this is about
async fn a_borrowed_entity() -> Result<()> {
    for database in databases().await? {
        seed(&database).await?;
        let db = database.context();
        let blog = db.blogs.first_async().await?;
        {
            let _guard = blog.read();
            assert_eq!(db.posts.to_list_async().await?.len(), 4);
            let error = db.change_tracker().detect_changes().unwrap_err();
            assert!(error.message().contains("is still borrowed"), "{error}");
        }
        // The links aren't lost.
        db.change_tracker().detect_changes()?;
        assert_eq!(titles(&blog), ["a1", "a2"]);
        assert!(!db.change_tracker().has_changes()?);
    }
    Ok(())
}

#[tokio::test]
async fn entities_are_freed_with_the_context() -> Result<()> {
    for database in databases().await? {
        seed(&database).await?;
        let read = || async {
            let db = database.context();
            let blogs = db.blogs.include(|b| b.posts).then_include(|p| p.comments).to_list_async().await?;
            Ok::<_, Exception>((db, blogs))
        };
        let (db, blogs) = read().await?;
        let post = blogs[0].read().posts.get(0).unwrap();
        drop(blogs);
        drop(db);
        // Everything that the post refers to is still there.
        let blog = post.read().blog.get().unwrap();
        assert_eq!(titles(&blog), ["a1", "a2"]);
        assert_eq!(post.read().comments.len(), 1);
        drop(blog);
        // Nothing else holds the post, so it can be taken.
        let post = post.try_into_inner().unwrap();
        assert_eq!(post.title, "a1");
    }
    Ok(())
}

#[tokio::test]
async fn without_automatic_detection() -> Result<()> {
    for database in databases().await? {
        let db = database.context();
        db.change_tracker().set_auto_detect_changes_enabled(false);
        let blog = db.blogs.add(blog("a"))?.entity();
        blog.write().posts.add(post("1"));
        assert_eq!(db.save_changes_async().await?, 1);
        db.change_tracker().detect_changes()?;
        assert_eq!(db.save_changes_async().await?, 1);
        assert_eq!(blog.read().posts.get(0).unwrap().read().blog_id, 1);
    }
    Ok(())
}

#[tokio::test]
async fn tables_that_refer_to_each_other() -> Result<()> {
    #[derive(Debug, Entity, Default)]
    struct Author {
        author_id: i32,
        #[inverse_property(author)]
        books: Collection<Book>,
        best_book_id: Option<i32>,
        best_book: Reference<Book>,
    }
    #[derive(Debug, Entity, Default)]
    struct Book {
        book_id: i32,
        author_id: i32,
        author: Reference<Author>,
    }
    #[derive(DbContext)]
    struct Library {
        context: DbContext,
        authors: DbSet<Author>,
        books: DbSet<Book>,
    }
    let file = TempDatabase::new();
    let db = Library::new(file.options())?;
    assert!(db.database().ensure_created_async().await?);
    let author = db.authors.add(Author { books: [Book::default()].into(), ..Default::default() })?.entity();
    db.save_changes_async().await?;
    let book = author.read().books.get(0).unwrap();
    author.write().best_book.set(&book);
    assert_eq!(db.save_changes_async().await?, 1);
    assert_eq!(author.read().best_book_id, Some(1));
    assert_eq!(db.books.count_async().await?, 1);
    // They are deleted in one order only after one lets go of the other.
    db.authors.remove(&author)?;
    let error = db.save_changes_async().await.unwrap_err();
    assert!(error.message().contains("circular dependency"), "{error}");
    db.authors.entry(&author)?.set_state(EntityState::Unchanged)?;
    // As in .NET, the deletion of a dependent is taken back separately.
    assert_eq!(db.books.entry(&book)?.state(), EntityState::Deleted);
    db.books.entry(&book)?.set_state(EntityState::Unchanged)?;
    author.write().best_book.clear();
    db.save_changes_async().await?;
    db.authors.remove(&author)?;
    assert_eq!(db.save_changes_async().await?, 2);
    Ok(())
}

#[tokio::test]
async fn the_script_has_constraints_and_indexes() -> Result<()> {
    let database = sqlite().await?;
    let script = database.context().database().generate_create_script()?;
    let has = |text: &str| assert!(script.contains(text), "{text}\n{script}");
    has(
        r#"    CONSTRAINT "FK_posts_blogs_blog_id" FOREIGN KEY ("blog_id") REFERENCES "blogs" ("blog_id") ON DELETE CASCADE"#,
    );
    has(r#"    CONSTRAINT "FK_people_people_manager_id" FOREIGN KEY ("manager_id") REFERENCES "people" ("person_id")
"#);
    has(r#"FOREIGN KEY ("seat_row", "seat_number") REFERENCES "seats" ("row", "number")
"#);
    has(r#"CREATE INDEX "IX_posts_blog_id" ON "posts" ("blog_id");"#);
    has(r#"CREATE UNIQUE INDEX "IX_profiles_desk_id" ON "profiles" ("desk_id");"#);
    has(r#"CREATE INDEX "IX_post_tags_tag_id" ON "post_tags" ("tag_id");"#);
    // The primary key is an index too.
    assert!(!script.contains("IX_post_tags_post_id") && !script.contains("IX_profiles_person_id"));
    let position = |table: &str| script.find(&format!("CREATE TABLE \"{table}\"")).unwrap();
    assert!(position("people") < position("blogs") && position("blogs") < position("posts"));
    assert!(position("posts") < position("comments"));
    Ok(())
}

#[tokio::test]
async fn deleted_entities_are_freed() -> Result<()> {
    for database in databases().await? {
        seed(&database).await?;
        let db = database.context();
        let blog = db.blogs.include(|b| b.posts).then_include(|p| p.comments).first_async().await?;
        let post = blog.read().posts.get(0).unwrap();
        db.blogs.remove(&blog)?;
        db.save_changes_async().await?;
        drop(post);
        let posts: Vec<_> = blog.try_into_inner().unwrap().posts.iter().collect();
        for post in posts {
            post.try_into_inner().unwrap();
        }
    }
    Ok(())
}

mod delete_behaviors {
    use super::*;
    use rustnet_entity_framework_core::metadata::DeleteBehavior;

    #[derive(Debug, Entity, Default)]
    struct Parent {
        id: i32,
        set_null: Collection<SetNull>,
        restrict: Collection<Restrict>,
        client_cascade: Collection<ClientCascade>,
        client_no_action: Collection<ClientNoAction>,
        required: Collection<Required>,
    }

    macro_rules! children {
        ($($name:ident $key:ty),+) => {$(
            #[derive(Debug, Entity, Default)]
            struct $name {
                id: i32,
                parent_id: $key,
            }
        )+};
    }
    children!(SetNull Option<i32>, Restrict Option<i32>, ClientCascade i32, ClientNoAction Option<i32>, Required i32);

    #[allow(dead_code)] // Not every set is used.
    #[derive(DbContext)]
    struct Family {
        context: DbContext,
        parents: DbSet<Parent>,
        set_null: DbSet<SetNull>,
        restrict: DbSet<Restrict>,
        client_cascade: DbSet<ClientCascade>,
        client_no_action: DbSet<ClientNoAction>,
        required: DbSet<Required>,
    }

    impl Family {
        fn on_model_creating(model: &mut ModelBuilder) -> Result<()> {
            let mut parent = model.entity::<Parent>();
            parent.has_many(|p| p.set_null).with_one_without_navigation().on_delete(DeleteBehavior::SetNull);
            parent.has_many(|p| p.restrict).with_one_without_navigation().on_delete(DeleteBehavior::Restrict);
            let mut cascade = parent.has_many(|p| p.client_cascade).with_one_without_navigation();
            cascade.on_delete(DeleteBehavior::ClientCascade);
            let mut no_action = parent.has_many(|p| p.client_no_action).with_one_without_navigation();
            no_action.on_delete(DeleteBehavior::ClientNoAction);
            parent.has_many(|p| p.required).with_one_without_navigation().on_delete(DeleteBehavior::NoAction);
            Ok(())
        }
    }

    async fn family(file: &TempDatabase) -> Result<Family> {
        let db = Family::new(file.options())?;
        db.database().ensure_created_async().await?;
        db.parents.add(Parent {
            set_null: [SetNull::default()].into(),
            restrict: [Restrict::default()].into(),
            client_cascade: [ClientCascade::default()].into(),
            ..Default::default()
        })?;
        db.save_changes_async().await?;
        Family::new(file.options())
    }

    #[tokio::test]
    async fn of_tracked_entities() -> Result<()> {
        let file = TempDatabase::new();
        let db = family(&file).await?;
        let query = db.parents.include(|p| p.set_null).include(|p| p.restrict).include(|p| p.client_cascade);
        let parent = query.single_async().await?;
        db.parents.remove(&parent)?;
        assert_eq!(db.save_changes_async().await?, 4);
        assert_eq!((file.count("set_null"), file.count("restrict"), file.count("client_cascade")), (1, 1, 0));
        assert_eq!(db.restrict.single_async().await?.read().parent_id, None);
        Ok(())
    }

    #[tokio::test]
    async fn of_the_database() -> Result<()> {
        let file = TempDatabase::new();
        let db = family(&file).await?;
        let script = db.database().generate_create_script()?;
        assert!(script.contains(r#"REFERENCES "parents" ("id") ON DELETE SET NULL"#), "{script}");
        assert!(script.contains(r#"REFERENCES "parents" ("id") ON DELETE RESTRICT"#), "{script}");
        let parent = db.parents.single_async().await?;
        db.parents.remove(&parent)?;
        // The children that aren't tracked still refer to it.
        assert!(db.save_changes_async().await.unwrap_err().is(&ExceptionKind::DbUpdateException));
        db.restrict.load_async().await?;
        db.client_cascade.load_async().await?;
        // They were read after the parent was removed.
        assert_eq!(db.save_changes_async().await?, 3);
        assert_eq!(db.set_null.single_async().await?.read().parent_id, None);
        Ok(())
    }

    #[tokio::test]
    async fn undoing_the_end_of_a_required_relationship() -> Result<()> {
        let file = TempDatabase::new();
        let db = family(&file).await?;
        let parent = db.parents.add(Parent { required: [Required::default()].into(), ..Default::default() })?.entity();
        db.save_changes_async().await?;
        let child = parent.read().required.get(0).unwrap();
        parent.write().required.clear();
        assert!(db.save_changes_async().await.is_err());
        db.entry(&child)?.set_state(EntityState::Unchanged)?;
        assert!(Tracked::ptr_eq(&parent.read().required.get(0).unwrap(), &child));
        assert_eq!(db.save_changes_async().await?, 0);
        Ok(())
    }

    #[tokio::test]
    async fn without_an_action() -> Result<()> {
        let file = TempDatabase::new();
        let db = family(&file).await?;
        let parent = db.parents.add(Parent {
            client_no_action: [ClientNoAction::default()].into(),
            required: [Required::default()].into(),
            ..Default::default()
        })?;
        let parent = parent.entity();
        db.save_changes_async().await?;
        let children: (Tracked<ClientNoAction>, Tracked<Required>) =
            (parent.read().client_no_action.get(0).unwrap(), parent.read().required.get(0).unwrap());
        db.parents.remove(&parent)?;
        assert_eq!(db.entry(&children.0)?.state(), EntityState::Unchanged);
        assert!(children.0.read().parent_id.is_some());
        // CoreStrings.RelationshipConceptualNull
        let error = db.save_changes_async().await.unwrap_err();
        assert!(
            error.message().starts_with(
                "The association between entity types 'Parent' and 'Required' has been severed, but the relationship is"
            ),
            "{error}"
        );
        let other = db.parents.find_async(1).await?.unwrap();
        other.write().required.add(&children.1);
        children.0.write().parent_id = None;
        assert_eq!(db.save_changes_async().await?, 3);
        assert_eq!(children.1.read().parent_id, 1);
        Ok(())
    }
}

/// `xorshift`
struct Random(u64);

impl Random {
    fn next(&mut self, below: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % below as u64) as usize
    }

    fn pick<T: Clone>(&mut self, items: &[T]) -> Option<T> {
        (!items.is_empty()).then(|| items[self.next(items.len())].clone())
    }
}

/// The entities that aren't deleted.
fn local<T: Entity>(db: &Db) -> Vec<Tracked<T>> {
    db.set::<T>().unwrap().local().unwrap().into_iter().collect()
}

/// Whether foreign keys, references and collections say the same.
fn check(db: &Db) -> Result<()> {
    let (blogs, posts, people) = (local::<Blog>(db), local::<Post>(db), local::<Person>(db));
    let contains = |posts: &Collection<Post>, post| posts.contains(post);
    for post in &posts {
        let key = db.posts.entry(post)?.property(|p| p.blog_id).current_value()?;
        let mut principal = None;
        for blog in &blogs {
            if db.blogs.entry(blog)?.property(|b| b.blog_id).current_value()? == key {
                principal = Some(blog);
            }
        }
        // It can also be a blog that is about to be deleted, with the post.
        let is_deleted = |b: &Tracked<Blog>| db.blogs.entry(b).unwrap().state() == EntityState::Deleted;
        let reference = post.read().blog.get().filter(|b| !is_deleted(b));
        assert_eq!(reference.as_ref().map(|b| b.read().url.clone()), principal.map(|b| b.read().url.clone()));
        for blog in &blogs {
            let is_principal = principal.is_some_and(|p| Tracked::ptr_eq(p, blog));
            assert_eq!(contains(&blog.read().posts, post), is_principal);
            assert_eq!(
                blog.read().posts.iter().filter(|p| Tracked::ptr_eq(p, post)).count(),
                usize::from(is_principal)
            );
        }
    }
    for person in &people {
        let key = db.people.entry(person)?.property(|p| p.manager_id).current_value()?;
        let is_deleted = |p: &Tracked<Person>| db.people.entry(p).unwrap().state() == EntityState::Deleted;
        let manager = person.read().manager.get();
        if manager.as_ref().is_some_and(is_deleted) {
            continue;
        }
        assert_eq!(manager.is_some(), key.is_some());
        for other in &people {
            let is_manager = manager.as_ref().is_some_and(|m| Tracked::ptr_eq(m, other));
            assert_eq!(other.read().reports.contains(person), is_manager);
            if is_manager {
                assert_eq!(db.people.entry(other)?.property(|p| p.person_id).current_value()?, key.unwrap());
            }
        }
    }
    Ok(())
}

/// The rows, and what the context says they are.
async fn compare_with_database(database: &Database, db: &Db) -> Result<()> {
    let stored = database.context();
    let mut expected: Vec<_> = local::<Post>(db).iter().map(|p| (p.read().title.clone(), p.read().blog_id)).collect();
    let mut actual: Vec<_> =
        stored.posts.as_no_tracking().to_list_async().await?.iter().map(|p| (p.title.clone(), p.blog_id)).collect();
    expected.sort();
    actual.sort();
    assert_eq!(actual, expected);
    let mut expected: Vec<_> = local::<Person>(db).iter().map(|p| (p.read().person_id, p.read().manager_id)).collect();
    let mut actual: Vec<_> =
        stored.people.as_no_tracking().to_list_async().await?.iter().map(|p| (p.person_id, p.manager_id)).collect();
    expected.sort();
    actual.sort();
    assert_eq!(actual, expected);
    assert_eq!(stored.blogs.count_async().await?, local::<Blog>(db).len());
    Ok(())
}

/// Doesn't look for changes, so that several are found together.
fn state<T: Entity>(db: &Db, entity: &Tracked<T>) -> EntityState {
    db.change_tracker().set_auto_detect_changes_enabled(false);
    let state = db.entry(entity).unwrap().state();
    db.change_tracker().set_auto_detect_changes_enabled(true);
    state
}

fn seeds() -> std::ops::RangeInclusive<u64> {
    1..=std::env::var("SEEDS").map_or(12, |s| s.parse().unwrap())
}

#[tokio::test]
async fn random_changes() -> Result<()> {
    for seed in seeds() {
        for database in databases().await? {
            eprintln!("seed {seed} {}", !database.is_in_memory());
            let mut random = Random(0x9E37_79B9_7F4A_7C15_u64.wrapping_mul(seed));
            let mut db = database.context();
            let mut number = 0;
            for _ in 0..150 {
                number += 1;
                let (blogs, posts, people) = (local::<Blog>(&db), local::<Post>(&db), local::<Person>(&db));
                // Several changes at once are only found together.
                for _ in 0..=random.next(3) {
                    let op = random.next(19);
                    if let 7 | 8 | 13 = op {
                        // A new entity that is removed, but was just put into a
                        // navigation, is found again there.
                        db.change_tracker().detect_changes()?;
                    }
                    // One that was removed before it was saved has a key in
                    // memory, so it would be taken for a stored one.
                    let blog_ = random.pick(&blogs).filter(|b| state(&db, b) != EntityState::Detached);
                    let post_ = random.pick(&posts).filter(|p| state(&db, p) != EntityState::Detached);
                    let [person_, other] =
                        [0; 2].map(|_| random.pick(&people).filter(|p| state(&db, p) != EntityState::Detached));

                    match (op, blog_, post_, person_, other) {
                        (0, ..) => drop(db.blogs.add(blog(&number.to_string()))?),
                        (1, Some(blog), ..) => blog.write().posts.add(post(&number.to_string())),
                        (2, Some(blog), ..) => {
                            drop(db.posts.add(Post { blog: (&blog).into(), ..post(&number.to_string()) })?);
                        }
                        (3, Some(blog), Some(post), ..) => post.write().blog.set(&blog),
                        (4, Some(blog), Some(post), ..) => blog.write().posts.add(&post),
                        (5, Some(blog), Some(post), ..) if blog.read().blog_id != 0 => {
                            let id = blog.read().blog_id;
                            post.write().blog_id = id;
                        }
                        (6, _, Some(post), ..) => post.write().blog.clear(),
                        (7, _, Some(post), ..) => drop(db.posts.remove(&post)?),
                        // Removing a blog that was never saved detaches the posts
                        // that moved there, as in .NET, so they aren't compared.
                        (8, Some(blog), ..) if db.blogs.entry(&blog)?.state() != EntityState::Added => {
                            if random.next(3) == 0 {
                                db.blogs.remove(&blog)?;
                            }
                        }
                        (9, ..) => drop(db.people.add(person(&number.to_string()))?),
                        // Managers were hired before their reports, so there are
                        // no circles.
                        (10 | 11, _, _, Some(a), Some(b)) => {
                            let number = |p: &Tracked<Person>| p.read().name.parse::<i32>().unwrap();
                            if number(&a) < number(&b) {
                                if random.next(2) == 0 { b.write().manager.set(&a) } else { a.write().reports.add(&b) }
                            }
                        }
                        (12, _, _, Some(person), _) => person.write().manager.clear(),
                        (13, _, _, Some(person), _) => drop(db.people.remove(&person)?),
                        (14, ..) => {
                            db.save_changes_async().await?;
                            compare_with_database(&database, &db).await?;
                        }
                        (15, ..) if random.next(3) == 0 => {
                            db.save_changes_async().await?;
                            db = database.context();
                            db.posts.load_async().await?;
                            db.people.load_async().await?;
                            db.blogs.load_async().await?;
                            break;
                        }
                        (16, _, Some(post), ..) if state(&db, &post) != EntityState::Added => {
                            db.posts.entry(&post)?.set_state(EntityState::Unchanged)?;
                        }
                        (17, _, Some(post), ..) if state(&db, &post) != EntityState::Added => {
                            db.posts.entry(&post)?.reload_async().await?;
                        }
                        (18, _, _, Some(person), _) if state(&db, &person) != EntityState::Added => {
                            db.people.entry(&person)?.reload_async().await?;
                        }
                        _ => {}
                    }
                }
                check(&db)?;
            }
            db.save_changes_async().await?;
            compare_with_database(&database, &db).await?;
        }
    }
    Ok(())
}

#[tokio::test]
async fn dependents_of_dependents_that_have_moved() -> Result<()> {
    for database in databases().await? {
        seed(&database).await?;
        let db = database.context();
        let blogs = db.blogs.order_by(|b| b.blog_id).include(|b| b.posts).then_include(|p| p.comments);
        let blogs = blogs.to_list_async().await?;
        let post = blogs[0].read().posts.get(0).unwrap();
        let comment = post.read().comments.get(0).unwrap();
        let other = blogs[1].read().posts.get(0).unwrap();
        // The application hasn't told anyone.
        comment.write().post_id = other.read().post_id;
        db.blogs.remove(&blogs[0])?;
        assert_eq!(db.entry(&post)?.state(), EntityState::Deleted);
        assert_eq!(db.entry(&comment)?.state(), EntityState::Modified);
        assert!(Tracked::ptr_eq(&comment.read().post.get().unwrap(), &other));
        db.save_changes_async().await?;
        let id = comment.read().comment_id;
        assert!(database.context().comments.find_async(id).await?.is_some());
    }
    Ok(())
}

#[tokio::test]
async fn reloading_after_a_new_principal() -> Result<()> {
    for database in databases().await? {
        seed(&database).await?;
        let db = database.context();
        let (old, post) = (db.blogs.find_async(1).await?.unwrap(), db.posts.find_async(1).await?.unwrap());
        let new = db.blogs.add(blog("new"))?.entity();
        post.write().blog.set(&new);
        db.change_tracker().detect_changes()?;
        db.entry(&post)?.reload_async().await?;
        assert_eq!(db.entry(&post)?.state(), EntityState::Unchanged);
        assert!(Tracked::ptr_eq(&post.read().blog.get().unwrap(), &old));
        assert!(new.read().posts.is_empty());
        post.write().title = "changed".into();
        db.save_changes_async().await?;

        let person = db.people.add(Person::default())?.entity();
        old.write().owner.set(&person);
        db.change_tracker().detect_changes()?;
        let owner = database.context().blogs.find_async(1).await?.unwrap().read().owner_id;
        db.entry(&old)?.reload_async().await?;
        assert_eq!(old.read().owner_id, owner);
        assert!(old.read().owner.get().is_none_or(|o| !Tracked::ptr_eq(&o, &person)));
        if database.is_in_memory() {
            continue; // It has no temporary keys.
        }
        // Attaching would make the new blog's temporary key a stored value.
        post.write().blog.set(&new);
        db.change_tracker().detect_changes()?;
        db.blogs.remove(&new)?;
        let new = db.blogs.add(blog("newer"))?.entity();
        let post = db.posts.find_async(2).await?.unwrap();
        post.write().blog.set(&new);
        db.change_tracker().detect_changes()?;
        let error = db.posts.attach(&post).unwrap_err();
        assert!(error.message().starts_with("The property 'Post.blog_id' has a temporary value"), "{error}");
    }
    Ok(())
}

#[tokio::test]
async fn loading_after_the_foreign_key_has_changed() -> Result<()> {
    for database in databases().await? {
        seed(&database).await?;
        let db = database.context();
        let post = db.posts.where_(|p| p.post_id.eq(1)).include(|p| p.blog).first_async().await?;
        post.write().blog_id = 2;
        db.change_tracker().detect_changes()?;
        let entry = db.entry(&post)?;
        assert!(!entry.reference(|p| p.blog).is_loaded());
        entry.reference(|p| p.blog).load_async().await?;
        assert_eq!(post.read().blog.get().unwrap().read().blog_id, 2);
    }
    Ok(())
}

#[tokio::test]
async fn attaching_a_changed_entity_accepts_its_foreign_key() -> Result<()> {
    for database in databases().await? {
        seed(&database).await?;
        let db = database.context();
        let blogs = db.blogs.order_by(|b| b.blog_id).include(|b| b.posts).to_list_async().await?;
        let post = blogs[0].read().posts.get(0).unwrap();
        post.write().title = "changed".into();
        db.change_tracker().detect_changes()?;
        post.write().blog_id = 2;
        db.posts.attach(&post)?;
        assert_eq!(db.entry(&post)?.state(), EntityState::Unchanged);
        assert!(Tracked::ptr_eq(&post.read().blog.get().unwrap(), &blogs[1]));
        db.blogs.remove(&blogs[0])?;
        assert_eq!(db.entry(&post)?.state(), EntityState::Unchanged);
    }
    Ok(())
}

#[tokio::test]
async fn names_of_indexes_are_unique() -> Result<()> {
    #[derive(Debug, Entity, Default)]
    struct Role {
        role_id: i32,
    }
    #[derive(Debug, Entity, Default)]
    #[table("user")]
    struct User {
        user_id: i32,
        #[foreign_key(group_role_id)]
        role: Reference<Role>,
        group_role_id: Option<i32>,
    }
    #[derive(Debug, Entity, Default)]
    #[table("user_group")]
    struct Group {
        group_id: i32,
        role_id: Option<i32>,
        role: Reference<Role>,
    }
    #[derive(DbContext)]
    struct Users {
        context: DbContext,
        users: DbSet<User>,
        groups: DbSet<Group>,
        roles: DbSet<Role>,
    }
    let file = TempDatabase::new();
    let db = Users::new(file.options())?;
    assert!(db.database().ensure_created_async().await?);
    let script = db.database().generate_create_script()?;
    assert!(script.contains("\"IX_user_group_role_id\"") && script.contains("\"IX_user_group_role_id1\""), "{script}");
    let _ = (&db.users, &db.groups, &db.roles);
    Ok(())
}

/// Changing one key can end the tracking of an entity that another change is
/// about.
#[tokio::test]
async fn keys_that_can_not_follow() -> Result<()> {
    #[derive(Debug, Entity, Default)]
    struct First {
        #[key]
        #[database_generated(none)]
        id: i32,
    }
    #[derive(Debug, Entity, Default)]
    struct Second {
        #[key]
        id: i32,
        #[foreign_key(id)]
        first: Reference<First>,
    }
    #[derive(Debug, Entity, Default)]
    struct Third {
        #[key]
        id: i32,
        #[foreign_key(id)]
        second: Reference<Second>,
    }
    #[derive(DbContext)]
    struct Chain {
        context: DbContext,
        firsts: DbSet<First>,
        seconds: DbSet<Second>,
        thirds: DbSet<Third>,
    }
    let mut options = DbContextOptionsBuilder::new();
    options.use_in_memory_database("keys_that_can_not_follow");
    let db = Chain::new(options.options())?;
    db.firsts.attach_range([First { id: 1 }, First { id: 2 }])?;
    let first = db.firsts.find_async(2).await?.unwrap();
    let second = db.seconds.add(Second { id: 1, ..Default::default() })?.entity();
    let other = db.seconds.add(Second { id: 5, ..Default::default() })?.entity();
    let third = db.thirds.attach(Third { id: 1, ..Default::default() })?.entity();
    second.write().first.set(&first);
    third.write().second.set(&other);
    assert!(db.change_tracker().detect_changes().is_err());
    db.change_tracker().detect_changes().ok();
    assert_eq!(db.entry(&third)?.state(), EntityState::Detached);
    Ok(())
}

#[tokio::test]
async fn a_deleted_dependent_can_get_another_principal() -> Result<()> {
    for database in databases().await? {
        seed(&database).await?;
        let db = database.context();
        let blogs = db.blogs.order_by(|b| b.blog_id).include(|b| b.posts).then_include(|p| p.comments);
        let blogs = blogs.to_list_async().await?;
        let [moved, replaced] = [0, 1].map(|i| blogs[0].read().posts.get(i).unwrap());
        let comment = moved.read().comments.get(0).unwrap();
        db.blogs.remove(&blogs[0])?;
        assert_eq!(db.entry(&moved)?.state(), EntityState::Deleted);
        moved.write().blog_id = 2;
        db.change_tracker().detect_changes()?;
        assert_eq!(db.entry(&moved)?.state(), EntityState::Modified);
        assert_eq!(db.entry(&comment)?.state(), EntityState::Unchanged);
        assert!(is(&moved.read().blog, &blogs[1]));

        // A new post has the key of the other one, so that can't come back.
        let post_id = replaced.read().post_id;
        let new = db.posts.add(Post { post_id, blog_id: 2, title: "new".into(), ..Default::default() })?.entity();
        blogs[1].write().posts.add(&replaced);
        let error = db.change_tracker().detect_changes().unwrap_err();
        assert!(error.message().contains("another instance with the same key value"), "{error}");
        blogs[1].write().posts.remove(&replaced);
        db.save_changes_async().await?;
        assert_eq!(db.entry(&new)?.state(), EntityState::Unchanged);
        let titles: Vec<_> = database
            .context()
            .posts
            .order_by(|p| p.post_id)
            .to_list_async()
            .await?
            .iter()
            .map(|p| p.read().title.clone())
            .collect();
        assert_eq!(titles, ["a1", "new", "b1", "b2"]);
    }
    Ok(())
}

/// Two foreign keys that have a property in common.
#[tokio::test]
async fn foreign_keys_that_share_a_property() -> Result<()> {
    #[derive(Debug, Entity, Default)]
    struct Folder {
        #[key]
        tenant: i32,
        #[key]
        number: i32,
    }
    #[derive(Debug, Entity, Default)]
    struct Owner {
        #[key]
        tenant: i32,
        #[key]
        number: i32,
    }
    #[derive(Debug, Entity, Default)]
    struct Doc {
        doc_id: i32,
        tenant: i32,
        folder_number: i32,
        owner_number: Option<i32>,
        #[foreign_key(tenant, folder_number)]
        folder: Reference<Folder>,
        #[foreign_key(tenant, owner_number)]
        owner: Reference<Owner>,
    }
    #[derive(DbContext)]
    struct Docs {
        context: DbContext,
        folders: DbSet<Folder>,
        owners: DbSet<Owner>,
        docs: DbSet<Doc>,
    }
    let file = TempDatabase::new();
    let db = Docs::new(file.options())?;
    db.database().ensure_created_async().await?;
    for tenant in [1, 2] {
        db.folders.add(Folder { tenant, number: 1 })?;
        db.owners.add(Owner { tenant, number: 1 })?;
    }
    let doc = Doc { tenant: 1, folder_number: 1, owner_number: Some(1), ..Default::default() };
    let doc = db.docs.add(doc)?.entity();
    db.save_changes_async().await?;
    assert_eq!(doc.read().owner.get().unwrap().read().tenant, 1);
    let folder = db.folders.find_async((2, 1)).await?.unwrap();
    doc.write().folder.set(&folder);
    db.save_changes_async().await?;
    assert_eq!(doc.read().tenant, 2);
    assert_eq!(doc.read().owner.get().unwrap().read().tenant, 2);
    // The one of the owner that isn't shared becomes null.
    doc.write().owner.clear();
    db.save_changes_async().await?;
    assert_eq!((doc.read().tenant, doc.read().owner_number), (2, None));
    assert!(is(&doc.read().folder, &folder));
    Ok(())
}

#[tokio::test]
async fn null_instead_of_an_unsaved_principal() -> Result<()> {
    for database in databases().await? {
        seed(&database).await?;
        let db = database.context();
        let blog = db.blogs.find_async(1).await?.unwrap();
        let person = db.people.add(person("p"))?.entity();
        blog.write().owner.set(&person);
        db.change_tracker().detect_changes()?;
        db.entry(&blog)?.property(|b| b.owner_id).set_current_value(None)?;
        assert_eq!(db.entry(&blog)?.property(|b| b.owner_id).current_value()?, None);
        assert!(blog.read().owner.get().is_none());
        db.save_changes_async().await?;
        assert_eq!(database.context().blogs.find_async(1).await?.unwrap().read().owner_id, None);
    }
    Ok(())
}

#[tokio::test]
async fn zero_as_a_foreign_key_in_a_key() -> Result<()> {
    #[derive(Debug, Entity, Default)]
    struct Status {
        #[key]
        #[database_generated(none)]
        id: i32,
    }
    #[derive(Debug, Entity, Default)]
    struct Rule {
        #[key]
        status_id: i32,
        #[key]
        number: i32,
        note: String,
        status: Reference<Status>,
    }
    #[derive(DbContext)]
    struct Rules {
        context: DbContext,
        statuses: DbSet<Status>,
        rules: DbSet<Rule>,
    }
    let file = TempDatabase::new();
    let db = Rules::new(file.options())?;
    db.database().ensure_created_async().await?;
    db.statuses.add(Status { id: 0 })?;
    db.rules.add(Rule { number: 1, ..Default::default() })?;
    db.save_changes_async().await?;
    let db = Rules::new(file.options())?;
    let rule = db.rules.update(Rule { number: 1, note: "b".into(), ..Default::default() })?;
    assert_eq!(rule.state(), EntityState::Modified);
    // This one gets its key from the status.
    let status = Status { id: 5 };
    let rule = db.rules.update(Rule { number: 1, status: status.into(), ..Default::default() })?;
    assert_eq!(rule.state(), EntityState::Added);
    db.statuses.entry(&rule.entity().read().status.get().unwrap())?.set_state(EntityState::Added)?;
    db.save_changes_async().await?;
    assert_eq!(rule.entity().read().status_id, 5);
    Ok(())
}

#[tokio::test]
async fn reloading_discards_mistakes() -> Result<()> {
    for database in databases().await? {
        seed(&database).await?;
        let db = database.context();
        let post = db.posts.where_(|p| p.post_id.eq(1)).include(|p| p.blog).first_async().await?;
        let blog = post.read().blog.get().unwrap();
        let entry = db.entry(&post)?;
        post.write().post_id = 99;
        post.write().blog.clear();
        entry.reload_async().await?;
        assert_eq!((post.read().post_id, entry.state()), (1, EntityState::Unchanged));
        assert!(is(&post.read().blog, &blog));
        assert!(!db.change_tracker().has_changes()?);
    }
    Ok(())
}

#[tokio::test]
async fn an_item_is_replaced_by_one_with_the_same_key() -> Result<()> {
    for database in databases().await? {
        let db = database.context();
        let blog = db.blogs.add(blog("a"))?.entity();
        let tag = db.tags.add(Tag::default())?.entity();
        let tagged = |order| PostTag { tag: (&tag).into(), order, ..Default::default() };
        let mut new = post("1");
        new.post_tags.add(tagged(1));
        blog.write().posts.add(new);
        db.save_changes_async().await?;
        let post = blog.read().posts.get(0).unwrap();
        post.write().post_tags.clear();
        post.write().post_tags.add(tagged(2));
        db.save_changes_async().await?;
        assert_eq!(database.context().post_tags.single_async().await?.read().order, 2);
        blog.write().posts = [Post { post_id: 1, title: "2".into(), ..Default::default() }].into();
        db.save_changes_async().await?;
        let other = database.context();
        let post = other.posts.include(|p| p.blog).single_async().await?;
        assert_eq!((post.read().title.as_str(), post.read().blog_id), ("2", 1));
    }
    Ok(())
}

#[tokio::test]
async fn a_repeated_save_keeps_foreign_keys_of_stored_principals() -> Result<()> {
    for database in databases().await? {
        let db = database.context();
        let blog = db.blogs.add(Blog { posts: [post("1")].into(), ..Default::default() })?.entity();
        db.save_changes_async_accepting(false).await?;
        if database.is_in_memory() {
            continue; // It has the post already.
        }
        db.entry(&blog)?.set_state(EntityState::Unchanged)?;
        db.save_changes_async().await?;
        assert_eq!(blog.read().posts.get(0).unwrap().read().blog_id, 1);
    }
    Ok(())
}

#[tokio::test]
async fn undoing_puts_an_entity_back() -> Result<()> {
    for database in databases().await? {
        seed(&database).await?;
        let db = database.context();
        let desk =
            Desk { profile: Profile { person: person("a").into(), ..Default::default() }.into(), ..Default::default() };
        let desk = db.desks.add(desk)?.entity();
        db.save_changes_async().await?;
        let old = desk.read().profile.get().unwrap();
        let new = db.profiles.add(Profile { person: person("b").into(), ..Default::default() })?.entity();
        desk.write().profile.set(&new);
        db.change_tracker().detect_changes()?;
        assert_eq!(old.read().desk_id, None);
        db.entry(&old)?.set_state(EntityState::Unchanged)?;
        assert!(is(&desk.read().profile, &old));
        assert!(new.read().desk.get().is_none() && new.read().desk_id.is_none());
        db.save_changes_async().await?;

        let blog = db.blogs.where_(|b| b.blog_id.eq(1)).include(|b| b.posts).single_async().await?;
        let post = blog.read().posts.get(0).unwrap();
        db.posts.remove(&post)?;
        blog.write().posts.clear();
        blog.write().posts.add(&post);
        blog.write().posts.remove(&post);
        db.entry(&post)?.set_state(EntityState::Unchanged)?;
        assert!(is(&post.read().blog, &blog) && blog.read().posts.contains(&post));
    }
    Ok(())
}

#[tokio::test]
async fn only_one_collection_gets_an_entity() -> Result<()> {
    for database in databases().await? {
        seed(&database).await?;
        let db = database.context();
        let blogs = db.blogs.order_by(|b| b.blog_id).include(|b| b.posts).to_list_async().await?;
        let new = db.blogs.add(blog("new"))?.entity();
        let post = blogs[0].read().posts.get(0).unwrap();
        // The reference counts more than the collection.
        post.write().blog.set(&new);
        blogs[1].write().posts.add(&post);
        db.change_tracker().detect_changes()?;
        assert!(is(&post.read().blog, &new) && new.read().posts.contains(&post));
        assert!(!blogs[0].read().posts.contains(&post) && !blogs[1].read().posts.contains(&post));
        // So does a deletion.
        db.posts.remove(&post)?;
        blogs[1].write().posts.add(&post);
        db.save_changes_async().await?;
        assert!(!blogs[1].read().posts.contains(&post));
        assert!(!db.change_tracker().has_changes()?);
    }
    Ok(())
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // the mistake that this is about
async fn borrowed_entities_while_tracking_and_deleting() -> Result<()> {
    for database in databases().await? {
        seed(&database).await?;
        let db = database.context();
        let blog = db.blogs.find_async(1).await?.unwrap();
        // The guard lives until the end of the statement.
        let new = db.posts.add(Post { blog_id: blog.read().blog_id, ..post("a3") })?.entity();
        assert_eq!(db.save_changes_async().await?, 1);
        assert!(blog.read().posts.contains(&new));

        let error = {
            let _guard = new.read();
            db.blogs.remove(&blog).unwrap_err()
        };
        assert!(error.message().contains("is still borrowed"), "{error}");
        assert_eq!(db.save_changes_async().await?, 0);
        assert!(database.context().blogs.find_async(1).await?.is_some());
    }
    Ok(())
}

#[tokio::test]
async fn deleting_with_an_untracked_entity_between() -> Result<()> {
    #[derive(Debug, Entity, Default)]
    struct Top {
        id: i32,
        middles: Collection<Middle>,
    }
    #[derive(Debug, Entity, Default)]
    struct Middle {
        id: i32,
        top_id: i32,
        bottoms: Collection<Bottom>,
    }
    #[derive(Debug, Entity, Default)]
    struct Bottom {
        id: i32,
        middle_id: i32,
        after_id: Option<i32>,
        after: Reference<Bottom>,
    }
    #[derive(DbContext)]
    struct Levels {
        context: DbContext,
        tops: DbSet<Top>,
        middles: DbSet<Middle>,
        bottoms: DbSet<Bottom>,
    }
    let file = TempDatabase::new();
    let db = Levels::new(file.options())?;
    db.database().ensure_created_async().await?;
    let middle = db.middles.add(Middle { bottoms: [Bottom::default()].into(), ..Default::default() })?.entity();
    let first = middle.read().bottoms.get(0).unwrap();
    middle.write().bottoms.add(Bottom { after: (&first).into(), ..Default::default() });
    db.tops.add(Top { middles: [middle].into(), ..Default::default() })?;
    db.save_changes_async().await?;
    let db = Levels::new(file.options())?;
    db.bottoms.load_async().await?;
    for bottom in &db.bottoms.local()? {
        db.bottoms.remove(bottom)?;
    }
    db.tops.remove(&db.tops.single_async().await?)?;
    assert_eq!(db.save_changes_async().await?, 3);
    assert_eq!(db.middles.count_async().await?, 0);
    Ok(())
}

#[tokio::test]
async fn keys_of_principals_that_are_not_known_yet() -> Result<()> {
    for database in databases().await? {
        let db = database.context();
        let profiles = [(); 2].map(|()| db.profiles.add(Profile::default()).unwrap().entity());
        assert_eq!(profiles[0].read().person_id, 0);
        let error = db.save_changes_async().await.unwrap_err();
        assert!(error.message().starts_with("The value of 'Profile.person_id' is unknown when attempting"), "{error}");
        for (profile, name) in profiles.iter().zip(["a", "b"]) {
            let person = db.people.add(person(name))?.entity();
            assert!(person.read().profile.get().is_none());
            profile.write().person.set(&person);
        }
        assert_eq!(db.save_changes_async().await?, 4);
        for profile in &profiles {
            let person = profile.read().person.get().unwrap();
            assert_eq!(profile.read().person_id, person.read().person_id);
        }
    }
    Ok(())
}

#[tokio::test]
async fn an_entity_that_can_not_be_attached() -> Result<()> {
    for database in databases().await? {
        seed(&database).await?;
        let db = database.context();
        let person = db.people.add(person("a"))?.entity();
        db.save_changes_async().await?;
        let error = db.profiles.attach(Profile { person_id: 7, person: (&person).into(), ..Default::default() });
        assert!(error.unwrap_err().message().contains("is part of a key"));
        db.blogs.add(blog("c"))?;
        assert_eq!(db.save_changes_async().await?, 1);
        assert!(person.read().profile.get().is_none());
    }
    Ok(())
}

#[tokio::test]
async fn an_entry_that_is_kept_loads_again() -> Result<()> {
    for database in databases().await? {
        seed(&database).await?;
        let db = database.context();
        db.people.add(person("a"))?;
        db.save_changes_async().await?;
        let db = database.context();
        let blog = db.blogs.find_async(1).await?.unwrap();
        let entry = db.entry(&blog)?;
        entry.reference(|b| b.owner).load_async().await?;
        assert!(blog.read().owner.get().is_none());
        blog.write().owner_id = Some(1);
        entry.reference(|b| b.owner).load_async().await?;
        assert_eq!(blog.read().owner.get().unwrap().read().name, "a");
    }
    Ok(())
}

#[tokio::test]
async fn reloading_a_deleted_principal() -> Result<()> {
    for database in databases().await? {
        seed(&database).await?;
        let db = database.context();
        let blogs = db.blogs.order_by(|b| b.blog_id).to_list_async().await?;
        let new = db.posts.add(Post { blog: (&blogs[0]).into(), ..post("new") })?.entity();
        new.write().blog.set(&blogs[1]);
        {
            let other = database.context();
            let blog = other.blogs.where_(|b| b.blog_id.eq(1)).include(|b| b.posts).then_include(|p| p.comments);
            other.blogs.remove(&blog.single_async().await?)?;
            other.save_changes_async().await?;
        }
        let entry = db.entry(&blogs[0])?;
        entry.reload_async().await?;
        assert_eq!(entry.state(), EntityState::Detached);
        assert_eq!(db.save_changes_async().await?, 1);
        assert_eq!(new.read().blog_id, 2);
    }
    Ok(())
}

#[tokio::test]
async fn undoing_a_new_principal_can_be_saved() -> Result<()> {
    for database in databases().await? {
        seed(&database).await?;
        let db = database.context();
        let post = db.posts.find_async(1).await?.unwrap();
        let new = db.blogs.add(blog("new"))?.entity();
        post.write().blog.set(&new);
        db.posts.remove(&post)?;
        let entry = db.entry(&post)?;
        entry.set_state(EntityState::Unchanged)?;
        assert!(!entry.property(|p| p.blog_id).is_temporary());
        post.write().title = "changed".into();
        db.save_changes_async().await?;
        let stored = database.context().posts.find_async(1).await?.unwrap();
        assert_eq!(stored.read().title, "changed");
        assert_eq!(stored.read().blog_id, post.read().blog_id);
        // The new blog has its key at once in memory, so that value stays.
        let is_moved = database.is_in_memory();
        assert_eq!(post.read().blog_id == 1, !is_moved);
        assert_eq!(post.read().blog.get().is_some(), is_moved);
        assert_eq!(new.read().posts.len(), usize::from(is_moved));
    }
    Ok(())
}

#[tokio::test]
async fn held_entities_keep_their_references() -> Result<()> {
    for database in databases().await? {
        seed(&database).await?;
        let db = database.context();
        let posts = db.posts.include(|p| p.blog).order_by(|p| p.title).to_list_async().await?;
        drop(db);
        let blog = posts[0].read().blog.get().unwrap();
        let mut names = Vec::new();
        for post in posts {
            names.push(post.read().blog.get().unwrap().read().url.clone());
        }
        assert_eq!(names, ["a", "a", "b", "b"]);
        // Nothing else holds the blog now.
        assert_eq!(blog.try_into_inner().unwrap().url, "a");
    }
    Ok(())
}

#[tokio::test]
async fn an_untracked_entity_that_can_not_be_removed() -> Result<()> {
    for database in databases().await? {
        let db = database.context();
        let link = Tracked::new(PostTag { order: 1, ..Default::default() });
        if db.post_tags.remove(&link).is_err() {
            assert_eq!(db.entry(&link)?.state(), EntityState::Detached);
        }
        assert_eq!(db.save_changes_async().await?, 0);
    }
    Ok(())
}

#[tokio::test]
async fn reloading_an_untracked_entity() -> Result<()> {
    for database in databases().await? {
        seed(&database).await?;
        let db = database.context();
        let other = db.blogs.find_async(2).await?.unwrap();
        let post = Tracked::new(Post { post_id: 1, blog: (&other).into(), ..Default::default() });
        db.entry(&post)?.reload_async().await?;
        assert_eq!((post.read().title.as_str(), post.read().blog_id), ("a1", 1));
        assert!(post.read().blog.get().is_none());
        assert!(!db.change_tracker().has_changes()?);
        assert_eq!(post.read().blog_id, 1);
    }
    Ok(())
}

#[tokio::test]
async fn included_references_of_a_changed_foreign_key() -> Result<()> {
    for database in databases().await? {
        seed(&database).await?;
        let db = database.context();
        let post = db.posts.find_async(1).await?.unwrap();
        post.write().blog_id = 2;
        db.change_tracker().detect_changes()?;
        db.posts.where_(|p| p.post_id.eq(1)).include(|p| p.blog).load_async().await?;
        let entry = db.entry(&post)?;
        // The query has read the blog of the row, and not this one.
        assert!(post.read().blog.get().is_none());
        assert!(!entry.reference(|p| p.blog).is_loaded());
        entry.reference(|p| p.blog).load_async().await?;
        assert_eq!(post.read().blog.get().unwrap().read().url, "b");
    }
    Ok(())
}

/// PostgreSQL shortens names without saying so, and then they aren't unique.
#[tokio::test]
async fn long_names_of_constraints() -> Result<()> {
    #[derive(Debug, Entity, Default)]
    struct Target {
        id: i32,
    }
    #[derive(Debug, Entity, Default)]
    #[table("a_table_with_a_name_that_is_really_long")]
    struct Source {
        id: i32,
        the_first_of_two_long_columns_id: Option<i32>,
        #[foreign_key(the_first_of_two_long_columns_id)]
        first: Reference<Target>,
        the_first_of_two_long_columns_too_id: Option<i32>,
        #[foreign_key(the_first_of_two_long_columns_too_id)]
        second: Reference<Target>,
    }
    #[derive(DbContext)]
    struct Long {
        context: DbContext,
        sources: DbSet<Source>,
        targets: DbSet<Target>,
    }
    let Some(connection_string) = postgresql() else { return Ok(()) };
    let db = Long::new(DbContextOptionsBuilder::new().use_npgsql(connection_string).options())?;
    let created = db.database().ensure_created_async().await;
    let script = db.database().generate_create_script()?;
    let target = db.targets.add(Target::default())?.entity();
    db.sources.add(Source { first: (&target).into(), second: (&target).into(), ..Default::default() })?;
    let saved = db.save_changes_async().await;
    db.database().ensure_deleted_async().await?;
    assert!(created?);
    assert_eq!(saved?, 2);
    assert!(script.contains("\"IX_a_table_with_a_name_that_is_really_long_the_first_of_two_lo~\""), "{script}");
    assert!(script.contains("\"IX_a_table_with_a_name_that_is_really_long_the_first_of_two_l~1\""), "{script}");
    Ok(())
}
