//! Queries. The in-memory provider runs the same ones, and both must agree.

mod common;

use std::sync::Arc;

use common::{Lines, TempDatabase};
use rustnet_entity_framework_core::query::Nullability;
use rustnet_entity_framework_core::*;
use rustnet_entity_framework_core_in_memory::*;
use rustnet_entity_framework_core_postgresql::*;
use rustnet_system::{
    DateOnly, DateTime, DateTimeKind, DateTimeOffset, Decimal, ExceptionKind, Guid, Random, Result, TimeOnly, TimeSpan,
    decimal,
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
    #[precision(18, 3)]
    cost: Decimal,
    tax: Option<Decimal>,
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
            let day = day.specify_kind(DateTimeKind::Utc);
            let created = day.add_ticks(i as i64 * 1_234_567_891_010 % 864_000_000_000).unwrap();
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
                seen: DateTimeOffset::new(day).unwrap(),
                lasts: TimeSpan::from_ticks(i as i64 * 1_000_000),
                cost: Decimal::from_parts(i as u32 * 1375, 0, 0, i % 5 == 1, 3).unwrap(),
                tax: (i % 4 != 1).then(|| Decimal::from(i as i64) / 8),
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
    database: TempDatabase,
    npgsql: Db,
    memory: Db,
    items: Vec<Item>,
    lines: Lines,
}

impl Fixture {
    async fn new() -> Result<Option<Self>> {
        let Some(database) = TempDatabase::create().await else { return Ok(None) };
        let lines = Lines::default();
        let options = DbContextOptionsBuilder::new()
            // As in memory.
            .use_npgsql_with(database.connection_string(), |o| o.reverse_null_ordering(true))
            .use_logger_factory(Arc::new(lines.clone()))
            .enable_sensitive_data_logging()
            .options();
        let npgsql = Db::new(options)?;
        npgsql.database().ensure_created_async().await?;
        let memory = DbContextOptionsBuilder::new()
            .use_in_memory_database_with("queries", |o| o.database_root(&InMemoryDatabaseRoot::new()))
            .options();
        let memory = Db::new(memory)?;
        for db in [&npgsql, &memory] {
            db.items.add_range(items())?;
            db.save_changes_async().await?;
            db.change_tracker().clear();
        }
        let items = items().into_iter().enumerate().map(|(i, item)| Item { id: i as i32 + 1, ..item }).collect();
        lines.take("");
        Ok(Some(Self { database, npgsql, memory, items, lines }))
    }

    /// Checks a condition, and its opposite, against the same one in Rust.
    async fn check(&self, name: &str, condition: Expression<Item, bool>, expected: impl Fn(&Item) -> bool) {
        for negate in [false, true] {
            let ids = self.items.iter().filter(|i| expected(i) != negate).map(|i| i.id).collect::<Vec<_>>();
            for db in [&self.memory, &self.npgsql] {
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
    let Some(f) = Fixture::new().await? else { return Ok(()) };
    let none: Option<i32> = None;
    let day = DateTime::new(2025, 3, 4)?.specify_kind(DateTimeKind::Utc);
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
        i.title.starts_with("") => i.title.is_some();
        i.name.starts_with(i.title.get_value_or_default("?")) =>
            i.title.as_ref().is_some_and(|t| i.name.starts_with(t.as_str()));
        i.name.ends_with("b") => i.name.ends_with('b');
        i.name.ends_with("") => true;
        i.name.ends_with("a longer text than any name") => false;
        i.title.ends_with("e") => i.title.as_ref().is_some_and(|t| t.ends_with('e'));
        i.name.ends_with(i.title.get_value_or_default("?")) =>
            i.title.as_ref().is_some_and(|t| i.name.ends_with(t.as_str()));
        i.name.ends_with("\\") => false;
        i.name.contains("%") => i.name.contains('%');
        i.name.ends_with("_b") => i.name == "a_b";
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
        (Expression::constant("a".to_owned()) + "b").eq(i.name) => i.name == "ab";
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
        i.lasts.gt(third.lasts) => i.lasts > third.lasts;
        i.seen.gt(third.seen) => i.seen > third.seen;
        i.cost.eq(third.cost) => i.cost == third.cost;
        i.cost.lt(decimal!(20.5)) => i.cost < decimal!(20.5);
        i.cost.is_in([third.cost, decimal!(5.5)]) => i.cost == third.cost || i.cost == decimal!(5.5);
        (i.cost * 2 + 1).ge(i.tax) => i.tax.is_some_and(|t| i.cost * 2 + 1 >= t);
        (i.cost - i.tax.get_value_or_default(decimal!(0.125))).gt(decimal!(30)) =>
            i.cost - i.tax.unwrap_or(decimal!(0.125)) > decimal!(30);
        (-i.cost).eq(decimal!(1.375)) => i.cost == decimal!(-1.375);
        (i.cost / 4).lt(1) => i.cost / 4 < 1;
        i.cost.cast::<i32>().eq(5) => i.cost.truncate() == 5;
        i.cost.cast::<f64>().gt(20.5) => i.cost > decimal!(20.5);
        i.stock.cast::<Decimal>().eq(i.tax) => i.tax == Some(Decimal::from(i.stock));
        (i.big / 2).gt(10) => i.big / 2 > 10;
        (i.big % 10).eq(3) => i.big % 10 == 3;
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
    let Some(f) = Fixture::new().await? else { return Ok(()) };
    let mut random = Random::with_seed(7);
    for _ in 0..1500 {
        let condition = random_condition(&mut random, 4);
        let mut results = Vec::new();
        for db in [&f.memory, &f.npgsql] {
            let query = db.items.as_no_tracking().where_(|_| condition.clone()).order_by(|i| i.id);
            results.push(query.to_array_async().await?.iter().map(|i| i.id).collect::<Vec<_>>());
        }
        assert_eq!(results[0], results[1], "{}", f.npgsql.items.where_(|_| condition).to_query_string()?);
    }
    Ok(())
}

#[tokio::test]
async fn operators_are_applied_in_order() -> Result<()> {
    type Operator = fn(&Queryable<Item, NoTracking>) -> Queryable<Item, NoTracking>;
    let Some(f) = Fixture::new().await? else { return Ok(()) };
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
        let (memory, npgsql) = (operator(&f.memory.items.as_no_tracking()), operator(&f.npgsql.items.as_no_tracking()));
        let sql = npgsql.to_query_string()?;
        let expected = memory.to_array_async().await?;
        assert_eq!(npgsql.to_array_async().await?, expected, "{index}: {sql}");
        assert_eq!(memory.count_async().await?, expected.len(), "{index}");
        assert_eq!(npgsql.count_async().await?, expected.len(), "{index}: {sql}");
        assert_eq!(memory.has_any_async().await?, !expected.is_empty(), "{index}");
        assert_eq!(npgsql.has_any_async().await?, !expected.is_empty(), "{index}: {sql}");
        let sum = expected.iter().map(|i| i.stock).sum::<i32>();
        assert_eq!(memory.sum_async(|i| i.stock).await?, sum, "{index}");
        assert_eq!(npgsql.sum_async(|i| i.stock).await?, sum, "{index}: {sql}");
        if index > 0 {
            let last = expected.last().cloned();
            assert_eq!(memory.last_or_default_async().await?, last, "{index}");
            assert_eq!(npgsql.last_or_default_async().await?, last, "{index}: {sql}");
        }
    }
    assert_eq!(f.npgsql.items.as_no_tracking().to_array_async().await?, f.items);
    Ok(())
}

#[tokio::test]
async fn elements() -> Result<()> {
    let Some(f) = Fixture::new().await? else { return Ok(()) };
    for db in [&f.memory, &f.npgsql] {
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
    let Some(f) = Fixture::new().await? else { return Ok(()) };
    let ratings: Vec<i32> = f.items.iter().filter_map(|i| i.rating).collect();
    let average = f64::from(ratings.iter().sum::<i32>()) / ratings.len() as f64;
    let costs: Decimal = f.items.iter().map(|i| i.cost).sum();
    let total: f64 = f.items.iter().map(|i| i.price).sum();
    for db in [&f.memory, &f.npgsql] {
        let nothing = db.items.where_(|i| i.id.lt(0));
        assert_eq!(db.items.min_async(|i| i.stock).await?, -5);
        assert_eq!(db.items.max_async(|i| i.rating).await?, Some(6));
        assert_eq!(db.items.max_async(|i| i.name).await?, "Éclair");
        assert_eq!(db.items.min_async(|i| i.created).await?, f.items.iter().map(|i| i.created).min().unwrap());
        assert_eq!(db.items.max_async(|i| i.stock * 2 + 1).await?, 11);
        assert_eq!(db.items.sum_async(|i| i.rating).await?, ratings.iter().sum::<i32>());
        assert_eq!(db.items.sum_async(|i| i.small).await?, 47 * 48 / 2);
        assert!((db.items.sum_async(|i| i.price).await? - total).abs() < 1e-9);
        assert_eq!(db.items.sum_async(|i| i.cost).await?, costs);
        assert_eq!(nothing.sum_async(|i| i.tax).await?, 0);
        assert_eq!(db.items.max_async(|i| i.cost).await?, decimal!(64.625));
        assert_eq!(db.items.average_async(|i| i.cost).await?.round_digits(10)?, (costs / 48).round_digits(10)?);
        assert_eq!(db.items.max_async(|i| i.code).await?, f.items.iter().map(|i| i.code).max().unwrap());
        assert_eq!(db.items.min_async(|i| i.code).await?, f.items.iter().map(|i| i.code).min().unwrap());
        assert_eq!(db.items.max_async(|i| i.big).await?, u64::MAX);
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
async fn tracking() -> Result<()> {
    let Some(f) = Fixture::new().await? else { return Ok(()) };
    for db in [&f.memory, &f.npgsql] {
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
    let Some(f) = Fixture::new().await? else { return Ok(()) };
    let db = &f.npgsql;
    assert!(!db.database().generate_create_script()?.contains("popular"));
    let view = "CREATE VIEW popular_items AS SELECT name, rating FROM items WHERE rating >= 5";
    f.database.execute(view).await;
    let expected = f.items.iter().filter(|i| i.rating.is_some_and(|r| r >= 5)).count();
    let popular = db.popular.order_by(|p| p.name).to_list_async().await?;
    assert_eq!(popular.count(), expected);
    assert_eq!(db.popular.as_no_tracking().where_(|p| p.rating.eq(6)).first_async().await?.rating, 6);
    // Rows without a key can't be told apart, so they aren't tracked.
    assert_eq!(db.entry(&popular[0])?.state(), EntityState::Detached);
    assert_eq!(db.change_tracker().entries()?.into_iter().count(), 0);
    assert!(db.popular.add(Popular::default()).unwrap_err().message().contains("does not have a primary key"));
    assert!(db.popular.remove(popular[0].clone()).is_err());
    assert!(db.popular.find_async(1).await.unwrap_err().message().contains("does not have a primary key"));
    assert!(db.entry(&popular[0])?.get_database_values_async().await.is_err());
    Ok(())
}

#[tokio::test]
async fn a_canceled_query_stops() -> Result<()> {
    let Some(f) = Fixture::new().await? else { return Ok(()) };
    let source = CancellationTokenSource::new();
    let query = f.npgsql.items.where_(|i| i.id.gt(0)).with_cancellation(&source.token());
    assert_eq!(query.count_async().await?, 48);
    source.cancel();
    assert!(query.count_async().await.unwrap_err().is(&ExceptionKind::OperationCanceledException));
    assert!(query.take(1).to_list_async().await.is_err());
    assert_eq!(f.npgsql.items.count_async().await?, 48);
    Ok(())
}

#[tokio::test]
async fn long_conditions_do_not_overflow_the_stack() -> Result<()> {
    let Some(f) = Fixture::new().await? else { return Ok(()) };
    for db in [&f.memory, &f.npgsql] {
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
async fn a_query_string_has_no_sql_of_values() -> Result<()> {
    let Some(f) = Fixture::new().await? else { return Ok(()) };
    let query = f.npgsql.items.where_(|i| i.name.eq("x\r\nDROP TABLE items; --"));
    let text = query.to_query_string()?;
    assert!(text.starts_with("-- $1='x\\r\\nDROP TABLE items; --' (Size = 23)\nSELECT "), "{text}");
    Ok(())
}

#[tokio::test]
async fn many_calls_of_where() -> Result<()> {
    let Some(f) = Fixture::new().await? else { return Ok(()) };
    for db in [&f.memory, &f.npgsql] {
        let mut query = db.items.as_no_tracking();
        for n in 0..3_000 {
            query = query.where_(|i| i.id.ne(n * 2));
        }
        assert_eq!(query.count_async().await?, 24, "{:?}", db.database());
    }
    Ok(())
}

#[derive(Entity, Default)]
struct Blog {
    id: i32,
    url: String,
    rating: Option<i32>,
    is_active: bool,
    created: DateTime,
    #[column(type_name = "timestamp(3) without time zone")]
    local: DateTime,
}

#[derive(DbContext)]
struct Blogs {
    context: DbContext,
    blogs: DbSet<Blog>,
}

#[tokio::test]
async fn sql() -> Result<()> {
    let Some(database) = TempDatabase::create().await else { return Ok(()) };
    let lines = Lines::default();
    let options = |reverse: bool| {
        DbContextOptionsBuilder::new()
            .use_npgsql_with(database.connection_string(), |o| o.reverse_null_ordering(reverse))
            .use_logger_factory(Arc::new(lines.clone()))
            .options()
    };
    let db = Blogs::new(options(false))?;
    db.database().ensure_created_async().await?;
    lines.take("");
    const COLUMNS: &str = r#"SELECT "b"."id", "b"."url", "b"."rating", "b"."is_active", "b"."created", "b"."local""#;
    let conditions: [(Expression<Blog, bool>, &str); 18] = {
        let b = Blog::properties();
        let part = "date_part('year', \"b\".\"local\")";
        assert_eq!(part.len(), 30);
        [
            (b.is_active.and(true), r#""b"."is_active" AND $1"#),
            (((b.id + 1) * 2).eq(-b.id), r#"("b"."id" + $1) * $2 = -"b"."id""#),
            (b.id.is_in([1, 2, 3]), r#""b"."id" = ANY($1)"#),
            (!b.rating.is_in([1]), r#""b"."rating" <> ALL($1) OR "b"."rating" IS NULL"#),
            (b.id.is_in([] as [i32; 0]), "1 = 0"),
            (b.created.is_in([DateTime::default()]), r#""b"."created" IN ($1)"#),
            (b.url.starts_with("a"), r#""b"."url" LIKE $1"#),
            (b.url.contains("a"), r#""b"."url" LIKE $1"#),
            (b.url.contains(b.url), r#"strpos("b"."url", "b"."url") > 0"#),
            (b.url.starts_with(b.url), r#"left("b"."url", length("b"."url")) = "b"."url""#),
            (b.url.like("a"), r#""b"."url" LIKE $1 ESCAPE ''"#),
            (b.url.like_with_escape("a", '!'), r#""b"."url" LIKE $1 ESCAPE $2"#),
            (b.is_active.eq(b.rating.gt(1)), r#""b"."is_active" = (("b"."rating" > $1) IS TRUE)"#),
            (b.url.trim().eq("a"), r#"btrim("b"."url", E' \t\n\x0B\f\r') = $1"#),
            (
                b.created.year().eq(1),
                r#"CASE "b"."created" AT TIME ZONE 'UTC' WHEN '-infinity' THEN 1 WHEN 'infinity' THEN 9999 ELSE CAST(date_part('year', "b"."created" AT TIME ZONE 'UTC') AS integer) END = $1"#,
            ),
            (
                b.local.year().eq(1),
                r#"CASE "b"."local" WHEN '-infinity' THEN 1 WHEN 'infinity' THEN 9999 ELSE CAST(date_part('year', "b"."local") AS integer) END = $1"#,
            ),
            (
                b.local.second().eq(1),
                r#"CASE "b"."local" WHEN '-infinity' THEN 0 WHEN 'infinity' THEN 59 ELSE CAST(floor(date_part('second', "b"."local")) AS integer) END = $1"#,
            ),
            (
                b.id.cast::<f64>().cast::<i32>().eq(1),
                r#"CAST(trunc(CAST("b"."id" AS double precision)) AS integer) = $1"#,
            ),
        ]
    };
    for (condition, expected) in conditions {
        db.blogs.where_(|_| condition).load_async().await?;
        assert_eq!(lines.sql(), [format!("{COLUMNS}\nFROM \"blogs\" AS \"b\"\nWHERE {expected};")]);
    }
    db.blogs.order_by_descending(|b| b.rating).skip(5).load_async().await?;
    let reversed = Blogs::new(options(true))?;
    reversed.blogs.order_by_descending(|b| b.rating).then_by(|b| b.rating).then_by(|b| b.id).load_async().await?;
    assert_eq!(
        lines.sql(),
        [
            format!("{COLUMNS}\nFROM \"blogs\" AS \"b\"\nORDER BY \"b\".\"rating\" DESC\nOFFSET $1;"),
            format!(
                "{COLUMNS}\nFROM \"blogs\" AS \"b\"\nORDER BY \"b\".\"rating\" DESC NULLS LAST, \"b\".\"rating\" \
                 NULLS FIRST, \"b\".\"id\";"
            ),
        ]
    );
    Ok(())
}

#[tokio::test]
async fn long_lists_work() -> Result<()> {
    let Some(f) = Fixture::new().await? else { return Ok(()) };
    let items = &f.npgsql.items;
    // More than PostgreSQL has parameters for.
    let numbers: Vec<i32> = (0..70_000).map(|n| n * 2).collect();
    assert_eq!(items.count_where_async(|i| i.id.is_in(&numbers) & i.stock.lt(100)).await?, 24);
    let names: Vec<String> =
        (0..70_000).map(|n| format!("x'{n}")).chain(["it's", "", "a\"{\\,}", "null"].map(Into::into)).collect();
    items.add(Item { name: "a\"{\\,}".into(), ..Default::default() })?;
    f.npgsql.save_changes_async().await?;
    assert_eq!(items.count_where_async(|i| i.name.is_in(&names)).await?, 9);
    // These can't be an array, so they are literals.
    let third = f.items[2].created;
    let times =
        (0..70_000).map(|n| DateTime::default().add_ticks(n * 10).unwrap()).map(|t| t.specify_kind(DateTimeKind::Utc));
    f.lines.take("");
    assert_eq!(items.count_where_async(|i| i.created.is_in(times.chain([third])) & i.id.gt(0)).await?, 2);
    let sql = f.lines.sql();
    assert!(sql.len() == 1 && sql[0].starts_with("SELECT COUNT(*)"), "{}", &sql[0][..100]);
    Ok(())
}

/// Every type in a list, which is sent as an array.
#[tokio::test]
async fn lists_of_all_types() -> Result<()> {
    let Some(f) = Fixture::new().await? else { return Ok(()) };
    let items = &f.npgsql.items;
    let third = &f.items[2];
    let weights = f.items.iter().filter(|i| i.weight == f.items[1].weight).count();
    let expected = |matches: &dyn Fn(&Item) -> bool| f.items.iter().filter(|i| matches(i)).count();
    assert_eq!(items.count_where_async(|i| i.weight.is_in([f.items[1].weight, Some(f32::NAN)])).await?, weights);
    let count = items.count_where_async(|i| i.price.is_in([third.price, f64::INFINITY, -1e-300])).await?;
    assert_eq!(count, expected(&|i| i.price == third.price));
    assert_eq!(items.count_where_async(|i| i.is_active.is_in([true])).await?, 24);
    assert_eq!(items.count_where_async(|i| i.code.is_in([third.code])).await?, 1);
    assert_eq!(items.count_where_async(|i| i.opens.is_in([third.opens])).await?, 1);
    assert_eq!(items.count_where_async(|i| i.lasts.is_in([third.lasts, TimeSpan::from_ticks(-10)])).await?, 1);
    assert_eq!(items.count_where_async(|i| i.seen.is_in([third.seen, DateTimeOffset::MAX_VALUE])).await?, 1);
    let count = items.count_where_async(|i| i.published.is_in([third.published, Some(DateOnly::MAX_VALUE)])).await?;
    assert_eq!(count, expected(&|i| i.published == third.published));
    let count = items.count_where_async(|i| i.data.is_in([vec![1u8], vec![b'\\', b'"']])).await?;
    assert_eq!(count, expected(&|i| i.data == [1]));
    assert_eq!(items.count_where_async(|i| i.big.is_in([third.big])).await?, 1);
    assert_eq!(items.count_where_async(|i| i.small.is_in([1, 2])).await?, 2);
    Ok(())
}

#[tokio::test]
async fn like_is_case_sensitive() -> Result<()> {
    let Some(f) = Fixture::new().await? else { return Ok(()) };
    let items = &f.npgsql.items;
    assert_eq!(items.count_where_async(|i| i.name.like("A%")).await?, 4);
    assert_eq!(items.count_where_async(|i| i.name.like("%e_p%")).await?, 4);
    assert_eq!(items.count_where_async(|i| i.name.like("a\\%")).await?, 0);
    Ok(())
}

#[tokio::test]
async fn calculations_without_a_result_are_errors() -> Result<()> {
    let Some(f) = Fixture::new().await? else { return Ok(()) };
    let items = &f.npgsql.items;
    let state = |error: rustnet_system::Exception| error.sql_state().map(str::to_owned);
    let error = items.count_where_async(|i| (i.stock / 0).eq(1)).await.unwrap_err();
    assert_eq!(error.message(), "22012: division by zero");
    assert_eq!(state(error).as_deref(), Some(PostgresErrorCodes::DIVISION_BY_ZERO));
    let error = items.count_where_async(|i| (i.stock + i32::MAX).eq(1)).await.unwrap_err();
    assert_eq!(state(error).as_deref(), Some(PostgresErrorCodes::NUMERIC_VALUE_OUT_OF_RANGE));
    // The connection isn't affected.
    assert_eq!(items.count_async().await?, 48);
    Ok(())
}

#[tokio::test]
async fn nulls_come_last() -> Result<()> {
    let Some(f) = Fixture::new().await? else { return Ok(()) };
    let db = Db::new(f.database.options())?;
    assert_eq!(db.items.order_by(|i| i.rating).last_async().await?.read().rating, None);
    assert_eq!(db.items.order_by_descending(|i| i.rating).first_async().await?.read().rating, None);
    assert_eq!(f.npgsql.items.order_by(|i| i.rating).first_async().await?.read().rating, None);
    assert_eq!(f.npgsql.items.order_by_descending(|i| i.rating).last_async().await?.read().rating, None);
    Ok(())
}

/// An index with the right operator class helps `starts_with`.
#[tokio::test]
async fn starts_with_can_use_an_index() -> Result<()> {
    let Some(f) = Fixture::new().await? else { return Ok(()) };
    let raw = f.database.raw().await;
    let sql = "CREATE INDEX names ON items (name); SET enable_seqscan = off;";
    raw.batch_execute(sql).await.unwrap();
    let text = f.npgsql.items.where_(|i| i.name.starts_with("app")).to_query_string()?;
    let text = text.split_once('\n').unwrap().1.replace("$1", "'app%'");
    let plan: String =
        raw.query(&format!("EXPLAIN {text}"), &[]).await.unwrap().iter().map(|r| r.get::<_, String>(0)).collect();
    assert!(plan.contains("names"), "{plan}");
    Ok(())
}

/// The smallest and the largest values, which the server stores as infinity or
/// can't calculate with in their own type.
#[tokio::test]
async fn limits() -> Result<()> {
    #[derive(Debug, Entity, Default, Clone)]
    struct Limit {
        id: i32,
        level: i16,
        at: DateTime,
        maybe: Option<DateTimeOffset>,
        day: DateOnly,
    }
    #[derive(DbContext)]
    struct Limits {
        context: DbContext,
        limits: DbSet<Limit>,
    }
    let Some(database) = TempDatabase::create().await else { return Ok(()) };
    let smallest = Limit { level: i16::MIN, maybe: Some(DateTimeOffset::MIN_VALUE), ..Default::default() };
    let largest = Limit {
        level: i16::MAX,
        at: DateTime::MAX_VALUE,
        maybe: Some(DateTimeOffset::MAX_VALUE),
        day: DateOnly::MAX_VALUE,
        ..Default::default()
    };
    let usual = Limit { at: DateTime::new(2025, 3, 4)?.specify_kind(DateTimeKind::Utc), ..Default::default() };
    for db in [
        Limits::new(DbContextOptionsBuilder::new().use_in_memory_database("limits").options())?,
        Limits::new(database.options())?,
    ] {
        db.database().ensure_created_async().await?;
        db.limits.add_range([smallest.clone(), largest.clone(), usual.clone()])?;
        db.save_changes_async().await?;
        let ids = |query: Queryable<Limit>| async move {
            let rows = query.order_by(|l| l.id).to_list_async().await?;
            Ok::<_, rustnet_system::Exception>(rows.iter().map(|l| l.read().id).collect::<Vec<_>>())
        };
        let limits = &db.limits;
        assert_eq!(ids(limits.where_(|l| l.at.year().eq(2025))).await?, [3]);
        assert_eq!(ids(limits.where_(|l| l.at.month().ne(3))).await?, [1, 2]);
        assert_eq!(ids(limits.where_(|l| l.at.year().eq(9999).and(l.at.day().eq(31)))).await?, [2]);
        assert_eq!(ids(limits.where_(|l| l.at.hour().eq(23).and(l.at.second().eq(59)))).await?, [2]);
        assert_eq!(ids(limits.where_(|l| l.maybe.year().eq(1))).await?, [1]);
        assert_eq!(ids(limits.where_(|l| l.maybe.year().ne(1))).await?, [2, 3]);
        assert_eq!(ids(limits.where_(|l| l.day.year().eq(1))).await?, [1, 3]);
        assert_eq!(ids(limits.where_(|l| (-l.level).gt(5))).await?, [1]);
        assert_eq!(ids(limits.where_(|l| (l.level - 1).lt(-32768))).await?, [1]);
    }
    Ok(())
}

const WITHOUT_TIME_ZONE: &str = "timestamp without time zone";

#[derive(Entity, Default)]
struct Event {
    id: i32,
    #[column(type_name = "timestamp without time zone")]
    starts: DateTime,
    #[column(type_name = "timestamp without time zone")]
    ends: Option<DateTime>,
    #[column("a_name_that_has_as_many_bytes_as_a_name_can_have_in_postgresql_")]
    name: String,
    created: DateTime,
    #[column(type_name = "varchar(3)")]
    short: String,
    #[column(type_name = "char(3)")]
    fixed: String,
    #[column(type_name = "jsonb")]
    document: String,
    #[timestamp]
    version: u32,
}

#[derive(DbContext)]
struct Events {
    context: DbContext,
    events: DbSet<Event>,
}

/// Values that a query computes keep the type of the columns that they are
/// from.
#[tokio::test]
async fn column_types_in_projections() -> Result<()> {
    let Some(database) = TempDatabase::create().await else { return Ok(()) };
    let connection_string = format!("{};Timezone=America/New_York", database.connection_string());
    let db = Events::new(DbContextOptionsBuilder::new().use_npgsql(connection_string).options())?;
    db.database().ensure_created_async().await?;
    assert!(db.database().generate_create_script()?.contains(WITHOUT_TIME_ZONE));
    let starts = DateTime::new_hms(2024, 1, 2, 5, 0, 0)?;
    let noon = DateTime::new_hms(2024, 1, 2, 12, 0, 0)?;
    let created = DateTime::specify_kind(noon, DateTimeKind::Utc);
    db.events.add(Event { starts, created, name: "a".into(), document: "[1]".into(), ..Default::default() })?;
    db.events.add(Event {
        starts,
        created,
        ends: Some(noon),
        name: "b".into(),
        document: "[2]".into(),
        ..Default::default()
    })?;
    db.save_changes_async().await?;
    let events = db.events.order_by(|e| e.id);

    let ends = events.select(|e| Expression::<_, DateTime>::condition(e.id.eq(1), noon, e.starts));
    assert_eq!(ends.to_array_async().await?, [noon, starts]);
    assert_eq!(ends.select(|e| e.hour()).to_array_async().await?, [12, 5]);
    let ends = events.select(|e| (e.ends.get_value_or_default(e.starts), e.ends.get_value_or_default(noon)));
    assert_eq!(ends.select(|(a, b)| (a.hour(), b.hour())).to_array_async().await?, [(5, 12), (12, 12)]);
    let hours = events.left_join(
        &db.events.where_(|e| e.id.gt(1)),
        |e| e.id,
        |e| e.id,
        |_, e| (e.map(|e| e.ends.get_value_or_default(e.starts)), e.map(|e| e.starts)),
    );
    let hours = hours.select(|(ends, starts)| (ends.hour(), starts.hour()));
    assert_eq!(hours.to_array_async().await?, [(None, None), (Some(12), Some(5))]);
    let latest = db.events.group_by(|_| Expression::constant(1)).select(|g| (g.max(|e| e.starts), g.max(|e| e.ends)));
    let latest = latest.select(|(starts, ends)| (starts.hour(), ends.hour()));
    assert_eq!(latest.single_async().await?, (5, Some(12)));

    let optional = events.select(|e| Expression::<_, Option<DateTime>>::condition(e.id.eq(1), None, e.starts));
    assert_eq!(optional.to_array_async().await?, [None, Some(starts)]);
    let nested = events.select(|e| {
        let constants = Expression::<_, DateTime>::condition(e.id.eq(2), noon, starts);
        Expression::<_, DateTime>::condition(e.id.eq(1), e.starts, constants)
    });
    assert_eq!(nested.select(|n| (n, n.hour())).to_array_async().await?, [(starts, 5), (noon, 12)]);
    let mixed = events.select(|e| Expression::<_, DateTime>::condition(e.id.eq(1), e.starts, e.created));
    let utc = |time| DateTime::specify_kind(time, DateTimeKind::Utc);
    let expected = [(utc(starts), 5), (utc(noon), 12)];
    assert_eq!(mixed.select(|m| (m, m.hour())).to_array_async().await?, expected);
    let texts = events.select(|e| {
        let constants = Expression::<_, String>::condition(e.id.eq(2), "longer", "other");
        let short = Expression::<_, String>::condition(e.id.eq(1), e.short, constants.clone());
        (short, Expression::<_, String>::condition(e.id.eq(1), e.fixed, constants))
    });
    assert_eq!(texts.to_array_async().await?[1], ("longer".to_owned(), "longer".to_owned()));

    let documents = events.select(|e| Expression::<_, Option<String>>::condition(e.id.eq(1), e.document, None));
    assert_eq!(documents.to_array_async().await?, [Some("[1]".to_owned()), None]);
    let days = [starts, noon];
    let groups = db.events.group_by(|e| e.starts.is_in(days)).select(|g| (g.key, g.count()));
    assert_eq!(groups.to_array_async().await?, [(true, 2)]);

    let versions = events.select(|e| e.version).to_array_async().await?;
    let some = events.select(|e| Expression::<_, Option<u32>>::condition(e.id.gt(1), e.version, None));
    assert_eq!(some.to_array_async().await?, [None, Some(versions[1])]);
    let some = events.select(|e| Expression::<_, u32>::condition(e.id.gt(1), e.version, 0));
    assert_eq!(some.to_array_async().await?, [0, versions[1]]);
    let known = events.select(|e| (e.version, e.version.to_nullable().get_value_or_default(7)));
    assert_eq!(known.to_array_async().await?, [(versions[0], versions[0]), (versions[1], versions[1])]);

    // A number doesn't fit after the name.
    let names = db.events.join(&db.events, |a| a.id, |b| b.id, |a, b| (a.name, b.name)).distinct();
    let names = names.order_by_descending(|(_, name)| name).to_array_async().await?;
    assert_eq!(names, [("b", "b"), ("a", "a")].map(|(a, b)| (a.to_owned(), b.to_owned())));
    Ok(())
}

/// Values are converted to the type of the column that they are written to, and
/// never in the time zone of the session.
#[tokio::test]
async fn column_types_in_bulk_updates() -> Result<()> {
    let Some(database) = TempDatabase::create().await else { return Ok(()) };
    let connection_string = format!("{};Timezone=America/New_York", database.connection_string());
    let db = Events::new(DbContextOptionsBuilder::new().use_npgsql(connection_string).options())?;
    db.database().ensure_created_async().await?;
    let starts = DateTime::new_hms(2024, 1, 2, 5, 0, 0)?;
    let noon = DateTime::new_hms(2024, 1, 2, 12, 0, 0)?;
    let utc = |time| DateTime::specify_kind(time, DateTimeKind::Utc);
    let event = |name: &str| Event {
        starts,
        created: utc(noon),
        name: name.into(),
        document: "[1]".into(),
        ..Default::default()
    };
    db.events.add_range([event("a"), event("b")])?;
    db.save_changes_async().await?;
    db.change_tracker().clear();
    let sorted = db.events.as_no_tracking().order_by(|e| e.id);
    let read = || sorted.to_array_async();
    let versions: Vec<_> = read().await?.iter().map(|e| e.version).collect();

    let first = db.events.where_(|e| e.name.eq("a"));
    first
        .execute_update_async(|s| {
            s.set_property(|e| e.starts, noon)
                .set_property(|e| e.ends, noon)
                .set_property(|e| e.created, utc(starts))
                .set_property(|e| e.short, "abc")
                .set_property(|e| e.fixed, "x")
                .set_property(|e| e.document, "[1, 2]")
        })
        .await?;
    let events = read().await?;
    let event = &events[0];
    assert_eq!((event.starts, event.ends, event.created), (noon, Some(noon), utc(starts)));
    assert_eq!((&*event.short, &*event.fixed, &*event.document), ("abc", "x  ", "[1, 2]"));
    // The system column changes by itself, as in a save.
    assert_ne!(event.version, versions[0]);
    assert_eq!(events[1].version, versions[1]);

    // From one type to the other.
    first
        .execute_update_async(|s| {
            s.set_property_with(|e| e.starts, |e| e.created)
                .set_property_with(|e| e.created, |e| e.starts)
                .set_property_with(
                    |e| e.ends,
                    |e| Expression::<_, Option<DateTime>>::condition(e.name.eq("a"), e.created.to_nullable(), None),
                )
                .set_property_with(|e| e.name, |e| e.short + e.document)
        })
        .await?;
    let events = read().await?;
    let event = &events[0];
    assert_eq!((event.starts, event.ends, event.created), (starts, Some(starts), utc(noon)));
    assert_eq!(event.name, "abc[1, 2]");
    db.events
        .execute_update_async(|s| {
            s.set_property_with(|e| e.ends, |e| e.starts.to_nullable())
                .set_property_with(|e| e.document, |e| Expression::<_, String>::condition(e.id.eq(1), "1", e.document))
                .set_property_with(|e| e.created, |e| Expression::<_, DateTime>::condition(e.id.eq(1), e.starts, noon))
        })
        .await?;
    let events = read().await?;
    assert!(events.iter().all(|e| e.ends == Some(starts)));
    assert_eq!(events.iter().map(|e| e.created).collect::<Vec<_>>(), [utc(starts), utc(noon)]);
    assert_eq!(events.iter().map(|e| &*e.document).collect::<Vec<_>>(), ["1", "[1]"]);

    let error = db.events.execute_update_async(|s| s.set_property(|e| e.created, noon)).await.unwrap_err();
    assert!(error.message().contains("only UTC is supported"), "{error}");
    let error = db.events.execute_update_async(|s| s.set_property(|e| e.short, "long")).await.unwrap_err();
    assert_eq!(error.sql_state(), Some(PostgresErrorCodes::STRING_DATA_RIGHT_TRUNCATION));
    // A change of the row that the context doesn't know about.
    let event = db.events.where_(|e| e.id.eq(1)).single_async().await?;
    db.events.execute_update_async(|s| s.set_property(|e| e.name, "")).await?;
    event.write().name = "mine".into();
    let error = db.save_changes_async().await.unwrap_err();
    assert!(error.is(&ExceptionKind::DbUpdateConcurrencyException), "{error:?}");
    Ok(())
}
