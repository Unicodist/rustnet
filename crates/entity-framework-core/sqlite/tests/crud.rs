//! Reading and writing entities.

mod common;

use std::sync::Arc;

use common::{Lines, TempDatabase};
use rustnet_entity_framework_core::*;
use rustnet_entity_framework_core_sqlite::*;
use rustnet_system::{
    DateOnly, DateTime, DateTimeOffset, Decimal, ExceptionKind, Guid, Result, TimeOnly, TimeSpan, decimal,
};

#[derive(Debug, Entity, Default, Clone, PartialEq)]
struct Blog {
    blog_id: i32,
    url: String,
    rating: Option<i32>,
}

#[derive(Debug, Entity, Default)]
struct OrderLine {
    #[key]
    order_id: i64,
    #[key]
    line: u8,
    product: Option<String>,
}

#[derive(Debug, Entity, Default)]
struct Setting {
    #[key]
    name: String,
    value: Option<String>,
    #[concurrency_check]
    version: Option<i32>,
}

#[derive(Debug, Entity, Default)]
struct Tag {
    id: Guid,
}

#[derive(Debug, Entity, Default)]
struct Counter {
    id: u64,
}

#[derive(DbContext)]
struct Db {
    context: DbContext,
    blogs: DbSet<Blog>,
    order_lines: DbSet<OrderLine>,
    settings: DbSet<Setting>,
    tags: DbSet<Tag>,
    counters: DbSet<Counter>,
}

async fn create(database: &TempDatabase) -> Result<(Db, Lines)> {
    let lines = Lines::default();
    let options = DbContextOptionsBuilder::new()
        .use_sqlite(database.connection_string())
        .use_logger_factory(Arc::new(lines.clone()))
        .enable_sensitive_data_logging()
        .options();
    let db = Db::new(options)?;
    assert!(db.database().ensure_created_async().await?);
    lines.take("");
    Ok((db, lines))
}

#[tokio::test]
async fn inserts_updates_and_deletes() -> Result<()> {
    let database = TempDatabase::new();
    let (db, lines) = create(&database).await?;
    let a = db.blogs.add(Blog { url: "a".into(), ..Default::default() })?.entity();
    assert_eq!(db.save_changes_async().await?, 1);
    assert_eq!(a.read().blog_id, 1);
    assert_eq!(
        lines.take("Database."),
        [
            "Connection Opened connection to database 'main' on server '".to_owned()
                + &database.path().display().to_string()
                + "'.",
            "Command Executed DbCommand (0ms) [Parameters=[@p0='a' (Size = 1), @p1=NULL], CommandType='Text', \
             CommandTimeout='30']\nINSERT INTO \"blogs\" (\"url\", \"rating\")\nVALUES (@p0, @p1)\nRETURNING \
             \"blog_id\";"
                .into(),
            "Connection Closed connection to database 'main' on server '".to_owned()
                + &database.path().display().to_string()
                + "'.",
        ]
    );

    a.write().rating = Some(5);
    assert_eq!(db.save_changes_async().await?, 1);
    assert_eq!(lines.sql(), ["UPDATE \"blogs\" SET \"rating\" = @p0\nWHERE \"blog_id\" = @p1;"]);
    assert_eq!(db.save_changes_async().await?, 0);
    assert_eq!(lines.sql(), [""; 0]);

    let other = Db::new(database.options())?;
    assert_eq!(
        *other.blogs.find_async(1).await?.unwrap().read(),
        Blog { blog_id: 1, url: "a".into(), rating: Some(5) }
    );
    assert!(other.blogs.find_async(2).await?.is_none());

    db.blogs.remove(a)?;
    assert_eq!(db.save_changes_async().await?, 1);
    assert_eq!(lines.sql(), ["DELETE FROM \"blogs\"\nWHERE \"blog_id\" = @p0;"]);
    assert!(db.blogs.to_list_async().await?.is_empty());
    assert_eq!(lines.sql(), ["SELECT \"b\".\"blog_id\", \"b\".\"url\", \"b\".\"rating\"\nFROM \"blogs\" AS \"b\";"]);

    // AUTOINCREMENT: the number isn't used again.
    let b = db.blogs.add(Blog::default())?.entity();
    db.save_changes_async().await?;
    assert_eq!(b.read().blog_id, 2);
    Ok(())
}

#[tokio::test]
async fn a_save_with_several_changes_is_ordered_and_atomic() -> Result<()> {
    let database = TempDatabase::new();
    let (db, lines) = create(&database).await?;
    db.blogs.add_range((1..=4).map(|i| Blog { url: format!("{i}"), ..Default::default() }))?;
    db.save_changes_async().await?;
    lines.take("");

    let blogs = db.blogs.to_list_async().await?;
    blogs[3].write().rating = Some(1);
    blogs[1].write().rating = Some(1);
    db.blogs.add(Blog { url: "5".into(), ..Default::default() })?;
    db.blogs.remove(blogs[2].clone())?;
    db.blogs.remove(blogs[0].clone())?;
    assert_eq!(db.save_changes_async().await?, 5);
    let log = lines.take("Database.");
    let short: Vec<_> = log
        .iter()
        .filter(|l| !l.starts_with("Connection"))
        .map(|l| match l.split_once("Parameters=[") {
            Some((_, rest)) => {
                let (parameters, sql) = rest.split_once("], ").unwrap();
                format!("{} {parameters}", &sql.split_once('\n').unwrap().1[..6])
            }
            None => l.clone(),
        })
        .collect();
    assert_eq!(
        short[1..], // the query is the first
        [
            "Transaction Began transaction.",
            "DELETE @p0='1'",
            "DELETE @p0='3'",
            "UPDATE @p0='1', @p1='2'",
            "UPDATE @p0='1', @p1='4'",
            "INSERT @p0='5' (Size = 1), @p1=NULL",
            "Transaction Committed transaction.",
        ]
    );

    // One failure takes back the others.
    db.blogs.add(Blog { url: "6".into(), ..Default::default() })?;
    let duplicate = db.blogs.add(Blog { blog_id: 5, ..Default::default() });
    assert!(duplicate.is_err(), "tracked already");
    let db = Db::new(database.options())?;
    db.blogs.add(Blog { url: "6".into(), ..Default::default() })?;
    db.blogs.add(Blog { blog_id: 5, ..Default::default() })?;
    let error = db.save_changes_async().await.unwrap_err();
    assert!(error.is(&ExceptionKind::DbUpdateException));
    assert_eq!(
        error.message(),
        "An error occurred while saving the entity changes. See the inner exception for details."
    );
    let inner = error.inner_exception().unwrap();
    assert!(inner.is(&ExceptionKind::DbException));
    assert_eq!(inner.message(), "SQLite Error 19: 'UNIQUE constraint failed: blogs.blog_id'.");
    assert_eq!((inner.sqlite_error_code(), inner.sqlite_extended_error_code()), (Some(19), Some(1555)));
    let failed = db.failed_entries(&error);
    assert_eq!(failed[0].downcast::<Blog>().unwrap().entity().read().blog_id, 5);
    assert_eq!(database.count("blogs"), 3);
    Ok(())
}

#[tokio::test]
async fn many_rows() -> Result<()> {
    let database = TempDatabase::new();
    let (db, _) = create(&database).await?;
    let blogs: Vec<_> = (0..2500).map(|i| Tracked::new(Blog { url: i.to_string(), ..Default::default() })).collect();
    db.blogs.add_range(blogs.iter().cloned())?;
    assert_eq!(db.save_changes_async().await?, 2500);
    for (i, blog) in blogs.iter().enumerate() {
        assert_eq!((blog.read().blog_id, &blog.read().url), (i as i32 + 1, &i.to_string()));
    }
    let other = Db::new(database.options())?;
    assert_eq!(other.blogs.to_list_async().await?.len(), 2500);
    Ok(())
}

#[tokio::test]
async fn composite_and_other_keys() -> Result<()> {
    let database = TempDatabase::new();
    let (db, lines) = create(&database).await?;
    db.order_lines.add(OrderLine { order_id: 1, line: 2, product: None })?;
    db.settings.add(Setting { name: "theme".into(), ..Default::default() })?;
    let tag = db.tags.add(Tag::default())?.entity();
    let counters: Vec<_> = (0..2).map(|_| db.counters.add(Counter::default()).unwrap().entity()).collect();
    assert_eq!(db.save_changes_async().await?, 5);
    assert!(lines.sql().contains(&"INSERT INTO \"counters\"\nDEFAULT VALUES\nRETURNING \"id\";".to_owned()));
    assert_eq!([counters[0].read().id, counters[1].read().id], [1, 2]);

    let other = Db::new(database.options())?;
    let line = other.order_lines.find_async((1, 2)).await?.unwrap();
    assert!(other.order_lines.find_async((2, 1)).await?.is_none());
    line.write().product = Some("Lamp".into());
    other.order_lines.remove(OrderLine { order_id: 9, line: 9, product: None })?;
    let error = other.save_changes_async().await.unwrap_err();
    assert!(error.is(&ExceptionKind::DbUpdateConcurrencyException));
    assert!(error.message().contains("expected to affect 1 row(s), but actually affected 0 row(s)"));
    assert_eq!(database.count("order_lines"), 1);

    let tag_id = tag.read().id;
    assert!(other.tags.find_async(tag_id).await?.is_some());
    assert!(other.settings.find_async("theme").await?.is_some());
    assert!(other.settings.find_async("it's").await?.is_none());
    Ok(())
}

#[tokio::test]
async fn concurrency_tokens_are_checked() -> Result<()> {
    let database = TempDatabase::new();
    let (db, lines) = create(&database).await?;
    db.settings.add(Setting { name: "a".into(), ..Default::default() })?;
    db.save_changes_async().await?;
    lines.take("");
    let mine = db.settings.find_async("a").await?.unwrap();

    mine.write().version = Some(1);
    db.save_changes_async().await?;
    assert_eq!(
        lines.sql(),
        ["UPDATE \"settings\" SET \"version\" = @p0\nWHERE \"name\" = @p1 AND \"version\" IS NULL;"]
    );

    let other = Db::new(database.options())?;
    other.settings.find_async("a").await?.unwrap().write().version = Some(2);
    other.save_changes_async().await?;

    mine.write().value = Some("x".into());
    let error = db.save_changes_async().await.unwrap_err();
    assert!(error.is(&ExceptionKind::DbUpdateConcurrencyException));
    assert_eq!(lines.sql(), ["UPDATE \"settings\" SET \"value\" = @p0\nWHERE \"name\" = @p1 AND \"version\" = @p2;"]);
    // DbUpdateConcurrencyException.Entries
    let entry = db.failed_entries(&error)[0].downcast::<Setting>().unwrap();
    let stored = entry.get_database_values_async().await?.unwrap();
    entry.set_original_values(&stored)?;
    assert_eq!(db.save_changes_async().await?, 1);

    db.settings.remove(mine)?;
    let other = Db::new(database.options())?;
    other.settings.find_async("a").await?.unwrap().write().version = Some(3);
    other.save_changes_async().await?;
    assert!(db.save_changes_async().await.unwrap_err().is(&ExceptionKind::DbUpdateConcurrencyException));
    Ok(())
}

/// Another program can store a value of any type.
#[tokio::test]
async fn a_failed_reload_changes_nothing() -> Result<()> {
    let database = TempDatabase::new();
    let (db, _) = create(&database).await?;
    let setting = Setting { name: "a".into(), value: Some("old".into()), version: Some(1) };
    let setting = db.settings.add(setting)?.entity();
    db.save_changes_async().await?;
    database.raw().execute_batch("UPDATE settings SET value = 'new', version = 'x'").unwrap();
    let entry = db.entry(&setting)?;
    assert!(entry.get_database_values_async().await.is_err());
    assert!(entry.reload_async().await.is_err());
    assert_eq!(setting.read().value.as_deref(), Some("old"));
    Ok(())
}

#[tokio::test]
async fn an_entity_can_replace_a_deleted_one() -> Result<()> {
    let database = TempDatabase::new();
    let (db, lines) = create(&database).await?;
    db.settings.add(Setting { name: "a".into(), value: Some("old".into()), version: Some(1) })?;
    let tag = Guid::new_guid();
    db.tags.add(Tag { id: tag })?;
    db.save_changes_async().await?;
    lines.take("");

    db.settings.remove(db.settings.find_async("a").await?.unwrap())?;
    db.settings.add(Setting { name: "a".into(), value: None, version: Some(7) })?;
    db.tags.remove(db.tags.find_async(tag).await?.unwrap())?;
    db.tags.add(Tag { id: tag })?;
    assert_eq!(db.save_changes_async().await?, 2);
    assert_eq!(
        lines.sql(),
        [
            "UPDATE \"settings\" SET \"value\" = @p0, \"version\" = @p1\nWHERE \"name\" = @p2 AND \"version\" = @p3;",
            "UPDATE \"tags\" SET \"id\" = \"id\"\nWHERE \"id\" = @p0;",
        ]
    );
    let other = Db::new(database.options())?;
    let setting = other.settings.find_async("a").await?.unwrap();
    assert_eq!((setting.read().value.clone(), setting.read().version), (None, Some(7)));
    Ok(())
}

#[tokio::test]
async fn an_entity_marked_as_modified_without_columns_is_not_written() -> Result<()> {
    let database = TempDatabase::new();
    let (db, lines) = create(&database).await?;
    db.tags.update(Tag { id: Guid::new_guid() })?;
    assert_eq!(db.save_changes_async().await?, 0);
    assert_eq!(lines.sql(), [""; 0]);
    Ok(())
}

#[derive(Debug, Entity, Default, Clone, PartialEq)]
#[table("every \"type\"")]
struct Everything {
    id: i64,
    boolean: bool,
    i8: i8,
    u8: u8,
    i16: i16,
    u16: u16,
    u32: u32,
    u64: u64,
    f32: f32,
    f64: f64,
    decimal: Decimal,
    price: Option<Decimal>,
    #[column("the \"text\"")]
    text: String,
    bytes: Vec<u8>,
    guid: Guid,
    date_time: DateTime,
    offset: DateTimeOffset,
    date: DateOnly,
    time: TimeOnly,
    span: TimeSpan,
    none: Option<DateTime>,
    some: Option<Vec<u8>>,
}

#[derive(DbContext)]
struct EverythingContext {
    context: DbContext,
    rows: DbSet<Everything>,
}

#[tokio::test]
async fn all_types_round_trip() -> Result<()> {
    let database = TempDatabase::new();
    let db = EverythingContext::new(database.options())?;
    db.database().ensure_created_async().await?;
    let mut row = Everything {
        id: 0,
        boolean: true,
        i8: -1,
        u8: 200,
        i16: -300,
        u16: 60000,
        u32: u32::MAX,
        u64: u64::MAX,
        f32: 0.1,
        f64: -1e300,
        decimal: Decimal::MIN_VALUE,
        price: Some(decimal!(12.50)),
        text: "x'); DROP TABLE rows;-- \u{1F600}".into(),
        bytes: vec![],
        guid: Guid::new_guid(),
        date_time: DateTime::utc_now(),
        offset: DateTimeOffset::new_with_offset(DateTime::new(2026, 1, 2)?, TimeSpan::from_hms(5, 45, 0))?,
        date: DateOnly::new(2026, 1, 2)?,
        time: TimeOnly::new_hms_ms(1, 2, 3, 4)?,
        span: TimeSpan::from_ticks(-1),
        none: None,
        some: Some(vec![0, 1]),
    };
    db.rows.add(row.clone())?;
    db.rows.add(Everything::default())?;
    db.save_changes_async().await?;
    row.id = 1;
    let other = EverythingContext::new(database.options())?;
    let rows = other.rows.to_list_async().await?;
    assert_eq!(*rows[0].read(), row);
    assert!(rows[0].read().offset.equals_exact(&row.offset));
    // Zeros at the end aren't stored, so equal numbers are equal in queries.
    assert_eq!(rows[0].read().price.unwrap().to_string(), "12.5");
    assert_eq!(other.rows.where_(|r| r.price.eq(decimal!(12.500))).count_async().await?, 1);
    assert_eq!(other.rows.where_(|r| r.decimal.is_in([Decimal::MIN_VALUE, Decimal::ZERO])).count_async().await?, 2);
    for result in [
        other.rows.order_by(|r| r.decimal).load_async().await,
        other.rows.where_(|r| r.decimal.gt(1)).load_async().await,
        other.rows.sum_async(|r| r.decimal).await.map(drop),
    ] {
        assert!(result.unwrap_err().is(&ExceptionKind::NotSupportedException));
    }
    assert_eq!(*rows[1].read(), Everything { id: 2, ..Default::default() });
    // Reading gives what was written, so nothing has changed.
    assert!(!other.change_tracker().has_changes()?);

    db.rows.add(Everything { f64: f64::NAN, ..Default::default() })?;
    let error = db.save_changes_async().await.unwrap_err();
    assert_eq!(error.inner_exception().unwrap().message(), "Cannot store 'NaN' values.");
    Ok(())
}

#[tokio::test]
async fn values_that_do_not_fit_name_the_property() -> Result<()> {
    let database = TempDatabase::new();
    let (db, _) = create(&database).await?;
    database.raw().execute("INSERT INTO blogs (url, rating) VALUES ('a', 5000000000)", []).unwrap();
    let error = db.blogs.to_list_async().await.unwrap_err();
    assert!(error.message().contains("'Blog.rating' can't be converted to type 'i32'"), "{error}");
    database.raw().execute("UPDATE blogs SET rating = 'five'", []).unwrap();
    assert!(db.blogs.find_async(1).await.unwrap_err().message().contains("'Blog.rating'"));
    Ok(())
}

#[derive(Debug, Entity, Default)]
struct Owner {
    id: Guid,
    name: String,
    #[concurrency_check]
    created: String,
    pets: Collection<Pet>,
}

#[derive(Debug, Entity, Default)]
struct Pet {
    id: i32,
    owner_id: Guid,
    owner: Reference<Owner>,
}

#[derive(DbContext)]
struct Defaults {
    context: DbContext,
    owners: DbSet<Owner>,
    pets: DbSet<Pet>,
}

impl Defaults {
    fn on_model_creating(model: &mut ModelBuilder) -> Result<()> {
        model.entity_with::<Owner>(|owner| {
            owner.property(|o| o.id).has_default_value_sql("'00000000-0000-0000-0000-00000000000A'");
            owner.property(|o| o.created).has_default_value_sql("'now' || 1");
        });
        Ok(())
    }
}

#[tokio::test]
async fn defaults_of_the_database() -> Result<()> {
    let database = TempDatabase::new();
    let db = Defaults::new(database.options())?;
    db.database().ensure_created_async().await?;

    // The database makes the key, also for what refers to it.
    let pet = db.pets.add(Pet { owner: Owner { name: "a".into(), ..Default::default() }.into(), ..Default::default() });
    let pet = pet?.entity();
    assert_eq!(pet.read().owner_id, Guid::default());
    db.save_changes_async().await?;
    let id = Guid::parse("00000000-0000-0000-0000-00000000000a")?;
    let owner = db.owners.single_async().await?;
    assert_eq!((pet.read().owner_id, owner.read().id, owner.read().created.clone()), (id, id, "now1".into()));

    // What replaces a row doesn't keep its values.
    owner.write().created = "long ago".into();
    db.save_changes_async().await?;
    db.pets.remove(&pet)?;
    db.owners.remove(&owner)?;
    let new = db.owners.add(Owner { id, name: "b".into(), ..Default::default() })?.entity();
    db.save_changes_async().await?;
    assert_eq!(new.read().created, "now1");
    assert_eq!(db.owners.as_no_tracking().single_async().await?.created, "now1");
    Ok(())
}
