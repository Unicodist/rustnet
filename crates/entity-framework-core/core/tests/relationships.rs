//! Relationships in the model: conventions, attributes and the fluent API.

#![allow(dead_code)] // Most entities are only looked at by the model.

use rustnet_entity_framework_core::metadata::*;
use rustnet_entity_framework_core::*;
use rustnet_system::Result;

fn build(configure: impl FnOnce(&mut ModelBuilder)) -> Result<Model> {
    let mut builder = ModelBuilder::new();
    configure(&mut builder);
    builder.finalize_model()
}

fn build_with<T: Entity>() -> Result<Model> {
    build(|m| {
        m.entity::<T>();
    })
}

fn error_of<T: Entity>() -> String {
    build_with::<T>().unwrap_err().message().to_owned()
}

/// `Post.blog (blog_id) -> Blog.posts, required, Cascade`
fn describe(model: &Model, foreign_key: &ForeignKey) -> String {
    let dependent = &model.entity_types()[foreign_key.declaring_entity_type()];
    let principal = &model.entity_types()[foreign_key.principal_entity_type()];
    let name = |entity_type: &EntityType, navigation: Option<usize>| match navigation {
        Some(index) => format!("{}.{}", entity_type.name(), entity_type.navigations()[index].name()),
        None => entity_type.name().to_owned(),
    };
    let properties: Vec<_> = foreign_key.properties().iter().map(|p| dependent.properties()[*p].name()).collect();
    format!(
        "{} ({}) {} {}, {}, {:?}",
        name(dependent, foreign_key.dependent_to_principal()),
        properties.join(", "),
        if foreign_key.is_unique() { "--" } else { "->" },
        name(principal, foreign_key.principal_to_dependent()),
        if foreign_key.is_required() { "required" } else { "optional" },
        foreign_key.delete_behavior()
    )
}

fn relationships(model: &Model) -> Vec<String> {
    let mut all: Vec<_> = model.foreign_keys().iter().map(|fk| describe(model, fk)).collect();
    all.sort();
    all
}

#[derive(Entity, Default)]
struct Blog {
    id: i32,
    posts: Collection<Post>,
    owner_id: Option<i64>,
    owner: Reference<Person>,
}

#[derive(Entity, Default)]
struct Post {
    id: i32,
    blog_id: i32,
    blog: Reference<Blog>,
}

#[derive(Entity, Default)]
struct Person {
    person_id: i64,
    manager_id: Option<i64>,
    manager: Reference<Person>,
    reports: Collection<Person>,
}

#[test]
fn conventions() -> Result<()> {
    // The types of navigations are part of the model.
    let model = build_with::<Post>()?;
    assert_eq!(
        relationships(&model),
        [
            "Blog.owner (owner_id) -> Person, optional, ClientSetNull",
            "Person.manager (manager_id) -> Person.reports, optional, ClientSetNull",
            "Post.blog (blog_id) -> Blog.posts, required, Cascade",
        ]
    );
    let blog = model.find_entity_type::<Blog>().unwrap();
    let posts = blog.find_navigation("posts").unwrap();
    assert!(posts.is_collection() && !posts.is_on_dependent());
    assert_eq!(model.entity_types()[posts.target_entity_type()].name(), "Post");
    assert_eq!(posts.inverse(), Some(0));
    assert_eq!((blog.foreign_keys().len(), blog.referencing_foreign_keys().len()), (1, 1));
    assert!(blog.find_property("owner_id").unwrap().is_foreign_key());
    assert!(!blog.find_property("id").unwrap().is_foreign_key());
    Ok(())
}

#[test]
fn a_collection_without_an_inverse() -> Result<()> {
    #[derive(Entity)]
    struct Order {
        id: i32,
        lines: Collection<Line>,
    }
    #[derive(Entity)]
    struct Line {
        id: i32,
        order_id: i32,
    }
    assert_eq!(relationships(&build_with::<Order>()?), ["Line (order_id) -> Order.lines, required, Cascade"]);
    Ok(())
}

#[test]
fn keys_that_are_foreign_keys_are_not_generated() -> Result<()> {
    #[derive(Entity)]
    struct Order {
        id: i32,
        address: Reference<Address>,
    }
    #[derive(Entity)]
    struct Address {
        #[key]
        order_id: i32,
        order: Reference<Order>,
    }
    let model = build_with::<Order>()?;
    assert_eq!(relationships(&model), ["Address.order (order_id) -- Order.address, required, Cascade"]);
    let address = model.find_entity_type::<Address>().unwrap();
    assert_eq!(address.properties()[0].value_generated(), ValueGenerated::Never);
    Ok(())
}

#[derive(Entity)]
struct Match {
    id: i32,
    home: i32,
    guest: Option<i32>,
    #[foreign_key(home)]
    #[inverse_property(home_matches)]
    #[delete_behavior(Restrict)]
    home_team: Reference<Team>,
    #[foreign_key(guest)]
    #[required]
    guest_team: Reference<Team>,
}

#[derive(Entity)]
struct Team {
    id: i32,
    home_matches: Collection<Match>,
    #[inverse_property(guest_team)]
    guest_matches: Collection<Match>,
}

#[test]
fn attributes() -> Result<()> {
    let model = build_with::<Team>()?;
    assert_eq!(
        relationships(&model),
        [
            "Match.guest_team (guest) -> Team.guest_matches, required, Cascade",
            "Match.home_team (home) -> Team.home_matches, required, Restrict",
        ]
    );
    assert!(!model.find_entity_type::<Match>().unwrap().find_property("guest").unwrap().is_nullable());
    Ok(())
}

#[test]
fn the_fluent_api() -> Result<()> {
    let model = build(|m| {
        m.entity::<Post>()
            .has_one(|p| p.blog)
            .with_many(|b| b.posts)
            .has_foreign_key(|p| p.blog_id)
            .on_delete(DeleteBehavior::ClientCascade)
            .has_constraint_name("FK_blog");
        m.entity::<Person>()
            .has_many(|p| p.reports)
            .with_one(|p| p.manager)
            .has_foreign_key(|p| p.manager_id)
            .is_required(true);
        m.entity::<Blog>().has_one(|b| b.owner).with_many_without_navigation().on_delete(DeleteBehavior::SetNull);
    })?;
    assert_eq!(
        relationships(&model),
        [
            "Blog.owner (owner_id) -> Person, optional, SetNull",
            "Person.manager (manager_id) -> Person.reports, required, Cascade",
            "Post.blog (blog_id) -> Blog.posts, required, ClientCascade",
        ]
    );
    let post = model.find_entity_type::<Post>().unwrap();
    assert_eq!(post.foreign_keys()[0].constraint_name(), Some("FK_blog"));
    Ok(())
}

#[test]
fn mistakes() {
    #[derive(Entity)]
    struct Order {
        id: i32,
        customer: Reference<Customer>,
    }
    #[derive(Entity)]
    struct Customer {
        id: i32,
    }
    let error = error_of::<Order>();
    assert!(error.contains("has no foreign key. Add the field 'customer_id: i32' to 'Order'"), "{error}");

    #[derive(Entity)]
    struct Wrong {
        id: i32,
        customer_id: i64,
        customer: Reference<Customer>,
    }
    assert!(
        error_of::<Wrong>().starts_with("The types of the properties specified for the foreign key {'customer_id'}")
    );

    #[derive(Entity)]
    struct Unknown {
        id: i32,
        #[foreign_key(nothing)]
        customer: Reference<Customer>,
    }
    assert!(error_of::<Unknown>().contains("'#[foreign_key(nothing)]'"));

    #[derive(Entity)]
    struct Student {
        id: i32,
        courses: Collection<Course>,
    }
    #[derive(Entity)]
    struct Course {
        id: i32,
        students: Collection<Student>,
    }
    assert!(error_of::<Student>().contains("a many-to-many relationship, which is not supported yet"));

    #[derive(Entity)]
    struct Transfer {
        id: i32,
        from_id: i32,
        to_id: i32,
        from: Reference<Account>,
        to: Reference<Account>,
    }
    #[derive(Entity)]
    struct Account {
        id: i32,
        transfers: Collection<Transfer>,
    }
    assert!(error_of::<Transfer>().starts_with("Unable to determine the relationship represented by navigation"));

    #[derive(Entity)]
    #[keyless]
    struct Total {
        customer_id: i32,
        customer: Reference<Customer>,
    }
    assert!(error_of::<Total>().contains("'Total' is a keyless entity type"));

    let error = build(|m| {
        m.entity::<Post>().has_one(|p| p.blog).with_many(|b| b.posts).is_required(false);
    });
    let error = error.unwrap_err();
    assert!(
        error.message().starts_with("The foreign key {'blog_id'} on entity type 'Post' cannot be marked"),
        "{error}"
    );
}

#[test]
fn navigations_are_values() {
    let blog = Tracked::new(Blog::default());
    let mut reference: Reference<Blog> = (&blog).into();
    assert!(reference.is_some() && reference == reference.clone());
    assert_eq!(format!("{reference:?}"), "Reference(Blog)");
    reference.clear();
    assert!(reference.is_none() && reference == Reference::default());
    assert_eq!(format!("{reference:?}"), "Reference(None)");
    let mut posts: Collection<Post> = [Post::default(), Post::default()].into();
    let first = posts.get(0).unwrap();
    assert!(posts.contains(&first) && posts.clone() == posts);
    assert!(posts.remove(&first) && !posts.remove(&first));
    posts.extend([first]);
    assert_eq!(format!("{posts:?}"), "Collection(2 Post)");
    posts.clear();
    assert!(posts.is_empty());
}
