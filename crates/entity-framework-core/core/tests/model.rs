//! The model: attributes, conventions and `on_model_creating`.

use rustnet_entity_framework_core::metadata::ValueGenerated;
use rustnet_entity_framework_core::*;
use rustnet_system::{DateTime, Decimal, Guid, Result};

#[derive(Entity)]
#[table("weblogs", schema = "web")]
struct Blog {
    #[key]
    number: i64,
    #[column("blog_url", type_name = "varchar(200)")]
    #[max_length(200)]
    url: String,
    #[column(type_name = "text")]
    about: Option<String>,
    #[required]
    owner: Option<String>,
    #[concurrency_check]
    revision: i32,
    #[timestamp]
    version: Vec<u8>,
    #[database_generated(computed)]
    updated: DateTime,
    #[not_mapped]
    cached: Vec<String>,
}

#[derive(Entity)]
struct BlogPost {
    blog_post_id: Guid,
    r#type: u8,
}

fn build(configure: impl FnOnce(&mut ModelBuilder)) -> Result<metadata::Model> {
    let mut builder = ModelBuilder::new();
    configure(&mut builder);
    builder.finalize_model()
}

fn build_with<T: Entity>() -> Result<metadata::Model> {
    build(|m| {
        m.entity::<T>();
    })
}

#[test]
fn attributes() -> Result<()> {
    let model = build_with::<Blog>()?;
    let blog = model.find_entity_type::<Blog>().unwrap();
    assert_eq!((blog.name(), blog.table_name(), blog.schema()), ("Blog", "weblogs", Some("web")));
    assert!(blog.full_name().ends_with("model::Blog"));
    let property = |name| blog.find_property(name).unwrap();
    assert!(property("number").is_primary_key());
    assert_eq!(property("number").value_generated(), ValueGenerated::OnAdd);
    let url = property("url");
    assert_eq!((url.column_name(), url.column_type(), url.max_length()), ("blog_url", Some("varchar(200)"), Some(200)));
    assert!(!url.is_nullable());
    assert!(property("about").is_nullable());
    assert_eq!((property("about").column_name(), property("about").column_type()), ("about", Some("text")));
    assert!(!property("owner").is_nullable());
    assert!(property("revision").is_concurrency_token());
    assert!(property("version").is_concurrency_token());
    assert_eq!(property("version").value_generated(), ValueGenerated::OnAddOrUpdate);
    assert_eq!(property("updated").value_generated(), ValueGenerated::OnAddOrUpdate);
    assert!(blog.find_property("cached").is_none());
    assert_eq!(blog.properties().iter().map(|p| p.index()).collect::<Vec<_>>(), [0, 1, 2, 3, 4, 5, 6]);
    Ok(())
}

#[test]
fn conventions() -> Result<()> {
    let model = build_with::<BlogPost>()?;
    let post = model.find_entity_type::<BlogPost>().unwrap();
    // The key is the property named after the type; the table too without a DbSet.
    assert_eq!(post.key_properties().map(|p| p.name()).collect::<Vec<_>>(), ["blog_post_id"]);
    assert_eq!(post.key_properties().next().unwrap().value_generated(), ValueGenerated::OnAdd);
    assert_eq!(post.table_name(), "BlogPost");
    assert!(post.find_property("type").is_some());
    assert!(model.find_entity_type::<Blog>().is_none());
    Ok(())
}

#[test]
fn the_fluent_api_wins_over_attributes() -> Result<()> {
    let model = build(|m| {
        m.entity_with::<Blog>(|b| {
            b.to_table("blogs").has_key(|b| (b.revision, b.number));
            b.property(|b| b.url).has_column_name("url").has_max_length(50).has_column_type("text");
            b.property(|b| b.owner).is_required(false);
            b.property(|b| b.about).is_required(true);
            b.property(|b| b.version).value_generated_never().is_concurrency_token(false);
        });
        m.entity::<BlogPost>()
            .to_table_with_schema("posts", "web")
            .property(|p| p.blog_post_id)
            .value_generated_never();
    })?;
    let blog = model.find_entity_type::<Blog>().unwrap();
    assert_eq!((blog.table_name(), blog.schema()), ("blogs", Some("web")));
    assert_eq!(blog.key_properties().map(|p| p.name()).collect::<Vec<_>>(), ["revision", "number"]);
    // Values of composite keys aren't generated.
    assert!(blog.key_properties().all(|p| p.value_generated() == ValueGenerated::Never));
    let url = blog.find_property("url").unwrap();
    assert_eq!((url.column_name(), url.max_length(), url.column_type()), ("url", Some(50), Some("text")));
    assert!(blog.find_property("owner").unwrap().is_nullable());
    assert!(!blog.find_property("about").unwrap().is_nullable());
    let version = blog.find_property("version").unwrap();
    assert!(!version.is_concurrency_token() && version.value_generated() == ValueGenerated::Never);
    let post = model.find_entity_type::<BlogPost>().unwrap();
    assert_eq!((post.table_name(), post.schema()), ("posts", Some("web")));
    assert_eq!(post.key_properties().next().unwrap().value_generated(), ValueGenerated::Never);
    assert_eq!(model.entity_types().len(), 2);
    Ok(())
}

#[test]
fn mistakes() {
    #[derive(Entity)]
    struct Keyless {
        name: String,
    }
    let error = build_with::<Keyless>().unwrap_err();
    assert!(error.message().starts_with("The entity type 'Keyless' requires a primary key to be defined."), "{error}");

    let error = build(|m| {
        m.entity::<Blog>().has_key(|b| (b.number, b.number));
    })
    .unwrap_err();
    assert!(error.message().contains("because they contain a duplicate: 'number'"), "{error}");

    let error = build(|m| {
        m.entity::<Blog>().property(|b| b.url).is_required(false);
    })
    .unwrap_err();
    assert!(error.message().starts_with("The property 'Blog.url' cannot be marked as nullable"), "{error}");

    let error = build(|m| {
        m.entity::<Blog>().has_key(|b| b.owner).property(|b| b.owner).is_required(false);
    })
    .unwrap_err();
    assert!(error.message().contains("part of a key"), "{error}");
}

#[test]
fn id_wins_over_the_type_name() -> Result<()> {
    #[derive(Entity)]
    struct User {
        user_id: i32,
        id: i32,
    }
    let model = build_with::<User>()?;
    assert_eq!(model.entity_types()[0].key_properties().next().unwrap().name(), "id");
    Ok(())
}

#[test]
fn byte_keys_are_not_generated() -> Result<()> {
    #[derive(Entity)]
    struct Kind {
        id: u8,
    }
    let model = build_with::<Kind>()?;
    assert_eq!(model.entity_types()[0].properties()[0].value_generated(), ValueGenerated::Never);
    Ok(())
}

#[test]
fn entities_convert_to_and_from_values() -> Result<()> {
    let blog = Blog::from_values(&[
        DbValue::Int32(7), // converts to i64
        DbValue::String("u".into()),
        DbValue::Null,
        DbValue::String("me".into()),
        DbValue::Int32(1),
        DbValue::Binary(vec![1]),
        DbValue::DateTime(DateTime::default()),
    ])?;
    assert_eq!((blog.number, blog.about.as_deref(), blog.cached.len()), (7, None, 0));
    let mut values: Vec<_> = (0..7).map(|i| blog.get_value(i)).collect();
    values[1] = DbValue::Null;
    let error = Blog::from_values(&values).err().unwrap();
    assert!(error.message().contains("'Blog.url'"), "{error}");
    assert!(error.inner_exception().unwrap().message().starts_with("Data is Null."));
    let mut changed = PropertySet::new();
    blog.detect_changes(&values, &mut changed);
    assert_eq!(changed.iter().collect::<Vec<_>>(), [1]);
    Ok(())
}

#[test]
fn entities_can_be_generic() -> Result<()> {
    #[derive(Entity)]
    struct Setting<T: PropertyValue> {
        id: i32,
        value: T,
    }
    let model = build(|m| {
        m.entity::<Setting<String>>().to_table("texts").property(|s| s.value).has_max_length(9);
        m.entity::<Setting<bool>>().to_table("flags");
    })?;
    assert_eq!(model.entity_types()[0].properties()[1].db_type(), DbType::String);
    assert_eq!(model.entity_types()[1].properties()[1].db_type(), DbType::Boolean);
    let setting = Setting::<bool>::from_values(&[DbValue::Int32(1), DbValue::Boolean(true)])?;
    assert!(setting.value && setting.id == 1);
    Ok(())
}

#[test]
fn precision() -> Result<()> {
    #[derive(Entity)]
    struct Product {
        id: i32,
        #[precision(18, 2)]
        price: Decimal,
        #[precision(9)]
        weight: Option<Decimal>,
        #[precision(3)]
        created: DateTime,
        other: Decimal,
    }
    let read = |model: &metadata::Model| -> Vec<_> {
        let product = model.find_entity_type::<Product>().unwrap();
        product.properties().iter().skip(1).map(|p| (p.precision(), p.scale())).collect()
    };
    let model = build_with::<Product>()?;
    assert_eq!(read(&model), [(Some(18), Some(2)), (Some(9), None), (Some(3), None), (None, None)]);
    // One without a scale replaces both.
    let model = build(|m| {
        m.entity_with::<Product>(|p| {
            p.property(|p| p.price).has_precision(5);
            p.property(|p| p.other).has_precision_and_scale(10, 4);
        });
    })?;
    assert_eq!(read(&model), [(Some(5), None), (Some(9), None), (Some(3), None), (Some(10), Some(4))]);
    Ok(())
}

#[derive(Entity)]
#[allow(clippy::duplicated_attributes)]
#[index(url, is_unique = true, name = "by_url")]
#[index(rating, type, is_descending(false, true))]
#[index(rating, all_descending = true, name = "best")]
struct Site {
    id: i32,
    url: String,
    rating: i32,
    r#type: u8,
    is_public: bool,
    note: Option<String>,
}

#[test]
fn indexes() -> Result<()> {
    let model = build(|m| {
        m.entity_with::<Site>(|site| {
            // The same index as that of the attribute.
            site.has_index(|s| (s.rating, s.r#type)).has_filter("rating > 0").has_database_name("rated");
            site.has_index(|s| s.note).is_descending([false]);
        });
    })?;
    let indexes = model.find_entity_type::<Site>().unwrap().indexes();
    let found: Vec<_> = indexes
        .iter()
        .map(|i| (i.properties(), i.is_unique(), i.database_name(), i.filter(), i.is_descending()))
        .collect();
    assert_eq!(
        found,
        [
            (&[1][..], true, Some("by_url"), None, &[][..]),
            (&[2, 3], false, Some("rated"), Some("rating > 0"), &[false, true]),
            (&[2], false, Some("best"), None, &[true]),
            (&[5], false, None, None, &[]),
        ]
    );

    let error = build(|m| {
        m.entity::<Site>().has_index(|s| (s.url, s.url));
    });
    assert!(error.unwrap_err().message().contains("because they contain a duplicate: 'url'"));
    let error = build(|m| {
        m.entity::<Site>().has_index(|s| s.url).is_descending([true, false]);
    });
    assert!(error.unwrap_err().message().contains("2 values were provided, but the index has 1 properties"));
    Ok(())
}

#[test]
fn default_values() -> Result<()> {
    let model = build(|m| {
        m.entity_with::<Site>(|site| {
            site.property(|s| s.rating).has_default_value(3).has_sentinel(-1);
            site.property(|s| s.is_public).has_default_value(true);
            site.property(|s| s.note).has_default_value("none");
            site.property(|s| s.url).has_default_value_sql("'a' || 'b'");
            site.property(|s| s.r#type).has_default_value(1).value_generated_never();
        });
    })?;
    let site = model.find_entity_type::<Site>().unwrap();
    let property = |name| site.find_property(name).unwrap();
    assert_eq!(property("rating").default_value(), Some(&DbValue::Int32(3)));
    assert_eq!(property("rating").value_generated(), ValueGenerated::OnAdd);
    assert!(property("rating").is_unset(&DbValue::Int32(-1)) && !property("rating").is_unset(&DbValue::Int32(0)));
    // `false` has been set, so that it is saved.
    assert!(
        property("is_public").is_unset(&true.to_db_value()) && !property("is_public").is_unset(&false.to_db_value())
    );
    assert_eq!(property("note").default_value(), Some(&DbValue::String("none".into())));
    assert!(property("note").is_unset(&DbValue::Null) && !property("note").is_unset(&DbValue::String(String::new())));
    assert_eq!(property("url").default_value_sql(), Some("'a' || 'b'"));
    assert!(property("url").has_default_value() && !property("id").has_default_value());
    assert_eq!(property("type").value_generated(), ValueGenerated::Never);
    Ok(())
}

#[derive(Entity, Default)]
#[derived(Cat, Dog)]
struct Animal {
    id: i32,
    name: String,
}

#[derive(Entity, Default)]
#[derived(Lion)]
struct Cat {
    #[base]
    animal: Animal,
    lives: i32,
    weight: i32,
}

#[derive(Entity, Default)]
struct Lion {
    #[base]
    cat: Cat,
    pride: String,
}

#[derive(Entity, Default)]
#[index(breed, name)]
struct Dog {
    #[base]
    animal: Animal,
    breed: String,
    weight: i32,
}

#[test]
fn hierarchies() -> Result<()> {
    // Any type of the hierarchy brings the others, but only once.
    let model = build(|m| {
        m.entity::<Lion>().property(|l| l.pride).has_max_length(20);
        m.entity::<Blog>();
        m.entity::<Animal>().to_table("animals");
        m.entity::<Dog>();
    })?;
    let names: Vec<_> = model.entity_types().iter().map(|t| t.name()).collect();
    assert_eq!(names, ["Animal", "Blog", "Cat", "Lion", "Dog"]);
    let find = |name: &str| model.entity_types().iter().find(|t| t.name() == name).unwrap();
    let (animal, cat, lion, dog) = (find("Animal"), find("Cat"), find("Lion"), find("Dog"));
    let name_of = |index: usize| model.entity_types()[index].name();
    assert_eq!((animal.base_type(), lion.base_type().map(name_of)), (None, Some("Cat")));
    assert_eq!(animal.derived_types().map(name_of).collect::<Vec<_>>(), ["Cat", "Lion", "Dog"]);
    assert_eq!(cat.derived_types().map(name_of).collect::<Vec<_>>(), ["Lion"]);
    for entity_type in [animal, cat, lion, dog] {
        assert_eq!((name_of(entity_type.root_type()), entity_type.table_name()), ("Animal", "animals"));
        assert_eq!(entity_type.key_properties().map(|p| p.name()).collect::<Vec<_>>(), ["id"]);
        assert_eq!(entity_type.discriminator_value(), Some(&DbValue::String(entity_type.name().into())));
    }
    assert!(find("Blog").discriminator_property().is_none() && find("Blog").base_type().is_none());

    let columns = |entity_type: &metadata::EntityType| -> Vec<_> {
        let own = entity_type.properties().iter().filter(|p| entity_type.has_property(p));
        own.map(|p| (p.column_name().to_owned(), p.is_nullable())).collect()
    };
    let expect = |columns: &[&str]| -> Vec<_> { columns.iter().map(|c| ((*c).to_owned(), false)).collect() };
    assert_eq!(columns(animal), expect(&["id", "name", "discriminator"]));
    assert_eq!(columns(lion), expect(&["id", "name", "lives", "weight", "pride", "discriminator"]));
    assert_eq!(columns(dog), expect(&["id", "name", "breed", "Dog_weight", "discriminator"]));
    // Every type has the whole row, where the other types have null.
    let weight = dog.properties().iter().find(|p| p.column_name() == "weight").unwrap();
    assert!(!dog.has_property(weight) && weight.is_nullable());
    assert_eq!(lion.find_property("pride").unwrap().max_length(), Some(20));
    // "Animal" has six characters; there is room for a few more.
    let discriminator = animal.discriminator_property().unwrap();
    assert_eq!((discriminator.db_type(), discriminator.max_length()), (DbType::String, Some(8)));
    let index = &dog.indexes()[0];
    let indexed: Vec<_> = index.properties().iter().map(|p| dog.properties()[*p].name()).collect();
    assert_eq!(indexed, ["breed", "name"]);
    Ok(())
}

#[test]
fn discriminators() -> Result<()> {
    let model = build(|m| {
        let mut animal = m.entity::<Animal>();
        let mut kind = animal.has_discriminator::<i64>("kind");
        kind.has_value::<Animal>(0).has_value::<Cat>(1).has_value::<Lion>(2).has_value::<Dog>(9).has_value::<Dog>(3);
        // The same again keeps the values.
        animal.has_discriminator::<i64>("kind").property().has_column_name("animal_kind");
    })?;
    let dog = model.find_entity_type::<Dog>().unwrap();
    assert_eq!(dog.discriminator_value(), Some(&DbValue::Int64(3)));
    let property = dog.discriminator_property().unwrap();
    assert_eq!((property.name(), property.column_name(), property.max_length()), ("kind", "animal_kind", None));

    // A field with the name is the discriminator.
    #[derive(Entity)]
    #[entity(abstract)]
    #[derived(Circle, Square)]
    struct Shape {
        id: i32,
        #[max_length(40)]
        discriminator: String,
    }
    #[derive(Entity)]
    struct Circle {
        #[base]
        shape: Shape,
    }
    #[derive(Entity)]
    struct Square {
        #[base]
        shape: Shape,
    }
    let model = build_with::<Square>()?;
    let shape = model.find_entity_type::<Shape>().unwrap();
    assert!(shape.is_abstract() && shape.discriminator_value().is_none());
    let property = shape.discriminator_property().unwrap();
    assert_eq!((property.index(), property.max_length()), (1, Some(40)));
    Ok(())
}

#[test]
fn mistakes_in_hierarchies() {
    let error = |configure: fn(&mut ModelBuilder)| build(configure).unwrap_err().message().to_owned();
    let message = error(|m| {
        m.entity::<Animal>().has_discriminator::<i32>("kind").has_value::<Cat>(1).has_value::<Dog>(2);
    });
    assert_eq!(
        message,
        "The entity type 'Animal' is part of a hierarchy, but does not have a discriminator value configured."
    );
    let message = error(|m| {
        m.entity::<Animal>().has_discriminator::<String>("kind").has_value::<Lion>("Cat");
    });
    assert!(
        message.starts_with("The discriminator value for 'Lion' is 'Cat' which is the same for 'Cat'."),
        "{message}"
    );
    let message = error(|m| {
        m.entity::<Animal>().has_discriminator::<String>("kind").has_value::<Blog>("Blog");
    });
    assert!(message.contains("type 'Blog' because it is not derived from the entity type 'Animal'"), "{message}");
    let message = error(|m| {
        m.entity::<Cat>().has_discriminator_property(|c| c.lives);
    });
    assert!(message.contains("'Cat.lives' cannot be set as the discriminator"), "{message}");
    let message = error(|m| {
        m.entity::<Blog>().has_discriminator::<String>("kind").has_value::<Blog>("Blog").is_complete(true);
    });
    assert!(message.starts_with("The entity type 'Blog' has no discriminator"), "{message}");

    // Only the root has these.
    let message = error(|m| {
        m.entity::<Cat>().has_key(|c| c.lives);
    });
    assert!(message.starts_with("A key cannot be configured on 'Cat' because it is a derived type."), "{message}");
    let message = error(|m| {
        m.entity::<Cat>().has_no_key();
    });
    assert!(message.starts_with("A key cannot be configured on 'Cat'"), "{message}");
    let message = error(|m| {
        m.entity::<Lion>().to_table("lions");
    });
    assert!(message.contains("'Lion' cannot have a table of its own"), "{message}");

    // Dogs would be in the relationship too.
    #[derive(Entity)]
    struct Owner {
        id: i32,
        cats: Collection<Tom>,
    }
    #[derive(Entity)]
    #[derived(Tom, Rex)]
    struct Pet {
        id: i32,
        owner_id: i32,
        owner: Reference<Owner>,
    }
    #[derive(Entity)]
    struct Tom {
        #[base]
        pet: Pet,
    }
    #[derive(Entity)]
    struct Rex {
        #[base]
        pet: Pet,
    }
    let message = error(|m| {
        m.entity::<Owner>().has_many(|o| o.cats).with_one(|c| c.owner);
    });
    assert!(message.contains("'Owner.cats' refers to 'Tom' and not to 'Pet', which declares 'Pet.owner'"), "{message}");

    #[derive(Entity)]
    #[derived(Truck)]
    struct Car {
        id: i32,
        name: String,
        discriminator: i32,
    }
    #[derive(Entity)]
    struct Truck {
        #[base]
        car: Car,
        name: String,
    }
    let message = build_with::<Car>().unwrap_err();
    assert!(message.message().contains("'Truck' cannot have 'Car' as the base type"), "{message}");

    #[derive(Entity)]
    #[derived(Express)]
    struct Train {
        id: i32,
        discriminator: i32,
    }
    #[derive(Entity)]
    struct Express {
        #[base]
        train: Train,
    }
    let message = build_with::<Train>().unwrap_err();
    assert!(message.message().contains("'Train.discriminator' has the name of the discriminator column"), "{message}");
}

#[derive(ComplexType, Debug, Default, Clone, PartialEq)]
struct Country {
    code: Option<String>,
    #[max_length(60)]
    name: String,
}

#[derive(ComplexType, Debug, Default, Clone, PartialEq)]
struct Address {
    #[complex_property]
    country: Country,
    #[required]
    street: Option<String>,
    city: String,
}

#[derive(Entity, Debug, Default)]
struct Customer {
    #[complex_property]
    home: Address,
    id: i32,
    #[complex_property]
    work: Option<Address>,
    home_city: i32,
}

#[test]
fn complex_types() -> Result<()> {
    let model = build(|m| {
        m.entity_with::<Customer>(|customer| {
            customer.complex_property_with(
                |c| c.home,
                |home| {
                    home.property(|a| a.street).has_column_name("road");
                    home.complex_property(|a| a.country).property(|c| c.code).has_max_length(2);
                },
            );
            customer
                .complex_property(|c| c.work)
                .complex_property(|w| w.country)
                .property(|c| c.name)
                .has_max_length(7);
            customer.has_index(|c| (c.home_city, c.home.city));
        });
    })?;
    let customer = model.find_entity_type::<Customer>().unwrap();
    let columns: Vec<_> = customer
        .properties()
        .iter()
        .map(|p| format!("{} {} {:?} {}", p.name(), p.column_name(), p.max_length(), p.is_nullable()))
        .collect();
    assert_eq!(
        columns,
        [
            "id id None false",
            "home_city home_city None false",
            "home.street road None false",
            "home.city home_city1 None false",
            "home.country.code home_country_code Some(2) true",
            "home.country.name home_country_name Some(60) false",
            "work.street work_street None true",
            "work.city work_city None true",
            "work.country.code work_country_code None true",
            "work.country.name work_country_name Some(7) true",
        ]
    );
    assert_eq!(customer.indexes()[0].properties(), [1, 3]);

    // An entity to values, and back.
    let customer =
        Customer { id: 1, work: Some(Address { city: "Oslo".into(), ..Default::default() }), ..Default::default() };
    let values: Vec<_> = (0..10).map(|i| customer.get_value(i)).collect();
    assert_eq!((&values[6], &values[7]), (&DbValue::Null, &"Oslo".to_owned().to_db_value()));
    let same = Customer::from_values(&values)?;
    assert_eq!((same.home, same.work), (customer.home, customer.work));
    Ok(())
}

#[test]
fn mistakes_in_complex_types() {
    let error = |configure: fn(&mut ModelBuilder)| build(configure).unwrap_err().message().to_owned();
    assert_eq!(
        error(|m| {
            m.entity::<Customer>().has_key(|c| c.home.city);
        }),
        "The property 'Customer.home.city' cannot be part of a key, because it belongs to a complex property. Add a \
         property to the entity type itself."
    );
    let message = error(|m| {
        m.entity::<Customer>().has_discriminator_property(|c| c.home.city);
    });
    assert!(message.contains("it is part of a complex property"), "{message}");
    #[derive(Entity)]
    struct Parent {
        id: i32,
        children: Collection<Child>,
    }
    #[derive(ComplexType)]
    struct Link {
        parent_id: i32,
    }
    #[derive(Entity)]
    struct Child {
        id: i32,
        #[complex_property]
        link: Link,
        parent: Reference<Parent>,
    }
    let message = error(|m| {
        m.entity::<Child>().has_one(|c| c.parent).with_many(|p| p.children).has_foreign_key(|c| c.link.parent_id);
    });
    assert!(message.contains("'Child.link.parent_id' cannot be part of a foreign key"), "{message}");

    // What the database can't generate if there is no value.
    #[derive(ComplexType)]
    struct Audit {
        #[database_generated(identity)]
        number: i32,
    }
    #[derive(Entity)]
    struct Page {
        id: i32,
        #[complex_property]
        audit: Option<Audit>,
    }
    let message = build_with::<Page>().unwrap_err();
    assert!(message.message().contains("'Page.audit.number' cannot be generated"), "{message}");
    let message = error(|m| {
        m.entity::<Page>().property(|p| p.audit.number).value_generated_on_add_or_update();
    });
    assert!(message.contains("can be null, and every row would have one"), "{message}");

    // A derived type with the name of a complex property of its base.
    #[derive(Entity)]
    #[derived(Shop)]
    struct Place {
        id: i32,
        #[complex_property]
        address: Address,
    }
    #[derive(Entity)]
    struct Shop {
        #[base]
        place: Place,
        address: i32,
    }
    let message = build_with::<Place>().unwrap_err();
    assert!(message.message().contains("'Shop' cannot have 'Place' as the base type"), "{message}");
}

#[derive(Entity, Debug, Default)]
#[owned]
struct Tag {
    #[max_length(30)]
    text: String,
}

#[derive(Entity, Debug, Default)]
#[owned]
struct Chapter {
    title: String,
    tags: Collection<Tag>,
    book: Reference<Book>,
}

#[derive(Entity, Debug, Default)]
#[table("books", schema = "library")]
struct Book {
    #[key]
    country: Guid,
    #[key]
    number: i64,
    chapters: Collection<Chapter>,
    #[inverse_property(book)]
    appendix: Reference<Chapter>,
}

fn describe_keys(model: &metadata::Model) -> Vec<String> {
    let describe = |e: &std::sync::Arc<metadata::EntityType>| {
        let names = |properties: Vec<usize>| {
            properties.iter().map(|p| e.properties()[*p].name().to_owned()).collect::<Vec<_>>().join(",")
        };
        let owner = e.ownership().map_or(String::new(), |o| format!(" -> {}", names(o.properties().to_vec())));
        let key = names(e.key_properties().map(|p| p.index()).collect());
        format!("{} {}.{} ({key}){owner}", e.name(), e.schema().unwrap_or("-"), e.table_name())
    };
    model.entity_types().iter().map(describe).collect()
}

#[test]
fn owned_types() -> Result<()> {
    let model = build(|m| {
        m.entity_with::<Book>(|book| {
            book.owns_one_with(
                |b| b.appendix,
                |appendix| {
                    appendix.to_table_with_schema("appendices", "other");
                    appendix.property(|c| c.title).has_column_name("heading");
                    appendix.owns_many(|c| c.tags).to_table("appendix_tags").has_key(|t| t.text);
                },
            );
        });
    })?;
    assert_eq!(
        describe_keys(&model),
        [
            "Book library.books (country,number)",
            "Chapter library.books_chapters (book_country,book_number,id) -> book_country,book_number",
            "Tag library.books_chapters_tags (chapter_book_country,chapter_book_number,chapter_id,id) -> \
             chapter_book_country,chapter_book_number,chapter_id",
            "Chapter other.appendices (book_country,book_number) -> book_country,book_number",
            "Tag other.appendix_tags (text) -> chapter_book_country,chapter_book_number",
        ]
    );
    let types = model.entity_types();
    assert!(types[1].is_owned() && !types[0].is_owned());
    assert_eq!((types[1].properties()[0].column_name(), types[3].properties()[0].column_name()), ("title", "heading"));
    assert_eq!(types[1].properties()[1].db_type(), DbType::Guid);
    // The database only counts.
    let generated = |t: usize| types[t].properties().iter().filter(|p| p.value_generated() == ValueGenerated::OnAdd);
    assert_eq!(generated(2).map(|p| p.name().to_owned()).collect::<Vec<_>>(), ["id"]);
    assert_eq!((generated(3).count(), generated(4).count()), (0, 0));
    assert!(model.find_entity_type::<Chapter>().is_none());
    let foreign_key = types[1].ownership().unwrap();
    assert!(foreign_key.is_ownership() && foreign_key.is_required() && !foreign_key.is_unique());
    assert_eq!(foreign_key.delete_behavior(), metadata::DeleteBehavior::Cascade);
    assert!(types[0].navigations()[0].is_owned());
    assert_eq!(types[0].navigations()[0].inverse(), Some(1));
    Ok(())
}

/// Fields of the owned type take the place of the hidden properties.
#[test]
fn declared_keys_of_owned_types() -> Result<()> {
    #[derive(Entity)]
    struct Shop {
        shop_id: i32,
        rooms: Collection<Room>,
        office: Reference<Office>,
        doors: Collection<Door>,
    }
    #[derive(Entity)]
    #[owned]
    struct Room {
        id: Guid,
        shop_id: i32,
    }
    #[derive(Entity)]
    #[owned]
    #[table("offices")]
    struct Office {
        id: i32,
    }
    #[derive(Entity)]
    #[owned]
    struct Door {
        id1: String,
        place: i32,
    }
    let model = build(|m| {
        m.entity::<Shop>().owns_many(|s| s.doors).with_owner().has_foreign_key(|d| d.place);
    })?;
    assert_eq!(
        describe_keys(&model),
        [
            "Shop -.Shop (shop_id)",
            "Room -.Shop_rooms (shop_id,id) -> shop_id",
            "Office -.offices (shop_id) -> shop_id",
            "Door -.Shop_doors (place,id) -> place",
        ]
    );
    Ok(())
}

#[test]
fn mistakes_in_owned_types() {
    #[derive(Entity)]
    #[owned]
    struct Address {
        city: String,
    }
    #[derive(Entity)]
    struct Person {
        id: i32,
        home: Reference<Address>,
    }
    let message = build_with::<Person>().unwrap_err();
    assert!(message.message().starts_with("The owned type 'Address' of the navigation 'Person.home' has no table"));

    #[derive(Entity)]
    #[owned]
    struct Folder {
        name: String,
        folders: Collection<Folder>,
    }
    #[derive(Entity)]
    struct Drive {
        id: i32,
        folders: Collection<Folder>,
    }
    let message = build_with::<Drive>().unwrap_err();
    assert!(message.message().contains("an owned entity cannot be a part of itself"), "{message}");

    #[derive(Entity)]
    #[owned]
    struct Item {
        text: String,
    }
    #[derive(Entity)]
    struct List {
        id: i32,
        #[delete_behavior(Restrict)]
        items: Collection<Item>,
    }
    let message = build_with::<List>().unwrap_err();
    assert!(message.message().contains("owned entities are always deleted with their owner"), "{message}");
    let error = |configure: fn(&mut ModelBuilder)| build(configure).unwrap_err().message().to_owned();
    let message = error(|m| {
        m.entity::<Drive2>().owns_many(|d| d.items).has_no_key();
    });
    assert!(message.contains("cannot be keyless, because it is owned"), "{message}");
    let message = error(|m| {
        m.entity::<Drive2>().owns_many(|d| d.items).with_owner().has_foreign_key_names(["a", "b"]);
    });
    assert!(message.contains("The number of properties specified for the foreign key {'a', 'b'}"), "{message}");

    #[derive(Entity)]
    struct Drive2 {
        id: i32,
        items: Collection<Item>,
    }
}

/// A part of a part that refers to its owner twice.
#[test]
fn a_second_reference_to_an_owned_type() {
    #[derive(Entity)]
    struct Cart {
        id: i32,
        rows: Collection<Row>,
    }
    #[derive(Entity)]
    #[owned]
    struct Row {
        #[inverse_property(row)]
        rebates: Collection<Rebate>,
    }
    #[derive(Entity)]
    #[owned]
    struct Rebate {
        row: Reference<Row>,
        other: Reference<Row>,
    }
    let message = build_with::<Cart>().unwrap_err();
    assert!(message.message().starts_with("The navigation 'Rebate.other' cannot refer to an owned type"), "{message}");
}

#[test]
fn query_filters() {
    #[derive(Entity)]
    #[derived(Child)]
    struct Parent {
        id: i32,
        items: Collection<Item>,
    }
    #[derive(Entity)]
    struct Child {
        #[base]
        parent: Parent,
        size: i32,
    }
    #[derive(Entity)]
    #[owned]
    struct Item {
        name: String,
    }

    let model = build(|m| {
        m.entity::<Parent>()
            .has_named_query_filter("a", |p| p.id.gt(1))
            .has_named_query_filter("b", |p| p.id.gt(2))
            .has_named_query_filter("a", |p| p.id.gt(3));
    })
    .unwrap();
    for entity_type in [model.find_entity_type::<Parent>(), model.find_entity_type::<Child>()] {
        let filters = entity_type.unwrap().query_filters();
        assert_eq!(filters.iter().map(|f| f.name().unwrap()).collect::<Vec<_>>(), ["a", "b"]);
        assert!(!filters[0].is_anonymous());
    }

    let error = |configure: fn(&mut ModelBuilder)| build(configure).unwrap_err().message().to_owned();
    let combined = "The entity type 'Parent': Both anonymous and named query filters cannot be applied simultaneously. \
                    Specify either an anonymous filter or one or more named filters.";
    let message = error(|m| {
        m.entity::<Parent>().has_query_filter(|p| p.id.gt(1)).has_named_query_filter("a", |p| p.id.gt(1));
    });
    assert_eq!(message, combined);
    let message = error(|m| {
        m.entity::<Parent>().has_named_query_filter("a", |p| p.id.gt(1)).has_query_filter(|p| p.id.gt(1));
    });
    assert_eq!(message, combined);
    let message = error(|m| {
        m.entity::<Child>().has_query_filter(|c| c.size.gt(1));
    });
    assert_eq!(
        message,
        "A query filter cannot be specified for entity type 'Child'. A filter may only be applied to the root entity \
         type 'Parent'."
    );
    let message = error(|m| {
        m.entity::<Parent>().owns_many(|p| p.items).has_query_filter(|i| i.name.eq("a"));
    });
    assert!(message.starts_with("A query filter cannot be specified for owned entity type 'Item'."), "{message}");
}
