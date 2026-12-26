//! What migrations do differently on PostgreSQL. The other tests are in the
//! SQLite crate.

mod common;

use common::*;
use migrations::*;
use rustnet_entity_framework_core::*;
use rustnet_entity_framework_core_postgresql::*;
use rustnet_system::{DateTime, DateTimeKind, Result};

#[derive(DbContext)]
struct Empty {
    context: DbContext,
}

type Step = fn(&mut MigrationBuilder) -> Result<()>;

struct Steps(&'static str, Step);

impl Migration for Steps {
    fn id(&self) -> &str {
        self.0
    }

    fn up(&self, migration: &mut MigrationBuilder) -> Result<()> {
        (self.1)(migration)
    }
}

const FIRST: &str = "20260101000000_First";
const SECOND: &str = "20260102000000_Second";

fn create(m: &mut MigrationBuilder) -> Result<()> {
    m.sql("CREATE COLLATION case_blind (provider = icu, locale = 'und-u-ks-level2', deterministic = false)");
    m.create_table("items", |table| {
        table.column::<i32>("id");
        table.column::<Option<String>>("name").max_length(10).default_value("none");
        table.column::<String>("size").default_value("7");
        table.column::<i32>("twice").computed_column_sql("id * 2", true);
        table.primary_key("PK_items", "id");
        table.unique_constraint("AK_twice", ["twice", "id"]);
        table.check_constraint("CK_twice", "Twice > 0");
    });
    m.create_index("IX_twice", "items", "twice");
    m.create_index("IX_big", "items", "size").filter("twice > 100");
    m.insert_data("items", ["id", "name", "size"], [(5, None, "12"), (9, Some("Text"), "13")])
}

fn context(database: &TempDatabase, migrations: MigrationsAssembly) -> Empty {
    let options = DbContextOptionsBuilder::new()
        .use_npgsql_with(database.connection_string(), |o| o.migrations_assembly(migrations))
        .options();
    Empty::new(options).unwrap()
}

#[tokio::test]
async fn alter_columns() -> Result<()> {
    fn migrations() -> Vec<Box<dyn Migration>> {
        let steps: Step = |m| {
            m.alter_column::<i32>("id", "items").identity();
            m.alter_column::<String>("name", "items").default_value("some").collation("case_blind");
            m.alter_column::<i64>("size", "items").column_type("bigint USING size::bigint").default_value(3);
            m.alter_column::<i32>("twice", "items").computed_column_sql("id * 3", true);
            Ok(())
        };
        vec![Box::new(Steps(FIRST, create)), Box::new(Steps(SECOND, steps))]
    }

    let Some(file) = TempDatabase::create().await else { return Ok(()) };
    let context = context(&file, migrations);
    context.context.database().migrate_async().await?;
    file.execute("INSERT INTO items DEFAULT VALUES").await;
    let rows = file.raw().await.query("SELECT id, name, size, twice FROM items ORDER BY id", &[]).await.unwrap();
    let rows = rows.iter().map(|r| (r.get(0), r.get(1), r.get(2), r.get(3)));
    assert_eq!(
        rows.collect::<Vec<(i32, String, i64, i32)>>(),
        [(5, "some".into(), 12, 15), (9, "Text".into(), 13, 27), (10, "some".into(), 3, 30)]
    );
    let sql = "SELECT relname::text FROM pg_class WHERE relkind = 'i' AND relname NOT LIKE '%History' AND relnamespace = \
               'public'::regnamespace UNION ALL SELECT conname::text FROM pg_constraint WHERE contype = 'c' AND \
               conrelid = 'items'::regclass ORDER BY 1";
    let names = file.raw().await.query(sql, &[]).await.unwrap();
    assert_eq!(
        names.iter().map(|r| r.get(0)).collect::<Vec<String>>(),
        ["AK_twice", "CK_twice", "IX_big", "IX_twice", "PK_items"]
    );
    let count = file.raw().await.query_one("SELECT COUNT(*) FROM items WHERE name = 'TEXT'", &[]).await.unwrap();
    assert_eq!(count.get::<_, i64>(0), 1);
    Ok(())
}

/// Steps back, and columns that no migration has created.
#[tokio::test]
async fn alter_other_columns() -> Result<()> {
    fn migrations() -> Vec<Box<dyn Migration>> {
        let first: Step = |m| {
            m.create_table("items", |table| {
                table.column::<i32>("id").identity();
                table.column::<i32>("plain").default_value(1);
            });
            m.sql("CREATE TABLE others (a integer DEFAULT 5, b text NOT NULL, c integer NOT NULL)");
            Ok(())
        };
        let second: Step = |m| {
            m.alter_column::<i32>("id", "items");
            m.alter_column::<i32>("plain", "items");
            m.alter_column::<i64>("a", "others");
            m.alter_column::<Option<String>>("b", "others").default_value("x");
            m.alter_column::<i32>("c", "others").identity();
            Ok(())
        };
        vec![Box::new(Steps(FIRST, first)), Box::new(Steps(SECOND, second))]
    }

    let Some(file) = TempDatabase::create().await else { return Ok(()) };
    let context = context(&file, migrations);
    context.context.database().migrate_async().await?;
    let sql = "SELECT table_name || '.' || column_name || ' ' || data_type || ' ' || is_nullable || ' ' || is_identity \
               || ' ' || COALESCE(column_default, '-') FROM information_schema.columns WHERE table_name IN ('items', \
               'others') ORDER BY 1";
    let columns = file.raw().await.query(sql, &[]).await.unwrap();
    assert_eq!(
        columns.iter().map(|r| r.get(0)).collect::<Vec<String>>(),
        [
            "items.id integer NO NO -",
            "items.plain integer NO NO -",
            "others.a bigint NO NO -",
            "others.b text YES NO 'x'::text",
            "others.c integer NO YES -",
        ]
    );

    let serial: MigrationsAssembly = || {
        let steps: Step = |m| {
            m.create_table("s", |table| _ = table.column::<i32>("id"));
            m.alter_column::<i32>("id", "s").column_type("serial");
            Ok(())
        };
        vec![Box::new(Steps(FIRST, |_| Ok(()))), Box::new(Steps(SECOND, |_| Ok(()))), Box::new(Steps("3_S", steps))]
    };
    let error = self::context(&file, serial).context.database().migrate_async().await.unwrap_err();
    assert!(error.message().starts_with("The type of the column 'id' can't change from or to 'serial'."), "{error}");
    Ok(())
}

/// The values of a stored column stay when it isn't computed any more, and the
/// default schema is that of the connection.
#[tokio::test]
async fn computed_columns_and_schemas() -> Result<()> {
    fn migrations() -> Vec<Box<dyn Migration>> {
        let second: Step = |m| {
            m.alter_column::<i64>("twice", "items").default_value(4);
            m.sql("CREATE SCHEMA app; CREATE SCHEMA web; SET LOCAL search_path = app, public");
            m.rename_table("items", TableName::with_schema("things", "web"));
            m.rename_table(TableName::with_schema("things", "web"), "things");
            Ok(())
        };
        vec![Box::new(Steps(FIRST, create)), Box::new(Steps(SECOND, second))]
    }

    let Some(file) = TempDatabase::create().await else { return Ok(()) };
    context(&file, migrations).context.database().migrate_async().await?;
    file.execute("INSERT INTO app.things (id) VALUES (1)").await;
    let rows = file.raw().await.query("SELECT twice FROM app.things ORDER BY id", &[]).await.unwrap();
    assert_eq!(rows.iter().map(|r| r.get(0)).collect::<Vec<i64>>(), [4, 10, 18]);
    Ok(())
}

/// PostgreSQL refuses to change the type of a column that a computed one uses.
#[tokio::test]
async fn columns_that_others_are_computed_from() -> Result<()> {
    fn migrations() -> Vec<Box<dyn Migration>> {
        let second: Step = |m| {
            m.alter_column::<i64>("id", "items");
            Ok(())
        };
        vec![Box::new(Steps(FIRST, create)), Box::new(Steps(SECOND, second))]
    }

    let Some(file) = TempDatabase::create().await else { return Ok(()) };
    context(&file, migrations).context.database().migrate_async().await?;
    let connection = file.raw().await;
    let rows = connection.query("SELECT id, twice FROM items ORDER BY id", &[]).await.unwrap();
    assert_eq!(rows.iter().map(|r| (r.get(0), r.get(1))).collect::<Vec<(i64, i32)>>(), [(5, 10), (9, 18)]);
    let query = "SELECT count(*) FROM pg_constraint WHERE conname IN ('AK_twice', 'CK_twice') UNION ALL SELECT \
                 count(*) FROM pg_indexes WHERE indexname IN ('IX_twice', 'IX_big')";
    let rows = connection.query(query, &[]).await.unwrap();
    assert_eq!(rows.iter().map(|r| r.get(0)).collect::<Vec<i64>>(), [2, 2]);
    Ok(())
}

#[tokio::test]
async fn serial_columns() -> Result<()> {
    fn migrations() -> Vec<Box<dyn Migration>> {
        let first: Step = |m| {
            m.create_table("items", |table| {
                table.column::<i32>("id").column_type("serial");
                table.column::<Option<i32>>("n");
                table.primary_key("PK_items", "id");
            });
            m.insert_data("items", ["id"], [(1,), (2,)])
        };
        let second: Step = |m| {
            m.alter_column::<i64>("id", "items").column_type("bigserial");
            Ok(())
        };
        vec![Box::new(Steps(FIRST, first)), Box::new(Steps(SECOND, second))]
    }

    let Some(file) = TempDatabase::create().await else { return Ok(()) };
    context(&file, migrations).context.database().migrate_async().await?;
    file.execute("INSERT INTO items DEFAULT VALUES; SELECT setval('items_id_seq', 3000000000)").await;
    file.execute("INSERT INTO items DEFAULT VALUES").await;
    let rows = file.raw().await.query("SELECT id FROM items ORDER BY id", &[]).await.unwrap();
    assert_eq!(rows.iter().map(|r| r.get(0)).collect::<Vec<i64>>(), [1, 2, 3, 3_000_000_001]);
    Ok(())
}

/// The server would convert them with the time zone of the session.
#[tokio::test]
async fn times_need_the_kind_of_their_column() -> Result<()> {
    fn migrations<const CASE: u8>() -> Vec<Box<dyn Migration>> {
        vec![Box::new(Steps(FIRST, |m| {
            let (utc, other) = (DateTime::new(2026, 1, 1)?.specify_kind(DateTimeKind::Utc), DateTime::new(2026, 1, 1)?);
            m.create_table("t", |table| {
                let with = table.column::<DateTime>("with_zone");
                with.default_value(if CASE == 1 { other } else { utc });
                let without = table.column::<DateTime>("without").column_type("timestamp without time zone");
                without.default_value(if CASE == 2 { utc } else { other });
            });
            m.insert_data("t", ["with_zone", "without"], [(if CASE == 3 { other } else { utc }, other)])
        }))]
    }

    for (migrations, is_valid) in [
        (migrations::<0> as MigrationsAssembly, true),
        (migrations::<1>, false),
        (migrations::<2>, false),
        (migrations::<3>, false),
    ] {
        let Some(file) = TempDatabase::create().await else { return Ok(()) };
        let result = context(&file, migrations).context.database().migrate_async().await;
        assert_eq!(result.is_ok(), is_valid, "{result:?}");
        if let Err(error) = result {
            assert!(error.message().starts_with("Cannot write DateTime with Kind="), "{error}");
        }
    }
    Ok(())
}

/// `xmin` can't be written, also not when an entity replaces a row.
#[tokio::test]
async fn row_versions_with_a_default() -> Result<()> {
    #[derive(Entity, Default)]
    struct Item {
        id: i32,
        name: String,
        #[timestamp]
        version: u32,
    }

    #[derive(DbContext)]
    struct Items {
        context: DbContext,
        items: DbSet<Item>,
    }

    impl Items {
        fn on_model_creating(model: &mut ModelBuilder) -> Result<()> {
            model.entity::<Item>().property(|i| i.version).has_default_value(1u32);
            Ok(())
        }
    }

    let Some(file) = TempDatabase::create().await else { return Ok(()) };
    let db = Items::new(file.options())?;
    db.database().ensure_created_async().await?;
    let old = db.items.add(Item { id: 1, ..Default::default() })?.entity();
    db.save_changes_async().await?;
    db.items.remove(&old)?;
    let new = db.items.add(Item { id: 1, name: "new".into(), ..Default::default() })?.entity();
    db.save_changes_async().await?;
    assert_ne!(new.read().version, old.read().version);
    Ok(())
}
