//! Complex types, on every kind of database.

mod common;

use common::{Database, databases, sqlite};
use rustnet_entity_framework_core::*;
use rustnet_entity_framework_core_postgresql::*;
use rustnet_entity_framework_core_sqlite::*;
use rustnet_system::Result;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, PropertyValue)]
#[has_conversion(String)]
enum Kind {
    #[default]
    Home,
    Work,
}

#[derive(Debug, Clone, PartialEq, Default, ComplexType)]
struct Country {
    code: Option<String>,
    name: String,
}

#[derive(Debug, Clone, PartialEq, Default, ComplexType)]
struct Address {
    street: Option<String>,
    #[max_length(50)]
    city: String,
    kind: Kind,
    #[complex_property]
    country: Country,
    #[complex_property]
    former: Option<Country>,
    #[not_mapped]
    notes: Vec<String>,
}

#[derive(Debug, Default, Entity)]
struct Customer {
    id: i32,
    #[complex_property]
    home: Address,
    name: String,
    #[complex_property]
    work: Option<Address>,
    orders: Collection<Order>,
}

#[derive(Debug, Default, Entity)]
struct Order {
    id: i32,
    customer_id: i32,
    customer: Reference<Customer>,
    #[complex_property]
    ship_to: Option<Address>,
}

#[derive(DbContext)]
struct Shop {
    context: DbContext,
    customers: DbSet<Customer>,
    orders: DbSet<Order>,
}

fn country(name: &str) -> Country {
    Country { code: None, name: name.to_owned() }
}

fn address(city: &str, country_name: &str) -> Address {
    Address { city: city.to_owned(), country: country(country_name), ..Default::default() }
}

fn customer(name: &str, home: Address, work: Option<Address>) -> Customer {
    Customer { name: name.to_owned(), home, work, ..Default::default() }
}

fn work_address() -> Address {
    Address {
        street: Some("Ring Road".to_owned()),
        kind: Kind::Work,
        former: Some(Country { code: Some("XX".to_owned()), name: "Old".to_owned() }),
        ..address("Kathmandu", "Nepal")
    }
}

/// Ada works in Kathmandu, Bob doesn't, and Eve works at home.
async fn seed(database: &Database<Shop>) -> Result<()> {
    let shop = database.context();
    shop.customers.add(customer("Ada", address("Pokhara", "Nepal"), Some(work_address())))?;
    shop.save_changes_async().await?;
    shop.customers.add(customer("Bob", address("Oslo", "Norway"), None))?;
    shop.save_changes_async().await?;
    let eve = Tracked::new(customer("Eve", address("Oslo", "Norway"), Some(address("Oslo", "Norway"))));
    eve.write().orders.add(Order { ship_to: Some(work_address()), ..Default::default() });
    eve.write().orders.add(Order::default());
    shop.customers.add(&eve)?;
    assert_eq!(shop.save_changes_async().await?, 3);
    Ok(())
}

async fn names(query: Queryable<Customer>) -> Result<String> {
    Ok(query.order_by(|c| c.name).select(|c| c.name).to_list_async().await?.join(" "))
}

#[tokio::test]
async fn saves_and_reads() -> Result<()> {
    for database in databases::<Shop>().await? {
        seed(&database).await?;
        let shop = database.context();
        let all = shop.customers.order_by(|c| c.id).to_list_async().await?;
        assert_eq!(all[0].read().home, address("Pokhara", "Nepal"));
        assert_eq!(all[0].read().work, Some(work_address()));
        assert_eq!(all[1].read().work, None);
        assert_eq!(all[2].read().work, Some(address("Oslo", "Norway")));
        assert!(!shop.change_tracker().has_changes()?);

        // Every way to change a value.
        {
            let mut ada = all[0].write();
            ada.home.country.code = Some("NP".to_owned());
            ada.home.notes.push("Not a change".to_owned());
            ada.work.as_mut().unwrap().former = None;
        }
        all[1].write().work = Some(work_address());
        all[2].write().work = None;
        assert_eq!(shop.save_changes_async().await?, 3);
        assert_eq!(shop.save_changes_async().await?, 0);
        assert_eq!(all[0].read().home.notes.len(), 1);

        let all = database.context().customers.order_by(|c| c.id).as_no_tracking().to_list_async().await?;
        assert_eq!(all[0].home.country, Country { code: Some("NP".to_owned()), name: "Nepal".to_owned() });
        assert_eq!(all[0].work, Some(Address { former: None, ..work_address() }));
        assert_eq!((&all[1].work, &all[2].work), (&Some(work_address()), &None));

        let shop = database.context();
        let orders = shop.orders.include(|o| o.customer).order_by(|o| o.id).to_list_async().await?;
        assert_eq!(orders[0].read().ship_to, Some(work_address()));
        assert_eq!(orders[1].read().ship_to, None);
        let eve = orders[1].read().customer.get().unwrap().clone();
        assert_eq!(eve.read().home.city, "Oslo");
        shop.customers.remove(&eve)?;
        shop.save_changes_async().await?;
        assert_eq!((shop.customers.count_async().await?, shop.orders.count_async().await?), (2, 0));
    }
    Ok(())
}

#[tokio::test]
async fn sql() -> Result<()> {
    let database = sqlite::<Shop>().await?;
    let shop = database.context();
    let script = shop.database().generate_create_script()?;
    assert_eq!(
        script.split("\n\n").next().unwrap(),
        r#"CREATE TABLE "customers" (
    "id" INTEGER NOT NULL CONSTRAINT "PK_customers" PRIMARY KEY AUTOINCREMENT,
    "name" TEXT NOT NULL,
    "home_street" TEXT NULL,
    "home_city" TEXT NOT NULL,
    "home_kind" TEXT NOT NULL,
    "home_country_code" TEXT NULL,
    "home_country_name" TEXT NOT NULL,
    "home_former_code" TEXT NULL,
    "home_former_name" TEXT NULL,
    "work_street" TEXT NULL,
    "work_city" TEXT NULL,
    "work_kind" TEXT NULL,
    "work_country_code" TEXT NULL,
    "work_country_name" TEXT NULL,
    "work_former_code" TEXT NULL,
    "work_former_name" TEXT NULL
);"#
    );
    let ada = shop.customers.add(customer("Ada", address("Pokhara", "Nepal"), None))?.entity().clone();
    shop.save_changes_async().await?;
    database.lines.sql();
    // Only what has changed.
    ada.write().home.country.name = "NP".to_owned();
    shop.save_changes_async().await?;
    ada.write().work = Some(address("Oslo", "Norway"));
    shop.save_changes_async().await?;
    assert_eq!(
        database.lines.sql(),
        [
            "UPDATE \"customers\" SET \"home_country_name\" = @p0\nWHERE \"id\" = @p1;",
            "UPDATE \"customers\" SET \"work_city\" = @p0, \"work_kind\" = @p1, \"work_country_name\" = @p2\nWHERE \
             \"id\" = @p3;",
        ]
    );
    let sql = |query: Result<String>| {
        let sql = query.unwrap();
        sql.lines().filter(|l| !l.starts_with("--")).collect::<Vec<_>>().join(" ")
    };
    assert_eq!(
        sql(shop
            .customers
            .where_(|c| c.home.country.eq(country("Nepal")))
            .select(|c| c.work.map(|w| w.city))
            .to_query_string()),
        r#"SELECT "c"."work_city" FROM "customers" AS "c" WHERE "c"."home_country_code" IS NULL AND "c"."home_country_name" = @p0;"#
    );
    assert_eq!(
        sql(shop.customers.where_(|c| c.work.is_null()).select(|c| c.id).to_query_string()),
        r#"SELECT "c"."id" FROM "customers" AS "c" WHERE "c"."work_city" IS NULL;"#
    );
    Ok(())
}

#[tokio::test]
async fn queries() -> Result<()> {
    for database in databases::<Shop>().await? {
        seed(&database).await?;
        let shop = database.context();
        let customers = &shop.customers;
        // Properties
        assert_eq!(names(customers.where_(|c| c.home.city.eq("Oslo"))).await?, "Bob Eve");
        assert_eq!(names(customers.where_(|c| c.home.country.name.starts_with("Nep"))).await?, "Ada");
        assert_eq!(names(customers.where_(|c| c.work.city.eq("Oslo"))).await?, "Eve");
        assert_eq!(names(customers.where_(|c| c.work.kind.eq(Kind::Work))).await?, "Ada");
        assert_eq!(names(customers.where_(|c| c.work.former.name.eq("Old"))).await?, "Ada");
        // Values
        let oslo = address("Oslo", "Norway");
        assert_eq!(names(customers.where_(|c| c.home.eq(&oslo))).await?, "Bob Eve");
        assert_eq!(names(customers.where_(|c| c.home.ne(oslo.clone()))).await?, "Ada");
        assert_eq!(names(customers.where_(|c| c.work.eq(&oslo))).await?, "Eve");
        assert_eq!(names(customers.where_(|c| c.work.ne(Some(&oslo).cloned()))).await?, "Ada Bob");
        assert_eq!(names(customers.where_(|c| c.work.eq(work_address()))).await?, "Ada");
        assert_eq!(names(customers.where_(|c| c.work.eq(None))).await?, "Bob");
        assert_eq!(names(customers.where_(|c| c.work.ne(None))).await?, "Ada Eve");
        assert_eq!(names(customers.where_(|c| c.work.has_value())).await?, "Ada Eve");
        assert_eq!(names(customers.where_(|c| c.work.former.is_null())).await?, "Bob Eve");
        // Two properties of the row
        assert_eq!(names(customers.where_(|c| c.work.eq(c.home))).await?, "Eve");
        assert_eq!(names(customers.where_(|c| c.work.ne(c.home))).await?, "Ada Bob");
        assert_eq!(names(customers.where_(|c| c.home.country.eq(c.work.country))).await?, "Ada Eve");
        // Selections
        let query = customers.order_by(|c| c.home.city).then_by(|c| c.name);
        let homes: Vec<Address> = query.select(|c| c.home).to_array_async().await?;
        assert_eq!(homes, [oslo.clone(), oslo.clone(), address("Pokhara", "Nepal")]);
        let works: Vec<Option<Address>> = query.select(|c| c.work).to_array_async().await?;
        assert_eq!(works, [None, Some(oslo.clone()), Some(work_address())]);
        let cities = query.select(|c| (c.name, c.work.map(|w| w.city), c.work.former)).to_list_async().await?;
        assert_eq!(cities[0], ("Bob".to_owned(), None, None));
        assert_eq!(cities[1], ("Eve".to_owned(), Some("Oslo".to_owned()), None));
        assert_eq!(cities[2], ("Ada".to_owned(), Some("Kathmandu".to_owned()), work_address().former));
        let selected = customers.select(|c| c.home).where_(|h| h.country.name.eq("Norway"));
        assert_eq!(selected.count_async().await?, 2);
        assert_eq!(selected.distinct().to_array_async().await?, std::slice::from_ref(&oslo));
        assert_eq!(selected.select(|h| h.country).first_async().await?, country("Norway"));
        // Groups and joins
        let groups = customers.group_by(|c| c.home).select(|g| (g.key.city, g.count()));
        let mut groups = groups.to_array_async().await?;
        groups.sort();
        assert_eq!(groups, [("Oslo".to_owned(), 2), ("Pokhara".to_owned(), 1)]);
        let orders = shop.orders.join(customers, |o| o.customer_id, |c| c.id, |o, c| (o.id, o.ship_to, c.home));
        let orders = orders.order_by(|o| o.0).select(|o| (o.1, o.2)).to_array_async().await?;
        assert_eq!(orders, [(Some(work_address()), oslo.clone()), (None, oslo.clone())]);
        assert_eq!(customers.max_async(|c| c.home.city).await?, "Pokhara");
    }
    Ok(())
}

#[tokio::test]
async fn bulk_updates_and_raw_sql() -> Result<()> {
    for database in databases::<Shop>().await? {
        seed(&database).await?;
        let shop = database.context();
        let bob = shop.customers.where_(|c| c.name.eq("Bob"));
        let updated = bob.execute_update_async(|s| s.set_complex_property(|c| c.work, work_address())).await?;
        assert_eq!(updated, 1);
        assert_eq!(names(shop.customers.where_(|c| c.work.eq(work_address()))).await?, "Ada Bob");
        bob.execute_update_async(|s| s.set_complex_property_with(|c| c.home, |c| c.home)).await?;
        let update = shop.customers.execute_update_async(|s| {
            s.set_complex_property_with(|c| c.work, |c| c.home).set_property(|c| c.home.country.name, "X")
        });
        assert_eq!(update.await?, 3);
        let ada = shop.customers.where_(|c| c.name.eq("Ada")).single_async().await?;
        assert_eq!(ada.read().work, Some(address("Pokhara", "Nepal")));
        assert_eq!(ada.read().home, address("Pokhara", "X"));
        // One value isn't enough for a property that is null, and stays so.
        shop.customers
            .where_(|c| c.name.eq("Bob"))
            .execute_update_async(|s| s.set_complex_property(|c| c.work, None))
            .await?;
        let update = shop.customers.execute_update_async(|s| {
            s.set_property(|c| c.work.city, "Z")
                .set_property_with(|c| c.work.kind, |c| c.home.kind)
                .set_complex_property(|c| c.work.former, country("F"))
        });
        assert_eq!(update.await?, 3);
        assert_eq!(names(shop.customers.where_(|c| c.work.is_null() & c.work.kind.ne(Kind::Work))).await?, "Bob");
        assert_eq!(names(shop.customers.where_(|c| c.work.former.eq(country("F")))).await?, "Ada Eve");
        assert_eq!(database.context().customers.to_list_async().await?.len(), 3);
        let twice = shop.customers.execute_update_async(|s| {
            s.set_complex_property(|c| c.work, work_address()).set_property(|c| c.work.city, "Z")
        });
        assert!(twice.await.unwrap_err().message().starts_with("The property 'Customer.work.city' is set twice"));
        let pairs = shop.customers.select(|c| (c.work.kind, c.id, c.work.city));
        assert_eq!(pairs.execute_update_async(|s| s.set_property(|c| c.0, Kind::Work)).await?, 3);
        let error = shop.customers.select(|c| (c.work.kind, c.id));
        let error = error.execute_update_async(|s| s.set_property(|c| c.0, Kind::Work)).await.unwrap_err();
        assert!(
            error.message().contains("'Customer.work.kind' cannot be set, because the query doesn't say"),
            "{error}"
        );
        assert_eq!(names(shop.customers.where_(|c| c.work.kind.eq(Kind::Work))).await?, "Ada Eve");
        shop.customers.execute_update_async(|s| s.set_complex_property(|c| c.work, None)).await?;
        shop.customers.execute_update_async(|s| s.set_complex_property(|c| c.home.former, country("Y"))).await?;
        assert_eq!(names(shop.customers.where_(|c| c.work.is_null())).await?, "Ada Bob Eve");
        assert_eq!(names(shop.customers.where_(|c| c.home.former.eq(country("Y")))).await?, "Ada Bob Eve");
        if !database.is_in_memory() {
            let city = "Oslo";
            let query = shop.customers.from_sql(sql!("SELECT * FROM customers WHERE home_city = {city}"));
            assert_eq!(names(query.where_(|c| c.home.former.has_value())).await?, "Bob Eve");

            // What others leave in a row doesn't make a value.
            shop.database()
                .execute_sql_async(sql!("UPDATE customers SET work_street = 'x' WHERE name = 'Bob'"))
                .await?;
            let shop = database.context();
            let bob = shop.customers.where_(|c| c.name.eq("Bob")).single_async().await?;
            assert!(bob.read().work.is_none() && !shop.change_tracker().has_changes()?);
            let entry = shop.entry(&bob)?;
            entry.set_current_values(&entry.get_database_values_async().await?.unwrap())?;
            assert_eq!((entry.state(), bob.read().work.is_none()), (EntityState::Unchanged, true));
        }
    }
    Ok(())
}

#[tokio::test]
async fn entries() -> Result<()> {
    for database in databases::<Shop>().await? {
        seed(&database).await?;
        let shop = database.context();
        let ada = shop.customers.single_where_async(|c| c.name.eq("Ada")).await?;
        let entry = shop.entry(&ada)?;
        ada.write().home.city = "Biratnagar".to_owned();
        let home = entry.complex_property(|c| c.home);
        assert!(home.is_modified()? && !entry.complex_property(|c| c.work).is_modified()?);
        assert_eq!(home.current_value()?.city, "Biratnagar");
        assert_eq!(home.original_value()?.city, "Pokhara");
        assert!(entry.property(|c| c.home.city).is_modified()?);
        assert!(!entry.property(|c| c.home.kind).is_modified()?);
        home.set_is_modified(false)?;
        assert_eq!((ada.read().home.city.as_str(), entry.state()), ("Pokhara", EntityState::Unchanged));

        // Null and back.
        let work = entry.complex_property(|c| c.work);
        work.set_current_value(None)?;
        assert!(ada.read().work.is_none() && work.is_modified()?);
        assert_eq!(work.original_value()?, Some(work_address()));
        let error = entry.property(|c| c.work.kind).set_current_value(Kind::Home).unwrap_err();
        assert_eq!(
            error.message(),
            "The value for the property 'Customer.work.kind' cannot be set, because the complex property that it \
             belongs to is null. Set the whole value with 'write()'."
        );
        for error in [
            entry.property(|c| c.work.street).set_current_value(Some("x".to_owned())).unwrap_err(),
            entry.property(|c| c.work.city).set_current_value("x".to_owned()).unwrap_err(),
            entry.property(|c| c.work.former.name).set_current_value("x".to_owned()).unwrap_err(),
        ] {
            assert!(error.message().contains("belongs to is null"), "{error}");
        }
        entry.property(|c| c.work.street).set_current_value(None)?;
        let mut values = entry.current_values()?;
        values.set(|c| c.work.street, Some("x".to_owned()));
        assert!(entry.set_current_values(&values).unwrap_err().message().contains("'Customer.work.street'"));
        // One of the properties brings all of them back.
        entry.property(|c| c.work.kind).set_is_modified(false)?;
        assert_eq!(ada.read().work, Some(work_address()));
        assert_eq!(entry.state(), EntityState::Unchanged);
        work.set_current_value(Some(address("Oslo", "Norway")))?;
        entry.property(|c| c.work.former.name).set_is_modified(false)?;
        assert_eq!(ada.read().work.as_ref().unwrap().former, work_address().former);

        // And only those of the value that was null.
        work.set_is_modified(false)?;
        ada.write().work.as_mut().unwrap().city = "Lalitpur".to_owned();
        ada.write().work.as_mut().unwrap().former = None;
        ada.write().home.former = Some(country("Y"));
        ada.write().home.city = "Butwal".to_owned();
        entry.complex_property(|c| c.work.former).set_is_modified(false)?;
        entry.complex_property(|c| c.home.former).set_is_modified(false)?;
        assert_eq!(ada.read().work, Some(Address { city: "Lalitpur".to_owned(), ..work_address() }));
        assert_eq!((ada.read().home.city.as_str(), &ada.read().home.former), ("Butwal", &None));
        entry.property(|c| c.home.city).set_is_modified(false)?;

        ada.write().work = None;
        entry.reload_async().await?;
        assert_eq!(ada.read().work, Some(work_address()));
        assert_eq!(entry.state(), EntityState::Unchanged);
        // Someone else sets it to null.
        let other = database.context();
        other.customers.single_where_async(|c| c.name.eq("Ada")).await?.write().work = None;
        other.save_changes_async().await?;
        entry.reload_async().await?;
        assert_eq!(ada.read().work, None);

        home.set_is_modified(true)?;
        assert_eq!(shop.save_changes_async().await?, 1);
        // Values of another entity.
        let values = entry.current_values()?;
        assert_eq!(values.get(|c| c.home.city)?, "Pokhara");
        let bob = shop.customers.single_where_async(|c| c.name.eq("Bob")).await?;
        bob.write().work = Some(work_address());
        shop.change_tracker().detect_changes()?;
        assert!(shop.entry(&bob)?.property(|c| c.work.city).is_modified()?);
    }
    Ok(())
}

#[derive(Debug, Default, Clone, PartialEq, ComplexType)]
struct Audit {
    #[database_generated(identity)]
    number: i32,
    #[concurrency_check]
    revision: i32,
    #[column("changed_by", type_name = "varchar(20)")]
    user: Option<String>,
}

#[derive(Debug, Default, Clone, PartialEq, ComplexType)]
struct Range<T: PropertyValue + Default + Clone + PartialEq> {
    from: T,
    to: Option<T>,
}

#[derive(Debug, Default, Entity)]
#[derived(Contract)]
struct Document {
    id: i32,
    #[complex_property]
    audit: Audit,
}

#[derive(Debug, Default, Entity)]
struct Contract {
    #[base]
    document: Document,
    #[complex_property]
    years: Range<i32>,
    #[complex_property]
    price: Option<Range<f64>>,
    title: String,
}

#[derive(Debug, Default, Entity)]
#[keyless]
struct Line {
    title: String,
    #[complex_property]
    price: Option<Range<f64>>,
}

#[derive(DbContext)]
struct Archive {
    context: DbContext,
    documents: DbSet<Document>,
    contracts: DbSet<Contract>,
}

impl Archive {
    fn on_model_creating(model: &mut ModelBuilder) -> Result<()> {
        model.entity_with::<Document>(|document| {
            document.property(|d| d.audit.number).has_default_value(7);
        });
        model.entity_with::<Contract>(|contract| {
            contract.property(|c| c.years.from).has_default_value(2000);
            contract.complex_property(|c| c.price).property(|p| p.to).has_column_name("top");
        });
        model.entity::<Line>().to_view("lines");
        Ok(())
    }
}

#[tokio::test]
async fn hierarchies_generics_and_generated_values() -> Result<()> {
    for database in databases::<Archive>().await? {
        let archive = database.context();
        let price = Some(Range { from: 1.5, to: None });
        let contract = Contract { title: "A".to_owned(), price: price.clone(), ..Default::default() };
        let contract = archive.contracts.add(contract)?.entity().clone();
        archive.documents.add(Document::default())?;
        archive.save_changes_async().await?;
        // Values of the database, and of the client.
        assert_eq!(contract.read().years, Range { from: 2000, to: None });
        let number = contract.read().audit.number;
        assert_eq!(number, 7);

        let other = database.context();
        let same = other.contracts.single_async().await?;
        assert_eq!((&same.read().price, same.read().audit.number), (&price, number));
        assert_eq!(other.documents.count_where_async(|d| d.audit.number.eq(number)).await?, 2);
        let query = other.documents.where_(|d| d.is::<Contract>() & d.cast::<Contract>().years.from.eq(2000));
        assert_eq!(query.count_async().await?, 1);
        let documents = other.documents.order_by(|d| d.id).to_list_async().await?;
        assert_eq!(documents.iter().filter(|d| d.is::<Contract>()).count(), 1);

        // The concurrency token of a complex type.
        same.write().audit.revision = 1;
        same.write().years.to = Some(2010);
        other.save_changes_async().await?;
        contract.write().audit.user = Some("Ash".to_owned());
        let error = archive.save_changes_async().await.unwrap_err();
        assert!(error.to_string().contains("DbUpdateConcurrencyException"), "{error}");
        let entry = archive.entry(&contract)?;
        entry.reload_async().await?;
        assert_eq!(contract.read().years, Range { from: 2000, to: Some(2010) });
        contract.write().audit = Audit { number, revision: 2, user: Some("Ash".to_owned()) };
        contract.write().price = None;
        assert_eq!(archive.save_changes_async().await?, 1);
        let again = database.context().contracts.single_async().await?;
        assert_eq!((again.read().audit.revision, &again.read().price), (2, &None));

        if !database.is_in_memory() {
            let create = "CREATE VIEW lines AS SELECT title, 1.5 AS price_from, NULL AS price_to FROM documents WHERE \
                          title IS NOT NULL";
            if let common::Kind::Sqlite(_) = database.kind {
                archive.database().execute_sql_raw_async(create, ()).await?;
                let line = archive.set::<Line>()?.as_no_tracking().single_async().await?;
                assert_eq!((line.title.as_str(), &line.price), ("A", &price));
            }
        }
    }
    Ok(())
}

/// Columns that have a value or need one although the property is null.
#[tokio::test]
async fn values_of_an_optional_property() -> Result<()> {
    #[derive(Debug, Default, Clone, PartialEq, ComplexType)]
    struct Review {
        #[database_generated(identity)]
        number: i32,
        note: Option<String>,
        #[required]
        author: Option<String>,
    }
    #[derive(Debug, Default, Entity)]
    struct Page {
        id: i32,
        #[complex_property]
        review: Option<Review>,
        title: String,
    }
    #[derive(DbContext)]
    struct Pages {
        context: DbContext,
        pages: DbSet<Page>,
    }
    impl Pages {
        fn on_model_creating(model: &mut ModelBuilder) -> Result<()> {
            model.entity_with::<Page>(|page| {
                page.property(|p| p.review.number).has_default_value(5);
                page.property(|p| p.review.note).has_default_value("new".to_owned());
            });
            Ok(())
        }
    }
    for database in databases::<Pages>().await? {
        let db = database.context();
        let page = db.pages.add(Page::default())?.entity().clone();
        db.save_changes_async().await?;
        assert!(page.read().review.is_none() && !db.change_tracker().has_changes()?);
        // The defaults are for values that aren't set, and not for null.
        assert_eq!(db.pages.count_where_async(|p| p.review.note.eq("new")).await?, 0);
        let db = database.context();
        let page = db.pages.single_async().await?;
        assert!(page.read().review.is_none() && !db.change_tracker().has_changes()?);

        page.write().review = Some(Review { number: 1, ..Default::default() });
        let error = db.save_changes_async().await.unwrap_err();
        assert_eq!(
            error.message(),
            "Required properties '{'review.author'}' are missing for the instance of entity type 'Page'."
        );
        page.write().review.as_mut().unwrap().author = Some("Ada".to_owned());
        assert_eq!(db.save_changes_async().await?, 1);
        let second = Review { author: Some("Bob".to_owned()), ..Default::default() };
        let second = db.pages.add(Page { review: Some(second), ..Default::default() })?.entity().clone();
        db.save_changes_async().await?;
        let second = second.read().review.clone().unwrap();
        assert_eq!((second.number, second.note.as_deref()), (5, Some("new")));

        let error = db.pages.execute_update_async(|s| s.set_property(|p| p.review.author, None)).await.unwrap_err();
        assert_eq!(
            error.message(),
            "The property 'Page.review.author' is required, so 'execute_update_async' cannot set it to null."
        );
        let update =
            |review: Option<Review>| db.pages.execute_update_async(|s| s.set_complex_property(|p| p.review, review));
        assert!(
            update(Some(Review::default())).await.unwrap_err().message().contains("'Page.review.author' is required")
        );
        assert_eq!(update(None).await?, 2);
    }
    Ok(())
}

/// A row version in a complex type, which every update changes. SQLite has none.
#[tokio::test]
async fn row_versions() -> Result<()> {
    #[derive(Debug, Default, Clone, PartialEq, ComplexType)]
    struct Audit {
        #[timestamp]
        version: u32,
        user: String,
    }
    #[derive(Debug, Default, Entity)]
    struct Note {
        id: i32,
        text: String,
        #[complex_property]
        audit: Audit,
    }
    #[derive(DbContext)]
    struct Notes {
        context: DbContext,
        notes: DbSet<Note>,
    }
    fn audit(user: &str) -> Audit {
        Audit { version: 0, user: user.to_owned() }
    }
    let is_supported = |database: &Database<Notes>| !matches!(database.kind, common::Kind::Sqlite(_));
    for database in databases::<Notes>().await?.into_iter().filter(is_supported) {
        let db = database.context();
        let note = db.notes.add(Note { audit: audit("Ada"), ..Default::default() })?.entity().clone();
        db.save_changes_async().await?;
        let version = note.read().audit.version;
        assert_ne!(version, 0);

        let other = database.context();
        let updated = other.notes.execute_update_async(|s| s.set_complex_property(|n| n.audit, audit("Bob"))).await?;
        assert_eq!(updated, 1);
        let now = other.notes.select(|n| n.audit).single_async().await?;
        assert!(now.user == "Bob" && ![0, version].contains(&now.version), "{now:?}");
        note.write().text = "x".to_owned();
        let error = db.save_changes_async().await.unwrap_err();
        assert!(error.to_string().contains("DbUpdateConcurrencyException"), "{error}");
    }
    Ok(())
}

/// A name in an attribute is used for every property with the type.
#[tokio::test]
async fn a_column_for_two_properties() -> Result<()> {
    #[derive(Entity, Default)]
    struct Page {
        id: i32,
        #[complex_property]
        draft: Audit,
        #[complex_property]
        published: Audit,
    }
    #[derive(DbContext)]
    struct Pages {
        context: DbContext,
        #[allow(dead_code)]
        pages: DbSet<Page>,
    }
    let options = DbContextOptionsBuilder::new().use_sqlite("Data Source=:memory:").options();
    let error = Pages::from_options(options).and_then(|db| db.context.database().generate_create_script());
    assert_eq!(
        error.unwrap_err().message(),
        "'Page.draft.user' and 'Page.published.user' are both mapped to column 'changed_by' in 'pages', but the \
         properties are contained within the same hierarchy. All properties on an entity type must be mapped to \
         different columns."
    );
    Ok(())
}

/// PostgreSQL only looks at the first 63 bytes of a name.
#[test]
fn columns_with_long_names() {
    #[derive(Default, ComplexType)]
    struct Registration {
        country_information_code: String,
        country_information_name: String,
    }
    #[derive(Default, ComplexType)]
    struct Correspondence {
        #[complex_property]
        country_of_registration: Registration,
    }
    #[derive(Entity, Default)]
    struct Company {
        id: i32,
        #[complex_property]
        previous_correspondence_address: Correspondence,
    }
    #[derive(DbContext)]
    struct Companies {
        context: DbContext,
        #[allow(dead_code)]
        companies: DbSet<Company>,
    }
    let script = |options: &mut DbContextOptionsBuilder| {
        Companies::from_options(options.options())?.context.database().generate_create_script()
    };
    assert!(script(DbContextOptionsBuilder::new().use_sqlite("Data Source=:memory:")).is_ok());
    let error = script(DbContextOptionsBuilder::new().use_npgsql("Host=localhost")).unwrap_err();
    assert_eq!(
        error.message(),
        "The columns 'previous_correspondence_address_country_of_registration_country_information_code' and \
         'previous_correspondence_address_country_of_registration_country_information_name' of the table 'companies' \
         have the same first 63 bytes, and the database doesn't look at the rest. Give one of them a shorter name with \
         'has_column_name'."
    );
}

struct Random(u64);

impl Random {
    fn next(&mut self, count: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 32) as usize % count
    }

    fn text(&mut self) -> String {
        ["", "a", "b"][self.next(3)].to_owned()
    }

    fn option<T>(&mut self, value: impl FnOnce(&mut Self) -> T) -> Option<T> {
        (self.next(2) == 0).then(|| value(self))
    }

    fn country(&mut self) -> Country {
        Country { code: self.option(Self::text), name: self.text() }
    }

    fn address(&mut self) -> Address {
        Address {
            street: self.option(Self::text),
            city: self.text(),
            kind: [Kind::Home, Kind::Work][self.next(2)],
            country: self.country(),
            former: self.option(Self::country),
            notes: Vec::new(),
        }
    }
}

/// Changes values in all ways, and compares them with what a new context reads,
/// and the comparisons of a query with those of Rust.
#[tokio::test]
async fn random_changes() -> Result<()> {
    let seeds = std::env::var("SEEDS").map_or(10, |s| s.parse().unwrap());
    let databases = databases::<Shop>().await?;
    for seed in 1..=seeds {
        for database in &databases {
            let mut random = Random(0x9E37_79B9_7F4A_7C15_u64.wrapping_mul(seed));
            database.context().customers.execute_delete_async().await?;
            let mut shop = database.context();
            for _ in 0..40 {
                let all: Vec<_> = shop.customers.local()?.iter().cloned().collect();
                let pick = (!all.is_empty()).then(|| all[random.next(all.len())].clone());
                match (random.next(9), pick) {
                    (0 | 1, _) => {
                        let work = random.option(Random::address);
                        shop.customers.add(customer(&random.text(), random.address(), work))?;
                    }
                    (2, Some(c)) => c.write().work = random.option(Random::address),
                    (3, Some(c)) => c.write().home.former = random.option(Random::country),
                    (4, Some(c)) => {
                        let (country, city) = (random.country(), random.text());
                        if let Some(work) = &mut c.write().work {
                            (work.country, work.city) = (country, city);
                        }
                    }
                    (5, Some(c)) => {
                        let work = random.option(Random::address);
                        shop.entry(&c)?.complex_property(|c| c.work).set_current_value(work)?;
                    }
                    (6, Some(c)) => {
                        let entry = shop.entry(&c)?;
                        let is_modified = random.next(2) == 0;
                        match random.next(3) {
                            0 => entry.property(|c| c.work.kind).set_is_modified(is_modified)?,
                            1 => entry.property(|c| c.work.former.code).set_is_modified(is_modified)?,
                            _ => entry.complex_property(|c| c.home.former).set_is_modified(is_modified)?,
                        }
                    }
                    (7, Some(c)) => drop(shop.customers.remove(&c)?),
                    (8, _) => {
                        shop.save_changes_async().await?;
                        let describe = |c: &Tracked<Customer>| {
                            let c = c.read();
                            format!("{} {} {:?} {:?}", c.id, c.name, c.home, c.work)
                        };
                        let mut expected: Vec<_> = shop.customers.local()?.iter().map(describe).collect();
                        shop = database.context();
                        let all = shop.customers.to_list_async().await?;
                        let mut actual: Vec<_> = all.iter().map(describe).collect();
                        expected.sort();
                        actual.sort();
                        assert_eq!(actual, expected, "seed {seed}");

                        let ids = |filter: &dyn Fn(&Customer) -> bool| {
                            let mut ids: Vec<_> =
                                all.iter().filter(|c| filter(&c.read())).map(|c| c.read().id).collect();
                            ids.sort();
                            ids
                        };
                        let customers = shop.customers.order_by(|c| c.id);
                        for _ in 0..5 {
                            let (one, home) = (random.country(), random.option(Random::address));
                            let (some, work) = (random.option(Random::country), all.first().cloned());
                            let work = work.map_or(home, |c| c.read().work.clone());
                            let query =
                                customers.where_(|c| c.home.country.eq(&one) | c.work.country.eq(c.home.country));
                            assert_eq!(
                                query.select(|c| c.id).to_array_async().await?,
                                ids(&|c| c.home.country == one
                                    || Some(&c.home.country) == c.work.as_ref().map(|w| &w.country)),
                            );
                            let query = customers.where_(|c| c.home.former.ne(&some) & c.work.ne(&work));
                            assert_eq!(
                                query.select(|c| c.id).to_array_async().await?,
                                ids(&|c| c.home.former != some && c.work != work),
                            );
                            let query = customers.where_(|c| c.home.former.ne(c.work.former) | c.work.eq(c.home));
                            assert_eq!(
                                query.select(|c| c.id).to_array_async().await?,
                                ids(&|c| c.home.former != c.work.as_ref().and_then(|w| w.former.clone())
                                    || c.work.as_ref() == Some(&c.home)),
                            );
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    Ok(())
}
