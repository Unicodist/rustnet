//! Reading and writing entities.

mod common;

use std::sync::Arc;

use common::{Lines, TempDatabase};
use rustnet_entity_framework_core::*;
use rustnet_entity_framework_core_postgresql::*;
use rustnet_system::{
    DateOnly, DateTime, DateTimeKind, DateTimeOffset, Decimal, ExceptionKind, Guid, Result, TimeOnly, TimeSpan, decimal,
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
    #[timestamp]
    version: u32,
}

#[derive(Debug, Entity, Default)]
struct Tag {
    id: Guid,
}

#[derive(Debug, Entity, Default)]
struct Counter {
    id: u32,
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
        .use_npgsql(database.connection_string())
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
    let Some(database) = TempDatabase::new() else { return Ok(()) };
    let (db, lines) = create(&database).await?;
    let a = db.blogs.add(Blog { url: "a".into(), ..Default::default() })?.entity();
    assert_eq!(db.save_changes_async().await?, 1);
    assert_eq!(a.read().blog_id, 1);
    let server = format!("tcp://{}:{}", database.server.host, database.server.port);
    assert_eq!(
        lines.take("Database."),
        [
            format!("Connection Opened connection to database '{}' on server '{server}'.", database.name),
            "Command Executed DbCommand (0ms) [Parameters=[$1='a' (Size = 1), $2=NULL], CommandType='Text', \
             CommandTimeout='30']\nINSERT INTO \"blogs\" (\"url\", \"rating\")\nVALUES ($1, $2)\nRETURNING \"blog_id\";"
                .into(),
            format!("Connection Closed connection to database '{}' on server '{server}'.", database.name),
        ]
    );

    a.write().rating = Some(5);
    assert_eq!(db.save_changes_async().await?, 1);
    assert_eq!(lines.sql(), ["UPDATE \"blogs\" SET \"rating\" = $1\nWHERE \"blog_id\" = $2;"]);

    let other = Db::new(database.options())?;
    assert_eq!(
        *other.blogs.find_async(1).await?.unwrap().read(),
        Blog { blog_id: 1, url: "a".into(), rating: Some(5) }
    );
    assert!(other.blogs.find_async(2).await?.is_none());

    db.blogs.remove(a)?;
    assert_eq!(db.save_changes_async().await?, 1);
    assert!(db.blogs.to_list_async().await?.is_empty());
    let b = db.blogs.add(Blog::default())?.entity();
    db.save_changes_async().await?;
    assert_eq!(b.read().blog_id, 2);
    Ok(())
}

#[tokio::test]
async fn a_save_is_atomic_and_names_the_entity_that_failed() -> Result<()> {
    let Some(database) = TempDatabase::new() else { return Ok(()) };
    let (db, _) = create(&database).await?;
    db.blogs.add_range((1..=4).map(|i| Blog { url: format!("{i}"), ..Default::default() }))?;
    db.save_changes_async().await?;

    let db = Db::new(database.options())?;
    db.blogs.add(Blog { url: "6".into(), ..Default::default() })?;
    db.blogs.add(Blog { blog_id: 3, url: "secret".into(), ..Default::default() })?;
    db.blogs.add(Blog { url: "7".into(), ..Default::default() })?;
    let error = db.save_changes_async().await.unwrap_err();
    assert!(error.is(&ExceptionKind::DbUpdateException));
    let inner = error.inner_exception().unwrap();
    assert!(inner.is(&ExceptionKind::DbException));
    assert_eq!(
        inner.message(),
        "23505: duplicate key value violates unique constraint \"PK_blogs\"\n\nDETAIL: Detail redacted as it may \
         contain sensitive data. Specify 'Include Error Detail' in the connection string to include this information."
    );
    assert_eq!(inner.sql_state(), Some(PostgresErrorCodes::UNIQUE_VIOLATION));
    assert_eq!((inner.table_name(), inner.constraint_name()), (Some("blogs"), Some("PK_blogs")));
    assert_eq!((inner.schema_name(), inner.severity(), inner.detail()), (Some("public"), Some("ERROR"), None));
    assert!(!inner.is_transient());
    let failed = db.failed_entries(&error);
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].downcast::<Blog>().unwrap().entity().read().blog_id, 3);
    assert_eq!(database.count("blogs").await, 4);

    let mut settings = database.settings();
    settings.include_error_detail = true;
    let db = Db::new(DbContextOptionsBuilder::new().use_npgsql(settings.to_string()).options())?;
    db.blogs.add(Blog { blog_id: 3, ..Default::default() })?;
    let error = db.save_changes_async().await.unwrap_err();
    assert_eq!(error.inner_exception().unwrap().detail(), Some("Key (blog_id)=(3) already exists."));
    Ok(())
}

#[tokio::test]
async fn many_rows() -> Result<()> {
    let Some(database) = TempDatabase::new() else { return Ok(()) };
    let (db, _) = create(&database).await?;
    // Large enough to fill the buffers of the network in both directions. The
    // ratings are null now and then, so the type of the parameter isn't known
    // from every row.
    let url = |i: usize| format!("{i}{}", "x".repeat(2000));
    let blogs: Vec<_> = (0..5000)
        .map(|i| Tracked::new(Blog { url: url(i), rating: (i % 3 != 0).then_some(i as i32), blog_id: 0 }))
        .collect();
    db.blogs.add_range(blogs.iter().cloned())?;
    assert_eq!(db.save_changes_async().await?, 5000);
    for (i, blog) in blogs.iter().enumerate() {
        assert_eq!(blog.read().blog_id, i as i32 + 1);
    }
    let other = Db::new(database.options())?;
    let read = other.blogs.as_no_tracking().order_by(|b| b.blog_id).to_array_async().await?;
    assert!(read.iter().zip(&blogs).all(|(a, b)| *a == *b.read()) && read.len() == 5000);
    Ok(())
}

#[tokio::test]
async fn composite_and_other_keys() -> Result<()> {
    let Some(database) = TempDatabase::new() else { return Ok(()) };
    let (db, lines) = create(&database).await?;
    db.order_lines.add(OrderLine { order_id: 1, line: 200, product: None })?;
    let tag = db.tags.add(Tag::default())?.entity();
    let counters: Vec<_> = (0..2).map(|_| db.counters.add(Counter::default()).unwrap().entity()).collect();
    assert_eq!(db.save_changes_async().await?, 4);
    assert!(lines.sql().contains(&"INSERT INTO \"counters\"\nDEFAULT VALUES\nRETURNING \"id\";".to_owned()));
    assert_eq!([counters[0].read().id, counters[1].read().id], [1, 2]);

    let other = Db::new(database.options())?;
    let line = other.order_lines.find_async((1, 200)).await?.unwrap();
    assert!(other.order_lines.find_async((2, 1)).await?.is_none());
    line.write().product = Some("Lamp".into());
    other.order_lines.remove(OrderLine { order_id: 9, line: 9, product: None })?;
    let error = other.save_changes_async().await.unwrap_err();
    assert!(error.is(&ExceptionKind::DbUpdateConcurrencyException));
    assert_eq!(database.count("order_lines").await, 1);
    let tag_id = tag.read().id;
    assert!(other.tags.find_async(tag_id).await?.is_some());
    assert!(other.settings.find_async("it's").await?.is_none());
    Ok(())
}

/// `xmin`, the version of a row that PostgreSQL keeps itself.
#[tokio::test]
async fn the_version_of_a_row() -> Result<()> {
    let Some(database) = TempDatabase::new() else { return Ok(()) };
    let (db, lines) = create(&database).await?;
    assert!(!db.database().generate_create_script()?.contains("version"));
    let mine = db.settings.add(Setting { name: "a".into(), ..Default::default() })?.entity();
    db.save_changes_async().await?;
    let first = mine.read().version;
    assert_ne!(first, 0);
    mine.write().value = Some("1".into());
    lines.take("");
    db.save_changes_async().await?;
    assert_eq!(
        lines.sql(),
        ["UPDATE \"settings\" SET \"value\" = $1\nWHERE \"name\" = $2 AND \"xmin\" = $3\nRETURNING \"xmin\";"]
    );
    assert_ne!(mine.read().version, first);

    let other = Db::new(database.options())?;
    let theirs = other.settings.find_async("a").await?.unwrap();
    assert_eq!(theirs.read().version, mine.read().version);
    theirs.write().value = Some("2".into());
    other.save_changes_async().await?;
    mine.write().value = Some("3".into());
    let error = db.save_changes_async().await.unwrap_err();
    assert!(error.is(&ExceptionKind::DbUpdateConcurrencyException), "{error}");

    let version = theirs.read().version;
    let query = db.settings.as_no_tracking().where_(|s| s.version.eq(version));
    assert_eq!(query.count_async().await?, 1);
    // Also through a subquery.
    let limited = db.settings.as_no_tracking().order_by(|s| s.name).take(1).where_(|s| s.name.eq("a"));
    assert_eq!(limited.single_async().await?.version, version);
    Ok(())
}

#[derive(Debug, Entity, Default, Clone, PartialEq)]
#[table("every \"type\"", schema = "the 'schema'")]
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
    #[precision(10, 2)]
    price: Option<Decimal>,
    #[column("the \"text\"")]
    text: String,
    #[max_length(3)]
    short: Option<String>,
    bytes: Vec<u8>,
    guid: Guid,
    date_time: DateTime,
    #[column(type_name = "timestamp without time zone")]
    local: DateTime,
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
    let Some(database) = TempDatabase::new() else { return Ok(()) };
    let db = EverythingContext::new(database.options())?;
    db.database().ensure_created_async().await?;
    let utc = DateTime::new_hms(2026, 1, 2, 3, 4, 5)?.add_ticks(1_234_560)?.specify_kind(DateTimeKind::Utc);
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
        price: Some(decimal!(-12345678.90)),
        text: "x'); DROP TABLE rows;-- \\ \u{1F600}".into(),
        short: Some("a\u{e9}\u{1F600}".into()),
        bytes: vec![],
        guid: Guid::new_guid(),
        date_time: utc,
        local: utc.specify_kind(DateTimeKind::Unspecified),
        offset: DateTimeOffset::new(utc)?,
        date: DateOnly::new(1, 1, 2)?,
        time: TimeOnly::new_hms_ms(1, 2, 3, 4)?,
        span: TimeSpan::from_ticks(-864_000_000_010),
        none: None,
        some: Some(vec![0, 1]),
    };
    db.rows.add(row.clone())?;
    // The defaults have the smallest dates.
    db.rows.add(Everything::default())?;
    db.rows.add(Everything {
        date_time: DateTime::MAX_VALUE,
        local: DateTime::MAX_VALUE,
        offset: DateTimeOffset::MAX_VALUE,
        date: DateOnly::MAX_VALUE,
        f64: f64::NAN,
        f32: f32::NEG_INFINITY,
        ..Default::default()
    })?;
    db.save_changes_async().await?;
    row.id = 1;
    let other = EverythingContext::new(database.options())?;
    let rows = other.rows.order_by(|r| r.id).to_list_async().await?;
    assert_eq!(*rows[0].read(), row);
    assert_eq!(rows[0].read().date_time.kind(), DateTimeKind::Utc);
    assert_eq!(rows[0].read().local.kind(), DateTimeKind::Unspecified);
    assert_eq!(rows[0].read().price.unwrap().to_string(), "-12345678.90");
    assert_eq!(*rows[1].read(), Everything { id: 2, ..Default::default() });
    let last = rows[2].read();
    assert_eq!(
        (last.date_time.ticks(), last.local.ticks()),
        (DateTime::MAX_VALUE.ticks(), DateTime::MAX_VALUE.ticks())
    );
    assert_eq!((last.offset, last.date), (DateTimeOffset::MAX_VALUE, DateOnly::MAX_VALUE));
    assert!(last.f64.is_nan() && last.f32 == f32::NEG_INFINITY);
    drop(last);
    assert!(!other.change_tracker().has_changes()?);
    let raw = database.raw().await;
    let texts = raw
        .query_one(
            "SELECT date_time::text, date::text, span::text, decimal::text FROM \"the 'schema'\".\"every \"\"type\"\"\" \
             WHERE id = 2",
            &[],
        )
        .await
        .unwrap();
    let texts: Vec<String> = (0..4).map(|i| texts.get(i)).collect();
    assert_eq!(texts, ["-infinity", "-infinity", "00:00:00", "0"]);

    let error = |change: fn(&mut Everything)| {
        let mut row = Everything::default();
        change(&mut row);
        let db = EverythingContext::new(database.options()).unwrap();
        async move {
            db.rows.add(row).unwrap();
            db.save_changes_async().await.unwrap_err().inner_exception().unwrap().clone()
        }
    };
    let is = |e: &rustnet_system::Exception, text: &str| assert!(e.message().contains(text), "{e}");
    let now = |kind| DateTime::new(2026, 1, 1).unwrap().specify_kind(kind);
    let _ = now;
    is(
        &error(|r| r.date_time = DateTime::new(2026, 1, 1).unwrap()).await,
        "Cannot write DateTime with Kind=Unspecified to PostgreSQL type 'timestamp with time zone', only UTC is supported.",
    );
    is(
        &error(|r| r.local = DateTime::utc_now()).await,
        "Cannot write DateTime with Kind=UTC to PostgreSQL type 'timestamp without time zone'",
    );
    is(
        &error(|r| {
            let day = DateTime::new(2026, 1, 1).unwrap();
            r.offset = DateTimeOffset::new_with_offset(day, TimeSpan::from_hms(5, 45, 0)).unwrap();
        })
        .await,
        "Cannot write DateTimeOffset with Offset=05:45:00",
    );
    assert_eq!(
        error(|r| r.short = Some("four".into())).await.sql_state(),
        Some(PostgresErrorCodes::STRING_DATA_RIGHT_TRUNCATION)
    );
    assert_eq!(
        error(|r| r.price = Some(decimal!(123456789))).await.sql_state(),
        Some(PostgresErrorCodes::NUMERIC_VALUE_OUT_OF_RANGE)
    );
    is(&error(|r| r.text = "a\0b".into()).await, "22021: invalid byte sequence");
    assert_eq!(db.rows.count_async().await?, 3);
    Ok(())
}

/// Values of `numeric`, against the server's own text.
#[tokio::test]
async fn decimals_are_exact() -> Result<()> {
    #[derive(Debug, Entity, Default)]
    struct Number {
        id: i32,
        value: Decimal,
    }
    #[derive(DbContext)]
    struct Numbers {
        context: DbContext,
        numbers: DbSet<Number>,
    }
    let Some(database) = TempDatabase::new() else { return Ok(()) };
    let db = Numbers::new(database.options())?;
    db.database().ensure_created_async().await?;
    let mut texts: Vec<String> = [
        "0",
        "0.00",
        "1",
        "-1",
        "10000",
        "100000000",
        "0.0001",
        "0.00001",
        "1.0",
        "1.10",
        "9999",
        "9999.9999",
        "12345.6789",
        "0.0000000000000000000000000001",
        "7.9228162514264337593543950335",
        "79228162514264337593543950335",
        "-79228162514264337593543950335",
        "10000000000000000000000000000",
        "0.10000000000000000000",
        "120000.0012",
    ]
    .map(str::to_owned)
    .to_vec();
    let mut random = rustnet_system::Random::with_seed(3);
    for _ in 0..500 {
        let mut part = || random.next() as u32 >> (random.next() % 31);
        let (lo, mid, hi) = (part(), part(), part());
        let scale = (part() % 29) as u8;
        texts.push(Decimal::from_parts(lo, mid, hi, scale % 2 == 1, scale)?.to_string());
    }
    let values: Vec<Decimal> = texts.iter().map(|t| t.parse().unwrap()).collect();
    db.numbers.add_range(values.iter().map(|v| Number { value: *v, ..Default::default() }))?;
    db.save_changes_async().await?;
    let raw = database.raw().await;
    let stored = raw.query("SELECT value::text FROM numbers ORDER BY id", &[]).await.unwrap();
    for (row, text) in stored.iter().zip(&texts) {
        assert_eq!(row.get::<_, &str>(0), text);
    }
    let read = db.numbers.as_no_tracking().order_by(|n| n.id).to_array_async().await?;
    assert_eq!(read.iter().map(|n| n.value.to_string()).collect::<Vec<_>>(), texts);

    // What a `Decimal` can't hold.
    database
        .execute(
            "TRUNCATE numbers RESTART IDENTITY; INSERT INTO numbers (value) VALUES
             (1.00000000000000000000000000000000001), (2.0000000000000000000000000000500001), (0.000000000000000000000000000000000000001),
             (1e20), (12e-6)",
        )
        .await;
    let read = db.numbers.as_no_tracking().order_by(|n| n.id).to_array_async().await?;
    let read: Vec<_> = read.iter().map(|n| n.value.to_string()).collect();
    assert_eq!(read[0], "1.0000000000000000000000000000");
    assert_eq!(read[1], "2.0000000000000000000000000001");
    assert_eq!(read[2].parse::<Decimal>().unwrap(), Decimal::ZERO);
    assert_eq!(read[3..], ["100000000000000000000", "0.000012"]);
    for value in ["1e30", "'NaN'", "79228162514264337593543950336"] {
        database.execute(&format!("TRUNCATE numbers; INSERT INTO numbers (value) VALUES ({value})")).await;
        let error = db.numbers.load_async().await.unwrap_err();
        assert!(error.message().contains("'Number.value'"), "{error}");
    }
    Ok(())
}

#[tokio::test]
async fn columns_of_other_types() -> Result<()> {
    #[derive(Debug, Entity, Default, Clone, PartialEq)]
    struct Mixed {
        id: i32,
        #[column(type_name = "jsonb")]
        json: String,
        #[column(type_name = "integer")]
        number: Option<i64>,
        #[column(type_name = "money")]
        money: Decimal,
        #[column(type_name = "numeric(5)")]
        whole: i32,
        #[column(type_name = "char(3)")]
        code: String,
        #[column(type_name = "date")]
        day: DateTime,
        #[column(type_name = "uuid")]
        text: String,
        #[column(type_name = "timestamptz(0)")]
        seconds: DateTime,
    }
    #[derive(DbContext)]
    struct Mixes {
        context: DbContext,
        rows: DbSet<Mixed>,
    }
    let Some(database) = TempDatabase::new() else { return Ok(()) };
    let db = Mixes::new(database.options())?;
    db.database().ensure_created_async().await?;
    let row = Mixed {
        json: "{\"a\": [1, 2]}".into(),
        number: Some(5),
        money: decimal!(-12.34),
        whole: 42,
        code: "ab".into(),
        day: DateTime::new(2026, 5, 6)?,
        text: "0f8fad5b-d9cb-469f-a165-708677289501".into(),
        seconds: DateTime::new(2026, 5, 6)?.specify_kind(DateTimeKind::Utc),
        ..Default::default()
    };
    for _ in 0..2 {
        // The second time, the types are remembered.
        db.rows.add(row.clone())?;
        db.save_changes_async().await?;
    }
    let read = db.rows.as_no_tracking().order_by(|r| r.id).to_array_async().await?;
    assert_eq!(read.iter().map(|r| r.id).collect::<Vec<_>>(), [1, 2]);
    let expected = Mixed { id: 1, code: "ab ".into(), ..row };
    assert_eq!(read[0], expected);
    assert_eq!(db.rows.count_where_async(|r| r.day.eq(expected.day)).await?, 2);

    database.execute("ALTER TABLE rows ALTER number TYPE text USING 'five'").await;
    NpgsqlConnection::clear_all_pools();
    let error = db.rows.load_async().await.unwrap_err();
    assert!(error.message().contains("'Mixed.number'"), "{error}");
    Ok(())
}
