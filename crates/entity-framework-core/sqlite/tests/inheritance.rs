//! Table-per-hierarchy inheritance, on every kind of database.

mod common;

use common::{Database, databases, sqlite};
use rustnet_entity_framework_core::*;
use rustnet_entity_framework_core_sqlite::*;
use rustnet_system::{ExceptionKind, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, PropertyValue)]
#[has_conversion(String)]
enum Mood {
    #[default]
    Calm,
    Grumpy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, PropertyValue)]
#[has_conversion(String)]
enum Training {
    #[default]
    Untrained,
    Rescue,
}

#[derive(Debug, Entity, Default)]
struct Person {
    id: i32,
    name: String,
    animals: Collection<Animal>,
}

#[derive(Debug, Entity, Default)]
#[derived(Cat, Dog)]
struct Animal {
    id: i32,
    name: String,
    owner_id: Option<i32>,
    owner: Reference<Person>,
}

#[derive(Debug, Entity, Default)]
#[derived(Lion)]
struct Cat {
    #[base]
    animal: Animal,
    lives: i32,
    /// Another column than the one of the dog.
    mood: Mood,
    /// The same column as the one of the dog.
    #[column("level")]
    level: Option<Mood>,
    toys: Collection<Toy>,
}

#[derive(Debug, Entity, Default)]
struct Lion {
    #[base]
    cat: Cat,
    pride: Option<String>,
}

#[derive(Debug, Entity, Default)]
struct Dog {
    #[base]
    animal: Animal,
    breed: String,
    mood: Option<String>,
    #[column("level")]
    level: Training,
    best_friend_id: Option<i32>,
    best_friend: Reference<Cat>,
}

#[derive(Debug, Entity, Default)]
struct Toy {
    id: i32,
    name: String,
    cat_id: i32,
    cat: Reference<Cat>,
}

#[derive(DbContext)]
struct Zoo {
    context: DbContext,
    animals: DbSet<Animal>,
    cats: DbSet<Cat>,
    dogs: DbSet<Dog>,
    people: DbSet<Person>,
    toys: DbSet<Toy>,
}

fn animal(name: &str) -> Animal {
    Animal { name: name.to_owned(), ..Default::default() }
}

fn cat(name: &str, lives: i32) -> Cat {
    Cat { animal: animal(name), lives, level: Some(Mood::Grumpy), ..Default::default() }
}

fn dog(name: &str, breed: &str) -> Dog {
    Dog { animal: animal(name), breed: breed.to_owned(), level: Training::Rescue, ..Default::default() }
}

fn lion(name: &str, pride: &str) -> Lion {
    Lion { cat: cat(name, 1), pride: Some(pride.to_owned()) }
}

/// An animal, two cats, one of which is a lion, and two dogs.
async fn seed(database: &Database<Zoo>) -> Result<()> {
    let zoo = database.context();
    let ada = Tracked::new(Person { name: "Ada".to_owned(), ..Default::default() });
    let tom = Tracked::new(cat("Tom", 9));
    tom.write().owner.set(&ada);
    tom.write().toys.add(Toy { name: "Mouse".to_owned(), ..Default::default() });
    tom.write().toys.add(Toy { name: "Ball".to_owned(), ..Default::default() });
    let rex = Tracked::new(dog("Rex", "Boxer"));
    rex.write().owner.set(&ada);
    rex.write().best_friend.set(&tom);
    let mut saved = 0;
    // One by one, so that they have the keys 1 to 5.
    zoo.animals.add(animal("Generic"))?;
    saved += zoo.save_changes_async().await?;
    zoo.animals.add(&tom)?;
    saved += zoo.save_changes_async().await?;
    zoo.animals.add(lion("Simba", "Pride Rock"))?;
    saved += zoo.save_changes_async().await?;
    zoo.dogs.add(rex)?;
    saved += zoo.save_changes_async().await?;
    zoo.add(dog("Fido", "Poodle"))?;
    saved += zoo.save_changes_async().await?;
    assert_eq!(saved, 8);
    Ok(())
}

fn names<T: Entity>(entities: impl IntoIterator<Item = Tracked<T>>, name: impl Fn(&T) -> &str) -> Vec<String> {
    entities.into_iter().map(|e| name(&e.read()).to_owned()).collect()
}

#[tokio::test]
async fn saves_and_reads_all_types() -> Result<()> {
    for database in databases::<Zoo>().await? {
        seed(&database).await?;
        let zoo = database.context();
        let animals = zoo.animals.order_by(|a| a.id).to_list_async().await?;
        assert_eq!(names(animals.iter().cloned(), |a| &a.name), ["Generic", "Tom", "Simba", "Rex", "Fido"]);
        let kinds = animals.iter().map(|a| (a.is::<Animal>(), a.is::<Cat>(), a.is::<Lion>(), a.is::<Dog>()));
        assert_eq!(
            kinds.collect::<Vec<_>>(),
            [
                (true, false, false, false),
                (true, true, false, false),
                (true, true, true, false),
                (true, false, false, true),
                (true, false, false, true)
            ]
        );
        let tom = animals[1].downcast::<Cat>().unwrap();
        assert_eq!((tom.read().lives, tom.read().mood, tom.read().level), (9, Mood::Calm, Some(Mood::Grumpy)));
        assert!(animals[1].downcast::<Lion>().is_none() && animals[1].downcast::<Dog>().is_none());
        let simba = animals[2].downcast::<Lion>().unwrap();
        assert_eq!((simba.read().lives, simba.read().pride.as_deref()), (1, Some("Pride Rock")));
        assert_eq!(animals[3].downcast::<Dog>().unwrap().read().level, Training::Rescue);

        // The same instance, whatever set it comes from.
        let cats = zoo.cats.order_by(|c| c.name).to_list_async().await?;
        assert_eq!(names(cats.iter().cloned(), |c| &c.name), ["Simba", "Tom"]);
        assert!(Tracked::ptr_eq(&cats[1], &tom));
        assert!(Tracked::ptr_eq(&cats[0].clone().upcast::<Animal>(), &animals[2]));
        assert_eq!(zoo.entry(&animals[2])?.metadata().name(), "Lion");
        assert_eq!(zoo.change_tracker().entries_of::<Cat>()?.len(), 2);

        // Changes of a derived type through the base type, and the other way.
        animals[1].write().name = "Thomas".to_owned();
        tom.write().lives = 8;
        simba.write().pride = None;
        assert_eq!(zoo.save_changes_async().await?, 2);
        let zoo = database.context();
        let tom = zoo.cats.single_where_async(|c| c.lives.eq(8)).await?;
        assert_eq!(tom.read().name, "Thomas");
        assert!(zoo.set::<Lion>()?.single_async().await?.read().pride.is_none());

        // His friend has no other one.
        zoo.dogs.load_async().await?;
        zoo.animals.remove(&tom)?;
        assert_eq!(zoo.toys.count_async().await?, 2);
        zoo.save_changes_async().await?;
        assert_eq!(zoo.cats.count_async().await?, 1);
        if !database.is_in_memory() {
            assert_eq!(zoo.toys.count_async().await?, 0);
        }
    }
    Ok(())
}

#[tokio::test]
async fn sql_of_queries() -> Result<()> {
    let database = sqlite::<Zoo>().await?;
    let zoo = database.context();
    let columns = r#""a"."id", "a"."name", "a"."owner_id", "a"."lives", "a"."mood", "a"."level", "a"."pride", "#;
    let own = format!(r#"SELECT {columns}NULL, NULL, NULL, NULL, "a"."discriminator" FROM "animals" AS "a""#);
    let sql = |query: Result<String>| {
        let lines = query.unwrap();
        lines.lines().filter(|l| !l.starts_with("--")).collect::<Vec<_>>().join(" ")
    };
    // Every row has a type that the model knows.
    let all = r#""a"."breed", "a"."Dog_mood", "a"."level", "a"."best_friend_id", "a"."discriminator""#;
    assert_eq!(sql(zoo.animals.to_query_string()), format!(r#"SELECT {columns}{all} FROM "animals" AS "a";"#));
    assert_eq!(
        sql(zoo.cats.where_(|c| c.lives.gt(3)).to_query_string()),
        format!(r#"{own} WHERE "a"."discriminator" IN (@p0, @p1) AND "a"."lives" > @p2;"#)
    );
    assert_eq!(
        sql(zoo.animals.of_type::<Lion>().select(|l| l.pride).to_query_string()),
        r#"SELECT "a"."pride" FROM "animals" AS "a" WHERE "a"."discriminator" = @p0;"#
    );
    assert_eq!(
        sql(zoo.animals.where_(|a| !a.is::<Dog>()).select(|a| a.name).to_query_string()),
        r#"SELECT "a"."name" FROM "animals" AS "a" WHERE "a"."discriminator" <> @p0;"#
    );
    assert_eq!(zoo.dogs.where_(|d| d.breed.eq("x")).execute_delete_async().await?, 0);
    assert_eq!(
        database.lines.sql(),
        [r#"DELETE FROM "animals" AS "a"
WHERE "a"."discriminator" = @p0 AND "a"."breed" = @p1;"#]
    );
    let script = zoo.database().generate_create_script()?;
    let table = script.split("\n\n").find(|s| s.starts_with("CREATE TABLE \"animals\"")).unwrap();
    assert_eq!(
        table,
        r#"CREATE TABLE "animals" (
    "id" INTEGER NOT NULL CONSTRAINT "PK_animals" PRIMARY KEY AUTOINCREMENT,
    "name" TEXT NOT NULL,
    "owner_id" INTEGER NULL,
    "lives" INTEGER NULL,
    "mood" TEXT NULL,
    "level" TEXT NULL,
    "pride" TEXT NULL,
    "breed" TEXT NULL,
    "Dog_mood" TEXT NULL,
    "best_friend_id" INTEGER NULL,
    "discriminator" TEXT NOT NULL,
    CONSTRAINT "FK_animals_people_owner_id" FOREIGN KEY ("owner_id") REFERENCES "people" ("id"),
    CONSTRAINT "FK_animals_animals_best_friend_id" FOREIGN KEY ("best_friend_id") REFERENCES "animals" ("id")
);"#
    );
    // Entities only write their own columns.
    zoo.animals.add(lion("Simba", "Pride Rock"))?;
    zoo.save_changes_async().await?;
    assert_eq!(
        database.lines.sql(),
        [r#"INSERT INTO "animals" ("name", "owner_id", "lives", "mood", "level", "pride", "discriminator")
VALUES (@p0, @p1, @p2, @p3, @p4, @p5, @p6)
RETURNING "id";"#]
    );
    Ok(())
}

#[tokio::test]
async fn conditions_on_the_type() -> Result<()> {
    for database in databases::<Zoo>().await? {
        seed(&database).await?;
        let zoo = database.context();
        let animals = zoo.animals.order_by(|a| a.id);
        assert_eq!(names(animals.of_type::<Lion>().to_list_async().await?, |l| &l.name), ["Simba"]);
        assert_eq!(names(animals.of_type::<Cat>().to_list_async().await?, |l| &l.name), ["Tom", "Simba"]);
        assert_eq!(animals.of_type::<Animal>().count_async().await?, 5);
        assert_eq!(zoo.cats.of_type::<Lion>().count_async().await?, 1);
        let read = |query: Queryable<String>| async move { query.to_array_async().await };
        assert_eq!(read(animals.where_(|a| a.is::<Dog>()).select(|a| a.name)).await?, ["Rex", "Fido"]);
        assert_eq!(read(animals.where_(|a| !a.is::<Cat>()).select(|a| a.name)).await?, ["Generic", "Rex", "Fido"]);
        assert_eq!(read(animals.where_(|a| a.cast::<Cat>().lives.gt(2)).select(|a| a.name)).await?, ["Tom"]);
        assert_eq!(
            read(animals.where_(|a| a.cast::<Dog>().breed.starts_with("P").or(a.is::<Lion>())).select(|a| a.name))
                .await?,
            ["Simba", "Fido"]
        );
        // The first two after sorting, and only then the cats.
        assert_eq!(read(animals.take(2).of_type::<Cat>().select(|a| a.name)).await?, ["Tom"]);
        assert_eq!(read(animals.of_type::<Cat>().take(2).select(|a| a.name)).await?, ["Tom", "Simba"]);
        let lives = animals.select(|a| a.as_type::<Cat>().map(|c| c.lives)).to_array_async().await?;
        assert_eq!(lives, [None, Some(9), Some(1), None, None]);
        let levels = animals.select(|a| (a.as_type::<Cat>().map(|c| c.level), a.is::<Dog>())).to_array_async().await?;
        assert_eq!(
            levels[..4],
            [(None, false), (Some(Mood::Grumpy), false), (Some(Mood::Grumpy), false), (None, true)]
        );
        let pairs = animals.select(|a| (a.name, a.as_type::<Lion>())).to_array_async().await?;
        assert!(pairs.iter().all(|(name, lion)| lion.is_some() == (name == "Simba")));
        assert_eq!(pairs[2].1.as_ref().unwrap().read().pride.as_deref(), Some("Pride Rock"));

        assert_eq!(zoo.cats.sum_async(|c| c.lives).await?, 10);
        assert_eq!(zoo.animals.count_where_async(|a| a.is::<Lion>()).await?, 1);
        assert!(zoo.dogs.all_async(|d| d.level.eq(Training::Rescue)).await?);
        let counts = zoo.animals.group_by(|a| a.is::<Cat>()).select(|g| (g.key, g.count()));
        let mut counts = counts.to_array_async().await?;
        counts.sort();
        assert_eq!(counts.iter().map(|(k, c)| (*k, *c as usize)).collect::<Vec<_>>(), [(false, 3), (true, 2)]);
        let distinct = zoo.cats.distinct().count_async().await?;
        assert_eq!(distinct, 2);
        let grouped = zoo.dogs.group_by(|d| d).select(|g| (g.key, g.count())).to_array_async().await?;
        assert_eq!(grouped.len(), 2);

        // Without tracking: plain entities.
        let cats = zoo.cats.as_no_tracking().order_by(|c| c.name).to_array_async().await?;
        assert_eq!((cats[1].name.as_str(), cats[1].lives), ("Tom", 9));
        let mut stream = zoo.animals.of_type::<Dog>().as_async_enumerable();
        let mut count = 0;
        while let Some(dog) = stream.next_async().await {
            assert!(dog?.is::<Dog>());
            count += 1;
        }
        assert_eq!(count, 2);
    }
    Ok(())
}

#[tokio::test]
async fn finds_by_key_and_type() -> Result<()> {
    for database in databases::<Zoo>().await? {
        seed(&database).await?;
        let zoo = database.context();
        let rex = zoo.dogs.first_where_async(|d| d.name.eq("Rex")).await?;
        let id = rex.read().id;
        let zoo = database.context();
        assert!(zoo.cats.find_async(id).await?.is_none());
        assert!(zoo.find_async::<Lion>(id).await?.is_none());
        let found = zoo.animals.find_async(id).await?.unwrap();
        assert!(found.is::<Dog>());
        assert!(Tracked::ptr_eq(&zoo.dogs.find_async(id).await?.unwrap().upcast(), &found));
        // It is tracked now, and still not a cat.
        assert!(zoo.cats.find_async(id).await?.is_none());
        let entry = zoo.entry(&found)?;
        assert_eq!(entry.property(|a| a.name).current_value()?, "Rex");
        zoo.dogs.where_(|d| d.id.eq(id)).execute_update_async(|s| s.set_property(|d| d.breed, "Mix")).await?;
        entry.reload_async().await?;
        assert_eq!(found.downcast::<Dog>().unwrap().read().breed, "Mix");
        assert_eq!(entry.state(), EntityState::Unchanged);
    }
    Ok(())
}

#[tokio::test]
async fn relationships() -> Result<()> {
    for database in databases::<Zoo>().await? {
        seed(&database).await?;
        // From a base type, to one, and in an untracked query.
        let zoo = database.context();
        let ada = zoo.people.include(|p| p.animals).single_async().await?;
        let mut kinds: Vec<_> = ada.read().animals.iter().map(|a| (a.read().name.clone(), a.is::<Dog>())).collect();
        kinds.sort();
        assert_eq!(kinds, [("Rex".to_owned(), true), ("Tom".to_owned(), false)]);
        let rex = zoo.dogs.first_where_async(|d| d.name.eq("Rex")).await?;
        // `Tom` is tracked, so the reference is there without an `include`.
        assert_eq!(rex.read().best_friend.get().unwrap().read().name, "Tom");

        let zoo = database.context();
        let animals = zoo.animals.include(|a| a.cast::<Cat>().toys).include(|a| a.cast::<Dog>().best_friend);
        let animals = animals.include(|a| a.owner).order_by(|a| a.id).to_list_async().await?;
        let tom = animals[1].downcast::<Cat>().unwrap();
        assert_eq!(tom.read().toys.len(), 2);
        assert_eq!(tom.read().owner.get().unwrap().read().name, "Ada");
        assert!(animals[2].downcast::<Lion>().unwrap().read().toys.is_empty());
        let rex = animals[3].downcast::<Dog>().unwrap();
        assert!(Tracked::ptr_eq(&rex.read().best_friend.get().unwrap(), &tom));

        let zoo = database.context();
        let dogs = zoo.dogs.include(|d| d.best_friend).then_include(|c| c.toys).as_no_tracking();
        let dogs = dogs.order_by(|d| d.id).to_array_async().await?;
        assert_eq!(dogs[0].best_friend.get().unwrap().read().toys.len(), 2);
        assert!(dogs[1].best_friend.get().is_none());
        let people = zoo.people.include(|p| p.animals).as_no_tracking().to_array_async().await?;
        assert_eq!(people[0].animals.iter().filter(|a| a.is::<Cat>()).count(), 1);
        let toys = zoo.toys.include(|t| t.cat).to_list_async().await?;
        assert_eq!(toys[0].read().cat.get().unwrap().read().lives, 9);
        // Loading of one entity.
        let zoo = database.context();
        let tom = zoo.cats.first_where_async(|c| c.name.eq("Tom")).await?;
        zoo.entry(&tom)?.collection(|c| c.toys).load_async().await?;
        assert_eq!(tom.read().toys.len(), 2);

        // Joins, also with the elements of a collection.
        let pairs = zoo.toys.join(&zoo.cats, |t| t.cat_id, |c| c.id, |t, c| (t.name, c.name));
        assert_eq!(pairs.count_async().await?, 2);
        let pairs =
            zoo.dogs.left_join(&zoo.cats, |d| d.best_friend_id, |c| c.id, |d, c| (d.name, c)).order_by(|(d, _)| d);
        let pairs = pairs.to_array_async().await?;
        assert!(pairs[0].1.is_none() && pairs[1].1.as_ref().unwrap().read().name == "Tom");
        assert_eq!(zoo.cats.select_many(|c| c.toys).count_async().await?, 2);
        assert_eq!(zoo.people.select_many(|p| p.animals).of_type::<Dog>().count_async().await?, 1);

        // Another cat that has the friend and the toys of the first one.
        let lion = zoo.set::<Lion>()?.include(|l| l.toys).single_async().await?;
        let rex = zoo.dogs.first_where_async(|d| d.name.eq("Rex")).await?;
        rex.write().best_friend.set(&lion);
        let toys = tom.read().toys.iter().collect::<Vec<_>>();
        for toy in &toys {
            lion.write().toys.add(toy);
        }
        zoo.save_changes_async().await?;
        assert!(tom.read().toys.is_empty());
        zoo.animals.remove(&tom)?;
        zoo.save_changes_async().await?;
        let zoo = database.context();
        assert_eq!(zoo.toys.count_async().await?, 2);
        let rex = zoo.dogs.include(|d| d.best_friend).first_where_async(|d| d.name.eq("Rex")).await?;
        assert!(rex.read().best_friend.get().unwrap().is::<Lion>());
    }
    Ok(())
}

#[tokio::test]
async fn replaces_an_entity_of_another_type() -> Result<()> {
    for database in databases::<Zoo>().await? {
        seed(&database).await?;
        let zoo = database.context();
        let tom = zoo.cats.include(|c| c.toys).first_where_async(|c| c.name.eq("Tom")).await?;
        let id = tom.read().id;
        zoo.people.include(|p| p.animals).load_async().await?;
        zoo.dogs.load_async().await?;
        zoo.animals.remove(&tom)?;
        let mut spot = dog("Spot", "Dalmatian");
        spot.id = id;
        let spot = zoo.dogs.add(spot)?.entity();
        zoo.save_changes_async().await?;
        let zoo = database.context();
        let found = zoo.animals.find_async(id).await?.unwrap();
        assert!(found.is::<Dog>());
        assert_eq!(found.read().name, spot.read().name);
        assert_eq!(found.downcast::<Dog>().unwrap().read().breed, "Dalmatian");
        if !database.is_in_memory() {
            let lives =
                zoo.database().sql_query::<Option<i32>>(sql!("SELECT lives AS value FROM animals WHERE id = {id}"));
            assert_eq!(lives.single_async().await?, None);
        }
    }
    Ok(())
}

#[tokio::test]
async fn bulk_updates() -> Result<()> {
    for database in databases::<Zoo>().await? {
        seed(&database).await?;
        let zoo = database.context();
        let updated = zoo.cats.execute_update_async(|s| s.set_property_with(|c| c.lives, |c| c.lives + 1)).await?;
        assert_eq!(updated, 2);
        let updated = zoo.animals.where_(|a| a.is::<Cat>());
        let updated = updated.execute_update_async(|s| s.set_property(|a| a.cast::<Cat>().mood, Mood::Grumpy)).await?;
        assert_eq!(updated, 2);
        assert_eq!(zoo.cats.count_where_async(|c| c.mood.eq(Mood::Grumpy)).await?, 2);
        assert_eq!(zoo.cats.sum_async(|c| c.lives).await?, 12);
        assert_eq!(zoo.dogs.where_(|d| d.breed.eq("Poodle")).execute_delete_async().await?, 1);
        assert_eq!(zoo.dogs.execute_delete_async().await?, 1);
        assert_eq!(zoo.animals.count_async().await?, 3);
        assert_eq!(zoo.animals.of_type::<Lion>().execute_delete_async().await?, 1);
        assert_eq!(zoo.animals.count_async().await?, 2);
    }
    Ok(())
}

#[tokio::test]
async fn raw_sql() -> Result<()> {
    for database in databases::<Zoo>().await?.into_iter().filter(|d| !d.is_in_memory()) {
        seed(&database).await?;
        let zoo = database.context();
        let name = "S%";
        let animals =
            zoo.animals.from_sql(sql!("SELECT * FROM animals WHERE name LIKE {name}")).to_list_async().await?;
        assert!(animals.len() == 1 && animals[0].is::<Lion>());
        let cats = zoo.cats.from_sql(sql!("SELECT * FROM animals")).order_by(|c| c.id).to_list_async().await?;
        assert_eq!(names(cats, |c| &c.name), ["Tom", "Simba"]);

        zoo.database()
            .execute_sql_async(sql!("UPDATE animals SET discriminator = 'Fish' WHERE name = 'Generic'"))
            .await?;
        let zoo = database.context();
        let error = zoo.animals.to_list_async().await.unwrap_err();
        assert_eq!(
            error.message(),
            "Unable to materialize entity instance of type 'Animal'. No discriminators matched the discriminator value \
             'Fish'."
        );
        assert_eq!(zoo.cats.count_async().await?, 2);
    }
    Ok(())
}

#[tokio::test]
async fn tracking_errors() -> Result<()> {
    for database in databases::<Zoo>().await? {
        seed(&database).await?;
        let zoo = database.context();
        let rex = zoo.dogs.first_where_async(|d| d.name.eq("Rex")).await?;
        // The key belongs to the whole hierarchy.
        let mut other = cat("Other", 1);
        other.id = rex.read().id;
        let error = zoo.attach(other).unwrap_err();
        assert!(error.message().contains("cannot be tracked because another instance"), "{error}");

        let zoo = database.context();
        let mut wrong = cat("Wrong", 1);
        wrong.id = rex.read().id;
        zoo.attach(wrong)?;
        let error = zoo.dogs.to_list_async().await.unwrap_err();
        assert!(error.is(&ExceptionKind::InvalidOperationException));
        assert!(error.message().contains("'Dog'") && error.message().contains("'Cat'"), "{error}");
    }
    Ok(())
}

/// A discriminator that the entities have themselves, an abstract type, values
/// that the model doesn't know, and concurrency tokens of derived types.
mod payments {
    use super::*;

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default, PropertyValue)]
    #[has_conversion(String)]
    pub enum Kind {
        #[default]
        Unknown,
        Card,
        Transfer,
        GiftCard,
    }

    #[derive(Debug, Entity)]
    #[entity(abstract)]
    #[derived(Card, Transfer)]
    pub struct Payment {
        pub id: i32,
        pub kind: Kind,
        pub amount: i64,
    }

    #[derive(Debug, Entity)]
    #[derived(GiftCard)]
    pub struct Card {
        #[base]
        pub payment: Payment,
        pub number: String,
        #[concurrency_check]
        pub revision: i32,
    }

    #[derive(Debug, Entity)]
    pub struct GiftCard {
        #[base]
        pub card: Card,
        pub message: String,
    }

    #[derive(Debug, Entity)]
    pub struct Transfer {
        #[base]
        pub payment: Payment,
        pub iban: String,
        #[concurrency_check]
        pub version: Option<i32>,
    }

    #[derive(DbContext)]
    pub struct Shop {
        pub context: DbContext,
        pub payments: DbSet<Payment>,
        pub cards: DbSet<Card>,
        pub transfers: DbSet<Transfer>,
    }

    impl Shop {
        fn on_model_creating(model: &mut ModelBuilder) -> Result<()> {
            let mut payment = model.entity::<Payment>();
            let mut kind = payment.has_discriminator_property(|p| p.kind);
            kind.has_value::<Card>(Kind::Card).has_value::<Transfer>(Kind::Transfer);
            kind.has_value::<GiftCard>(Kind::GiftCard).is_complete(false);
            Ok(())
        }
    }

    pub fn payment(amount: i64) -> Payment {
        Payment { id: 0, kind: Kind::Unknown, amount }
    }

    pub fn card(amount: i64) -> Card {
        Card { payment: payment(amount), number: "4111".to_owned(), revision: 1 }
    }

    pub fn transfer(amount: i64) -> Transfer {
        Transfer { payment: payment(amount), iban: "NP01".to_owned(), version: None }
    }
}

#[tokio::test]
async fn a_discriminator_that_is_a_property() -> Result<()> {
    use payments::*;
    for database in databases::<Shop>().await? {
        let shop = database.context();
        let entry = shop.payments.add(card(5))?;
        // The context sets it.
        assert_eq!(entry.entity().read().kind, Kind::Card);
        shop.transfers.add(transfer(7))?;
        let gift = shop.add(GiftCard { card: card(9), message: "Hi".to_owned() })?.entity();
        shop.save_changes_async().await?;

        gift.write().card.payment.kind = Kind::Transfer;
        let error = shop.save_changes_async().await.unwrap_err();
        assert_eq!(
            error.message(),
            "The property 'GiftCard.kind' is defined as read-only after it has been saved, but its value has been \
             modified or marked as modified."
        );
        gift.write().kind = Kind::GiftCard;
        gift.write().revision = 2;
        assert_eq!(shop.save_changes_async().await?, 1);

        let error = shop.payments.add(payment(1)).unwrap_err();
        assert!(error.message().contains("type 'Payment' because the type is abstract"), "{error}");
        let mut wrong = card(1);
        wrong.kind = Kind::Transfer;
        let error = shop.cards.add(wrong).unwrap_err();
        assert!(error.message().contains("'Card.kind'") && error.message().contains("must be"), "{error}");
        let added = shop.cards.add(card(1))?.entity();
        added.write().kind = Kind::Unknown;
        assert!(shop.save_changes_async().await.is_err());
        shop.cards.remove(&added)?;

        let shop = database.context();
        let payments = shop.payments.order_by(|p| p.amount).to_list_async().await?;
        let kinds: Vec<_> = payments.iter().map(|p| (p.read().kind, p.is::<Card>(), p.is::<Transfer>())).collect();
        assert_eq!(kinds, [(Kind::Card, true, false), (Kind::Transfer, false, true), (Kind::GiftCard, true, false)]);
        assert_eq!(shop.payments.count_where_async(|p| p.kind.eq(Kind::GiftCard)).await?, 1);
        assert_eq!(shop.payments.count_where_async(|p| p.is::<Card>()).await?, 2);
        let found = shop.payments.where_(|p| !p.is::<GiftCard>()).sum_async(|p| p.amount).await?;
        assert_eq!(found, 12);
        let gift = database.context().cards.find_async(payments[2].read().id).await?.unwrap();
        assert!(gift.is::<GiftCard>());

        // The tokens are those of the type that the row has.
        payments[1].write().amount = 8;
        shop.save_changes_async().await?;
        let other = database.context();
        let card_ = other.cards.first_where_async(|c| c.amount.eq(5)).await?;
        card_.write().revision = 7;
        other.save_changes_async().await?;
        payments[0].write().amount = 6;
        let error = shop.save_changes_async().await.unwrap_err();
        assert!(error.is(&ExceptionKind::DbUpdateConcurrencyException), "{error}");

        // One that takes the place of a card.
        let id = card_.read().id;
        other.cards.remove(&card_)?;
        let mut replacement = transfer(100);
        replacement.id = id;
        other.payments.add(replacement)?;
        other.save_changes_async().await?;
        let shop = database.context();
        let transfer = shop.transfers.find_async(id).await?.unwrap();
        assert_eq!((transfer.read().amount, transfer.read().kind), (100, Kind::Transfer));

        if !database.is_in_memory() {
            // Rows that belong to none of the types are left out.
            let sql = sql!("INSERT INTO payments (kind, amount) VALUES ('Unknown', 1)");
            shop.database().execute_sql_async(sql).await?;
            assert_eq!(shop.payments.count_async().await?, 3);
            assert_eq!(shop.payments.from_sql(sql!("SELECT * FROM payments")).to_list_async().await?.len(), 3);
            let id =
                shop.database().sql_query::<i32>(sql!("SELECT MAX(id) AS value FROM payments")).single_async().await?;
            assert!(shop.payments.find_async(id).await?.is_none());
        }
    }
    Ok(())
}

/// Keyless types, and a number as the discriminator.
mod reports {
    use super::*;

    #[derive(Debug, Entity, Default)]
    #[keyless]
    #[derived(Sale, Refund)]
    pub struct Report {
        pub amount: i32,
    }

    #[derive(Debug, Entity, Default)]
    pub struct Sale {
        #[base]
        pub report: Report,
        pub customer: String,
    }

    #[derive(Debug, Entity, Default)]
    pub struct Refund {
        #[base]
        pub report: Report,
        pub reason: Option<String>,
        pub sale: i32,
    }

    #[derive(DbContext)]
    pub struct Reporting {
        pub context: DbContext,
        pub reports: DbSet<Report>,
    }

    impl Reporting {
        fn on_model_creating(model: &mut ModelBuilder) -> Result<()> {
            let mut report = model.entity::<Report>();
            let mut kind = report.has_discriminator::<i16>("kind");
            kind.has_value::<Report>(0).has_value::<Sale>(1).has_value::<Refund>(-1);
            kind.property().has_column_name("report_kind");
            Ok(())
        }
    }
}

#[tokio::test]
async fn keyless_types() -> Result<()> {
    use reports::*;
    for database in databases::<Reporting>().await?.into_iter().filter(|d| !d.is_in_memory()) {
        let db = database.context();
        let insert = sql!(
            "INSERT INTO reports (amount, customer, reason, sale, report_kind) VALUES
             (1, NULL, NULL, NULL, 0), (2, 'Ada', NULL, NULL, 1), (3, NULL, 'broken', 7, -1)"
        );
        db.database().execute_sql_async(insert).await?;
        let reports = db.reports.order_by(|r| r.amount).to_list_async().await?;
        assert!(!reports[0].is::<Sale>() && !reports[0].is::<Refund>());
        assert_eq!(reports[1].downcast::<Sale>().unwrap().read().customer, "Ada");
        assert_eq!(reports[2].downcast::<Refund>().unwrap().read().sale, 7);
        let refunds = db.set::<Refund>()?.as_no_tracking().to_array_async().await?;
        assert_eq!((refunds.len(), refunds[0].reason.as_deref()), (1, Some("broken")));
        let all = db.reports.as_no_tracking().order_by(|r| r.amount).select(|r| (r, r.as_type::<Sale>()));
        let all = all.to_array_async().await?;
        assert!(all[0].1.is_none() && all[1].1.as_ref().unwrap().customer == "Ada");
        let refunds = db.reports.of_type::<Refund>();
        assert_eq!(refunds.execute_update_async(|s| s.set_property(|r| r.sale, 8)).await?, 1);
        assert_eq!(db.reports.where_(|r| r.cast::<Refund>().sale.eq(8)).count_async().await?, 1);
    }
    Ok(())
}

/// Columns that two types can't share.
#[test]
fn shared_columns_that_differ() {
    #[derive(Entity, Default)]
    #[derived(A, B, C, D)]
    struct Root {
        id: i32,
    }
    #[derive(Entity, Default)]
    struct A {
        #[base]
        root: Root,
        #[column("value")]
        number: i32,
    }
    #[derive(Entity, Default)]
    struct B {
        #[base]
        root: Root,
        #[column("value")]
        text: String,
    }
    #[derive(Entity, Default)]
    struct C {
        #[base]
        root: Root,
        #[column("Length")]
        length: i32,
        #[column("LENGTH")]
        other: i32,
    }
    #[derive(Entity, Default)]
    #[derived(E)]
    struct D {
        #[base]
        root: Root,
        #[column("shared")]
        first: i32,
    }
    #[derive(Entity, Default)]
    struct E {
        #[base]
        d: D,
        #[column("shared")]
        second: i32,
    }
    // Each has its own context, because the model of a context is kept.
    macro_rules! error {
        ($configure:expr) => {{
            #[derive(DbContext)]
            struct Mismatch {
                context: DbContext,
                #[allow(dead_code)]
                roots: DbSet<Root>,
            }
            impl Mismatch {
                fn on_model_creating(model: &mut ModelBuilder) -> Result<()> {
                    let configure: fn(&mut ModelBuilder) = $configure;
                    configure(model);
                    Ok(())
                }
            }
            let options = DbContextOptionsBuilder::new().use_sqlite("Data Source=:memory:").options();
            let db = Mismatch::from_options(options);
            let result = db.and_then(|db| db.context.database().generate_create_script());
            result.map(drop).unwrap_err().message().to_owned()
        }};
    }
    assert_eq!(
        error!(|_| {}),
        "'A.number' and 'B.text' are both mapped to column 'value' in 'roots', but are configured to use different \
         data types ('INTEGER' and 'TEXT')."
    );
    assert_eq!(
        error!(|m| {
            m.entity::<B>().property(|b| b.text).has_column_name("text");
        }),
        "'C.length' and 'C.other' are both mapped to column 'LENGTH' in 'roots', but the properties are contained \
         within the same hierarchy. All properties on an entity type must be mapped to different columns."
    );
    // Each of the three with each other.
    let message = error!(|m| {
        m.entity::<B>().property(|b| b.text).has_column_name("text");
        m.entity::<C>().property(|c| c.length).has_column_name("shared");
        m.entity::<C>().property(|c| c.other).has_column_name("other");
    });
    assert!(message.starts_with("'D.first' and 'E.second' are both mapped to column 'shared'"), "{message}");
}

/// A column that the database computes, of a type that the row no longer has.
#[tokio::test]
async fn replaces_an_entity_with_a_computed_column() -> Result<()> {
    #[derive(Entity, Default)]
    #[derived(Invoice, Letter)]
    struct Document {
        id: i32,
    }
    #[derive(Entity, Default)]
    struct Invoice {
        #[base]
        document: Document,
        amount: i32,
        #[database_generated(computed)]
        doubled: Option<i32>,
    }
    #[derive(Entity, Default)]
    struct Letter {
        #[base]
        document: Document,
        text: String,
    }
    #[derive(DbContext)]
    struct Office {
        context: DbContext,
        documents: DbSet<Document>,
    }
    for database in databases::<Office>().await?.into_iter().filter(|d| !d.is_in_memory()) {
        let office = database.context();
        office.database().execute_sql_async(sql!("ALTER TABLE documents DROP COLUMN doubled")).await?;
        let add = match database.kind {
            common::Kind::PostgreSql => {
                sql!("ALTER TABLE documents ADD COLUMN doubled integer GENERATED ALWAYS AS (amount * 2) STORED")
            }
            _ => sql!("ALTER TABLE documents ADD COLUMN doubled INTEGER GENERATED ALWAYS AS (amount * 2) VIRTUAL"),
        };
        office.database().execute_sql_async(add).await?;
        let invoice = office.add(Invoice { amount: 4, ..Default::default() })?.entity();
        office.save_changes_async().await?;
        assert_eq!(invoice.read().doubled, Some(8));
        let id = invoice.read().id;
        office.documents.remove(&invoice)?;
        office.documents.add(Letter { document: Document { id }, text: "Hi".to_owned() })?;
        office.save_changes_async().await?;
        let document = database.context().documents.find_async(id).await?.unwrap();
        assert_eq!(document.downcast::<Letter>().unwrap().read().text, "Hi");
        let rows = office.database().sql_query::<Option<i32>>(sql!("SELECT doubled AS value FROM documents"));
        assert_eq!(rows.to_array_async().await?, [None]);
    }
    Ok(())
}

struct Random(u64);

impl Random {
    fn next(&mut self, end: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % end as u64) as usize
    }
}

/// What an animal has, whatever its type.
fn describe(animal: &Tracked<Animal>) -> String {
    let base = animal.read();
    let mut text = format!("{} {} owner {:?}", base.id, base.name, base.owner_id);
    drop(base);
    if let Some(cat) = animal.downcast::<Cat>() {
        let cat = cat.read();
        let mut toys: Vec<_> = cat.toys.iter().map(|t| t.read().id).collect();
        toys.sort();
        text += &format!(" cat {} {:?} {:?} {toys:?}", cat.lives, cat.mood, cat.level);
    }
    if let Some(lion) = animal.downcast::<Lion>() {
        text += &format!(" lion {:?}", lion.read().pride);
    }
    if let Some(dog) = animal.downcast::<Dog>() {
        let dog = dog.read();
        let friend = dog.best_friend.get().map(|f| f.read().id);
        assert_eq!(friend, dog.best_friend_id);
        text += &format!(" dog {} {:?} {friend:?}", dog.breed, dog.level);
    }
    text
}

/// Changes animals of all types, also into others with the same key, and
/// compares them with what a new context reads.
#[tokio::test]
async fn random_changes() -> Result<()> {
    let seeds = std::env::var("SEEDS").map_or(10, |s| s.parse().unwrap());
    for seed in 1..=seeds {
        for database in databases::<Zoo>().await? {
            let mut random = Random(0x9E37_79B9_7F4A_7C15_u64.wrapping_mul(seed));
            let mut zoo = database.context();
            for number in 0..60 {
                let animals = zoo.animals.local()?;
                let animals: Vec<_> = animals.iter().cloned().collect();
                let name = number.to_string();
                let pick = (!animals.is_empty()).then(|| animals[random.next(animals.len())].clone());
                let cats: Vec<_> = animals.iter().filter_map(|a| a.downcast::<Cat>()).collect();
                let op = random.next(11);
                if let 5 | 6 = op {
                    // What was just put into a navigation of the animal isn't
                    // known yet, and would be added after it was removed.
                    zoo.change_tracker().detect_changes()?;
                }
                match (op, pick) {
                    (0, _) => drop(zoo.animals.add(animal(&name))?),
                    (1, _) => drop(zoo.animals.add(cat(&name, 9))?),
                    (2, _) => drop(zoo.cats.add(lion(&name, &name))?),
                    (3, _) => drop(zoo.animals.add(dog(&name, &name))?),
                    (4, Some(animal)) => {
                        animal.write().name = name.clone();
                        if let Some(dog) = animal.downcast::<Dog>() {
                            dog.write().breed = name;
                        } else if let Some(lion) = animal.downcast::<Lion>() {
                            lion.write().pride = Some(name);
                        }
                    }
                    (5, Some(animal)) => {
                        // As in .NET, removing a cat that was never saved detaches
                        // the toys that moved there, so they aren't compared.
                        let is_added = zoo.entry(&animal)?.state() == EntityState::Added;
                        let stored = |cat: Tracked<Cat>| cat.read().toys.iter().any(|t| t.read().id != 0);
                        if !is_added || !animal.downcast::<Cat>().is_some_and(stored) {
                            zoo.animals.remove(&animal)?;
                        }
                    }
                    (6, Some(old)) if zoo.entry(&old)?.state() != EntityState::Added => {
                        let id = old.read().id;
                        zoo.animals.remove(&old)?;
                        let (mut cat, mut lion, mut dog) = (cat(&name, 3), lion(&name, "new"), dog(&name, "new"));
                        (cat.id, lion.id, dog.id) = (id, id, id);
                        match random.next(3) {
                            0 => drop(zoo.animals.add(cat)?),
                            1 => drop(zoo.animals.add(lion)?),
                            _ => drop(zoo.animals.add(dog)?),
                        }
                    }
                    (7, Some(animal)) if !cats.is_empty() => {
                        if let Some(dog) = animal.downcast::<Dog>() {
                            dog.write().best_friend.set(&cats[random.next(cats.len())]);
                        }
                    }
                    (8, _) if !cats.is_empty() => {
                        let toy = Toy { name, ..Default::default() };
                        cats[random.next(cats.len())].write().toys.add(toy);
                    }
                    (9, _) if cats.len() > 1 => {
                        let toy = cats[0].read().toys.iter().next();
                        if let Some(toy) = toy {
                            cats[1].write().toys.add(&toy);
                        }
                    }
                    (10, _) => {
                        zoo.save_changes_async().await?;
                        let mut expected: Vec<_> = zoo.animals.local()?.iter().map(describe).collect();
                        zoo = database.context();
                        zoo.toys.load_async().await?;
                        let mut actual: Vec<_> = zoo.animals.to_list_async().await?.iter().map(describe).collect();
                        expected.sort();
                        actual.sort();
                        assert_eq!(actual, expected, "seed {seed}");
                        let nulls =
                            zoo.animals.count_where_async(|a| !a.is::<Dog>() & a.cast::<Dog>().breed.ne("")).await?;
                        let dogs = zoo.dogs.count_async().await?;
                        assert_eq!(dogs, actual.iter().filter(|a| a.contains(" dog ")).count());
                        assert_eq!(nulls, actual.len() - dogs, "columns of another type are null");
                    }
                    _ => {}
                }
            }
        }
    }
    Ok(())
}
