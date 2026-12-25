//! `JsonSerializer` with structs, enums and options. The expected JSON is
//! what .NET 10 writes for the same types.

use rustnet_collections::{Dictionary, List, SortedDictionary, SortedList, Stack};
use rustnet_collections_concurrent::ConcurrentDictionary;
use rustnet_collections_immutable::{ImmutableDictionary, ImmutableSortedDictionary};
use rustnet_system::{
    DateOnly, DateTime, DateTimeKind, DateTimeOffset, DayOfWeek, Decimal, ExceptionKind, Guid, TimeOnly, TimeSpan,
    Version, decimal,
};
use rustnet_text_json::{
    JavaScriptEncoder, JsonCommentHandling, JsonExceptionExt, JsonIgnoreCondition, JsonNamingPolicy,
    JsonNumberHandling, JsonSerializer, JsonSerializerOptions, JsonUnmappedMemberHandling,
};
use rustnet_uri::Uri;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

fn write<T: Serialize>(value: T, options: &JsonSerializerOptions) -> String {
    JsonSerializer::serialize_with_options(&value, options).unwrap()
}

fn read<'a, T: Deserialize<'a>>(json: &'a str, options: &JsonSerializerOptions) -> T {
    JsonSerializer::deserialize_with_options(json, options).unwrap()
}

fn message<'a, T: Deserialize<'a>>(json: &'a str, options: &JsonSerializerOptions) -> String {
    let ex = JsonSerializer::deserialize_with_options::<T>(json, options).err().unwrap();
    assert_eq!(ex.kind(), &ExceptionKind::JsonException);
    ex.message()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Line {
    unit_count: i32,
    address_1: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Order {
    id: Guid,
    created_at: DateTime,
    total_price: Decimal,
    lines: List<Line>,
    #[serde(default)]
    tags: Dictionary<String, Option<i64>>,
    note: Option<String>,
}

fn order() -> Order {
    Order {
        id: Guid::parse("0f8fad5b-d9cb-469f-a165-70867728950e").unwrap(),
        created_at: DateTime::parse("2026-12-24T10:32:09").unwrap(),
        total_price: decimal!(12.50),
        lines: List::from([Line { unit_count: 2, address_1: "Main St".into() }]),
        tags: Dictionary::from([("Big Order".to_owned(), Some(1))]),
        note: None,
    }
}

#[test]
fn a_struct_with_everything() {
    let web = JsonSerializerOptions::web();
    let json = write(order(), &web);
    assert_eq!(
        json,
        r#"{"id":"0f8fad5b-d9cb-469f-a165-70867728950e","createdAt":"2026-12-24T10:32:09","totalPrice":12.50,"#
            .to_owned()
            + r#""lines":[{"unitCount":2,"address1":"Main St"}],"tags":{"Big Order":1},"note":null}"#
    );
    assert_eq!(read::<Order>(&json, &web), order());
    let default = JsonSerializerOptions::default();
    let json = write(order(), &default);
    assert!(json.contains(r#""created_at":"#) && json.contains(r#""address_1":"#), "{json}");
    assert_eq!(read::<Order>(&json, &default), order());
    assert_eq!(JsonSerializer::deserialize_utf8_bytes::<Order>(json.as_bytes()).unwrap(), order());
}

#[test]
fn naming_policies_of_fields() {
    let names = |policy| {
        let options = JsonSerializerOptions { property_naming_policy: Some(policy), ..Default::default() };
        let line = Line { unit_count: 1, address_1: String::new() };
        let json = write(&line, &options);
        assert_eq!(read::<Line>(&json, &options), line, "{json}");
        json
    };
    assert_eq!(names(JsonNamingPolicy::CamelCase), r#"{"unitCount":1,"address1":""}"#);
    assert_eq!(names(JsonNamingPolicy::SnakeCaseLower), r#"{"unit_count":1,"address_1":""}"#);
    assert_eq!(names(JsonNamingPolicy::SnakeCaseUpper), r#"{"UNIT_COUNT":1,"ADDRESS_1":""}"#);
    assert_eq!(names(JsonNamingPolicy::KebabCaseLower), r#"{"unit-count":1,"address-1":""}"#);
    assert_eq!(names(JsonNamingPolicy::KebabCaseUpper), r#"{"UNIT-COUNT":1,"ADDRESS-1":""}"#);
    let custom = JsonNamingPolicy::custom(|name| format!("<{name}>"));
    assert_eq!(names(custom), r#"{"\u003Cunit_count\u003E":1,"\u003Caddress_1\u003E":""}"#);
}

#[test]
fn unusual_field_names() {
    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    #[allow(non_snake_case)]
    struct Names {
        _id: i32,
        r#type: i32,
        trailing_: i32,
        #[serde(rename = "$ref")]
        reference: i32,
        #[serde(rename = "URLValue")]
        url: i32,
        alreadyCamel: i32,
        two__underscores: i32,
        #[serde(alias = "older_name")]
        name: i32,
    }
    let web = JsonSerializerOptions::web();
    let value =
        Names { _id: 1, r#type: 2, trailing_: 3, reference: 4, url: 5, alreadyCamel: 6, two__underscores: 7, name: 8 };
    let json = write(&value, &web);
    assert_eq!(
        json,
        r#"{"_id":1,"type":2,"trailing_":3,"$ref":4,"urlValue":5,"alreadyCamel":6,"two_Underscores":7,"name":8}"#
    );
    assert_eq!(read::<Names>(&json, &web), value);
    // An alias, by the name serde has and by the converted one.
    for name in ["older_name", "olderName"] {
        assert_eq!(read::<Names>(&json.replace("\"name\"", &format!("\"{name}\"")), &web), value);
    }
}

#[test]
fn properties_in_any_case_and_order() {
    let mut options = JsonSerializerOptions { property_name_case_insensitive: true, ..Default::default() };
    let json = r#"{"ADDRESS_1":"é","skipped":{"a":[1,{"b":"]}"}]},"Unit_Count":3}"#;
    assert_eq!(read::<Line>(json, &options), Line { unit_count: 3, address_1: "é".into() });
    options.property_name_case_insensitive = false;
    assert_eq!(
        message::<Line>(json, &options),
        "JSON deserialization for type 'serializer::Line' was missing required properties including: 'unit_count'. \
         Path: $ | LineNumber: 0 | BytePositionInLine: 64."
    );

    #[derive(Deserialize)]
    struct French {
        #[serde(rename = "Été")]
        ete: i32,
    }
    options.property_name_case_insensitive = true;
    assert_eq!(read::<French>(r#"{"éTÉ":1}"#, &options).ete, 1);
}

#[test]
fn errors_name_the_place_and_not_the_value() {
    let web = JsonSerializerOptions::web();
    let json = write(order(), &web).replace("\"unitCount\":2", "\n  \"unitCount\":\"secret\"");
    let ex = JsonSerializer::deserialize_with_options::<Order>(&json, &web).unwrap_err();
    assert_eq!(ex.path(), Some("$.lines[0].unitCount"));
    assert_eq!((ex.line_number(), ex.byte_position_in_line()), (Some(1), Some(22)));
    assert_eq!(
        ex.message(),
        "The JSON value could not be converted to System.Int32. \
         Path: $.lines[0].unitCount | LineNumber: 1 | BytePositionInLine: 22."
    );
    // The names in the messages are the ones in the JSON.
    assert!(message::<Line>("{}", &web).contains("including: 'unitCount'."));
    assert!(message::<List<Line>>("[{}]", &web).starts_with("JSON deserialization for type 'serializer::Line' was"));
    assert_eq!(
        message::<Line>(r#"{"unitCount":1,"UNITCOUNT":2}"#, &web),
        "Duplicate property 'unitCount' encountered during deserialization of type 'serializer::Line'. \
         Path: $ | LineNumber: 0 | BytePositionInLine: 27."
    );
    assert!(message::<Line>("[]", &web).starts_with("The JSON value could not be converted to serializer::Line. "));
    for json in ["\"secret\"", "{\"a\":\"secret\"}", "[\"secret\"]", "[1,\"secret\"]"] {
        assert!(!message::<(i32, i32, i32)>(json, &web).contains("secret"));
        assert!(!message::<Shape>(json, &web).contains("secret"));
        assert!(!message::<DateTime>(json, &web).contains("secret"));
        assert!(!message::<std::num::NonZeroU8>(json, &web).contains("secret"));
    }
}

#[test]
fn tuples_have_a_length() {
    let options = JsonSerializerOptions::default();
    assert_eq!(read::<(i32, String)>("[1, \"a\"]", &options), (1, "a".into()));
    assert!(message::<(i32, i32)>("[1]", &options).contains("wrong length 1"));
    assert!(message::<(i32, i32)>("[1,2,3]", &options).starts_with("The JSON value could not be converted to (i32"));
    assert!(message::<[i32; 0]>("[1]", &options).starts_with("The JSON value could not be converted"));
}

#[test]
fn unmapped_and_duplicate_properties() {
    let strict = JsonSerializerOptions::strict();
    let extra = r#"{"unit_count":1,"address_1":"","x":{}}"#;
    assert_eq!(
        message::<Line>(extra, &strict),
        "The JSON property 'x' could not be mapped to any member contained in type 'serializer::Line'. \
         Path: $ | LineNumber: 0 | BytePositionInLine: 35."
    );
    assert!(message::<BTreeMap<String, i32>>(r#"{"a":1,"\u0061":2}"#, &strict).starts_with("Duplicate properties not"));
    assert!(message::<serde_json::Value>(r#"[{"a":1,"a":2}]"#, &strict).starts_with("Duplicate properties not"));
    let relaxed = JsonSerializerOptions { unmapped_member_handling: JsonUnmappedMemberHandling::Skip, ..strict };
    assert_eq!(read::<Line>(extra, &relaxed).unit_count, 1);

    #[derive(Debug, Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Closed {}
    assert!(message::<Closed>(r#"{"x":1}"#, &relaxed).starts_with("The JSON property 'x' could not be mapped"));
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
enum Shape {
    Empty,
    Circle(u32),
    Line(i32, i32),
    Rect { side_length: u32 },
}

#[test]
fn enums() {
    let web = JsonSerializerOptions::web();
    let shapes = [Shape::Empty, Shape::Circle(1), Shape::Line(1, 2), Shape::Rect { side_length: 3 }];
    let json = r#"["Empty",{"Circle":1},{"Line":[1,2]},{"Rect":{"sideLength":3}}]"#;
    assert_eq!(write(&shapes, &web), json);
    assert_eq!(read::<Vec<Shape>>(json, &web), shapes);
    assert_eq!(read::<Vec<Shape>>(r#"["EMPTY",{"Empty":null},{"circle":"1"}]"#, &web)[2], Shape::Circle(1));
    for (json, start) in [
        ("\"Hexagon\"", "The JSON value could not be converted: expected one of 'Empty', 'Circle', 'Line', 'Rect'."),
        ("\"Circle\"", "The JSON value could not be converted to u32."),
        ("{}", "The JSON value could not be converted to serializer::Shape."),
        ("1", "The JSON value could not be converted to serializer::Shape."),
        ("{\"Empty\":null,\"Circle\":1}", "The JSON value could not be converted to serializer::Shape."),
        ("{\"Circle\":[]}", "The JSON value could not be converted to System.UInt32. Path: $.Circle |"),
    ] {
        let message = message::<Shape>(json, &web);
        assert!(message.starts_with(start), "{json}: {message}");
    }
    let keys = BTreeMap::from([(Shape::Empty, 1)]);
    let json = write(&keys, &web);
    assert_eq!(json, r#"{"Empty":1}"#);
    assert_eq!(read::<BTreeMap<Shape, i32>>(&json, &web), keys);
    assert_eq!(write(DayOfWeek::Monday, &web), "1");
    assert_eq!(read::<DayOfWeek>("\"monday\"", &web), DayOfWeek::Monday);
}

#[test]
fn serde_representations() {
    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    #[serde(tag = "$type", rename_all_fields = "camelCase")]
    enum Tagged {
        Dog { bark_volume: i32, price: Decimal, born: DateOnly },
    }
    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    #[serde(untagged)]
    enum Untagged {
        Number(i64),
        Price(Decimal),
        Text(String),
    }
    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Outer {
        first_name: String,
        #[serde(flatten)]
        rest: SortedDictionary<String, i32>,
    }
    let web = JsonSerializerOptions::web();
    let dog = Tagged::Dog { bark_volume: 3, price: decimal!(1.5), born: DateOnly::new(2026, 1, 2).unwrap() };
    let json = write(&dog, &web);
    assert_eq!(json, r#"{"$type":"Dog","barkVolume":3,"price":1.5,"born":"2026-01-02"}"#);
    assert_eq!(read::<Tagged>(&json, &web), dog);
    let values = vec![Untagged::Number(1), Untagged::Price(decimal!(1.5)), Untagged::Text("a".into())];
    assert_eq!(write(&values, &web), r#"[1,1.5,"a"]"#);
    assert_eq!(read::<Vec<Untagged>>(r#"[1,1.5,"a"]"#, &web), values);
    let outer = Outer { first_name: "Ada".into(), rest: [("Total".to_owned(), 1)].into() };
    let json = write(&outer, &web);
    assert_eq!(json, r#"{"firstName":"Ada","Total":1}"#);
    assert_eq!(read::<Outer>(&json, &web), outer);
}

#[derive(Serialize, Default)]
struct Defaults {
    a: i32,
    b: Option<i32>,
    c: Option<i32>,
    d: String,
    e: bool,
    f: f64,
    h: Decimal,
    i: Vec<i32>,
    j: char,
    k: Guid,
    m: [Option<i32>; 2],
    n: Option<Guid>,
    o: DayOfWeek2,
}

#[derive(Serialize, Default)]
struct DayOfWeek2(u8);

#[test]
fn ignore_conditions() {
    let value = || Defaults { b: Some(0), n: Some(Guid::EMPTY), m: [None, Some(0)], ..Default::default() };
    let options = |condition| JsonSerializerOptions { default_ignore_condition: condition, ..Default::default() };
    let guid = Guid::EMPTY.to_string();
    assert_eq!(
        write(value(), &options(JsonIgnoreCondition::WhenWritingNull)),
        r#"{"a":0,"b":0,"d":"","e":false,"f":0,"h":0,"i":[],"j":"\u0000","k":"GUID","m":[null,0],"n":"GUID","o":0}"#
            .replace("GUID", &guid)
    );
    assert_eq!(
        write(value(), &options(JsonIgnoreCondition::WhenWritingDefault)),
        r#"{"b":0,"d":"","i":[],"m":[null,0],"n":"GUID"}"#.replace("GUID", &guid)
    );
    #[derive(Serialize)]
    struct Values {
        date_time: DateTime,
        offset: DateTimeOffset,
        date: DateOnly,
        time: TimeOnly,
        span: TimeSpan,
        text: &'static str,
    }
    let values = Values {
        date_time: DateTime::MIN_VALUE,
        offset: DateTimeOffset::MIN_VALUE,
        date: DateOnly::MIN_VALUE,
        time: TimeOnly::MIN_VALUE,
        span: TimeSpan::ZERO,
        text: "00:00:00",
    };
    for encoder in [JavaScriptEncoder::DEFAULT, JavaScriptEncoder::UNSAFE_RELAXED_JSON_ESCAPING] {
        let mut options = options(JsonIgnoreCondition::WhenWritingDefault);
        options.encoder = encoder;
        assert_eq!(write(&values, &options), r#"{"text":"00:00:00"}"#);
        options.write_indented = true;
        assert_eq!(write(BTreeMap::from([("a", None::<i32>)]), &options).split_whitespace().count(), 4);
        #[derive(Serialize)]
        struct AllIgnored {
            a: Option<i32>,
            b: i32,
        }
        assert_eq!(write(AllIgnored { a: None, b: 0 }, &options), "{}");
    }
}

#[test]
fn numbers() {
    let default = JsonSerializerOptions::default();
    for (value, json) in [
        (0.0, "0"),
        (-0.0, "-0"),
        (1.0, "1"),
        (1.5, "1.5"),
        (1e16, "10000000000000000"),
        (1.5e16, "15000000000000000"),
        (1e17, "1E+17"),
        (1.2345678901234568e17, "1.2345678901234568E+17"),
        (0.0001, "0.0001"),
        (0.00012, "0.00012"),
        (0.00001, "1E-05"),
        (5e-324, "5E-324"),
        (f64::MAX, "1.7976931348623157E+308"),
        (123.456, "123.456"),
    ] {
        assert_eq!(write(value, &default), json);
        assert_eq!(read::<f64>(json, &default), value);
    }
    for (value, json) in
        [(1e8f32, "100000000"), (1e9, "1E+09"), (16777216.0, "16777216"), (0.1, "0.1"), (f32::MAX, "3.4028235E+38")]
    {
        assert_eq!(write(value, &default), json);
        assert_eq!(read::<f32>(json, &default), value);
    }
    assert_eq!(write((i128::MIN, u128::MAX), &default), format!("[{},{}]", i128::MIN, u128::MAX));
    for value in [f64::NAN, f64::INFINITY] {
        let ex = JsonSerializer::serialize(&[value]).unwrap_err();
        assert_eq!(ex.kind(), &ExceptionKind::ArgumentException);
    }
    let quoted = JsonSerializerOptions {
        number_handling: JsonNumberHandling::WRITE_AS_STRING | JsonNumberHandling::ALLOW_READING_FROM_STRING,
        ..Default::default()
    };
    let json = r#"["1",true,"1.5","2.50","-Infinity"]"#;
    let value = (1, true, 1.5, decimal!(2.50), f64::NEG_INFINITY);
    assert_eq!(write(value, &quoted), json);
    assert_eq!(read::<(i32, bool, f32, Decimal, f64)>(json, &quoted).3.to_string(), "2.50");
    assert_eq!(write(BTreeMap::from([(1, 2)]), &quoted), r#"{"1":"2"}"#);
}

#[test]
fn escaping() {
    let text = "<>&'\"+`\\/\u{7f}\u{80}é\u{2028}😀\u{8}\u{c}\n\r\t\u{1} \u{a0}\u{e000}\u{378}\u{feff}\u{200b}\u{3000}";
    let default = JsonSerializerOptions::default();
    let relaxed =
        JsonSerializerOptions { encoder: JavaScriptEncoder::UNSAFE_RELAXED_JSON_ESCAPING, ..Default::default() };
    assert_eq!(
        write(text, &default),
        r#""\u003C\u003E\u0026\u0027\u0022\u002B\u0060\\/\u007F\u0080\u00E9\u2028\uD83D\uDE00\b\f\n\r\t\u0001 \u00A0\uE000\u0378\uFEFF\u200B\u3000""#
    );
    assert_eq!(
        write(text, &relaxed),
        "\"<>&'\\\"+`\\\\/\\u007F\\u0080é\\u2028\\uD83D\\uDE00\\b\\f\\n\\r\\t\\u0001 \\u00A0\\uE000\\u0378\\uFEFF\u{200b}\\u3000\""
    );
    for options in [&default, &relaxed] {
        assert_eq!(read::<String>(&write(text, options), options), text);
        // Names and keys are escaped too.
        assert_eq!(read::<BTreeMap<String, i32>>(&write(BTreeMap::from([(text, 1)]), options), options)[text], 1);
    }
}

#[test]
fn indentation() {
    #[derive(Serialize)]
    struct Value {
        a: i32,
        b: [i32; 0],
        c: Vec<i32>,
        d: BTreeMap<i32, i32>,
        e: Shape,
    }
    let value = || Value { a: 1, b: [], c: vec![1, 2], d: BTreeMap::new(), e: Shape::Line(3, 4) };
    let mut options = JsonSerializerOptions { write_indented: true, new_line: "\n", ..Default::default() };
    assert_eq!(
        write(value(), &options),
        r#"{
  "a": 1,
  "b": [],
  "c": [
    1,
    2
  ],
  "d": {},
  "e": {
    "Line": [
      3,
      4
    ]
  }
}"#
    );
    (options.indent_character, options.indent_size, options.new_line) = ('\t', 1, "\r\n");
    assert_eq!(write([1], &options), "[\r\n\t1\r\n]");
    for (name, wrong) in [
        ("indent_character", JsonSerializerOptions { indent_character: 'x', ..options.clone() }),
        ("indent_size", JsonSerializerOptions { indent_size: 128, ..options.clone() }),
        ("new_line", JsonSerializerOptions { new_line: "", ..options.clone() }),
    ] {
        let ex = JsonSerializer::serialize_with_options(&1, &wrong).unwrap_err();
        assert_eq!((ex.kind(), ex.param_name()), (&ExceptionKind::ArgumentOutOfRangeException, Some(name)));
    }
}

#[test]
fn dictionary_keys() {
    let default = JsonSerializerOptions::default();
    let date = DateOnly::new(2026, 1, 2).unwrap();
    assert_eq!(write(BTreeMap::from([(true, 1)]), &default), r#"{"True":1}"#);
    assert_eq!(write(BTreeMap::from([('a', 1)]), &default), r#"{"a":1}"#);
    assert_eq!(write(BTreeMap::from([(date, 1)]), &default), r#"{"2026-01-02":1}"#);
    assert_eq!(write([SortedDictionary::from([(decimal!(1.50), 1)])], &default), r#"[{"1.50":1}]"#);
    assert_eq!(read::<BTreeMap<DateOnly, i32>>(r#"{"2026-01-02":1}"#, &default)[&date], 1);
    assert_eq!(read::<BTreeMap<Decimal, i32>>(r#"{"1.50":1}"#, &default)[&decimal!(1.5)], 1);
    assert_eq!(read::<BTreeMap<char, i32>>(r#"{"a":1}"#, &default)[&'a'], 1);
    #[derive(Serialize)]
    struct Float(#[serde(serialize_with = "entry")] f64);
    fn entry<S: serde::Serializer>(key: &f64, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_map([(key, 1)])
    }
    assert_eq!(write(Float(1e20), &default), r#"{"1E\u002B20":1}"#);
    for ex in [
        JsonSerializer::serialize(&BTreeMap::from([(vec![1], 1)])).unwrap_err(),
        JsonSerializer::serialize(&BTreeMap::from([(None::<i32>, 1)])).unwrap_err(),
        JsonSerializer::serialize(&BTreeMap::from([(Shape::Circle(1), 1)])).unwrap_err(),
    ] {
        assert_eq!(ex.kind(), &ExceptionKind::NotSupportedException);
        assert!(ex.message().ends_with("is not a supported dictionary key."), "{}", ex.message());
    }

    let policy = |policy| JsonSerializerOptions { dictionary_key_policy: Some(policy), ..Default::default() };
    // As in .NET, where an underscore doesn't separate words.
    let keys = BTreeMap::from([("ID", 1), ("UnitCount", 2), ("unit_count", 3)]);
    assert_eq!(write(&keys, &policy(JsonNamingPolicy::CamelCase)), r#"{"id":1,"unitCount":2,"unit_count":3}"#);
    let upper = policy(JsonNamingPolicy::SnakeCaseUpper);
    let guid = Guid::parse("0f8fad5b-d9cb-469f-a165-70867728950e").unwrap();
    assert_eq!(write(BTreeMap::from([(&guid, 1)]), &upper), format!("{{\"{guid}\":1}}"));
    assert_eq!(write(BTreeMap::from([(Shape::Empty, 1)]), &upper), r#"{"EMPTY":1}"#);
}

#[test]
fn depth() {
    #[derive(Debug, Serialize, Deserialize)]
    struct Node {
        next: Option<Box<Node>>,
    }
    let nested = |count| (1..count).fold(Node { next: None }, |node, _| Node { next: Some(Box::new(node)) });
    let json = JsonSerializer::serialize(&nested(64)).unwrap();
    JsonSerializer::deserialize::<Node>(&json).unwrap();
    let ex = JsonSerializer::serialize(&nested(65)).unwrap_err();
    assert_eq!(ex.kind(), &ExceptionKind::JsonException);
    assert!(ex.message().ends_with("maximum allowed depth of 64."), "{}", ex.message());
    let deeper = JsonSerializerOptions { max_depth: 100, ..Default::default() };
    let json = write(nested(65), &deeper);
    assert!(message::<Node>(&json, &JsonSerializerOptions::default()).contains("depth of 64 has been exceeded"));
    read::<Node>(&json, &deeper);
    // A value that is skipped counts too, but takes no stack space.
    let json = format!(r#"{{"x":{}1{}}}"#, "[".repeat(1_000_000), "]".repeat(1_000_000));
    assert!(message::<Node>(&json, &JsonSerializerOptions::default()).contains("depth of 64 has been exceeded"));
    read::<Node>(&json, &JsonSerializerOptions { max_depth: usize::MAX, ..Default::default() });
}

#[test]
fn borrowed_and_raw_values() {
    #[derive(Deserialize, Serialize)]
    struct Borrowed<'a> {
        name: &'a str,
        #[serde(borrow)]
        raw: &'a serde_json::value::RawValue,
        version: Version,
    }
    let default = JsonSerializerOptions::default();
    let json = r#"{"name":"é","raw":{"a": [1.0, null]},"version":"1.2"}"#;
    let value: Borrowed<'_> = read(json, &default);
    assert_eq!((value.name, value.raw.get()), ("é", r#"{"a": [1.0, null]}"#));
    assert_eq!(write(&value, &default), json.replace('é', "\\u00E9"));
    assert!(JsonSerializer::deserialize::<&str>(r#""\n""#).is_err());

    let json = r#"{"a":[1,-1,1.5,1E+20,18446744073709551615,"x",true,null,{}]}"#;
    let value: serde_json::Value = read(json, &default);
    assert_eq!(value, serde_json::from_str::<serde_json::Value>(json).unwrap());
    assert_eq!(write(&value, &default), json);
}

#[test]
fn bytes() {
    let default = JsonSerializerOptions::default();
    assert_eq!(write(serde_bytes::ByteBuf::from([1, 2, 251, 255]), &default), "\"AQL7/w==\"");
    assert_eq!(read::<serde_bytes::ByteBuf>("[1,2]", &default).into_vec(), [1, 2]);
    assert_eq!(write(vec![1u8, 2], &default), "[1,2]");
    let ex = JsonSerializer::deserialize_utf8_bytes::<String>(b"\n\"\xff\"").unwrap_err();
    assert_eq!((ex.line_number(), ex.byte_position_in_line()), (Some(1), Some(1)));
    let ex = JsonSerializer::deserialize_utf8_bytes::<i32>(b"\xEF\xBB\xBF1").unwrap_err();
    assert!(ex.message().starts_with("'0xEF' is an invalid start of a value."));
}

/// Damages JSON at random and compares with serde_json, which must agree on
/// what is valid and what it means.
#[test]
fn agrees_with_serde_json() {
    let seeds = [
        r#"{"a":[1,-2.5e3,"x\n\u00e9\ud83d\ude00",true,false,null],"b":{"c":{}, "d":[[],[{}]]}}"#,
        r#"[0.1,1e-7,123456789012345678901234567890,"","\\\"/",{"k":"v"}]"#,
    ];
    let replacements = b"0123456789-+.eE\"\\/{}[]:, \nautrflsn\x00";
    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    let mut random = |limit: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % limit as u64) as usize
    };
    let mut valid = 0;
    for round in 0..60_000 {
        let mut json = seeds[round % seeds.len()].as_bytes().to_vec();
        for _ in 0..=random(3) {
            let at = random(json.len());
            match random(3) {
                0 => json[at] = replacements[random(replacements.len())],
                1 => drop(json.remove(at)),
                _ => json.insert(at, replacements[random(replacements.len())]),
            }
        }
        let ours = JsonSerializer::deserialize_utf8_bytes::<serde_json::Value>(&json);
        let theirs = serde_json::from_slice::<serde_json::Value>(&json);
        let text = String::from_utf8_lossy(&json);
        match (ours, theirs) {
            (Ok(ours), Ok(theirs)) => {
                valid += 1;
                // serde_json's floats may be off by a bit.
                if !text.contains(['.', 'e', 'E']) && !text.contains("1234567890123456789012") {
                    assert_eq!(ours, theirs, "{text}");
                }
                let written = JsonSerializer::serialize(&ours).unwrap();
                // 2.0 is written as 2 and becomes an integer, so compare the text.
                let again = JsonSerializer::deserialize::<serde_json::Value>(&written).unwrap();
                assert_eq!(JsonSerializer::serialize(&again).unwrap(), written);
            }
            (Err(_), Err(_)) => {}
            // .NET reads a number that is too large as infinity, which a Value makes null.
            (Ok(_), Err(error)) if error.to_string().starts_with("number out of range") => {}
            (ours, theirs) => panic!("{text}\n{ours:?}\n{theirs:?}"),
        }
    }
    assert!(valid > 1000, "{valid}");
}

/// serde reads tagged enums and flattened structs from a copy in memory, where
/// only its own names are known. So those are written too.
#[test]
fn tagged_and_flattened_types_can_be_read_back() {
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    struct Inner {
        first_name: String,
    }
    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    #[serde(tag = "the_kind")]
    enum Internal {
        Dog { bark_volume: i32, owners: Vec<Inner> },
        Cat(Inner),
        Other(BTreeMap<String, String>),
    }
    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    #[serde(tag = "the_kind", content = "the_content")]
    enum Adjacent {
        Dog { bark_volume: i32 },
        Cat(Inner),
        Unit,
    }
    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Paging {
        page_size: i32,
        next_page: Option<i32>,
    }
    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Flat {
        #[serde(flatten)]
        paging: Paging,
        last_item: Inner,
        #[serde(flatten)]
        rest: BTreeMap<String, Inner>,
    }
    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct All {
        all_internal: Vec<Internal>,
        all_adjacent: Vec<Adjacent>,
        all_flat: Flat,
        after_them: Inner,
    }
    let inner = || Inner { first_name: "Ada".into() };
    let all = All {
        all_internal: vec![
            Internal::Dog { bark_volume: 3, owners: vec![inner()] },
            Internal::Cat(inner()),
            Internal::Other([("some_key".to_owned(), "a".to_owned())].into()),
        ],
        all_adjacent: vec![Adjacent::Dog { bark_volume: 3 }, Adjacent::Cat(inner()), Adjacent::Unit],
        all_flat: Flat {
            paging: Paging { page_size: 10, next_page: None },
            last_item: inner(),
            rest: [("OneMore".to_owned(), inner())].into(),
        },
        after_them: inner(),
    };
    let mut options = JsonSerializerOptions::web();
    options.default_ignore_condition = JsonIgnoreCondition::WhenWritingNull;
    let json = write(&all, &options);
    assert_eq!(
        json,
        concat!(
            r#"{"allInternal":[{"the_kind":"Dog","bark_volume":3,"owners":[{"first_name":"Ada"}]},"#,
            r#"{"the_kind":"Cat","first_name":"Ada"},{"the_kind":"Other","some_key":"a"}],"#,
            r#""allAdjacent":[{"the_kind":"Dog","the_content":{"bark_volume":3}},"#,
            r#"{"the_kind":"Cat","the_content":{"first_name":"Ada"}},{"the_kind":"Unit"}],"#,
            r#""allFlat":{"page_size":10,"next_page":null,"last_item":{"first_name":"Ada"},"OneMore":{"first_name":"Ada"}},"#,
            r#""afterThem":{"firstName":"Ada"}}"#
        )
    );
    assert_eq!(read::<All>(&json, &options), all);

    // Fields are not keys of a dictionary, and neither is extension data.
    options.dictionary_key_policy = Some(JsonNamingPolicy::KebabCaseUpper);
    let json = write(&all.all_flat, &options);
    assert_eq!(
        json,
        r#"{"page_size":10,"next_page":null,"last_item":{"first_name":"Ada"},"OneMore":{"first_name":"Ada"}}"#
    );
}

#[test]
fn extension_data_without_other_fields() {
    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct User {
        first_name: String,
    }
    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Problem {
        #[serde(skip_serializing_if = "Option::is_none")]
        status: Option<i32>,
        #[serde(flatten)]
        extensions: BTreeMap<String, User>,
    }
    let options = JsonSerializerOptions {
        dictionary_key_policy: Some(JsonNamingPolicy::SnakeCaseLower),
        ..JsonSerializerOptions::web()
    };
    let extensions = BTreeMap::from([("theUser".to_owned(), User { first_name: "Ada".into() })]);
    let problem = Problem { status: None, extensions };
    let json = write(&problem, &options);
    assert_eq!(json, r#"{"theUser":{"first_name":"Ada"}}"#);
    assert_eq!(read::<Problem>(&json, &options), problem);
}

/// The variant of a flattened enum looks like a field.
#[test]
fn flattened_enums_keep_their_variant() {
    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    enum State {
        Idle,
        Count(i32),
        Range(i32, i32),
        At { some_place: i32 },
        Prices { by_amount: BTreeMap<Decimal, i32> },
    }
    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Job {
        #[serde(flatten)]
        state: State,
        job_id: i32,
    }
    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    #[serde(tag = "type")]
    enum Message {
        Changed(State),
    }
    let options = JsonSerializerOptions {
        default_ignore_condition: JsonIgnoreCondition::WhenWritingDefault,
        dictionary_key_policy: Some(JsonNamingPolicy::custom(|name| format!("x{name}"))),
        ..JsonSerializerOptions::web()
    };
    for (state, expected) in [
        (|| State::Idle, r#""Idle":null"#),
        (|| State::Count(0), r#""Count":0"#),
        (|| State::Range(0, 1), r#""Range":[0,1]"#),
        (|| State::At { some_place: 1 }, r#""At":{"some_place":1}"#),
        (|| State::Prices { by_amount: [(decimal!(1.5), 1)].into() }, r#""Prices":{"by_amount":{"1.5":1}}"#),
    ] as [(fn() -> State, &str); 5]
    {
        let json = write(Job { state: state(), job_id: 1 }, &options);
        assert_eq!(json, format!(r#"{{{expected},"job_id":1}}"#));
        assert_eq!(read::<Job>(&json, &options), Job { state: state(), job_id: 1 });
        let json = write(Message::Changed(state()), &options);
        assert_eq!(json, format!(r#"{{"type":"Changed",{expected}}}"#));
        assert_eq!(read::<Message>(&json, &options), Message::Changed(state()));
    }
}

/// A dictionary that looks a little like a tagged enum.
#[test]
fn maps_written_by_hand() {
    #[derive(Serialize)]
    struct User {
        first_name: &'static str,
    }
    struct Response(User);
    impl Serialize for Response {
        fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            use serde::ser::SerializeMap;
            let mut map = serializer.serialize_map(Some(3))?;
            map.serialize_entry("theData", &self.0)?;
            map.serialize_entry("theText", "a")?;
            map.serialize_entry("theError", &None::<i32>)?;
            map.end()
        }
    }
    let options = JsonSerializerOptions {
        default_ignore_condition: JsonIgnoreCondition::WhenWritingNull,
        dictionary_key_policy: Some(JsonNamingPolicy::SnakeCaseLower),
        ..JsonSerializerOptions::web()
    };
    let user = || User { first_name: "Ada" };
    assert_eq!(
        write(Response(user()), &options),
        r#"{"the_data":{"firstName":"Ada"},"the_text":"a","the_error":null}"#
    );
}

#[test]
fn keys_of_value_types_ignore_the_policy() {
    #[derive(Serialize, PartialEq, Eq, Hash, PartialOrd, Ord)]
    struct UserId(Guid);
    #[derive(Serialize, PartialEq, Eq, Hash, PartialOrd, Ord)]
    struct Name(String);
    let options =
        JsonSerializerOptions { dictionary_key_policy: Some(JsonNamingPolicy::SnakeCaseUpper), ..Default::default() };
    let guid = Guid::parse("0f8fad5b-d9cb-469f-a165-70867728950e").unwrap();
    assert_eq!(write(BTreeMap::from([(UserId(guid), 1)]), &options), r#"{"0f8fad5b-d9cb-469f-a165-70867728950e":1}"#);
    let custom = JsonSerializerOptions {
        dictionary_key_policy: Some(JsonNamingPolicy::custom(|name| format!("x{name}"))),
        ..Default::default()
    };
    assert_eq!(write(BTreeMap::from([(decimal!(1.5), 1)]), &custom), r#"{"1.5":1}"#);
    assert_eq!(write(BTreeMap::from([(Name("firstName".into()), 1)]), &options), r#"{"FIRST_NAME":1}"#);
    let uri = Uri::new("https://example.com/SomePath").unwrap();
    assert_eq!(write(Dictionary::<_, _>::from_iter([(uri, 1)]), &options), r#"{"https://example.com/SomePath":1}"#);
    // Enums are names.
    assert_eq!(write(Dictionary::<_, _>::from_iter([(DayOfWeek::Monday, 1)]), &options), r#"{"MONDAY":1}"#);
}

#[test]
fn defaults_of_wrapped_value_types() {
    #[derive(Serialize)]
    struct UserId(Guid);
    #[derive(Serialize)]
    struct Values {
        id: UserId,
        utc: DateTime,
        day: DayOfWeek,
        other_day: DayOfWeek,
        version: Version,
    }
    let values = Values {
        id: UserId(Guid::EMPTY),
        utc: DateTime::MIN_VALUE.specify_kind(DateTimeKind::Utc),
        day: DayOfWeek::Sunday,
        other_day: DayOfWeek::Monday,
        version: Version::new(0, 0).unwrap(),
    };
    let mut options = JsonSerializerOptions {
        default_ignore_condition: JsonIgnoreCondition::WhenWritingDefault,
        ..Default::default()
    };
    assert_eq!(write(&values, &options), r#"{"other_day":1,"version":"0.0"}"#);
    // An enum is not a number that is written as a string.
    options.number_handling = JsonNumberHandling::WRITE_AS_STRING;
    assert_eq!(write((DayOfWeek::Monday, 1), &options), r#"[1,"1"]"#);
}

#[test]
fn colliding_names() {
    #[derive(Serialize, Deserialize)]
    #[allow(non_snake_case)]
    struct Colliding {
        first_name: Option<i32>,
        firstName: i32,
    }
    let value = Colliding { first_name: None, firstName: 1 };
    assert_eq!(write(&value, &JsonSerializerOptions::default()), r#"{"first_name":null,"firstName":1}"#);
    let mut web = JsonSerializerOptions::web();
    for condition in [JsonIgnoreCondition::Never, JsonIgnoreCondition::WhenWritingNull] {
        web.default_ignore_condition = condition;
        let ex = JsonSerializer::serialize_with_options(&value, &web).unwrap_err();
        assert_eq!(ex.kind(), &ExceptionKind::InvalidOperationException);
        assert_eq!(ex.message(), "The JSON property name for 'firstName' collides with another property.");
    }

    // More names than fit into the first set.
    struct Many(&'static [String], usize);
    impl Serialize for Many {
        fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            use serde::ser::SerializeStruct;
            let mut state = serializer.serialize_struct("Many", self.1)?;
            for (i, name) in self.0[..self.1].iter().enumerate() {
                state.serialize_field(name, &i)?;
            }
            state.end()
        }
    }
    let mut names: Vec<String> = (0..300).map(|i| format!("some_field{i}")).collect();
    names.push("someField299".to_owned());
    let names: &'static [String] = names.leak();
    let options = JsonSerializerOptions::web();
    let expected: Vec<String> = (0..300).map(|i| format!("\"someField{i}\":{i}")).collect();
    let expected = format!("{{{}}}", expected.join(","));
    assert_eq!(write([Many(names, 300), Many(names, 300)], &options), format!("[{expected},{expected}]"));
    assert!(JsonSerializer::serialize_with_options(&Many(names, 301), &options).is_err());
}

#[test]
fn raw_values_are_strict_json() {
    use serde_json::value::RawValue;
    let options = JsonSerializerOptions {
        allow_trailing_commas: true,
        read_comment_handling: JsonCommentHandling::Skip,
        ..Default::default()
    };
    for (json, expected) in [
        ("[1, 2]", "[1, 2]"),
        ("[1,2,]", "[1,2]"),
        ("[1, /* , */ ]", "[1  ]"),
        ("/*/ a */[/**/1,// ]\n{\"a\":1,\n},]", "[1,\n{\"a\":1\n}]"),
        (r#"{"a,}//":"/*\",]*/\\",}"#, r#"{"a,}//":"/*\",]*/\\"}"#),
        ("[[1,],[],{},]", "[[1],[],{}]"),
    ] {
        assert_eq!(read::<Box<RawValue>>(json, &options).get(), expected, "{json}");
    }
    assert_eq!(read::<&RawValue>("[1, \"/\"]", &options).get(), "[1, \"/\"]");
}

#[test]
fn stacks_are_written_from_the_top() {
    let stack: Stack<i32> = [1, 2, 3].into_iter().collect();
    let options = JsonSerializerOptions::default();
    assert_eq!(write(&stack, &options), "[3,2,1]");
    assert_eq!(read::<Stack<i32>>("[1,2,3]", &options).peek().unwrap(), &3);
}

/// A map that doesn't give its length would be taken for a flattened struct.
#[test]
fn every_dictionary_gets_the_key_policy() {
    fn check<D: FromIterator<(String, i32)> + Serialize>() {
        let options = JsonSerializerOptions {
            dictionary_key_policy: Some(JsonNamingPolicy::SnakeCaseLower),
            ..Default::default()
        };
        let dictionary: D = [("someKey".to_owned(), 1)].into_iter().collect();
        assert_eq!(write(dictionary, &options), r#"{"some_key":1}"#, "{}", std::any::type_name::<D>());
    }
    check::<Dictionary<String, i32>>();
    check::<SortedDictionary<String, i32>>();
    check::<SortedList<String, i32>>();
    check::<ConcurrentDictionary<String, i32>>();
    check::<ImmutableDictionary<String, i32>>();
    check::<ImmutableSortedDictionary<String, i32>>();
    check::<std::collections::HashMap<String, i32>>();
}

mod streams {
    use super::*;
    use rustnet_io::Stream;
    use rustnet_system::Exception;
    use std::io::{self, Write};

    /// Remembers each write and can fail.
    #[derive(Default)]
    struct Log {
        written: Vec<String>,
        fails_after: Option<usize>,
    }

    impl Write for Log {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if self.fails_after == Some(self.written.len()) {
                return Err(Exception::object_disposed("log").into());
            }
            self.written.push(String::from_utf8(bytes.to_vec()).unwrap());
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            panic!("the serializer must not flush");
        }
    }

    #[derive(Serialize)]
    struct Row {
        id: u32,
        nothing: Option<u32>,
        names: BTreeMap<String, Vec<String>>,
        zero: u8,
        last: Option<Vec<Option<u32>>>,
    }

    /// The pieces make up the same text, also around properties that are
    /// left out.
    #[test]
    fn pieces_make_the_same_text() {
        let row = |id| Row {
            id,
            nothing: None,
            names: BTreeMap::from([
                ("é".repeat(id as usize), vec!["b".to_owned(), String::new()]),
                ("c".into(), vec![]),
            ]),
            zero: 0,
            last: (id % 2 == 0).then(|| vec![None, Some(id)]),
        };
        let rows: Vec<Row> = (0..30).map(row).collect();
        for condition in
            [JsonIgnoreCondition::Never, JsonIgnoreCondition::WhenWritingNull, JsonIgnoreCondition::WhenWritingDefault]
        {
            for write_indented in [false, true] {
                for default_buffer_size in [1, 2, 7, 50, 1000, 1 << 20] {
                    let options = JsonSerializerOptions {
                        default_ignore_condition: condition,
                        write_indented,
                        default_buffer_size,
                        ..JsonSerializerOptions::web()
                    };
                    let mut log = Log::default();
                    JsonSerializer::serialize_to_stream_with_options(&mut log, &rows, &options).unwrap();
                    assert_eq!(log.written.concat(), JsonSerializer::serialize_with_options(&rows, &options).unwrap());
                    assert_eq!(log.written.len() == 1, default_buffer_size == 1 << 20);
                }
            }
        }
    }

    #[test]
    fn errors() {
        let options = JsonSerializerOptions { default_buffer_size: 4, ..Default::default() };
        let mut log = Log { fails_after: Some(1), ..Default::default() };
        let ex = JsonSerializer::serialize_to_stream_with_options(&mut log, &[1000, 2000, 3000], &options).unwrap_err();
        assert_eq!(ex.kind(), &ExceptionKind::ObjectDisposedException);
        assert_eq!(log.written, ["[1000"]);
        let mut log = Log { fails_after: Some(0), ..Default::default() };
        let ex = JsonSerializer::serialize_to_stream(&mut log, &1).unwrap_err();
        assert_eq!(ex.kind(), &ExceptionKind::ObjectDisposedException);

        let options = JsonSerializerOptions { default_buffer_size: 0, ..Default::default() };
        for ex in [
            JsonSerializer::serialize_to_stream_with_options(&mut log, &1, &options).unwrap_err(),
            JsonSerializer::deserialize_stream_with_options::<i32>(&mut io::empty(), &options).unwrap_err(),
        ] {
            assert_eq!(ex.kind(), &ExceptionKind::ArgumentOutOfRangeException);
        }
    }

    #[test]
    fn reading() {
        let read = |json: &str| JsonSerializer::deserialize_stream::<Vec<i32>>(&mut json.as_bytes());
        assert_eq!(read("\u{feff}[1,2]").unwrap(), [1, 2]);
        // As in .NET, the byte order mark doesn't count.
        let ex = read("\u{feff}[1,\"x\"]").unwrap_err();
        assert_eq!(ex.byte_position_in_line(), Some(6));
        assert!(read("").unwrap_err().message().starts_with("The input does not contain any JSON tokens."));
        let mut stream = rustnet_io::MemoryStream::new();
        JsonSerializer::serialize_to_stream(&mut stream, &[1]).unwrap();
        assert_eq!(stream.to_array(), b"[1]");
        let stream: &mut dyn Stream = &mut stream;
        stream.set_position(0).unwrap();
        assert_eq!(JsonSerializer::deserialize_stream::<Vec<i32>>(stream).unwrap(), [1]);
    }
}
