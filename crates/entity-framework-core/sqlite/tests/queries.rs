//! Queries. The in-memory provider runs the same ones, and both must agree.

mod common;

use std::sync::Arc;

use common::{Lines, TempDatabase};
use rustnet_entity_framework_core::query::Nullability;
use rustnet_entity_framework_core::*;
use rustnet_entity_framework_core_in_memory::*;
use rustnet_entity_framework_core_sqlite::*;
use rustnet_system::{
    DateOnly, DateTime, DateTimeOffset, Decimal, ExceptionKind, Guid, Random, Result, TimeOnly, TimeSpan,
};
use rustnet_threading::CancellationTokenSource;

#[derive(Debug, Entity, Default, Clone, PartialEq)]
struct Item {
    id: i32,
    name: String,
    title: Option<String>,
    rating: Option<i32>,
    stock: i32,
    price: f64,
    weight: Option<f32>,
    is_active: bool,
    is_new: Option<bool>,
    created: DateTime,
    published: Option<DateOnly>,
    opens: TimeOnly,
    seen: DateTimeOffset,
    lasts: TimeSpan,
    big: u64,
    small: u8,
    code: Guid,
    data: Vec<u8>,
}

#[derive(Debug, Entity, Default, Clone, PartialEq)]
#[keyless]
struct Popular {
    name: String,
    rating: i32,
}

#[derive(DbContext)]
struct Db {
    context: DbContext,
    items: DbSet<Item>,
    popular: DbSet<Popular>,
}

impl Db {
    fn on_model_creating(model: &mut ModelBuilder) -> Result<()> {
        model.entity::<Popular>().to_view("popular_items");
        Ok(())
    }
}

fn items() -> Vec<Item> {
    let names = ["Apple", "apple pie", "Banana", "", "a*b", "100%", "a_b", "Éclair", "it's", " pad ", "a[b", "zz"];
    (0..48usize)
        .map(|i| {
            let day = DateTime::new(2024 + (i % 3) as i32, 1 + (i % 12) as u32, 1 + (i % 28) as u32).unwrap();
            let created = day.add_ticks(i as i64 * 1_234_567_891_011 % 864_000_000_000).unwrap();
            Item {
                name: names[i % names.len()].into(),
                title: (i % 4 != 0).then(|| names[(i / 4) % names.len()].into()),
                rating: (i % 5 != 0).then_some((i % 7) as i32),
                stock: i as i32 * 3 % 11 - 5,
                price: i as f64 * 0.75 % 9.0,
                weight: (i % 3 != 0).then_some(i as f32 * 0.5),
                is_active: i % 2 == 0,
                is_new: [None, Some(false), Some(true)][i % 3],
                created,
                published: (i % 6 != 0).then(|| DateOnly::from_date_time(day)),
                opens: TimeOnly::from_date_time(created),
                seen: DateTimeOffset::new_with_offset(day, TimeSpan::from_hms(i as i64 % 5, 0, 0)).unwrap(),
                lasts: TimeSpan::from_ticks(i as i64 * 1_000_000),
                big: if i % 2 == 0 { u64::MAX - i as u64 } else { i as u64 },
                small: i as u8,
                code: Guid::parse(&format!("0f8fad5b-d9cb-469f-a165-7086772895{i:02}")).unwrap(),
                data: vec![i as u8 % 4; i % 3],
                ..Default::default()
            }
        })
        .collect()
}

struct Fixture {
    _database: TempDatabase,
    sqlite: Db,
    memory: Db,
    items: Vec<Item>,
    lines: Lines,
}

impl Fixture {
    async fn new() -> Result<Self> {
        let database = TempDatabase::new();
        let lines = Lines::default();
        let options = DbContextOptionsBuilder::new()
            .use_sqlite(database.connection_string())
            .use_logger_factory(Arc::new(lines.clone()))
            .enable_sensitive_data_logging()
            .options();
        let sqlite = Db::new(options)?;
        sqlite.database().ensure_created_async().await?;
        let memory = DbContextOptionsBuilder::new()
            .use_in_memory_database_with("queries", |o| o.database_root(&InMemoryDatabaseRoot::new()))
            .options();
        let memory = Db::new(memory)?;
        for db in [&sqlite, &memory] {
            db.items.add_range(items())?;
            db.save_changes_async().await?;
            db.change_tracker().clear();
        }
        let items = items().into_iter().enumerate().map(|(i, item)| Item { id: i as i32 + 1, ..item }).collect();
        lines.take("");
        Ok(Self { _database: database, sqlite, memory, items, lines })
    }

    /// Checks a condition, and its opposite, against the same one in Rust.
    async fn check(&self, name: &str, condition: Expression<Item, bool>, expected: impl Fn(&Item) -> bool) {
        for negate in [false, true] {
            let ids = self.items.iter().filter(|i| expected(i) != negate).map(|i| i.id).collect::<Vec<_>>();
            for db in [&self.memory, &self.sqlite] {
                let condition = if negate { !condition.clone() } else { condition.clone() };
                let query = db.items.as_no_tracking().where_(|_| condition).order_by(|i| i.id);
                let actual = query.to_array_async().await.unwrap_or_else(|e| panic!("{name}: {e}"));
                let actual: Vec<_> = actual.iter().map(|i| i.id).collect();
                assert_eq!(actual, ids, "{name}, negated: {negate}, {:?}", db.database());
            }
        }
    }
}

/// The characters from `start` to before `start + length` that exist.
fn part(text: &str, start: i32, length: i32) -> String {
    let is_in = |(i, _): &(usize, char)| (start..start.saturating_add(length)).contains(&(*i as i32));
    text.chars().enumerate().filter(is_in).map(|(_, c)| c).collect()
}

/// Checks conditions that are written the same way for the query and for Rust
/// (after `=>`).
macro_rules! check {
    ($fixture:expr, |$i:ident| { $($condition:expr => $expected:expr;)* }) => {
        $(
            #[allow(unused_variables)]
            {
                let $i = Item::properties();
                $fixture.check(stringify!($condition), $condition, |$i| $expected).await;
            }
        )*
    };
}

#[tokio::test]
async fn conditions_mean_the_same_as_in_rust() -> Result<()> {
    let f = Fixture::new().await?;
    let none: Option<i32> = None;
    let day = DateTime::new(2025, 3, 4)?;
    let third = &f.items[2];
    check!(f, |i| {
        i.stock.eq(1) => i.stock == 1;
        i.stock.ne(1) => i.stock != 1;
        i.stock.lt(1) => i.stock < 1;
        i.stock.le(1) => i.stock <= 1;
        i.stock.gt(1) => i.stock > 1;
        i.stock.ge(1) => i.stock >= 1;
        i.stock.eq(none) => false;
        i.stock.gt(none) => false;
        i.rating.eq(3) => i.rating == Some(3);
        i.rating.ne(3) => i.rating != Some(3);
        i.rating.eq(None) => i.rating.is_none();
        i.rating.ne(None) => i.rating.is_some();
        i.rating.lt(3) => i.rating.is_some_and(|r| r < 3);
        i.rating.ge(3) => i.rating.is_some_and(|r| r >= 3);
        i.rating.eq(i.stock) => i.rating == Some(i.stock);
        i.rating.ne(i.stock) => i.rating != Some(i.stock);
        i.stock.ne(i.rating) => i.rating != Some(i.stock);
        i.title.eq(i.name) => i.title.as_ref() == Some(&i.name);
        i.rating.eq(i.rating + 0) => true;
        i.rating.ne(i.rating) => false;
        (i.rating * 2).eq(i.rating) => i.rating.is_none() || i.rating == Some(0);
        (i.rating * 2).ne(i.rating) => i.rating.is_some_and(|r| r != 0);
        i.rating.gt(i.stock) => i.rating.is_some_and(|r| r > i.stock);
        i.rating.has_value() => i.rating.is_some();
        i.stock.to_nullable().has_value() => true;
        i.is_active.and(i.rating.gt(2)) => i.is_active && i.rating.is_some_and(|r| r > 2);
        i.is_active | i.rating.gt(2) & !i.stock.lt(0) =>
            i.is_active || i.rating.is_some_and(|r| r > 2) && i.stock >= 0;
        (!i.is_active).or(true) => true;
        i.is_new.eq(true) => i.is_new == Some(true);
        i.is_new.ne(true) => i.is_new != Some(true);
        i.is_new.get_value_or_default(true) => i.is_new.unwrap_or(true);
        i.is_new.get_value_or_default(i.is_active) => i.is_new.unwrap_or(i.is_active);
        i.is_active.eq(i.rating.gt(2)) => i.is_active == i.rating.is_some_and(|r| r > 2);
        i.is_active.eq(!i.rating.gt(2)) => i.is_active != i.rating.is_some_and(|r| r > 2);
        i.is_new.eq(i.title.contains("a")) => i.is_new == Some(i.title.as_ref().is_some_and(|t| t.contains('a')));
        Expression::constant(false) => false;
        i.stock.is_in([1, 2, 3]) => [1, 2, 3].contains(&i.stock);
        i.stock.is_in(Vec::<i32>::new()) => false;
        i.stock.is_in([Some(1), None].into_iter().flatten()) => i.stock == 1;
        i.rating.is_in([1, 2]) => [Some(1), Some(2)].contains(&i.rating);
        i.rating.is_in([Some(1), None]) => [Some(1), None].contains(&i.rating);
        i.rating.is_in([None]) => i.rating.is_none();
        i.rating.is_in(0..6) => i.rating.is_some_and(|r| r < 6);
        i.rating.is_in([i.stock + 1, i.stock + 0]) => i.rating == Some(i.stock) || i.rating == Some(i.stock + 1);
        i.name.is_in(["apple pie", "it's"]) => i.name == "apple pie" || i.name == "it's";
        i.name.eq("apple") => false;
        i.name.gt("a") => i.name.as_str() > "a";
        i.title.le(i.name) => i.title.as_ref().is_some_and(|t| *t <= i.name);
        i.name.contains("a") => i.name.contains('a');
        i.name.contains("") => true;
        i.name.contains("*") => i.name.contains('*');
        i.title.contains("a") => i.title.as_ref().is_some_and(|t| t.contains('a'));
        i.title.contains("") => i.title.is_some();
        i.name.starts_with("a") => i.name.starts_with('a');
        i.name.starts_with("a*") => i.name.starts_with("a*");
        i.name.starts_with("a[") => i.name.starts_with("a[");
        i.name.starts_with("?") => false;
        i.name.starts_with("") => true;
        i.name.starts_with("a".repeat(60_000)) => false;
        i.name.starts_with("\0") => false;
        i.title.starts_with("") => i.title.is_some();
        i.name.starts_with(i.title.get_value_or_default("?")) =>
            i.title.as_ref().is_some_and(|t| i.name.starts_with(t.as_str()));
        i.name.ends_with("b") => i.name.ends_with('b');
        i.name.ends_with("") => true;
        i.name.ends_with("a longer text than any name") => false;
        i.title.ends_with("e") => i.title.as_ref().is_some_and(|t| t.ends_with('e'));
        i.name.ends_with(i.title.get_value_or_default("?")) =>
            i.title.as_ref().is_some_and(|t| i.name.ends_with(t.as_str()));
        i.name.like("A%") => i.name.to_ascii_lowercase().starts_with('a');
        i.name.like("%E_P%") => i.name == "apple pie";
        i.name.like_with_escape("%\\%", '\\') => i.name.ends_with('%');
        i.title.like("%") => i.title.is_some();
        i.name.length().eq(6) => i.name.chars().count() == 6;
        i.title.length().gt(4) => i.title.as_ref().is_some_and(|t| t.chars().count() > 4);
        i.name.to_upper().eq("APPLE") => i.name == "Apple";
        i.name.to_lower().starts_with("apple") => i.name.to_lowercase().starts_with("apple");
        i.name.trim().eq("pad") => i.name == " pad ";
        i.name.trim_start().eq("pad ") => i.name == " pad ";
        i.name.trim_end().eq(" pad") => i.name == " pad ";
        i.title.trim_start().ends_with(" ") => i.title.as_ref().is_some_and(|t| t.ends_with(' '));
        i.title.is_null_or_white_space() => i.title.as_deref().unwrap_or("").trim().is_empty();
        i.name.replace("a", "").eq("pple pie") => i.name == "apple pie";
        i.name.replace("", "x").eq(i.name) => true;
        i.name.replace(i.name, "x").eq("x") => !i.name.is_empty();
        i.title.replace("p", i.name).length().gt(12) =>
            i.title.as_ref().is_some_and(|t| t.replace('p', &i.name).chars().count() > 12);
        i.name.index_of("p").eq(1) => i.name.chars().position(|c| c == 'p') == Some(1);
        i.name.index_of("clair").eq(1) => i.name == "Éclair";
        i.name.index_of("").eq(0) => true;
        i.name.index_of("P").eq(-1) => true;
        i.title.index_of("a").lt(1) => i.title.as_ref().is_some_and(|t| t.find('a').is_none_or(|i| i == 0));
        i.title.index_of(i.name).ge(0) => i.title.as_ref().is_some_and(|t| t.contains(&i.name));
        i.name.substring(0, 1).eq("a") => i.name.starts_with('a');
        i.name.substring(1, 3).eq("ppl") => part(&i.name, 1, 3) == "ppl";
        i.name.substring(1, 0).eq("") => true;
        i.name.substring(1, -5).eq("") => true;
        i.name.substring(-1, 2).eq("a") => i.name.starts_with('a');
        i.name.substring(-3, 2).eq("") => true;
        i.name.substring(100, 5).eq("") => true;
        i.name.substring(i32::MAX, i32::MAX).eq("") => true;
        i.name.substring(1, i32::MAX).eq(i.name.substring_from(1)) => true;
        i.name.substring_from(-7).eq(i.name) => true;
        i.name.substring_from(4).eq("ir") => i.name == "Éclair";
        i.title.substring(i.stock, 3).length().eq(2) =>
            i.title.as_ref().is_some_and(|t| part(t, i.stock, 3).chars().count() == 2);
        i.name.substring(1, i.stock).length().eq(i.stock) =>
            i.stock >= 0 && i.name.chars().count() as i32 > i.stock || i.stock == 0;
        i.title.substring(i.stock, i.rating.get_value_or_default(1)).starts_with("a") =>
            i.title.as_ref().is_some_and(|t| part(t, i.stock, i.rating.unwrap_or(1)).starts_with('a'));
        i.name.substring_from(i.stock).ends_with("e") => part(&i.name, i.stock, 1000).ends_with('e');
        i.name.substring(0, i.name.index_of("p")).eq("a") => i.name == "apple pie";
        i.title.is_null_or_empty() => i.title.as_deref().unwrap_or("").is_empty();
        (i.name + "/" + i.title.get_value_or_default("-")).eq("Banana/Apple") =>
            i.name == "Banana" && i.title.as_deref() == Some("Apple");
        (i.name + "x").length().gt(5) => i.name.chars().count() > 4;
        (i.stock + 2 * 3).gt(4) => i.stock + 6 > 4;
        ((i.stock + 2) * 3).gt(4) => (i.stock + 2) * 3 > 4;
        (i.stock - (i.stock - 1)).eq(1) => true;
        (i.stock / 2).eq(-1) => i.stock / 2 == -1;
        (i.stock % 3).eq(-2) => i.stock % 3 == -2;
        (-(-i.stock)).eq(i.stock) => true;
        (i.stock - -i.stock).eq(4) => i.stock == 2;
        (-(i.stock + 1)).eq(3) => i.stock == -4;
        (i.rating + i.stock).lt(3) => i.rating.is_some_and(|r| r + i.stock < 3);
        i.rating.get_value_or_default(9).gt(5) => i.rating.unwrap_or(9) > 5;
        i.price.gt(4.5) => i.price > 4.5;
        (i.price * 2.0).le(i.stock.cast::<f64>()) => i.price * 2.0 <= f64::from(i.stock);
        (i.stock.cast::<f64>() / 2.0).eq(0.5) => i.stock == 1;
        i.price.cast::<i32>().eq(3) => i.price as i32 == 3;
        (-i.price).cast::<i64>().eq(-3) => i.price as i32 == 3;
        i.weight.gt(3.5) => i.weight.is_some_and(|w| w > 3.5);
        i.weight.eq(0.5) => i.weight == Some(0.5);
        i.small.lt(5) => i.small < 5;
        (i.small * 20).gt(255) => i32::from(i.small) * 20 > 255;
        (i.small - 5).lt(1) => i.small < 6;
        i.created.gt(day) => i.created > day;
        i.created.eq(third.created) => i.created == third.created;
        i.created.year().eq(2025) => i.created.year() == 2025;
        i.created.month().is_in([1, 7]) => [1, 7].contains(&i.created.month());
        i.created.day().lt(9) => i.created.day() < 9;
        i.created.hour().ge(12) => i.created.hour() >= 12;
        i.created.minute().lt(30) => i.created.minute() < 30;
        i.created.second().eq(i.opens.second()) => true;
        i.published.year().eq(2024) => i.published.is_some_and(|p| p.year() == 2024);
        i.published.lt(DateOnly::from_date_time(day)) =>
            i.published.is_some_and(|p| p < DateOnly::from_date_time(day));
        i.opens.hour().eq(i.created.hour()) => true;
        i.opens.le(third.opens) => i.opens <= third.opens;
        i.seen.day().eq(5) => i.seen.day() == 5;
        i.seen.hour().eq(0) => true;
        i.seen.eq(third.seen) => i.seen == third.seen;
        i.lasts.eq(third.lasts) => i.lasts == third.lasts;
        i.big.eq(third.big) => i.big == third.big;
        i.big.is_in([1, u64::MAX]) => i.big == 1 || i.big == u64::MAX;
        i.code.eq(third.code) => i.code == third.code;
        i.code.gt(third.code) => i.code.to_string() > third.code.to_string();
        i.data.eq(&[1u8][..]) => i.data == [1];
        (i.price / i.weight.get_value_or_default(2.0).cast::<f64>()).gt(1.0) =>
            i.price / f64::from(i.weight.unwrap_or(2.0)) > 1.0;
        (i.stock / (i.id + 1)).eq(0) => i.stock / (i.id + 1) == 0;
    });
    Ok(())
}

/// A random condition, about properties with few different values.
fn random_condition(random: &mut Random, depth: u32) -> Expression<Item, bool> {
    fn compare<T: query::OrderedValue + Nullability>(
        random: &mut Random,
        a: Expression<Item, T>,
        b: Expression<Item, T>,
    ) -> Expression<Item, bool> {
        match random.next_max(6).unwrap() {
            0 => a.eq(b),
            1 => a.ne(b),
            2 => a.lt(b),
            3 => a.le(b),
            4 => a.gt(b),
            _ => a.ge(b),
        }
    }
    fn number(random: &mut Random, depth: u32) -> Expression<Item, Option<i32>> {
        let i = Item::properties();
        match random.next_max(if depth == 0 { 4 } else { 10 }).unwrap() {
            0 => i.rating + 0,
            1 => i.stock.to_nullable(),
            2 => Expression::constant(None),
            3 => Expression::constant(Some(random.next_max(7).unwrap() - 2)),
            4 => number(random, depth - 1) + number(random, depth - 1),
            5 => number(random, depth - 1) - number(random, depth - 1),
            6 => -number(random, depth - 1),
            7 => {
                let value = text(random, depth - 1).get_value_or_default("p");
                text(random, depth - 1).index_of(value)
            }
            8 => text(random, depth - 1).length(),
            _ => {
                let default = number(random, depth - 1).get_value_or_default(1);
                number(random, depth - 1).get_value_or_default(default).to_nullable()
            }
        }
    }
    fn text(random: &mut Random, depth: u32) -> Expression<Item, Option<String>> {
        let i = Item::properties();
        let constant = ["a", "p", " ", "", "Apple"][random.next_max(5).unwrap() as usize];
        match random.next_max(if depth == 0 { 3 } else { 7 }).unwrap() {
            0 => i.title.trim_end(),
            1 => i.name.to_nullable(),
            2 => Expression::constant(Some(constant.to_owned())),
            3 => {
                let start = number(random, depth - 1).get_value_or_default(1);
                text(random, depth - 1).substring(start, random.next_max(6).unwrap() - 1)
            }
            4 => {
                let length = number(random, depth - 1).get_value_or_default(1);
                text(random, depth - 1).substring(random.next_max(6).unwrap() - 2, length)
            }
            5 => text(random, depth - 1).replace(constant, i.name),
            _ => text(random, depth - 1).trim_start(),
        }
    }
    let i = Item::properties();
    match random.next_max(if depth == 0 { 7 } else { 12 }).unwrap() {
        0 => i.is_active.and(true),
        1 => i.is_new.eq([None, Some(true), Some(false)][random.next_max(3).unwrap() as usize]),
        2 => i.title.contains("a"),
        3 => i.title.is_null_or_empty(),
        4 => {
            let a = number(random, 1);
            let b = number(random, 1);
            compare(random, a, b)
        }
        5 => {
            let list: Vec<Option<i32>> = (0..random.next_max(4).unwrap())
                .map(|_| [None, Some(1), Some(2), Some(5)][random.next_max(4).unwrap() as usize])
                .collect();
            number(random, 1).is_in(list)
        }
        6 => {
            let a = text(random, 2);
            let b = text(random, 1);
            compare(random, a, b)
        }
        7 | 8 => random_condition(random, depth - 1).and(random_condition(random, depth - 1)),
        9 => random_condition(random, depth - 1).or(random_condition(random, depth - 1)),
        10 => !random_condition(random, depth - 1),
        _ => random_condition(random, depth - 1).eq(random_condition(random, depth - 1)),
    }
}

#[tokio::test]
async fn random_conditions_agree_with_the_in_memory_provider() -> Result<()> {
    let f = Fixture::new().await?;
    let mut random = Random::with_seed(7);
    for _ in 0..1500 {
        let condition = random_condition(&mut random, 4);
        let mut results = Vec::new();
        for db in [&f.memory, &f.sqlite] {
            let query = db.items.as_no_tracking().where_(|_| condition.clone()).order_by(|i| i.id);
            results.push(query.to_array_async().await?.iter().map(|i| i.id).collect::<Vec<_>>());
        }
        assert_eq!(results[0], results[1], "{}", f.sqlite.items.where_(|_| condition).to_query_string()?);
    }
    Ok(())
}

#[tokio::test]
async fn operators_are_applied_in_order() -> Result<()> {
    type Operator = fn(&Queryable<Item, NoTracking>) -> Queryable<Item, NoTracking>;
    let f = Fixture::new().await?;
    let queries: [Operator; 16] = [
        |q| q.as_queryable(),
        |q| q.order_by(|i| i.id).skip(3),
        |q| q.order_by_descending(|i| i.id).take(3),
        |q| q.order_by(|i| i.rating).then_by_descending(|i| i.name).then_by(|i| i.id),
        |q| q.order_by(|i| i.name).then_by(|i| i.id).skip(5).take(7),
        |q| q.order_by(|i| i.id).take(20).where_(|i| i.is_active),
        |q| q.order_by(|i| i.id).take(20).where_(|i| i.is_active).skip(2).take(5),
        |q| q.order_by(|i| i.id).take(20).order_by_descending(|i| i.stock).then_by(|i| i.id).take(5),
        |q| q.order_by(|i| i.id).take(20).skip(5).take(100).skip(1),
        |q| q.order_by(|i| i.id).skip(5).where_(|i| i.stock.gt(0)).take(5).where_(|i| i.is_active),
        |q| q.order_by(|i| i.rating.gt(2)).then_by(|i| i.id),
        |q| q.order_by(|i| i.id).take(0),
        |q| q.order_by(|i| i.id).take(3).skip(3),
        |q| q.order_by(|i| i.is_active).where_(|i| i.stock.gt(0)).then_by(|i| i.id),
        |q| q.where_(|i| i.stock.gt(0)).where_(|i| i.is_active.or(i.rating.eq(None))).order_by(|i| i.id),
        |q| q.order_by(|i| i.id).skip(usize::MAX).take(usize::MAX),
    ];
    for (index, operator) in queries.into_iter().enumerate() {
        let (memory, sqlite) = (operator(&f.memory.items.as_no_tracking()), operator(&f.sqlite.items.as_no_tracking()));
        let sql = sqlite.to_query_string()?;
        let expected = memory.to_array_async().await?;
        assert_eq!(sqlite.to_array_async().await?, expected, "{index}: {sql}");
        assert_eq!(memory.count_async().await?, expected.len(), "{index}");
        assert_eq!(sqlite.count_async().await?, expected.len(), "{index}: {sql}");
        assert_eq!(memory.has_any_async().await?, !expected.is_empty(), "{index}");
        assert_eq!(sqlite.has_any_async().await?, !expected.is_empty(), "{index}: {sql}");
        let sum = expected.iter().map(|i| i.stock).sum::<i32>();
        assert_eq!(memory.sum_async(|i| i.stock).await?, sum, "{index}");
        assert_eq!(sqlite.sum_async(|i| i.stock).await?, sum, "{index}: {sql}");
        if index > 0 {
            let last = expected.last().cloned();
            assert_eq!(memory.last_or_default_async().await?, last, "{index}");
            assert_eq!(sqlite.last_or_default_async().await?, last, "{index}: {sql}");
        }
    }
    assert_eq!(f.sqlite.items.as_no_tracking().to_array_async().await?, f.items);
    Ok(())
}

#[tokio::test]
async fn elements() -> Result<()> {
    let f = Fixture::new().await?;
    for db in [&f.memory, &f.sqlite] {
        let sorted = db.items.order_by(|i| i.id);
        let id = |item: Tracked<Item>| item.read().id;
        assert_eq!(id(sorted.first_async().await?), 1);
        assert_eq!(id(sorted.first_where_async(|i| i.id.gt(4)).await?), 5);
        assert_eq!(sorted.first_or_default_where_async(|i| i.id.gt(400)).await?.map(id), None);
        assert_eq!(id(sorted.last_async().await?), 48);
        assert_eq!(id(sorted.last_where_async(|i| i.id.lt(4)).await?), 3);
        assert_eq!(sorted.last_or_default_where_async(|i| i.id.gt(400)).await?.map(id), None);
        assert_eq!(id(db.items.single_where_async(|i| i.id.eq(7)).await?), 7);
        assert_eq!(db.items.single_or_default_where_async(|i| i.id.eq(700)).await?.map(id), None);
        let message = |e: rustnet_system::Exception| {
            assert!(e.is(&ExceptionKind::InvalidOperationException));
            e.message().to_owned()
        };
        let nothing = db.items.where_(|i| i.id.lt(0));
        assert_eq!(message(nothing.first_async().await.unwrap_err()), "Sequence contains no elements");
        assert_eq!(message(nothing.single_async().await.unwrap_err()), "Sequence contains no elements");
        assert_eq!(message(db.items.single_async().await.unwrap_err()), "Sequence contains more than one element");
        assert!(message(db.items.last_async().await.unwrap_err()).contains("'last_async'"));
        assert!(db.items.any_async(|i| i.stock.gt(4)).await?);
        assert!(!db.items.any_async(|i| i.stock.gt(400)).await?);
        assert!(db.items.all_async(|i| i.stock.lt(400)).await?);
        // Null isn't less than anything.
        assert!(!db.items.all_async(|i| i.rating.lt(400)).await?);
        assert_eq!(db.items.count_where_async(|i| i.id.le(10)).await?, 10);
    }
    Ok(())
}

#[tokio::test]
async fn aggregates() -> Result<()> {
    let f = Fixture::new().await?;
    let ratings: Vec<i32> = f.items.iter().filter_map(|i| i.rating).collect();
    let average = f64::from(ratings.iter().sum::<i32>()) / ratings.len() as f64;
    let total: f64 = f.items.iter().map(|i| i.price).sum();
    for db in [&f.memory, &f.sqlite] {
        let nothing = db.items.where_(|i| i.id.lt(0));
        assert_eq!(db.items.min_async(|i| i.stock).await?, -5);
        assert_eq!(db.items.max_async(|i| i.rating).await?, Some(6));
        assert_eq!(db.items.max_async(|i| i.name).await?, "Éclair");
        assert_eq!(db.items.min_async(|i| i.created).await?, f.items.iter().map(|i| i.created).min().unwrap());
        assert_eq!(db.items.max_async(|i| i.stock * 2 + 1).await?, 11);
        assert_eq!(db.items.sum_async(|i| i.rating).await?, ratings.iter().sum::<i32>());
        assert_eq!(db.items.sum_async(|i| i.small).await?, 47 * 48 / 2);
        assert!((db.items.sum_async(|i| i.price).await? - total).abs() < 1e-9);
        assert!((db.items.average_async(|i| i.rating).await?.unwrap() - average).abs() < 1e-9);
        assert_eq!(db.items.average_async(|i| i.id).await?, 24.5);
        let weight: f32 = db.items.where_(|i| i.id.eq(3)).average_async(|i| i.weight).await?.unwrap();
        assert_eq!(weight, 1.0);
        assert_eq!(nothing.sum_async(|i| i.price).await?, 0.0);
        assert_eq!(nothing.sum_async(|i| i.rating).await?, 0);
        assert_eq!(nothing.max_async(|i| i.rating).await?, None);
        assert_eq!(nothing.max_async(|i| i.stock.to_nullable()).await?, None);
        assert_eq!(nothing.average_async(|i| i.rating).await?, None);
        for error in [
            nothing.max_async(|i| i.stock).await.unwrap_err(),
            nothing.average_async(|i| i.price).await.map(|_| 0).unwrap_err(),
        ] {
            assert_eq!(error.message(), "Sequence contains no elements");
        }
        let error = db.items.sum_async(|i| i.stock * i.stock + 2_000_000_000).await.unwrap_err();
        assert!(error.is(&ExceptionKind::OverflowException), "{error}");
        // The first 20, not all.
        assert_eq!(db.items.order_by(|i| i.id).take(20).max_async(|i| i.id).await?, 20);
    }
    Ok(())
}

#[tokio::test]
async fn sql() -> Result<()> {
    let database = TempDatabase::new();
    #[derive(Entity, Default)]
    struct Blog {
        id: i32,
        url: String,
        rating: Option<i32>,
        is_active: bool,
    }
    #[derive(DbContext)]
    struct Blogs {
        context: DbContext,
        blogs: DbSet<Blog>,
    }
    let lines = Lines::default();
    let options = DbContextOptionsBuilder::new()
        .use_sqlite(database.connection_string())
        .use_logger_factory(Arc::new(lines.clone()))
        .options();
    let db = Blogs::new(options)?;
    db.database().ensure_created_async().await?;
    lines.take("");
    const COLUMNS: &str = r#"SELECT "b"."id", "b"."url", "b"."rating", "b"."is_active""#;
    let conditions: [(Expression<Blog, bool>, &str); 16] = {
        let b = Blog::properties();
        [
            (b.is_active.and(true), r#""b"."is_active" AND @p0"#),
            (!b.is_active & b.id.gt(1), r#"NOT "b"."is_active" AND "b"."id" > @p0"#),
            (!(b.id.gt(1).or(b.rating.gt(1))), r#""b"."id" <= @p0 AND ("b"."rating" <= @p1 OR "b"."rating" IS NULL)"#),
            (b.rating.eq(1), r#""b"."rating" = @p0"#),
            (b.rating.ne(1), r#""b"."rating" <> @p0 OR "b"."rating" IS NULL"#),
            (b.rating.eq(None), r#""b"."rating" IS NULL"#),
            (b.rating.eq(b.rating), r#""b"."rating" = "b"."rating" OR "b"."rating" IS NULL AND "b"."rating" IS NULL"#),
            (((b.id + 1) * 2).eq(-b.id), r#"("b"."id" + @p0) * @p1 = -"b"."id""#),
            (b.id.is_in([1, 2, 3]), r#""b"."id" IN (@p0, @p1, @p2)"#),
            (b.id.is_in(1..=7), r#""b"."id" IN (@p0, @p1, @p2, @p3, @p4, @p5, @p6, @p7, @p8, @p9)"#),
            (!b.rating.is_in([1]), r#""b"."rating" NOT IN (@p0) OR "b"."rating" IS NULL"#),
            (b.id.is_in([] as [i32; 0]), "1 = 0"),
            (b.url.starts_with("a"), r#""b"."url" GLOB @p0"#),
            (b.url.contains("a"), r#"instr("b"."url", @p0) > 0"#),
            (b.url.like_with_escape("a", '!'), r#""b"."url" LIKE @p0 ESCAPE @p1"#),
            (b.is_active.eq(b.rating.gt(1)), r#""b"."is_active" = (("b"."rating" > @p0) IS TRUE)"#),
        ]
    };
    for (condition, expected) in conditions {
        db.blogs.where_(|_| condition).load_async().await?;
        assert_eq!(lines.sql(), [format!("{COLUMNS}\nFROM \"blogs\" AS \"b\"\nWHERE {expected};")]);
    }

    db.blogs.order_by_descending(|b| b.rating).then_by(|b| b.url).skip(5).take(10).load_async().await?;
    db.blogs.skip(5).load_async().await?;
    db.blogs.where_(|b| b.id.gt(1)).first_or_default_async().await?;
    db.blogs.order_by(|b| b.id).take(5).where_(|b| b.is_active).load_async().await?;
    db.blogs.order_by(|b| b.id).count_async().await?;
    db.blogs.order_by(|b| b.id).take(5).count_async().await?;
    db.blogs.any_async(|b| b.id.gt(1)).await?;
    db.blogs.sum_async(|b| b.id).await?;
    db.blogs.average_async(|b| b.rating).await?;
    assert_eq!(
        lines.sql(),
        [
            format!(
                "{COLUMNS}\nFROM \"blogs\" AS \"b\"\nORDER BY \"b\".\"rating\" DESC, \"b\".\"url\"\nLIMIT @p0 OFFSET \
                 @p1;"
            ),
            format!("{COLUMNS}\nFROM \"blogs\" AS \"b\"\nLIMIT -1 OFFSET @p0;"),
            format!("{COLUMNS}\nFROM \"blogs\" AS \"b\"\nWHERE \"b\".\"id\" > @p0\nLIMIT @p1;"),
            format!(
                "{}\nFROM (\n    {COLUMNS}\n    FROM \"blogs\" AS \"b\"\n    ORDER BY \"b\".\"id\"\n    LIMIT @p0\n) \
                 AS \"b0\"\nWHERE \"b0\".\"is_active\"\nORDER BY \"b0\".\"id\";",
                COLUMNS.replace("\"b\"", "\"b0\"")
            ),
            "SELECT COUNT(*)\nFROM \"blogs\" AS \"b\";".into(),
            "SELECT COUNT(*)\nFROM (\n    SELECT 1\n    FROM \"blogs\" AS \"b\"\n    LIMIT @p0\n) AS \"b0\";".into(),
            "SELECT EXISTS (\n    SELECT 1\n    FROM \"blogs\" AS \"b\"\n    WHERE \"b\".\"id\" > @p0);".into(),
            "SELECT COALESCE(SUM(\"b\".\"id\"), 0)\nFROM \"blogs\" AS \"b\";".into(),
            "SELECT AVG(CAST(\"b\".\"rating\" AS REAL))\nFROM \"blogs\" AS \"b\";".into(),
        ]
    );
    // The value isn't shown, because sensitive data logging is off.
    assert_eq!(
        db.blogs.where_(|b| b.url.eq("secret")).to_query_string()?,
        format!("-- @p0='?' (Size = 6)\n{COLUMNS}\nFROM \"blogs\" AS \"b\"\nWHERE \"b\".\"url\" = @p0;")
    );
    Ok(())
}

#[tokio::test]
async fn long_lists_work() -> Result<()> {
    let f = Fixture::new().await?;
    // More than SQLite has parameters for.
    let numbers: Vec<i32> = (0..40_000).map(|n| n * 2).collect();
    assert_eq!(f.sqlite.items.count_where_async(|i| i.id.is_in(&numbers) & i.stock.lt(100)).await?, 24);
    let names: Vec<String> = (0..40_000).map(|n| format!("x'{n}")).chain(["it's".into(), "a\0".into()]).collect();
    assert_eq!(f.sqlite.items.count_where_async(|i| i.name.is_in(&names)).await?, 4);
    let prices = (0..40_000).map(|n| f64::from(n) * 0.75).chain([f64::INFINITY, f64::NEG_INFINITY, 1e300, 1e-300]);
    assert_eq!(f.sqlite.items.count_where_async(|i| i.price.is_in(prices)).await?, 48);
    let longs = (0..40_000i64).chain([i64::MIN, i64::MAX]);
    assert_eq!(f.sqlite.items.count_where_async(|i| i.id.cast::<i64>().is_in(longs)).await?, 48);
    let blobs = (0..40_000u32).map(|n| n.to_be_bytes().to_vec()).chain([vec![1]]);
    let expected = f.items.iter().filter(|i| i.data == [1]).count();
    assert_eq!(f.sqlite.items.count_where_async(|i| i.data.is_in(blobs)).await?, expected);
    // The padding doesn't matter near the limit.
    assert_eq!(f.sqlite.items.count_where_async(|i| i.id.is_in(0..32_766)).await?, 48);
    assert_eq!(f.sqlite.items.count_where_async(|i| i.id.is_in(0..32_760) & i.id.lt(5)).await?, 4);
    Ok(())
}

#[tokio::test]
async fn what_sqlite_can_not_sort_is_an_error() -> Result<()> {
    let f = Fixture::new().await?;
    let items = &f.sqlite.items;
    let errors = [
        items.order_by(|i| i.big).load_async().await.unwrap_err(),
        items.where_(|i| i.lasts.gt(TimeSpan::default())).load_async().await.unwrap_err(),
        items.max_async(|i| i.seen).await.unwrap_err(),
        items.where_(|i| (i.big + 1).eq(5)).load_async().await.unwrap_err(),
        items.where_(|i| i.big.cast::<f64>().gt(5.0)).load_async().await.unwrap_err(),
    ];
    for error in errors {
        assert!(error.is(&ExceptionKind::NotSupportedException), "{error}");
        assert!(error.message().contains("rustnet-entity-framework-core-sqlite"), "{error}");
    }
    // The in-memory provider can.
    assert_eq!(f.memory.items.max_async(|i| i.big).await?, u64::MAX);
    Ok(())
}

#[tokio::test]
async fn tracking() -> Result<()> {
    let f = Fixture::new().await?;
    for db in [&f.memory, &f.sqlite] {
        let query = db.items.where_(|i| i.id.le(3)).order_by(|i| i.id);
        let plain: Vec<Item> = query.as_no_tracking().to_array_async().await?;
        assert_eq!(plain, f.items[..3]);
        assert_eq!(db.items.local()?.count(), 0);

        let tracked = query.to_list_async().await?;
        tracked[0].write().stock = 77;
        // The database decides, but the instance and its changes stay.
        let again = db.items.where_(|i| i.id.eq(1) & i.stock.ne(77)).single_async().await?;
        assert!(Tracked::ptr_eq(&tracked[0], &again));
        assert_eq!(again.read().stock, 77);
        assert_eq!(db.items.local()?.count(), 3);
        assert_eq!(db.save_changes_async().await?, 1);
        assert_eq!(query.as_no_tracking().as_tracking().first_async().await?.read().stock, 77);
        assert_eq!(db.items.as_no_tracking().first_where_async(|i| i.stock.eq(77)).await?.id, 1);
    }
    Ok(())
}

#[tokio::test]
async fn a_view_is_read_through_a_keyless_type() -> Result<()> {
    let f = Fixture::new().await?;
    let db = &f.sqlite;
    assert!(!db.database().generate_create_script()?.contains("popular"));
    let view = "CREATE VIEW popular_items AS SELECT name, rating FROM items WHERE rating >= 5";
    f._database.raw().execute_batch(view).unwrap();
    let expected = f.items.iter().filter(|i| i.rating.is_some_and(|r| r >= 5)).count();
    let popular = db.popular.order_by(|p| p.name).to_list_async().await?;
    assert_eq!(popular.count(), expected);
    assert_eq!(db.popular.as_no_tracking().where_(|p| p.rating.eq(6)).first_async().await?.rating, 6);
    // Rows without a key can't be told apart, so they aren't tracked.
    assert_eq!(db.entry(&popular[0])?.state(), EntityState::Detached);
    // The columns of a view can always be null, so they don't tell whether there is a row.
    let pairs = db.items.as_no_tracking().left_join(&db.popular, |i| i.name, |p| p.name, |i, p| (i, p));
    assert!(pairs.to_query_string()?.contains("LEFT JOIN (\n    SELECT \"p\".\"name\", \"p\".\"rating\", "));
    for (item, popular) in pairs.to_array_async().await? {
        let is_popular = f.items.iter().any(|i| i.name == item.name && i.rating >= Some(5));
        assert_eq!(popular.is_some(), is_popular);
    }
    assert_eq!(db.change_tracker().entries()?.into_iter().count(), 0);
    assert!(db.popular.add(Popular::default()).unwrap_err().message().contains("does not have a primary key"));
    assert!(db.popular.remove(popular[0].clone()).is_err());
    assert!(db.popular.find_async(1).await.unwrap_err().message().contains("does not have a primary key"));
    assert!(db.entry(&popular[0])?.get_database_values_async().await.is_err());
    Ok(())
}

#[tokio::test]
async fn a_canceled_query_stops() -> Result<()> {
    let f = Fixture::new().await?;
    let source = CancellationTokenSource::new();
    let query = f.sqlite.items.where_(|i| i.id.gt(0)).with_cancellation(&source.token());
    assert_eq!(query.count_async().await?, 48);
    source.cancel();
    assert!(query.count_async().await.unwrap_err().is(&ExceptionKind::OperationCanceledException));
    assert!(query.take(1).to_list_async().await.is_err());
    assert_eq!(f.sqlite.items.count_async().await?, 48);
    Ok(())
}

#[tokio::test]
async fn starts_with_uses_an_index() -> Result<()> {
    let f = Fixture::new().await?;
    let raw = f._database.raw();
    raw.execute_batch("CREATE INDEX names ON items (name)").unwrap();
    f.sqlite.items.where_(|i| i.name.starts_with("app")).load_async().await?;
    let sql = f.lines.sql().pop().unwrap();
    let plan: String = raw.query_row(&format!("EXPLAIN QUERY PLAN {sql}"), ["app*"], |row| row.get("detail")).unwrap();
    assert!(plan.contains("USING INDEX names (name>? AND name<?)"), "{plan}");
    Ok(())
}

#[tokio::test]
async fn division_by_zero_is_null() -> Result<()> {
    let f = Fixture::new().await?;
    let items = &f.sqlite.items;
    let count = items.count_async().await?;
    let zeros = f.items.iter().filter(|i| i.stock == 0).count();
    type Condition = fn(&<Item as Entity>::Properties) -> Expression<Item, bool>;
    let conditions: [Condition; 5] = [
        |i| (i.price / 0.0).gt(1.0),
        |i| (i.stock / 0).eq(12345),
        |i| (i.stock % (i.stock * 0)).is_in([12345]),
        |i| (i.price / (i.price * 0.0)).to_nullable().eq(1.0),
        |i| ((i.stock / 0).gt(1)).eq(true),
    ];
    for (index, condition) in conditions.into_iter().enumerate() {
        assert_eq!(items.count_where_async(|i| condition(&i)).await?, 0, "{index}");
        assert_eq!(items.count_where_async(|i| !condition(&i)).await?, count, "{index}");
        assert!(!items.all_async(|i| condition(&i)).await?, "{index}");
    }
    assert_eq!(items.count_where_async(|i| (i.stock / i.stock).ne(1)).await?, zeros);
    // Nor does it equal null.
    let count = items.count_where_async(|i| (i.price / 0.0).eq(i.weight.cast::<f64>())).await?;
    assert_eq!(count, 0);
    assert_eq!(items.max_async(|i| (i.stock / 0).to_nullable()).await?, None);
    Ok(())
}

#[tokio::test]
async fn long_conditions_do_not_overflow_the_stack() -> Result<()> {
    let f = Fixture::new().await?;
    for db in [&f.memory, &f.sqlite] {
        let any = (0..5_000).fold(Expression::constant(false), |c, n| c.or(Item::properties().id.eq(n * 2)));
        assert_eq!(db.items.count_where_async(|_| any.clone()).await?, 24, "{:?}", db.database());
        assert_eq!(db.items.count_where_async(|_| !any).await?, 24);
        let all = (0..5_000).fold(Expression::constant(true), |c, n| Item::properties().id.ne(n * 2).and(c));
        assert_eq!(db.items.count_where_async(|_| all).await?, 24);

        let sum = |count| (0..count).fold(Item::properties().id + 0, |sum, _| sum + 1);
        assert_eq!(db.items.max_async(|_| sum(250)).await?, 48 + 250);
        for error in [
            db.items.max_async(|_| sum(5_000)).await.unwrap_err(),
            db.items.order_by(|_| sum(5_000)).load_async().await.unwrap_err(),
            db.items.where_(|_| sum(5_000).gt(1)).load_async().await.unwrap_err(),
        ] {
            assert!(error.is(&ExceptionKind::InvalidOperationException), "{error}");
            assert!(error.message().contains("too many nested operations"), "{error}");
        }
    }
    Ok(())
}

#[tokio::test]
async fn texts_with_null_characters() -> Result<()> {
    let f = Fixture::new().await?;
    for db in [&f.memory, &f.sqlite] {
        db.items.add(Item { name: "a\0b\u{e9}".into(), title: Some("\u{e9}".into()), ..Default::default() })?;
        db.save_changes_async().await?;
        let items = &db.items;
        assert_eq!(items.count_where_async(|i| i.name.starts_with("a\0b")).await?, 1);
        assert_eq!(items.count_where_async(|i| i.name.starts_with("a\0c")).await?, 0);
        assert_eq!(items.count_where_async(|i| i.name.ends_with("b\u{e9}")).await?, 1);
        assert_eq!(
            items
                .count_where_async(|i| i.name.ends_with(i.title.get_value_or_default("?")) & i.name.contains("\0"))
                .await?,
            1
        );
        assert_eq!(items.count_where_async(|i| i.name.contains("\0b")).await?, 1);
    }
    Ok(())
}

#[tokio::test]
async fn whole_numbers_in_other_columns_are_divided_as_floats() -> Result<()> {
    #[derive(Entity, Default)]
    struct Line {
        id: i32,
        #[column(type_name = "decimal(10,2)")]
        price: f64,
        #[column(type_name = "decimal(10,2)")]
        count: f64,
    }
    #[derive(Entity, Default)]
    #[keyless]
    struct SlimLine {
        price: f64,
    }
    #[derive(DbContext)]
    struct Lines {
        context: DbContext,
        lines: DbSet<Line>,
        slim: DbSet<SlimLine>,
    }
    impl Lines {
        fn on_model_creating(model: &mut ModelBuilder) -> Result<()> {
            // From the table of another type.
            model.entity::<SlimLine>().to_view("lines");
            Ok(())
        }
    }
    let database = TempDatabase::new();
    let db = Lines::new(DbContextOptionsBuilder::new().use_sqlite(database.connection_string()).options())?;
    db.database().ensure_created_async().await?;
    db.lines.add(Line { price: 1.0, count: 2.0, ..Default::default() })?;
    db.save_changes_async().await?;
    assert_eq!(db.lines.max_async(|l| l.price / l.count).await?, 0.5);
    assert_eq!(db.lines.max_async(|l| l.price / 2.0).await?, 0.5);
    assert_eq!(db.lines.max_async(|l| (l.price + l.price) / (l.count + l.price)).await?, 2.0 / 3.0);
    assert_eq!(db.slim.single_async().await?.read().price, 1.0);
    Ok(())
}

#[tokio::test]
async fn a_query_string_has_no_sql_of_values() -> Result<()> {
    let f = Fixture::new().await?;
    let query = f.sqlite.items.where_(|i| i.name.eq("x\r\nDROP TABLE items; --"));
    let text = query.to_query_string()?;
    assert!(text.starts_with("-- @p0='x\\r\\nDROP TABLE items; --' (Size = 23)\nSELECT "), "{text}");
    Ok(())
}

#[tokio::test]
async fn infinity() -> Result<()> {
    let f = Fixture::new().await?;
    for db in [&f.memory, &f.sqlite] {
        db.items.add(Item { price: f64::INFINITY, ..Default::default() })?;
        db.save_changes_async().await?;
        let (items, name) = (&db.items, format!("{:?}", db.database()));
        assert_eq!(items.count_where_async(|i| (i.price - i.price).ne(0.0)).await?, 1, "{name}");
        assert_eq!(items.count_where_async(|i| !(i.price - i.price).gt(0.0)).await?, 49, "{name}");
        assert_eq!(items.count_where_async(|i| !(i.price * 0.0).eq(0.0)).await?, 1, "{name}");
        assert_eq!(items.count_where_async(|i| (i.price / 2.0 + 1.0).gt(1e300)).await?, 1, "{name}");
        assert!(!items.all_async(|i| (i.price - i.price).eq(0.0)).await?, "{name}");
    }
    Ok(())
}

#[tokio::test]
async fn many_calls_of_where() -> Result<()> {
    let f = Fixture::new().await?;
    for db in [&f.memory, &f.sqlite] {
        let mut query = db.items.as_no_tracking();
        for n in 0..3_000 {
            query = query.where_(|i| i.id.ne(n * 2));
        }
        assert_eq!(query.count_async().await?, 24, "{:?}", db.database());
    }
    Ok(())
}

#[tokio::test]
async fn long_lists_are_not_logged() -> Result<()> {
    let database = TempDatabase::new();
    let lines = Lines::default();
    let options = DbContextOptionsBuilder::new()
        .use_sqlite(database.connection_string())
        .use_logger_factory(Arc::new(lines.clone()))
        .options();
    let db = Db::new(options)?;
    db.database().ensure_created_async().await?;
    lines.take("");
    let names: Vec<String> = (0..40_000).map(|n| format!("secret{n}")).collect();
    let query = db.items.where_(|i| i.name.is_in(&names) & i.id.gt(0));
    query.count_async().await?;
    let expected = "WHERE \"i\".\"name\" IN ('?', ...) AND \"i\".\"id\" > @p0;";
    let sql = lines.sql();
    assert!(sql.len() == 1 && sql[0].ends_with(expected), "{sql:?}");
    let text = query.to_query_string()?;
    assert!(text.ends_with(expected), "{text}");

    // Errors neither.
    database.raw().execute_batch("CREATE VIEW popular_items AS SELECT name FROM items").unwrap();
    let error = db.popular.where_(|p| p.name.is_in(&names)).load_async().await.unwrap_err();
    assert!(error.message().contains("no such column"), "{}", &error.message()[..100]);
    assert!(!format!("{error:?}").contains("secret"));
    assert_eq!(error.sqlite_error_code(), Some(1));
    Ok(())
}

#[tokio::test]
async fn views_with_a_key() -> Result<()> {
    #[derive(Debug, Entity, Default)]
    struct Summary {
        #[column(type_name = "BIGINT")]
        id: i64,
        name: String,
    }
    #[derive(DbContext)]
    struct Summaries {
        context: DbContext,
        summaries: DbSet<Summary>,
    }
    impl Summaries {
        fn on_model_creating(model: &mut ModelBuilder) -> Result<()> {
            model.entity::<Summary>().to_view("summaries");
            Ok(())
        }
    }
    let database = TempDatabase::new();
    let sqlite = DbContextOptionsBuilder::new().use_sqlite(database.connection_string()).options();
    let memory = DbContextOptionsBuilder::new()
        .use_in_memory_database_with("views", |o| o.database_root(&InMemoryDatabaseRoot::new()))
        .options();
    for options in [sqlite, memory] {
        let db = Summaries::new(options)?;
        db.database().ensure_created_async().await?;
        db.summaries.add(Summary { id: 1, ..Default::default() })?;
        let error = db.save_changes_async().await.unwrap_err();
        assert!(error.message().contains("'Summary' is not mapped to a table"), "{error}");
        // The context can go on.
        for entry in &db.change_tracker().entries()? {
            entry.set_state(EntityState::Detached)?;
        }
        assert_eq!(db.save_changes_async().await?, 0);
    }
    Ok(())
}

#[tokio::test]
async fn a_view_without_key_values() -> Result<()> {
    #[derive(Debug, Entity, Default)]
    struct Row {
        #[key]
        id: Option<i32>,
        name: String,
    }
    #[derive(DbContext)]
    struct Rows {
        context: DbContext,
        rows: DbSet<Row>,
    }
    impl Rows {
        fn on_model_creating(model: &mut ModelBuilder) -> Result<()> {
            model.entity::<Row>().to_view("rows");
            Ok(())
        }
    }
    let database = TempDatabase::new();
    let raw = database.raw();
    raw.execute_batch("CREATE VIEW rows AS SELECT NULL AS id, 'a' AS name UNION ALL SELECT NULL, 'b'").unwrap();
    let db = Rows::new(DbContextOptionsBuilder::new().use_sqlite(database.connection_string()).options())?;
    // Both would be the same entity.
    let error = db.rows.load_async().await.unwrap_err();
    assert!(error.message().contains("'id'"), "{error}");
    let rows = db.rows.as_no_tracking().order_by(|r| r.name).to_array_async().await?;
    assert_eq!(rows.iter().map(|r| &*r.name).collect::<Vec<_>>(), ["a", "b"]);
    Ok(())
}

/// Columns whose types store values in another way than usual.
#[derive(Entity, Default)]
struct Product {
    product_id: i32,
    #[column(type_name = "decimal(18, 2)")]
    price: Decimal,
    #[column(type_name = "numeric")]
    code: String,
    #[column(type_name = "varchar(10)")]
    stock: i32,
    #[column(type_name = "text")]
    weight: Option<f64>,
    #[column(type_name = "TEXT")]
    exact: Decimal,
    exact_too: Decimal,
    #[column(type_name = "datetime")]
    sold: DateTime,
}

type Columns = <Product as query::QueryElement>::Expressions<Product>;

#[derive(DbContext)]
struct Shop {
    context: DbContext,
    products: DbSet<Product>,
}

#[tokio::test]
async fn computed_values_are_compared_like_their_columns() -> Result<()> {
    let database = TempDatabase::new();
    let db = Shop::new(database.options())?;
    db.database().ensure_created_async().await?;
    let price: Decimal = "1.5".parse()?;
    let day = DateTime::new_hms(2024, 1, 2, 12, 0, 0)?;
    let product = |code: &str| Product { price, code: code.into(), stock: 7, weight: Some(2.0), ..Default::default() };
    db.products.add_range([product("42"), product("x")])?;
    db.save_changes_async().await?;
    let products = &db.products;

    let same = products.where_(|p| Expression::<_, Decimal>::condition(p.product_id.gt(0), p.price, p.price).eq(price));
    assert_eq!(same.count_async().await?, 2);
    let same = products.where_(|p| p.weight.get_value_or_default(1.0).is_in([2.0, 3.0]));
    assert_eq!(same.count_async().await?, 2);
    let all = products.group_by(|p| p.product_id).select(|g| (g.key, g.max(|p| p.code), g.min(|p| p.stock)));
    assert_eq!(all.where_(|r| r.1.eq("42")).count_async().await?, 1);
    assert_eq!(all.where_(|r| r.1.ne("x") & r.2.eq(7) & r.2.lt(10)).count_async().await?, 1);
    // All digits count in a text.
    let exact: Decimal = "0.12345678901234567891".parse()?;
    products.add(Product { price, code: "y".into(), exact, exact_too: exact, sold: day, ..Default::default() })?;
    db.save_changes_async().await?;
    let computed = |p: Columns| Expression::<_, Decimal>::condition(p.product_id.gt(0), p.exact, p.exact);
    let next: Decimal = "0.12345678901234567892".parse()?;
    assert_eq!(products.count_where_async(|p| computed(p).eq(exact)).await?, 1);
    assert_eq!(products.count_where_async(|p| computed(p).eq(next)).await?, 0);
    // Two columns that store the same type in different ways.
    let mixed = |p: Columns| Expression::<_, Decimal>::condition(p.product_id.lt(3), p.price, p.exact_too);
    assert_eq!(products.count_where_async(|p| mixed(p).eq(price)).await?, 2);
    assert_eq!(products.count_where_async(|p| mixed(p).eq(exact)).await?, 1);
    // Constants stay as they are.
    let constants = products.order_by_descending(|p| p.product_id).select(|p| {
        let days = Expression::<_, DateTime>::condition(p.product_id.eq(2), day, day);
        let codes = Expression::<_, String>::condition(p.product_id.eq(2), "z", "007");
        (
            Expression::<_, DateTime>::condition(p.product_id.eq(9), p.sold, days),
            Expression::<_, String>::condition(p.product_id.eq(9), p.code, codes),
        )
    });
    assert_eq!(constants.first_async().await?, (day, "007".to_owned()));
    products.remove(products.first_where_async(|p| p.code.eq("y")).await?)?;
    db.save_changes_async().await?;

    // Also after a subquery.
    let limited = all.order_by(|r| r.0).take(5);
    assert_eq!(limited.where_(|r| r.1.is_in(["42", "x"]) & r.2.gt(6)).count_async().await?, 2);
    let pairs = limited.join(products, |r| (r.1, r.2), |p| (p.code, p.stock), |r, p| (r.0, p.product_id));
    assert_eq!(pairs.order_by(|r| r.0).to_array_async().await?, [(1, 1), (2, 2)]);
    Ok(())
}
