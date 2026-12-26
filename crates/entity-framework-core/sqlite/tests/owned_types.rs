//! Owned types with tables of their own, on every kind of database.

mod common;

use common::{Database, Kind, databases, sqlite};
use rustnet_entity_framework_core::*;
use rustnet_entity_framework_core_sqlite::*;
use rustnet_system::Result;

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
        if !database.is_in_memory() {
            let db = database.context();
            assert_eq!(db.items.where_(|i| i.number.eq(1)).execute_delete_async().await?, 1);
            assert_eq!(db.items.select_many(|i| i.loans).count_async().await?, 0);
        }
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
                        if is_new && random.next(2) == 0 {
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
