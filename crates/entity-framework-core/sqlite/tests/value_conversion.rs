//! Enums and value converters, on every kind of database.

mod common;

use common::{databases, sqlite};
use rustnet_entity_framework_core::query::NonNullable;
use rustnet_entity_framework_core::value_conversion::{ConvertTo, ValueConverter};
use rustnet_entity_framework_core::*;
use rustnet_entity_framework_core_in_memory::InMemoryDbContextOptionsExtensions;
use rustnet_entity_framework_core_sqlite::*;
use rustnet_system::{DateTime, DateTimeOffset, Decimal, Exception, ExceptionKind, Guid, Random, Result, TimeSpan};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, PropertyValue)]
enum Status {
    #[default]
    Draft,
    Published,
    Archived = 7,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, PropertyValue)]
#[has_conversion(String)]
enum Color {
    #[default]
    Red,
    Green,
    Blue,
}

#[derive(Debug, Clone, Copy, PartialEq, PropertyValue)]
#[repr(i16)]
enum Level {
    Low = -5,
    High = 300,
}

/// A key type of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct AuthorId(i32);

impl PropertyValue for AuthorId {
    const DB_TYPE: DbType = DbType::Int32;
    fn to_db_value(&self) -> DbValue {
        DbValue::Int32(self.0)
    }
    fn from_db_value(value: &DbValue) -> Result<Self> {
        i32::from_db_value(value).map(Self)
    }
}
impl NonNullable for AuthorId {}

#[derive(Debug, Entity, Default)]
struct Author {
    id: AuthorId,
    name: String,
    books: Collection<Book>,
}

/// The key is a `Guid` in the application and a text in the database.
#[derive(Debug, Entity, Default)]
struct Book {
    id: Guid,
    title: String,
    status: Status,
    status_text: Status,
    previous: Option<Status>,
    color: Color,
    is_active: bool,
    is_checked: Option<bool>,
    author_id: Option<AuthorId>,
    author: Reference<Author>,
    pages: Collection<Page>,
}

#[derive(Debug, Entity, Default)]
struct Page {
    id: i32,
    book_id: Guid,
    number: i32,
    book: Reference<Book>,
}

#[derive(DbContext)]
struct Library {
    context: DbContext,
    authors: DbSet<Author>,
    books: DbSet<Book>,
    pages: DbSet<Page>,
}

impl Library {
    fn on_model_creating(model: &mut ModelBuilder) -> Result<()> {
        let yes_or_no = ValueConverter::bool_to_two_values("N".to_owned(), "Y".to_owned());
        model.entity_with::<Book>(|book| {
            book.property(|b| b.id).has_conversion::<String>();
            book.property(|b| b.status_text).has_conversion::<String>().has_max_length(20);
            book.property(|b| b.previous).has_conversion::<String>();
            book.property(|b| b.is_active).has_converter(&yes_or_no);
            book.property(|b| b.is_checked).has_converter(&yes_or_no);
        });
        Ok(())
    }
}

async fn fill(db: &Library) -> Result<Vec<Guid>> {
    let author = db.authors.add(Author { name: "Ann".into(), ..Default::default() })?.entity();
    db.save_changes_async().await?;
    assert_eq!(author.read().id, AuthorId(1));
    let book = |title: &str, status, previous, color, is_active, is_checked| Book {
        title: title.into(),
        status,
        status_text: status,
        previous,
        color,
        is_active,
        is_checked,
        ..Default::default()
    };
    let mut ids = Vec::new();
    for mut book in [
        book("a", Status::Draft, None, Color::Red, true, None),
        book("b", Status::Published, Some(Status::Draft), Color::Green, false, Some(true)),
        book("c", Status::Archived, Some(Status::Published), Color::Blue, true, Some(false)),
    ] {
        if book.title != "a" {
            book.author_id = Some(AuthorId(1));
        }
        book.pages = [1, 2].map(|number| Page { number, ..Default::default() }).into();
        ids.push(db.books.add(book)?.entity());
    }
    db.save_changes_async().await?;
    let ids: Vec<_> = ids.iter().map(|b| b.read().id).collect();
    assert!(ids.iter().all(|id| *id != Guid::default()));
    Ok(ids)
}

/// The titles of the books that a query returns, in order.
async fn titles(query: Queryable<Book>) -> Result<String> {
    Ok(query.order_by(|b| b.title).select(|b| b.title).to_array_async().await?.concat())
}

#[tokio::test]
async fn columns_have_the_stored_values() -> Result<()> {
    let database = sqlite::<Library>().await?;
    let ids = fill(&database.context()).await?;
    let common::Kind::Sqlite(file) = &database.kind else { unreachable!() };
    let read = |sql: &str| {
        let raw = file.raw();
        let mut statement = raw.prepare(sql).unwrap();
        let columns = statement.column_count();
        let rows = statement.query_map([], |row| {
            let value = |i| match row.get(i).unwrap() {
                rusqlite::types::Value::Null => "null".to_owned(),
                rusqlite::types::Value::Integer(v) => v.to_string(),
                rusqlite::types::Value::Text(v) => format!("'{v}'"),
                other => format!("{other:?}"),
            };
            Ok((0..columns).map(value).collect::<Vec<_>>().join(" "))
        });
        rows.unwrap().collect::<rusqlite::Result<Vec<_>>>().unwrap()
    };
    let rows = read("SELECT status, status_text, previous, color, is_active, is_checked FROM books ORDER BY title");
    let expected = [
        "0 'Draft' null 'Red' 'Y' null",
        "1 'Published' 'Draft' 'Green' 'N' 'Y'",
        "7 'Archived' 'Published' 'Blue' 'Y' 'N'",
    ];
    assert_eq!(rows, expected);
    assert_eq!(read("SELECT DISTINCT id = lower(id), length(id) FROM books"), ["1 36"]);
    assert_eq!(read("SELECT COUNT(*) FROM pages JOIN books ON books.id = pages.book_id"), ["6"]);
    let types = read("SELECT name, type FROM pragma_table_info('books') WHERE name LIKE 's%' OR name = 'id'");
    assert_eq!(types, ["'id' 'TEXT'", "'status' 'INTEGER'", "'status_text' 'TEXT'"]);
    assert_eq!(read("SELECT type FROM pragma_table_info('pages') WHERE name = 'book_id'"), ["'TEXT'"]);
    assert_eq!(ids.len(), 3);
    Ok(())
}

#[tokio::test]
async fn saves_and_reads() -> Result<()> {
    for database in databases::<Library>().await? {
        let ids = fill(&database.context()).await?;
        let db = database.context();
        let book = db.books.find_async(ids[1]).await?.unwrap();
        {
            let book = book.read();
            assert_eq!((book.id, book.status, book.status_text), (ids[1], Status::Published, Status::Published));
            assert_eq!((book.previous, book.color), (Some(Status::Draft), Color::Green));
            assert_eq!((book.is_active, book.is_checked, book.author_id), (false, Some(true), Some(AuthorId(1))));
        }
        // Found by the values of the property, without a query.
        database.lines.sql();
        assert!(Tracked::ptr_eq(&book, &db.books.find_async(ids[1]).await?.unwrap()));
        assert_eq!(db.save_changes_async().await?, 0);
        assert!(database.lines.sql().is_empty());

        {
            let mut book = book.write();
            (book.status_text, book.previous, book.is_active) = (Status::Archived, None, true);
        }
        assert_eq!(db.save_changes_async().await?, 1);
        assert_eq!(db.save_changes_async().await?, 0);
        let entry = db.context().entry(&book)?;
        let stored = entry.get_database_values_async().await?.unwrap();
        assert_eq!(stored.get(|b| b.status_text)?, Status::Archived);
        assert_eq!(stored.get(|b| b.previous)?, None);
        assert_eq!(stored.get(|b| b.id)?, ids[1]);

        let other = database.context();
        other.books.where_(|b| b.id.eq(ids[1])).single_async().await?.write().color = Color::Blue;
        other.save_changes_async().await?;
        entry.reload_async().await?;
        assert_eq!(book.read().color, Color::Blue);

        db.books.remove(&book)?;
        db.save_changes_async().await?;
        assert_eq!(database.context().books.count_async().await?, 2);
        // The database deletes the pages, which only the one in memory can't.
        let pages = if database.is_in_memory() { 6 } else { 4 };
        assert_eq!(database.context().pages.count_async().await?, pages);
    }
    Ok(())
}

#[tokio::test]
async fn an_attached_entity_only_needs_the_values_that_are_written() -> Result<()> {
    #[derive(Debug, Entity, Default)]
    struct Row {
        id: i32,
        name: String,
        /// Its default can't be stored.
        code: String,
    }
    #[derive(DbContext)]
    struct Rows {
        context: DbContext,
        rows: DbSet<Row>,
    }
    impl Rows {
        fn on_model_creating(model: &mut ModelBuilder) -> Result<()> {
            model.entity::<Row>().property(|r| r.code).has_converter(ValueConverter::<String, i32>::try_new(
                |code| code.parse().map_err(|_| Exception::format("not a code")),
                |number| Ok(number.to_string()),
            ));
            Ok(())
        }
    }
    for database in databases::<Rows>().await? {
        let db = database.context();
        let error = db.rows.add(Row { id: 1, ..Default::default() })?;
        let failure = db.save_changes_async().await.unwrap_err();
        assert!(failure.message().contains("'Row.code'"), "{failure}");
        assert_eq!(failure.inner_exception().unwrap().message(), "not a code");
        error.entity().write().code = "12".into();
        assert_eq!(db.save_changes_async().await?, 1);

        let db = database.context();
        let row = db.context().attach(Row { id: 1, name: "new".into(), ..Default::default() })?;
        row.property(|r| r.name).set_is_modified(true)?;
        assert_eq!(db.save_changes_async().await?, 1);
        let db = database.context();
        let row = db.rows.single_async().await?;
        assert_eq!((&*row.read().name, &*row.read().code), ("new", "12"));
        let db = database.context();
        db.rows.remove(Row { id: 1, ..Default::default() })?;
        assert_eq!(db.save_changes_async().await?, 1);
    }
    Ok(())
}

#[tokio::test]
async fn relationships_use_the_converter_of_the_key() -> Result<()> {
    for database in databases::<Library>().await? {
        let ids = fill(&database.context()).await?;
        let db = database.context();
        let books = db.books.include(|b| b.pages).include(|b| b.author).order_by(|b| b.title).to_list_async().await?;
        for book in &books {
            let book = book.read();
            assert_eq!(book.pages.iter().count(), 2);
            assert_eq!(book.author.get().is_some(), book.title != "a");
        }
        let page = db.pages.where_(|p| p.book_id.eq(ids[2])).order_by(|p| p.number).first_async().await?;
        page.write().book_id = ids[0];
        db.save_changes_async().await?;
        let counts = database.context();
        let counts = counts
            .books
            .join(&counts.pages, |b| b.id, |p| p.book_id, |b, p| (b.title, p.number))
            .group_by(|(title, _)| title)
            .order_by(|g| g.key)
            .select(|g| (g.key, g.count()))
            .to_array_async()
            .await?;
        assert_eq!(counts, [("a".to_owned(), 3), ("b".to_owned(), 2), ("c".to_owned(), 1)]);
        let untracked = database.context();
        let authors = untracked.authors.as_no_tracking().include(|a| a.books).then_include(|b| b.pages);
        let author = authors.single_async().await?;
        assert_eq!(author.books.iter().map(|b| b.read().pages.iter().count()).sum::<usize>(), 3);
    }
    Ok(())
}

#[tokio::test]
async fn conditions() -> Result<()> {
    for database in databases::<Library>().await? {
        let ids = fill(&database.context()).await?;
        let db = database.context();
        let books = db.books.as_queryable();
        macro_rules! check {
            ($($condition:expr => $expected:expr;)*) => {$(
                let condition = $condition;
                assert_eq!(titles(books.where_(condition)).await?, $expected, "{}", stringify!($condition));
                let rest: String = ["a", "b", "c"].into_iter().filter(|t| !$expected.contains(*t)).collect();
                assert_eq!(titles(books.where_(|b| !$condition(b))).await?, rest, "!{}", stringify!($condition));
            )*};
        }
        type Columns = <Book as Entity>::Properties;
        check! {
            |b: Columns| b.id.eq(ids[1]) => "b";
            |b: Columns| b.id.is_in(&ids[1..]) => "bc";
            |b: Columns| b.status.eq(Status::Published) => "b";
            |b: Columns| b.status.gt(Status::Draft) => "bc";
            |b: Columns| b.status_text.eq(Status::Published) => "b";
            |b: Columns| b.status_text.ne(Status::Published) => "ac";
            // By name: Archived, Draft, Published
            |b: Columns| b.status_text.lt(Status::Published) => "ac";
            |b: Columns| b.status_text.is_in([Status::Draft, Status::Archived]) => "ac";
            |b: Columns| b.previous.eq(None) => "a";
            |b: Columns| b.previous.has_value() => "bc";
            |b: Columns| b.previous.eq(Status::Draft) => "b";
            |b: Columns| b.previous.ne(Status::Draft) => "ac";
            |b: Columns| b.previous.is_in([None, Some(Status::Draft)]) => "ab";
            |b: Columns| b.previous.get_value_or_default(Status::Archived).eq(Status::Archived) => "a";
            |b: Columns| b.previous.eq(b.status_text) => "";
            |b: Columns| b.color.eq(Color::Green) => "b";
            |b: Columns| Expression::<Book, Status>::condition(b.status.eq(Status::Draft), Status::Archived, b.status_text)
                .eq(Status::Archived) => "ac";
            |b: Columns| b.is_active => "ac";
            |b: Columns| b.is_active.eq(false) => "b";
            |b: Columns| b.is_active & b.status.eq(Status::Draft) => "a";
            |b: Columns| b.is_active | b.status.eq(Status::Published) => "abc";
            |b: Columns| b.is_active.eq(b.status.eq(Status::Draft)) => "ab";
            |b: Columns| b.is_active.ne(b.is_checked) => "abc";
            |b: Columns| b.is_checked.eq(true) => "b";
            |b: Columns| b.is_checked.eq(None) => "a";
            |b: Columns| b.is_checked.eq(b.status.eq(Status::Draft)) => "c";
            |b: Columns| b.is_checked.get_value_or_default(true) => "ab";
            |b: Columns| Expression::<Book, bool>::condition(b.is_active, b.status.gt(Status::Draft), b.is_active)
                => "c";
        }
        assert!(books.all_async(|b| b.is_active | b.is_checked.eq(true)).await?);
        assert_eq!(books.count_where_async(|b| b.is_active).await?, 2);
    }
    Ok(())
}

#[tokio::test]
async fn projections_and_groups() -> Result<()> {
    #[derive(Debug, PartialEq, Projection)]
    struct Summary {
        status: Status,
        previous: Option<Status>,
        is_active: bool,
    }
    for database in databases::<Library>().await? {
        let ids = fill(&database.context()).await?;
        let db = database.context();
        let sorted = db.books.order_by(|b| b.title);
        let values = sorted.select(|b| (b.id, b.status_text, b.previous, b.is_active, b.is_checked));
        let (yes, no) = (Some(true), Some(false));
        let expected = vec![
            (ids[0], Status::Draft, None, true, None),
            (ids[1], Status::Published, Some(Status::Draft), false, yes),
            (ids[2], Status::Archived, Some(Status::Published), true, no),
        ];
        assert_eq!(values.to_array_async().await?, expected);
        let mut stream = values.as_async_enumerable();
        for expected in &expected {
            assert_eq!(stream.next_async().await.unwrap()?, *expected);
        }
        drop(stream);
        // What follows a projection still knows how the columns are stored.
        let filtered = values.where_(|(_, status, previous, is_active, _)| {
            is_active & (status.eq(Status::Archived) | previous.has_value())
        });
        assert_eq!(filtered.select(|(id, ..)| id).to_array_async().await?, [ids[2]]);

        let summaries = sorted.select(|b| SummaryProjection {
            status: b.previous.get_value_or_default(b.status_text),
            previous: Expression::<Book, Option<Status>>::condition(b.is_active, None, b.previous),
            is_active: !b.is_active,
        });
        let summary = |status, previous, is_active| Summary { status, previous, is_active };
        let expected = [
            summary(Status::Draft, None, false),
            summary(Status::Draft, Some(Status::Draft), true),
            summary(Status::Published, None, false),
        ];
        assert_eq!(summaries.to_array_async().await?, expected);

        let groups = db
            .books
            .group_by(|b| b.is_active)
            .order_by(|g| g.key)
            .select(|g| (g.key, g.min(|b| b.status_text), g.max(|b| b.previous), g.count_where(|b| b.is_active)));
        let expected =
            [(false, Status::Published, Some(Status::Draft), 0), (true, Status::Archived, Some(Status::Published), 2)];
        assert_eq!(groups.to_array_async().await?, expected);
        assert_eq!(db.books.max_async(|b| b.status_text).await?, Status::Published);
        assert_eq!(db.books.min_async(|b| b.previous).await?, Some(Status::Draft));
        assert_eq!(db.books.max_async(|b| b.status).await?, Status::Archived);
        assert_eq!(db.books.where_(|b| b.title.eq("x")).max_async(|b| b.previous).await?, None);
        assert_eq!(db.books.select(|b| b.is_active).distinct().count_async().await?, 2);
        let values = db.books.select(|b| b.status_text).distinct().order_by(|s| s).to_array_async().await?;
        assert_eq!(values, [Status::Archived, Status::Draft, Status::Published]);

        let pairs = db
            .books
            .left_join(
                &db.books,
                |b| b.previous,
                |c| c.status_text.to_nullable(),
                |b, c| (b.title, c.map(|c| c.status_text), c.map(|c| c.is_active), c),
            )
            .order_by(|(title, ..)| title);
        let pairs = pairs.as_no_tracking().to_array_async().await?;
        let pairs: Vec<_> = pairs.into_iter().map(|(t, s, a, c)| (t, s, a, c.map(|c| c.id))).collect();
        let expected = [
            ("a".to_owned(), None, None, None),
            ("b".to_owned(), Some(Status::Draft), Some(true), Some(ids[0])),
            ("c".to_owned(), Some(Status::Published), Some(false), Some(ids[1])),
        ];
        assert_eq!(pairs, expected);
    }
    Ok(())
}

#[tokio::test]
async fn bulk_updates() -> Result<()> {
    for database in databases::<Library>().await? {
        let ids = fill(&database.context()).await?;
        let db = database.context();
        let active = db.books.where_(|b| b.is_active);
        let update = active.execute_update_async(|s| {
            s.set_property(|b| b.status_text, Status::Published)
                .set_property_with(|b| b.previous, |b| b.status_text)
                .set_property_with(|b| b.is_active, |b| b.status.eq(Status::Archived))
                .set_property_with(|b| b.is_checked, |b| b.is_active)
                .set_property_with(
                    |b| b.color,
                    |b| Expression::condition(b.is_checked.has_value(), Color::Green, b.color),
                )
        });
        assert_eq!(update.await?, 2);
        let read =
            db.books.order_by(|b| b.title).select(|b| (b.status_text, b.previous, b.is_active, b.is_checked, b.color));
        let expected = [
            (Status::Published, Some(Status::Draft), false, Some(true), Color::Red),
            (Status::Published, Some(Status::Draft), false, Some(true), Color::Green),
            (Status::Published, Some(Status::Archived), true, Some(true), Color::Green),
        ];
        assert_eq!(read.to_array_async().await?, expected);
        let update = db.books.execute_update_async(|s| s.set_property(|b| b.previous, None));
        assert_eq!(update.await?, 3);
        assert_eq!(db.pages.where_(|p| p.book_id.ne(ids[0])).execute_delete_async().await?, 4);
        assert_eq!(db.pages.count_async().await?, 2);
        let joined = db.pages.join(&db.books, |p| p.book_id, |b| b.id, |p, b| (p, b));
        let update = joined.execute_update_async(|s| s.set_property_with(|(_, b)| b.previous, |(_, b)| b.status_text));
        assert_eq!(update.await?, 1);
        let changed = db.books.where_(|b| b.previous.eq(Status::Published));
        assert_eq!(changed.select(|b| b.id).to_array_async().await?, [ids[0]]);
    }
    Ok(())
}

#[tokio::test]
async fn what_the_database_cannot_do_is_an_error() -> Result<()> {
    #[derive(Entity, Default)]
    struct Row {
        id: i32,
        count: i32,
        count_text: i32,
        name: String,
        flag: Status,
        other_flag: Status,
    }
    #[derive(DbContext)]
    struct Rows {
        context: DbContext,
        rows: DbSet<Row>,
    }
    impl Rows {
        fn on_model_creating(model: &mut ModelBuilder) -> Result<()> {
            model.entity_with::<Row>(|row| {
                row.property(|r| r.count_text).has_conversion::<String>();
                row.property(|r| r.name).has_conversion_with(
                    |name| name.chars().rev().collect::<String>(),
                    |name| Ok(name.chars().rev().collect()),
                );
                row.property(|r| r.flag).has_conversion::<String>();
                row.property(|r| r.other_flag).has_conversion::<i64>();
            });
            Ok(())
        }
    }
    for database in databases::<Rows>().await? {
        let db = database.context();
        db.rows.add(Row { count: 3, count_text: 3, name: "abc".into(), ..Default::default() })?;
        db.save_changes_async().await?;
        assert!(db.rows.any_async(|r| r.count_text.eq(3) & r.name.eq("abc")).await?);
        macro_rules! check {
            ($($condition:expr => $message:expr;)*) => {$(
                let error = db.rows.any_async($condition).await.unwrap_err();
                assert!(error.is(&ExceptionKind::InvalidOperationException));
                assert!(error.message().contains($message), "{error}");
            )*};
        }
        check! {
            |r| (r.count_text + 1).eq(4) => "'Row.count_text' is stored with a value converter";
            |r| r.count.eq(r.count_text) => "'Row.count_text'";
            |r| r.name.contains("b") => "'Row.name'";
            |r| r.count_text.cast::<i64>().eq(3) => "'Row.count_text'";
            |r| r.flag.eq(r.other_flag) => "'Row.flag' and 'Row.other_flag' are stored with different";
            |r| Expression::<Row, i32>::condition(r.count.gt(1), r.count, r.count_text).eq(3) => "'Row.count_text'";
        }
        let error = db.rows.sum_async(|r| r.count_text).await.unwrap_err();
        assert!(error.message().contains("'Row.count_text'"), "{error}");
        let error = db.rows.execute_update_async(|s| s.set_property_with(|r| r.count_text, |r| r.count)).await;
        assert!(error.unwrap_err().message().contains("'Row.count_text'"));
        let error = db.rows.execute_update_async(|s| s.set_property_with(|r| r.count, |r| r.count_text)).await;
        assert!(error.unwrap_err().message().contains("'Row.count_text'"));
        // The context can still be used.
        assert_eq!(db.rows.count_async().await?, 1);
    }
    Ok(())
}

#[derive(Debug, Entity, Default)]
struct Task {
    id: i32,
    /// The database gives new rows another status than 0.
    status: Status,
    status_text: Status,
    color: Color,
    is_open: bool,
}

#[derive(DbContext)]
struct Tasks {
    context: DbContext,
    tasks: DbSet<Task>,
}

impl Tasks {
    fn on_model_creating(model: &mut ModelBuilder) -> Result<()> {
        model.entity_with::<Task>(|task| {
            task.property(|t| t.status).has_default_value(Status::Published);
            task.property(|t| t.status_text).has_conversion::<String>().has_default_value(Status::Published);
            task.property(|t| t.color).has_default_value(Color::Blue);
            task.property(|t| t.is_open).has_conversion::<i32>().has_default_value(true);
        });
        Ok(())
    }
}

#[tokio::test]
async fn default_values() -> Result<()> {
    for database in databases::<Tasks>().await? {
        let db = database.context();
        let first = db.tasks.add(Task { is_open: true, ..Default::default() })?.entity();
        let other =
            Task { status: Status::Archived, status_text: Status::Archived, color: Color::Green, ..Default::default() };
        let second = db.tasks.add(other)?.entity();
        db.save_changes_async().await?;
        let values = |t: &Tracked<Task>| {
            let t = t.read();
            (t.status, t.status_text, t.color, t.is_open)
        };
        let expected = [
            (Status::Published, Status::Published, Color::Blue, true),
            (Status::Archived, Status::Archived, Color::Green, false),
        ];
        assert_eq!([values(&first), values(&second)], expected);
        let stored = database.context();
        let stored = stored.tasks.order_by(|t| t.id).to_array_async().await?;
        assert_eq!(stored.iter().map(values).collect::<Vec<_>>(), expected);
        assert_eq!(db.save_changes_async().await?, 0);
    }
    Ok(())
}

#[tokio::test]
async fn generated_keys_and_concurrency_tokens() -> Result<()> {
    #[derive(Debug, Entity, Default)]
    struct Parent {
        /// Generated by the database as a wider number.
        id: i32,
        #[concurrency_check]
        status: Status,
        children: Collection<Child>,
    }
    #[derive(Debug, Entity, Default)]
    struct Child {
        id: i32,
        parent_id: i32,
        parent: Reference<Parent>,
    }
    #[derive(DbContext)]
    struct Family {
        context: DbContext,
        parents: DbSet<Parent>,
        children: DbSet<Child>,
    }
    impl Family {
        fn on_model_creating(model: &mut ModelBuilder) -> Result<()> {
            // One that shows whether both directions are used.
            model
                .entity::<Parent>()
                .property(|p| p.id)
                .has_conversion_with(|id| i64::from(*id) + 1000, |id| Ok((id - 1000) as i32));
            model.entity::<Parent>().property(|p| p.status).has_conversion::<String>();
            Ok(())
        }
    }
    for database in databases::<Family>().await? {
        let db = database.context();
        let mut added = Vec::new();
        for _ in 0..3 {
            let children = [Child::default(), Child::default()].into();
            added.push(db.parents.add(Parent { children, ..Default::default() })?.entity());
        }
        db.save_changes_async().await?;
        // The database counts from 1.
        for (index, parent) in added.iter().enumerate() {
            let parent = parent.read();
            assert_eq!(parent.id, index as i32 - 999);
            assert!(parent.children.iter().all(|c| c.read().parent_id == parent.id));
        }
        let db = database.context();
        let stored = db.children.order_by(|c| c.id).select(|c| c.parent_id).to_array_async().await?;
        assert_eq!(stored.iter().filter(|id| **id == -998).count(), 2);

        let parent = db.parents.find_async(-999).await?.unwrap();
        let other = database.context();
        other.parents.find_async(-999).await?.unwrap().write().status = Status::Published;
        other.save_changes_async().await?;
        parent.write().status = Status::Archived;
        let error = db.save_changes_async().await.unwrap_err();
        assert!(error.is(&ExceptionKind::DbUpdateConcurrencyException), "{error}");
        let entry = db.context().entry(&parent)?;
        entry.set_original_values(&entry.get_database_values_async().await?.unwrap())?;
        assert_eq!(db.save_changes_async().await?, 1);

        // Replaces the row, without a delete and an insert.
        db.parents.remove(&parent)?;
        let children = db.children.where_(|c| c.parent_id.eq(-999));
        for child in &children.to_list_async().await? {
            db.children.remove(child)?;
        }
        db.save_changes_async().await?;
        assert_eq!(db.parents.count_async().await?, 2);
    }
    Ok(())
}

/// The database in memory doesn't know SQL, so it keeps what the entity has.
#[tokio::test]
async fn generated_values() -> Result<()> {
    #[derive(Debug, Entity, Default)]
    struct Row {
        id: i32,
        status: Status,
        stamp: Option<TimeSpan>,
        small: i32,
        maybe: Option<i32>,
    }
    #[derive(DbContext)]
    struct Rows {
        context: DbContext,
        rows: DbSet<Row>,
    }
    impl Rows {
        fn on_model_creating(model: &mut ModelBuilder) -> Result<()> {
            model.entity_with::<Row>(|row| {
                row.property(|r| r.status).has_conversion::<String>().has_default_value_sql("'Published'");
                row.property(|r| r.stamp).has_conversion::<i64>().value_generated_on_add_or_update();
                row.property(|r| r.small).has_conversion::<u8>();
                row.property(|r| r.maybe).has_conversion::<u8>();
            });
            Ok(())
        }
    }
    for database in databases::<Rows>().await? {
        let db = database.context();
        let stamp = Some(TimeSpan::from_ticks(5));
        let row = db.rows.add(Row { stamp, small: 3, ..Default::default() })?.entity();
        db.save_changes_async().await?;
        let expected = if database.is_in_memory() { (Status::Draft, stamp) } else { (Status::Published, None) };
        assert_eq!((row.read().status, row.read().stamp), expected);
        assert_eq!(database.context().rows.select(|r| (r.status, r.stamp)).single_async().await?, expected);

        // Values that a `u8` can't hold.
        let rows = &db.rows;
        assert!(!rows.any_async(|r| r.small.eq(1000)).await?);
        assert!(rows.any_async(|r| r.small.ne(-1) & r.small.is_in([3, 1000])).await?);
        assert!(!rows.any_async(|r| r.small.is_in([1000])).await?);
        let maybe = |value: i32| move |r: <Row as Entity>::Properties| r.maybe.get_value_or_default(value).eq(1000);
        assert!(!rows.any_async(maybe(0)).await?);
        // It would be equal.
        assert!(rows.any_async(maybe(1000)).await.is_err());
        assert!(rows.any_async(|r| r.small.lt(1000)).await.unwrap_err().message().contains("'Row.small'"));
    }
    Ok(())
}

/// Converters only get values that the application or the database has.
#[tokio::test]
async fn converters_that_do_not_know_every_value() -> Result<()> {
    #[derive(Debug, Entity, Default)]
    struct Row {
        id: i32,
        code: String,
    }
    #[derive(Debug, Entity, Default)]
    struct Small {
        id: i32,
    }
    #[derive(DbContext)]
    struct Rows {
        context: DbContext,
        rows: DbSet<Row>,
        smalls: DbSet<Small>,
    }
    impl Rows {
        fn on_model_creating(model: &mut ModelBuilder) -> Result<()> {
            model.entity_with::<Row>(|row| {
                // Panics for a placeholder.
                row.property(|r| r.id).has_conversion_with(
                    |id| if *id < -1000 { panic!("{id}") } else { *id + 1000 },
                    |id| Ok(id - 1000),
                );
                row.property(|r| r.code)
                    .has_conversion_with(|code| i32::from(code.as_bytes()[0]), |c| Ok(char::from(c as u8).into()));
            });
            model.entity::<Small>().property(|s| s.id).has_conversion::<u8>();
            Ok(())
        }
    }
    for database in databases::<Rows>().await? {
        let db = database.context();
        let row = db.rows.add(Row { code: "x".into(), ..Default::default() })?.entity();
        db.save_changes_async().await?;
        assert_eq!(row.read().id, -999);
        row.write().code = "y".into();
        db.save_changes_async().await?;
        assert_eq!(database.context().rows.find_async(-999).await?.unwrap().read().code, "y");

        // No row can have the key.
        db.smalls.add(Small { id: 44 })?;
        db.save_changes_async().await?;
        assert!(db.smalls.find_async(300).await?.is_none());
        assert!(database.context().smalls.find_async(44).await?.is_some());
        let impossible = db.context().attach(Small { id: 1000 })?;
        assert!(impossible.get_database_values_async().await?.is_none());
    }
    Ok(())
}

/// The placeholder of a key that the database generates doesn't have to fit.
#[tokio::test]
async fn new_principals_of_stored_entities() -> Result<()> {
    #[derive(Debug, Entity, Default)]
    struct Parent {
        id: u64,
        children: Collection<Child>,
    }
    #[derive(Debug, Entity, Default)]
    struct Child {
        id: i32,
        parent_id: u64,
        parent: Reference<Parent>,
    }
    #[derive(DbContext)]
    struct Family {
        context: DbContext,
        parents: DbSet<Parent>,
        children: DbSet<Child>,
    }
    impl Family {
        fn on_model_creating(model: &mut ModelBuilder) -> Result<()> {
            model.entity::<Parent>().property(|p| p.id).has_conversion::<i64>();
            Ok(())
        }
    }
    for database in databases::<Family>().await? {
        let db = database.context();
        db.parents.add(Parent { children: [Child::default()].into(), ..Default::default() })?;
        db.save_changes_async().await?;
        let db = database.context();
        let child = db.children.single_async().await?;
        let parent = db.parents.add(Parent::default())?.entity();
        child.write().parent = (&parent).into();
        db.save_changes_async().await?;
        assert_eq!((parent.read().id, child.read().parent_id), (2, 2));
        assert_eq!(database.context().children.where_(|c| c.parent_id.eq(2)).count_async().await?, 1);
    }
    Ok(())
}

#[tokio::test]
async fn enum_keys_are_not_generated() -> Result<()> {
    #[derive(Debug, Entity)]
    struct StatusName {
        id: Status,
        name: String,
    }
    #[derive(DbContext)]
    struct Names {
        context: DbContext,
        names: DbSet<StatusName>,
    }
    for database in databases::<Names>().await? {
        let db = database.context();
        for id in [Status::Draft, Status::Published, Status::Archived] {
            db.names.add(StatusName { id, name: format!("{id:?}") })?;
        }
        db.save_changes_async().await?;
        let db = database.context();
        let name = db.names.find_async(Status::Draft).await?.unwrap();
        assert_eq!(name.read().name, "Draft");
        assert_eq!(db.names.count_async().await?, 3);
    }
    Ok(())
}

#[tokio::test]
async fn stored_values_that_no_variant_has() -> Result<()> {
    let database = sqlite::<Library>().await?;
    fill(&database.context()).await?;
    let db = database.context();
    let set = |sql: &'static str| {
        let facade = db.context().database();
        async move { facade.execute_sql_raw_async(sql, Vec::<DbValue>::new()).await }
    };
    // As in .NET: any case, numbers, and nothing for 0.
    set("UPDATE books SET status_text = CASE title WHEN 'a' THEN 'publishED' WHEN 'b' THEN '7' ELSE '' END").await?;
    let values = db.books.order_by(|b| b.title).select(|b| b.status_text).to_array_async().await?;
    assert_eq!(values, [Status::Published, Status::Archived, Status::Draft]);

    set("UPDATE books SET status_text = 'Lost' WHERE title = 'a'").await?;
    let error = db.books.to_list_async().await.unwrap_err();
    assert!(error.message().contains("'Book.status_text'"), "{error}");
    let expected = "Cannot convert string value 'Lost' from the database to any value in the mapped 'Status' enum.";
    assert_eq!(error.inner_exception().unwrap().message(), expected);
    set("UPDATE books SET status_text = 'Draft', status = 5").await?;
    let error = db.books.to_list_async().await.unwrap_err();
    assert!(error.message().contains("'Book.status'"), "{error}");
    Ok(())
}

/// They mean a variant, so reading them isn't a change.
#[tokio::test]
async fn other_texts_for_a_variant() -> Result<()> {
    let database = sqlite::<Library>().await?;
    fill(&database.context()).await?;
    let db = database.context();
    let update = "UPDATE books SET color = CASE title WHEN 'a' THEN 'red' WHEN 'b' THEN '1' ELSE '' END";
    db.context().database().execute_sql_raw_async(update, ()).await?;
    let books = db.books.order_by(|b| b.title).to_list_async().await?;
    assert_eq!([0, 1, 2].map(|i| books[i].read().color), [Color::Red, Color::Green, Color::Red]);
    assert_eq!(db.save_changes_async().await?, 0);
    books[0].write().color = Color::Blue;
    assert_eq!(db.save_changes_async().await?, 1);
    Ok(())
}

/// The key is generated, also if it is stored in another way.
#[tokio::test]
async fn guids_as_bytes_with_a_default() -> Result<()> {
    #[derive(Debug, Entity, Default)]
    struct Row {
        id: Guid,
    }
    #[derive(DbContext)]
    struct Rows {
        context: DbContext,
        rows: DbSet<Row>,
    }
    impl Rows {
        fn on_model_creating(model: &mut ModelBuilder) -> Result<()> {
            let sql = "(randomblob(16))";
            model.entity::<Row>().property(|r| r.id).has_conversion::<Vec<u8>>().has_default_value_sql(sql);
            Ok(())
        }
    }
    // Not on PostgreSQL, because of the SQL.
    for options in [None, Some(sqlite::<Rows>().await?)] {
        let in_memory = DbContextOptionsBuilder::new().use_in_memory_database("guids_as_bytes").options();
        let db = options.as_ref().map_or_else(|| Rows::from_options(in_memory), |d| Ok(d.context()))?;
        let row = db.rows.add(Row::default())?.entity();
        db.save_changes_async().await?;
        let id = row.read().id;
        assert_ne!(id, Guid::default());
        assert_eq!(db.rows.where_(|r| r.id.eq(id)).count_async().await?, 1);
    }
    Ok(())
}

#[tokio::test]
async fn raw_sql_has_the_stored_values() -> Result<()> {
    for database in databases::<Library>().await? {
        if database.is_in_memory() {
            continue;
        }
        fill(&database.context()).await?;
        let db = database.context();
        let (color, status) = (Color::Green, Status::Published);
        let green = db.books.from_sql(sql!("SELECT * FROM books WHERE color = {color} AND status = {status}"));
        assert_eq!(titles(green.where_(|b| b.status_text.eq(status))).await?, "b");
        let book = green.single_async().await?;
        assert_eq!((book.read().status_text, book.read().is_checked), (status, Some(true)));
        let values = db.context().database().sql_query::<Status>(sql!("SELECT status AS value FROM books"));
        assert_eq!(values.where_(|s| s.eq(status)).count_async().await?, 1);
    }
    Ok(())
}

/// Every conversion that `has_conversion` knows, with the text of .NET.
#[tokio::test]
async fn built_in_conversions() -> Result<()> {
    #[derive(Debug, Clone, PartialEq, Entity)]
    struct Values {
        id: i32,
        number: i64,
        small: u8,
        float: f64,
        decimal: Decimal,
        flag: bool,
        flag_number: Option<bool>,
        guid: Guid,
        text: String,
        bytes: Vec<u8>,
        date: DateTime,
        date_number: DateTime,
        offset: DateTimeOffset,
        offset_number: DateTimeOffset,
        span: TimeSpan,
        span_number: Option<TimeSpan>,
        level: Level,
        level_number: Level,
    }
    #[derive(DbContext)]
    struct All {
        context: DbContext,
        values: DbSet<Values>,
    }
    impl All {
        fn on_model_creating(model: &mut ModelBuilder) -> Result<()> {
            model.entity_with::<Values>(|v| {
                v.property(|v| v.number).has_conversion::<String>();
                v.property(|v| v.small).has_conversion::<i32>();
                v.property(|v| v.float).has_conversion::<String>();
                v.property(|v| v.decimal).has_conversion::<String>();
                v.property(|v| v.flag).has_conversion::<String>();
                v.property(|v| v.flag_number).has_conversion::<i32>();
                v.property(|v| v.guid).has_conversion::<Vec<u8>>();
                v.property(|v| v.text).has_conversion::<Vec<u8>>();
                v.property(|v| v.bytes).has_conversion::<String>();
                v.property(|v| v.date).has_conversion::<String>();
                v.property(|v| v.date_number).has_conversion::<i64>();
                v.property(|v| v.offset).has_conversion::<String>();
                v.property(|v| v.offset_number).has_conversion::<i64>();
                v.property(|v| v.span).has_conversion::<String>();
                v.property(|v| v.span_number).has_conversion::<i64>();
                v.property(|v| v.level_number).has_conversion::<i64>();
            });
            Ok(())
        }
    }
    let values = Values {
        id: 1,
        number: i64::MIN,
        small: 255,
        float: 0.1,
        decimal: "12.50".parse()?,
        flag: true,
        flag_number: Some(false),
        guid: Guid::parse("00112233-4455-6677-8899-aabbccddeeff")?,
        text: "zażółć".into(),
        bytes: vec![0, 255, 16],
        date: DateTime::parse("2026-03-04 05:06:07.89")?,
        date_number: DateTime::parse("2026-03-04 05:06:07.89")?,
        offset: DateTimeOffset::parse("2026-03-04 05:06:07.1234567 -03:30")?,
        offset_number: DateTimeOffset::parse("2026-03-04 05:06:07.1234 -03:30")?,
        span: TimeSpan::parse("1.02:03:04.5")?,
        span_number: Some(TimeSpan::from_ticks(-7)),
        level: Level::Low,
        level_number: Level::High,
    };
    for database in databases::<All>().await? {
        let db = database.context();
        db.values.add(values.clone())?;
        db.save_changes_async().await?;
        assert_eq!(db.save_changes_async().await?, 0);
        let db = database.context();
        assert_eq!(db.values.as_no_tracking().single_async().await?, values);
        let (date, offset) = (values.date_number, values.offset_number);
        let found = db.values.where_(|v| v.date_number.le(date) & v.offset_number.ge(offset) & v.number.eq(i64::MIN));
        assert!(found.where_(|v| v.guid.eq(values.guid) & v.flag & v.level.lt(Level::High)).has_any_async().await?);
        if let common::Kind::Sqlite(file) = &database.kind {
            let text = |column: &str| -> String {
                let sql = format!("SELECT CAST({column} AS TEXT) FROM \"values\"");
                file.raw().query_row(&sql, [], |row| row.get(0)).unwrap()
            };
            assert_eq!(text("float"), "0.1");
            assert_eq!(text("decimal"), "12.50");
            assert_eq!(text("flag"), "1");
            assert_eq!(text("hex(guid)"), "33221100554477668899AABBCCDDEEFF");
            assert_eq!(text("bytes"), "AP8Q");
            assert_eq!(text("date"), "2026-03-04 05:06:07.89");
            assert_eq!(text("date_number"), date.ticks().to_string());
            assert_eq!(text("offset"), "2026-03-04 05:06:07.1234567-03:30");
            assert_eq!(text("offset_number"), ((offset.ticks() / 1000) << 11 | (-210 & 0x7FF)).to_string());
            assert_eq!(text("span"), "1.02:03:04.5000000");
            assert_eq!(text("span_number"), "-7");
            assert_eq!((text("level"), text("level_number")), ("-5".into(), "300".into()));
        }
    }
    let utc = DateTime::utc_now();
    let convert = <DateTime as ConvertTo<i64>>::converter();
    let stored = convert.as_any().convert_to_provider(utc.to_db_value())?;
    assert_eq!(stored, DbValue::Int64(utc.ticks() | 1 << 62));
    assert_eq!(convert.as_any().convert_from_provider(stored)?, utc.to_db_value());
    let local = DateTime::now();
    let stored = convert.as_any().convert_to_provider(local.to_db_value())?;
    assert_eq!(convert.as_any().convert_from_provider(stored)?, local.to_db_value());
    Ok(())
}

/// Every row has the same values twice: as they are, and converted.
#[derive(Debug, Entity, Default)]
struct Twin {
    id: i32,
    status: Status,
    status2: Status,
    previous: Option<Status>,
    previous2: Option<Status>,
    flag: bool,
    flag2: bool,
    maybe: Option<bool>,
    maybe2: Option<bool>,
}

#[derive(DbContext)]
struct Twins {
    context: DbContext,
    twins: DbSet<Twin>,
}

/// Keeps the order of the numbers.
fn status_letter() -> ValueConverter<Status, String> {
    ValueConverter::new(
        |status: &Status| ["a", "b", "c"][(*status as usize).min(2)].to_owned(),
        |letter: String| {
            Ok(match &*letter {
                "a" => Status::Draft,
                "b" => Status::Published,
                _ => Status::Archived,
            })
        },
    )
}

impl Twins {
    fn on_model_creating(model: &mut ModelBuilder) -> Result<()> {
        model.entity_with::<Twin>(|twin| {
            twin.property(|t| t.status2).has_converter(status_letter());
            twin.property(|t| t.previous2).has_converter(status_letter());
            twin.property(|t| t.flag2).has_conversion::<String>();
            twin.property(|t| t.maybe2).has_conversion::<String>();
        });
        Ok(())
    }
}

type TwinColumns = <Twin as Entity>::Properties;
type Bool = Expression<Twin, bool>;
/// The same expression for the plain columns and for the converted ones.
type Pair<T> = (Expression<Twin, T>, Expression<Twin, T>);

struct Generator(Random);

impl Generator {
    fn below(&mut self, count: i32) -> i32 {
        self.0.next_max(count).unwrap()
    }

    fn status_value(&mut self) -> Status {
        [Status::Draft, Status::Published, Status::Archived][self.below(3) as usize]
    }

    fn status(&mut self, t: TwinColumns, depth: usize) -> Pair<Status> {
        match self.below(if depth == 0 { 1 } else { 4 }) {
            0 => (t.status.get(), t.status2.get()),
            1 => {
                let value = self.status_value();
                let (a, b) = self.condition(t, depth - 1);
                let (c, d) = self.status(t, depth - 1);
                (Expression::condition(a, value, c), Expression::condition(b, value, d))
            }
            2 => {
                let (c, d) = self.status(t, depth - 1);
                (t.previous.get_value_or_default(c), t.previous2.get_value_or_default(d))
            }
            _ => {
                let value = self.status_value();
                (t.previous.get_value_or_default(value), t.previous2.get_value_or_default(value))
            }
        }
    }

    fn condition(&mut self, t: TwinColumns, depth: usize) -> Pair<bool> {
        match self.below(if depth == 0 { 7 } else { 14 }) {
            0 => (t.flag.get(), t.flag2.get()),
            1 => {
                let value = self.below(2) == 0;
                (t.maybe.eq(value), t.maybe2.eq(value))
            }
            2 => (t.previous.eq(t.status), t.previous2.eq(t.status2)),
            3 => {
                let value = (self.below(3) > 0).then(|| self.status_value());
                (t.previous.ne(value), t.previous2.ne(value))
            }
            4 => {
                let values = [Some(self.status_value()), None, Some(self.status_value())];
                let values = &values[..self.below(4) as usize];
                (t.previous.is_in(values), t.previous2.is_in(values))
            }
            5 => (t.maybe.eq(t.flag), t.maybe2.eq(t.flag2)),
            6 => (t.previous.lt(t.status), t.previous2.lt(t.status2)),
            7 => {
                let ((a, b), (c, d)) = (self.condition(t, depth - 1), self.condition(t, depth - 1));
                (a & c, b & d)
            }
            8 => {
                let ((a, b), (c, d)) = (self.condition(t, depth - 1), self.condition(t, depth - 1));
                (a | c, b | d)
            }
            9 => {
                let (a, b) = self.condition(t, depth - 1);
                (!a, !b)
            }
            10 => {
                let (a, b) = self.condition(t, depth - 1);
                (t.maybe.ne(a), t.maybe2.ne(b))
            }
            11 => {
                let ((a, b), (c, d)) = (self.status(t, depth - 1), self.status(t, depth - 1));
                (a.ge(c), b.ge(d))
            }
            12 => {
                let ((a, b), (c, d)) = (self.condition(t, depth - 1), self.condition(t, depth - 1));
                (Expression::condition(a, t.flag, c), Expression::condition(b, t.flag2, d))
            }
            _ => {
                let (a, b) = self.condition(t, depth - 1);
                (t.maybe.get_value_or_default(a), t.maybe2.get_value_or_default(b))
            }
        }
    }
}

trait Get<T> {
    fn get(self) -> Expression<Twin, T>;
}

impl<T: PropertyValue> Get<T> for MemberExpression<Twin, T> {
    /// The property as an expression of the same type as others.
    fn get(self) -> Expression<Twin, T> {
        Expression::condition(Expression::<Twin, bool>::constant(true), self, self)
    }
}

/// Queries about converted properties give the same as those about plain ones.
#[tokio::test]
async fn random_queries() -> Result<()> {
    let seeds = std::env::var("SEEDS").map_or(150, |s| s.parse().unwrap());
    for database in databases::<Twins>().await? {
        let db = database.context();
        let mut random = Generator(Random::with_seed(1));
        for _ in 0..40 {
            let (status, flag) = (random.status_value(), random.below(2) == 0);
            let previous = (random.below(3) > 0).then(|| random.status_value());
            let maybe = (random.below(3) > 0).then(|| random.below(2) == 0);
            db.twins.add(Twin {
                id: 0,
                status,
                status2: status,
                previous,
                previous2: previous,
                flag,
                flag2: flag,
                maybe,
                maybe2: maybe,
            })?;
        }
        db.save_changes_async().await?;
        for seed in 0..seeds {
            let db = database.context();
            let build = |is_converted: bool| {
                let mut generator = Generator(Random::with_seed(seed));
                let pick =
                    move |(plain, converted): Pair<bool>| -> Bool { if is_converted { converted } else { plain } };
                let query = db.twins.where_(|t| pick(generator.condition(t, 3)));
                let query = query.select(|t| {
                    let (a, b) = generator.status(t, 2);
                    let (c, d) = generator.condition(t, 2);
                    let (previous, maybe) = if is_converted { (t.previous2, t.maybe2) } else { (t.previous, t.maybe) };
                    (t.id, if is_converted { b } else { a }, if is_converted { d } else { c }, previous, maybe)
                });
                let status = generator.status_value();
                match generator.below(3) {
                    0 => query,
                    1 => query.where_(|(_, s, f, p, _)| s.gt(status) | f | p.eq(s)),
                    _ => query.order_by(|(_, s, ..)| s).then_by(|(id, ..)| id).take(5),
                }
            };
            let (plain, converted) = (build(false), build(true));
            let mut results = Vec::new();
            for query in [plain, converted] {
                let mut rows = query.to_array_async().await.map_err(|e| {
                    Exception::invalid_operation(format!("seed {seed}: {e}\n{:?}", query.to_query_string()))
                })?;
                rows.sort_by_key(|row| row.0);
                results.push(rows);
            }
            assert_eq!(results[0], results[1], "seed {seed}");
        }
    }
    Ok(())
}
