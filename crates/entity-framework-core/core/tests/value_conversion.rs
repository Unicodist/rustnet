//! Enums and value converters: the values, and what the model says about them.

use rustnet_entity_framework_core::metadata::{Model, ValueGenerated};
use rustnet_entity_framework_core::query::NonNullable;
use rustnet_entity_framework_core::value_conversion::{ConvertTo, EnumValue, ValueConverter};
use rustnet_entity_framework_core::*;
use rustnet_system::{
    DateOnly, DateTime, DateTimeKind, DateTimeOffset, Decimal, Exception, ExceptionKind, Guid, Result, TimeOnly,
    TimeSpan,
};

#[derive(Debug, Clone, Copy, PartialEq, Default, PropertyValue)]
enum Status {
    #[default]
    Draft,
    Published,
    #[allow(non_camel_case_types)]
    r#final = -3,
}

#[derive(Debug, Clone, Copy, PartialEq, PropertyValue)]
#[repr(u8)]
enum Size {
    Small = 1,
    Large = 200,
}

#[derive(Debug, Clone, Copy, PartialEq, PropertyValue)]
#[has_conversion(String)]
enum Color {
    Red,
    Green,
}

/// Without a variant 0, and wider than its `repr` says.
#[derive(Debug, Clone, Copy, PartialEq, PropertyValue)]
#[repr(u64)]
#[has_conversion(u64)]
enum Flag {
    Highest = u64::MAX,
}

fn build(configure: impl FnOnce(&mut ModelBuilder)) -> Result<Model> {
    let mut model = ModelBuilder::new();
    configure(&mut model);
    model.finalize_model()
}

fn message(result: Result<Model>) -> String {
    result.unwrap_err().message()
}

#[test]
fn enums() -> Result<()> {
    assert_eq!((Status::DB_TYPE, Size::DB_TYPE), (DbType::Int32, DbType::Byte));
    assert_eq!((Color::DB_TYPE, Flag::DB_TYPE), (DbType::String, DbType::UInt64));
    assert_eq!(Status::NAMES, ["Draft", "Published", "final"]);
    assert_eq!((Status::r#final.name(), Status::r#final.number()), ("final", -3));
    assert_eq!((Status::from_name("draft"), Status::from_number(1)), (None, Some(Status::Published)));

    assert_eq!(Status::r#final.to_db_value(), DbValue::Int32(-3));
    assert_eq!(Size::Large.to_db_value(), DbValue::Byte(200));
    assert_eq!(Color::Green.to_db_value(), DbValue::String("Green".into()));
    assert_eq!(Flag::Highest.to_db_value(), DbValue::UInt64(u64::MAX));
    assert_eq!(Flag::from_db_value(&DbValue::UInt64(u64::MAX))?, Flag::Highest);
    // SQLite only has one integer type.
    assert_eq!(Size::from_db_value(&DbValue::Int64(200))?, Size::Large);
    assert_eq!(Option::<Color>::from_db_value(&DbValue::Null)?, None);

    let error = Size::from_db_value(&DbValue::Int64(3)).unwrap_err();
    assert_eq!(error.message(), "Cannot convert the value 3 from the database to any value in the mapped 'Size' enum.");
    assert!(Status::from_db_value(&DbValue::Null).unwrap_err().is(&ExceptionKind::InvalidCastException));
    assert!(Status::from_db_value(&DbValue::Boolean(true)).is_err());
    Ok(())
}

#[test]
fn names_of_enums() -> Result<()> {
    let parsed = [
        ("Published", Status::Published),
        (" published ", Status::Published),
        ("FINAL", Status::r#final),
        ("-3", Status::r#final),
        ("1", Status::Published),
        ("", Status::Draft),
    ];
    for (text, status) in parsed {
        assert_eq!(Status::parse(text)?, status, "{text}");
    }
    for wrong in ["2", "Drafts", " ", "1.0", "é"] {
        let error = Status::parse(wrong).unwrap_err().message();
        assert!(error.starts_with(&format!("Cannot convert string value '{wrong}' from")), "{error}");
    }
    // No variant has the number 0.
    assert!(Size::parse("").is_err());
    Ok(())
}

/// Stores a value and reads it again.
fn round_trip<M, S>(value: M, stored: S) -> Result<()>
where
    M: ConvertTo<S> + PropertyValue,
    S: NonNullable,
{
    let converter = M::converter();
    let converter = converter.as_any();
    let (value, stored) = (value.to_db_value(), stored.to_db_value());
    assert_eq!(converter.convert_to_provider(value.clone())?, stored);
    assert_eq!(converter.convert_from_provider(stored)?, value);
    assert_eq!((converter.model_type(), converter.provider_type()), (M::DB_TYPE, S::DB_TYPE));
    assert_eq!(converter.convert_to_provider(DbValue::Null)?, DbValue::Null);
    assert_eq!(converter.convert_from_provider(DbValue::Null)?, DbValue::Null);
    Ok(())
}

#[test]
fn conversions() -> Result<()> {
    let text = str::to_owned;
    round_trip(Status::Published, text("Published"))?;
    round_trip(Status::r#final, -3_i64)?;
    round_trip(Color::Green, 1_u8)?;
    round_trip(true, text("1"))?;
    round_trip(false, text("0"))?;
    round_trip(true, 1_i16)?;
    round_trip(-5_i32, text("-5"))?;
    round_trip(u64::MAX, text("18446744073709551615"))?;
    round_trip(7_u64, 7_i64)?;
    round_trip(1.5_f32, text("1.5"))?;
    round_trip(1e21_f64, text("1E+21"))?;
    round_trip(f64::INFINITY, text("Infinity"))?;
    round_trip("1.50".parse::<Decimal>()?, text("1.50"))?;
    round_trip(text("é"), "é".as_bytes().to_vec())?;
    round_trip(vec![1_u8, 2], text("AQI="))?;
    let guid = Guid::parse("00112233-4455-6677-8899-aabbccddeeff")?;
    round_trip(guid, text("00112233-4455-6677-8899-aabbccddeeff"))?;
    round_trip(guid, guid.to_byte_array().to_vec())?;
    round_trip(DateOnly::new(2026, 2, 3)?, text("2026-02-03"))?;
    round_trip(TimeOnly::new_hms(4, 5, 6)?, text("04:05:06"))?;
    round_trip(TimeOnly::from_ticks(1)?, text("00:00:00.0000001"))?;
    round_trip(TimeSpan::from_ticks(-1), text("-00:00:00.0000001"))?;
    round_trip(TimeSpan::from_ticks(-1), -1_i64)?;
    round_trip(DateTime::new_hms(2026, 2, 3, 4, 5, 6)?, text("2026-02-03 04:05:06"))?;
    round_trip(DateTime::MAX_VALUE, DateTime::MAX_VALUE.ticks())?;
    let utc = DateTime::new_hms(2026, 2, 3, 4, 5, 6)?.specify_kind(DateTimeKind::Utc);
    round_trip(utc, utc.ticks() | 1 << 62)?;
    let offset =
        DateTimeOffset::new_with_offset(DateTime::new_hms(2026, 2, 3, 4, 5, 6)?, TimeSpan::from_hours(-14.0)?)?;
    round_trip(offset, text("2026-02-03 04:05:06-14:00"))?;
    round_trip(offset, (offset.ticks() / 1000) << 11 | ((-14 * 60) & 0x7FF))?;
    Ok(())
}

#[test]
fn values_that_cannot_be_converted() {
    fn store<M: ConvertTo<S>, S: NonNullable>(value: M) -> Exception {
        M::converter().as_any().convert_to_provider(value.to_db_value()).unwrap_err()
    }
    fn read<M: ConvertTo<S>, S: NonNullable>(value: S) -> Exception {
        M::converter().as_any().convert_from_provider(value.to_db_value()).unwrap_err()
    }
    assert!(store::<i32, u8>(256).is(&ExceptionKind::OverflowException));
    assert!(store::<i64, u64>(-1).is(&ExceptionKind::OverflowException));
    assert!(store::<Status, u8>(Status::r#final).is(&ExceptionKind::OverflowException));
    assert!(read::<u8, i32>(-1).is(&ExceptionKind::OverflowException));
    assert!(read::<Status, i64>(5).is(&ExceptionKind::InvalidOperationException));
    assert!(read::<i32, String>("five".into()).is(&ExceptionKind::FormatException));
    assert!(read::<Guid, String>("five".into()).is(&ExceptionKind::FormatException));
    assert!(read::<Vec<u8>, String>("?".into()).is(&ExceptionKind::FormatException));
    assert!(read::<String, Vec<u8>>(vec![0xFF]).is(&ExceptionKind::FormatException));
    read::<Guid, Vec<u8>>(vec![1]);
    // Damaged numbers of dates are errors, too.
    read::<DateTime, i64>((1 << 62) - 1);
    read::<DateTimeOffset, i64>(i64::MAX);
    read::<DateTimeOffset, i64>(-1);
}

#[test]
fn equal_converters() {
    let (a, b) = (<Status as ConvertTo<String>>::converter(), <Status as ConvertTo<String>>::converter());
    assert_eq!(a.as_any(), b.as_any());
    assert_eq!(format!("{a:?}"), "ValueConverter<Status, String>");
    assert_ne!(a.as_any(), <Color as ConvertTo<String>>::converter().as_any());
    let two_values = |yes: &str| ValueConverter::bool_to_two_values(String::new(), yes.to_owned());
    let yes = two_values("Y");
    assert_eq!(yes.as_any(), yes.clone().as_any());
    assert_ne!(yes.as_any(), two_values("J").as_any());
}

#[derive(Entity)]
struct Item {
    id: i32,
    status: Status,
    previous: Option<Status>,
    color: Color,
    size: Size,
    #[required]
    second_color: Option<Color>,
    name: String,
    price: Decimal,
    code: String,
    #[max_length(9)]
    note: Option<String>,
}

#[test]
fn the_model_knows_the_stored_type() -> Result<()> {
    let model = build(|m| {
        m.entity_with::<Item>(|item| {
            item.property(|i| i.status).has_conversion::<String>().has_default_value(Status::Published);
            item.property(|i| i.name).has_conversion::<Vec<u8>>().has_max_length(5);
        });
        m.properties::<Status>().have_conversion::<i64>().have_max_length(20);
        m.properties::<Decimal>().have_precision_and_scale(10, 3);
        m.properties::<String>().have_max_length(100).have_column_type("citext");
        m.properties::<Size>().have_conversion_with(|s| *s as i16, |n| Size::from_db_value(&DbValue::Int16(n)));
    })?;
    let item = model.find_entity_type::<Item>().unwrap();
    let property = |name| item.find_property(name).unwrap();
    assert_eq!((property("status").db_type(), property("status").max_length()), (DbType::String, Some(20)));
    assert_eq!(property("status").default_value(), Some(&DbValue::String("Published".into())));
    assert_eq!(property("previous").db_type(), DbType::Int64);
    assert!(property("previous").is_nullable());
    assert_eq!((property("color").db_type(), property("size").db_type()), (DbType::String, DbType::Int16));
    assert!(property("color").value_converter().is_none() && property("size").value_converter().is_some());
    // The first variant is the value of a color that isn't set.
    assert!(property("color").is_unset(&Color::Red.to_db_value()));
    assert!(!property("color").is_unset(&Color::Green.to_db_value()));
    assert_eq!((property("price").precision(), property("price").scale()), (Some(10), Some(3)));
    assert_eq!((property("name").db_type(), property("name").max_length()), (DbType::Binary, Some(5)));
    assert_eq!((property("note").max_length(), property("note").column_type()), (Some(100), Some("citext")));
    Ok(())
}

#[test]
fn a_property_wins_over_its_type() -> Result<()> {
    let model = build(|m| {
        m.properties::<Status>().have_conversion::<String>().have_column_type("varchar(20)");
        m.properties::<Decimal>().have_column_type("numeric(18,2)");
        m.properties::<String>().have_column_type("citext");
        m.entity_with::<Item>(|item| {
            item.property(|i| i.previous).has_conversion::<i32>();
            item.property(|i| i.price).has_precision_and_scale(18, 6);
            item.property(|i| i.name).has_max_length(5);
        });
        m.entity::<Parent<Status>>().property(|p| p.id).has_conversion::<i32>();
    })?;
    let item = model.find_entity_type::<Item>().unwrap();
    let column_type = |name| item.find_property(name).unwrap().column_type();
    assert_eq!((column_type("status"), column_type("previous")), (Some("varchar(20)"), None));
    assert_eq!((column_type("price"), column_type("name"), column_type("note")), (None, None, Some("citext")));
    let foreign_key = model.find_entity_type::<Child<Status>>().unwrap().find_property("parent_id").unwrap();
    assert_eq!((foreign_key.db_type(), foreign_key.column_type()), (DbType::Int32, None));
    Ok(())
}

#[test]
fn a_default_value_that_cannot_be_stored() {
    let result = build(|m| {
        m.entity::<Item>().property(|i| i.previous).has_conversion::<u8>().has_default_value(Status::r#final);
    });
    assert!(message(result).contains("'Item.previous'"));
}

#[test]
fn defaults_for_rows() -> Result<()> {
    let model = build(|m| {
        m.entity_with::<Item>(|item| {
            item.property(|i| i.status).has_conversion::<String>().has_sentinel(Status::Published);
            item.property(|i| i.price).has_conversion::<String>();
            item.property(|i| i.code).has_conversion_with(|s| i32::from(s.as_bytes()[0]), |_| Ok(String::new()));
            item.property(|i| i.name).has_conversion_with(|s| s.len() as i32, |_| Err(Exception::format("no")));
        });
    })?;
    let item = model.find_entity_type::<Item>().unwrap();
    let default = |name| item.find_property(name).unwrap().default_for_rows();
    let text = |s: &str| Some(DbValue::String(s.into()));
    assert_eq!((default("id"), default("status")), (Some(DbValue::Int32(0)), text("Draft")));
    assert_eq!((default("color"), default("price")), (text("Red"), text("0")));
    assert_eq!(default("code"), None);
    assert_eq!((default("size"), default("name"), default("second_color")), (None, None, text("Red")));
    Ok(())
}

#[derive(Entity)]
struct Parent<K: PropertyValue + Default + Clone> {
    id: K,
    children: Collection<Child<K>>,
}

#[derive(Entity)]
struct Child<K: PropertyValue + Default + Clone> {
    id: i32,
    parent_id: Option<K>,
    parent: Reference<Parent<K>>,
}

#[test]
fn keys() -> Result<()> {
    let generated = |model: &Model| model.entity_types()[0].find_property("id").unwrap().value_generated();
    let model = build(|m| {
        m.entity::<Parent<Status>>();
    })?;
    assert_eq!(generated(&model), ValueGenerated::Never);

    let model = build(|m| {
        m.entity::<Parent<i32>>().property(|p| p.id).has_conversion::<i64>();
    })?;
    assert_eq!(generated(&model), ValueGenerated::OnAdd);
    // The foreign key is stored like the key.
    let child = model.find_entity_type::<Child<i32>>().unwrap();
    assert_eq!(child.find_property("parent_id").unwrap().db_type(), DbType::Int64);

    // Also if the type has another conversion.
    let model = build(|m| {
        m.properties::<Status>().have_conversion::<i64>();
        m.entity::<Parent<Status>>().property(|p| p.id).has_conversion::<String>();
        m.entity::<Item>();
    })?;
    let db_type = |entity: &metadata::EntityType, name| entity.find_property(name).unwrap().db_type();
    assert_eq!(db_type(model.find_entity_type::<Child<Status>>().unwrap(), "parent_id"), DbType::String);
    assert_eq!(db_type(model.find_entity_type::<Item>().unwrap(), "status"), DbType::Int64);

    // A database can't count texts, but the context makes GUIDs.
    let model = build(|m| {
        m.entity::<Parent<i32>>().property(|p| p.id).has_conversion::<String>();
    })?;
    assert_eq!(generated(&model), ValueGenerated::Never);
    let model = build(|m| {
        m.entity::<Parent<Guid>>().property(|p| p.id).has_conversion::<String>();
    })?;
    assert_eq!(generated(&model), ValueGenerated::OnAdd);

    let result = build(|m| {
        m.entity::<Parent<i32>>();
        m.entity::<Child<i32>>().property(|c| c.parent_id).has_conversion::<String>();
    });
    let expected = "The foreign key property 'Child.parent_id' is stored with the ValueConverter<i32, String>, but the \
                    key property 'Parent.id' that it refers to is stored without a converter. ";
    let error = message(result);
    assert!(error.starts_with(expected), "{error}");

    // The same type in the database isn't enough.
    let add = |number: i32| ValueConverter::<i32, i32>::new(move |id| id + number, move |id| Ok(id - number));
    let (one, two) = (add(1), add(2));
    let with = |key: &ValueConverter<i32, i32>, foreign_key: &ValueConverter<i32, i32>| {
        build(|m| {
            m.entity::<Parent<i32>>().property(|p| p.id).has_converter(key);
            m.entity::<Child<i32>>().property(|c| c.parent_id).has_converter(foreign_key);
        })
    };
    with(&one, &one)?;
    assert!(message(with(&one, &two)).contains("use the same `ValueConverter` for both"));
    Ok(())
}
