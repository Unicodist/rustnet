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
