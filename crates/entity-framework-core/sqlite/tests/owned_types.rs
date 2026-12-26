//! Owned types with tables of their own, on every kind of database.

mod common;

use common::{Database, Kind, databases, sqlite};
use rustnet_entity_framework_core::*;
use rustnet_entity_framework_core_sqlite::*;
use rustnet_system::{Result, TimeSpan};

#[derive(Debug, Clone, Default, Entity)]
#[owned]
struct Address {
    street: String,
    city: String,
}

#[derive(Debug, Default, Entity)]
#[owned]
struct Discount {
    reason: String,
    percent: i32,
}

#[derive(Debug, Default, Entity)]
#[owned]
struct OrderLine {
    product: String,
    quantity: i32,
    order: Reference<Order>,
    discounts: Collection<Discount>,
}

#[derive(Debug, Default, Entity)]
#[owned]
#[table("order_notes")]
struct Note {
    id: i32,
    order_id: i32,
    text: String,
}

#[derive(Debug, Default, Entity)]
struct Order {
    id: i32,
    customer: String,
    #[required]
    shipping: Reference<Address>,
    billing: Reference<Address>,
    lines: Collection<OrderLine>,
    notes: Collection<Note>,
}

#[derive(DbContext)]
struct Shop {
    context: DbContext,
    orders: DbSet<Order>,
}

impl Shop {
    fn on_model_creating(model: &mut ModelBuilder) -> Result<()> {
        model.entity_with::<Order>(|order| {
            order.owns_one(|o| o.shipping).to_table("shipping_addresses");
            order.owns_one(|o| o.billing).to_table("billing_addresses");
        });
        Ok(())
    }
}

fn address(city: &str) -> Address {
    Address { street: "Main Road 1".to_owned(), city: city.to_owned() }
}

fn line(product: &str, quantity: i32) -> OrderLine {
    OrderLine { product: product.to_owned(), quantity, ..Default::default() }
}

fn order(customer: &str, products: &[&str]) -> Tracked<Order> {
    let mut order = Order { customer: customer.to_owned(), ..Default::default() };
    order.shipping.set(address("Kathmandu"));
    for (index, product) in products.iter().enumerate() {
        order.lines.add(line(product, index as i32 + 1));
    }
    Tracked::new(order)
}

/// Ada has two lines, the first with two discounts, a note and two addresses.
/// Bob has a line and a note.
async fn seed(database: &Database<Shop>) -> Result<()> {
    let shop = database.context();
    let ada = order("Ada", &["Tea", "Cup"]);
    {
        let mut ada = ada.write();
        ada.billing.set(address("Pokhara"));
        ada.notes.add(Note { text: "Ring twice".to_owned(), ..Default::default() });
        let tea = ada.lines.get(0).unwrap();
        tea.write().discounts.add(Discount { reason: "Summer".to_owned(), percent: 10 });
        tea.write().discounts.add(Discount { reason: "Friend".to_owned(), percent: 5 });
    }
    shop.orders.add(&ada)?;
    assert_eq!(shop.save_changes_async().await?, 8);
    let bob = order("Bob", &["Pot"]);
    bob.write().notes.add(Note { text: "Hurry".to_owned(), ..Default::default() });
    shop.orders.add(&bob)?;
    assert_eq!(shop.save_changes_async().await?, 4);
    assert!(!shop.change_tracker().has_changes()?);
    Ok(())
}

fn describe(order: &Order) -> String {
    let city = |address: &Reference<Address>| address.get().map_or("-".to_owned(), |a| a.read().city.clone());
    let mut text = format!("{}: {} {}", order.customer, city(&order.shipping), city(&order.billing));
    for line in order.lines.iter() {
        let line = line.read();
        text += &format!(" {}x{}", line.quantity, line.product);
        for discount in line.discounts.iter() {
            text += &format!("-{}%", discount.read().percent);
        }
    }
    for note in order.notes.iter() {
        text += &format!(" ({})", note.read().text);
    }
    text
}

const ADA: &str = "Ada: Kathmandu Pokhara 1xTea-10%-5% 2xCup (Ring twice)";
const BOB: &str = "Bob: Kathmandu - 1xPot (Hurry)";

/// What a new context reads.
async fn stored(database: &Database<Shop>) -> Result<Vec<String>> {
    let shop = database.context();
    let orders = shop.orders.order_by(|o| o.id).to_list_async().await?;
    let tracked: Vec<_> = orders.iter().map(|o| describe(&o.read())).collect();
    assert!(!shop.change_tracker().has_changes()?);
    let orders = shop.orders.as_no_tracking().order_by(|o| o.id).to_list_async().await?;
    let untracked: Vec<_> = orders.iter().map(describe).collect();
    assert_eq!(tracked, untracked);
    Ok(tracked)
}

#[tokio::test]
async fn saves_and_reads_with_the_owner() -> Result<()> {
    for database in databases::<Shop>().await? {
        seed(&database).await?;
        assert_eq!(stored(&database).await?, [ADA, BOB]);

        let shop = database.context();
        let ada = shop.orders.find_async(1).await?.unwrap();
        assert_eq!(describe(&ada.read()), ADA);
        let tea = ada.read().lines.get(0).unwrap();
        assert!(tea.read().order.get().is_some_and(|o| Tracked::ptr_eq(&o, &ada)));
        assert_eq!(tea.read().discounts.get(1).unwrap().read().reason, "Friend");
        assert_eq!(ada.read().notes.get(0).unwrap().read().order_id, 1);
        assert_eq!(ada.read().shipping.get().unwrap().read().street, "Main Road 1");
        // Asking for them changes nothing.
        let included = shop.orders.include(|o| o.lines).then_include(|l| l.discounts).order_by(|o| o.id);
        assert_eq!(describe(&included.first_async().await?.read()), ADA);

        let bob = shop.orders.single_where_async(|o| o.customer.eq("Bob")).await?;
        assert_eq!(describe(&bob.read()), BOB);
        // One at a time, and as a part of the element.
        let mut streamed = Vec::new();
        let mut all = shop.orders.as_no_tracking().order_by(|o| o.id).as_async_enumerable();
        while let Some(order) = all.next_async().await {
            streamed.push(describe(&order?));
        }
        assert_eq!(streamed, [ADA, BOB]);
        let pairs = shop.orders.select(|o| (o.customer, o)).order_by(|(c, _)| c).as_no_tracking();
        assert_eq!(describe(&pairs.first_async().await?.1), ADA);
    }
    Ok(())
}

#[tokio::test]
async fn saves_every_change() -> Result<()> {
    for database in databases::<Shop>().await? {
        seed(&database).await?;
        let shop = database.context();
        let ada = shop.orders.find_async(1).await?.unwrap();
        // Change, remove, add, and replace.
        let (tea, cup) = (ada.read().lines.get(0).unwrap(), ada.read().lines.get(1).unwrap());
        tea.write().quantity = 7;
        ada.write().lines.remove(&cup);
        ada.write().lines.add(line("Jam", 3));
        ada.write().shipping.set(address("Bhaktapur"));
        ada.write().billing.clear();
        let reason = tea.read().discounts.get(0).unwrap();
        tea.write().discounts.remove(&reason);
        shop.save_changes_async().await?;
        assert!(!shop.change_tracker().has_changes()?);
        assert!(shop.entry(&cup).unwrap_err().message().contains("no tracked entity owns it"));
        assert_eq!(stored(&database).await?[0], "Ada: Bhaktapur - 7xTea-5% 3xJam (Ring twice)");

        // The same reference again, and one that comes back.
        ada.read().shipping.get().unwrap().write().city = "Lalitpur".to_owned();
        ada.write().billing.set(address("Oslo"));
        assert_eq!(shop.save_changes_async().await?, 2);
        assert_eq!(stored(&database).await?[0], "Ada: Lalitpur Oslo 7xTea-5% 3xJam (Ring twice)");

        // Removing the owner removes all of it.
        shop.orders.remove(&ada)?;
        shop.save_changes_async().await?;
        assert_eq!(stored(&database).await?, [BOB]);
        if let Kind::Sqlite(file) = &database.kind {
            for (table, count) in [("orders_lines", 1), ("orders_lines_discounts", 0), ("order_notes", 1)] {
                assert_eq!(file.count(table), count, "{table}");
            }
            assert_eq!((file.count("shipping_addresses"), file.count("billing_addresses")), (1, 0));
        }
    }
    Ok(())
}

/// `Update` of an entity that comes from somewhere else.
#[tokio::test]
async fn updates_detached_owners() -> Result<()> {
    for database in databases::<Shop>().await? {
        seed(&database).await?;
        let ada = database.context().orders.as_no_tracking().first_where_async(|o| o.id.eq(1)).await?;
        let ada = Tracked::new(ada);
        ada.write().customer = "Ada L.".to_owned();
        ada.read().shipping.get().unwrap().write().city = "Rome".to_owned();
        ada.read().notes.get(0).unwrap().write().text = "Knock".to_owned();
        // Lines have no key that says whether they are stored already.
        ada.write().lines.clear();
        let shop = database.context();
        shop.orders.update(&ada)?;
        let state = |entity: &Tracked<Address>| Ok::<_, rustnet_system::Exception>(shop.entry(entity)?.state());
        assert_eq!(state(&ada.read().shipping.get().unwrap())?, EntityState::Modified);
        assert_eq!(state(&ada.read().billing.get().unwrap())?, EntityState::Modified);
        shop.save_changes_async().await?;
        assert_eq!(stored(&database).await?[0], "Ada L.: Rome Pokhara 1xTea-10%-5% 2xCup (Knock)");
    }
    Ok(())
}

#[tokio::test]
async fn elements_are_numbered_by_the_database() -> Result<()> {
    for database in databases::<Shop>().await? {
        seed(&database).await?;
        let shop = database.context();
        for order in &shop.orders.to_list_async().await? {
            order.write().lines.add(line("Bag", 9));
            order.write().lines.add(line("Box", 8));
        }
        shop.save_changes_async().await?;
        let lines: Vec<_> = stored(&database).await?;
        assert_eq!(lines[0], "Ada: Kathmandu Pokhara 1xTea-10%-5% 2xCup 9xBag 8xBox (Ring twice)");
        assert_eq!(lines[1], "Bob: Kathmandu - 1xPot 9xBag 8xBox (Hurry)");
        if let Kind::Sqlite(file) = &database.kind {
            let raw = file.raw();
            let mut keys = raw.prepare("SELECT order_id || '.' || id FROM orders_lines ORDER BY order_id, id").unwrap();
            let keys: Vec<String> = keys.query_map([], |row| row.get(0)).unwrap().map(|k| k.unwrap()).collect();
            assert_eq!(keys, ["1.1", "1.2", "1.4", "1.5", "2.3", "2.6", "2.7"]);
        }
    }
    Ok(())
}

#[tokio::test]
async fn queries_for_the_elements() -> Result<()> {
    for database in databases::<Shop>().await? {
        seed(&database).await?;
        let shop = database.context();
        let lines = shop.orders.select_many(|o| o.lines).order_by(|l| l.product);
        assert_eq!(lines.select(|l| l.product).to_array_async().await?, ["Cup", "Pot", "Tea"]);
        assert_eq!(lines.sum_async(|l| l.quantity).await?, 4);
        let large = shop.orders.select_many_with(|o| o.lines, |o, l| (o.customer, l.quantity));
        assert_eq!(large.where_(|(_, q)| q.gt(1)).to_array_async().await?, [("Ada".to_owned(), 2)]);

        let notes = shop.orders.select_many(|o| o.notes).order_by(|n| n.text);
        let error = notes.to_list_async().await.unwrap_err();
        assert!(error.message().contains("cannot be tracked without their owner"), "{error}");
        let notes = notes.as_no_tracking().to_list_async().await?;
        assert_eq!(notes.iter().map(|n| n.order_id).collect::<Vec<_>>(), [2, 1]);
        // These have discounts, whose key needs the one of the order.
        let error = lines.as_no_tracking().to_list_async().await.unwrap_err();
        assert!(error.message().contains("'OrderLine.discounts' cannot be read"), "{error}");
        assert!(shop.change_tracker().entries()?.is_empty());

        let ada = shop.orders.find_async(1).await?.unwrap();
        let query = shop.entry(&ada)?.collection(|o| o.lines).query()?;
        assert_eq!(query.count_async().await?, 2);
        assert_eq!(query.where_(|l| l.quantity.gt(1)).select(|l| l.product).single_async().await?, "Cup");
        let street = shop.entry(&ada)?.reference(|o| o.billing).query()?;
        assert_eq!(street.as_no_tracking().single_async().await?.city, "Pokhara");
    }
    Ok(())
}

#[tokio::test]
async fn loads_again() -> Result<()> {
    for database in databases::<Shop>().await? {
        seed(&database).await?;
        let shop = database.context();
        let ada = shop.orders.find_async(1).await?.unwrap();
        let entry = shop.entry(&ada)?;
        assert!(entry.collection(|o| o.lines).is_loaded() && entry.reference(|o| o.billing).is_loaded());
        let other = database.context();
        let same = other.orders.find_async(1).await?.unwrap();
        let mut jam = line("Jam", 3);
        jam.discounts.add(Discount { reason: "Old".to_owned(), percent: 50 });
        same.write().lines.add(jam);
        other.save_changes_async().await?;

        entry.collection(|o| o.lines).load_async().await?;
        assert_eq!(ada.read().lines.len(), 2);
        entry.collection(|o| o.lines).set_is_loaded(false);
        entry.collection(|o| o.lines).load_async().await?;
        assert_eq!(describe(&ada.read()), "Ada: Kathmandu Pokhara 1xTea-10%-5% 2xCup 3xJam-50% (Ring twice)");
        assert!(!shop.change_tracker().has_changes()?);

        // Without a stored owner there is nothing to read.
        let new = order("Eve", &[]);
        shop.orders.add(&new)?;
        shop.entry(&new)?.collection(|o| o.lines).load_async().await?;
        assert!(new.read().lines.is_empty());
        assert_eq!(shop.entry(&new)?.collection(|o| o.lines).query()?.count_async().await?, 0);
    }
    Ok(())
}

#[tokio::test]
async fn an_owned_entity_needs_its_owner() -> Result<()> {
    let database = sqlite::<Shop>().await?;
    seed(&database).await?;
    let shop = database.context();
    let alone = Tracked::new(line("Tea", 1));
    let error = shop.context.add::<OrderLine>(&alone).unwrap_err();
    assert!(error.message().contains("OrderLine"), "{error}");

    // It can't be a part of two owners, and not move to another one.
    let orders = shop.orders.order_by(|o| o.id).to_list_async().await?;
    let tea = orders[0].read().lines.get(0).unwrap();
    orders[0].write().lines.remove(&tea);
    orders[1].write().lines.add(&tea);
    assert!(shop.save_changes_async().await.is_err());
    assert_eq!(stored(&database).await?, [ADA, BOB]);

    let shop = database.context();
    let both = order("Eve", &[]);
    let same = both.read().shipping.get().unwrap();
    both.write().billing.set(&same);
    assert!(shop.orders.add(&both).and_then(|_| shop.change_tracker().detect_changes()).is_err());
    Ok(())
}

#[tokio::test]
async fn the_tables_of_owned_types() -> Result<()> {
    let database = sqlite::<Shop>().await?;
    let script = database.context().context().database().generate_create_script()?;
    let expected = r#"CREATE TABLE "orders_lines" (
    "order_id" INTEGER NOT NULL,
    "id" INTEGER NOT NULL CONSTRAINT "PK_orders_lines" PRIMARY KEY AUTOINCREMENT,
    "product" TEXT NOT NULL,
    "quantity" INTEGER NOT NULL,
    CONSTRAINT "AK_orders_lines" UNIQUE ("order_id", "id"),
    CONSTRAINT "FK_orders_lines_orders_order_id" FOREIGN KEY ("order_id") REFERENCES "orders" ("id") ON DELETE CASCADE
);"#;
    assert!(script.contains(expected), "{script}");
    let expected = r#"CREATE TABLE "shipping_addresses" (
    "order_id" INTEGER NOT NULL CONSTRAINT "PK_shipping_addresses" PRIMARY KEY,"#;
    assert!(script.contains(expected), "{script}");
    assert_eq!(script.matches("CREATE TABLE").count(), 6);
    assert_eq!(script.matches("CREATE INDEX").count(), 0, "{script}");
    Ok(())
}

/// Owners in a hierarchy, with a composite key, that others refer to.
mod library {
    use super::*;

    #[derive(Debug, Default, Entity)]
    pub struct Person {
        pub id: i32,
        pub name: String,
    }

    #[derive(Debug, Default, Entity)]
    #[owned]
    pub struct Loan {
        #[key]
        pub item_shelf: String,
        #[key]
        pub item_number: i32,
        #[key]
        pub day: i32,
        pub person_id: i32,
        pub person: Reference<Person>,
        #[concurrency_check]
        pub fee: i32,
    }

    #[derive(Debug, Default, Entity)]
    #[owned]
    #[table("covers")]
    pub struct Cover {
        pub color: String,
    }

    #[derive(Debug, Default, Entity)]
    #[derived(Book, Disc)]
    pub struct Item {
        #[key]
        pub shelf: String,
        #[key]
        pub number: i32,
        #[foreign_key(item_shelf, item_number)]
        pub loans: Collection<Loan>,
        pub room_id: Option<i32>,
    }

    #[derive(Debug, Default, Entity)]
    pub struct Book {
        #[base]
        pub item: Item,
        pub cover: Reference<Cover>,
    }

    #[derive(Debug, Default, Entity)]
    pub struct Disc {
        #[base]
        pub item: Item,
        pub length: i32,
    }

    #[derive(Debug, Default, Entity)]
    pub struct Room {
        pub id: i32,
        pub items: Collection<Item>,
    }

    #[derive(DbContext)]
    pub struct Library {
        pub context: DbContext,
        pub items: DbSet<Item>,
        pub rooms: DbSet<Room>,
        pub people: DbSet<Person>,
    }

    pub fn item(number: i32) -> Item {
        Item { shelf: "A".to_owned(), number, ..Default::default() }
    }
}

#[tokio::test]
async fn owners_in_a_hierarchy() -> Result<()> {
    use library::*;
    for database in databases::<Library>().await? {
        let db = database.context();
        let ada = db.people.add(Person { name: "Ada".to_owned(), ..Default::default() })?.entity();
        let mut book = Book { item: item(1), ..Default::default() };
        book.cover.set(Cover { color: "red".to_owned() });
        book.item.loans.add(Loan { day: 5, person: (&ada).into(), ..Default::default() });
        book.item.loans.add(Loan { day: 3, person: (&ada).into(), ..Default::default() });
        let mut room = Room::default();
        room.items.add(Tracked::new(book).upcast::<Item>());
        room.items.add(Tracked::new(Disc { item: item(2), length: 60 }).upcast::<Item>());
        db.rooms.add(room)?;
        assert_eq!(db.save_changes_async().await?, 7);

        // They come with entities of an include, and take others along.
        let db = database.context();
        let room = db.rooms.include(|r| r.items).single_async().await?;
        let items = room.read().items.clone();
        let book = items.iter().find_map(|i| i.downcast::<Book>()).unwrap();
        assert_eq!(book.read().cover.get().unwrap().read().color, "red");
        let days: Vec<_> = book.read().loans.iter().map(|l| (l.read().day, l.read().item_number)).collect();
        assert_eq!(days, [(3, 1), (5, 1)]);
        let loan = book.read().loans.get(0).unwrap();
        assert!(loan.read().person.is_none());
        db.people.to_list_async().await?;
        assert_eq!(loan.read().person.get().unwrap().read().name, "Ada");
        let db = database.context();
        let books = db.items.of_type::<Book>().include(|b| b.loans).then_include(|l| l.person);
        let book = books.as_no_tracking().single_async().await?;
        let loan = book.loans.get(1).unwrap();
        assert_eq!(loan.read().person.get().unwrap().read().name, "Ada");

        // Another context has changed a value that is checked.
        let (db, other) = (database.context(), database.context());
        let fee = async |db: &Library, fee: i32| {
            let item = db.items.find_async(("A", 1)).await?.unwrap();
            item.read().loans.get(0).unwrap().write().fee = fee;
            Ok::<_, rustnet_system::Exception>(item)
        };
        fee(&db, 1).await?;
        fee(&other, 2).await?;
        other.save_changes_async().await?;
        let error = db.save_changes_async().await.unwrap_err();
        assert!(error.message().contains("optimistic concurrency") || database.is_in_memory(), "{error}");

        // A delete in the database takes the parts with it.
        let db = database.context();
        assert_eq!(db.items.where_(|i| i.number.eq(1)).execute_delete_async().await?, 1);
        let mut book = Book { item: item(1), ..Default::default() };
        book.cover.set(Cover { color: "blue".to_owned() });
        db.items.add(book)?;
        db.save_changes_async().await?;
        let book = database.context().items.of_type::<Book>().as_no_tracking().single_async().await?;
        assert!(book.loans.is_empty());
        assert_eq!(book.cover.get().unwrap().read().color, "blue");
        // So does removing an owner whose parts nobody has read.
        let db = database.context();
        db.items.remove(Book { item: item(1), ..Default::default() })?;
        db.save_changes_async().await?;
        let db = database.context();
        db.items.add(Book { item: item(1), ..Default::default() })?;
        db.save_changes_async().await?;
        let book = database.context().items.of_type::<Book>().as_no_tracking().single_async().await?;
        assert!(book.cover.is_none());
    }
    Ok(())
}

/// With an `id`, an owner from somewhere else can be stored with all changes.
#[tokio::test]
async fn elements_with_keys_of_their_own() -> Result<()> {
    for database in databases::<Shop>().await? {
        seed(&database).await?;
        let detached = database.context().orders.as_no_tracking().first_where_async(|o| o.id.eq(1)).await?;
        let mut order = Order { id: 1, customer: "Ada".to_owned(), ..Default::default() };
        order.shipping.set(address("Rome"));
        let id = detached.notes.get(0).unwrap().read().id;
        order.notes.add(Note { id, text: "Changed".to_owned(), ..Default::default() });
        order.notes.add(Note { text: "New".to_owned(), ..Default::default() });
        let order = Tracked::new(order);
        let shop = database.context();
        shop.orders.update(&order)?;
        let states = shop.change_tracker().entries_of::<Note>()?;
        let states: Vec<_> = states.iter().map(|e| e.state()).collect();
        assert_eq!(states, [EntityState::Modified, EntityState::Added]);
        shop.save_changes_async().await?;
        let shop = database.context();
        let notes = shop.orders.select_many(|o| o.notes).where_(|n| n.order_id.eq(1)).order_by(|n| n.id);
        assert_eq!(notes.select(|n| n.text).to_array_async().await?, ["Changed", "New"]);
        // A number that the application has chosen; the next one comes after it.
        if let Kind::Sqlite(_) = database.kind {
            let order = self::order("Eve", &[]);
            order.write().notes.add(Note { id: 40, text: "Forty".to_owned(), ..Default::default() });
            shop.orders.add(&order)?;
            shop.save_changes_async().await?;
            let next = Tracked::new(Note { text: "Next".to_owned(), ..Default::default() });
            order.write().notes.add(&next);
            shop.save_changes_async().await?;
            assert_eq!((next.read().id, next.read().order_id), (41, 3));
        }
    }
    Ok(())
}

/// The entry of a part has all of its values, and those of the table.
#[tokio::test]
async fn entries_of_parts() -> Result<()> {
    for database in databases::<Shop>().await? {
        seed(&database).await?;
        let (shop, other) = (database.context(), database.context());
        let ada = shop.orders.find_async(1).await?.unwrap();
        let tea = ada.read().lines.get(0).unwrap();
        let entry = shop.entry(&tea)?;
        assert_eq!((entry.state(), entry.metadata().is_owned()), (EntityState::Unchanged, true));
        assert_eq!(entry.metadata().table_name(), "orders_lines");

        let same = other.orders.find_async(1).await?.unwrap();
        same.read().lines.get(0).unwrap().write().quantity = 50;
        other.save_changes_async().await?;
        tea.write().quantity = 3;
        assert_eq!(entry.property(|l| l.quantity).original_value()?, 1);
        entry.reload_async().await?;
        assert_eq!((tea.read().quantity, entry.state()), (50, EntityState::Unchanged));
        assert_eq!(entry.get_database_values_async().await?.unwrap().get(|l| l.quantity)?, 50);
        let removed = ada.write().lines.remove(&tea);
        assert!(removed);
        shop.change_tracker().detect_changes()?;
        assert_eq!(entry.state(), EntityState::Deleted);
        // Back again, before anything is saved.
        ada.write().lines.add(&tea);
        shop.change_tracker().detect_changes()?;
        assert_eq!(entry.state(), EntityState::Unchanged);
    }
    Ok(())
}

/// The old address takes the key back from the one that has replaced it.
#[tokio::test]
async fn a_replaced_part_comes_back() -> Result<()> {
    for database in databases::<Shop>().await? {
        seed(&database).await?;
        let shop = database.context();
        let ada = shop.orders.find_async(1).await?.unwrap();
        let old = ada.read().billing.get().unwrap();
        ada.write().billing.set(address("Oslo"));
        let new = ada.read().billing.get().unwrap();
        shop.change_tracker().detect_changes()?;
        assert_eq!((shop.entry(&old)?.state(), shop.entry(&new)?.state()), (EntityState::Deleted, EntityState::Added));
        ada.write().billing.set(&old);
        shop.change_tracker().detect_changes()?;
        assert_eq!(shop.entry(&old)?.state(), EntityState::Unchanged);
        assert!(shop.entry(&new).is_err());
        assert_eq!(shop.save_changes_async().await?, 0);
        assert_eq!(stored(&database).await?[0], ADA);
    }
    Ok(())
}

/// The parts of an owner are as new as the owner.
#[tokio::test]
async fn parts_of_new_owners_are_new() -> Result<()> {
    #[derive(Debug, Default, Entity)]
    struct Document {
        id: rustnet_system::Guid,
        #[foreign_key(document_id)]
        author: Reference<Author>,
        notes: Collection<Remark>,
        shelf_id: Option<i32>,
    }
    #[derive(Debug, Default, Entity)]
    #[owned]
    #[table("authors")]
    struct Author {
        name: String,
    }
    #[derive(Debug, Default, Entity)]
    #[owned]
    struct Remark {
        id: i32,
        text: String,
    }
    #[derive(Debug, Default, Entity)]
    struct Shelf {
        id: i32,
        documents: Collection<Document>,
    }
    #[derive(DbContext)]
    struct Archive {
        context: DbContext,
        documents: DbSet<Document>,
        shelves: DbSet<Shelf>,
    }
    fn document() -> Document {
        let mut document = Document::default();
        document.author.set(Author { name: "Ada".to_owned() });
        document.notes.add(Remark { text: "New".to_owned(), ..Default::default() });
        document
    }
    for database in databases::<Archive>().await? {
        let db = database.context();
        // The key is generated here, so it says nothing.
        db.documents.attach(document())?;
        db.documents.update(document())?;
        assert_eq!(db.save_changes_async().await?, 6);
        db.shelves.add(Shelf::default())?;
        db.save_changes_async().await?;

        // Something that is stored is added to a navigation of a tracked entity.
        let db = database.context();
        let mut same = db.documents.as_no_tracking().first_async().await?;
        same.author.get().unwrap().write().name = "Bob".to_owned();
        same.notes.clear();
        let shelf = db.shelves.single_async().await?;
        shelf.write().documents.add(same);
        assert_eq!(db.save_changes_async().await?, 2);
        let db = database.context();
        let same = db.documents.single_where_async(|d| d.shelf_id.gt(0)).await?;
        assert_eq!(same.read().author.get().unwrap().read().name, "Bob");
        assert_eq!(same.read().notes.len(), 1);
    }
    Ok(())
}

/// New instances with the numbers of the old ones, such as those of a web page.
#[tokio::test]
async fn elements_can_be_replaced() -> Result<()> {
    for database in databases::<Shop>().await? {
        seed(&database).await?;
        let shop = database.context();
        let ada = shop.orders.find_async(1).await?.unwrap();
        let id = ada.read().notes.get(0).unwrap().read().id;
        ada.write().notes.clear();
        ada.write().notes.add(Note { id, text: "Same row".to_owned(), ..Default::default() });
        ada.write().notes.add(Note { text: "New row".to_owned(), ..Default::default() });
        assert_eq!(shop.save_changes_async().await?, 2);
        assert_eq!(stored(&database).await?[0], ADA.replace("(Ring twice)", "(Same row) (New row)"));
    }
    Ok(())
}

/// Two parts with the same struct, whose tables have other columns.
#[tokio::test]
async fn values_of_one_part_for_another() -> Result<()> {
    #[derive(Debug, Default, Entity)]
    struct Trip {
        id: i32,
        start: Reference<Address>,
        stops: Collection<Address>,
    }
    #[derive(DbContext)]
    struct Travel {
        context: DbContext,
        trips: DbSet<Trip>,
    }
    impl Travel {
        fn on_model_creating(model: &mut ModelBuilder) -> Result<()> {
            model.entity::<Trip>().owns_one(|t| t.start).to_table("starts");
            Ok(())
        }
    }
    for database in databases::<Travel>().await? {
        let db = database.context();
        let mut trip = Trip::default();
        trip.start.set(address("Rome"));
        trip.stops.add(address("Pisa"));
        trip.stops.add(address("Milan"));
        let trip = db.trips.add(trip)?.entity();
        db.save_changes_async().await?;
        let (start, stop) = (trip.read().start.get().unwrap(), trip.read().stops.get(0).unwrap());
        let (start_entry, stop_entry) = (db.entry(&start)?, db.entry(&stop)?);
        start_entry.set_current_values(&stop_entry.current_values()?)?;
        assert_eq!(start.read().city, "Pisa");
        start.write().city = "Bari".to_owned();
        stop_entry.set_current_values(&start_entry.current_values()?)?;
        stop_entry.set_original_values(&start_entry.original_values()?)?;
        start_entry.set_original_values(&stop_entry.original_values()?)?;
        assert_eq!(stop.read().city, "Bari");
        db.save_changes_async().await?;
        let trip = database.context().trips.as_no_tracking().single_async().await?;
        let cities: Vec<_> = trip.stops.iter().map(|s| s.read().city.clone()).collect();
        assert_eq!(
            (trip.start.get().unwrap().read().city.as_str(), &cities[..]),
            ("Bari", &["Bari".to_owned(), "Milan".to_owned()][..])
        );
    }
    Ok(())
}

/// The number of a deleted element isn't used again: another context can still
/// know the element.
#[tokio::test]
async fn numbers_are_not_used_twice() -> Result<()> {
    for database in databases::<Shop>().await? {
        seed(&database).await?;
        let (shop, other) = (database.context(), database.context());
        let same = other.orders.find_async(2).await?.unwrap();
        let bob = shop.orders.find_async(2).await?.unwrap();
        same.write().lines.clear();
        other.save_changes_async().await?;
        bob.write().lines.add(line("Bag", 9));
        shop.save_changes_async().await?;
        let lines = shop.orders.select_many_with(|o| o.lines, |o, l| (o.id, l.product));
        assert_eq!(lines.count_where_async(|(id, _)| id.eq(2)).await?, 1);
        assert_eq!(bob.read().lines.len(), 2);
    }
    Ok(())
}

/// A part with parts, which can be replaced as a whole.
mod nested {
    use super::*;

    #[derive(Debug, Default, Entity)]
    #[owned]
    pub struct Phone {
        pub number: String,
    }

    #[derive(Debug, Default, Entity)]
    #[owned]
    #[table("contacts")]
    pub struct Contact {
        pub name: String,
        pub phones: Collection<Phone>,
        pub address: Reference<Address>,
    }

    #[derive(Debug, Default, Entity)]
    #[owned]
    pub struct Group {
        pub phones: Collection<Phone>,
    }

    #[derive(Debug, Default, Entity)]
    pub struct Company {
        pub id: i32,
        pub note: String,
        pub contact: Reference<Contact>,
        pub groups: Collection<Group>,
    }

    #[derive(DbContext)]
    pub struct Companies {
        pub context: DbContext,
        pub companies: DbSet<Company>,
    }

    impl Companies {
        fn on_model_creating(model: &mut ModelBuilder) -> Result<()> {
            model.entity::<Company>().owns_one(|c| c.contact).owns_one(|c| c.address).to_table("contact_addresses");
            Ok(())
        }
    }

    pub fn contact(name: &str, phones: &[&str]) -> Contact {
        let mut contact = Contact { name: name.to_owned(), ..Default::default() };
        contact.address.set(address(name));
        phones.iter().for_each(|number| contact.phones.add(Phone { number: (*number).to_owned() }));
        contact
    }

    pub async fn stored(database: &Database<Companies>) -> Result<String> {
        let company = database.context().companies.as_no_tracking().single_async().await?;
        let Some(contact) = company.contact.get() else { return Ok("-".to_owned()) };
        let contact = contact.read();
        let phones: Vec<_> = contact.phones.iter().map(|p| p.read().number.clone()).collect();
        let city = contact.address.get().map_or("-".to_owned(), |a| a.read().city.clone());
        Ok(format!("{} {city} {}", contact.name, phones.join(" ")))
    }
}

#[tokio::test]
async fn parts_with_parts_can_be_replaced() -> Result<()> {
    use nested::*;
    for database in databases::<Companies>().await? {
        let db = database.context();
        let mut company = Company::default();
        company.contact.set(contact("Rome", &["1", "2"]));
        let company = db.companies.add(company)?.entity();
        db.save_changes_async().await?;
        let rome = company.read().contact.get().unwrap();
        // One that never gets stored takes all that it has along.
        company.write().contact.set(contact("Oslo", &["9"]));
        db.change_tracker().detect_changes()?;
        company.write().contact.set(&rome);
        assert_eq!(db.save_changes_async().await?, 0);
        assert_eq!(nested::stored(&database).await?, "Rome Rome 1 2");

        company.write().contact.set(contact("Oslo", &["9"]));
        db.change_tracker().detect_changes()?;
        company.write().contact.set(contact("Bern", &["7", "8"]));
        db.save_changes_async().await?;
        assert_eq!(nested::stored(&database).await?, "Bern Bern 7 8");

        // Unless its successor gets some of it.
        let bern = company.read().contact.get().unwrap();
        company.write().contact.set(contact("Oslo", &["9"]));
        db.change_tracker().detect_changes()?;
        let nine = company.read().contact.get().unwrap().read().phones.get(0).unwrap();
        company.write().contact.set(&bern);
        bern.write().phones.add(&nine);
        assert_eq!(db.save_changes_async().await?, 1);
        assert_eq!(nested::stored(&database).await?, "Bern Bern 7 8 9");
    }
    Ok(())
}

/// Deleting that turns into a flag.
#[tokio::test]
async fn an_owner_that_is_not_deleted_after_all() -> Result<()> {
    use nested::*;
    for database in databases::<Companies>().await? {
        let db = database.context();
        let mut company = Company::default();
        company.contact.set(contact("Rome", &["1", "2"]));
        db.companies.add(company)?;
        db.save_changes_async().await?;
        for state in [EntityState::Modified, EntityState::Unchanged] {
            let db = database.context();
            let company = db.companies.single_async().await?;
            db.companies.remove(&company)?;
            let phone = company.read().contact.get().unwrap().read().phones.get(0).unwrap();
            assert_eq!(db.entry(&phone)?.state(), EntityState::Deleted);
            company.write().note = "deleted".to_owned();
            db.entry(&company)?.set_state(state)?;
            assert_eq!(db.entry(&phone)?.state(), EntityState::Unchanged);
            db.save_changes_async().await?;
            assert_eq!(nested::stored(&database).await?, "Rome Rome 1 2");
        }

        // The state of an owner that isn't tracked is also that of its parts.
        let company = Tracked::new(database.context().companies.as_no_tracking().single_async().await?);
        let contact = company.read().contact.get().unwrap();
        contact.write().name = "Roma".to_owned();
        contact.write().phones.clear();
        let db = database.context();
        db.entry(&company)?.set_state(EntityState::Modified)?;
        assert_eq!(db.entry(&contact)?.state(), EntityState::Modified);
        db.save_changes_async().await?;
        assert_eq!(nested::stored(&database).await?, "Roma Rome 1 2");
    }
    Ok(())
}

#[tokio::test]
async fn queries_that_need_the_owner() -> Result<()> {
    use nested::*;
    let database = sqlite::<Companies>().await?;
    let db = database.context();
    let mut company = Company::default();
    let mut group = Group::default();
    group.phones.add(Phone { number: "5".to_owned() });
    company.groups.add(group);
    let company = db.companies.add(company)?.entity();
    db.save_changes_async().await?;
    let read = database.context().companies.as_no_tracking().single_async().await?;
    assert_eq!(read.groups.get(0).unwrap().read().phones.len(), 1);
    // A type without properties has no columns to select.
    let error = db.entry(&company)?.collection(|c| c.groups).query().unwrap_err();
    assert!(error.message().contains("the owned type 'Group' has no properties"), "{error}");

    let database = sqlite::<Shop>().await?;
    let shop = database.context();
    shop.orders.add(order("Ada", &["Tea"]))?;
    shop.orders.add(order("Bob", &["Tea"]))?;
    shop.save_changes_async().await?;
    // They are equal, but not the same line.
    let lines = shop.orders.select_many(|o| o.lines);
    let error = lines.distinct().count_async().await.unwrap_err();
    assert!(error.message().starts_with("'distinct' cannot compare entities of an owned type"), "{error}");
    assert_eq!(lines.select(|l| l.product).distinct().count_async().await?, 1);
    Ok(())
}

/// The parts of the old one go, also those that nobody has read.
#[tokio::test]
async fn an_owner_takes_the_place_of_another() -> Result<()> {
    for database in databases::<Shop>().await? {
        for (is_read, has_parts) in [(false, false), (false, true), (true, false), (true, true)] {
            let db = database.context();
            let old = order("Ada", &["Tea", "Milk"]);
            old.write().billing.set(address("Rome"));
            old.read().lines.get(0).unwrap().write().discounts.add(Discount::default());
            old.write().notes.add(Note { text: "old".to_owned(), ..Default::default() });
            db.orders.add(&old)?;
            db.save_changes_async().await?;
            let id = old.read().id;

            let db = database.context();
            if is_read {
                let old = db.orders.single_async().await?;
                db.orders.remove(&old)?;
            } else {
                db.orders.remove(Order { id, ..Default::default() })?;
            }
            let new = order("Bob", &["Pie"]);
            new.write().id = id;
            if has_parts {
                new.write().billing.set(address("Oslo"));
                new.write().notes.add(Note { text: "new".to_owned(), ..Default::default() });
            }
            db.orders.add(new)?;
            db.save_changes_async().await?;
            assert!(!db.change_tracker().has_changes()?);
            let read = database.context().orders.as_no_tracking().single_async().await?;
            assert_eq!(read.customer, "Bob");
            assert_eq!(read.billing.get().map(|b| b.read().city.clone()), has_parts.then(|| "Oslo".to_owned()));
            let lines: Vec<_> = read.lines.iter().map(|l| l.read().product.clone()).collect();
            assert_eq!(lines, ["Pie"]);
            assert_eq!(
                read.notes.iter().map(|n| n.read().text.clone()).collect::<String>(),
                if has_parts { "new" } else { "" }
            );
            let db = database.context();
            assert_eq!(db.orders.select_many(|o| o.lines).count_async().await?, 1);
            db.orders.execute_delete_async().await?;
        }
    }
    Ok(())
}

/// An owner and a part of it, neither of which has been read.
#[tokio::test]
async fn nested_parts_take_the_place_of_others() -> Result<()> {
    use nested::*;
    for database in databases::<Companies>().await? {
        let db = database.context();
        let mut old = Company::default();
        old.contact.set(contact("Rome", &["1", "2"]));
        let old = db.companies.add(old)?.entity();
        db.save_changes_async().await?;
        let id = old.read().id;

        let db = database.context();
        let mut stub = Company { id, ..Default::default() };
        stub.contact.set(Contact::default());
        db.companies.remove(stub)?;
        let mut new = Company { id, ..Default::default() };
        new.contact.set(contact("Oslo", &["3"]));
        db.companies.add(new)?;
        db.save_changes_async().await?;
        assert_eq!(nested::stored(&database).await?, "Oslo Oslo 3");
    }
    Ok(())
}

/// A foreign key to the hidden number is stored like it.
#[tokio::test]
async fn foreign_keys_to_hidden_numbers() -> Result<()> {
    #[derive(Debug, Default, Entity)]
    #[owned]
    struct Rebate {
        id: i32,
        bill_id: i32,
        row_id: i32,
    }
    #[derive(Debug, Default, Entity)]
    #[owned]
    struct Row {
        text: String,
        rebates: Collection<Rebate>,
    }
    #[derive(Debug, Default, Entity)]
    struct Bill {
        id: i32,
        rows: Collection<Row>,
    }
    #[derive(DbContext)]
    struct Bills {
        context: DbContext,
        bills: DbSet<Bill>,
    }
    impl Bills {
        fn on_model_creating(model: &mut ModelBuilder) -> Result<()> {
            model.properties::<i32>().have_conversion::<i64>();
            let mut bill = model.entity::<Bill>();
            let mut rows = bill.owns_many(|b| b.rows);
            rows.owns_many(|r| r.rebates).with_owner().has_foreign_key(|r| (r.bill_id, r.row_id));
            Ok(())
        }
    }
    for database in databases::<Bills>().await? {
        let db = database.context();
        let mut bill = Bill::default();
        for _ in 0..2 {
            let mut row = Row::default();
            row.rebates.add(Rebate::default());
            bill.rows.add(row);
        }
        db.bills.add(bill)?;
        db.save_changes_async().await?;
        let bill = database.context().bills.as_no_tracking().single_async().await?;
        assert!(bill.rows.iter().all(|r| r.read().rebates.len() == 1));
    }
    Ok(())
}

/// Keys that SQLite can't sort by, and numbers that are stored as text.
#[tokio::test]
async fn keys_of_other_types() -> Result<()> {
    #[derive(Debug, Default, Entity)]
    #[owned]
    struct Entry {
        text: String,
    }
    #[derive(Debug, Default, Entity)]
    #[owned]
    struct Break {
        #[key]
        at: TimeSpan,
        minutes: i32,
    }
    #[derive(Debug, Default, Entity)]
    struct Account {
        #[database_generated(none)]
        id: u64,
        entries: Collection<Entry>,
        breaks: Collection<Break>,
    }
    #[derive(DbContext)]
    struct Accounts {
        context: DbContext,
        accounts: DbSet<Account>,
    }
    impl Accounts {
        fn on_model_creating(model: &mut ModelBuilder) -> Result<()> {
            model.properties::<i32>().have_conversion::<String>();
            Ok(())
        }
    }
    for database in databases::<Accounts>().await? {
        let db = database.context();
        for id in [u64::MAX, 7] {
            let mut account = Account { id, ..Default::default() };
            for number in 1..=12 {
                account.entries.add(Entry { text: format!("{number}") });
            }
            for hours in [10, 9, 2] {
                let at = TimeSpan::from_ticks(
                    hours * TimeSpan::TICKS_PER_HOUR + i64::from(id == 7) * TimeSpan::TICKS_PER_SECOND,
                );
                account.breaks.add(Break { at, minutes: 5 });
            }
            db.accounts.add(account)?;
        }
        db.save_changes_async().await?;
        for account in &database.context().accounts.as_no_tracking().to_list_async().await? {
            let texts: Vec<_> = account.entries.iter().map(|e| e.read().text.clone()).collect();
            assert_eq!(texts.join(" "), "1 2 3 4 5 6 7 8 9 10 11 12");
            let hours: Vec<_> = account.breaks.iter().map(|b| b.read().at.hours()).collect();
            assert_eq!(hours, [2, 9, 10]);
        }
    }
    Ok(())
}

/// The same struct with two foreign keys.
#[tokio::test]
async fn navigations_of_parts_with_several_tables() -> Result<()> {
    #[derive(Debug, Default, Entity)]
    #[owned]
    struct Message {
        id: i32,
        from_id: i32,
        to_id: i32,
        person: Reference<Person>,
    }
    #[derive(Debug, Default, Entity)]
    struct Person {
        id: i32,
        sent: Collection<Message>,
        received: Collection<Message>,
    }
    #[derive(DbContext)]
    struct Mail {
        context: DbContext,
        people: DbSet<Person>,
    }
    impl Mail {
        fn on_model_creating(model: &mut ModelBuilder) -> Result<()> {
            model.entity_with::<Person>(|person| {
                person.owns_many(|p| p.sent).with_owner().has_foreign_key(|m| m.from_id);
                person.owns_many(|p| p.received).with_owner().has_foreign_key(|m| m.to_id);
            });
            Ok(())
        }
    }
    let database = sqlite::<Mail>().await?;
    let db = database.context();
    let mut person = Person { id: 5, ..Default::default() };
    person.received.add(Message { from_id: 9, ..Default::default() });
    db.people.add(person)?;
    db.save_changes_async().await?;
    let received = database.context().people.as_no_tracking().select_many(|p| p.received);
    assert_eq!(received.single_async().await?.to_id, 5);
    let error = received.include(|m| m.person).to_list_async().await.unwrap_err();
    assert!(error.message().contains("'Message.person' cannot be read"), "{error}");
    Ok(())
}

/// An index with a name can only be in one table.
#[tokio::test]
async fn names_of_indexes() -> Result<()> {
    #[derive(Debug, Default, Entity)]
    #[owned]
    #[index(city, name = "IX_city")]
    struct Place {
        city: String,
        #[database_generated(none)]
        id: i32,
    }
    #[derive(Debug, Default, Entity)]
    struct Tour {
        id: i32,
        summer: Collection<Place>,
        winter: Collection<Place>,
    }
    #[derive(DbContext)]
    struct Wrong {
        context: DbContext,
        #[allow(dead_code)]
        tours: DbSet<Tour>,
    }
    #[derive(DbContext)]
    struct Tours {
        context: DbContext,
        tours: DbSet<Tour>,
    }
    impl Tours {
        fn on_model_creating(model: &mut ModelBuilder) -> Result<()> {
            let mut tour = model.entity::<Tour>();
            tour.owns_many(|t| t.winter).has_index_with_name(|p| p.city, "IX_city").has_database_name("IX_winter");
            Ok(())
        }
    }
    let options = DbContextOptionsBuilder::new().use_sqlite("Data Source=:memory:").options();
    let error = Wrong::from_options(options).err().unwrap();
    assert!(error.message().contains("both have an index with the name 'IX_city'"), "{error}");
    for database in databases::<Tours>().await? {
        // The application numbers the places of every tour itself.
        let db = database.context();
        for _ in 0..2 {
            let mut tour = Tour::default();
            tour.summer.add(Place { city: "Rome".to_owned(), id: 1 });
            tour.winter.add(Place { city: "Oslo".to_owned(), id: 1 });
            db.tours.add(tour)?;
        }
        assert_eq!(db.save_changes_async().await?, 6);
    }
    Ok(())
}

struct Random(u64);

impl Random {
    /// xorshift64*
    fn next(&mut self, below: usize) -> usize {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 33) as usize % below
    }

    fn text(&mut self) -> String {
        ["Tea", "Cup", "Pot", "Jam"][self.next(4)].to_owned()
    }

    fn pick<T: Clone>(&mut self, items: impl IntoIterator<Item = T>) -> Option<T> {
        let items: Vec<_> = items.into_iter().collect();
        (!items.is_empty()).then(|| items[self.next(items.len())].clone())
    }

    fn line(&mut self) -> OrderLine {
        let mut line = line(&self.text(), self.next(100) as i32);
        for _ in 0..self.next(3) {
            line.discounts.add(Discount { reason: self.text(), percent: self.next(50) as i32 });
        }
        line
    }
}

/// Everything that belongs to an order, in an order that doesn't depend on how
/// the collections were filled.
fn all_values(order: &Tracked<Order>) -> String {
    let order = order.read();
    let address =
        |address: &Reference<Address>| address.get().map(|a| (a.read().street.clone(), a.read().city.clone()));
    let mut lines: Vec<_> = order
        .lines
        .iter()
        .map(|line| {
            let line = line.read();
            let mut discounts: Vec<_> =
                line.discounts.iter().map(|d| (d.read().reason.clone(), d.read().percent)).collect();
            discounts.sort();
            (line.product.clone(), line.quantity, discounts)
        })
        .collect();
    lines.sort();
    let mut notes: Vec<_> =
        order.notes.iter().map(|n| (n.read().id, n.read().order_id, n.read().text.clone())).collect();
    notes.sort();
    let (shipping, billing) = (address(&order.shipping), address(&order.billing));
    format!("{} {} {shipping:?} {billing:?} {lines:?} {notes:?}", order.id, order.customer)
}

/// `SEEDS=300 cargo test ... random_changes` tries more.
#[tokio::test]
async fn random_changes() -> Result<()> {
    let seeds = std::env::var("SEEDS").map_or(10, |s| s.parse().unwrap());
    let databases = databases::<Shop>().await?;
    for seed in 1..=seeds {
        for database in &databases {
            let mut random = Random(0x9E37_79B9_7F4A_7C15_u64.wrapping_mul(seed));
            database.context().orders.execute_delete_async().await?;
            let mut shop = database.context();
            // Parts that were taken out, which can come back.
            let mut lines: Vec<(Tracked<Order>, Tracked<OrderLine>)> = Vec::new();
            let mut addresses: Vec<(Tracked<Order>, Tracked<Address>)> = Vec::new();
            for step in 0..60 {
                let order = random.pick(shop.orders.local()?.iter().cloned().collect::<Vec<_>>());
                let place = format!("seed {seed}, step {step}");
                match (random.next(14), order) {
                    (0 | 1, _) => {
                        let mut order = Order { customer: random.text(), ..Default::default() };
                        order.shipping.set(address(&random.text()));
                        for _ in 0..random.next(4) {
                            order.lines.add(random.line());
                        }
                        shop.orders.add(order)?;
                    }
                    (2, Some(o)) => o.write().lines.add(random.line()),
                    (3, Some(o)) => {
                        let line = random.pick(o.read().lines.iter());
                        if let Some(line) = line {
                            o.write().lines.remove(&line);
                            lines.push((o, line));
                        }
                    }
                    (4, _) => {
                        if let Some((o, line)) = lines.pop() {
                            if shop.orders.local()?.iter().any(|other| Tracked::ptr_eq(other, &o)) {
                                o.write().lines.add(&line);
                            }
                        }
                    }
                    (5, Some(o)) => {
                        if let Some(line) = random.pick(o.read().lines.iter()) {
                            line.write().quantity = random.next(100) as i32;
                        }
                    }
                    (6, Some(o)) => {
                        let line = random.pick(o.read().lines.iter());
                        if let Some(line) = line {
                            let discount = random.pick(line.read().discounts.iter());
                            match discount {
                                Some(discount) if random.next(2) == 0 => drop(line.write().discounts.remove(&discount)),
                                Some(discount) => discount.write().percent = random.next(50) as i32,
                                None => line.write().discounts.add(Discount { reason: random.text(), percent: 1 }),
                            }
                        }
                    }
                    (7, Some(o)) => {
                        let old = o.read().billing.get();
                        if let Some(old) = old {
                            addresses.push((o.clone(), old));
                        }
                        match random.next(3) {
                            0 => o.write().billing.clear(),
                            _ => o.write().billing.set(address(&random.text())),
                        }
                    }
                    (8, _) => {
                        if let Some((o, old)) = addresses.pop() {
                            if shop.orders.local()?.iter().any(|other| Tracked::ptr_eq(other, &o)) {
                                o.write().billing.set(&old);
                            }
                        }
                    }
                    (9, Some(o)) => {
                        o.read().shipping.get().expect("it is required").write().city = random.text();
                        let note = Note { text: random.text(), ..Default::default() };
                        o.write().notes.add(note);
                    }
                    (10, Some(o)) => {
                        let is_new = shop.entry(&o)?.state() == EntityState::Added;
                        shop.orders.remove(&o)?;
                        if !is_new && random.next(2) == 0 {
                            shop.entry(&o)?.set_state(EntityState::Modified)?;
                        } else if is_new && random.next(2) == 0 {
                            shop.change_tracker().detect_changes()?;
                            shop.orders.add(&o)?;
                            lines.clear();
                            addresses.clear();
                        }
                    }
                    (11, _) => shop.change_tracker().detect_changes()?,
                    (12, _) => {
                        shop.save_changes_async().await.unwrap_or_else(|e| panic!("{place}: {e}"));
                        assert!(!shop.change_tracker().has_changes()?, "{place}");
                        let mut expected: Vec<_> = shop.orders.local()?.iter().map(all_values).collect();
                        let other = database.context();
                        let mut actual: Vec<_> = other.orders.to_list_async().await?.iter().map(all_values).collect();
                        expected.sort();
                        actual.sort();
                        assert_eq!(actual, expected, "{place}");
                        if random.next(2) == 0 {
                            shop = other;
                            lines.clear();
                            addresses.clear();
                        }
                    }
                    // An order that comes back from somewhere else, with changes.
                    (13, Some(o)) => {
                        let id = o.read().id;
                        let mut other = database.context();
                        let detached =
                            other.orders.as_no_tracking().first_or_default_where_async(|o| o.id.eq(id)).await?;
                        let is_unchanged = !shop.change_tracker().has_changes()?;
                        if let Some(detached) = detached.filter(|_| is_unchanged) {
                            let detached = Tracked::new(detached);
                            detached.write().customer = random.text();
                            detached.read().shipping.get().unwrap().write().city = random.text();
                            detached.write().lines.clear();
                            detached.write().lines.add(random.line());
                            other.orders.update(&detached)?;
                            other.save_changes_async().await.unwrap_or_else(|e| panic!("{place}: {e}"));
                            other = database.context();
                            other.orders.to_list_async().await?;
                            shop = other;
                            lines.clear();
                            addresses.clear();
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    Ok(())
}
