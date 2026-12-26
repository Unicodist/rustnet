//! `DbContext` over the in-memory provider.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use rustnet_entity_framework_core::*;
use rustnet_entity_framework_core_in_memory::*;
use rustnet_system::{DateTimeOffset, Decimal, ExceptionKind, Guid, Result, decimal};

#[derive(Debug, Entity, Default, Clone, PartialEq)]
struct Blog {
    blog_id: i32,
    url: String,
    rating: Option<i32>,
    #[required]
    owner: Option<String>,
}

#[derive(Debug, Entity, Default)]
struct OrderLine {
    order_id: i64,
    line: u8,
    #[concurrency_check]
    quantity: i32,
    note: String,
}

#[derive(Debug, Entity, Default)]
struct Visit {
    id: Guid,
    at: DateTimeOffset,
}

#[derive(Debug, Entity, Default)]
struct Order {
    id: i32,
    customer: String,
    #[database_generated(identity)]
    number: i64,
    #[database_generated(identity)]
    code: Guid,
    #[database_generated(computed)]
    total: i32,
    #[timestamp]
    version: Vec<u8>,
}

#[derive(DbContext)]
struct TestContext {
    context: DbContext,
    orders: DbSet<Order>,
    blogs: DbSet<Blog>,
    lines: DbSet<OrderLine>,
    visits: DbSet<Visit>,
}

impl TestContext {
    fn on_model_creating(model: &mut ModelBuilder) -> Result<()> {
        model.entity::<OrderLine>().has_key(|l| (l.order_id, l.line));
        Ok(())
    }
}

/// A database of its own for a test.
struct Fixture(DbContextOptions<TestContext>);

impl Fixture {
    fn new() -> Self {
        Self::with(|options| options)
    }

    fn with(configure: impl FnOnce(&mut DbContextOptionsBuilder) -> &mut DbContextOptionsBuilder) -> Self {
        let mut options = DbContextOptionsBuilder::new();
        options.use_in_memory_database_with("test", |o| o.database_root(&InMemoryDatabaseRoot::new()));
        Self(configure(&mut options).options())
    }

    fn context(&self) -> TestContext {
        TestContext::new(self.0.clone()).unwrap()
    }

    async fn with_blogs(urls: &[&str]) -> Result<Self> {
        let fixture = Self::new();
        let db = fixture.context();
        db.blogs.add_range(urls.iter().map(|url| blog(url)))?;
        assert_eq!(db.save_changes_async().await?, urls.len());
        Ok(fixture)
    }

    async fn urls(&self) -> Vec<String> {
        self.context().blogs.to_list_async().await.unwrap().iter().map(|b| b.read().url.clone()).collect()
    }
}

fn blog(url: &str) -> Blog {
    Blog { url: url.into(), owner: Some("me".into()), ..Default::default() }
}

#[tokio::test]
async fn add_save_and_read_back() -> Result<()> {
    let fixture = Fixture::with_blogs(&["a", "b"]).await?;
    let db = fixture.context();
    let blogs = db.blogs.to_list_async().await?;
    assert_eq!(blogs[0].read().clone(), Blog { blog_id: 1, ..blog("a") });
    assert_eq!(blogs[1].read().blog_id, 2);
    // Reading again returns the same instances.
    let again = db.blogs.find_async(2).await?.unwrap();
    assert!(Tracked::ptr_eq(&blogs[1], &again));
    assert!(db.blogs.find_async(3).await?.is_none());
    assert_eq!(db.save_changes_async().await?, 0);
    Ok(())
}

#[tokio::test]
async fn only_changed_properties_are_written() -> Result<()> {
    let fixture = Fixture::with_blogs(&["a"]).await?;
    let (first, second) = (fixture.context(), fixture.context());
    let mine = first.blogs.find_async(1).await?.unwrap();
    let theirs = second.blogs.find_async(1).await?.unwrap();
    mine.write().url = "mine".into();
    theirs.write().rating = Some(5);
    assert_eq!(first.save_changes_async().await?, 1);
    assert_eq!(second.save_changes_async().await?, 1);
    let stored = fixture.context().blogs.find_async(1).await?.unwrap();
    assert_eq!((stored.read().url.as_str(), stored.read().rating), ("mine", Some(5)));
    Ok(())
}

#[tokio::test]
async fn update_writes_everything() -> Result<()> {
    let fixture = Fixture::with_blogs(&["a"]).await?;
    let db = fixture.context();
    let entry = db.blogs.update(Blog { blog_id: 1, rating: Some(1), ..blog("a2") })?;
    assert_eq!(entry.state(), EntityState::Modified);
    assert!(entry.property(|b| b.rating).is_modified()?);
    db.save_changes_async().await?;
    assert_eq!(entry.state(), EntityState::Unchanged);
    assert_eq!(fixture.urls().await, ["a2"]);
    // Without a key, there is nothing to update yet.
    let entry = db.blogs.update(blog("new"))?;
    assert_eq!(entry.state(), EntityState::Added);
    db.save_changes_async().await?;
    assert_eq!(fixture.urls().await, ["a2", "new"]);
    Ok(())
}

#[tokio::test]
async fn attach_and_mark_one_property() -> Result<()> {
    let fixture = Fixture::with_blogs(&["a"]).await?;
    let db = fixture.context();
    let entry = db.blogs.attach(Blog { blog_id: 1, rating: Some(4), ..Default::default() })?;
    assert_eq!(entry.state(), EntityState::Unchanged);
    entry.property(|b| b.rating).set_is_modified(true)?;
    assert_eq!(entry.state(), EntityState::Modified);
    db.save_changes_async().await?;
    let stored = fixture.context().blogs.find_async(1).await?.unwrap();
    assert_eq!(stored.read().clone(), Blog { blog_id: 1, rating: Some(4), ..blog("a") });
    Ok(())
}

#[tokio::test]
async fn remove() -> Result<()> {
    let fixture = Fixture::with_blogs(&["a", "b", "c"]).await?;
    let db = fixture.context();
    let first = db.blogs.find_async(1).await?.unwrap();
    assert_eq!(db.blogs.remove(&first)?.state(), EntityState::Deleted);
    // Without reading it first.
    db.blogs.remove(Blog { blog_id: 3, ..Default::default() })?;
    // An entity that was never saved is just forgotten.
    let new = db.blogs.add(blog("d"))?;
    assert_eq!(db.blogs.remove(new.entity())?.state(), EntityState::Detached);
    assert_eq!(db.blogs.local()?.count(), 0);
    assert_eq!(db.save_changes_async().await?, 2);
    assert_eq!(db.entry(&first)?.state(), EntityState::Detached);
    assert_eq!(fixture.urls().await, ["b"]);
    // It can be added again.
    db.blogs.add(first)?;
    db.save_changes_async().await?;
    assert_eq!(fixture.urls().await, ["b", "a"]);
    Ok(())
}

#[tokio::test]
async fn composite_keys() -> Result<()> {
    let fixture = Fixture::new();
    let db = fixture.context();
    db.lines.add(OrderLine { order_id: 1, line: 0, quantity: 2, ..Default::default() })?;
    db.lines.add(OrderLine { order_id: 1, line: 1, quantity: 3, ..Default::default() })?;
    db.save_changes_async().await?;
    let db = fixture.context();
    // The integers convert to the types of the key.
    let line = db.lines.find_async((1, 1)).await?.unwrap();
    assert_eq!(line.read().quantity, 3);
    assert!(Tracked::ptr_eq(&line, &db.find_async::<OrderLine>((1i64, 1u8)).await?.unwrap()));
    assert!(db.lines.find_async((1, 999)).await?.is_none());
    assert!(db.lines.find_async((Some(1), None::<i32>)).await?.is_none());
    let error = db.lines.find_async(1).await.unwrap_err();
    assert!(error.message().contains("a 2-part composite key, but 1 values"), "{error}");
    let error = db.blogs.find_async((1, 2)).await.unwrap_err();
    assert!(error.message().contains("a single key property, but 2 values"), "{error}");
    let error = db.blogs.find_async("1").await.unwrap_err();
    assert!(error.is(&ExceptionKind::ArgumentException));
    assert!(error.message().contains("position 0 of the call to 'DbSet<Blog>.find_async' was of type 'String'"));
    Ok(())
}

#[tokio::test]
async fn keys() -> Result<()> {
    let fixture = Fixture::new();
    let db = fixture.context();
    let first = db.blogs.add(blog("a"))?;
    // The in-memory database hands out keys at once.
    assert_eq!(first.entity().read().blog_id, 1);
    db.blogs.add(Blog { blog_id: 10, ..blog("b") })?;
    db.save_changes_async().await?;
    assert_eq!(db.blogs.add(blog("c"))?.entity().read().blog_id, 11);

    first.entity().write().blog_id = 5;
    let error = db.save_changes_async().await.unwrap_err();
    assert!(error.message().starts_with("The property 'Blog.blog_id' is part of a key and so cannot be modified"));
    first.entity().write().blog_id = 1;
    assert!(first.property(|b| b.blog_id).set_is_modified(true).is_err());
    assert!(first.property(|b| b.blog_id).set_original_value(3).is_err());
    assert!(first.property(|b| b.blog_id).set_current_value(3).is_err());
    let mut values = first.current_values()?;
    values.set(|b| b.blog_id, 3).set(|b| b.url, "z".into());
    assert!(first.set_current_values(&values).is_err() && first.set_original_values(&values).is_err());
    assert_eq!(first.entity().read().clone(), Blog { blog_id: 1, ..blog("a") });

    let visit = db.visits.add(Visit::default())?.entity();
    assert_ne!(visit.read().id, Guid::default());
    db.save_changes_async().await?;
    let id = visit.read().id;
    assert!(fixture.context().visits.find_async(id).await?.is_some());
    Ok(())
}

#[tokio::test]
async fn two_instances_with_one_key() -> Result<()> {
    let fixture = Fixture::with_blogs(&["a"]).await?;
    let db = fixture.context();
    let tracked = db.blogs.find_async(1).await?.unwrap();
    for error in [
        db.blogs.attach(Blog { blog_id: 1, ..blog("x") }).unwrap_err(),
        db.blogs.update(Blog { blog_id: 1, ..blog("x") }).unwrap_err(),
        db.blogs.add(Blog { blog_id: 1, ..blog("x") }).unwrap_err(),
        db.blogs.remove(Blog { blog_id: 1, ..blog("x") }).unwrap_err(),
    ] {
        assert!(error.message().contains("already being tracked"), "{error}");
    }
    assert_eq!(db.change_tracker().entries()?.count(), 1);
    assert_eq!(db.entry(&tracked)?.state(), EntityState::Unchanged);

    let fixture = Fixture::with(|o| o.enable_sensitive_data_logging());
    let db = fixture.context();
    db.blogs.attach(Blog { blog_id: 1, ..blog("a") })?;
    let error = db.blogs.attach(Blog { blog_id: 1, ..blog("b") }).unwrap_err();
    assert!(error.message().contains("with the key value '{blog_id: 1}'"), "{error}");
    Ok(())
}

#[tokio::test]
async fn an_added_entity_replaces_a_deleted_one() -> Result<()> {
    let fixture = Fixture::with_blogs(&["a", "b"]).await?;
    let db = fixture.context();
    let old = db.blogs.find_async(1).await?.unwrap();
    db.blogs.remove(&old)?;
    let new = db.blogs.add(Blog { blog_id: 1, ..blog("new") })?;
    // .NET shows only the new one.
    assert_eq!(db.change_tracker().entries()?.count(), 1);
    assert!(Tracked::ptr_eq(&db.blogs.find_async(1).await?.unwrap(), &new.entity()));
    // The old one can't come back while the new one is there.
    assert!(db.entry(&old)?.set_state(EntityState::Unchanged).is_err());
    assert!(db.blogs.add(Blog { blog_id: 1, ..blog("third") }).is_err());

    assert_eq!(db.save_changes_async().await?, 1);
    assert_eq!(db.entry(&old)?.state(), EntityState::Detached);
    assert_eq!(new.state(), EntityState::Unchanged);
    let mut urls = fixture.urls().await;
    urls.sort();
    assert_eq!(urls, ["b", "new"]);

    // Taking the new one back leaves the deletion.
    db.blogs.remove(new.entity())?;
    let third = db.blogs.add(Blog { blog_id: 1, ..blog("third") })?;
    db.blogs.remove(third.entity())?;
    assert_eq!(new.state(), EntityState::Deleted);
    assert!(Tracked::ptr_eq(&db.blogs.find_async(1).await?.unwrap(), &new.entity()));
    db.save_changes_async().await?;
    assert_eq!(fixture.urls().await, ["b"]);
    Ok(())
}

#[tokio::test]
async fn an_attached_entity_replaces_a_deleted_one() -> Result<()> {
    let fixture = Fixture::with_blogs(&["a"]).await?;
    let db = fixture.context();
    let old = db.blogs.find_async(1).await?.unwrap();
    db.blogs.remove(&old)?;
    let new = db.blogs.update(Blog { blog_id: 1, ..blog("new") })?;
    assert_eq!(db.entry(&old)?.state(), EntityState::Detached);
    assert_eq!(db.save_changes_async().await?, 1);
    assert_eq!(new.state(), EntityState::Unchanged);
    assert_eq!(fixture.urls().await, ["new"]);
    Ok(())
}

#[tokio::test]
async fn concurrency_conflicts() -> Result<()> {
    let fixture = Fixture::new();
    let db = fixture.context();
    db.lines.add(OrderLine { order_id: 1, line: 1, quantity: 5, ..Default::default() })?;
    db.save_changes_async().await?;

    let (mine, theirs) = (fixture.context(), fixture.context());
    let my_line = mine.lines.find_async((1, 1)).await?.unwrap();
    let their_line = theirs.lines.find_async((1, 1)).await?.unwrap();
    their_line.write().quantity = 6;
    theirs.save_changes_async().await?;

    my_line.write().note = "mine".into();
    let error = mine.save_changes_async().await.unwrap_err();
    assert!(error.is(&ExceptionKind::DbUpdateConcurrencyException));
    assert!(error.is(&ExceptionKind::DbUpdateException));
    assert!(error.message().contains("concurrency token properties {'quantity'}"), "{error}");

    let entries = mine.failed_entries(&error);
    assert_eq!(entries.len(), 1);
    assert!(entries[0].downcast::<Blog>().is_none());
    let entry = entries[0].downcast::<OrderLine>().unwrap();
    assert!(Tracked::ptr_eq(&entry.entity(), &my_line));
    let stored = entry.get_database_values_async().await?.unwrap();
    assert_eq!(stored.get(|l| l.quantity)?, 6);
    entry.set_original_values(&stored)?;
    // This side wins, for all columns.
    assert_eq!(mine.save_changes_async().await?, 1);
    let stored = fixture.context().lines.find_async((1, 1)).await?.unwrap();
    assert_eq!((stored.read().quantity, stored.read().note.as_str()), (5, "mine"));

    // Deleting checks the token too.
    theirs.lines.remove(&their_line)?;
    assert!(theirs.save_changes_async().await.unwrap_err().is(&ExceptionKind::DbUpdateConcurrencyException));
    theirs.entry(&their_line)?.reload_async().await?;
    assert_eq!(their_line.read().quantity, 5);
    theirs.lines.remove(&their_line)?;
    theirs.save_changes_async().await?;

    // The row is gone.
    my_line.write().quantity = 9;
    let error = mine.save_changes_async().await.unwrap_err();
    assert_eq!(error.message(), "Attempted to update or delete an entity that does not exist in the store.");
    let entry = mine.entry(&my_line)?;
    assert!(entry.get_database_values_async().await?.is_none());
    entry.reload_async().await?;
    assert_eq!(entry.state(), EntityState::Detached);
    assert_eq!(mine.save_changes_async().await?, 0);
    assert!(mine.failed_entries(&error).is_empty());
    Ok(())
}

#[tokio::test]
async fn saving_is_atomic() -> Result<()> {
    let fixture = Fixture::with_blogs(&["a", "b"]).await?;
    let db = fixture.context();
    let blogs = db.blogs.to_list_async().await?;
    db.blogs.remove(&blogs[0])?;
    blogs[1].write().url = "changed".into();
    db.blogs.add(blog("c"))?;
    let bad = db.blogs.add(Blog { owner: None, ..blog("d") })?;
    let error = db.save_changes_async().await.unwrap_err();
    assert!(error.is(&ExceptionKind::DbUpdateException) && !error.is(&ExceptionKind::DbUpdateConcurrencyException));
    assert!(error.message().contains("Required properties '{'owner'}' are missing for the instance"), "{error}");
    assert_eq!(fixture.urls().await, ["a", "b"]);
    assert_eq!(db.failed_entries(&error)[0].state(), EntityState::Added);

    bad.entity().write().owner = Some("you".into());
    assert_eq!(db.save_changes_async().await?, 4);
    assert_eq!(fixture.urls().await, ["changed", "c", "d"]);
    Ok(())
}

#[tokio::test]
async fn duplicate_keys_and_null_checks() -> Result<()> {
    let fixture = Fixture::with_blogs(&["a"]).await?;
    let db = fixture.context();
    db.blogs.add(Blog { blog_id: 1, ..blog("again") })?;
    let error = db.save_changes_async().await.unwrap_err();
    assert!(error.is(&ExceptionKind::DbUpdateException));
    assert!(
        error.inner_exception().unwrap().message().starts_with("An item with the same key has already been added.")
    );

    let mut options = DbContextOptionsBuilder::new();
    options
        .use_in_memory_database_with("x", |o| o.database_root(&InMemoryDatabaseRoot::new()).enable_null_checks(false));
    let db = TestContext::new(options.options())?;
    db.blogs.add(Blog { owner: None, ..blog("a") })?;
    assert_eq!(db.save_changes_async().await?, 1);
    Ok(())
}

#[tokio::test]
async fn states() -> Result<()> {
    let fixture = Fixture::with_blogs(&["a"]).await?;
    let db = fixture.context();
    let blog = db.blogs.find_async(1).await?.unwrap();
    let entry = db.entry(&blog)?;

    // Going back to unchanged undoes the changes.
    blog.write().url = "b".into();
    assert!(db.change_tracker().has_changes()?);
    assert_eq!(entry.state(), EntityState::Modified);
    assert_eq!(entry.property(|b| b.url).original_value()?, "a");
    assert_eq!(entry.current_values()?.get(|b| b.url)?, "b");
    entry.set_state(EntityState::Unchanged)?;
    assert_eq!(blog.read().url, "a");

    // So does clearing the flag of the only changed property.
    entry.property(|b| b.url).set_current_value("c".into())?;
    assert_eq!(entry.state(), EntityState::Modified);
    entry.property(|b| b.url).set_is_modified(false)?;
    assert_eq!((entry.state(), blog.read().url.clone()), (EntityState::Unchanged, "a".to_owned()));

    // Setting Modified marks all properties but the key.
    entry.set_state(EntityState::Modified)?;
    assert!(entry.property(|b| b.rating).is_modified()?);
    assert!(!entry.property(|b| b.blog_id).is_modified()?);

    entry.set_state(EntityState::Detached)?;
    assert_eq!(entry.state(), EntityState::Detached);
    blog.write().url = "d".into();
    assert_eq!(db.save_changes_async().await?, 0);
    assert_eq!(entry.original_values()?.get(|b| b.url)?, "d");
    entry.set_state(EntityState::Modified)?;
    assert_eq!(db.save_changes_async().await?, 1);
    assert_eq!(fixture.urls().await, ["d"]);

    let mut values = entry.current_values()?;
    values.set(|b| b.url, "e".into()).set(|b| b.rating, Some(3));
    assert_eq!(values.get_value("rating")?, &DbValue::Int32(3));
    assert!(values.get_value("nope").is_err());
    assert_eq!(values.to_object()?.url, "e");
    entry.set_current_values(&values)?;
    assert_eq!(entry.state(), EntityState::Modified);

    db.change_tracker().clear();
    assert_eq!(db.change_tracker().entries()?.count(), 0);
    assert_eq!(entry.state(), EntityState::Detached);
    Ok(())
}

#[tokio::test]
async fn detection_can_be_turned_off() -> Result<()> {
    let fixture = Fixture::with_blogs(&["a"]).await?;
    let db = fixture.context();
    let blog = db.blogs.find_async(1).await?.unwrap();
    db.change_tracker().set_auto_detect_changes_enabled(false);
    blog.write().url = "b".into();
    assert_eq!(db.save_changes_async().await?, 0);
    db.change_tracker().detect_changes()?;
    assert_eq!(db.save_changes_async().await?, 1);
    Ok(())
}

#[tokio::test]
async fn an_offset_is_a_change() -> Result<()> {
    let fixture = Fixture::new();
    let db = fixture.context();
    let visit =
        db.visits.add(Visit { at: DateTimeOffset::parse("2026-01-01T12:00:00Z")?, ..Default::default() })?.entity();
    db.save_changes_async().await?;
    visit.write().at = DateTimeOffset::parse("2026-01-01T13:00:00+01:00")?;
    assert_eq!(db.save_changes_async().await?, 1);
    Ok(())
}

#[tokio::test]
async fn entries_and_local() -> Result<()> {
    let fixture = Fixture::with_blogs(&["a", "b"]).await?;
    let db = fixture.context();
    let blogs = db.blogs.to_list_async().await?;
    db.visits.add(Visit::default())?;
    db.blogs.remove(&blogs[0])?;
    let states: Vec<_> = db.change_tracker().entries()?.iter().map(|e| format!("{e:?}")).collect();
    assert_eq!(states, ["Blog Deleted", "Blog Unchanged", "Visit Added"]);
    assert_eq!(db.change_tracker().entries_of::<Visit>()?.count(), 1);
    let local = db.blogs.local()?;
    assert!(local.count() == 1 && Tracked::ptr_eq(&local[0], &blogs[1]));
    let entry = db.change_tracker().entries()?[1].clone();
    assert!(entry.entity::<Blog>().is_some() && entry.entity::<Visit>().is_none());
    assert_eq!(entry.current_values()?[1], DbValue::String("b".into()));
    entry.set_state(EntityState::Deleted)?;
    assert_eq!(entry.state(), EntityState::Deleted);
    Ok(())
}

#[tokio::test]
async fn database() -> Result<()> {
    let fixture = Fixture::new();
    let db = fixture.context();
    assert_eq!(db.database().provider_name(), "rustnet-entity-framework-core-in-memory");
    assert!(db.database().can_connect_async().await?);
    assert!(db.database().ensure_created_async().await?);
    assert!(!db.database().ensure_created_async().await?);
    db.blogs.add(blog("a"))?;
    db.save_changes_async().await?;
    assert!(db.database().ensure_deleted_async().await?);
    assert!(!db.database().ensure_deleted_async().await?);
    assert!(fixture.urls().await.is_empty());
    Ok(())
}

#[tokio::test]
async fn databases_are_shared_by_name() -> Result<()> {
    let options = |name: &str| DbContextOptionsBuilder::new().use_in_memory_database(name).options();
    let db = TestContext::new(options("shared by name"))?;
    db.blogs.add(blog("a"))?;
    db.save_changes_async().await?;
    assert_eq!(TestContext::new(options("shared by name"))?.blogs.to_list_async().await?.count(), 1);
    assert_eq!(TestContext::new(options("another name"))?.blogs.to_list_async().await?.count(), 0);
    Ok(())
}

#[test]
fn the_model_is_created_once() -> Result<()> {
    static CREATED: AtomicUsize = AtomicUsize::new(0);

    #[derive(DbContext)]
    struct CountingContext {
        context: DbContext,
        #[allow(dead_code)]
        posts: DbSet<Blog>,
    }

    impl CountingContext {
        fn on_model_creating(_: &mut ModelBuilder) -> Result<()> {
            CREATED.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    let options = DbContextOptionsBuilder::new().use_in_memory_database("model").options();
    let (first, second) = (CountingContext::new(options.clone())?, CountingContext::new(options)?);
    assert!(Arc::ptr_eq(first.model(), second.model()));
    assert_eq!(CREATED.load(Ordering::SeqCst), 1);
    // The table is named after the set.
    assert_eq!(first.model().find_entity_type::<Blog>().unwrap().table_name(), "posts");
    Ok(())
}

#[test]
fn a_context_needs_a_provider() {
    let error = TestContext::new(DbContextOptions::default()).err().unwrap();
    assert!(error.message().starts_with("No database provider has been configured for this DbContext."), "{error}");
}

#[test]
fn sets_of_other_types() {
    #[derive(Entity)]
    struct Stranger {
        id: i32,
    }
    let db = Fixture::new().context();
    let error = db.set::<Stranger>().unwrap_err();
    assert_eq!(
        error.message(),
        "Cannot create a DbSet for 'Stranger' because this type is not included in the model for the context."
    );
    assert!(db.add(Stranger { id: 1 }).is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn contexts_can_save_at_the_same_time() -> Result<()> {
    let fixture = Arc::new(Fixture::new());
    let tasks: Vec<_> = (0..8)
        .map(|task| {
            let fixture = fixture.clone();
            tokio::spawn(async move {
                for i in 0..50 {
                    let db = fixture.context();
                    db.blogs.add(blog(&format!("{task}/{i}")))?;
                    db.save_changes_async().await?;
                }
                Ok::<_, rustnet_system::Exception>(())
            })
        })
        .collect();
    for task in tasks {
        task.await.unwrap()?;
    }
    let mut ids: Vec<_> = fixture.context().blogs.to_list_async().await?.iter().map(|b| b.read().blog_id).collect();
    ids.sort();
    assert_eq!(ids, (1..=400).collect::<Vec<_>>());
    Ok(())
}

#[tokio::test]
async fn store_generated_values() -> Result<()> {
    let fixture = Fixture::new();
    let db = fixture.context();
    let first = db.orders.add(Order { customer: "Ann".into(), total: 9, ..Default::default() })?.entity();
    let second = db.orders.add(Order::default())?.entity();
    let third = db.orders.add(Order { number: 10, ..Default::default() })?.entity();
    db.save_changes_async().await?;
    assert_eq!([first.read().number, second.read().number, third.read().number], [1, 2, 10]);
    assert_ne!(first.read().code, second.read().code);
    assert_eq!((first.read().total, first.read().version.len()), (9, 8));
    let fourth = db.orders.add(Order::default())?.entity();
    db.save_changes_async().await?;
    assert_eq!(fourth.read().number, 11);

    // A row version notices that someone else has changed the row.
    let other = fixture.context();
    let theirs = other.orders.find_async(1).await?.unwrap();
    assert_eq!(theirs.read().version, first.read().version);
    theirs.write().customer = "Bob".into();
    other.save_changes_async().await?;
    assert_ne!(theirs.read().version, first.read().version);
    theirs.write().customer = "Cat".into();
    assert_eq!(other.save_changes_async().await?, 1);
    first.write().customer = "mine".into();
    assert!(db.save_changes_async().await.unwrap_err().is(&ExceptionKind::DbUpdateConcurrencyException));

    // What isn't written doesn't become the original value.
    let entry = other.entry(&theirs)?;
    let version = entry.original_values()?.get(|o| o.version)?;
    theirs.write().version = vec![1];
    theirs.write().total = 1;
    theirs.write().customer = "Dan".into();
    other.save_changes_async().await?;
    assert_eq!(entry.original_values()?.get(|o| o.total)?, 9);
    assert_ne!(entry.original_values()?.get(|o| o.version)?, version);
    theirs.write().customer = "Eve".into();
    assert_eq!(other.save_changes_async().await?, 1);
    Ok(())
}

#[tokio::test]
async fn deleting_what_is_not_stored() -> Result<()> {
    let fixture = Fixture::with_blogs(&["a"]).await?;
    let db = fixture.context();
    let unsaved = db.visits.remove(Visit::default()).unwrap_err();
    assert!(unsaved.message().contains("'Visit' cannot be deleted because its key property 'id' has no value"));
    assert!(db.blogs.remove(blog("x")).is_err());
    assert_eq!(db.change_tracker().entries()?.count(), 0);

    // A second instance of a tracked row can't be deleted either.
    let tracked = db.blogs.find_async(1).await?.unwrap();
    let second = Tracked::new(Blog { blog_id: 1, ..blog("a") });
    let error = db.entry(&second)?.set_state(EntityState::Deleted).unwrap_err();
    assert!(error.message().contains("already being tracked"), "{error}");
    db.blogs.remove(&tracked)?;
    assert_eq!(db.save_changes_async().await?, 1);
    assert!(fixture.urls().await.is_empty());
    Ok(())
}

#[tokio::test]
async fn transactions_are_an_error() -> Result<()> {
    let db = TestContext::new(Fixture::new().0)?;
    let error = db.database().begin_transaction_async().await.unwrap_err();
    assert_eq!(error.kind(), &ExceptionKind::InvalidOperationException);
    assert!(error.message().starts_with("Transactions are not supported by the in-memory store."));
    assert!(db.database().current_transaction().is_none());

    // There is no transaction to end either, and the context still works.
    assert!(db.database().commit_transaction_async().await.is_err());
    assert!(db.database().rollback_transaction_async().await.is_err());
    db.blogs.add(Blog { url: "a".into(), owner: Some("b".into()), ..Default::default() })?;
    assert_eq!(db.save_changes_async().await?, 1);
    Ok(())
}

// That queries return the same as SQLite is tested in the SQLite crate.
#[tokio::test]
async fn queries_report_errors_of_calculations() -> Result<()> {
    let fixture = Fixture::with_blogs(&["a", "b"]).await?;
    let db = fixture.context();
    let error = db.blogs.where_(|b| (b.blog_id / 0).eq(1)).load_async().await.unwrap_err();
    assert!(error.is(&ExceptionKind::DivideByZeroException));
    let error = db.blogs.any_async(|b| (b.blog_id * i32::MAX).gt(1)).await.unwrap_err();
    assert!(error.is(&ExceptionKind::OverflowException));
    let error = db.blogs.max_async(|b| (b.blog_id.cast::<f64>() * 1e300).cast::<i64>()).await.unwrap_err();
    assert!(error.is(&ExceptionKind::OverflowException));
    // As in C#, the right side isn't looked at when the left one decides.
    assert!(!db.blogs.any_async(|b| b.blog_id.gt(5).and((b.blog_id / 0).eq(1))).await?);
    assert!(db.blogs.to_query_string().unwrap_err().message().starts_with("There is no query string"));
    Ok(())
}

#[tokio::test]
async fn not_a_number_equals_nothing() -> Result<()> {
    #[derive(Entity, Default)]
    struct Reading {
        id: i32,
        value: f64,
    }
    #[derive(DbContext)]
    struct Readings {
        context: DbContext,
        readings: DbSet<Reading>,
    }
    let options = DbContextOptionsBuilder::new()
        .use_in_memory_database_with("readings", |o| o.database_root(&InMemoryDatabaseRoot::new()))
        .options();
    let db = Readings::new(options)?;
    db.readings.add_range([1.0, f64::NAN, -1.0].map(|value| Reading { value, ..Default::default() }))?;
    db.save_changes_async().await?;
    assert_eq!(db.readings.count_where_async(|r| r.value.eq(r.value)).await?, 2);
    assert_eq!(db.readings.count_where_async(|r| r.value.ne(r.value)).await?, 1);
    assert_eq!(db.readings.count_where_async(|r| r.value.le(1.0)).await?, 2);
    assert_eq!(db.readings.count_where_async(|r| !r.value.le(1.0)).await?, 1);
    let sorted = db.readings.order_by(|r| r.value).to_array_async().await?;
    assert_eq!(sorted.iter().map(|r| r.read().id).collect::<Vec<_>>(), [2, 3, 1]);
    Ok(())
}

#[tokio::test]
async fn decimals_are_exact() -> Result<()> {
    #[derive(Debug, Entity, Default)]
    struct Product {
        id: i32,
        price: Decimal,
        discount: Option<Decimal>,
    }
    #[derive(DbContext)]
    struct Shop {
        context: DbContext,
        products: DbSet<Product>,
    }
    let db = Shop::new(DbContextOptionsBuilder::new().use_in_memory_database("decimals").options())?;
    let product = |price, discount| Product { price, discount, ..Default::default() };
    db.products.add_range([
        product(decimal!(0.10), None),
        product(decimal!(0.20), Some(decimal!(0.05))),
        product(decimal!(10), Some(decimal!(1))),
    ])?;
    db.save_changes_async().await?;
    let products = &db.products;
    assert_eq!(products.sum_async(|p| p.price).await?, decimal!(10.30));
    assert_eq!(products.where_(|p| p.price.lt(1)).average_async(|p| p.price).await?, decimal!(0.15));
    assert_eq!(products.max_async(|p| p.discount).await?, Some(decimal!(1)));
    let id = |query: Queryable<Product>| async move { query.single_async().await.map(|p| p.read().id) };
    assert_eq!(id(products.where_(|p| (p.discount - p.price).eq(decimal!(-0.15)))).await?, 2);
    assert_eq!(id(products.where_(|p| (p.price * 2 + 1).gt(decimal!(20.9)))).await?, 3);
    assert_eq!(products.order_by_descending(|p| p.price).first_async().await?.read().id, 3);
    let overflow = products.where_(|p| (p.price * Decimal::MAX_VALUE).gt(0)).load_async().await;
    assert!(overflow.unwrap_err().is(&ExceptionKind::OverflowException));
    Ok(())
}

/// A bulk update is a change like that of another context.
#[tokio::test]
async fn bulk_updates_change_versions() -> Result<()> {
    let fixture = Fixture::with_blogs(&["a", "b"]).await?;
    let db = fixture.context();
    db.orders.add_range([(); 3].map(|()| Order { customer: "a".into(), ..Default::default() }))?;
    db.save_changes_async().await?;
    let order = db.orders.find_async(2).await?.unwrap();
    let version = order.read().version.clone();
    let last = fixture.context().orders.where_(|o| o.id.ge(2));
    let count = last.execute_update_async(|s| s.set_property(|o| o.customer, "b"));
    assert_eq!(count.await?, 2);
    order.write().customer = "c".into();
    let error = db.save_changes_async().await.unwrap_err();
    assert!(error.is(&ExceptionKind::DbUpdateConcurrencyException), "{error:?}");
    db.entry(&order)?.reload_async().await?;
    assert_ne!(order.read().version, version);
    assert_eq!(order.read().customer, "b");
    order.write().customer = "c".into();
    assert_eq!(db.save_changes_async().await?, 1);

    // A required value.
    let error = db.blogs.execute_update_async(|s| s.set_property(|b| b.owner, None)).await.unwrap_err();
    assert!(error.message().contains("Required properties '{'owner'}' are missing"), "{error}");
    assert_eq!(db.blogs.where_(|b| b.owner.eq("me")).count_async().await?, 2);
    // Keys that are exchanged are never the same at the end.
    db.blogs.execute_update_async(|s| s.set_property_with(|b| b.blog_id, |b| -b.blog_id + 3)).await?;
    assert_eq!(fixture.context().blogs.find_async(1).await?.unwrap().read().url, "b");
    assert_eq!(db.blogs.execute_delete_async().await?, 2);
    // New keys don't repeat the old ones.
    db.blogs.add(blog("c"))?;
    db.save_changes_async().await?;
    assert!(db.blogs.as_no_tracking().single_async().await?.blog_id >= 3);
    Ok(())
}

#[derive(Debug, Entity, Default)]
struct Coupon {
    #[key]
    code: String,
    text: String,
    #[timestamp]
    version: u32,
}

#[derive(Debug, Entity, Default)]
struct Seat {
    #[key]
    tenant: i32,
    #[key]
    number: i32,
}

#[derive(DbContext)]
struct Coupons {
    context: DbContext,
    seats: DbSet<Seat>,
    coupons: DbSet<Coupon>,
}

impl Coupons {
    fn on_model_creating(model: &mut ModelBuilder) -> Result<()> {
        model.entity::<Coupon>().property(|c| c.code).has_default_value_sql("random_text()");
        model.entity::<Coupon>().property(|c| c.version).has_default_value(1u32);
        model.entity::<Seat>().property(|s| s.tenant).has_default_value(7);
        Ok(())
    }
}

#[tokio::test]
async fn defaults_of_the_database() -> Result<()> {
    let root = InMemoryDatabaseRoot::new();
    let context = || {
        let mut options = DbContextOptionsBuilder::new();
        Coupons::new(options.use_in_memory_database_with("test", |o| o.database_root(&root)).options())
    };
    let db = context()?;
    let coupon = db.coupons.add(Coupon::default())?.entity();
    db.save_changes_async().await?;
    assert!(!coupon.read().code.is_empty());
    assert_eq!(coupon.read().version, 1);

    db.seats.add_range([1, 2].map(|number| Seat { number, ..Default::default() }))?;
    db.save_changes_async().await?;
    assert_eq!(db.seats.count_where_async(|s| s.tenant.eq(7)).await?, 2);

    let other = context()?;
    other.coupons.single_async().await?.write().text = "other".into();
    other.save_changes_async().await?;
    coupon.write().text = "mine".into();
    let error = db.save_changes_async().await.unwrap_err();
    assert!(error.is(&ExceptionKind::DbUpdateConcurrencyException), "{error}");
    Ok(())
}
