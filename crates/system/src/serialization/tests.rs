use crate::{
    DateOnly, DateTime, DateTimeKind, DateTimeOffset, DayOfWeek, Decimal, Guid, TimeOnly, TimeSpan, TimeZoneInfo,
    Version, decimal,
};
use serde::de::value::{Error as TextError, StrDeserializer};
use serde::de::{DeserializeOwned, IntoDeserializer};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeMap;
use std::fmt::Debug;

/// The notation of `dotnet.txt`.
trait Canonical: Serialize + DeserializeOwned + PartialEq {
    fn canonical(&self) -> String;
}

macro_rules! canonical {
    ($($t:ty: |$v:ident| $text:expr;)*) => {
        $(impl Canonical for $t { fn canonical(&self) -> String { let $v = self; $text } })*
    };
}

canonical! {
    DateTime: |v| match v.kind() {
        DateTimeKind::Local => format!("L{}", v.to_universal_time().ticks()),
        DateTimeKind::Utc => format!("Z{}", v.ticks()),
        DateTimeKind::Unspecified => format!("U{}", v.ticks()),
    };
    DateTimeOffset: |v| format!("{}/{}", v.utc_ticks(), v.total_offset_minutes());
    DateOnly: |v| v.day_number().to_string();
    TimeOnly: |v| v.ticks().to_string();
    TimeSpan: |v| v.ticks().to_string();
    Guid: |v| v.to_string_format("N").unwrap();
    Version: |v| v.to_string();
    Decimal: |v| v.get_bits().map(|bits| bits.to_string()).join(",");
}

fn from_text<T: DeserializeOwned>(text: &str) -> Result<T, TextError> {
    let deserializer: StrDeserializer<'_, TextError> = text.into_deserializer();
    T::deserialize(deserializer)
}

/// Appends the differences between rustnet and .NET to `failures`.
fn check<T: Canonical>(json: &str, text: &str, expected: &[&str], failures: &mut Vec<String>) {
    let value = serde_json::from_str::<T>(json);
    let read = value.as_ref().map_or("!".to_owned(), T::canonical);
    if read != expected[0] {
        failures.push(format!("{json}: read {read}, expected {}", expected[0]));
    }
    if let Ok(value) = value {
        let written = serde_json::to_string(&value).unwrap();
        if expected[1] != "local" && written != expected[1] {
            failures.push(format!("{json}: wrote {written}, expected {}", expected[1]));
        }
        // Whatever is written reads back the same, also as text.
        assert!(serde_json::from_str::<T>(&written).unwrap() == value, "{written}");
        assert!(from_text::<T>(written.trim_matches('"')).unwrap() == value, "{written}");
    }
    // `Parse` of the date types takes fewer shapes than .NET's; its own tests
    // cover it.
    if let Some(expected) = expected.get(2) {
        let read = from_text::<T>(text).map_or("!".to_owned(), |value| value.canonical());
        if read != *expected {
            failures.push(format!("{text:?} as text: read {read}, expected {expected}"));
        }
    }
}

fn check_lines(lines: &str) -> Vec<String> {
    let mut failures = Vec::new();
    for line in lines.lines().filter(|line| !line.starts_with('#')) {
        let columns: Vec<&str> = line.split('\t').collect();
        let (text, expected) = (columns[1], &columns[2..]);
        let json = serde_json::to_string(text).unwrap();
        let check = match columns[0] {
            "DateTime" => check::<DateTime>,
            "DateTimeOffset" => check::<DateTimeOffset>,
            "DateOnly" => check::<DateOnly>,
            "TimeOnly" => check::<TimeOnly>,
            "TimeSpan" => check::<TimeSpan>,
            "Guid" => check::<Guid>,
            "Version" => check::<Version>,
            "Decimal" => check::<Decimal>,
            "Number" => {
                check::<Decimal>(text, text, expected, &mut failures);
                continue;
            }
            other => panic!("unknown type {other}"),
        };
        check(&json, text, expected, &mut failures);
    }
    failures
}

#[test]
fn same_as_dotnet() {
    let failures = check_lines(include_str!("dotnet.txt"));
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn round_trip<T: Serialize + DeserializeOwned + PartialEq + Debug>(value: T, json: &str) {
    assert_eq!(serde_json::to_string(&value).unwrap(), json);
    assert_eq!(serde_json::from_str::<T>(json).unwrap(), value);
    assert_eq!(serde_json::from_slice::<T>(json.as_bytes()).unwrap(), value);
    assert_eq!(serde_json::from_reader::<_, T>(json.as_bytes()).unwrap(), value);
    let tree = serde_json::to_value(&value).unwrap();
    assert_eq!(serde_json::from_value::<T>(tree.clone()).unwrap(), value);
    assert_eq!(T::deserialize(&tree).unwrap(), value);
}

#[test]
fn local_times() {
    let local = DateTime::new_hms(2026, 7, 1, 10, 30, 0).unwrap().specify_kind(DateTimeKind::Local);
    let offset = TimeZoneInfo::local_utc_offset(local);
    let with_offset = DateTimeOffset::new_with_offset(local, offset).unwrap();
    let json = serde_json::to_string(&local).unwrap();
    assert_eq!(json, serde_json::to_string(&with_offset).unwrap());
    let read: DateTime = serde_json::from_str(&json).unwrap();
    assert_eq!((read, read.kind()), (local, DateTimeKind::Local));

    // Without an offset, a DateTimeOffset is local.
    let read: DateTimeOffset = serde_json::from_str("\"2026-07-01T10:30:00\"").unwrap();
    assert!(read.equals_exact(&with_offset));
    let read: DateTimeOffset = from_text("2026-07-01 10:30").unwrap();
    assert!(read.equals_exact(&with_offset));
}

#[test]
fn every_kind_of_input() {
    round_trip(decimal!(1.50), "1.50");
    round_trip(decimal!(-0.0001), "-0.0001");
    round_trip(DateTime::new_hms(2026, 12, 24, 10, 32, 9).unwrap(), "\"2026-12-24T10:32:09\"");
    round_trip(Guid::EMPTY, "\"00000000-0000-0000-0000-000000000000\"");
    round_trip(DayOfWeek::Friday, "5");
    round_trip(vec![(Some(decimal!(9007199254740993)), None::<Decimal>)], "[[9007199254740993,null]]");
}

/// Documented: a `serde_json::Value` holds numbers as floats.
#[test]
fn trees_round_numbers() {
    let tree = serde_json::to_value(decimal!(0.1234567890123456789012345678)).unwrap();
    assert_eq!(serde_json::from_value::<Decimal>(tree).unwrap(), decimal!(0.12345678901234568));
}

#[test]
fn dictionary_keys() {
    round_trip(BTreeMap::from([(decimal!(1.50), 1), (decimal!(-2), 2)]), r#"{"-2":2,"1.50":1}"#);
    round_trip(BTreeMap::from([(DayOfWeek::Monday, 1)]), r#"{"Monday":1}"#);
    round_trip(BTreeMap::from([(Guid::EMPTY, 1)]), r#"{"00000000-0000-0000-0000-000000000000":1}"#);
    round_trip(BTreeMap::from([(DateOnly::new(2026, 12, 24).unwrap(), 1)]), r#"{"2026-12-24":1}"#);
    round_trip(BTreeMap::from([(TimeSpan::from_hms(1, 2, 3), 1)]), r#"{"01:02:03":1}"#);
    round_trip(BTreeMap::from([(Version::new(1, 2).unwrap(), 1)]), r#"{"1.2":1}"#);
    assert_eq!(serde_json::from_str::<BTreeMap<DayOfWeek, i32>>(r#"{"friday":1,"6":2}"#).unwrap().len(), 2);
}

#[test]
fn escaped_strings() {
    assert_eq!(serde_json::from_str::<Decimal>(r#""\u0031.5""#).unwrap(), decimal!(1.5));
    assert_eq!(serde_json::from_str::<BTreeMap<Decimal, i32>>(r#"{"\u0031.5":1}"#).unwrap()[&decimal!(1.5)], 1);
    let read: DateTimeOffset = serde_json::from_str(r#""2026-12-24T10:32:00\u002B05:45""#).unwrap();
    assert_eq!(read.total_offset_minutes(), 345);
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Amount {
    amount: Decimal,
    day: DayOfWeek,
    at: DateTime,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind")]
enum Tagged {
    Price(Amount),
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
enum Untagged {
    Number(Decimal),
    Day { day: DayOfWeek },
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Flat {
    #[serde(flatten)]
    amount: Amount,
}

/// These types read into serde's own buffer first.
#[test]
fn buffered_types() {
    let amount = || Amount {
        amount: decimal!(19.99),
        day: DayOfWeek::Friday,
        at: DateTime::new(2026, 12, 24).unwrap().specify_kind(DateTimeKind::Utc),
    };
    let json = r#"{"amount":19.99,"day":5,"at":"2026-12-24T00:00:00Z"}"#;
    round_trip(amount(), json);
    round_trip(Flat { amount: amount() }, json);
    round_trip(Tagged::Price(amount()), &json.replace('{', r#"{"kind":"Price","#));
    round_trip(Untagged::Number(decimal!(-12.5)), "-12.5");
    round_trip(Untagged::Number(decimal!(7)), "7");
    round_trip(Untagged::Day { day: DayOfWeek::Sunday }, r#"{"day":0}"#);
    assert_eq!(serde_json::from_str::<Untagged>("1e-7").unwrap(), Untagged::Number(decimal!(0.0000001)));
    assert!(serde_json::from_str::<Untagged>("1e300").is_err());
}

#[test]
fn json_errors() {
    fn error<T: DeserializeOwned + Debug>(json: &str) -> String {
        serde_json::from_str::<T>(json).unwrap_err().to_string()
    }
    assert_eq!(error::<Decimal>("true"), "invalid type: boolean `true`, expected a System.Decimal number");
    assert_eq!(error::<Decimal>("[1]"), "invalid type: sequence, expected a System.Decimal number");
    assert_eq!(
        error::<Vec<Decimal>>("[\n1e40]"),
        "The JSON value could not be converted to System.Decimal at line 2 column 5"
    );
    assert_eq!(
        error::<DateTime>("\"24.12.2026\""),
        "The JSON value could not be converted to System.DateTime at line 1 column 12"
    );
    assert_eq!(
        error::<DateOnly>("20261224"),
        "invalid type: integer `20261224`, expected a System.DateOnly string at line 1 column 8"
    );
    assert!(error::<DayOfWeek>("7").starts_with("The JSON value could not be converted to System.DayOfWeek"));
    assert!(error::<DayOfWeek>("-1").starts_with("The JSON value could not be converted to System.DayOfWeek"));
    assert!(error::<DayOfWeek>("\"Freitag\"").starts_with("The JSON value could not be converted"));
}

/// A user can't smuggle in serde_json's special keys.
#[test]
fn special_keys_are_ordinary_json() {
    assert!(serde_json::from_str::<Decimal>(r#"{"$serde_json::private::RawValue":"1"}"#).is_err());
    assert!(serde_json::from_value::<Decimal>(json!({"a": 1})).is_err());
}

/// CSV guesses types unless it is asked for a string; TOML has numbers.
#[test]
fn csv_and_toml() {
    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Row {
        amount: Decimal,
        day: DayOfWeek,
        id: Guid,
    }
    let row = Row { amount: decimal!(0.1234567890123456789012345600), day: DayOfWeek::Friday, id: Guid::EMPTY };
    let mut writer = csv::Writer::from_writer(Vec::new());
    writer.serialize(&row).unwrap();
    let text = String::from_utf8(writer.into_inner().unwrap()).unwrap();
    assert_eq!(text, "amount,day,id\n0.1234567890123456789012345600,Friday,00000000-0000-0000-0000-000000000000\n");
    let read: Row = csv::Reader::from_reader(text.as_bytes()).deserialize().next().unwrap().unwrap();
    assert_eq!(read.amount.to_string(), row.amount.to_string());
    assert_eq!(read, row);

    let read =
        |text: &str| toml::from_str::<Row>(&format!("{text}\nid = \"00000000-0000-0000-0000-000000000000\"")).unwrap();
    let expected = Row { amount: decimal!(1.5), ..row };
    assert_eq!(read("amount = 1.5\nday = 5"), expected);
    assert_eq!(read("amount = \"1.5\"\nday = \"friday\""), expected);
    assert_eq!(read("amount = 2\nday = 5").amount, decimal!(2));

    // serde buffers the values of flattened and untagged types.
    #[derive(Deserialize)]
    struct Flattened {
        #[serde(flatten)]
        price: Price,
    }
    #[derive(Deserialize)]
    struct Price {
        amount: Decimal,
        limit: Limit,
    }
    #[derive(Debug, PartialEq, Deserialize)]
    #[serde(untagged)]
    enum Limit {
        Amount(Decimal),
        Flag(bool),
    }
    for (limit, expected) in [
        ("2", Limit::Amount(decimal!(2))),
        ("0.5", Limit::Amount(decimal!(0.5))),
        ("\"0.5\"", Limit::Amount(decimal!(0.5))),
        ("true", Limit::Flag(true)),
    ] {
        let read: Flattened = toml::from_str(&format!("amount = 1.5\nlimit = {limit}")).unwrap();
        assert_eq!((read.price.amount, read.price.limit), (decimal!(1.5), expected));
    }
}

#[test]
fn other_formats() {
    assert_eq!(from_text::<DayOfWeek>("wednesday").unwrap(), DayOfWeek::Wednesday);
    assert_eq!(from_text::<DayOfWeek>("3").unwrap(), DayOfWeek::Wednesday);
    assert!(from_text::<DayOfWeek>("9").is_err());
    assert_eq!(from_text::<DateTime>("12/24/2026").unwrap(), DateTime::new(2026, 12, 24).unwrap());
    assert_eq!(
        from_text::<DateTime>("nope").unwrap_err().to_string(),
        "The value could not be converted to System.DateTime"
    );
    let number = |value: f64| Decimal::deserialize(IntoDeserializer::<TextError>::into_deserializer(value));
    assert_eq!(number(0.1).unwrap(), decimal!(0.1));
    assert!(number(f64::NAN).is_err());
    let number = |value: f32| Decimal::deserialize(IntoDeserializer::<TextError>::into_deserializer(value));
    assert_eq!(number(0.1).unwrap(), decimal!(0.1));
    let number = |value: i128| Decimal::deserialize(IntoDeserializer::<TextError>::into_deserializer(value));
    assert_eq!(number(-5).unwrap(), decimal!(-5));
    assert!(number(i128::MAX).is_err());
}
